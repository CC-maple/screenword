use crate::theme;
use std::collections::HashSet;
use std::ffi::c_void;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

pub const MIN_WIDTH: i32 = 116;
pub const MIN_HEIGHT: i32 = 66;
pub const HEADER: i32 = 30;
const DRAWER_MIN_WIDTH: i32 = 268;
const DRAWER_FULL_HEIGHT: i32 = 76;

#[derive(Clone, Copy)]
pub struct Fonts {
    pub small: HFONT,
    pub source: HFONT,
    pub source_cjk: HFONT,
    pub translation: HFONT,
    pub icons: HFONT,
}

#[derive(Clone, Copy)]
pub struct Layout {
    pub max_width: i32,
    pub fixed_area: Option<RECT>,
    pub pinned: bool,
    pub preview: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Pin,
    Copy,
    More,
}

impl Action {
    const ALL: [Self; 3] = [Self::Pin, Self::Copy, Self::More];

    fn bounds(self, width: i32, dpi: u32) -> RECT {
        let right = width - crate::scale_px(dpi, 8 + 27 * (2 - self as i32));
        RECT {
            left: width - crate::scale_px(dpi, 8 + 27 * (3 - self as i32)),
            top: 0,
            right,
            bottom: crate::scale_px(dpi, HEADER),
        }
    }

    pub fn at(point: POINT, width: i32, dpi: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|action| {
            let rect = action.bounds(width, dpi);
            (rect.left..rect.right).contains(&point.x) && (rect.top..rect.bottom).contains(&point.y)
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    CopySource,
    CopyTranslation,
    RetryImage,
    History,
    Settings,
    Hide,
    Exit,
}

impl MenuItem {
    fn label(self) -> &'static str {
        match self {
            Self::CopySource => "复制原文",
            Self::CopyTranslation => "复制释义",
            Self::RetryImage => "截图重译",
            Self::History => "历史",
            Self::Settings => "设置",
            Self::Hide => "隐藏",
            Self::Exit => "退出",
        }
    }
}

#[derive(Default)]
pub struct Card {
    pub status: String,
    pub source: String,
    pub translation: String,
    pub transparency: u8,
    pub scroll: i32,
    pub rendered_width: i32,
    pub can_copy_translation: bool,
    pub can_retry_image: bool,
    pub menu_open: bool,
    pub menu_progress: f32,
    pub hovered_action: Option<Action>,
    pub hovered_menu: Option<MenuItem>,
    scroll_limit: i32,
    menu_rects: Vec<(MenuItem, RECT, bool)>,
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
    text_bounds(hdc, text, font, width).bottom
}

unsafe fn text_bounds(hdc: HDC, text: &str, font: HFONT, width: i32) -> RECT {
    if text.is_empty() {
        return RECT::default();
    }
    let mut rect = RECT { right: width, ..Default::default() };
    draw_text(hdc, text, font, &mut rect, DT_CALCRECT | DT_WORDBREAK);
    rect
}

unsafe fn text_width(hdc: HDC, text: &str, font: HFONT) -> i32 {
    text.split(['\r', '\n'])
        .map(|line| {
            let mut rect = RECT::default();
            draw_text(hdc, line.trim_end_matches([' ', '\t']), font, &mut rect, DT_CALCRECT | DT_SINGLELINE);
            rect.right
        })
        .max()
        .unwrap_or(0)
}

struct SourceText<'a> {
    text: &'a str,
    font: HFONT,
    compact: Option<CompactLines>,
}

struct CompactLines {
    native: TEXTMETRICW,
    baseline: i32,
    height: i32,
}

#[derive(Default)]
struct SourceLayout {
    bounds: RECT,
    lines: Vec<Vec<u16>>,
}

impl<'a> SourceText<'a> {
    unsafe fn new(dc: HDC, text: &'a str, fonts: Fonts, dpi: u32) -> Self {
        match theme::covered_glyphs(dc, fonts.source, text) {
            Some(glyphs) => Self {
                text,
                font: fonts.source,
                compact: CompactLines::new(dc, fonts.source, glyphs, dpi),
            },
            None => Self { text, font: fonts.source_cjk, compact: None },
        }
    }

