use crate::capture::Crop;
use std::cell::Cell;
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::{OcrEngine, OcrResult};
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

mod mixed;

thread_local! {
    static APARTMENT_READY: Cell<bool> = const { Cell::new(false) };
}

struct ApartmentGuard;

impl ApartmentGuard {
    fn new() -> Result<Self, String> {
        let ready = APARTMENT_READY.with(|v| v.get());
        if !ready {
            unsafe {
                RoInitialize(RO_INIT_MULTITHREADED)
                    .map_err(|e| format!("初始化 Windows OCR 运行库失败：{e}"))?;
            }
            APARTMENT_READY.with(|v| v.set(true));
        }
        Ok(Self)
    }
}

pub fn recognize(crop: &Crop) -> Result<String, String> {
    if crop.width < 2 || crop.height < 2 {
        return Err("选区太小，请重新框选。".to_string());
    }
    let _guard = ApartmentGuard::new()?;
    let engine = create_engine()?;
    let max = OcrEngine::MaxImageDimension().unwrap_or(10_000) as i32;
    if crop.width > max || crop.height > max {
        return Err("选区尺寸超过 Windows OCR 上限，请缩小框选范围。".to_string());
    }

    // Windows OCR works best with a little more pixel height than a raw small
    // game caption. Upscale small crops by an integer factor first.
    let scaled = upscale_for_ocr(crop);
    let text = recognize_scaled(&engine, scaled)?;
    if !text.is_empty() {
        return Ok(text);
    }
    // Tight small crops (e.g. a 2-letter word in Alt+Q multi-box selection) often
    // touch the image border and cause Windows OCR to return empty. Retry once with
    // a small quiet-zone margin filled with the crop's border background color.
    let pad = 18;
    let rescaled = upscale_for_ocr(crop);
    if rescaled.width + pad * 2 <= max && rescaled.height + pad * 2 <= max {
        let padded = pad_with_border_color(&rescaled, pad);
        return recognize_scaled(&engine, padded);
    }
    Ok(text)
}

fn recognize_scaled(engine: &OcrEngine, scaled: Crop) -> Result<String, String> {
    let buffer = CryptographicBuffer::CreateFromByteArray(&scaled.pixels)
        .map_err(|e| format!("OCR 创建图像缓冲失败：{e}"))?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        scaled.width,
        scaled.height,
    )
    .map_err(|e| format!("OCR 创建位图失败：{e}"))?;
    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| format!("Windows OCR 启动失败：{e}"))?
        .get()
        .map_err(|e| format!("Windows OCR 识别失败：{e}"))?;
    let raw = result
        .Text()
        .map_err(|e| format!("读取 OCR 结果失败：{e}"))?
        .to_string();
    let Some(mut fragments) = read_fragments(&result) else {
        return Ok(clean_ocr_text(&raw));
    };
    let mut text = render_fragments(&fragments, false).unwrap_or_else(|| clean_ocr_text(&raw));
    let prefix = if starts_with_isolated_comma(&text) {
        recover_mixed_prefix(&result, &bitmap)
    } else {
        None
    };
    if let Some(repaired) = mixed::supplement(scaled, &bitmap, &mut fragments, prefix.as_ref().map(|(_, area)| *area)) {
        text = repaired;
    }
    if let Some((prefix, _)) = prefix {
        text.insert_str(0, &prefix);
    }
    Ok(text)
}

