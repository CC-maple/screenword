use super::{get_text, HDC, HBRUSH, HWND, LPARAM, LRESULT, WPARAM};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, COLORREF, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED, ODT_BUTTON, TBM_GETRANGEMAX,
    TBM_GETRANGEMIN, TBM_SETPOS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

// Google Material Design 3 (M3) Dark Theme palette (Win32 COLORREF is 0x00BBGGRR)
pub const BACKGROUND: COLORREF = COLORREF(0x1a1411);        // #11141a Surface
pub const SURFACE_CARD: COLORREF = COLORREF(0x29201b);      // #1b2029 Surface Container
pub const FIELD: COLORREF = COLORREF(0x372b24);             // #242b37 Surface Container High
pub const FIELD_HOVER: COLORREF = COLORREF(0x44352d);       // #2d3544 Hover State Layer
pub const FIELD_PRESSED: COLORREF = COLORREF(0x524036);     // #364052 Pressed State Layer
pub const FIELD_READONLY: COLORREF = COLORREF(0x221a15);    // #151a22 Readonly Inset / Segmented Track
pub const CARD_TOOLBAR: COLORREF = COLORREF(0x332721);      // #212733 Card Header
pub const FOREGROUND: COLORREF = COLORREF(0xf4ece6);        // #e6ecf4 On Surface
pub const SOURCE_TEXT: COLORREF = COLORREF(0xded1c8);       // #c8d1de Softer Source Text
pub const MUTED: COLORREF = COLORREF(0xb4a49a);             // #9aa4b4 On Surface Variant
pub const DISABLED: COLORREF = COLORREF(0x827066);          // #667082 Disabled
pub const CARD_ACCENT: COLORREF = COLORREF(0xfac7a8);       // #a8c7fa M3 Primary
pub const PRIMARY_HOVER: COLORREF = COLORREF(0xfcd4bb);     // #bbd4fc Primary Hover
pub const PRIMARY_PRESSED: COLORREF = COLORREF(0xf8b790);   // #90b7f8 Primary Pressed
pub const ON_PRIMARY: COLORREF = COLORREF(0x6f2e06);        // #062e6f On Primary
pub const TONAL: COLORREF = COLORREF(0x5c3c1d);             // #1d3c5c Secondary Container
pub const TONAL_HOVER: COLORREF = COLORREF(0x704a25);       // #254a70 Secondary Container Hover
pub const TONAL_PRESSED: COLORREF = COLORREF(0x4b3016);     // #16304b Secondary Container Pressed
pub const TONAL_OUTLINE: COLORREF = COLORREF(0x875a2f);     // #2f5a87 Active Segment Rim
pub const ON_TONAL: COLORREF = COLORREF(0xffe7c2);          // #c2e7ff On Secondary Container
pub const ERROR_HOVER: COLORREF = COLORREF(0x2a254a);       // #4a252a Soft Error Hover
pub const ERROR_TEXT: COLORREF = COLORREF(0xb5b8f2);        // #f2b8b5 M3 Dark Error
pub const OUTLINE: COLORREF = COLORREF(0x56453c);           // #3c4556 Outline
pub const OUTLINE_SUBTLE: COLORREF = COLORREF(0x3e312a);    // #2a313e Outline Variant

const ES_READONLY_STYLE: u32 = 0x0800;
const TBM_GETPOS: u32 = WM_USER;
const LVM_GETHEADER_MSG: u32 = 0x101F;
const HDM_GETITEMCOUNT_MSG: u32 = 0x1200;
const HDM_GETITEMRECT_MSG: u32 = 0x1207;
const HDM_GETITEMW_MSG: u32 = 0x120B;
const HDI_TEXT_MASK: u32 = 0x0002;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
pub const SEG_SELCHANGE: usize = 1;

static GOOGLE_SANS_REGULAR: &[u8] = include_bytes!("../assets/fonts/GoogleSans-Regular.ttf");
static GOOGLE_SANS_MEDIUM: &[u8] = include_bytes!("../assets/fonts/GoogleSans-Medium.ttf");
static EMBEDDED_FONTS: OnceLock<()> = OnceLock::new();

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonRole {
    Primary,
    Tonal,
    Outlined,
    Text,
}

#[derive(Clone, Copy)]
struct ButtonStyle {
    role: ButtonRole,
    parent_bg: COLORREF,
    hovered: bool,
}

#[derive(Clone, Copy)]
struct EditStyle {
    line_height: i32,
    pad_x: i32,
    parent_bg: COLORREF,
    radius: f32,
}

struct SegmentedState {
    options: Vec<String>,
    selected: usize,
    hovered: Option<usize>,
    parent_bg: COLORREF,
    id: usize,
}

#[derive(Clone, Copy)]
struct SliderStyle {
    parent_bg: COLORREF,
    hovered: bool,
    dragging: bool,
}

#[derive(Clone, Copy)]
struct StaticStyle {
    bg: COLORREF,
    fg: COLORREF,
}

