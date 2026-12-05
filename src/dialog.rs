//! 液态玻璃对话框引擎：设置、历史、详情三个窗口共用。
//!
//! 做法（由探针验证）：
//! * 窗口是 WS_POPUP + WS_EX_LAYERED，内容由 UpdateLayeredWindow 逐像素提交，
//!   圆角、投影、边缘高光都能做，且不依赖 Windows 11 的系统材质。
//! * 文本输入仍然用真实的 EDIT 子窗口（输入法、选区、撤销都在），但分层窗口
//!   不会合成子窗口，所以：
//!   - 子窗口自己的绘制全部拦截（WM_PAINT / WM_NCPAINT / WM_ERASEBKGND），
//!     否则会直接漏到屏幕上；
//!   - 外观由父窗口用 WM_PRINTCLIENT 打印到一块“键色”临时位图，再由 CPU 把
//!     （打印像素 − 键色）叠加到玻璃底板上；
//!   - 系统光标同样会漏到屏幕上，隐藏后自己画。
//! * 按钮、分段控件、滑块、列表全部自绘，不占用真实子窗口：既避免它们的绘制
//!   路径漏到屏幕，也让外观完全可控。
//! * GDI 往 32 位 DIB 上绘制不会写 alpha 通道，所以所有透明度都来自 CPU 合成。

use crate::card::Look;
use screenword::glass::{self, Appearance, Blurred, Outside, Plate, Surface, Tier};
use std::ffi::c_void;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, GdiFlush, GetDC,
    GetTextMetricsW, HBRUSH, IntersectClipRect, InvalidateRect, ReleaseDC, ScreenToClient,
    SelectClipRgn, SelectObject, SetBkColor, SetBkMode, SetTextColor, SetViewportOrgEx,
    ValidateRect, DRAW_TEXT_FORMAT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HDC, HFONT, HGDIOBJ, OPAQUE, PAINTSTRUCT,
    TEXTMETRICW,
    TRANSPARENT,
};
use windows::Win32::UI::Controls::{
    EM_GETFIRSTVISIBLELINE, EM_GETLINECOUNT, EM_GETRECT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_END, VK_ESCAPE,
    VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

type SubclassProc =
    unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM, usize, usize) -> LRESULT;

#[link(name = "comctl32")]
extern "system" {
    fn SetWindowSubclass(hwnd: HWND, proc: SubclassProc, id: usize, data: usize) -> BOOL;
    fn DefSubclassProc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
}

/// 标题栏高度（面板坐标，DIP）。
pub const TITLE_HEIGHT: i32 = 44;
/// 引擎发给对话框的通知码（WM_COMMAND 的高 16 位）。
pub const NOTIFY_CLICK: usize = 0x2000;
pub const NOTIFY_SELECT: usize = 0x2001;
pub const NOTIFY_SLIDE: usize = 0x2002;
pub const NOTIFY_LIST: usize = 0x2003;
pub const NOTIFY_LIST_OPEN: usize = 0x2004;
pub const NOTIFY_ENTER: usize = 0x2005;

const CARET_TIMER_ID: usize = 21;
const GLASS_TIMER_ID: usize = 22;
const CARET_BLINK_MS: u32 = 530;
const GLASS_REFRESH_MS: u32 = 1200;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Section,
    Label,
    Hint,
    /// 多行段落：自动换行，不截断。
    Paragraph,
}

pub enum Kind {
    Text { text: String, role: Role },
    Field { hwnd: HWND, multiline: bool, readonly: bool },
    Button { text: String, command: usize, primary: bool },
    Segmented { options: Vec<String>, selected: usize, command: usize },
    Slider { value: i32, min: i32, max: i32, command: usize },
    List {
        header: Vec<String>,
        widths: Vec<i32>,
        rows: Vec<Vec<String>>,
        selected: Option<usize>,
        scroll: i32,
        row_height: i32,
        command: usize,
    },
}

pub struct Item {
    pub id: usize,
    /// 面板坐标（DIP）。
    pub rect: RECT,
    pub visible: bool,
    pub enabled: bool,
    pub kind: Kind,
    hover: bool,
    pressed: bool,
    /// 分段控件里悬停的段、列表里悬停的行。
    part: i32,
    /// 已同步到真实子窗口的位置与可见性。
    applied: RECT,
    shown: bool,
}

impl Item {
    fn base(id: usize, kind: Kind) -> Self {
        Self {
            id,
            rect: RECT::default(),
            visible: true,
            enabled: true,
            kind,
            hover: false,
            pressed: false,
            part: -1,
            applied: RECT::default(),
            shown: false,
        }
    }

    pub fn text(id: usize, text: &str, role: Role) -> Self {
        Self::base(id, Kind::Text { text: text.to_string(), role })
    }

    pub fn button(id: usize, text: &str, command: usize, primary: bool) -> Self {
        Self::base(id, Kind::Button { text: text.to_string(), command, primary })
    }

    pub fn segmented(id: usize, options: &[&str], selected: usize, command: usize) -> Self {
        Self::base(
            id,
            Kind::Segmented {
                options: options.iter().map(|s| s.to_string()).collect(),
                selected,
                command,
            },
        )
    }

    pub fn slider(id: usize, value: i32, min: i32, max: i32, command: usize) -> Self {
        Self::base(id, Kind::Slider { value, min, max, command })
    }

    pub fn list(
        id: usize,
        header: &[&str],
        widths: &[i32],
        row_height: i32,
        command: usize,
    ) -> Self {
        Self::base(
            id,
            Kind::List {
                header: header.iter().map(|s| s.to_string()).collect(),
                widths: widths.to_vec(),
                rows: Vec::new(),
                selected: None,
                scroll: 0,
                row_height,
                command,
            },
        )
    }
}

/// 当前外观下用到的颜色（都是 BGR，0..1）。
struct Palette {
    dark: bool,
    accent: [f32; 3],
    field: [f32; 3],
    field_alpha: f32,
    edge: [f32; 3],
    edge_alpha: f32,
    main: [f32; 3],
    dim: [f32; 3],
}

impl Palette {
    fn new(appearance: Appearance) -> Self {
        let dark = appearance == Appearance::Dark;
        Self {
            dark,
            accent: if dark { [1.0, 0.518, 0.039] } else { [1.0, 0.478, 0.0] },
            field: if dark { [0.243, 0.227, 0.227] } else { [1.0, 1.0, 1.0] },
            field_alpha: if dark { 0.62 } else { 0.66 },
            edge: if dark { [1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0] },
            edge_alpha: if dark { 0.16 } else { 0.12 },
            main: if dark { [1.0, 1.0, 1.0] } else { [0.10, 0.08, 0.07] },
            dim: if dark { [0.84, 0.82, 0.80] } else { [0.40, 0.36, 0.33] },
        }
    }
}

fn colorref(c: [f32; 3]) -> u32 {
    let b = (c[0] * 255.0).round().clamp(0.0, 255.0) as u32;
    let g = (c[1] * 255.0).round().clamp(0.0, 255.0) as u32;
    let r = (c[2] * 255.0).round().clamp(0.0, 255.0) as u32;
    (b << 16) | (g << 8) | r
}

fn scale(dpi: u32, v: i32) -> i32 {
    ((v as f64 * dpi as f64 / 96.0).round() as i32).max(1)
}

fn rect_px(r: &RECT, margin: i32, dpi: u32) -> RECT {
    RECT {
        left: margin + scale(dpi, r.left),
        top: margin + scale(dpi, r.top),
        right: margin + scale(dpi, r.right),
        bottom: margin + scale(dpi, r.bottom),
    }
}

fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn message_point(lparam: LPARAM) -> POINT {
    POINT {
        x: (lparam.0 & 0xffff) as i16 as i32,
        y: ((lparam.0 >> 16) & 0xffff) as i16 as i32,
    }
}

fn make_lparam(x: i32, y: i32) -> LPARAM {
    LPARAM((((y as isize) << 16) | (x as isize & 0xffff)) as isize)
}

unsafe fn draw_text(
    hdc: HDC,
    text: &str,
    font: HFONT,
    rect: &mut RECT,
    flags: DRAW_TEXT_FORMAT,
) {
    if text.is_empty() {
        return;
    }
    let old = SelectObject(hdc, HGDIOBJ(font.0));
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    DrawTextW(hdc, &mut units, rect, flags | DT_NOPREFIX);
    SelectObject(hdc, old);
}

unsafe extern "system" fn hide_child(hwnd: HWND, _lparam: LPARAM) -> BOOL {
    let _ = ShowWindow(hwnd, SW_HIDE);
    BOOL(1)
}