#[derive(Clone, Copy)]
struct Bounds {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Bounds {
    fn from_rect(rect: windows::Foundation::Rect) -> Self {
        Self { left: rect.X, top: rect.Y, right: rect.X + rect.Width, bottom: rect.Y + rect.Height }
    }

    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn width(self) -> f32 { self.right - self.left }
    fn height(self) -> f32 { self.bottom - self.top }
}

#[derive(Clone)]
struct WordBox {
    text: String,
    bounds: Bounds,
}

struct LineFragment {
    text: String,
    bounds: Bounds,
    words: Vec<WordBox>,
}

impl LineFragment {
    fn is_nearby_on_same_row(&self, other: &Self) -> bool {
        let height = self.bounds.height();
        let other_height = other.bounds.height();
        let common_height = self.bounds.bottom.min(other.bounds.bottom) - self.bounds.top.max(other.bounds.top);
        let gap = self.bounds.left.max(other.bounds.left) - self.bounds.right.min(other.bounds.right);
        common_height >= height.min(other_height) * 0.65
            && (0.0..=height.max(other_height)).contains(&gap)
    }
}

fn read_fragments(result: &OcrResult) -> Option<Vec<LineFragment>> {
    let lines = result.Lines().ok()?;
    let mut fragments = Vec::with_capacity(lines.Size().ok()? as usize);
    for line in lines {
        let mut words = Vec::new();
        for word in line.Words().ok()? {
            let bounds = Bounds::from_rect(word.BoundingRect().ok()?);
            if bounds.width() > 0.0 && bounds.height() > 0.0 {
                words.push(WordBox { text: word.Text().ok()?.to_string(), bounds });
            }
        }
        if let Some(bounds) = words.iter().map(|word| word.bounds).reduce(Bounds::union) {
            fragments.push(LineFragment { text: line.Text().ok()?.to_string(), bounds, words });
        }
    }
    Some(fragments)
}

fn render_fragments(fragments: &[LineFragment], mut repaired: bool) -> Option<String> {
    let mut text = String::new();
    for row in fragments.chunk_by(|a, b| a.is_nearby_on_same_row(b)) {
        let reversed = row.windows(2).any(|pair| pair[0].bounds.left > pair[1].bounds.left);
        let mut pieces: Vec<_> = row.iter().collect();
        if reversed {
            pieces.sort_by(|a, b| a.bounds.left.total_cmp(&b.bounds.left));
            repaired = true;
        }
        for (index, piece) in pieces.into_iter().enumerate() {
            let piece = piece.text.trim();
            let attach = reversed && index > 0 && piece.starts_with(closing_punctuation);
            if !text.is_empty() && !attach {
                text.push(' ');
            }
            text.push_str(piece);
        }
    }
    repaired.then(|| clean_ocr_text(&text))
}

pub fn recognize_regions(crops: &[Crop]) -> Result<String, String> {
    let mut parts = Vec::with_capacity(crops.len());
    for crop in crops {
        let text = recognize(crop)?;
        if !text.is_empty() {
            parts.push(text);
        }
    }
    Ok(parts.join(" "))
}

fn starts_with_isolated_comma(text: &str) -> bool {
    text.starts_with(", ") || text.starts_with("， ")
}

fn recover_mixed_prefix(english: &OcrResult, bitmap: &SoftwareBitmap) -> Option<(String, Bounds)> {
    let english_words = english.Lines().ok()?.GetAt(0).ok()?.Words().ok()?;
    let comma = english_words.GetAt(0).ok()?;
    if !matches!(comma.Text().ok()?.to_string().as_str(), "," | "，") {
        return None;
    }
    let boundary = comma.BoundingRect().ok()?.X;
    let anchor = english_words.GetAt(1).ok()?.BoundingRect().ok()?;
    let language = Language::CreateLanguage(&HSTRING::from("zh-Hans-CN")).ok()?;
    let chinese = OcrEngine::TryCreateFromLanguage(&language).ok()?;
    let result = chinese.RecognizeAsync(bitmap).ok()?.get().ok()?;
    let mut prefix_words = Vec::new();
    for line in result.Lines().ok()? {
        for word in line.Words().ok()? {
            let rect = word.BoundingRect().ok()?;
            let center_y = rect.Y + rect.Height * 0.5;
            if rect.X + rect.Width <= boundary
                && (anchor.Y..anchor.Y + anchor.Height).contains(&center_y)
            {
                prefix_words.push((rect.X, word.Text().ok()?.to_string()));
            }
        }
    }
    prefix_words.sort_by(|a, b| a.0.total_cmp(&b.0));
    let prefix = join_mixed_prefix(prefix_words.iter().map(|(_, text)| text.as_str()))?;
    Some((prefix, Bounds { left: 0.0, top: anchor.Y, right: boundary, bottom: anchor.Y + anchor.Height }))
}

fn is_han(ch: char) -> bool {
    matches!(ch, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{2fa1f}')
}

fn closing_punctuation(ch: char) -> bool {
    matches!(ch, ',' | '.' | '!' | '?' | ':' | ';' | ')' | ']' | '，' | '。' | '！' | '？' | '：' | '；' | '）' | '」')
}

fn join_mixed_prefix<'a>(words: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut text = String::new();
    for word in words {
        let word = word.trim();
        let Some(first) = word.chars().next() else { continue };
        if let Some(last) = text.chars().next_back() {
            if !(is_han(last) && is_han(first)) && !matches!(first, ',' | '，' | '.' | '。' | '!' | '！' | '?' | '？') {
                text.push(' ');
            }
        }
        text.push_str(word);
    }
    text.chars().any(is_han).then_some(text)
}

pub fn available_languages() -> Result<Vec<String>, String> {
    let _guard = ApartmentGuard::new()?;
    let langs = OcrEngine::AvailableRecognizerLanguages()
        .map_err(|e| format!("读取 Windows OCR 语言失败：{e}"))?;
    let mut out = Vec::new();
    let size = langs.Size().map_err(|e| format!("读取 OCR 语言数量失败：{e}"))?;
    for i in 0..size {
        if let Ok(lang) = langs.GetAt(i) {
            if let Ok(tag) = lang.LanguageTag() {
                out.push(tag.to_string());
            }
        }
    }
    Ok(out)
}

pub fn english_supported() -> bool {
    let _guard = match ApartmentGuard::new() {
        Ok(g) => g,
        Err(_) => return false,
    };
    let lang = match Language::CreateLanguage(&HSTRING::from("en-US")) {
        Ok(l) => l,
        Err(_) => return false,
    };
    OcrEngine::IsLanguageSupported(&lang).unwrap_or(false)
}

fn create_engine() -> Result<OcrEngine, String> {
    let en = Language::CreateLanguage(&HSTRING::from("en-US"))
        .map_err(|e| format!("创建 en-US 语言对象失败：{e}"))?;
    if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&en) {
        return Ok(engine);
    }
    OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
        "Windows OCR 没有可用的英文识别器。请在“设置 → 时间和语言 → 语言”中安装英语（美国）及 OCR 语言包后重试。"
            .to_string()
    })
}

