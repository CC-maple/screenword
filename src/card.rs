//! 结果浮窗：玻璃底板 + 文字。
//!
//! 渲染分三步：按文字排版 → 抓取并模糊背后屏幕得到玻璃底板（带缓存）→ 叠加文字。
//! 滚动或改字只重做最后一步；窗口位置、尺寸或外观变化时才重新抓屏。

use screenword::glass::{self, Appearance, Blurred, Outside, Plate, Surface, Tier};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DrawTextW, ExcludeClipRect, GdiFlush, IntersectClipRect,
    SelectClipRgn, SelectObject, SetBkMode, SetTextColor, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_CENTER,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HDC, HFONT, HGDIOBJ, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible};

/// 面板最大宽度。
pub const WIDTH: i32 = 372;
/// 顶部可拖动区域高度。
pub const HEADER: i32 = 38;
/// 右侧“复制”玻璃按钮左边缘到面板右边缘的距离。
pub const ACTIONS: i32 = 112;
/// 右侧“⋯”玻璃按钮左边缘到面板右边缘的距离。
pub const MENU: i32 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub appearance: Appearance,
    pub tier: Tier,
    pub low_gamut: bool,
}

#[derive(Default)]
pub struct Card {
    pub status: String,
    pub source: String,
    pub translation: String,
    /// 0..=80，越大越通透。
    pub transparency: u8,
    pub scroll: i32,
    /// 面板宽高（不含投影边距），供命中测试使用。
    pub rendered_width: i32,
    pub rendered_height: i32,
    /// 投影边距：窗口比面板大一圈。
    pub margin: i32,
    look: Option<Look>,
    epoch: u64,
    scroll_limit: i32,
    plate: Vec<u8>,
    plate_key: Option<(i32, i32, i32, i32, u64)>,
    front: Option<Surface>,
    back: Option<Surface>,
    blank: Option<Surface>,
    ink_main: Option<Surface>,
    ink_dim: Option<Surface>,
    // 拖动期间为 true：底板只复用缓存，不再抓屏（避免提交全透明帧造成闪屏）。
    frozen: bool,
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
    if text.is_empty() {
        return 0;
    }
    let mut rect = RECT::default();
    draw_text(hdc, text, font, &mut rect, DT_CALCRECT | DT_SINGLELINE);
    rect.right
}

unsafe fn ensure(slot: &mut Option<Surface>, size: SIZE) -> windows::core::Result<()> {
    if slot.as_ref().map(|s| s.size != size).unwrap_or(true) {
        *slot = Some(Surface::new(size)?);
    }
    Ok(())
}

