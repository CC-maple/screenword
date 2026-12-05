use std::ffi::c_void;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

pub const WIDTH: i32 = 354;
pub const HEADER: i32 = 34;
pub const ACTIONS: i32 = 74;
pub const MENU: i32 = 29;

#[derive(Default)]
pub struct Card {
    pub status: String,
    pub source: String,
    pub translation: String,
    pub transparency: u8,
    pub scroll: i32,
    pub rendered_width: i32,
    scroll_limit: i32,
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pixels: *mut u8,
    size: SIZE,
}

impl Surface {
    unsafe fn new(dc: HDC, size: SIZE) -> windows::core::Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels: *mut c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, None, 0)?;
        let old = SelectObject(dc, HGDIOBJ(bitmap.0));
        Ok(Self { dc, bitmap, old, pixels: pixels.cast(), size })
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

unsafe fn draw_text(hdc: HDC, text: &str, font: HFONT, rect: &mut RECT, flags: DRAW_TEXT_FORMAT) {
    if text.is_empty() {
        return;
    }
    let old = SelectObject(hdc, HGDIOBJ(font.0));
    let mut units: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(hdc, &mut units, rect, flags | DT_NOPREFIX);
    SelectObject(hdc, old);
}

unsafe fn text_height(hdc: HDC, text: &str, font: HFONT, width: i32) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let mut rect = RECT { right: width, ..Default::default() };
    draw_text(hdc, text, font, &mut rect, DT_CALCRECT | DT_WORDBREAK);
    rect.bottom
}

unsafe fn text_width(hdc: HDC, text: &str, font: HFONT) -> i32 {
    let mut rect = RECT::default();
    draw_text(hdc, text, font, &mut rect, DT_CALCRECT | DT_SINGLELINE);
    rect.right
}

pub fn avoid(selection: RECT, window: RECT, area: RECT, gap: i32) -> POINT {
    let width = window.right - window.left;
    let height = window.bottom - window.top;
    let point = |x: i32, y: i32| POINT {
        x: x.clamp(area.left, (area.right - width).max(area.left)),
        y: y.clamp(area.top, (area.bottom - height).max(area.top)),
    };
    let overlap = |at: &POINT| {
        let x = (at.x + width).min(selection.right) - at.x.max(selection.left);
        let y = (at.y + height).min(selection.bottom) - at.y.max(selection.top);
        i64::from(x.max(0)) * i64::from(y.max(0))
    };
    let current = point(window.left, window.top);
    if overlap(&current) == 0 {
        return current;
    }
    [
        point(selection.right + gap, selection.top),
        point(selection.left - width - gap, selection.top),
        point(selection.left, selection.bottom + gap),
        point(selection.left, selection.top - height - gap),
        current,
    ]
    .into_iter()
    .min_by_key(overlap)
    .unwrap_or(current)
}

impl Card {
    pub fn scroll_by(&mut self, pixels: i32) {
        self.scroll = (self.scroll + pixels).clamp(0, self.scroll_limit);
    }