pub fn clean_ocr_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_space = false;
    for ch in raw.chars() {
        let ch = if ch == '\r' || ch == '\n' || ch == '\t' {
            ' '
        } else {
            ch
        };
        if ch == ' ' {
            if !last_space && !out.is_empty() {
                out.push(' ');
            }
            last_space = true;
        } else if !ch.is_control() {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_string()
}

fn upscale_for_ocr(crop: &Crop) -> Crop {
    if crop.width <= 0 || crop.height <= 0 {
        return crop.clone();
    }
    let need = crop.width < 650 || crop.height < 110;
    if !need {
        return crop.clone();
    }
    let mut factor = 2;
    if crop.height < 55 {
        factor = 3;
    }
    while factor > 1
        && (crop.width * factor > 9_000 || crop.height * factor > 9_000)
    {
        factor -= 1;
    }
    if factor <= 1 {
        return crop.clone();
    }
    let w = crop.width * factor;
    let h = crop.height * factor;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let sy = y / factor;
        for x in 0..w {
            let sx = x / factor;
            let si = ((sy * crop.width + sx) * 4) as usize;
            let di = ((y * w + x) * 4) as usize;
            pixels[di..di + 4].copy_from_slice(&crop.pixels[si..si + 4]);
        }
    }
    Crop {
        width: w,
        height: h,
        pixels,
    }
}

fn border_background_color(crop: &Crop) -> [u8; 4] {
    if crop.width <= 0 || crop.height <= 0 || crop.pixels.len() < 4 {
        return [255, 255, 255, 255];
    }
    let mut bs = Vec::new();
    let mut gs = Vec::new();
    let mut rs = Vec::new();
    let mut push_pixel = |x: i32, y: i32| {
        let idx = ((y * crop.width + x) * 4) as usize;
        if idx + 3 < crop.pixels.len() {
            bs.push(crop.pixels[idx]);
            gs.push(crop.pixels[idx + 1]);
            rs.push(crop.pixels[idx + 2]);
        }
    };
    for x in 0..crop.width {
        push_pixel(x, 0);
        if crop.height > 1 {
            push_pixel(x, crop.height - 1);
        }
    }
    for y in 1..crop.height - 1 {
        push_pixel(0, y);
        if crop.width > 1 {
            push_pixel(crop.width - 1, y);
        }
    }
    let median = |vals: &mut Vec<u8>| -> u8 {
        if vals.is_empty() {
            return 255;
        }
        vals.sort_unstable();
        vals[vals.len() / 2]
    };
    [median(&mut bs), median(&mut gs), median(&mut rs), 255]
}