/// 隐藏输入框自己带的子窗口（多行 EDIT 的原生滚动条），否则它会直接画到屏幕上。
unsafe fn hide_children(parent: HWND) {
    let _ = EnumChildWindows(parent, Some(hide_child), LPARAM(0));
}

unsafe fn line_height(hwnd: HWND, font: HFONT) -> i32 {
    let hdc = GetDC(hwnd);
    if hdc.is_invalid() {
        return 0;
    }
    let old = SelectObject(hdc, HGDIOBJ(font.0));
    let mut tm = TEXTMETRICW::default();
    let ok = GetTextMetricsW(hdc, &mut tm).as_bool();
    SelectObject(hdc, old);
    let _ = ReleaseDC(hwnd, hdc);
    if ok {
        tm.tmHeight + tm.tmExternalLeading
    } else {
        0
    }
}

/// 多行输入框的细滚动条：原生滚动条已隐藏，这里按总行数与首行位置自绘。
#[allow(clippy::too_many_arguments)]
unsafe fn field_scroll_thumb(
    back: &mut [u8],
    sw: i32,
    sh: i32,
    r: RECT,
    hwnd: HWND,
    font: HFONT,
    dpi: u32,
    color: [f32; 3],
    alpha: f32,
) {
    let total = SendMessageW(hwnd, EM_GETLINECOUNT, WPARAM(0), LPARAM(0)).0 as i32;
    if total <= 0 {
        return;
    }
    let first = SendMessageW(hwnd, EM_GETFIRSTVISIBLELINE, WPARAM(0), LPARAM(0)).0 as i32;
    let line_h = line_height(hwnd, font);
    if line_h <= 0 {
        return;
    }
    let mut format = RECT::default();
    SendMessageW(hwnd, EM_GETRECT, WPARAM(0), LPARAM(&mut format as *mut RECT as isize));
    let visible = ((format.bottom - format.top).max(0) / line_h).max(1);
    let limit = (total - visible).max(0);
    if limit <= 0 {
        return;
    }
    let track_top = r.top + scale(dpi, 6);
    let track_bottom = r.bottom - scale(dpi, 6);
    let track_h = (track_bottom - track_top).max(1);
    let thumb_h = (track_h * visible / total).max(scale(dpi, 24)).min(track_h);
    let ty = track_top
        + ((track_h - thumb_h) as f32 * (first.clamp(0, limit) as f32 / limit as f32)).round()
            as i32;
    let thumb = RECT {
        left: r.right - scale(dpi, 9),
        top: ty,
        right: r.right - scale(dpi, 5),
        bottom: ty + thumb_h,
    };
    glass::blend_round_rect(back, sw, sh, thumb, scale(dpi, 2) as f32, color, alpha, None);
}

unsafe fn ensure(slot: &mut Option<Surface>, size: SIZE) -> windows::core::Result<()> {
    if slot.as_ref().map(|s| s.size != size).unwrap_or(true) {
        *slot = Some(Surface::new(size)?);
    }
    Ok(())
}

unsafe fn notify(hwnd: HWND, id: usize, code: usize, value: isize) {
    SendMessageW(hwnd, WM_COMMAND, WPARAM((code << 16) | (id & 0xffff)), LPARAM(value));
}

fn is_nav_key(vk: u16) -> bool {
    vk == VK_TAB.0 || vk == VK_ESCAPE.0 || vk == VK_RETURN.0
}