fn button_styles() -> &'static Mutex<HashMap<isize, ButtonStyle>> {
    static MAP: OnceLock<Mutex<HashMap<isize, ButtonStyle>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn edit_styles() -> &'static Mutex<HashMap<isize, EditStyle>> {
    static MAP: OnceLock<Mutex<HashMap<isize, EditStyle>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn segmented_states() -> &'static Mutex<HashMap<isize, SegmentedState>> {
    static MAP: OnceLock<Mutex<HashMap<isize, SegmentedState>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn slider_styles() -> &'static Mutex<HashMap<isize, SliderStyle>> {
    static MAP: OnceLock<Mutex<HashMap<isize, SliderStyle>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn static_styles() -> &'static Mutex<HashMap<isize, StaticStyle>> {
    static MAP: OnceLock<Mutex<HashMap<isize, StaticStyle>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_brush(color: COLORREF) -> HBRUSH {
    static BRUSHES: OnceLock<Mutex<HashMap<u32, usize>>> = OnceLock::new();
    let map = BRUSHES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap();
    let raw = *guard
        .entry(color.0)
        .or_insert_with(|| unsafe { CreateSolidBrush(color).0 as usize });
    HBRUSH(raw as *mut c_void)
}

pub unsafe fn load_embedded_fonts() {
    EMBEDDED_FONTS.get_or_init(|| {
        for bytes in [GOOGLE_SANS_REGULAR, GOOGLE_SANS_MEDIUM] {
            let mut count: u32 = 0;
            let _ = AddFontMemResourceEx(
                bytes.as_ptr() as *const c_void,
                bytes.len() as u32,
                None,
                &mut count,
            );
        }
    });
}

pub unsafe fn covered_glyphs(dc: HDC, font: HFONT, text: &str) -> Option<Vec<u16>> {
    let units: Vec<u16> = text.encode_utf16().filter(|unit| !matches!(unit, 9 | 10 | 13)).collect();
    if units.iter().any(|unit| (0xd800..=0xdfff).contains(unit)) {
        return None;
    }
    if units.is_empty() {
        return Some(Vec::new());
    }
    let old = SelectObject(dc, HGDIOBJ(font.0));
    let mut glyphs = vec![0; units.len()];
    let count = GetGlyphIndicesW(
        dc, PCWSTR(units.as_ptr()), units.len() as i32, glyphs.as_mut_ptr(),
        GGI_MARK_NONEXISTING_GLYPHS,
    );
    SelectObject(dc, old);
    (count == units.len() as u32 && glyphs.iter().all(|&glyph| glyph != 0 && glyph != u16::MAX))
        .then_some(glyphs)
}

pub fn panel_alpha(transparency: u8) -> u8 {
    ((100 - u32::from(transparency.min(80))) * 255 / 100) as u8
}

pub unsafe fn title(hwnd: HWND) {
    let enabled = BOOL(1);
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &enabled as *const BOOL as _,
        std::mem::size_of::<BOOL>() as u32,
    );
}

pub unsafe fn settings_surface(hwnd: HWND, transparency: u8) {
    title(hwnd);
    // 与查词浮窗透明度保持一致（下限保留 76 避免高透明下表单难以定位）
    let alpha = panel_alpha(transparency).max(76);
    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
}

pub fn set_static_style(hwnd: HWND, bg: COLORREF, fg: COLORREF) {
    if let Ok(mut map) = static_styles().lock() {
        map.insert(hwnd.0 as isize, StaticStyle { bg, fg });
    }
}

pub fn clear_static_styles_for_children(children: &[HWND]) {
    if let Ok(mut map) = static_styles().lock() {
        for &hwnd in children {
            map.remove(&(hwnd.0 as isize));
        }
    }
}

pub unsafe fn style_button(hwnd: HWND, role: ButtonRole, parent_bg: COLORREF) {
    if let Ok(mut map) = button_styles().lock() {
        map.insert(
            hwnd.0 as isize,
            ButtonStyle { role, parent_bg, hovered: false },
        );
    }
    let _ = SetWindowSubclass(hwnd, Some(button_proc), 11, 0);
}

