use windows::Win32::Foundation::{GetLastError, SetLastError, HWND, RECT, WIN32_ERROR};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
};
use windows::Win32::UI::WindowsAndMessaging::HICON;

const ICON_ID: u32 = 1;

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    }
}

fn tip_data(window: HWND, hotkey: &str) -> NOTIFYICONDATAW {
    let mut data = icon_data(window);
    data.uFlags = NIF_TIP;
    let tip = format!("ScreenWord 截图查词 · {hotkey}");
    for (unit, slot) in tip.encode_utf16().zip(&mut data.szTip[..127]) {
        *slot = unit;
    }
    data
}

pub fn add(window: HWND, icon: HICON, callback: u32, hotkey: &str) -> Result<(), u32> {
    let mut data = tip_data(window, hotkey);
    data.uFlags |= NIF_ICON | NIF_MESSAGE;
    data.hIcon = icon;
    data.uCallbackMessage = callback;
    unsafe {
        SetLastError(WIN32_ERROR(0));
        if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            Ok(())
        } else {
            Err(GetLastError().0)
        }
    }
}

pub fn update_tip(window: HWND, hotkey: &str) -> bool {
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &tip_data(window, hotkey)).as_bool() }
}

pub fn remove(window: HWND) -> bool {
    unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(window)).as_bool() }
}

pub fn bounds(window: HWND) -> windows::core::Result<RECT> {
    let identifier = NOTIFYICONIDENTIFIER {
        cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    };
    unsafe { Shell_NotifyIconGetRect(&identifier) }
}