/// 输入框子类化：拦截子窗口自己的绘制，转发给父窗口重绘，并隐藏系统光标。
unsafe extern "system" fn field_subclass(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let parent = GetParent(hwnd).unwrap_or_default();
    match msg {
        WM_PAINT => {
            let _ = ValidateRect(hwnd, None);
            let _ = InvalidateRect(parent, None, false);
            LRESULT(0)
        }
        WM_NCPAINT => {
            let _ = InvalidateRect(parent, None, false);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_KEYDOWN if data == 1 && is_nav_key(wparam.0 as u16) => {
            // Tab / Esc / 回车交给对话框处理，输入框自己不使用。
            SendMessageW(parent, msg, wparam, lparam);
            LRESULT(0)
        }
        WM_KEYDOWN | WM_CHAR | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK
        | WM_VSCROLL | WM_HSCROLL | WM_SETFOCUS | WM_KILLFOCUS | WM_ENABLE | WM_SETTEXT
        | WM_SIZE => {
            let result = DefSubclassProc(hwnd, msg, wparam, lparam);
            let _ = HideCaret(hwnd);
            let _ = InvalidateRect(parent, None, false);
            result
        }
        _ => {
            let result = DefSubclassProc(hwnd, msg, wparam, lparam);
            let _ = HideCaret(hwnd);
            result
        }
    }
}

enum Hit {
    Margin,
    Caption,
    Close,
    Item(usize),
    Client,
}

pub struct Dialog {
    pub hwnd: HWND,
    pub title: String,
    /// 面板宽高（DIP）。
    pub width: i32,
    pub height: i32,
    pub items: Vec<Item>,
    /// 逻辑焦点所在项的 id。
    pub focus: Option<usize>,
    /// 0..=80，越大越通透。
    pub clear: u8,
    look: Look,
    dpi: u32,
    hinstance: HINSTANCE,
    fonts: [HFONT; 4],
    epoch: u64,
    plate: Vec<u8>,
    plate_key: Option<(i32, i32, i32, i32, u64)>,
    back: Option<Surface>,
    front: Option<Surface>,
    blank: Option<Surface>,
    ink_main: Option<Surface>,
    ink_dim: Option<Surface>,
    scratch: Option<Surface>,
    field_brush: Option<HBRUSH>,
    caret_on: bool,
    drag: Option<usize>,
    close_hover: bool,
    close_pressed: bool,
    rendering: bool,
    dirty: bool,
    // 是否正处于系统移动/缩放循环中（拖动窗口时为 true）。
    moving: bool,
}

impl Dialog {
    pub fn new(hinstance: HINSTANCE, dpi: u32, fonts: [HFONT; 4], look: Look, clear: u8) -> Self {
        Self {
            hwnd: HWND::default(),
            title: String::new(),
            width: 0,
            height: 0,
            items: Vec::new(),
            focus: None,
            clear,
            look,
            dpi,
            hinstance,
            fonts,
            epoch: 0,
            plate: Vec::new(),
            plate_key: None,
            back: None,
            front: None,
            blank: None,
            ink_main: None,
            ink_dim: None,
            scratch: None,
            field_brush: None,
            caret_on: true,
            drag: None,
            close_hover: false,
            close_pressed: false,
            rendering: false,
            dirty: false,
            moving: false,
        }
    }

    // ---- 外观与尺寸 ----

    pub fn set_look(&mut self, look: Look) {
        if self.look != look {
            self.look = look;
            self.epoch = self.epoch.wrapping_add(1);
            if let Some(brush) = self.field_brush.take() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                }
            }
            self.invalidate();
        }
    }

    pub fn set_clear(&mut self, clear: u8) {
        if self.clear != clear {
            self.clear = clear;
            self.epoch = self.epoch.wrapping_add(1);
            self.invalidate();
        }
    }

    fn metrics(&self) -> (i32, i32) {
        let s = |v: i32| scale(self.dpi, v);
        match self.look.tier {
            Tier::High => (s(26), s(22)),
            Tier::Medium => (s(20), s(20)),
            Tier::Low => (s(14), s(16)),
            Tier::Off => (s(10), s(12)),
        }
    }

    fn close_rect_px(&self, margin: i32) -> RECT {
        rect_px(
            &RECT {
                left: self.width - 24 - 28,
                top: 8,
                right: self.width - 24,
                bottom: 36,
            },
            margin,
            self.dpi,
        )
    }

    pub fn invalidate(&self) {
        if !self.hwnd.0.is_null() {
            let _ = unsafe { InvalidateRect(self.hwnd, None, false) };
        }
    }

    // ---- 窗口 ----

    pub unsafe fn create(
        &mut self,
        class: PCWSTR,
        title: &str,
        width: i32,
        height: i32,
        param: *const c_void,
    ) -> Result<(), String> {
        self.title = title.to_string();
        self.width = width;
        self.height = height;
        let (margin, _) = self.metrics();
        let ow = scale(self.dpi, width) + 2 * margin;
        let oh = scale(self.dpi, height) + 2 * margin;
        let mut x = (GetSystemMetrics(SM_CXSCREEN) - ow) / 2;
        let mut y = (GetSystemMetrics(SM_CYSCREEN) - oh) / 2;
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        x = x.max(vx).min((vx + GetSystemMetrics(SM_CXVIRTUALSCREEN) - ow).max(vx));
        y = y.max(vy).min((vy + GetSystemMetrics(SM_CYVIRTUALSCREEN) - oh).max(vy));
        let mut wide: Vec<u16> = title.encode_utf16().collect();
        wide.push(0);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class,
            PCWSTR(wide.as_ptr()),
            WINDOW_STYLE(WS_POPUP.0 | WS_CLIPCHILDREN.0),
            x,
            y,
            ow,
            oh,
            HWND::default(),
            HMENU::default(),
            self.hinstance,
            Some(param),
        )
        .map_err(|e| format!("创建窗口失败：{e}"))?;
        self.hwnd = hwnd;
        Ok(())
    }

    pub unsafe fn show(&mut self, activate: bool) {
        self.moving = false;
        let _ = self.render(None);
        let _ = ShowWindow(self.hwnd, if activate { SW_SHOWNORMAL } else { SW_SHOWNOACTIVATE });
        let _ = SetTimer(self.hwnd, CARET_TIMER_ID, CARET_BLINK_MS, None);
        let _ = SetTimer(self.hwnd, GLASS_TIMER_ID, GLASS_REFRESH_MS, None);
        if activate {
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub unsafe fn set_size(&mut self, width: i32, height: i32) {
        if (self.width, self.height) == (width, height) || self.hwnd.0.is_null() {
            return;
        }
        self.width = width;
        self.height = height;
        let (margin, _) = self.metrics();
        let ow = scale(self.dpi, width) + 2 * margin;
        let oh = scale(self.dpi, height) + 2 * margin;
        let _ = SetWindowPos(
            self.hwnd,
            None,
            0,
            0,
            ow,
            oh,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        self.epoch = self.epoch.wrapping_add(1);
        self.invalidate();
    }

    // ---- 控件 ----

    pub fn push(&mut self, mut item: Item) {
        if item.rect.right <= item.rect.left || item.rect.bottom <= item.rect.top {
            item.rect = RECT { left: 0, top: 0, right: 10, bottom: 10 };
        }
        self.items.push(item);
    }

    /// 创建一个真实的 EDIT 子窗口（负责输入法、选区、滚动），外观由引擎打印。
    pub unsafe fn add_field(
        &mut self,
        id: usize,
        rect: RECT,
        text: &str,
        password: bool,
        readonly: bool,
        multiline: bool,
    ) -> Result<HWND, String> {
        let (margin, _) = self.metrics();
        let r = rect_px(&rect, margin, self.dpi);
        let mut style = WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0;
        if multiline {
            style |= ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32 | WS_VSCROLL.0;
        } else {
            style |= ES_AUTOHSCROLL as u32;
        }
        if password {
            style |= ES_PASSWORD as u32;
        }
        if readonly {
            style |= ES_READONLY as u32;
        }
        let text = if multiline {
            // EDIT 只认 CRLF 换行：把 \n 和单独的 \r 统一规范成 \r\n。
            text.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n")
        } else {
            text.to_string()
        };
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        wide.push(0);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR(wide.as_ptr()),
            WINDOW_STYLE(style),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            self.hwnd,
            HMENU(id as *mut c_void),
            self.hinstance,
            None,
        )
        .map_err(|e| format!("创建输入框失败：{e}"))?;
        SendMessageW(hwnd, WM_SETFONT, WPARAM(self.fonts[3].0 as usize), LPARAM(1));
        if multiline {
            hide_children(hwnd);
        }
        let _ = SetWindowSubclass(hwnd, field_subclass, id, if multiline { 0 } else { 1 });
        let mut item = Item::base(
            id,
            Kind::Field { hwnd, multiline, readonly },
        );
        item.rect = rect;
        item.applied = r;
        item.shown = true;
        self.items.push(item);
        Ok(hwnd)
    }

    pub fn find(&self, id: usize) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }

    pub fn find_mut(&mut self, id: usize) -> Option<&mut Item> {
        self.items.iter_mut().find(|item| item.id == id)
    }

    pub fn set_rect(&mut self, id: usize, rect: RECT) {
        if let Some(item) = self.find_mut(id) {
            item.rect = rect;
        }
        self.invalidate();
    }

    pub fn set_visible(&mut self, id: usize, visible: bool) {
        if let Some(item) = self.find_mut(id) {
            item.visible = visible;
        }
        self.invalidate();
    }

    pub fn set_enabled(&mut self, id: usize, enabled: bool) {
        if let Some(item) = self.find_mut(id) {
            item.enabled = enabled;
        }
        self.invalidate();
    }

    pub fn set_text(&mut self, id: usize, text: &str) {
        if let Some(item) = self.find_mut(id) {
            if let Kind::Text { text: value, .. } = &mut item.kind {
                *value = text.to_string();
            }
        }
        self.invalidate();
    }

    /// 输入框的真实子窗口句柄（没有这一项时为空句柄）。
    pub fn field(&self, id: usize) -> HWND {
        match self.find(id).map(|item| &item.kind) {
            Some(Kind::Field { hwnd, .. }) => *hwnd,
            _ => HWND::default(),
        }
    }

    pub fn set_title(&mut self, title: &str) {
        self.title = title.to_string();
        self.invalidate();
    }

    pub fn segmented(&self, id: usize) -> usize {
        match self.find(id).map(|item| &item.kind) {
            Some(Kind::Segmented { selected, .. }) => *selected,
            _ => 0,
        }
    }

    pub fn slider(&self, id: usize) -> i32 {
        match self.find(id).map(|item| &item.kind) {
            Some(Kind::Slider { value, .. }) => *value,
            _ => 0,
        }
    }

    pub fn list_selected(&self, id: usize) -> Option<usize> {
        match self.find(id).map(|item| &item.kind) {
            Some(Kind::List { selected, .. }) => *selected,
            _ => None,
        }
    }

    pub fn set_list(&mut self, id: usize, rows: Vec<Vec<String>>) {
        if let Some(item) = self.find_mut(id) {
            if let Kind::List { rows: current, selected, scroll, .. } = &mut item.kind {
                *current = rows;
                *selected = None;
                *scroll = 0;
            }
        }
        self.invalidate();
    }

    // ---- 渲染 ----

    pub unsafe fn render(&mut self, target: Option<HDC>) -> windows::core::Result<()> {
        if self.rendering {
            self.dirty = true;
            return Ok(());
        }
        self.rendering = true;
        let result = self.render_inner(target);
        self.rendering = false;
        if self.dirty {
            self.dirty = false;
            self.invalidate();
        }
        result
    }

    unsafe fn render_inner(&mut self, target: Option<HDC>) -> windows::core::Result<()> {
        let hwnd = self.hwnd;
        let dpi = self.dpi;
        let (margin, radius) = self.metrics();
        let pw = scale(dpi, self.width);
        let ph = scale(dpi, self.height);
        let sw = pw + 2 * margin;
        let sh = ph + 2 * margin;
        let size = SIZE { cx: sw, cy: sh };
        ensure(&mut self.back, size)?;
        ensure(&mut self.front, size)?;
        ensure(&mut self.blank, size)?;
        ensure(&mut self.ink_main, size)?;
        ensure(&mut self.ink_dim, size)?;
        ensure(&mut self.scratch, size)?;

        let mut rect = RECT::default();
        let visible = !hwnd.0.is_null() && IsWindowVisible(hwnd).as_bool();
        if !hwnd.0.is_null() {
            let _ = GetWindowRect(hwnd, &mut rect);
        }
        let at = POINT { x: rect.left, y: rect.top };

        // ---- 玻璃底板（带缓存）----
        let key = (sw, sh, rect.left, rect.top, self.epoch);
        // 拖动期间只复用尺寸相同的缓存底板：不提交全透明帧，也不抓屏。
        let reuse = self.moving
            && self.plate_key.map(|cached| cached.0 == sw && cached.1 == sh).unwrap_or(false);
        if self.plate_key != Some(key) && !reuse {
            let mut blurred: Option<Blurred> = None;
            if self.look.tier.uses_backdrop() {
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
                let (factor, blur_radius, passes) = match self.look.tier {
                    Tier::High => (4, 6, 3),
                    Tier::Medium => (6, 3, 3),
                    _ => (8, 2, 2),
                };
                blurred = captured.map(|b| glass::blur_backdrop(&b, factor, blur_radius, passes));
            }
            let plate = Plate {
                width: pw,
                height: ph,
                margin,
                radius,
                clear: self.clear,
                scale: dpi as f32 / 96.0,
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

        self.sync_fields(margin);

        // ---- 帧 = 底板 + 控件底板 ----
        {
            let back = self.back.as_mut().expect("back");
            back.pixels_mut()[..self.plate.len()].copy_from_slice(&self.plate);
        }
        self.draw_chrome(margin, sw, sh);

        // ---- 文字（墨迹层）----
        {
            // 先把两个墨迹层的 DC 取出来，字段借用结束后再调用 draw_text(&self)。
            let (main_dc, dim_dc) = {
                let main = self.ink_main.as_mut().expect("ink");
                let dim = self.ink_dim.as_mut().expect("ink");
                main.clear();
                dim.clear();
                for ink in [main.dc, dim.dc] {
                    let _ = SetBkMode(ink, TRANSPARENT);
                    let _ = SetTextColor(ink, COLORREF(0x00FFFFFF));
                }
                (main.dc, dim.dc)
            };
            self.draw_text(main_dc, dim_dc, margin);
            let _ = GdiFlush();
        }
        {
            let back = self.back.as_mut().expect("back");
            let main = self.ink_main.as_ref().expect("ink");
            let dim = self.ink_dim.as_ref().expect("ink");
            let halo = glass::build_halo(main.pixels(), dim.pixels(), sw, sh);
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
                main.pixels(),
                dim.pixels(),
                &halo,
                self.look.appearance,
                strength,
            );
        }

        self.print_fields(margin, sw, sh);
        self.draw_caret(margin, sw, sh);

        // ---- 提交 ----
        match target {
            Some(target) => {
                // 截图路径：按真实透明度合成到当前屏幕背景上。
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
                self.back.as_ref().expect("back").alpha_blit(target, 0, 0)?;
            }
            None => {
                self.back.as_ref().expect("back").present(hwnd, at)?;
                std::mem::swap(&mut self.front, &mut self.back);
            }
        }
        Ok(())
    }

    /// 把真实输入框摆到布局给出的位置，并同步可见性。
    unsafe fn sync_fields(&mut self, margin: i32) {
        let dpi = self.dpi;
        for item in self.items.iter_mut() {
            let Kind::Field { hwnd, .. } = &item.kind else {
                continue;
            };
            let r = rect_px(&item.rect, margin, dpi);
            if item.shown != item.visible {
                let _ = ShowWindow(*hwnd, if item.visible { SW_SHOWNA } else { SW_HIDE });
                item.shown = item.visible;
            }
            let moved = item.applied.left != r.left
                || item.applied.top != r.top
                || item.applied.right != r.right
                || item.applied.bottom != r.bottom;
            if moved {
                let _ = SetWindowPos(
                    *hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                item.applied = r;
            }
        }
    }

    /// 控件底板：字段、按钮、分段、滑块、列表、关闭按钮。
    unsafe fn draw_chrome(&mut self, margin: i32, sw: i32, sh: i32) {
        let dpi = self.dpi;
        let s = |v: i32| scale(dpi, v);
        let pal = Palette::new(self.look.appearance);
        let white = [1.0, 1.0, 1.0];
        let black = [0.0, 0.0, 0.0];
        let focus = self.current_focus_id();
        let close = self.close_rect_px(margin);
        let (close_hover, close_pressed) = (self.close_hover, self.close_pressed);
        let back = self.back.as_mut().expect("back").pixels_mut();

        if close_hover || close_pressed {
            let alpha = if close_pressed { 0.26 } else { 0.14 };
            let color = if pal.dark { white } else { black };
            let r = (close.right - close.left) as f32 * 0.5;
            glass::blend_round_rect(back, sw, sh, close, r, color, alpha, None);
        }

        for item in &self.items {
            if !item.visible {
                continue;
            }
            let r = rect_px(&item.rect, margin, dpi);
            let dim = if item.enabled { 1.0 } else { 0.45 };
            let ring = focus == Some(item.id);
            let ring_edge = Some((pal.accent, 0.95, s(2) as f32));
            match &item.kind {
                Kind::Text { .. } => {}
                Kind::Field { hwnd, readonly, multiline } => {
                    let alpha = pal.field_alpha * if *readonly { 0.6 } else { 1.0 } * dim;
                    let edge = if ring {
                        ring_edge
                    } else {
                        Some((pal.edge, pal.edge_alpha, s(1) as f32))
                    };
                    glass::blend_round_rect(back, sw, sh, r, s(8) as f32, pal.field, alpha, edge);
                    if *multiline {
                        let (color, thumb_alpha) = if pal.dark { (white, 0.34) } else { (black, 0.30) };
                        field_scroll_thumb(
                            back,
                            sw,
                            sh,
                            r,
                            *hwnd,
                            self.fonts[3],
                            dpi,
                            color,
                            thumb_alpha,
                        );
                    }
                }
                Kind::Button { primary, .. } => {
                    let bump = if item.pressed {
                        0.14
                    } else if item.hover {
                        0.08
                    } else {
                        0.0
                    };
                    // 深色主按钮用强调色染色，而不是继续叠白：白字压在偏蓝的玻璃上
                    // 比压在提亮的玻璃上清楚得多，色域低、对比度差的屏幕上尤其明显。
                    let (color, alpha) = if *primary && pal.dark {
                        (pal.accent, 0.30 + bump)
                    } else if *primary {
                        (white, 0.55 + 0.35 + bump)
                    } else {
                        (white, (if pal.dark { 0.12 } else { 0.55 }) + bump)
                    };
                    let edge = if ring {
                        ring_edge
                    } else {
                        Some((pal.edge, if *primary { 0.22 } else { 0.12 }, s(1) as f32))
                    };
                    glass::blend_round_rect(back, sw, sh, r, s(10) as f32, color, alpha * dim, edge);
                }
                Kind::Segmented { options, selected, .. } => {
                    let radius = (r.bottom - r.top) as f32 * 0.5;
                    let track = if pal.dark { 0.26 } else { 0.09 };
                    glass::blend_round_rect(
                        back,
                        sw,
                        sh,
                        r,
                        radius,
                        black,
                        track,
                        Some((pal.edge, 0.08, s(1) as f32)),
                    );
                    let n = options.len().max(1) as i32;
                    let seg_w = (r.right - r.left) as f32 / n as f32;
                    for i in 0..n {
                        let seg = RECT {
                            left: r.left + (seg_w * i as f32).round() as i32,
                            top: r.top,
                            right: r.left + (seg_w * (i + 1) as f32).round() as i32,
                            bottom: r.bottom,
                        };
                        let pill = RECT {
                            left: seg.left + s(2),
                            top: seg.top + s(2),
                            right: seg.right - s(2),
                            bottom: seg.bottom - s(2),
                        };
                        let pill_r = (pill.bottom - pill.top) as f32 * 0.5;
                        if i as usize == *selected {
                            let edge = if ring {
                                ring_edge
                            } else {
                                Some((pal.edge, if pal.dark { 0.30 } else { 0.12 }, s(1) as f32))
                            };
                            glass::blend_round_rect(
                                back,
                                sw,
                                sh,
                                pill,
                                pill_r,
                                white,
                                (if pal.dark { 0.22 } else { 0.92 }) * dim,
                                edge,
                            );
                        } else if item.hover && item.part == i {
                            glass::blend_round_rect(
                                back,
                                sw,
                                sh,
                                pill,
                                pill_r,
                                white,
                                if pal.dark { 0.07 } else { 0.35 },
                                None,
                            );
                        }
                    }
                }
                Kind::Slider { value, min, max, .. } => {
                    let track_h = s(4);
                    let cy = (r.top + r.bottom) / 2;
                    let pad = s(10);
                    let (x0, x1) = (r.left + pad, r.right - pad);
                    let track = RECT {
                        left: x0,
                        top: cy - track_h / 2,
                        right: x1,
                        bottom: cy + (track_h - track_h / 2),
                    };
                    let track_r = track_h as f32 * 0.5;
                    let track_color = if pal.dark { white } else { black };
                    glass::blend_round_rect(
                        back,
                        sw,
                        sh,
                        track,
                        track_r,
                        track_color,
                        (if pal.dark { 0.22 } else { 0.16 }) * dim,
                        None,
                    );
                    let t = (*value - *min) as f32 / (*max - *min).max(1) as f32;
                    let tx = x0 + ((x1 - x0) as f32 * t.clamp(0.0, 1.0)).round() as i32;
                    if tx > x0 {
                        let filled = RECT { left: x0, top: track.top, right: tx, bottom: track.bottom };
                        glass::blend_round_rect(
                            back,
                            sw,
                            sh,
                            filled,
                            track_r,
                            pal.accent,
                            0.95 * dim,
                            None,
                        );
                    }
                    let radius = if item.pressed || item.hover { s(11) } else { s(9) };
                    let thumb = RECT {
                        left: tx - radius,
                        top: cy - radius,
                        right: tx + radius,
                        bottom: cy + radius,
                    };
                    let edge = if ring {
                        ring_edge
                    } else {
                        Some((black, 0.22, s(1) as f32))
                    };
                    glass::blend_round_rect(
                        back,
                        sw,
                        sh,
                        thumb,
                        radius as f32,
                        white,
                        dim,
                        edge,
                    );
                }
                Kind::List { rows, selected, scroll, row_height, header, .. } => {
                    let edge = if ring {
                        ring_edge
                    } else {
                        Some((pal.edge, pal.edge_alpha, s(1) as f32))
                    };
                    glass::blend_round_rect(
                        back,
                        sw,
                        sh,
                        r,
                        s(10) as f32,
                        pal.field,
                        pal.field_alpha * 0.8,
                        edge,
                    );
                    let head_h = if header.is_empty() { 0 } else { s(32) };
                    let row_h = s(*row_height);
                    let body_top = r.top + head_h;
                    let body_bottom = r.bottom - s(4);
                    if item.hover && item.part >= 0 && Some(item.part as usize) != *selected {
                        let y = body_top + item.part * row_h - *scroll;
                        let top = y.max(body_top);
                        let bottom = (y + row_h).min(body_bottom);
                        if bottom > top {
                            let pill = RECT {
                                left: r.left + s(4),
                                top,
                                right: r.right - s(12),
                                bottom,
                            };
                            glass::blend_round_rect(
                                back,
                                sw,
                                sh,
                                pill,
                                s(8) as f32,
                                white,
                                if pal.dark { 0.07 } else { 0.40 },
                                None,
                            );
                        }
                    }
                    if let Some(sel) = selected {
                        let y = body_top + *sel as i32 * row_h - *scroll;
                        let top = y.max(body_top);
                        let bottom = (y + row_h).min(body_bottom);
                        if bottom > top {
                            let pill = RECT {
                                left: r.left + s(4),
                                top,
                                right: r.right - s(12),
                                bottom,
                            };
                            glass::blend_round_rect(
                                back,
                                sw,
                                sh,
                                pill,
                                s(8) as f32,
                                pal.accent,
                                if pal.dark { 0.40 } else { 0.26 },
                                None,
                            );
                        }
                    }
                    // 细滚动条
                    let limit = (rows.len() as i32 * row_h - (body_bottom - body_top)).max(0);
                    if limit > 0 {
                        let track_top = body_top + s(4);
                        let track_bottom = body_bottom - s(4);
                        let track_h = (track_bottom - track_top).max(1);
                        let thumb_h = (track_h * (body_bottom - body_top) / (rows.len() as i32 * row_h))
                            .max(s(24))
                            .min(track_h);
                        let ty = track_top
                            + ((track_h - thumb_h) as f32 * (*scroll as f32 / limit as f32)).round() as i32;
                        let thumb = RECT {
                            left: r.right - s(9),
                            top: ty,
                            right: r.right - s(5),
                            bottom: ty + thumb_h,
                        };
                        glass::blend_round_rect(
                            back,
                            sw,
                            sh,
                            thumb,
                            s(2) as f32,
                            if pal.dark { white } else { black },
                            if pal.dark { 0.34 } else { 0.30 },
                            None,
                        );
                    }
                }
            }
        }
    }

    /// 文字：标题、标签、按钮、分段、列表。
    unsafe fn draw_text(&self, main: HDC, dim: HDC, margin: i32) {
        let dpi = self.dpi;
        let s = |v: i32| scale(dpi, v);
        let [small, body, strong, _] = self.fonts;
        let single = DT_VCENTER | DT_SINGLELINE;

        let mut title = RECT {
            left: margin + s(24),
            top: margin + s(8),
            right: margin + s(self.width - 60),
            bottom: margin + s(36),
        };
        draw_text(main, &self.title, strong, &mut title, DT_LEFT | single | DT_END_ELLIPSIS);
        let mut close = self.close_rect_px(margin);
        draw_text(main, "×", body, &mut close, DT_CENTER | single);

        for item in &self.items {
            if !item.visible {
                continue;
            }
            let r = rect_px(&item.rect, margin, dpi);
            let ink = if item.enabled { main } else { dim };
            match &item.kind {
                Kind::Text { text, role } => {
                    let font = match role {
                        Role::Section => strong,
                        Role::Label | Role::Paragraph => body,
                        Role::Hint => small,
                    };
                    let target = match role {
                        Role::Hint => dim,
                        _ => ink,
                    };
                    let mut rc = r;
                    if *role == Role::Paragraph {
                        draw_text(target, text, font, &mut rc, DT_LEFT | DT_WORDBREAK);
                    } else {
                        draw_text(target, text, font, &mut rc, DT_LEFT | single | DT_END_ELLIPSIS);
                    }
                }
                Kind::Button { text, .. } => {
                    let mut rc = r;
                    draw_text(ink, text, body, &mut rc, DT_CENTER | single);
                }
                Kind::Segmented { options, selected, .. } => {
                    let n = options.len().max(1) as i32;
                    let seg_w = (r.right - r.left) as f32 / n as f32;
                    for (i, option) in options.iter().enumerate() {
                        let mut rc = RECT {
                            left: r.left + (seg_w * i as f32).round() as i32,
                            top: r.top,
                            right: r.left + (seg_w * (i + 1) as f32).round() as i32,
                            bottom: r.bottom,
                        };
                        let target = if i == *selected { main } else { dim };
                        draw_text(target, option, body, &mut rc, DT_CENTER | single | DT_END_ELLIPSIS);
                    }
                }
                Kind::List { header, widths, rows, scroll, row_height, .. } => {
                    let head_h = if header.is_empty() { 0 } else { s(32) };
                    let row_h = s(*row_height);
                    let body_top = r.top + head_h;
                    let body_bottom = r.bottom - s(4);
                    let mut x = r.left + s(14);
                    let text_right = r.right - s(16);
                    for (i, cell) in header.iter().enumerate() {
                        let w = widths.get(i).map(|v| s(*v)).unwrap_or(0);
                        let mut rc = RECT {
                            left: x,
                            top: r.top,
                            right: (x + w - s(10)).min(text_right),
                            bottom: body_top,
                        };
                        draw_text(dim, cell, small, &mut rc, DT_LEFT | single | DT_END_ELLIPSIS);
                        x += w;
                    }
                    for ink in [main, dim] {
                        let _ = IntersectClipRect(ink, r.left, body_top, text_right, body_bottom);
                    }
                    let first = (*scroll / row_h.max(1)).max(0) as usize;
                    let last = ((*scroll + (body_bottom - body_top)) / row_h.max(1) + 1).max(0) as usize;
                    for index in first..last.min(rows.len()) {
                        let y = body_top + index as i32 * row_h - *scroll;
                        let mut x = r.left + s(14);
                        for (i, cell) in rows[index].iter().enumerate() {
                            let w = widths.get(i).map(|v| s(*v)).unwrap_or(0);
                            let mut rc = RECT {
                                left: x,
                                top: y,
                                right: (x + w - s(10)).min(text_right),
                                bottom: y + row_h,
                            };
                            let target = if i == 0 { dim } else { main };
                            draw_text(target, cell, body, &mut rc, DT_LEFT | single | DT_END_ELLIPSIS);
                            x += w;
                        }
                    }
                    for ink in [main, dim] {
                        let _ = SelectClipRgn(ink, None);
                    }
                }
                Kind::Slider { .. } | Kind::Field { .. } => {}
            }
        }
    }

    /// 真实输入框：印到键色临时位图，再把差值叠加到底板。
    unsafe fn print_fields(&mut self, margin: i32, sw: i32, sh: i32) {
        let dpi = self.dpi;
        let pal = Palette::new(self.look.appearance);
        let key = pal.field;
        let key_ref = colorref(key);
        for item in &self.items {
            let Kind::Field { hwnd, readonly, .. } = &item.kind else {
                continue;
            };
            if !item.visible {
                continue;
            }
            let r = rect_px(&item.rect, margin, dpi);
            let (cw, ch) = (r.right - r.left, r.bottom - r.top);
            if cw <= 0 || ch <= 0 {
                continue;
            }
            {
                let scratch = self.scratch.as_mut().expect("scratch");
                glass::fill_key(scratch.pixels_mut(), sw, sh, cw, ch, key);
            }
            let dc = self.scratch.as_ref().expect("scratch").dc;
            // 控件会按自己的客户区设置裁剪区，所以从 (0,0) 打印并在每次打印前复位 DC。
            let _ = SelectClipRgn(dc, None);
            let _ = SetViewportOrgEx(dc, 0, 0, None);
            let _ = SetBkMode(dc, OPAQUE);
            let _ = SetBkColor(dc, COLORREF(key_ref));
            let text = if *readonly { pal.dim } else { pal.main };
            let _ = SetTextColor(dc, COLORREF(colorref(text)));
            SendMessageW(*hwnd, WM_PRINTCLIENT, WPARAM(dc.0 as usize), LPARAM(0));
            let _ = GdiFlush();
            let back = self.back.as_mut().expect("back").pixels_mut();
            let scratch = self.scratch.as_ref().expect("scratch").pixels();
            glass::transfer_keyed(back, sw, sh, r, scratch, sw, key);
        }
    }

    /// 自绘光标：系统光标在分层窗口里不可见（还会漏到屏幕上）。
    unsafe fn draw_caret(&mut self, margin: i32, sw: i32, sh: i32) {
        if !self.caret_on || sw <= 0 || sh <= 0 {
            return;
        }
        let focus = GetFocus();
        if focus.0.is_null() {
            return;
        }
        let mut at = POINT::default();
        if GetCaretPos(&mut at).is_err() {
            return;
        }
        let dpi = self.dpi;
        let pal = Palette::new(self.look.appearance);
        let Some(item) = self.items.iter().find(|item| {
            item.visible && matches!(&item.kind, Kind::Field { hwnd, .. } if *hwnd == focus)
        }) else {
            return;
        };
        let r = rect_px(&item.rect, margin, dpi);
        let x = r.left + at.x;
        let y = r.top + at.y;
        let h = scale(dpi, 19);
        if x < r.left || x >= r.right || y < r.top || y >= r.bottom {
            return;
        }
        let back = self.back.as_mut().expect("back").pixels_mut();
        let bytes = [
            (pal.main[0] * 255.0).round() as u8,
            (pal.main[1] * 255.0).round() as u8,
            (pal.main[2] * 255.0).round() as u8,
        ];
        let w = sw as usize;
        for yy in y..(y + h).min(r.bottom) {
            for xx in x..(x + scale(dpi, 1)).min(r.right) {
                let o = (yy as usize * w + xx as usize) * 4;
                if o + 3 < back.len() {
                    back[o] = bytes[0];
                    back[o + 1] = bytes[1];
                    back[o + 2] = bytes[2];
                }
            }
        }
    }

    // ---- 命中测试 ----

    fn hit(&self, x: i32, y: i32) -> Hit {
        let (margin, _) = self.metrics();
        let pw = scale(self.dpi, self.width);
        let ph = scale(self.dpi, self.height);
        if x < margin || y < margin || x >= margin + pw || y >= margin + ph {
            return Hit::Margin;
        }
        if y < margin + scale(self.dpi, TITLE_HEIGHT) {
            let close = self.close_rect_px(margin);
            return if contains(&close, x, y) { Hit::Close } else { Hit::Caption };
        }
        for (index, item) in self.items.iter().enumerate() {
            if item.visible && contains(&rect_px(&item.rect, margin, self.dpi), x, y) {
                return Hit::Item(index);
            }
        }
        Hit::Client
    }

    /// 鼠标落在控件的哪一部分：分段控件的段、列表的行。
    fn part_of(&self, index: usize, p: POINT) -> i32 {
        let (margin, _) = self.metrics();
        let item = &self.items[index];
        let r = rect_px(&item.rect, margin, self.dpi);
        match &item.kind {
            Kind::Segmented { options, .. } => {
                let n = options.len().max(1) as i32;
                let seg_w = (r.right - r.left) as f32 / n as f32;
                (((p.x - r.left) as f32 / seg_w).floor() as i32).clamp(0, n - 1)
            }
            Kind::List { rows, scroll, row_height, header, .. } => {
                let head_h = if header.is_empty() { 0 } else { scale(self.dpi, 32) };
                let row_h = scale(self.dpi, *row_height);
                let body_top = r.top + head_h;
                let body_bottom = r.bottom - scale(self.dpi, 4);
                if p.y < body_top || p.y >= body_bottom || rows.is_empty() {
                    return -1;
                }
                let index = (p.y - body_top + *scroll) / row_h.max(1);
                if index < 0 || index as usize >= rows.len() {
                    -1
                } else {
                    index
                }
            }
            _ => -1,
        }
    }

    // ---- 输入 ----

    unsafe fn mouse_down(&mut self, hwnd: HWND, p: POINT) {
        let hit = self.hit(p.x, p.y);
        let index = match hit {
            Hit::Close => {
                self.close_pressed = true;
                SetCapture(hwnd);
                self.invalidate();
                return;
            }
            Hit::Item(index) => index,
            Hit::Client | Hit::Caption => {
                let _ = SetFocus(hwnd);
                self.focus = None;
                self.invalidate();
                return;
            }
            Hit::Margin => return,
        };
        if !self.items[index].enabled {
            return;
        }
        let (margin, _) = self.metrics();
        let r = rect_px(&self.items[index].rect, margin, self.dpi);
        let (lx, ly) = (p.x - r.left, p.y - r.top);
        let id = self.items[index].id;
        self.focus = Some(id);
        // 先算出要做的动作并结束对控件的借用，再发消息（消息处理里可能再次访问对话框）。
        enum Action {
            None,
            Field(HWND),
            Capture,
            Notify(usize, usize, isize),
        }
        #[allow(unused_assignments)]
        let mut action = Action::None;
        {
            let item = &mut self.items[index];
            match &mut item.kind {
                Kind::Field { hwnd, .. } => action = Action::Field(*hwnd),
                Kind::Button { .. } => {
                    item.pressed = true;
                    action = Action::Capture;
                }
                Kind::Segmented { options, selected, command } => {
                    let n = options.len().max(1) as i32;
                    let seg_w = (r.right - r.left) as f32 / n as f32;
                    let next = ((lx as f32 / seg_w).floor() as i32).clamp(0, n - 1) as usize;
                    if *selected != next {
                        *selected = next;
                        action = Action::Notify(*command, NOTIFY_SELECT, next as isize);
                    } else {
                        action = Action::Capture;
                    }
                }
                Kind::Slider { value, min, max, command } => {
                    let pad = scale(self.dpi, 10);
                    let (x0, x1) = (pad, (r.right - r.left) - pad);
                    let t = ((lx - x0) as f32 / (x1 - x0).max(1) as f32).clamp(0.0, 1.0);
                    *value = (*min + ((*max - *min) as f32 * t).round() as i32).clamp(*min, *max);
                    item.pressed = true;
                    action = Action::Notify(*command, NOTIFY_SLIDE, *value as isize);
                }
                Kind::List { rows, selected, scroll, row_height, header, command, .. } => {
                    let head_h = if header.is_empty() { 0 } else { scale(self.dpi, 32) };
                    let row_h = scale(self.dpi, *row_height);
                    let body_top = head_h;
                    let body_bottom = (r.bottom - r.top) - scale(self.dpi, 4);
                    let limit = (rows.len() as i32 * row_h - (body_bottom - body_top)).max(0);
                    if lx >= (r.right - r.left) - scale(self.dpi, 16) && limit > 0 {
                        // 点在滚动条上：把滑块中心移到点击处并开始拖动。
                        let track_h = (body_bottom - body_top - scale(self.dpi, 8)).max(1);
                        let thumb_h = (track_h * (body_bottom - body_top)
                            / (rows.len() as i32 * row_h).max(1))
                        .max(scale(self.dpi, 24))
                        .min(track_h);
                        let free = (track_h - thumb_h).max(1);
                        let t = ((ly - body_top - scale(self.dpi, 4) - thumb_h / 2) as f32 / free as f32)
                            .clamp(0.0, 1.0);
                        *scroll = (limit as f32 * t).round() as i32;
                        action = Action::Capture;
                    } else {
                        let row = (ly - body_top + *scroll) / row_h.max(1);
                        if row >= 0 && (row as usize) < rows.len() {
                            *selected = Some(row as usize);
                            action = Action::Notify(*command, NOTIFY_LIST, row as isize);
                        } else {
                            action = Action::Capture;
                        }
                    }
                }
                Kind::Text { .. } => action = Action::Capture,
            }
        }
        match action {
            Action::None => {}
            Action::Field(field) => {
                let _ = SetFocus(field);
                SendMessageW(field, WM_LBUTTONDOWN, WPARAM(1), make_lparam(lx, ly));
                SendMessageW(field, WM_LBUTTONUP, WPARAM(0), make_lparam(lx, ly));
            }
            Action::Capture => {
                SetCapture(hwnd);
                let _ = SetFocus(hwnd);
            }
            Action::Notify(command, code, value) => {
                let _ = SetFocus(hwnd);
                self.drag = Some(id);
                notify(hwnd, command, code, value);
            }
        }
        self.caret_on = true;
        self.invalidate();
    }

    unsafe fn mouse_double(&mut self, hwnd: HWND, p: POINT) {
        let index = match self.hit(p.x, p.y) {
            Hit::Item(index) if self.items[index].enabled => index,
            _ => return,
        };
        let (margin, _) = self.metrics();
        let r = rect_px(&self.items[index].rect, margin, self.dpi);
        let (lx, ly) = (p.x - r.left, p.y - r.top);
        let mut field = HWND::default();
        let mut open = None;
        if let Kind::Field { hwnd, .. } = &self.items[index].kind {
            field = *hwnd;
        }
        if let Kind::List { selected, command, .. } = &self.items[index].kind {
            open = selected.map(|row| (*command, row));
        }
        if !field.0.is_null() {
            let _ = SetFocus(field);
            SendMessageW(field, WM_LBUTTONDBLCLK, WPARAM(1), make_lparam(lx, ly));
            SendMessageW(field, WM_LBUTTONUP, WPARAM(0), make_lparam(lx, ly));
        } else if let Some((command, row)) = open {
            notify(hwnd, command, NOTIFY_LIST_OPEN, row as isize);
        }
        self.invalidate();
    }

    unsafe fn mouse_move(&mut self, hwnd: HWND, p: POINT) {
        let hit = self.hit(p.x, p.y);
        let mut changed = false;
        let close = matches!(hit, Hit::Close);
        if close != self.close_hover {
            self.close_hover = close;
            changed = true;
        }
        let hover = match hit {
            Hit::Item(index) => Some(index),
            _ => None,
        };
        let part = hover.map(|index| self.part_of(index, p)).unwrap_or(-1);
        for (index, item) in self.items.iter_mut().enumerate() {
            let over = hover == Some(index) && item.enabled;
            let item_part = if over { part } else { -1 };
            if item.hover != over || item.part != item_part {
                item.hover = over;
                item.part = item_part;
                changed = true;
            }
        }
        if let Some(id) = self.drag {
            if let Some(index) = self.items.iter().position(|item| item.id == id) {
                let (margin, _) = self.metrics();
                let r = rect_px(&self.items[index].rect, margin, self.dpi);
                let (lx, ly) = (p.x - r.left, p.y - r.top);
                let mut event = None;
                {
                    let item = &mut self.items[index];
                    match &mut item.kind {
                        Kind::Slider { value, min, max, command } => {
                            let pad = scale(self.dpi, 10);
                            let (x0, x1) = (pad, (r.right - r.left) - pad);
                            let t = ((lx - x0) as f32 / (x1 - x0).max(1) as f32).clamp(0.0, 1.0);
                            let next =
                                (*min + ((*max - *min) as f32 * t).round() as i32).clamp(*min, *max);
                            if next != *value {
                                *value = next;
                                event = Some((*command, NOTIFY_SLIDE, next as isize));
                            }
                        }
                        Kind::List { rows, scroll, row_height, header, .. } => {
                            let head_h = if header.is_empty() { 0 } else { scale(self.dpi, 32) };
                            let row_h = scale(self.dpi, *row_height);
                            let body_top = head_h;
                            let body_bottom = (r.bottom - r.top) - scale(self.dpi, 4);
                            let limit =
                                (rows.len() as i32 * row_h - (body_bottom - body_top)).max(0);
                            if limit > 0 {
                                let track_h = (body_bottom - body_top - scale(self.dpi, 8)).max(1);
                                let thumb_h = (track_h * (body_bottom - body_top)
                                    / (rows.len() as i32 * row_h).max(1))
                                .max(scale(self.dpi, 24))
                                .min(track_h);
                                let free = (track_h - thumb_h).max(1);
                                let t = ((ly - body_top - scale(self.dpi, 4) - thumb_h / 2)
                                    as f32
                                    / free as f32)
                                    .clamp(0.0, 1.0);
                                let next = (limit as f32 * t).round() as i32;
                                if next != *scroll {
                                    *scroll = next;
                                    changed = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if let Some((command, code, value)) = event {
                    notify(hwnd, command, code, value);
                    changed = true;
                }
            }
        }
        if changed {
            self.invalidate();
        }
    }

    unsafe fn mouse_up(&mut self, hwnd: HWND, p: POINT) {
        let _ = ReleaseCapture();
        self.drag = None;
        if self.close_pressed {
            self.close_pressed = false;
            if matches!(self.hit(p.x, p.y), Hit::Close) {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            self.invalidate();
            return;
        }
        let mut click = None;
        for item in self.items.iter_mut() {
            if item.pressed {
                item.pressed = false;
                if let Kind::Button { command, .. } = &item.kind {
                    click = Some((item.id, *command));
                }
            }
        }
        if let Some((id, command)) = click {
            let over = match self.hit(p.x, p.y) {
                Hit::Item(index) => self.items[index].id == id,
                _ => false,
            };
            if over {
                notify(hwnd, command, NOTIFY_CLICK, 0);
            }
        }
        self.invalidate();
    }

    unsafe fn wheel(&mut self, hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
        let mut p = message_point(lparam);
        let _ = ScreenToClient(hwnd, &mut p);
        let delta = (wparam.0 >> 16) as i16 as i32;
        let index = match self.hit(p.x, p.y) {
            Hit::Item(index) if self.items[index].enabled => index,
            _ => return,
        };
        let mut field = HWND::default();
        let mut multiline = false;
        {
            let item = &mut self.items[index];
            match &mut item.kind {
                Kind::Field { hwnd, multiline: multi, .. } => {
                    field = *hwnd;
                    multiline = *multi;
                }
                Kind::List { rows, scroll, row_height, header, .. } => {
                    let row_h = scale(self.dpi, *row_height);
                    let head_h = if header.is_empty() { 0 } else { scale(self.dpi, 32) };
                    let body = (item.rect.bottom - item.rect.top) - head_h - scale(self.dpi, 4);
                    let limit = (rows.len() as i32 * row_h - body).max(0);
                    *scroll = (*scroll - delta * row_h * 3 / 120).clamp(0, limit);
                }
                _ => {}
            }
        }
        if !field.0.is_null() {
            if multiline {
                // 原生滚动条已隐藏，EDIT 不一定自己处理滚轮，这里直接按行滚动。
                let lines = (delta.abs() * 3 / 120).max(1);
                let code = if delta < 0 { SB_LINEDOWN.0 } else { SB_LINEUP.0 };
                for _ in 0..lines {
                    SendMessageW(field, WM_VSCROLL, WPARAM(code as usize), LPARAM(0));
                }
            } else {
                SendMessageW(field, WM_MOUSEWHEEL, wparam, lparam);
            }
        }
        self.invalidate();
    }

    unsafe fn set_focus(&mut self, hwnd: HWND, index: usize) {
        let id = self.items[index].id;
        self.focus = Some(id);
        let mut field = HWND::default();
        if let Kind::Field { hwnd: target, .. } = &self.items[index].kind {
            field = *target;
        }
        let _ = SetFocus(if field.0.is_null() { hwnd } else { field });
        self.caret_on = true;
        self.invalidate();
    }

    /// 当前焦点控件的 id：真实键盘焦点落在某个输入框上时以它为准。
    /// 用户直接点输入框时消息发给子窗口、不经过引擎，引擎自己的记录会过期，
    /// 继续用它会让 Tab 跳到错误的位置、焦点环也画在旧控件上。
    unsafe fn current_focus_id(&self) -> Option<usize> {
        let focus = GetFocus();
        if !focus.0.is_null() {
            if let Some(item) = self.items.iter().find(|item| {
                item.visible && matches!(&item.kind, Kind::Field { hwnd, .. } if *hwnd == focus)
            }) {
                return Some(item.id);
            }
        }
        self.focus
    }

    unsafe fn current_index(&self) -> Option<usize> {
        let id = self.current_focus_id()?;
        self.items.iter().position(|item| item.id == id)
    }

    fn tab_order(&self) -> Vec<usize> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.visible && item.enabled && !matches!(item.kind, Kind::Text { .. })
            })
            .map(|(index, _)| index)
            .collect()
    }

    unsafe fn move_focus(&mut self, hwnd: HWND, back: bool) {
        let order = self.tab_order();
        if order.is_empty() {
            return;
        }
        let current = self
            .current_index()
            .and_then(|index| order.iter().position(|&i| i == index));
        let next = match current {
            Some(pos) => {
                if back {
                    (pos + order.len() - 1) % order.len()
                } else {
                    (pos + 1) % order.len()
                }
            }
            None => {
                if back {
                    order.len() - 1
                } else {
                    0
                }
            }
        };
        self.set_focus(hwnd, order[next]);
    }

    unsafe fn key_down(&mut self, hwnd: HWND, wparam: WPARAM) -> bool {
        let vk = wparam.0 as u16;
        if vk == VK_ESCAPE.0 {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            return true;
        }
        if vk == VK_TAB.0 {
            self.move_focus(hwnd, GetKeyState(0x10) < 0);
            return true;
        }
        let Some(index) = self.current_index() else {
            return vk == VK_RETURN.0;
        };
        if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            let mut event = None;
            if let Kind::Button { command, .. } = &self.items[index].kind {
                event = Some((*command, NOTIFY_CLICK, 0));
            } else if let Kind::List { selected, command, .. } = &self.items[index].kind {
                event = selected.map(|row| (*command, NOTIFY_LIST_OPEN, row as isize));
            } else if vk == VK_RETURN.0 {
                event = Some((0, NOTIFY_ENTER, 0));
            }
            if let Some((command, code, value)) = event {
                notify(hwnd, command, code, value);
            }
            return true;
        }
        let step = if vk == VK_LEFT.0 {
            -1
        } else if vk == VK_RIGHT.0 {
            1
        } else {
            0
        };
        if step != 0 {
            let mut event = None;
            {
                let item = &mut self.items[index];
                match &mut item.kind {
                    Kind::Segmented { options, selected, command } => {
                        let next = (*selected as i32 + step).clamp(0, options.len() as i32 - 1) as usize;
                        if next != *selected {
                            *selected = next;
                            event = Some((*command, NOTIFY_SELECT, next as isize));
                        }
                    }
                    Kind::Slider { value, min, max, command } => {
                        let next = (*value + step * 4).clamp(*min, *max);
                        if next != *value {
                            *value = next;
                            event = Some((*command, NOTIFY_SLIDE, next as isize));
                        }
                    }
                    _ => {}
                }
            }
            if let Some((command, code, value)) = event {
                notify(hwnd, command, code, value);
            }
            self.invalidate();
            return true;
        }
        if !matches!(self.items[index].kind, Kind::List { .. }) {
            return false;
        }
        let mut event = None;
        {
            let item = &mut self.items[index];
            if let Kind::List { rows, selected, scroll, row_height, header, command, .. } =
                &mut item.kind
            {
                let row_h = scale(self.dpi, *row_height);
                let head_h = if header.is_empty() { 0 } else { scale(self.dpi, 32) };
                let body = (item.rect.bottom - item.rect.top) - head_h - scale(self.dpi, 4);
                let page = (body / row_h.max(1)).max(1);
                let last = rows.len() as i32 - 1;
                let current = selected.map(|row| row as i32).unwrap_or(0);
                let next = if vk == VK_UP.0 {
                    current - 1
                } else if vk == VK_DOWN.0 {
                    current + 1
                } else if vk == VK_PRIOR.0 {
                    current - page
                } else if vk == VK_NEXT.0 {
                    current + page
                } else if vk == VK_HOME.0 {
                    0
                } else if vk == VK_END.0 {
                    last
                } else {
                    return false;
                }
                .clamp(0, last.max(0));
                if rows.is_empty() {
                    return true;
                }
                if *selected != Some(next as usize) {
                    *selected = Some(next as usize);
                    event = Some((*command, NOTIFY_LIST, next as isize));
                }
                let top = next * row_h;
                if top < *scroll {
                    *scroll = top;
                } else if top + row_h > *scroll + body {
                    *scroll = top + row_h - body;
                }
                let limit = (rows.len() as i32 * row_h - body).max(0);
                *scroll = (*scroll).clamp(0, limit);
            }
        }
        if let Some((command, code, value)) = event {
            notify(hwnd, command, code, value);
        }
        self.invalidate();
        true
    }

    unsafe fn on_timer(&mut self, id: usize) {
        if id == CARET_TIMER_ID {
            let focus = GetFocus();
            let editing = !focus.0.is_null()
                && self.items.iter().any(|item| {
                    matches!(&item.kind, Kind::Field { hwnd, .. } if *hwnd == focus)
                });
            if editing {
                self.caret_on = !self.caret_on;
                self.invalidate();
            } else if !self.caret_on {
                self.caret_on = true;
            }
        } else if id == GLASS_TIMER_ID {
            // 定时重抓背景；拖动期间不抓，避免闪屏。
            if !self.moving && !self.hwnd.0.is_null() && IsWindowVisible(self.hwnd).as_bool() {
                self.epoch = self.epoch.wrapping_add(1);
                self.invalidate();
            }
        }
    }

    /// 对话框窗口过程里先走这里；返回 None 的消息交给调用方继续处理。
    pub unsafe fn dispatch(
        &mut self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        self.hwnd = hwnd;
        match msg {
            WM_NCHITTEST => {
                let mut p = message_point(lparam);
                let _ = ScreenToClient(hwnd, &mut p);
                Some(LRESULT(match self.hit(p.x, p.y) {
                    Hit::Margin => HTTRANSPARENT as isize,
                    Hit::Caption => HTCAPTION as isize,
                    _ => HTCLIENT as isize,
                }))
            }
            WM_LBUTTONDOWN => {
                self.mouse_down(hwnd, message_point(lparam));
                Some(LRESULT(0))
            }
            WM_LBUTTONDBLCLK => {
                self.mouse_double(hwnd, message_point(lparam));
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                self.mouse_move(hwnd, message_point(lparam));
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                self.mouse_up(hwnd, message_point(lparam));
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                self.wheel(hwnd, wparam, lparam);
                Some(LRESULT(0))
            }
            WM_KEYDOWN => self.key_down(hwnd, wparam).then_some(LRESULT(0)),
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
                let _ = self.render(None);
                Some(LRESULT(0))
            }
            WM_PRINT | WM_PRINTCLIENT => {
                Some(LRESULT(self.render(Some(HDC(wparam.0 as _))).is_ok() as isize))
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let pal = Palette::new(self.look.appearance);
                let hdc = HDC(wparam.0 as _);
                let control = HWND(lparam.0 as _);
                let readonly = self.items.iter().any(|item| {
                    matches!(&item.kind, Kind::Field { hwnd, readonly: true, .. } if *hwnd == control)
                });
                let _ = SetBkColor(hdc, COLORREF(colorref(pal.field)));
                let text = if readonly { pal.dim } else { pal.main };
                let _ = SetTextColor(hdc, COLORREF(colorref(text)));
                if self.field_brush.is_none() {
                    self.field_brush = Some(CreateSolidBrush(COLORREF(colorref(pal.field))));
                }
                Some(LRESULT(self.field_brush.map(|b| b.0 as isize).unwrap_or(0)))
            }
            WM_COMMAND => {
                if (wparam.0 >> 16) < NOTIFY_CLICK {
                    // 输入框发来的 EN_* 通知：内容或光标变了，重绘。
                    self.caret_on = true;
                    self.invalidate();
                }
                None
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                self.caret_on = true;
                self.invalidate();
                None
            }
            WM_ENTERSIZEMOVE => {
                // 拖动期间冻结背景：每一步移动都不再抓屏，避免闪屏。
                self.moving = true;
                None
            }
            WM_EXITSIZEMOVE => {
                // 拖完重抓一次，让玻璃对齐最终位置（抓屏不再需要隐藏窗口，不会闪）。
                self.moving = false;
                self.epoch = self.epoch.wrapping_add(1);
                self.invalidate();
                None
            }
            WM_WINDOWPOSCHANGED => {
                // 程序自己移动或缩放窗口后背后的内容变了，重新抓屏；拖动期间由上面冻结。
                if !self.moving {
                    self.epoch = self.epoch.wrapping_add(1);
                    self.invalidate();
                }
                None
            }
            WM_TIMER => {
                self.on_timer(wparam.0);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        if let Some(brush) = self.field_brush.take() {
            let _ = unsafe { DeleteObject(HGDIOBJ(brush.0)) };
        }
    }
}
