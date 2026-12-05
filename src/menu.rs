//! 卡片「⋯」菜单：玻璃浮层。
//!
//! 原生弹出菜单是系统白底样式，还会压在卡片正文上。这里改用和卡片同一套玻璃
//! 管线（抓屏模糊 + 底板 + 墨迹层 + 光晕）自绘，并排在卡片外侧：优先卡片下方，
//! 放不下再试上方、右侧、左侧，任何情况下都不与卡片重叠。

use crate::card::Look;
use screenword::glass::{self, Appearance, Blurred, Outside, Plate, Surface, Tier};
use std::ffi::c_void;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DrawTextW, GetMonitorInfoW, GdiFlush, MonitorFromRect, SelectObject,
    SetBkMode, SetTextColor, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DRAW_TEXT_FORMAT, HDC, HFONT, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetForegroundWindow, GetSystemMetrics, GetWindowRect, HTCLIENT,
    IsWindowVisible, PostMessageW, ShowWindow, HMENU, SM_CXSCREEN, SM_CYSCREEN,
    SW_SHOWNOACTIVATE, WA_INACTIVE, WINDOW_STYLE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_COMMAND, WM_DESTROY,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_NCHITTEST,
    WM_WINDOWPOSCHANGED,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub struct MenuItem {
    pub id: usize,
    pub label: &'static str,
    /// 在这一项之前画一条分隔线。
    pub separator: bool,
}

pub struct Menu {
    pub hwnd: HWND,
    /// 菜单所属的卡片窗口：命令发回给它，关闭时把焦点还给它。
    pub owner: HWND,
    hinstance: HINSTANCE,
    items: Vec<MenuItem>,
    look: Look,
    clear: u8,
    dpi: u32,
    font: HFONT,
    hover: Option<usize>,
    /// 面板宽高（像素，不含投影边距）。
    width: i32,
    height: i32,
    margin: i32,
    row_h: i32,
    pad_y: i32,
    sep_h: i32,
    epoch: u64,
    plate: Vec<u8>,
    plate_key: Option<(i32, i32, i32, i32, u64)>,
    back: Option<Surface>,
    front: Option<Surface>,
    blank: Option<Surface>,
    ink_main: Option<Surface>,
    ink_dim: Option<Surface>,
    closing: bool,
    // 菜单是否曾经拿到过激活（只有拿到过又失去时才自我关闭）。
    active: bool,
}

unsafe fn ensure(slot: &mut Option<Surface>, size: SIZE) -> windows::core::Result<()> {
    if slot.as_ref().map(|s| s.size != size).unwrap_or(true) {
        *slot = Some(Surface::new(size)?);
    }
    Ok(())
}

unsafe fn draw_text(hdc: HDC, text: &str, font: HFONT, rect: &mut RECT, flags: DRAW_TEXT_FORMAT) {
    if text.is_empty() {
        return;
    }
    let old = SelectObject(hdc, HGDIOBJ(font.0));
    let mut units: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(hdc, &mut units, rect, flags | DT_NOPREFIX);
    SelectObject(hdc, HGDIOBJ(old.0));
}

fn point(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xffff) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
    (x, y)
}

/// 卡片所在显示器的工作区。
unsafe fn work_area(card: RECT) -> RECT {
    let monitor = MonitorFromRect(&card, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(monitor, &mut info).as_bool() {
        info.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: GetSystemMetrics(SM_CXSCREEN),
            bottom: GetSystemMetrics(SM_CYSCREEN),
        }
    }
}

impl Menu {
    pub fn new(hinstance: HINSTANCE, dpi: u32, font: HFONT, look: Look, clear: u8) -> Self {
        Self {
            hwnd: HWND::default(),
            owner: HWND::default(),
            hinstance,
            items: Vec::new(),
            look,
            clear,
            dpi,
            font,
            hover: None,
            width: 0,
            height: 0,
            margin: 0,
            row_h: 0,
            pad_y: 0,
            sep_h: 0,
            epoch: 0,
            plate: Vec::new(),
            plate_key: None,
            back: None,
            front: None,
            blank: None,
            ink_main: None,
            ink_dim: None,
            closing: false,
            active: false,
        }
    }

    pub fn is_open(&self) -> bool {
        !self.hwnd.0.is_null()
    }