/// 让浮窗避开选区；无法完全避开时取重叠面积最小的位置。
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
    pub fn set_look(&mut self, look: Look) {
        if self.look != Some(look) {
            self.look = Some(look);
            self.epoch = self.epoch.wrapping_add(1);
        }
    }

    /// 让下一次渲染重新抓取背景。
    pub fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// 冻结或解冻背景抓取。拖动窗口期间冻结，渲染只复用尺寸相同的缓存底板。
    pub fn set_frozen(&mut self, frozen: bool) {
        self.frozen = frozen;
    }

    pub fn scroll_by(&mut self, pixels: i32) {
        self.scroll = (self.scroll + pixels).clamp(0, self.scroll_limit);
    }

    pub unsafe fn render(
        &mut self,
        hwnd: HWND,
        target: Option<HDC>,
        dpi: u32,
        fonts: [HFONT; 3],
    ) -> windows::core::Result<()> {
        let [small, source_font, translation_font] = fonts;
        let s = |px: i32| (px * dpi as i32 + 48) / 96;
        let look = self.look.unwrap_or(Look {
            appearance: Appearance::Dark,
            tier: Tier::High,
            low_gamut: false,
        });
        let (margin, radius) = match look.tier {
            Tier::High => (s(26), s(22)),
            Tier::Medium => (s(20), s(20)),
            Tier::Low => (s(14), s(16)),
            Tier::Off => (s(10), s(12)),
        };
        let (pad, header, top, bottom) = (s(16), s(HEADER), s(13), s(16));

        // ---- 排版 ----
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
        let source_width = text_width(dc, &self.source, source_font) + pad + s(ACTIONS);
        let body_width = text_width(dc, translation, translation_font) + 2 * pad;
        let width = source_width.max(body_width).clamp(s(240), s(WIDTH));
        let source_right = width - s(ACTIONS) - s(10);
        let src_height = text_height(dc, &self.source, source_font, source_right - pad);
        let translation_right = if src_height == 0 { source_right } else { width - pad };
        let zh_height = text_height(dc, translation, translation_font, translation_right - pad);
        let note_height = text_height(dc, notice, small, width - 2 * pad);
        let gap = if src_height > 0 && zh_height > 0 {
            (header - top - src_height).max(s(6))
        } else {
            0
        };
        let notice_gap = if note_height > 0 { s(6) } else { 0 };
        let full_height = top + src_height + gap + zh_height + notice_gap + note_height + bottom;
        let height = full_height.clamp(s(58), s(296));
        let _ = DeleteDC(dc);
        self.scroll_limit = (full_height - height).max(0);
        self.scroll = self.scroll.clamp(0, self.scroll_limit);

        let chip_h = s(26);
        let chip_y = (header - chip_h) / 2;
        let menu_chip = RECT {
            left: width - s(MENU),
            top: chip_y,
            right: width - s(MENU) + s(34),
            bottom: chip_y + chip_h,
        };
        let copy_chip = RECT {
            left: width - s(ACTIONS),
            top: chip_y,
            right: menu_chip.left - s(6),
            bottom: chip_y + chip_h,
        };

        // ---- 表层 ----
        let sw = width + 2 * margin;
        let sh = height + 2 * margin;
        let size = SIZE { cx: sw, cy: sh };
        ensure(&mut self.back, size)?;
        ensure(&mut self.blank, size)?;
        ensure(&mut self.ink_main, size)?;
        ensure(&mut self.ink_dim, size)?;

        let mut rect = RECT::default();
        let visible = !hwnd.0.is_null() && IsWindowVisible(hwnd).as_bool();
        if !hwnd.0.is_null() {
            let _ = GetWindowRect(hwnd, &mut rect);
        }
        let at = POINT { x: rect.left, y: rect.top };

        // ---- 玻璃底板（带缓存）----
        let key = (sw, sh, rect.left, rect.top, self.epoch);
        // 拖动期间只复用尺寸相同的缓存底板：不提交全透明帧，也不抓屏。
        let reuse = self.frozen
            && self.plate_key.map(|cached| cached.0 == sw && cached.1 == sh).unwrap_or(false);
        if self.plate_key != Some(key) && !reuse {
            let mut blurred: Option<Blurred> = None;
            if look.tier.uses_backdrop() {
                // 窗口可见时优先“反解”：从抓到的屏幕里减掉窗口自己的贡献，
                // 不必提交全透明帧，所以不会闪屏。
                let recovered = match &self.front {
                    Some(front) if visible => glass::capture_backdrop(rect, front),
                    _ => None,
                };
                let captured = match recovered {
                    Some(backdrop) => Some(backdrop),
                    None => {
                        // 退路：先提交全透明帧再抓屏，窗口会有一瞬间不可见。
                        if visible {
                            if let Some(blank) = &self.blank {
                                blank.present(hwnd, at)?;
                            }
                        }
                        let captured = glass::capture_screen(rect);
                        if visible {
                            if let Some(front) = &self.front {
                                let _ = front.present(hwnd, at);
                            }
                        }
                        captured
                    }
                };
                let (factor, blur_radius, passes) = match look.tier {
                    Tier::High => (4, 6, 3),
                    Tier::Medium => (6, 3, 3),
                    _ => (8, 2, 2),
                };
                blurred = captured.map(|b| glass::blur_backdrop(&b, factor, blur_radius, passes));
            }
            let plate = Plate {
                width,
                height,
                margin,
                radius,
                clear: self.transparency,
                scale: dpi as f32 / 96.0,
                appearance: look.appearance,
                tier: look.tier,
                low_gamut: look.low_gamut,
                outside: Outside::Shadow,
                chips: vec![copy_chip, menu_chip],
            };
            self.plate.clear();
            self.plate.resize((sw * sh * 4) as usize, 0);
            glass::render_plate(&mut self.plate, &plate, blurred.as_ref(), None);
            self.plate_key = Some(key);
        }

        // ---- 文字 ----
        let back = self.back.as_mut().expect("back surface");
        back.pixels_mut()[..self.plate.len()].copy_from_slice(&self.plate);
        let ink_main = self.ink_main.as_mut().expect("ink surface");
        let ink_dim = self.ink_dim.as_mut().expect("ink surface");
        ink_main.clear();
        ink_dim.clear();
        for ink in [ink_main.dc, ink_dim.dc] {
            let _ = SetBkMode(ink, TRANSPARENT);
            let _ = SetTextColor(ink, COLORREF(0x00FFFFFF));
        }
        let (ox, oy) = (margin, margin);
        for (text, chip) in [("复制", copy_chip), ("⋯", menu_chip)] {
            let mut r = RECT {
                left: ox + chip.left,
                top: oy + chip.top,
                right: ox + chip.right,
                bottom: oy + chip.bottom,
            };
            draw_text(ink_main.dc, text, small, &mut r, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
        }
        for ink in [ink_main.dc, ink_dim.dc] {
            let _ = IntersectClipRect(ink, ox + pad, oy + s(6), ox + width - pad, oy + height - s(8));
            let _ = ExcludeClipRect(ink, ox + source_right, oy, ox + width, oy + header);
        }
        let source_y = oy + top - self.scroll;
        let mut source = RECT {
            left: ox + pad,
            top: source_y,
            right: ox + source_right,
            bottom: source_y + src_height,
        };
        draw_text(ink_dim.dc, &self.source, source_font, &mut source, DT_WORDBREAK);
        let translation_y = source_y + src_height + gap;
        let mut body = RECT {
            left: ox + pad,
            top: translation_y,
            right: ox + translation_right,
            bottom: translation_y + zh_height,
        };
        draw_text(ink_main.dc, translation, translation_font, &mut body, DT_WORDBREAK);
        let note_y = translation_y + zh_height + notice_gap;
        let mut note = RECT {
            left: ox + pad,
            top: note_y,
            right: ox + width - pad,
            bottom: note_y + note_height,
        };
        draw_text(ink_dim.dc, notice, small, &mut note, DT_WORDBREAK);
        for ink in [ink_main.dc, ink_dim.dc] {
            let _ = SelectClipRgn(ink, None);
        }
        let _ = GdiFlush();

        let halo = glass::build_halo(ink_main.pixels(), ink_dim.pixels(), sw, sh);
        let halo_strength = match look.tier {
            Tier::High => 0.24,
            Tier::Medium => 0.30,
            Tier::Low => 0.42,
            Tier::Off => 0.0,
        };
        glass::apply_ink(
            back.pixels_mut(),
            sw,
            sh,
            ink_main.pixels(),
            ink_dim.pixels(),
            &halo,
            look.appearance,
            halo_strength,
        );

        // ---- 提交 ----
        match target {
            Some(target) => {
                // 截图路径：把浮窗按真实透明度合成到当前屏幕背景上，得到的图片与屏幕上看到的一致。
                if visible {
                    if let Some(blank) = &self.blank {
                        blank.present(hwnd, at)?;
                    }
                }
                let raw = glass::capture_screen(rect);
                if visible {
                    if let Some(front) = &self.front {
                        let _ = front.present(hwnd, at);
                    }
                }
                if let Some(raw) = &raw {
                    glass::blit_pixels(target, &raw.pixels, raw.width, raw.height, 0, 0)?;
                }
                back.alpha_blit(target, 0, 0)?;
            }
            None => {
                back.present(hwnd, at)?;
                std::mem::swap(&mut self.front, &mut self.back);
            }
        }
        self.rendered_width = width;
        self.rendered_height = height;
        self.margin = margin;
        Ok(())
    }
}