pub unsafe fn style_edit(hwnd: HWND, font: HFONT, parent_bg: COLORREF, dpi: u32) {
    let dc = GetDC(hwnd);
    if dc.is_invalid() {
        return;
    }
    let old = SelectObject(dc, HGDIOBJ(font.0));
    let mut metrics = TEXTMETRICW::default();
    let measured = GetTextMetricsW(dc, &mut metrics).as_bool();
    SelectObject(dc, old);
    let _ = ReleaseDC(hwnd, dc);
    if !measured {
        return;
    }
    let scale = |v: i32| (v * dpi as i32 + 48) / 96;
    if let Ok(mut map) = edit_styles().lock() {
        map.insert(
            hwnd.0 as isize,
            EditStyle {
                line_height: metrics.tmHeight + 2,
                pad_x: scale(10).max(6),
                parent_bg,
                radius: scale(8).max(4) as f32,
            },
        );
    }
    if SetWindowSubclass(hwnd, Some(centered_edit_proc), 1, 0).as_bool() {
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

pub unsafe fn style_segmented(
    hwnd: HWND,
    options: &[&str],
    selected: usize,
    parent_bg: COLORREF,
    id: usize,
) {
    let clamped = selected.min(options.len().saturating_sub(1));
    if let Ok(mut map) = segmented_states().lock() {
        map.insert(
            hwnd.0 as isize,
            SegmentedState {
                options: options.iter().map(|&s| s.to_string()).collect(),
                selected: clamped,
                hovered: None,
                parent_bg,
                id,
            },
        );
    }
    let _ = SetWindowSubclass(hwnd, Some(segmented_proc), 12, 0);
}

pub fn segmented_selected(hwnd: HWND) -> usize {
    segmented_states()
        .lock()
        .ok()
        .and_then(|map| map.get(&(hwnd.0 as isize)).map(|st| st.selected))
        .unwrap_or(0)
}

pub unsafe fn style_slider(hwnd: HWND, parent_bg: COLORREF) {
    if let Ok(mut map) = slider_styles().lock() {
        map.insert(
            hwnd.0 as isize,
            SliderStyle { parent_bg, hovered: false, dragging: false },
        );
    }
    let _ = SetWindowSubclass(hwnd, Some(slider_proc), 13, 0);
}

pub unsafe fn style_listview_header(list: HWND) {
    let header = HWND(SendMessageW(list, LVM_GETHEADER_MSG, WPARAM(0), LPARAM(0)).0 as *mut c_void);
    if !header.0.is_null() {
        let _ = SetWindowSubclass(header, Some(header_proc), 14, 0);
    }
}

// --- Anti-aliased 32-bit DIB rendering primitives ---

struct DibCanvas {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pixels: *mut u8,
    width: i32,
    height: i32,
}

impl DibCanvas {
    unsafe fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels: *mut c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let old = SelectObject(dc, HGDIOBJ(bitmap.0));
        Some(Self { dc, bitmap, old, pixels: pixels.cast(), width, height })
    }

    unsafe fn slice_mut(&mut self) -> &mut [u8] {
        std::slice::from_raw_parts_mut(self.pixels, (self.width * self.height * 4) as usize)
    }

    unsafe fn fill_solid(&mut self, color: COLORREF) {
        let (r, g, b) = rgb(color);
        for px in self.slice_mut().chunks_exact_mut(4) {
            px[0] = b;
            px[1] = g;
            px[2] = r;
            px[3] = 255;
        }
    }

    unsafe fn draw_rounded_box(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        radius: f32,
        fill: Option<COLORREF>,
        border: Option<(COLORREF, f32)>,
    ) {
        let w = (x1 - x0).max(0.0);
        let h = (y1 - y0).max(0.0);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        let bx = w * 0.5 - r;
        let by = h * 0.5 - r;

        let min_x = (x0.floor() as i32 - 1).max(0);
        let max_x = (x1.ceil() as i32 + 1).min(self.width);
        let min_y = (y0.floor() as i32 - 1).max(0);
        let max_y = (y1.ceil() as i32 + 1).min(self.height);
        let stride = self.width as usize;
        let buf = self.slice_mut();

        for y in min_y..max_y {
            let py = y as f32 + 0.5 - cy;
            let qy = py.abs() - by;
            let row = y as usize * stride;
            for x in min_x..max_x {
                let px = x as f32 + 0.5 - cx;
                let qx = px.abs() - bx;
                let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
                let outer = (0.5 - dist).clamp(0.0, 1.0);
                if outer <= 0.0 {
                    continue;
                }
                let idx = (row + x as usize) * 4;
                if let Some((bcol, bw)) = border {
                    let inner = (0.5 - (dist + bw)).clamp(0.0, 1.0);
                    if let Some(fcol) = fill {
                        blend_pixel(&mut buf[idx..idx + 4], fcol, inner);
                    }
                    let ring = (outer - inner).clamp(0.0, 1.0);
                    blend_pixel(&mut buf[idx..idx + 4], bcol, ring);
                } else if let Some(fcol) = fill {
                    blend_pixel(&mut buf[idx..idx + 4], fcol, outer);
                }
            }
        }
    }

    unsafe fn draw_circle(&mut self, cx: f32, cy: f32, radius: f32, color: COLORREF, alpha: f32) {
        if radius <= 0.0 || alpha <= 0.0 {
            return;
        }
        let min_x = ((cx - radius).floor() as i32 - 1).max(0);
        let max_x = ((cx + radius).ceil() as i32 + 1).min(self.width);
        let min_y = ((cy - radius).floor() as i32 - 1).max(0);
        let max_y = ((cy + radius).ceil() as i32 + 1).min(self.height);
        let stride = self.width as usize;
        let buf = self.slice_mut();
        for y in min_y..max_y {
            let dy = y as f32 + 0.5 - cy;
            let row = y as usize * stride;
            for x in min_x..max_x {
                let dx = x as f32 + 0.5 - cx;
                let cov = (radius + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0) * alpha;
                if cov > 0.0 {
                    let idx = (row + x as usize) * 4;
                    blend_pixel(&mut buf[idx..idx + 4], color, cov);
                }
            }
        }
    }

    unsafe fn draw_vline(&mut self, x: i32, y0: i32, y1: i32, color: COLORREF, alpha: f32) {
        if x < 0 || x >= self.width {
            return;
        }
        let stride = self.width as usize;
        let max_y = y1.min(self.height);
        let buf = self.slice_mut();
        for y in y0.max(0)..max_y {
            let idx = (y as usize * stride + x as usize) * 4;
            blend_pixel(&mut buf[idx..idx + 4], color, alpha);
        }
    }

    unsafe fn blit_to(&self, target: HDC, dst_x: i32, dst_y: i32) {
        let _ = GdiFlush();
        let _ = BitBlt(target, dst_x, dst_y, self.width, self.height, self.dc, 0, 0, SRCCOPY);
    }
}

impl Drop for DibCanvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

#[inline]
fn rgb(color: COLORREF) -> (u8, u8, u8) {
    ((color.0 & 0xff) as u8, ((color.0 >> 8) & 0xff) as u8, ((color.0 >> 16) & 0xff) as u8)
}

#[inline]
fn blend_pixel(dst: &mut [u8], color: COLORREF, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let (r, g, b) = rgb(color);
    let a = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    dst[0] = (b as f32 * a + dst[0] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[1] = (g as f32 * a + dst[1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[2] = (r as f32 * a + dst[2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[3] = 255;
}

pub unsafe fn paint_surface_with_cards(hdc: HDC, client: RECT, cards: &[RECT], dpi: u32) {
    let width = client.right - client.left;
    let height = client.bottom - client.top;
    let Some(mut canvas) = DibCanvas::new(width, height) else {
        FillRect(hdc, &client, cached_brush(BACKGROUND));
        return;
    };
    canvas.fill_solid(BACKGROUND);
    let radius = ((12 * dpi as i32 + 48) / 96).max(6) as f32;
    for card in cards {
        canvas.draw_rounded_box(
            card.left as f32,
            card.top as f32,
            card.right as f32,
            card.bottom as f32,
            radius,
            Some(SURFACE_CARD),
            Some((OUTLINE_SUBTLE, 1.0)),
        );
    }
    canvas.blit_to(hdc, client.left, client.top);
}

unsafe fn track_leave(hwnd: HWND) {
    let mut tme = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    let _ = TrackMouseEvent(&mut tme);
}

// --- Subclass procs ---

unsafe extern "system" fn button_proc(
    hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, subclass: usize, _: usize,
) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let changed = button_styles().lock().ok().and_then(|mut map| {
                let st = map.get_mut(&(hwnd.0 as isize))?;
                if !st.hovered {
                    st.hovered = true;
                    Some(true)
                } else {
                    Some(false)
                }
            });
            if changed == Some(true) {
                track_leave(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        WM_MOUSELEAVE_MSG => {
            if let Ok(mut map) = button_styles().lock() {
                if let Some(st) = map.get_mut(&(hwnd.0 as isize)) {
                    st.hovered = false;
                }
            }
            let _ = InvalidateRect(hwnd, None, false);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_NCDESTROY => {
            if let Ok(mut map) = button_styles().lock() {
                map.remove(&(hwnd.0 as isize));
            }
            let _ = RemoveWindowSubclass(hwnd, Some(button_proc), subclass);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn centered_edit_proc(
    hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, subclass: usize, _: usize,
) -> LRESULT {
    let style = edit_styles().lock().ok().and_then(|m| m.get(&(hwnd.0 as isize)).copied());
    match msg {
        WM_NCPAINT => {
            let mut window = RECT::default();
            let mut client = RECT::default();
            let mut origin = POINT::default();
            if let Some(st) = style {
                if GetWindowRect(hwnd, &mut window).is_ok()
                    && GetClientRect(hwnd, &mut client).is_ok()
                    && ClientToScreen(hwnd, &mut origin).as_bool()
                {
                    let left = origin.x - window.left;
                    let top = origin.y - window.top;
                    let w = window.right - window.left;
                    let h = window.bottom - window.top;
                    let dc = GetWindowDC(hwnd);
                    if !dc.is_invalid() {
                        let readonly = (GetWindowLongW(hwnd, GWL_STYLE) as u32 & ES_READONLY_STYLE) != 0;
                        let focused = !readonly && GetFocus() == hwnd;
                        let fill = if readonly { FIELD_READONLY } else { FIELD };
                        let (border, bw) = if focused {
                            (CARD_ACCENT, 1.5)
                        } else if readonly {
                            (OUTLINE_SUBTLE, 1.0)
                        } else {
                            (OUTLINE, 1.0)
                        };
                        let _ = ExcludeClipRect(dc, left, top, left + client.right, top + client.bottom);
                        if let Some(mut canvas) = DibCanvas::new(w, h) {
                            canvas.fill_solid(st.parent_bg);
                            canvas.draw_rounded_box(0.0, 0.0, w as f32, h as f32, st.radius, Some(fill), Some((border, bw)));
                            canvas.blit_to(dc, 0, 0);
                        }
                        let _ = ReleaseDC(hwnd, dc);
                        return LRESULT(0);
                    }
                }
            }
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            let _ = RedrawWindow(hwnd, None, None, RDW_FRAME | RDW_INVALIDATE);
            return res;
        }
        WM_NCDESTROY => {
            if let Ok(mut map) = edit_styles().lock() {
                map.remove(&(hwnd.0 as isize));
            }
            let _ = RemoveWindowSubclass(hwnd, Some(centered_edit_proc), subclass);
        }
        _ => {}
    }
    let result = DefSubclassProc(hwnd, msg, wparam, lparam);
    if msg == WM_NCCALCSIZE {
        if let Some(st) = style {
            let client = &mut *(lparam.0 as *mut RECT);
            client.left += st.pad_x;
            client.right -= st.pad_x;
            let spare = (client.bottom - client.top - st.line_height).max(0);
            client.top += spare / 2;
            client.bottom -= spare - spare / 2;
        }
    }
    result
}

unsafe fn segmented_hit(hwnd: HWND, x: i32, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let mut rc = RECT::default();
    if GetClientRect(hwnd, &mut rc).is_err() || rc.right <= 0 {
        return None;
    }
    let idx = ((x.max(0) as usize * count) / (rc.right as usize)).min(count - 1);
    Some(idx)
}

unsafe fn segmented_select(hwnd: HWND, next: usize) {
    let notify = segmented_states().lock().ok().and_then(|mut map| {
        let st = map.get_mut(&(hwnd.0 as isize))?;
        if next < st.options.len() && st.selected != next {
            st.selected = next;
            Some(st.id)
        } else {
            None
        }
    });
    let _ = InvalidateRect(hwnd, None, false);
    if let Some(id) = notify {
        if id != 0 {
            if let Ok(parent) = GetParent(hwnd) {
                let _ = SendMessageW(
                    parent,
                    WM_COMMAND,
                    WPARAM(id | (SEG_SELCHANGE << 16)),
                    LPARAM(hwnd.0 as isize),
                );
            }
        }
    }
}

unsafe extern "system" fn segmented_proc(
    hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, subclass: usize, _: usize,
) -> LRESULT {
    const VK_LEFT_KEY: usize = 0x25;
    const VK_RIGHT_KEY: usize = 0x27;
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xffff) as i16 as i32;
            let count = segmented_states()
                .lock()
                .ok()
                .and_then(|m| m.get(&(hwnd.0 as isize)).map(|s| s.options.len()))
                .unwrap_or(0);
            let next = segmented_hit(hwnd, x, count);
            let changed = segmented_states().lock().ok().and_then(|mut map| {
                let st = map.get_mut(&(hwnd.0 as isize))?;
                let was_none = st.hovered.is_none();
                if st.hovered != next {
                    st.hovered = next;
                    Some((true, was_none))
                } else {
                    Some((false, false))
                }
            });
            if let Some((true, track)) = changed {
                if track {
                    track_leave(hwnd);
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE_MSG => {
            if let Ok(mut map) = segmented_states().lock() {
                if let Some(st) = map.get_mut(&(hwnd.0 as isize)) {
                    st.hovered = None;
                }
            }
            let _ = InvalidateRect(hwnd, None, false);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            if !IsWindowEnabled(hwnd).as_bool() {
                return LRESULT(0);
            }
            let _ = SetFocus(hwnd);
            let x = (lparam.0 & 0xffff) as i16 as i32;
            let count = segmented_states()
                .lock()
                .ok()
                .and_then(|m| m.get(&(hwnd.0 as isize)).map(|s| s.options.len()))
                .unwrap_or(0);
            if let Some(idx) = segmented_hit(hwnd, x, count) {
                segmented_select(hwnd, idx);
            }
            return LRESULT(0);
        }
        WM_KEYDOWN if wparam.0 == VK_LEFT_KEY || wparam.0 == VK_RIGHT_KEY => {
            let next = segmented_states().lock().ok().and_then(|map| {
                let st = map.get(&(hwnd.0 as isize))?;
                let n = st.options.len();
                if n == 0 { return None; }
                Some(if wparam.0 == VK_RIGHT_KEY { (st.selected + 1) % n } else { (st.selected + n - 1) % n })
            });
            if let Some(idx) = next {
                segmented_select(hwnd, idx);
            }
            return LRESULT(0);
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            let _ = InvalidateRect(hwnd, None, false);
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            let snapshot = segmented_states().lock().ok().and_then(|m| {
                let st = m.get(&(hwnd.0 as isize))?;
                Some((st.options.clone(), st.selected, st.hovered, st.parent_bg))
            });
            if let (Some((options, selected, hovered, parent_bg)), Some(mut canvas)) =
                (snapshot, DibCanvas::new(w, h))
            {
                let enabled = IsWindowEnabled(hwnd).as_bool();
                let focused = GetFocus() == hwnd;
                let radius = h as f32 * 0.5;
                let (border, bw) = if focused { (CARD_ACCENT, 1.5) } else { (OUTLINE, 1.0) };
                canvas.fill_solid(parent_bg);
                canvas.draw_rounded_box(0.0, 0.0, w as f32, h as f32, radius, Some(FIELD_READONLY), Some((border, bw)));
                let n = options.len().max(1);
                let seg_w = w as f32 / n as f32;
                let inset = (h as f32 * 0.1).clamp(2.5, 4.0);
                let inner_r = ((h as f32 - inset * 2.0) * 0.5).max(3.0);

                // Subtle dividers between unselected segments
                for i in 1..n {
                    if i != selected && i != selected + 1 && hovered != Some(i) && hovered != Some(i - 1) {
                        let dx = (seg_w * i as f32).round() as i32;
                        canvas.draw_vline(dx, (h as f32 * 0.25) as i32, (h as f32 * 0.75) as i32, OUTLINE, 0.55);
                    }
                }
                // Hovered unselected pill
                if enabled {
                    if let Some(hi) = hovered.filter(|&hi| hi != selected && hi < n) {
                        let x0 = seg_w * hi as f32 + inset;
                        let x1 = seg_w * (hi + 1) as f32 - inset;
                        canvas.draw_rounded_box(x0, inset, x1, h as f32 - inset, inner_r, Some(FIELD), None);
                    }
                }
                // Active selected pill
                if selected < n {
                    let x0 = seg_w * selected as f32 + inset;
                    let x1 = seg_w * (selected + 1) as f32 - inset;
                    let fill = if !enabled {
                        FIELD
                    } else if hovered == Some(selected) {
                        TONAL_HOVER
                    } else {
                        TONAL
                    };
                    let rim = if enabled { Some((TONAL_OUTLINE, 1.0)) } else { None };
                    canvas.draw_rounded_box(x0, inset, x1, h as f32 - inset, inner_r, Some(fill), rim);
                }

                // Labels
                let font = SendMessageW(hwnd, WM_GETFONT, WPARAM(0), LPARAM(0));
                let old = SelectObject(canvas.dc, HGDIOBJ(font.0 as _));
                let _ = SetBkMode(canvas.dc, TRANSPARENT);
                for (i, label) in options.iter().enumerate() {
                    let fg = if !enabled {
                        DISABLED
                    } else if i == selected {
                        ON_TONAL
                    } else if hovered == Some(i) {
                        FOREGROUND
                    } else {
                        MUTED
                    };
                    let _ = SetTextColor(canvas.dc, fg);
                    let mut tr = RECT {
                        left: (seg_w * i as f32).round() as i32,
                        top: 0,
                        right: (seg_w * (i + 1) as f32).round() as i32,
                        bottom: h,
                    };
                    let mut units: Vec<u16> = label.encode_utf16().collect();
                    DrawTextW(canvas.dc, &mut units, &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                }
                SelectObject(canvas.dc, old);
                canvas.blit_to(hdc, 0, 0);
            }
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            if let Ok(mut map) = segmented_states().lock() {
                map.remove(&(hwnd.0 as isize));
            }
            let _ = RemoveWindowSubclass(hwnd, Some(segmented_proc), subclass);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

unsafe fn slider_set_from_x(hwnd: HWND, x: i32) {
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let pad = (h as f32 * 0.42).max(10.0);
    let span = (w as f32 - pad * 2.0).max(1.0);
    let min = SendMessageW(hwnd, TBM_GETRANGEMIN, WPARAM(0), LPARAM(0)).0 as i32;
    let max = SendMessageW(hwnd, TBM_GETRANGEMAX, WPARAM(0), LPARAM(0)).0 as i32;
    if max <= min {
        return;
    }
    let ratio = ((x as f32 - pad) / span).clamp(0.0, 1.0);
    let value = (min as f32 + ratio * (max - min) as f32).round() as i32;
    let prev = SendMessageW(hwnd, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
    if value != prev {
        SendMessageW(hwnd, TBM_SETPOS, WPARAM(1), LPARAM(value as isize));
        if let Ok(parent) = GetParent(hwnd) {
            let _ = SendMessageW(parent, WM_HSCROLL, WPARAM(5 | ((value as usize) << 16)), LPARAM(hwnd.0 as isize));
        }
    }
    let _ = InvalidateRect(hwnd, None, false);
}

unsafe extern "system" fn slider_proc(
    hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, subclass: usize, _: usize,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN => {
            if let Ok(mut map) = slider_styles().lock() {
                if let Some(st) = map.get_mut(&(hwnd.0 as isize)) {
                    st.dragging = true;
                    st.hovered = true;
                }
            }
            SetCapture(hwnd);
            let x = (lparam.0 & 0xffff) as i16 as i32;
            slider_set_from_x(hwnd, x);
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let dragging = slider_styles().lock().ok().and_then(|mut map| {
                let st = map.get_mut(&(hwnd.0 as isize))?;
                let was = st.hovered;
                st.hovered = true;
                Some((st.dragging, !was))
            });
            if let Some((is_drag, newly_hovered)) = dragging {
                if newly_hovered {
                    track_leave(hwnd);
                    let _ = InvalidateRect(hwnd, None, false);
                }
                if is_drag {
                    let x = (lparam.0 & 0xffff) as i16 as i32;
                    slider_set_from_x(hwnd, x);
                    return LRESULT(0);
                }
            }
        }
        WM_LBUTTONUP => {
            let was_drag = slider_styles().lock().ok().and_then(|mut map| {
                let st = map.get_mut(&(hwnd.0 as isize))?;
                let d = st.dragging;
                st.dragging = false;
                Some(d)
            });
            if was_drag == Some(true) {
                let _ = ReleaseCapture();
                let _ = InvalidateRect(hwnd, None, false);
                return LRESULT(0);
            }
        }
        WM_MOUSELEAVE_MSG => {
            if let Ok(mut map) = slider_styles().lock() {
                if let Some(st) = map.get_mut(&(hwnd.0 as isize)) {
                    st.hovered = false;
                }
            }
            let _ = InvalidateRect(hwnd, None, false);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            let st = slider_styles().lock().ok().and_then(|m| m.get(&(hwnd.0 as isize)).copied())
                .unwrap_or(SliderStyle { parent_bg: SURFACE_CARD, hovered: false, dragging: false });
            let min = SendMessageW(hwnd, TBM_GETRANGEMIN, WPARAM(0), LPARAM(0)).0 as i32;
            let max = SendMessageW(hwnd, TBM_GETRANGEMAX, WPARAM(0), LPARAM(0)).0 as i32;
            let pos = SendMessageW(hwnd, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
            let ratio = if max > min { ((pos - min) as f32 / (max - min) as f32).clamp(0.0, 1.0) } else { 0.0 };
            if let Some(mut canvas) = DibCanvas::new(w, h) {
                canvas.fill_solid(st.parent_bg);
                let pad = (h as f32 * 0.42).max(10.0);
                let cy = h as f32 * 0.5;
                let track_h = (h as f32 * 0.14).clamp(4.0, 6.0);
                let left = pad;
                let right = (w as f32 - pad).max(left + 1.0);
                let thumb_x = left + (right - left) * ratio;
                canvas.draw_rounded_box(
                    left, cy - track_h * 0.5, right, cy + track_h * 0.5,
                    track_h * 0.5, Some(OUTLINE), None,
                );
                if thumb_x > left + 1.0 {
                    canvas.draw_rounded_box(
                        left, cy - track_h * 0.5, thumb_x, cy + track_h * 0.5,
                        track_h * 0.5, Some(CARD_ACCENT), None,
                    );
                }
                let thumb_r = (h as f32 * 0.23).clamp(6.5, 9.5);
                if st.dragging {
                    canvas.draw_circle(thumb_x, cy, thumb_r * 1.75, CARD_ACCENT, 0.24);
                } else if st.hovered {
                    canvas.draw_circle(thumb_x, cy, thumb_r * 1.65, CARD_ACCENT, 0.14);
                }
                let thumb_color = if st.dragging {
                    PRIMARY_PRESSED
                } else if st.hovered {
                    PRIMARY_HOVER
                } else {
                    CARD_ACCENT
                };
                canvas.draw_circle(thumb_x, cy, thumb_r, thumb_color, 1.0);
                canvas.blit_to(hdc, 0, 0);
            }
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            if let Ok(mut map) = slider_styles().lock() {
                map.remove(&(hwnd.0 as isize));
            }
            let _ = RemoveWindowSubclass(hwnd, Some(slider_proc), subclass);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

#[repr(C)]
struct HdItemW {
    mask: u32,
    cxy: i32,
    psz_text: *mut u16,
    hbm: HBITMAP,
    cch_text_max: i32,
    fmt: i32,
    lparam: LPARAM,
    i_image: i32,
    i_order: i32,
    r#type: u32,
    pv_filter: *mut c_void,
    state: u32,
}

unsafe extern "system" fn header_proc(
    hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, subclass: usize, _: usize,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            FillRect(hdc, &rc, cached_brush(CARD_TOOLBAR));
            let count = SendMessageW(hwnd, HDM_GETITEMCOUNT_MSG, WPARAM(0), LPARAM(0)).0 as i32;
            let font = SendMessageW(hwnd, WM_GETFONT, WPARAM(0), LPARAM(0));
            let old = SelectObject(hdc, HGDIOBJ(font.0 as _));
            let _ = SetBkMode(hdc, TRANSPARENT);
            let _ = SetTextColor(hdc, MUTED);
            for i in 0..count {
                let mut item_rc = RECT::default();
                SendMessageW(hwnd, HDM_GETITEMRECT_MSG, WPARAM(i as usize), LPARAM(&mut item_rc as *mut _ as isize));
                let mut buf = [0u16; 64];
                let mut hd = HdItemW {
                    mask: HDI_TEXT_MASK,
                    cxy: 0,
                    psz_text: buf.as_mut_ptr(),
                    hbm: HBITMAP::default(),
                    cch_text_max: buf.len() as i32,
                    fmt: 0,
                    lparam: LPARAM(0),
                    i_image: 0,
                    i_order: 0,
                    r#type: 0,
                    pv_filter: std::ptr::null_mut(),
                    state: 0,
                };
                SendMessageW(hwnd, HDM_GETITEMW_MSG, WPARAM(i as usize), LPARAM(&mut hd as *mut _ as isize));
                let len = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
                let mut text_rc = item_rc;
                text_rc.left += 8;
                DrawTextW(hdc, &mut buf[..len], &mut text_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                let sep = RECT { left: item_rc.right - 1, top: item_rc.top + 4, right: item_rc.right, bottom: item_rc.bottom - 4 };
                FillRect(hdc, &sep, cached_brush(OUTLINE_SUBTLE));
            }
            let bottom_line = RECT { left: rc.left, top: rc.bottom - 1, right: rc.right, bottom: rc.bottom };
            FillRect(hdc, &bottom_line, cached_brush(OUTLINE_SUBTLE));
            SelectObject(hdc, old);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            let _ = RemoveWindowSubclass(hwnd, Some(header_proc), subclass);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

pub unsafe fn message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_ERASEBKGND => {
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            FillRect(HDC(wparam.0 as _), &rect, cached_brush(BACKGROUND));
            Some(LRESULT(1))
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let hdc = HDC(wparam.0 as _);
            let control = HWND(lparam.0 as _);
            if msg == WM_CTLCOLORSTATIC {
                if let Some(st) = static_styles().lock().ok().and_then(|m| m.get(&(control.0 as isize)).copied()) {
                    let _ = SetTextColor(hdc, if IsWindowEnabled(control).as_bool() { st.fg } else { DISABLED });
                    let _ = SetBkColor(hdc, st.bg);
                    return Some(LRESULT(cached_brush(st.bg).0 as isize));
                }
            }
            let mut class = [0u16; 8];
            GetClassNameW(control, &mut class);
            let is_edit = class[..4] == [69, 100, 105, 116];
            let is_readonly = is_edit && (GetWindowLongW(control, GWL_STYLE) as u32 & ES_READONLY_STYLE) != 0;
            let bg = if msg == WM_CTLCOLORLISTBOX {
                SURFACE_CARD
            } else if is_readonly {
                FIELD_READONLY
            } else if is_edit || msg == WM_CTLCOLOREDIT {
                FIELD
            } else {
                BACKGROUND
            };
            let fg = if !IsWindowEnabled(control).as_bool() {
                DISABLED
            } else if is_readonly {
                MUTED
            } else {
                FOREGROUND
            };
            let _ = SetTextColor(hdc, fg);
            let _ = SetBkColor(hdc, bg);
            Some(LRESULT(cached_brush(bg).0 as isize))
        }
        WM_DRAWITEM => {
            let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
            let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
            let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
            let focused = item.itemState.0 & ODS_FOCUS.0 != 0;
            if item.CtlType == ODT_BUTTON {
                let st = button_styles().lock().ok().and_then(|m| m.get(&(item.hwndItem.0 as isize)).copied())
                    .unwrap_or(ButtonStyle { role: ButtonRole::Outlined, parent_bg: BACKGROUND, hovered: false });
                let w = item.rcItem.right - item.rcItem.left;
                let h = item.rcItem.bottom - item.rcItem.top;
                let radius = (h as f32) * 0.5;
                let (fill, border, fg) = match st.role {
                    ButtonRole::Primary => {
                        if disabled {
                            (Some(FIELD), None, DISABLED)
                        } else if selected {
                            (Some(PRIMARY_PRESSED), None, ON_PRIMARY)
                        } else if st.hovered {
                            (Some(PRIMARY_HOVER), None, ON_PRIMARY)
                        } else {
                            (Some(CARD_ACCENT), None, ON_PRIMARY)
                        }
                    }
                    ButtonRole::Tonal => {
                        if disabled {
                            (Some(FIELD_READONLY), None, DISABLED)
                        } else if selected {
                            (Some(TONAL_PRESSED), None, ON_TONAL)
                        } else if st.hovered {
                            (Some(TONAL_HOVER), None, ON_TONAL)
                        } else {
                            (Some(TONAL), None, ON_TONAL)
                        }
                    }
                    ButtonRole::Outlined => {
                        let bcol = if disabled {
                            OUTLINE_SUBTLE
                        } else if focused {
                            CARD_ACCENT
                        } else {
                            OUTLINE
                        };
                        let f = if disabled {
                            None
                        } else if selected {
                            Some(FIELD_PRESSED)
                        } else if st.hovered {
                            Some(FIELD_HOVER)
                        } else {
                            Some(st.parent_bg)
                        };
                        (f, Some((bcol, 1.0)), if disabled { DISABLED } else { FOREGROUND })
                    }
                    ButtonRole::Text => {
                        let f = if disabled {
                            None
                        } else if selected {
                            Some(FIELD_PRESSED)
                        } else if st.hovered {
                            Some(FIELD_HOVER)
                        } else {
                            None
                        };
                        (f, None, if disabled { DISABLED } else { CARD_ACCENT })
                    }
                };
                if let Some(mut canvas) = DibCanvas::new(w, h) {
                    canvas.fill_solid(st.parent_bg);
                    canvas.draw_rounded_box(0.0, 0.0, w as f32, h as f32, radius, fill, border);
                    let mut text: Vec<u16> = get_text(item.hwndItem).encode_utf16().collect();
                    let _ = SetTextColor(canvas.dc, fg);
                    let _ = SetBkMode(canvas.dc, TRANSPARENT);
                    let font = SendMessageW(item.hwndItem, WM_GETFONT, WPARAM(0), LPARAM(0));
                    let old = SelectObject(canvas.dc, HGDIOBJ(font.0 as _));
                    let mut rect = RECT { left: 0, top: 0, right: w, bottom: h };
                    let align = if st.role == ButtonRole::Text {
                        rect.left += 10;
                        DT_LEFT
                    } else {
                        DT_CENTER
                    };
                    if !text.is_empty() {
                        DrawTextW(canvas.dc, &mut text, &mut rect, align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    }
                    SelectObject(canvas.dc, old);
                    canvas.blit_to(item.hDC, item.rcItem.left, item.rcItem.top);
                }
                return Some(LRESULT(1));
            }
            None
        }
        _ => None,
    }
}