    pub fn set_look(&mut self, look: Look, clear: u8) {
        self.look = look;
        self.clear = clear;
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// 外观变了：重抓背景并重绘。
    pub unsafe fn refresh(&mut self) {
        if self.is_open() {
            self.epoch = self.epoch.wrapping_add(1);
            let _ = self.render();
        }
    }

    fn s(&self, v: i32) -> i32 {
        ((v as f64 * self.dpi as f64 / 96.0).round() as i32).max(1)
    }

    unsafe fn measure(&mut self) {
        let dpi = self.dpi;
        let s = |v: i32| ((v as f64 * dpi as f64 / 96.0).round() as i32).max(1);
        let dc = CreateCompatibleDC(None);
        let mut widest = 0;
        for item in &self.items {
            let mut rc = RECT::default();
            let mut units: Vec<u16> = item.label.encode_utf16().collect();
            let old = SelectObject(dc, HGDIOBJ(self.font.0));
            DrawTextW(dc, &mut units, &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(dc, HGDIOBJ(old.0));
            widest = widest.max(rc.right - rc.left);
        }
        let _ = DeleteDC(dc);
        self.width = (widest + 2 * s(16)).max(s(148));
        self.row_h = s(34);
        self.pad_y = s(8);
        self.sep_h = s(9);
        let separators = self.items.iter().filter(|item| item.separator).count() as i32;
        self.height = self.items.len() as i32 * self.row_h + separators * self.sep_h + 2 * self.pad_y;
        self.margin = match self.look.tier {
            Tier::High => s(26),
            Tier::Medium => s(20),
            Tier::Low => s(14),
            Tier::Off => s(10),
        };
    }

    /// 每一项的文字矩形（表层坐标，含投影边距）与分隔线位置。
    fn layout(&self) -> (Vec<RECT>, Vec<RECT>) {
        let s = |v: i32| self.s(v);
        let mut rows = Vec::with_capacity(self.items.len());
        let mut lines = Vec::new();
        let mut top = self.pad_y;
        for item in &self.items {
            if item.separator {
                let y = self.margin + top + self.sep_h / 2;
                lines.push(RECT {
                    left: self.margin + s(12),
                    top: y,
                    right: self.margin + self.width - s(12),
                    bottom: y + s(1),
                });
                top += self.sep_h;
            }
            rows.push(RECT {
                left: self.margin + s(16),
                top: self.margin + top,
                right: self.margin + self.width - s(16),
                bottom: self.margin + top + self.row_h,
            });
            top += self.row_h;
        }
        (rows, lines)
    }

    fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        let (px, py) = (x - self.margin, y - self.margin);
        if px < 0 || px >= self.width || py < 0 || py >= self.height {
            return None;
        }
        let mut top = self.pad_y;
        for (index, item) in self.items.iter().enumerate() {
            if item.separator {
                top += self.sep_h;
            }
            if py >= top && py < top + self.row_h {
                return Some(index);
            }
            top += self.row_h;
        }
        None
    }

    /// 打开菜单。`card` 是卡片面板的屏幕矩形，菜单会排在它的外侧。
    pub unsafe fn open(
        &mut self,
        param: *const c_void,
        card: RECT,
        items: Vec<MenuItem>,
    ) -> Result<(), String> {
        self.close();
        self.items = items;
        self.hover = None;
        self.active = false;
        self.epoch = self.epoch.wrapping_add(1);
        self.plate_key = None;
        self.measure();
        let work = work_area(card);
        let gap = self.s(8);
        let (pw, ph) = (self.width, self.height);
        let below = (card.right - pw, card.bottom + gap);
        let above = (card.right - pw, card.top - gap - ph);
        let right = (card.right + gap, card.top);
        let left = (card.left - gap - pw, card.top);
        let fits = |p: (i32, i32)| {
            p.0 >= work.left && p.1 >= work.top && p.0 + pw <= work.right && p.1 + ph <= work.bottom
        };
        let at = if fits(below) {
            below
        } else if fits(above) {
            above
        } else if fits(right) {
            right
        } else if fits(left) {
            left
        } else {
            (
                below.0.clamp(work.left, (work.right - pw).max(work.left)),
                below.1.clamp(work.top, (work.bottom - ph).max(work.top)),
            )
        };
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("ScreenWordMenu"),
            w!("ScreenWord 菜单"),
            WINDOW_STYLE(WS_POPUP.0),
            at.0 - self.margin,
            at.1 - self.margin,
            pw + 2 * self.margin,
            ph + 2 * self.margin,
            HWND::default(),
            HMENU::default(),
            self.hinstance,
            Some(param),
        )
        .map_err(|e| format!("创建菜单窗口失败：{e}"))?;
        self.hwnd = hwnd;
        self.render().map_err(|e| format!("绘制菜单失败：{e}"))?;
        // 不抢焦点：点击卡片带来的激活可能晚于菜单创建，抢焦点会让菜单立刻
        // 收到“失去激活”并自我关闭。键盘由卡片转发给菜单。
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetCapture(hwnd);
        Ok(())
    }

