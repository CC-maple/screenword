use super::{get_text, HDC, HBRUSH, HWND, LPARAM, LRESULT, WPARAM};
use std::sync::OnceLock;
use windows::Win32::Foundation::{BOOL, COLORREF, RECT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED, ODT_COMBOBOX};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const BACKGROUND: COLORREF = COLORREF(0x261b13);
pub const FIELD: COLORREF = COLORREF(0x382a20);
pub const FOREGROUND: COLORREF = COLORREF(0xf7eee5);
const BORDER: COLORREF = COLORREF(0x675044);
const SELECTED: COLORREF = COLORREF(0x5a4539);

fn brush(slot: &OnceLock<usize>, color: COLORREF) -> HBRUSH {
    HBRUSH(*slot.get_or_init(|| unsafe { CreateSolidBrush(color).0 as usize }) as _)
}

pub unsafe fn title(hwnd: HWND) {
    let enabled = BOOL(1);
    let _ = DwmSetWindowAttribute(
        hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &enabled as *const BOOL as _,
        std::mem::size_of::<BOOL>() as u32,
    );
}

pub unsafe fn settings_surface(hwnd: HWND) {
    title(hwnd);
    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 230, LWA_ALPHA);
}

pub unsafe fn message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    static PAGE: OnceLock<usize> = OnceLock::new();
    static INPUT: OnceLock<usize> = OnceLock::new();
    static EDGE: OnceLock<usize> = OnceLock::new();
    static PRESSED: OnceLock<usize> = OnceLock::new();
    match msg {
        WM_ERASEBKGND => {
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            FillRect(HDC(wparam.0 as _), &rect, brush(&PAGE, BACKGROUND));
            Some(LRESULT(1))
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let hdc = HDC(wparam.0 as _);
            let control = HWND(lparam.0 as _);
            let mut class = [0u16; 8];
            GetClassNameW(control, &mut class);
            let field = msg != WM_CTLCOLORSTATIC || class[..4] == [69, 100, 105, 116];
            let _ = SetTextColor(hdc, if IsWindowEnabled(control).as_bool() {
                FOREGROUND
            } else {
                COLORREF(0xa99586)
            });
            let _ = SetBkColor(hdc, if field { FIELD } else { BACKGROUND });
            Some(LRESULT(if field { brush(&INPUT, FIELD).0 } else { brush(&PAGE, BACKGROUND).0 } as isize))
        }
        WM_DRAWITEM => {
            let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
            let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
            let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
            FillRect(item.hDC, &item.rcItem, if selected { brush(&PRESSED, SELECTED) } else { brush(&INPUT, FIELD) });
            FrameRect(item.hDC, &item.rcItem, brush(&EDGE, BORDER));
            let combo = item.CtlType == ODT_COMBOBOX;
            let mut text: Vec<u16> = if combo {
                let index = WPARAM(item.itemID as usize);
                let length = SendMessageW(item.hwndItem, CB_GETLBTEXTLEN, index, LPARAM(0)).0;
                if length < 0 {
                    return Some(LRESULT(1));
                }
                let mut value = vec![0; length as usize + 1];
                SendMessageW(item.hwndItem, CB_GETLBTEXT, index, LPARAM(value.as_mut_ptr() as isize));
                value.truncate(length as usize);
                value
            } else {
                get_text(item.hwndItem).encode_utf16().collect()
            };
            let mut rect = item.rcItem;
            let _ = SetTextColor(item.hDC, if disabled { COLORREF(0xa99586) } else { FOREGROUND });
            let _ = SetBkMode(item.hDC, TRANSPARENT);
            let font = SendMessageW(item.hwndItem, WM_GETFONT, WPARAM(0), LPARAM(0));
            let old = SelectObject(item.hDC, HGDIOBJ(font.0 as _));
            if combo { rect.left += 5; }
            let alignment = if combo { DT_LEFT } else { DT_CENTER };
            if !text.is_empty() {
                DrawTextW(item.hDC, &mut text, &mut rect, alignment | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            }
            SelectObject(item.hDC, old);
            if item.itemState.0 & ODS_FOCUS.0 != 0 {
                let _ = DrawFocusRect(item.hDC, &item.rcItem);
            }
            Some(LRESULT(1))
        }
        _ => None,
    }
}
