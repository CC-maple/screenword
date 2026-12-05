use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::{HWND, RECT};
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
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, crop.width as u32, crop.height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("编码截图失败：{e}"))?;
        writer
            .write_image_data(&rgba)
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
}