    unsafe fn paint(
        &mut self,
        dpi: u32,
        fonts: [HFONT; 3],
        translucent: bool,
    ) -> windows::core::Result<Surface> {
        let [small, source_font, translation_font] = fonts;
        let s = |px: i32| (px * dpi as i32 + 48) / 96;
        let left = s(14);
        let header = s(HEADER);
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return Err(windows::core::Error::from_win32());
        }
        let busy_text = self.source.is_empty()
            && (self.status.starts_with("正在") || self.status.starts_with("识别完成"));
        let translation = if busy_text { &self.status } else { &self.translation };
        let notice = match self.status.as_str() {
            text if text.starts_with("已复制") || text.starts_with("复制失败") || text.contains("可复制") => text,
            text if text == "查词失败" || text.starts_with("托盘图标暂不可用") => text,
            text if text.contains("历史保存失败") => text,
            _ => "",
        };
        let source_width = text_width(dc, &self.source, source_font) + left + s(ACTIONS);
        let body_width = text_width(dc, translation, translation_font) + 2 * left;
        let width = source_width.max(body_width).clamp(s(226), s(WIDTH));
        self.rendered_width = width;
        let right = width - left;
        let source_right = width - s(ACTIONS);
        let src_height = text_height(dc, &self.source, source_font, source_right - left);
        let translation_right = if src_height == 0 { source_right } else { right };
        let zh_height = text_height(dc, translation, translation_font, translation_right - left);
        let note_height = text_height(dc, notice, small, right - left);
        let gap = if src_height > 0 && zh_height > 0 {
            (header - s(10) - src_height).max(s(4))
        } else {
            0
        };
        let notice_gap = if note_height > 0 { s(5) } else { 0 };
        let full_height = src_height + gap + zh_height + notice_gap + note_height + s(22);
        let height = full_height.clamp(s(45), s(268));
        self.scroll_limit = (full_height - height).max(0);
        self.scroll = self.scroll.clamp(0, self.scroll_limit);
        let size = SIZE { cx: width, cy: height };
        let surface = Surface::new(dc, size).inspect_err(|_| {
            let _ = DeleteDC(dc);
        })?;
        let pixel_count = (width * height * 4) as usize;
        std::ptr::write_bytes(surface.pixels, 0, pixel_count);
        let _ = SetBkMode(dc, TRANSPARENT);
        let _ = SetTextColor(dc, COLORREF(0xffffff));
        let single = DT_SINGLELINE | DT_VCENTER;
        for (text, start, end) in [("复制", ACTIONS, MENU), ("⋯", MENU, 5)] {
            let mut rect = RECT { left: width - s(start), top: 0, right: width - s(end), bottom: header };
            draw_text(dc, text, small, &mut rect, single | DT_CENTER);
        }
        let _ = IntersectClipRect(dc, left, s(7), right, height - s(8));
        let _ = ExcludeClipRect(dc, source_right, 0, width, header);
        let source_y = s(10) - self.scroll;
        let mut source = RECT { left, top: source_y, right: source_right, bottom: source_y + src_height };
        draw_text(dc, &self.source, source_font, &mut source, DT_WORDBREAK);
        let translation_y = source_y + src_height + gap;
        let mut body = RECT { left, top: translation_y, right: translation_right, bottom: translation_y + zh_height };
        draw_text(dc, translation, translation_font, &mut body, DT_WORDBREAK);
        let note_y = translation_y + zh_height + notice_gap;
        let mut note = RECT { left, top: note_y, right, bottom: note_y + note_height };
        draw_text(dc, notice, small, &mut note, DT_WORDBREAK);
        let _ = SelectClipRgn(dc, None);
        let _ = GdiFlush();

        let pixels = std::slice::from_raw_parts_mut(surface.pixels, pixel_count);
        let panel = if translucent { (100 - u32::from(self.transparency)) * 255 / 100 } else { 255 };
        let radius = s(11);
        for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            let x = i as i32 % width;
            let y = i as i32 / width;
            let dx = (radius - x).max(x - (width - radius - 1)).max(0);
            let dy = (radius - y).max(y - (height - radius - 1)).max(0);
            if dx * dx + dy * dy > radius * radius {
                pixel.fill(0);
                continue;
            }
            let ink = u32::from(pixel[1]);
            let remaining = (255 - ink) * panel / 255;
            pixel[0] = (ink + remaining * 38 / 255) as u8;
            pixel[1] = (ink + remaining * 27 / 255) as u8;
            pixel[2] = (ink + remaining * 19 / 255) as u8;
            pixel[3] = (ink + remaining) as u8;
        }
        Ok(surface)
    }

    pub unsafe fn render(
        &mut self, hwnd: HWND, target: Option<HDC>, dpi: u32, fonts: [HFONT; 3],
    ) -> windows::core::Result<()> {
        let surface = self.paint(dpi, fonts, target.is_none())?;
        if let Some(target) = target {
            BitBlt(target, 0, 0, surface.size.cx, surface.size.cy, surface.dc, 0, 0, SRCCOPY)
        } else {
            let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: 1 };
            UpdateLayeredWindow(hwnd, None, None, Some(&surface.size), surface.dc, Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA)
        }
    }

    pub unsafe fn snapshot(&mut self, dpi: u32, fonts: [HFONT; 3]) -> Result<Vec<u8>, String> {
        let surface = self.paint(dpi, fonts, false).map_err(|e| format!("绘制截图失败：{e}"))?;
        let SIZE { cx: width, cy: height } = surface.size;
        let mut pixels = std::slice::from_raw_parts(surface.pixels, (width * height * 4) as usize).to_vec();
        for px in pixels.chunks_exact_mut(4) {
            px[3] = 255;
        }
        screenword::capture::encode_png(&screenword::capture::Crop { width, height, pixels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn card_keeps_a_position_that_leaves_the_selection_clear() {
        let point = avoid(rect(100, 150, 480, 205), rect(630, 320, 900, 440), rect(0, 0, 1000, 700), 12);
        assert_eq!((point.x, point.y), (630, 320));
    }

    #[test]
    fn card_moves_away_from_the_original_near_a_monitor_edge() {
        let selection = rect(650, 550, 960, 612);
        let point = avoid(selection, rect(700, 560, 970, 680), rect(0, 0, 1000, 700), 12);
        assert!(point.x + 270 <= selection.left || point.y + 120 <= selection.top);
        assert!((0..=730).contains(&point.x) && (0..=580).contains(&point.y));
    }
}
