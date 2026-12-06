use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HGDIOBJ,
    SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

#[derive(Clone, Debug)]
pub struct Capture {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// Top-down BGRA, alpha set to 255.
    pub pixels: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Crop {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct RegionCrop {
    pub rect: RECT,
    pub crop: Crop,
}

pub const MULTI_REGION_MAX_GAP: i32 = 36;
pub const SCREENSHOT_DIR_NAME: &str = "screenshots";

pub fn reading_order(regions: &mut [RECT]) {
    regions.sort_by_key(|rect| (rect.top, rect.left));
    let mut first = 0;
    while first < regions.len() {
        let line = regions[first];
        let middle = line.top + (line.bottom - line.top) / 2;
        let end = first + regions[first..].partition_point(|rect| rect.top <= middle);
        regions[first..end].sort_by_key(|rect| rect.left);
        first = end;
    }
}

pub fn place_translate_button(regions: &[RECT], last: RECT, released: POINT, work: RECT, size: SIZE, gap: i32) -> RECT {
    let width = size.cx.min(work.right - work.left);
    let height = size.cy.min(work.bottom - work.top);
    [
        (last.right + gap, released.y - height / 2),
        (released.x - width / 2, last.bottom + gap),
        (released.x - width / 2, last.top - height - gap),
        (last.left - width - gap, released.y - height / 2),
    ]
    .map(|(x, y)| {
        let left = x.clamp(work.left, work.right - width);
        let top = y.clamp(work.top, work.bottom - height);
        RECT { left, top, right: left + width, bottom: top + height }
    })
    .into_iter()
    .min_by_key(|button| {
        let overlap: i64 = regions.iter().map(|region| {
            let x = (button.right.min(region.right) - button.left.max(region.left)).max(0);
            let y = (button.bottom.min(region.bottom) - button.top.max(region.top)).max(0);
            i64::from(x) * i64::from(y)
        }).sum();
        let dx = (released.x - released.x.clamp(button.left, button.right)).abs();
        let dy = (released.y - released.y.clamp(button.top, button.bottom)).abs();
        (overlap, dx + dy)
    })
    .unwrap()
}

pub fn encode_regions(crops: &[Crop]) -> Result<Vec<u8>, String> {
    if let [crop] = crops {
        return encode_png(crop);
    }
    const GAP: usize = 8;
    const MAX_BYTES: usize = 128 * 1024 * 1024;
    let width = crops.iter().map(|crop| crop.width as usize).max().unwrap_or(0);
    let height = crops.iter().map(|crop| crop.height as usize + GAP).sum::<usize>().saturating_sub(GAP);
    let size = width.saturating_mul(height).saturating_mul(4);
    if size == 0 || size > MAX_BYTES {
        return Err("拼接的截图尺寸无效或过大，请缩小选区。".into());
    }
    let mut pixels = vec![255; size];
    let mut row = 0;
    for crop in crops {
        let start = row * width * 4;
        let end = start + crop.height as usize * width * 4;
        for (dst, src) in pixels[start..end].chunks_exact_mut(width * 4)
            .zip(crop.pixels.chunks_exact(crop.width as usize * 4))
        {
            dst[..src.len()].copy_from_slice(src);
        }
        row += crop.height as usize + GAP;
    }
    encode_png(&Crop { width: width as i32, height: height as i32, pixels })
}

fn compress_axis(intervals: &[(i32, i32)], max_gap: i32) -> (i32, Vec<(i32, i32, i32)>) {
    let mut sorted: Vec<(i32, i32)> = intervals.iter().copied().filter(|(a, b)| b > a).collect();
    if sorted.is_empty() {
        return (0, Vec::new());
    }
    sorted.sort_by_key(|&(start, end)| (start, end));
    let mut merged: Vec<(i32, i32)> = Vec::with_capacity(sorted.len());
    for (start, end) in sorted {
        if let Some(last) = merged.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged.push((start, end));
    }
    let cap = max_gap.max(0);
    let mut mapped = Vec::with_capacity(merged.len());
    let mut cursor = 0i32;
    for (idx, &(start, end)) in merged.iter().enumerate() {
        if idx > 0 {
            let gap = (start - merged[idx - 1].1).max(0).min(cap);
            cursor = cursor.saturating_add(gap);
        }
        mapped.push((start, end, cursor));
        cursor = cursor.saturating_add(end - start);
    }
    (cursor, mapped)
}

fn map_axis(segments: &[(i32, i32, i32)], value: i32) -> i32 {
    for &(start, end, dst) in segments {
        if value >= start && value <= end {
            return dst + (value - start);
        }
    }
    0
}

/// 将多选区按原始屏幕相对位置合成到透明底 RGBA PNG 中：
/// 被选区覆盖的 X/Y 区间 1:1 保持原像素，纯空白通道超过 `max_gap` 时折叠到 `max_gap`。
pub fn encode_positioned_regions(regions: &[RegionCrop], max_gap: i32) -> Result<Vec<u8>, String> {
    if regions.is_empty() {
        return Err("选区为空，无法生成截图。".into());
    }
    if let [only] = regions {
        return encode_png(&only.crop);
    }
    const MAX_BYTES: usize = 128 * 1024 * 1024;
    let x_intervals: Vec<(i32, i32)> = regions
        .iter()
        .map(|r| (r.rect.left, r.rect.left + r.crop.width))
        .collect();
    let y_intervals: Vec<(i32, i32)> = regions
        .iter()
        .map(|r| (r.rect.top, r.rect.top + r.crop.height))
        .collect();
    let (width, x_segs) = compress_axis(&x_intervals, max_gap);
    let (height, y_segs) = compress_axis(&y_intervals, max_gap);
    let byte_len = (width.max(0) as usize)
        .checked_mul(height.max(0) as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "合成截图尺寸溢出，请缩小选区。".to_string())?;
    if byte_len == 0 || byte_len > MAX_BYTES {
        return Err("合成的截图尺寸无效或过大，请缩小选区。".into());
    }
    // 全 0 即完全透明底图 (RGBA = 0, 0, 0, 0)
    let mut rgba = vec![0u8; byte_len];
    let canvas_w = width as usize;
    for region in regions {
        let dx = map_axis(&x_segs, region.rect.left) as usize;
        let dy = map_axis(&y_segs, region.rect.top) as usize;
        let cw = region.crop.width as usize;
        let ch = region.crop.height as usize;
        for row in 0..ch {
            let dst_row = (dy + row) * canvas_w + dx;
            let src_row = row * cw;
            for col in 0..cw {
                let si = (src_row + col) * 4;
                let di = (dst_row + col) * 4;
                rgba[di] = region.crop.pixels[si + 2];
                rgba[di + 1] = region.crop.pixels[si + 1];
                rgba[di + 2] = region.crop.pixels[si];
                rgba[di + 3] = 255;
            }
        }
    }
    encode_rgba_png(width, height, &rgba)
}

pub fn save_screenshot(
    data_dir: &Path,
    png: &[u8],
    seq: u64,
    keep: u16,
) -> Result<Option<String>, String> {
    if keep == 0 {
        return Ok(None);
    }
    let dir = data_dir.join(SCREENSHOT_DIR_NAME);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建截图目录失败：{e}"))?;
    let time_str = crate::util::format_local_time(crate::util::now_unix());
    let slug: String = time_str
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    let stem = if slug.len() >= 14 {
        format!("{}-{}-{seq:04}", &slug[..8], &slug[8..14])
    } else {
        format!("{}-{seq:04}", crate::util::now_unix())
    };
    let mut name = format!("{stem}.png");
    let mut path = dir.join(&name);
    let mut suffix = 1u32;
    while path.exists() {
        name = format!("{stem}-{suffix}.png");
        path = dir.join(&name);
        suffix += 1;
    }
    std::fs::write(&path, png).map_err(|e| format!("保存截图失败：{e}"))?;
    let _ = prune_screenshots(data_dir, keep);
    Ok(Some(format!("{SCREENSHOT_DIR_NAME}/{name}")))
}

pub fn prune_screenshots(data_dir: &Path, keep: u16) -> Result<(), String> {
    if keep == 0 {
        return Ok(());
    }
    let dir = data_dir.join(SCREENSHOT_DIR_NAME);
    if !dir.is_dir() {
        return Ok(());
    }
    let mut files: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(&dir)
        .map_err(|e| format!("读取截图目录失败：{e}"))?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            (path.is_file() && name.to_ascii_lowercase().ends_with(".png")).then_some((name, path))
        })
        .collect();
    if files.len() <= keep as usize {
        return Ok(());
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in files.into_iter().skip(keep as usize) {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

impl Capture {
    pub fn crop(&self, screen_rect: RECT) -> Option<Crop> {
        let mut left = screen_rect.left.max(self.x);
        let mut top = screen_rect.top.max(self.y);
        let mut right = screen_rect.right.min(self.x + self.width);
        let mut bottom = screen_rect.bottom.min(self.y + self.height);
        if right <= left || bottom <= top {
            return None;
        }
        left -= self.x;
        top -= self.y;
        right -= self.x;
        bottom -= self.y;
        let w = right - left;
        let h = bottom - top;
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h {
            let start = (((top + row) * self.width + left) * 4) as usize;
            let end = start + (w * 4) as usize;
            out.extend_from_slice(&self.pixels[start..end]);
        }
        Some(Crop {
            width: w,
            height: h,
            pixels: out,
        })
    }

    /// Crop to a screen rectangle and encode as PNG.
    pub fn crop_png(&self, screen_rect: RECT) -> Result<Vec<u8>, String> {
        let crop = self
            .crop(screen_rect)
            .ok_or_else(|| "选区超出截图范围，请重新框选。".to_string())?;
        encode_png(&crop)
    }
}

pub fn capture_virtual_screen() -> Result<Capture, String> {
    let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if width <= 0 || height <= 0 {
        return Err("无法读取屏幕尺寸。".to_string());
    }
    let byte_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "屏幕尺寸过大，无法截图。".to_string())?;

    unsafe {
        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return Err("无法获取屏幕画面（GetDC 失败）。".to_string());
        }
        let result = (|| -> Result<Vec<u8>, String> {
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_invalid() {
                return Err("无法创建截图缓冲区。".to_string());
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    biSizeImage: byte_len as u32,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                ..Default::default()
            };
            let bitmap = CreateDIBSection(mem_dc, &bi, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|e| format!("创建截图画布失败：{e}"))?;
            let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
            let rop = windows::Win32::Graphics::Gdi::ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0);
            let blt = BitBlt(mem_dc, 0, 0, width, height, screen_dc, x, y, rop);
            let pixels = if blt.is_ok() && !bits.is_null() {
                let slice = std::slice::from_raw_parts(bits as *const u8, byte_len);
                let mut v = slice.to_vec();
                // Screen captures often leave the alpha byte at zero. Force opaque.
                for px in v.chunks_exact_mut(4) {
                    px[3] = 255;
                }
                Ok(v)
            } else {
                Err("截取屏幕失败，可能被独占全屏或安全桌面阻止。".to_string())
            };
            SelectObject(mem_dc, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(mem_dc);
            pixels
        })();
        let _ = ReleaseDC(HWND::default(), screen_dc);
        result.map(|pixels| Capture {
            x,
            y,
            width,
            height,
            pixels,
        })
    }
}

pub fn encode_png(crop: &Crop) -> Result<Vec<u8>, String> {
    let mut rgba = Vec::with_capacity((crop.width * crop.height * 4) as usize);
    for px in crop.pixels.chunks_exact(4) {
        rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
    }
    encode_rgba_png(crop.width, crop.height, &rgba)
}

pub fn encode_premultiplied_bgra_png(width: i32, height: i32, pixels: &[u8]) -> Result<Vec<u8>, String> {
    let mut rgba = Vec::with_capacity(pixels.len());
    for pixel in pixels.chunks_exact(4) {
        let alpha = u32::from(pixel[3]);
        if alpha == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let straight = |channel: u8| ((u32::from(channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            rgba.extend_from_slice(&[straight(pixel[2]), straight(pixel[1]), straight(pixel[0]), pixel[3]]);
        }
    }
    encode_rgba_png(width, height, &rgba)
}

fn encode_rgba_png(width: i32, height: i32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("编码截图失败：{e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("编码截图失败：{e}"))?;
    }
    Ok(out)
}

pub fn load_png(path: &Path) -> Result<Crop, String> {
    let decoder = png::Decoder::new(
        std::fs::File::open(path).map_err(|e| format!("打开 PNG 失败：{e}"))?,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("读取 PNG 失败：{e}"))?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("解码 PNG 失败：{e}"))?;
    let bytes = &buf[..info.buffer_size()];
    let mut bgra = Vec::with_capacity((info.width * info.height * 4) as usize);
    match info.color_type {
        png::ColorType::Rgba => {
            for px in bytes.chunks_exact(4) {
                bgra.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
        png::ColorType::Rgb => {
            for px in bytes.chunks_exact(3) {
                bgra.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
        png::ColorType::Grayscale => {
            for px in bytes {
                bgra.extend_from_slice(&[*px, *px, *px, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in bytes.chunks_exact(2) {
                bgra.extend_from_slice(&[px[0], px[0], px[0], 255]);
            }
        }
        png::ColorType::Indexed => {
            return Err("暂不支持索引色 PNG。".to_string());
        }
    }
    Ok(Crop {
        width: info.width as i32,
        height: info.height as i32,
        pixels: bgra,
    })
}

#[allow(dead_code)]
fn _rect_type_anchor(_: RECT) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_independently_drawn_regions_by_line_then_column() {
        let lower = RECT { left: 12, top: 34, right: 52, bottom: 50 };
        let upper_left = RECT { left: 12, top: 11, right: 52, bottom: 26 };
        let upper_right = RECT { left: 60, top: 9, right: 110, bottom: 28 };
        let mut regions = [lower, upper_right, upper_left];
        reading_order(&mut regions);
        assert_eq!(regions, [upper_left, upper_right, lower]);
    }

    #[test]
    fn encodes_only_selected_pixels_in_reading_order() {
        let first = Crop { width: 2, height: 1, pixels: [3, 2, 1, 255].repeat(2) };
        let second = Crop { width: 1, height: 1, pixels: vec![6, 5, 4, 255] };
        let png = encode_regions(&[first, second]).unwrap();
        let mut reader = png::Decoder::new(png.as_slice()).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size()];
        let image = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((image.width, image.height), (2, 10));
        assert_eq!(&pixels[..8], &[1, 2, 3, 255, 1, 2, 3, 255]);
        assert!(pixels[8..72].iter().all(|&value| value == 255));
        assert_eq!(&pixels[72..80], &[4, 5, 6, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn translate_button_stays_near_the_last_box_and_off_previous_boxes() {
        let work = RECT { left: 0, top: 0, right: 1200, bottom: 800 };
        let size = SIZE { cx: 80, cy: 32 };
        let last = RECT { left: 600, top: 620, right: 820, bottom: 660 };
        let released = POINT { x: 820, y: 660 };
        let button = place_translate_button(&[last], last, released, work, size, 8);
        assert_eq!((button.left, button.top), (828, 644));

        let last = RECT { left: 930, top: 750, right: 1200, bottom: 800 };
        let previous = RECT { left: 800, top: 740, right: 928, bottom: 800 };
        let released = POINT { x: 1199, y: 799 };
        let button = place_translate_button(&[previous, last], last, released, work, size, 8);
        assert_eq!((button.right, button.bottom), (1200, 742));
    }

    #[test]
    fn crop_clamps_to_capture() {
        let cap = Capture {
            x: 10,
            y: 20,
            width: 4,
            height: 3,
            pixels: vec![7u8; 4 * 3 * 4],
        };
        let c = cap
            .crop(RECT {
                left: 8,
                top: 19,
                right: 13,
                bottom: 22,
            })
            .unwrap();
        assert_eq!(c.width, 3);
        assert_eq!(c.height, 2);
        assert_eq!(c.pixels.len(), 3 * 2 * 4);
    }

    #[test]
    fn empty_crop_rejected() {
        let cap = Capture {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            pixels: vec![0; 4],
        };
        assert!(cap
            .crop(RECT {
                left: 2,
                top: 2,
                right: 3,
                bottom: 3
            })
            .is_none());
    }

    #[test]
    fn positioned_regions_compress_only_empty_bands_on_transparent_canvas() {
        let make_region = |left, top, w, h, bgr: [u8; 3]| RegionCrop {
            rect: RECT { left, top, right: left + w, bottom: top + h },
            crop: Crop { width: w, height: h, pixels: [bgr[0], bgr[1], bgr[2], 0].repeat((w * h) as usize) },
        };
        // Far diagonal regions: gapX = 1380 -> 36, gapY = 790 -> 36
        let r1 = make_region(100, 100, 20, 10, [30, 20, 10]); // RGB(10, 20, 30)
        let r2 = make_region(1500, 900, 20, 10, [60, 50, 40]); // RGB(40, 50, 60)
        let png = encode_positioned_regions(&[r1, r2], MULTI_REGION_MAX_GAP).unwrap();
        let mut reader = png::Decoder::new(png.as_slice()).read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (76, 56));
        let px = |x: usize, y: usize| &buf[(y * info.width as usize + x) * 4..(y * info.width as usize + x) * 4 + 4];
        // Region 1 at (0, 0) opaque RGB(10,20,30)
        assert_eq!(px(0, 0), &[10, 20, 30, 255]);
        assert_eq!(px(19, 9), &[10, 20, 30, 255]);
        // Empty band transparent
        assert_eq!(px(25, 25), &[0, 0, 0, 0]);
        assert_eq!(px(70, 5), &[0, 0, 0, 0]);
        // Region 2 at (56, 46) opaque RGB(40,50,60)
        assert_eq!(px(56, 46), &[40, 50, 60, 255]);
        assert_eq!(px(75, 55), &[40, 50, 60, 255]);

        // Near regions (gap <= 36) preserve exact original relative gap
        let a = make_region(10, 10, 10, 10, [1, 2, 3]);
        let b = make_region(32, 10, 10, 10, [4, 5, 6]); // gapX = 12 <= 36, same row
        let png_near = encode_positioned_regions(&[a, b], MULTI_REGION_MAX_GAP).unwrap();
        let mut reader = png::Decoder::new(png_near.as_slice()).read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (32, 10));
    }

    #[test]
    fn saves_and_prunes_recent_screenshots() {
        let dir = std::env::temp_dir().join(format!("screenword-shots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dummy = encode_png(&Crop { width: 1, height: 1, pixels: vec![1, 2, 3, 255] }).unwrap();
        assert_eq!(save_screenshot(&dir, &dummy, 1, 0).unwrap(), None);
        assert!(!dir.join(SCREENSHOT_DIR_NAME).exists());

        for seq in 1..=5 {
            let rel = save_screenshot(&dir, &dummy, seq, 3).unwrap().unwrap();
            assert!(rel.starts_with("screenshots/"));
        }
        let mut kept: Vec<_> = std::fs::read_dir(dir.join(SCREENSHOT_DIR_NAME))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        kept.sort();
        assert_eq!(kept.len(), 3);
        assert!(kept[0].ends_with("-0003.png"));
        assert!(kept[2].ends_with("-0005.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