    unsafe fn layout(&self, dc: HDC, width: i32) -> SourceLayout {
        let Some(metrics) = &self.compact else {
            return SourceLayout { bounds: text_bounds(dc, self.text, self.font, width), lines: Vec::new() };
        };
        let mut layout = SourceLayout::default();
        let mut units: Vec<u16> = self.text.encode_utf16().collect();
        let mut remaining = units.as_mut_slice();
        let saved = SaveDC(dc);
        SelectObject(dc, HGDIOBJ(self.font.0));
        // Ask GDI how many characters fit in one native line with output clipped away.
        let _ = IntersectClipRect(dc, 0, 0, 0, 0);
        while !remaining.is_empty() {
            let mut rect = RECT { right: width, bottom: metrics.native.tmHeight, ..Default::default() };
            let mut params = DRAWTEXTPARAMS { cbSize: std::mem::size_of::<DRAWTEXTPARAMS>() as u32, ..Default::default() };
            DrawTextExW(dc, remaining, &mut rect, DT_EDITCONTROL | DT_WORDBREAK | DT_NOPREFIX, Some(&mut params));
            let (line, rest) = remaining.split_at_mut((params.uiLengthDrawn as usize).max(1));
            remaining = rest;
            let end = line.iter().rposition(|&unit| !matches!(unit, 9 | 10 | 13 | 32))
                .map_or(0, |index| index + 1);
            let line = &mut line[..end];
            let mut bounds = RECT::default();
            if !line.is_empty() {
                DrawTextW(dc, line, &mut bounds, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            }
            layout.bounds.right = layout.bounds.right.max(bounds.right);
            layout.bounds.bottom += metrics.height;
            layout.lines.push(line.to_vec());
        }
        let _ = RestoreDC(dc, saved);
        layout
    }

    unsafe fn draw(&self, dc: HDC, rect: &mut RECT, layout: &mut SourceLayout) {
        let Some(metrics) = &self.compact else {
            draw_text(dc, self.text, self.font, rect, DT_WORDBREAK);
            return;
        };
        let old = SelectObject(dc, HGDIOBJ(self.font.0));
        let mut line_rect = *rect;
        line_rect.top += metrics.baseline - metrics.native.tmAscent;
        for line in &mut layout.lines {
            if !line.is_empty() {
                DrawTextW(dc, line, &mut line_rect, DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP);
            }
            line_rect.top += metrics.height;
        }
        SelectObject(dc, old);
    }
}

impl CompactLines {
    unsafe fn new(dc: HDC, font: HFONT, glyphs: Vec<u16>, dpi: u32) -> Option<Self> {
        let old = SelectObject(dc, HGDIOBJ(font.0));
        let mut native = TEXTMETRICW::default();
        let measured = GetTextMetricsW(dc, &mut native).as_bool();
        let target = crate::scale_px(dpi, 21);
        let compact = if measured && native.tmHeight > target {
            let mut baseline = crate::scale_px(dpi, 15);
            let mut descent = target - baseline;
            let identity = MAT2 {
                eM11: FIXED { value: 1, fract: 0 },
                eM22: FIXED { value: 1, fract: 0 },
                ..Default::default()
            };
            let format = GET_GLYPH_OUTLINE_FORMAT(GGO_METRICS.0 | GGO_GLYPH_INDEX.0);
            // Keep the compact rhythm for Latin text, with room for any taller glyphs it uses.
            for glyph in glyphs.into_iter().collect::<HashSet<_>>() {
                let mut ink = GLYPHMETRICS::default();
                let result = GetGlyphOutlineW(dc, u32::from(glyph), format, &mut ink, 0, None, &identity);
                if result != u32::MAX {
                    baseline = baseline.max(ink.gmptGlyphOrigin.y + 1);
                    descent = descent.max(ink.gmBlackBoxY as i32 - ink.gmptGlyphOrigin.y + 1);
                }
            }
            Some(Self { native, baseline, height: baseline + descent })
        } else {
            None
        };
        SelectObject(dc, old);
        compact
    }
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

pub fn fixed_area(anchor: POINT, work: RECT, minimum: SIZE) -> RECT {
    RECT {
        left: anchor.x.clamp(work.left, (work.right - minimum.cx).max(work.left)),
        top: anchor.y.clamp(work.top, (work.bottom - minimum.cy).max(work.top)),
        right: work.right,
        bottom: work.bottom,
    }
}

fn rounded_coverage(x: i32, y: i32, width: i32, height: i32, radius: i32) -> u32 {
    let from_left_or_right = x.min(width - 1 - x);
    let from_top_or_bottom = y.min(height - 1 - y);
    if from_left_or_right >= radius || from_top_or_bottom >= radius {
        return 255;
    }
    let dx = (radius - from_left_or_right) as f32 - 0.5;
    let dy = (radius - from_top_or_bottom) as f32 - 0.5;
    let coverage = (radius as f32 + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
    (coverage * 255.0).round() as u32
}

#[inline]
fn rgb(color: COLORREF) -> (f32, f32, f32) {
    ((color.0 & 255) as f32, ((color.0 >> 8) & 255) as f32, ((color.0 >> 16) & 255) as f32)
}

#[inline]
fn blend_premul(dst: &mut [u8], color: COLORREF, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let (r, g, b) = rgb(color);
    let a = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    dst[0] = (b * a + dst[0] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[1] = (g * a + dst[1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[2] = (r * a + dst[2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[3] = (255.0 * a + dst[3] as f32 * inv).round().clamp(0.0, 255.0) as u8;
}

fn draw_pill_premul(
    pixels: &mut [u8],
    width: i32,
    height: i32,
    rect: RECT,
    fill: COLORREF,
    fill_alpha: f32,
    border: Option<(COLORREF, f32)>,
) {
    let w = (rect.right - rect.left) as f32;
    let h = (rect.bottom - rect.top) as f32;
    if w <= 0.0 || h <= 0.0 || fill_alpha <= 0.0 {
        return;
    }
    let r = (h * 0.5).min(w * 0.5);
    let cx = (rect.left + rect.right) as f32 * 0.5;
    let cy = (rect.top + rect.bottom) as f32 * 0.5;
    let bx = w * 0.5 - r;
    let by = h * 0.5 - r;
    for y in rect.top.max(0)..rect.bottom.min(height) {
        let qy = (y as f32 + 0.5 - cy).abs() - by;
        let row = y as usize * width as usize;
        for x in rect.left.max(0)..rect.right.min(width) {
            let qx = (x as f32 + 0.5 - cx).abs() - bx;
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
            let outer = (0.5 - dist).clamp(0.0, 1.0);
            if outer <= 0.0 {
                continue;
            }
            let idx = (row + x as usize) * 4;
            if let Some((bcol, balpha)) = border {
                let inner = (0.5 - (dist + 1.0)).clamp(0.0, 1.0);
                let ring = (outer - inner).clamp(0.0, 1.0);
                blend_premul(&mut pixels[idx..idx + 4], fill, inner * fill_alpha);
                blend_premul(&mut pixels[idx..idx + 4], bcol, ring * balpha);
            } else {
                blend_premul(&mut pixels[idx..idx + 4], fill, outer * fill_alpha);
            }
        }
    }
}

impl Card {
    pub fn scroll_by(&mut self, pixels: i32) {
        self.scroll = (self.scroll + pixels).clamp(0, self.scroll_limit);
    }

    pub fn menu_at(&self, point: POINT) -> Option<MenuItem> {
        if !self.menu_open || self.menu_progress < 0.5 {
            return None;
        }
        self.menu_rects.iter().find_map(|&(item, rect, enabled)| {
            (enabled
                && (rect.left..rect.right).contains(&point.x)
                && (rect.top..rect.bottom).contains(&point.y))
            .then_some(item)
        })
    }

    pub fn step_menu_animation(&mut self) -> bool {
        let target = if self.menu_open { 1.0_f32 } else { 0.0_f32 };
        let step = 0.18_f32;
        if (self.menu_progress - target).abs() <= step {
            self.menu_progress = target;
            if !self.menu_open {
                self.hovered_menu = None;
            }
            false
        } else {
            if target > self.menu_progress {
                self.menu_progress = (self.menu_progress + step).min(1.0);
            } else {
                self.menu_progress = (self.menu_progress - step).max(0.0);
            }
            true
        }
    }

    unsafe fn paint(
        &mut self,
        dpi: u32,
        fonts: Fonts,
        translucent: bool,
        layout: Layout,
    ) -> windows::core::Result<Surface> {
        let Fonts { small, translation: translation_font, icons, .. } = fonts;
        let s = |px: i32| (px * dpi as i32 + 48) / 96;
        let left = s(14);
        let header = s(HEADER);
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return Err(windows::core::Error::from_win32());
        }
        let ease = {
            let t = self.menu_progress.clamp(0.0, 1.0);
            1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t)
        };
        let drawer_h = (s(DRAWER_FULL_HEIGHT) as f32 * ease).round() as i32;
        let min_w = s(MIN_WIDTH) + ((s(DRAWER_MIN_WIDTH) - s(MIN_WIDTH)) as f32 * ease).round() as i32;

        let busy_text = self.source.is_empty()
            && (self.status.starts_with("正在") || self.status.starts_with("识别完成"));
        let translation = if busy_text { &self.status } else { &self.translation };
        let notice = match self.status.as_str() {
            text if text.starts_with("已复制") || text.starts_with("复制失败") || text.contains("可复制") => text,
            text if text == "查词失败" || text.starts_with("托盘图标暂不可用") => text,
            text if text.contains("历史保存失败") => text,
            _ => "",
        };
        let max_width = layout.fixed_area.map_or(layout.max_width, |area| {
            layout.max_width.min(area.right - area.left)
        });
        let max_width = max_width.max(min_w);
        let source = SourceText::new(dc, &self.source, fonts, dpi);
        let paragraphs = [(translation.as_str(), translation_font), (notice, small)];
        let width = if layout.preview {
            max_width
        } else {
            let padding = 2 * left;
            let room = s(12);
            let single_line = paragraphs.into_iter()
                .map(|(text, font)| text_width(dc, text, font))
                .fold(text_width(dc, source.text, source.font), i32::max) + padding;
            if single_line <= max_width {
                (single_line + room).clamp(min_w, max_width)
            } else {
                let inner = max_width - padding;
                let source_limit = source.layout(dc, inner).bounds;
                let limits = paragraphs.map(|(text, font)| text_bounds(dc, text, font, inner));
                let mut low = min_w;
                let mut high = max_width;
                while low < high {
                    let candidate = (low + high) / 2;
                    let available = candidate - padding;
                    let bounds = source.layout(dc, available).bounds;
                    let fits = bounds.right <= available && bounds.bottom <= source_limit.bottom
                        && paragraphs.into_iter().zip(limits).all(|((text, font), limit)| {
                            let bounds = text_bounds(dc, text, font, available);
                            bounds.right <= available && bounds.bottom <= limit.bottom
                        });
                    if fits {
                        high = candidate;
                    } else {
                        low = candidate + 1;
                    }
                }
                (low + room).min(max_width)
            }
        };
        self.rendered_width = width;
        let right = width - left;
        let mut source_layout = source.layout(dc, right - left);
        let src_height = source_layout.bounds.bottom;
        let zh_height = text_height(dc, translation, translation_font, right - left);
        let note_height = text_height(dc, notice, small, right - left);
        let top = header + s(6);
        let gap = if src_height > 0 && zh_height > 0 { s(5) } else { 0 };
        let notice_gap = if note_height > 0 { s(5) } else { 0 };
        let body_full_height = top + src_height + gap + zh_height + notice_gap + note_height + s(11);
        let max_body_height = layout.fixed_area.map_or(s(268), |area| {
            (area.bottom - area.top - drawer_h).clamp(s(MIN_HEIGHT), s(268))
        });
        let body_height = body_full_height.clamp(s(MIN_HEIGHT), max_body_height);
        self.scroll_limit = (body_full_height - body_height).max(0);
        self.scroll = self.scroll.clamp(0, self.scroll_limit);
        let height = body_height + drawer_h;

        // Compute inline drawer chip layout
        self.menu_rects.clear();
        let drawer_top = body_height;
        if drawer_h > 0 {
            let gap_x = s(6);
            let row_h = s(26);
            let row1_y = drawer_top + s(10);
            let row2_y = row1_y + row_h + s(6);
            let avail = (right - left).max(1);
            let w3 = (avail - gap_x * 2) / 3;
            let row1 = [
                (MenuItem::CopySource, !self.source.is_empty()),
                (MenuItem::CopyTranslation, self.can_copy_translation),
                (MenuItem::RetryImage, self.can_retry_image),
            ];
            for (i, (item, enabled)) in row1.into_iter().enumerate() {
                let x0 = left + i as i32 * (w3 + gap_x);
                let x1 = if i == 2 { right } else { x0 + w3 };
                self.menu_rects.push((item, RECT { left: x0, top: row1_y, right: x1, bottom: row1_y + row_h }, enabled));
            }
            let w4 = (avail - gap_x * 3) / 4;
            let row2 = [MenuItem::History, MenuItem::Settings, MenuItem::Hide, MenuItem::Exit];
            for (i, item) in row2.into_iter().enumerate() {
                let x0 = left + i as i32 * (w4 + gap_x);
                let x1 = if i == 3 { right } else { x0 + w4 };
                self.menu_rects.push((item, RECT { left: x0, top: row2_y, right: x1, bottom: row2_y + row_h }, true));
            }
        }

        let size = SIZE { cx: width, cy: height };
        let surface = Surface::new(dc, size).inspect_err(|_| {
            let _ = DeleteDC(dc);
        })?;
        let pixel_count = (width * height * 4) as usize;
        std::ptr::write_bytes(surface.pixels, 0, pixel_count);
        let _ = SetBkMode(dc, TRANSPARENT);
        let _ = SetTextColor(dc, COLORREF(0xffffff));
        let single = DT_SINGLELINE | DT_VCENTER;
        for (action, glyph) in [(Action::Pin, "\u{e718}"), (Action::Copy, "\u{e8c8}"), (Action::More, "\u{e712}")] {
            let mut rect = action.bounds(width, dpi);
            draw_text(dc, glyph, icons, &mut rect, single | DT_CENTER);
        }
        let _ = IntersectClipRect(dc, left, top, right, body_height - s(8));
        let source_y = top - self.scroll;
        let mut source_rect = RECT { left, top: source_y, right, bottom: source_y + src_height };
        source.draw(dc, &mut source_rect, &mut source_layout);
        let translation_y = source_y + src_height + gap;
        let mut body = RECT { left, top: translation_y, right, bottom: translation_y + zh_height };
        draw_text(dc, translation, translation_font, &mut body, DT_WORDBREAK);
        let note_y = translation_y + zh_height + notice_gap;
        let mut note = RECT { left, top: note_y, right, bottom: note_y + note_height };
        draw_text(dc, notice, small, &mut note, DT_WORDBREAK);
        let _ = SelectClipRgn(dc, None);
        let _ = GdiFlush();

        let pixels = std::slice::from_raw_parts_mut(surface.pixels, pixel_count);
        let panel = if translucent { u32::from(theme::panel_alpha(self.transparency)) } else { 255 };
        let radius = s(12);
        let pin = Action::Pin.bounds(width, dpi);
        let more = Action::More.bounds(width, dpi);
        for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            let x = i as i32 % width;
            let y = i as i32 / width;
            let coverage = rounded_coverage(x, y, width, height, radius);
            if coverage == 0 {
                pixel.fill(0);
                continue;
            }
            let inner_cov = if x > 0 && y > 0 && x < width - 1 && y < height - 1 {
                rounded_coverage(x - 1, y - 1, width - 2, height - 2, (radius - 1).max(0))
            } else {
                0
            };
            let rim = coverage.saturating_sub(inner_cov);
            let ink = u32::from(pixel[1]);
            let remaining = (255 - ink) * panel / 255;
            let (base_fill, color) = if y < header {
                let color = if (layout.pinned && (pin.left..pin.right).contains(&x))
                    || (self.menu_open && (more.left..more.right).contains(&x))
                {
                    theme::CARD_ACCENT
                } else {
                    theme::FOREGROUND
                };
                (theme::CARD_TOOLBAR, color)
            } else {
                let text_color = if note_height > 0 && y >= note_y && y < body_height {
                    theme::MUTED
                } else if src_height > 0 && y < translation_y {
                    theme::SOURCE_TEXT
                } else {
                    theme::FOREGROUND
                };
                (theme::SURFACE_CARD, text_color)
            };
            let fill = if rim > 0 {
                let b = theme::OUTLINE_SUBTLE;
                let mix = |shift: u32| {
                    (((b.0 >> shift) & 255) * rim + ((base_fill.0 >> shift) & 255) * (255 - rim)) / 255
                };
                COLORREF(mix(0) | (mix(8) << 8) | (mix(16) << 16))
            } else {
                base_fill
            };
            for (channel, shift) in [16, 8, 0].into_iter().enumerate() {
                pixel[channel] = ((ink * ((color.0 >> shift) & 255) + remaining * ((fill.0 >> shift) & 255)) / 255) as u8;
            }
            pixel[3] = (ink + remaining) as u8;
        }

        // Paint subtle hover pill on header action icon
        if let Some(hovered) = self.hovered_action {
            let mut hr = hovered.bounds(width, dpi);
            let pad_x = s(3);
            let pad_y = s(4);
            hr.left += pad_x;
            hr.right -= pad_x;
            hr.top += pad_y;
            hr.bottom -= pad_y;
            draw_pill_premul(pixels, width, height, hr, theme::FIELD_HOVER, 0.35, None);
        }

        // Paint inline M3 drawer divider + pill chips + crisp premultiplied labels
        if drawer_h > 0 {
            let alpha = ease;
            if drawer_top > header && drawer_top < height - 1 {
                let row = drawer_top as usize * width as usize;
                for x in left..right {
                    let idx = (row + x as usize) * 4;
                    blend_premul(&mut pixels[idx..idx + 4], theme::OUTLINE, 0.65 * alpha);
                }
            }
            for &(item, rc, enabled) in &self.menu_rects {
                if rc.top >= height - 1 {
                    continue;
                }
                let hovered = enabled && self.hovered_menu == Some(item);
                let (fill, fill_a, border) = if !enabled {
                    (theme::FIELD_READONLY, 0.45 * alpha, Some((theme::OUTLINE_SUBTLE, 0.4 * alpha)))
                } else if hovered && item == MenuItem::Exit {
                    (theme::ERROR_HOVER, 0.92 * alpha, Some((theme::ERROR_TEXT, 0.55 * alpha)))
                } else if hovered {
                    (theme::FIELD_HOVER, 0.92 * alpha, Some((theme::CARD_ACCENT, 0.55 * alpha)))
                } else {
                    (theme::FIELD, 0.72 * alpha, Some((theme::OUTLINE, 0.55 * alpha)))
                };
                draw_pill_premul(pixels, width, height, rc, fill, fill_a, border);
            }
            // Render chip labels via clean grayscale mask surface
            let mask_dc = CreateCompatibleDC(None);
            if !mask_dc.is_invalid() {
                if let Ok(mask_surf) = Surface::new(mask_dc, size) {
                    std::ptr::write_bytes(mask_surf.pixels, 0, pixel_count);
                    let _ = SetBkMode(mask_dc, TRANSPARENT);
                    let _ = SetTextColor(mask_dc, COLORREF(0xffffff));
                    let _ = IntersectClipRect(mask_dc, left, drawer_top + 1, right, height - s(2));
                    for &(item, mut rc, _) in &self.menu_rects {
                        draw_text(mask_dc, item.label(), small, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    }
                    let _ = SelectClipRgn(mask_dc, None);
                    let _ = GdiFlush();
                    let mask = std::slice::from_raw_parts(mask_surf.pixels, pixel_count);
                    for &(item, rc, enabled) in &self.menu_rects {
                        let hovered = enabled && self.hovered_menu == Some(item);
                        let color = if !enabled {
                            theme::DISABLED
                        } else if hovered && item == MenuItem::Exit {
                            theme::ERROR_TEXT
                        } else if hovered {
                            theme::CARD_ACCENT
                        } else {
                            theme::FOREGROUND
                        };
                        for y in rc.top.max(drawer_top + 1)..rc.bottom.min(height) {
                            let row = y as usize * width as usize;
                            for x in rc.left.max(0)..rc.right.min(width) {
                                let idx = (row + x as usize) * 4;
                                let ink = (mask[idx + 1] as f32 / 255.0) * alpha;
                                if ink > 0.0 {
                                    blend_premul(&mut pixels[idx..idx + 4], color, ink);
                                }
                            }
                        }
                    }
                } else {
                    let _ = DeleteDC(mask_dc);
                }
            }
        }

        // Apply final 12px rounded outer corner mask over everything (including drawer animation)
        for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            let x = i as i32 % width;
            let y = i as i32 / width;
            let coverage = rounded_coverage(x, y, width, height, radius);
            if coverage == 0 {
                pixel.fill(0);
            } else if coverage < 255 {
                for channel in pixel {
                    *channel = ((u32::from(*channel) * coverage + 127) / 255) as u8;
                }
            }
        }

        Ok(surface)
    }

    pub unsafe fn render(
        &mut self, hwnd: HWND, target: Option<HDC>, dpi: u32, fonts: Fonts, layout: Layout,
    ) -> windows::core::Result<()> {
        let surface = self.paint(dpi, fonts, target.is_none(), layout)?;
        if let Some(target) = target {
            BitBlt(target, 0, 0, surface.size.cx, surface.size.cy, surface.dc, 0, 0, SRCCOPY)
        } else {
            let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: 1 };
            let origin = layout.fixed_area.map(|area| POINT { x: area.left, y: area.top });
            UpdateLayeredWindow(hwnd, None, origin.as_ref().map(std::ptr::from_ref), Some(&surface.size), surface.dc, Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA)
        }
    }

    pub unsafe fn snapshot(&mut self, dpi: u32, fonts: Fonts, layout: Layout) -> Result<Vec<u8>, String> {
        let surface = self.paint(dpi, fonts, false, layout).map_err(|e| format!("绘制截图失败：{e}"))?;
        let SIZE { cx: width, cy: height } = surface.size;
        let pixels = std::slice::from_raw_parts(surface.pixels, (width * height * 4) as usize);
        screenword::capture::encode_premultiplied_bgra_png(width, height, pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_uses_cjk_font_only_when_latin_coverage_is_missing() {
        unsafe {
            let fonts = crate::Fonts::new(96);
            let dc = CreateCompatibleDC(None);
            for latin in ["Café… look!", "first\r\nsecond"] {
                assert_eq!(SourceText::new(dc, latin, fonts.card(), 96).font, fonts.card_source);
            }
            for mixed in ["That scent... 玩家id look!", "（截图翻译）", "Look，here!", "A🦊"] {
                let source = SourceText::new(dc, mixed, fonts.card(), 96);
                assert_eq!(source.font, fonts.card_source_cjk);
                assert!(source.compact.is_none());
            }
            let _ = DeleteDC(dc);
            fonts.destroy();
        }
    }

    #[test]
    fn english_source_wraps_and_draws_with_compact_line_heights_at_each_dpi() {
        const ENGLISH: &str = "The flowers and grass that grow along the roads often go\r\n\
            unnoticed, but they're actually incredibly resilient forms of life...";
        unsafe {
            for dpi in [96, 120, 144] {
                let fonts = crate::Fonts::new(dpi);
                let dc = CreateCompatibleDC(None);
                let source = SourceText::new(dc, ENGLISH, fonts.card(), dpi);
                let width = text_width(dc, ENGLISH, source.font) + 2;
                let before = text_height(dc, ENGLISH, source.font, width);
                let mut layout = source.layout(dc, width);
                let line_height = crate::scale_px(dpi, 21);
                assert_eq!(layout.bounds.bottom, 2 * line_height);
                assert_eq!(layout.lines.len(), 2);
                assert!(before > layout.bounds.bottom);
                println!("{dpi} DPI: {} -> {line_height} px per line, {before} -> {} px total",
                    before / 2, layout.bounds.bottom);

                let narrow_width = crate::scale_px(dpi, 100);
                let narrow = source.layout(dc, narrow_width);
                assert!(narrow.lines.len() > 2);
                assert!(narrow.bounds.right <= narrow_width);
                assert_eq!(narrow.bounds.bottom, narrow.lines.len() as i32 * line_height);
                let words: Vec<String> = narrow.lines.iter().map(|line| String::from_utf16(line).unwrap()).collect();
                assert_eq!(words.join(" ").split_whitespace().collect::<Vec<_>>(),
                    ENGLISH.split_whitespace().collect::<Vec<_>>());

                let mut rect = RECT { left: 2, top: 8, right: width + 2, bottom: 8 + layout.bounds.bottom };
                let size = SIZE { cx: rect.right + 2, cy: rect.bottom + 8 };
                let surface = Surface::new(dc, size).unwrap();
                let byte_count = (size.cx * size.cy * 4) as usize;
                std::ptr::write_bytes(surface.pixels, 0, byte_count);
                let _ = SetTextColor(dc, COLORREF(0xffffff));
                let _ = SetBkMode(dc, TRANSPARENT);
                source.draw(dc, &mut rect, &mut layout);
                let _ = GdiFlush();
                let pixels = std::slice::from_raw_parts(surface.pixels, byte_count);
                let ink: Vec<_> = pixels.chunks_exact(size.cx as usize * 4)
                    .map(|row| row.iter().any(|&value| value != 0)).collect();
                let top = rect.top as usize;
                let middle = top + line_height as usize;
                let bottom = rect.bottom as usize;
                assert!(ink[top..middle].contains(&true) && ink[middle..bottom].contains(&true));
                assert!(!ink[..top].contains(&true) && !ink[bottom..].contains(&true));
                drop(surface);

                let mut card = Card { source: ENGLISH.repeat(8), ..Default::default() };
                let placement = Layout {
                    max_width: crate::scale_px(dpi, 260), fixed_area: None, pinned: false, preview: false,
                };
                let initial = card.paint(dpi, fonts.card(), false, placement).unwrap();
                assert!(card.scroll_limit > 0);
                card.scroll_by(card.scroll_limit + 1);
                assert_eq!(card.scroll, card.scroll_limit);
                let scrolled = card.paint(dpi, fonts.card(), false, placement).unwrap();
                assert_eq!(initial.size, scrolled.size);
                assert_eq!(card.scroll, card.scroll_limit);
                fonts.destroy();
            }
        }
    }

    #[test]
    fn rounded_corners_have_symmetric_partial_coverage() {
        for radius in [11, 14, 17] {
            let width = 150;
            let height = 110;
            let cover = |x, y| rounded_coverage(x, y, width, height, radius);
            assert_eq!(cover(0, 0), 0);
            assert_eq!(cover(radius, 0), 255);
            let edge: Vec<_> = (0..=radius).map(|x| cover(x, 0)).collect();
            assert!(edge.iter().any(|&alpha| alpha > 0 && alpha < 255));
            assert!(edge.windows(2).all(|pair| pair[0] <= pair[1]));
            for x in 0..radius {
                for y in 0..radius {
                    assert_eq!(cover(x, y), cover(width - 1 - x, height - 1 - y));
                }
            }
        }
    }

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

    #[test]
    fn fixed_card_keeps_its_anchor_and_leaves_room_to_scroll() {
        let work = rect(-1280, 0, 0, 720);
        let minimum = SIZE { cx: 226, cy: 45 };
        let area = fixed_area(POINT { x: -270, y: 640 }, work, minimum);
        assert_eq!(area, rect(-270, 640, 0, 720));
        let area = fixed_area(POINT { x: -205, y: 690 }, work, minimum);
        assert_eq!(area, rect(-226, 675, 0, 720));
    }
}