fn pad_with_border_color(crop: &Crop, pad: i32) -> Crop {
    if pad <= 0 || crop.width <= 0 || crop.height <= 0 {
        return crop.clone();
    }
    let bg = border_background_color(crop);
    let w = crop.width + pad * 2;
    let h = crop.height + pad * 2;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for px in pixels.chunks_exact_mut(4) {
        px.copy_from_slice(&bg);
    }
    let row_bytes = (crop.width * 4) as usize;
    for y in 0..crop.height {
        let src = (y * crop.width * 4) as usize;
        let dst = (((y + pad) * w + pad) * 4) as usize;
        pixels[dst..dst + row_bytes].copy_from_slice(&crop.pixels[src..src + row_bytes]);
    }
    Crop {
        width: w,
        height: h,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fragment(text: &str, left: f32, top: f32, right: f32, bottom: f32) -> LineFragment {
        LineFragment { text: text.into(), bounds: Bounds { left, top, right, bottom }, words: Vec::new() }
    }

    #[test]
    fn moves_a_split_prefix_before_closing_punctuation() {
        let fragments = [
            fragment("! Sweet, tangy, juicy, and perfect for", 175.0, 85.0, 982.0, 126.0),
            fragment("Plums", 40.0, 86.0, 172.0, 119.0),
            fragment("cooling off.", 38.0, 160.0, 288.0, 194.0),
        ];
        assert_eq!(
            render_fragments(&fragments, false).as_deref(),
            Some("Plums! Sweet, tangy, juicy, and perfect for cooling off.")
        );
    }

    #[test]
    fn preserves_recognizer_order_for_separate_rows_and_columns() {
        let fragments = [
            fragment("Right column", 450.0, 80.0, 540.0, 105.0),
            fragment("Left column", 35.0, 81.0, 150.0, 106.0),
            fragment("Next row", 32.0, 120.0, 140.0, 145.0),
        ];
        assert_eq!(render_fragments(&fragments, false), None);
    }

    #[test]
    fn cleans_line_breaks_and_spaces() {
        assert_eq!(clean_ocr_text("Hello\r\nWorld  !\t"), "Hello World !");
        assert_eq!(clean_ocr_text("  A\n\nB  "), "A B");
    }

    #[test]
    fn mixed_prefix_recovery_requires_an_isolated_comma_and_han_text() {
        assert!(starts_with_isolated_comma(", my apologies."));
        assert!(!starts_with_isolated_comma("Ah, my apologies."));
        assert_eq!(join_mixed_prefix(["Ah", "玩", "家id"].into_iter()).as_deref(), Some("Ah 玩家id"));
        assert_eq!(join_mixed_prefix(["Ah", ",", "玩家id"].into_iter()).as_deref(), Some("Ah, 玩家id"));
        assert_eq!(join_mixed_prefix(["Ah", "my"].into_iter()), None);
    }

    #[test]
    fn padding_uses_median_border_background_and_preserves_inner_pixels() {
        let bg = [180u8, 195, 210, 255];
        let ink = [40u8, 50, 60, 255];
        let mut pixels = vec![0u8; 4 * 4 * 4];
        for px in pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&bg);
        }
        // Put dark ink touching two border pixels and the interior
        for (x, y) in [(0, 1), (3, 2), (1, 1), (2, 2)] {
            let idx = (y * 4 + x) * 4;
            pixels[idx..idx + 4].copy_from_slice(&ink);
        }
        let crop = Crop { width: 4, height: 4, pixels };
        assert_eq!(border_background_color(&crop), bg);
        let padded = pad_with_border_color(&crop, 2);
        assert_eq!((padded.width, padded.height), (8, 8));
        assert_eq!(&padded.pixels[0..4], &bg);
        let inner = ((3 * 8 + 3) * 4) as usize;
        assert_eq!(&padded.pixels[inner..inner + 4], &ink);
    }
}
