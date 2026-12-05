use crate::capture::Crop;
use std::cell::Cell;
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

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
    Ok(clean_ocr_text(&raw))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_line_breaks_and_spaces() {
        assert_eq!(clean_ocr_text("Hello\r\nWorld  !\t"), "Hello World !");
        assert_eq!(clean_ocr_text("  A\n\nB  "), "A B");
    }
}