    pub unsafe fn close(&mut self) {
        let hwnd = self.hwnd;
        if hwnd.0.is_null() {
            return;
        }
        self.closing = true;
        self.hwnd = HWND::default();
        let foreground = GetForegroundWindow();
        let _ = ReleaseCapture();
        let _ = DestroyWindow(hwnd);
        self.hover = None;
        self.closing = false;
        if foreground == hwnd {
            let _ = SetFocus(self.owner);
        }
    }

    pub unsafe fn dispatch(
        &mut self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        // 关闭过程中系统还会同步投递 WM_CAPTURECHANGED / WM_NCDESTROY，不能让它们
        // 把已经销毁的窗口句柄写回来，否则 is_open() 会一直为真。
        if !self.closing {
            self.hwnd = hwnd;
        }
        match msg {
            WM_NCHITTEST => Some(LRESULT(HTCLIENT as isize)),
            WM_MOUSEMOVE => {
                let (x, y) = point(lparam);
                let hit = self.item_at(x, y);
                if hit != self.hover {
                    self.hover = hit;
                    let _ = self.render();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = point(lparam);
                if self.item_at(x, y).is_none() {
                    // 点在菜单外：关掉菜单并吞掉这次点击。
                    self.close();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = point(lparam);
                if let Some(index) = self.item_at(x, y) {
                    self.choose(index);
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                self.key_down(wparam.0 as u16);
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                if !self.closing && lparam.0 as isize != hwnd.0 as isize {
                    self.close();
                }
                None
            }
            WM_ACTIVATE => {
                if wparam.0 as u32 == WA_INACTIVE {
                    if self.active && !self.closing {
                        self.close();
                    }
                    self.active = false;
                } else {
                    self.active = true;
                }
                None
            }
            WM_WINDOWPOSCHANGED => {
                self.epoch = self.epoch.wrapping_add(1);
                let _ = self.render();
                None
            }
            WM_DESTROY | WM_NCDESTROY => {
                self.hwnd = HWND::default();
                self.hover = None;
                None
            }
            _ => None,
        }
    }

    // 处理按键：Esc 关闭，上下移动高亮，回车/空格触发。
    pub unsafe fn key_down(&mut self, vk: u16) {
        if vk == VK_ESCAPE.0 {
            self.close();
        } else if vk == VK_UP.0 || vk == VK_DOWN.0 {
            let count = self.items.len();
            if count > 0 {
                let next = match self.hover {
                    None => {
                        if vk == VK_UP.0 {
                            count - 1
                        } else {
                            0
                        }
                    }
                    Some(index) => {
                        if vk == VK_UP.0 {
                            (index + count - 1) % count
                        } else {
                            (index + 1) % count
                        }
                    }
                };
                self.hover = Some(next);
                let _ = self.render();
            }
        } else if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            if let Some(index) = self.hover {
                self.choose(index);
            }
        }
    }

    unsafe fn choose(&mut self, index: usize) {
        let id = self.items[index].id;
        self.close();
        let _ = PostMessageW(self.owner, WM_COMMAND, WPARAM(id), LPARAM(0));
    }

    unsafe fn render(&mut self) -> windows::core::Result<()> {
        let (sw, sh) = (self.width + 2 * self.margin, self.height + 2 * self.margin);
        let size = SIZE { cx: sw, cy: sh };
        ensure(&mut self.back, size)?;
        ensure(&mut self.front, size)?;
        ensure(&mut self.blank, size)?;
        ensure(&mut self.ink_main, size)?;
        ensure(&mut self.ink_dim, size)?;

        let mut rect = RECT::default();
        let visible = !self.hwnd.0.is_null() && IsWindowVisible(self.hwnd).as_bool();
        if !self.hwnd.0.is_null() {
            let _ = GetWindowRect(self.hwnd, &mut rect);
        }
        let at = POINT { x: rect.left, y: rect.top };

        // ---- 玻璃底板（带缓存）----
        let key = (sw, sh, rect.left, rect.top, self.epoch);
        if self.plate_key != Some(key) {
            let mut blurred: Option<Blurred> = None;
            if self.look.tier.uses_backdrop() {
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
                                blank.present(self.hwnd, at)?;
                            }
                        }
                        let captured = glass::capture_screen(rect);
                        if visible {
                            if let Some(front) = &self.front {
                                let _ = front.present(self.hwnd, at);
                            }
                        }
                        captured
                    }
                };
                let (factor, blur_radius, passes) = match self.look.tier {
                    Tier::High => (4, 6, 3),
                    Tier::Medium => (6, 3, 3),
                    _ => (8, 2, 2),
                };
                blurred = captured.map(|b| glass::blur_backdrop(&b, factor, blur_radius, passes));
            }
            let plate = Plate {
                width: self.width,
                height: self.height,
                margin: self.margin,
                radius: self.s(12),
                clear: self.clear,
                scale: self.dpi as f32 / 96.0,
                appearance: self.look.appearance,
                tier: self.look.tier,
                low_gamut: self.look.low_gamut,
                outside: Outside::Shadow,
                chips: Vec::new(),
            };
            self.plate.clear();
            self.plate.resize((sw * sh * 4) as usize, 0);
            glass::render_plate(&mut self.plate, &plate, blurred.as_ref(), None);
            self.plate_key = Some(key);
        }

        // 排版与配色先算好，避免和表层的可变借用打架。
        let (rows, lines) = self.layout();
        let dark = self.look.appearance == Appearance::Dark;
        let accent = if dark { [1.0, 0.518, 0.039] } else { [1.0, 0.478, 0.0] };
        let edge = if dark { [1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0] };
        let line_alpha = if dark { 0.16 } else { 0.12 };
        let hover_alpha = if dark { 0.40 } else { 0.26 };
        let hover_rect = self.hover.map(|index| RECT {
            left: self.margin + self.s(6),
            top: rows[index].top,
            right: self.margin + self.width - self.s(6),
            bottom: rows[index].bottom,
        });
        let hover_radius = self.s(8) as f32;

        let back = self.back.as_mut().expect("back surface");
        back.pixels_mut()[..self.plate.len()].copy_from_slice(&self.plate);
        for line in &lines {
            glass::blend_round_rect(back.pixels_mut(), sw, sh, *line, 0.0, edge, line_alpha, None);
        }
        if let Some(rect) = hover_rect {
            glass::blend_round_rect(
                back.pixels_mut(),
                sw,
                sh,
                rect,
                hover_radius,
                accent,
                hover_alpha,
                None,
            );
        }

        let ink_main = self.ink_main.as_mut().expect("ink surface");
        let ink_dim = self.ink_dim.as_mut().expect("ink surface");
        ink_main.clear();
        ink_dim.clear();
        for ink in [ink_main.dc, ink_dim.dc] {
            let _ = SetBkMode(ink, TRANSPARENT);
            let _ = SetTextColor(ink, COLORREF(0x00FFFFFF));
        }
        for (item, row) in self.items.iter().zip(rows.iter()) {
            let mut rc = *row;
            draw_text(ink_main.dc, item.label, self.font, &mut rc, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
        }
        let _ = GdiFlush();

        let halo = glass::build_halo(ink_main.pixels(), ink_dim.pixels(), sw, sh);
        let strength = match self.look.tier {
            Tier::High => 0.18,
            Tier::Medium => 0.22,
            Tier::Low => 0.30,
            Tier::Off => 0.0,
        };
        glass::apply_ink(
            back.pixels_mut(),
            sw,
            sh,
            ink_main.pixels(),
            ink_dim.pixels(),
            &halo,
            self.look.appearance,
            strength,
        );

        back.present(self.hwnd, at)?;
        std::mem::swap(&mut self.front, &mut self.back);
        Ok(())
    }
}
