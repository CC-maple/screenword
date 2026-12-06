#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod card;
mod theme;

use screenword::capture::{self, Capture};
use screenword::capture_window;
use screenword::cli::{self, Command, WindowKind};
use screenword::config::{self, Backend, Config, Paths, DEFAULT_HOTKEY};
use screenword::db::{Entry, Store};
use screenword::diagnostics;
use screenword::dsh;
use screenword::fixture::Fixture;
use screenword::hotkey::{self, Hotkey};
use screenword::logging::{self, Level};
use screenword::ocr;
use screenword::snapshot;
use screenword::tray;
use screenword::util;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    GetLastError, COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE,
    WPARAM, ERROR_HOTKEY_ALREADY_REGISTERED,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW,
    EndPaint, FillRect, GetTextFaceW,
    GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    GetStockObject, InvalidateRect, Rectangle, RedrawWindow, ScreenToClient,
    SelectObject, SetBkMode, SetTextColor, UpdateWindow, BLACK_BRUSH, COLOR_WINDOW,
    DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DRAW_TEXT_FORMAT, HBRUSH, HDC, HFONT, HGDIOBJ,
    NULL_BRUSH, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
    RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE,
};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_BAR_CLASSES, ICC_LISTVIEW_CLASSES, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
    LVCF_TEXT, LVCF_WIDTH, LVCF_SUBITEM, LVCFMT_LEFT, LVCOLUMNW, LVCOLUMNW_MASK, LVIF_TEXT,
    LVITEMW,
    LVM_DELETEALLITEMS, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW, LVM_INSERTITEMW,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMTEXTW, LVS_EX_FULLROWSELECT, LVS_EX_GRIDLINES,
    LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL, LVNI_SELECTED, NMHDR, NM_DBLCLK,
    LVM_SETBKCOLOR, LVM_SETTEXTBKCOLOR, LVM_SETTEXTCOLOR,
    TBM_SETPOS, TBM_SETRANGEMAX,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, RegisterHotKey, ReleaseCapture, SetCapture, SetFocus, UnregisterHotKey,
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_NOREPEAT, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_WORKER_RESULT: u32 = WM_APP + 2;
const WM_APP_WORKER_STAGE: u32 = WM_APP + 3;
const WM_APP_SHOW: u32 = WM_APP + 4;
const WM_APP_OPEN_SETTINGS: u32 = WM_APP + 5;
const WM_APP_DSH_RESULT: u32 = WM_APP + 6;

const HOTKEY_ID: i32 = 1;
const ESC_HOTKEY_ID: i32 = 2;
const MULTI_HOTKEY_ID: i32 = 3;
const MULTI_HOTKEY: &str = "Alt+Q";
const SETTINGS_CLIENT_HEIGHT: i32 = 484;

const ID_MAIN_HISTORY: usize = 1001;
const ID_MAIN_SETTINGS: usize = 1002;
const ID_MAIN_COPY: usize = 1003;
const ID_MAIN_EXIT: usize = 1004;
const ID_MAIN_COPY_SOURCE: usize = 1005;
const ID_MAIN_COPY_TRANSLATION: usize = 1006;
const ID_MAIN_HIDE: usize = 1007;
const ID_MAIN_FIXED_POSITION: usize = 1008;
const ID_MAIN_RETRY_IMAGE: usize = 1009;

const ID_SET_SAVE: usize = 1101;
const ID_SET_CANCEL: usize = 1102;
const ID_SET_OPEN_DATA: usize = 1103;
const ID_SET_BACKEND: usize = 1104;
const ID_SET_DSH_CONNECT: usize = 1105;
const ID_SET_DSH_NEW: usize = 1106;
const ID_SET_ADVANCED: usize = 1107;
const ID_SET_WIDTH_DOWN: usize = 1108;
const ID_SET_WIDTH_UP: usize = 1109;
const ID_SET_KEEP_DOWN: usize = 1110;
const ID_SET_KEEP_UP: usize = 1111;
const WIDTH_STEP: u16 = 20;
const KEEP_STEP: u16 = 5;

const ID_HIST_SEARCH: usize = 1201;
const ID_HIST_OPEN: usize = 1202;
const ID_HIST_COPY: usize = 1203;
const ID_HIST_CLOSE: usize = 1204;

const ID_DETAIL_COPY: usize = 1301;
const ID_DETAIL_CLOSE: usize = 1302;
const ID_DETAIL_OPEN_SHOT: usize = 1303;

const ID_TRAY_SHOW: usize = 1401;
const ID_TRAY_HISTORY: usize = 1402;
const ID_TRAY_SETTINGS: usize = 1403;
const ID_TRAY_EXIT: usize = 1404;

const WM_SETFONT_VALUE: u32 = 0x0030;
const FIXTURE_TIMER_ID: usize = 1;
const TRAY_RETRY_TIMER_ID: usize = 2;
const MENU_ANIM_TIMER_ID: usize = 3;
const TBM_GETPOS: u32 = WM_USER;
const TRAY_UNAVAILABLE: &str = "托盘图标暂不可用，可从浮窗底部退出。";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match cli::parse(&args) {
        Ok(o) => o,
        Err(e) => {
            cli::attach_console();
            eprintln!("{e}\n\n{}", cli::help());
            std::process::exit(2);
        }
    };
    match options.command {
        Command::Help => {
            cli::attach_console();
            print!("{}", cli::help());
        }
        Command::Version => {
            cli::attach_console();
            cli::print_version();
        }
        Command::Diagnose => {
            cli::attach_console();
            match diagnostics::report(options.log_level) {
                Ok(json) => println!("{json}"),
                Err(e) => {
                    eprintln!("诊断失败：{e}");
                    std::process::exit(1);
                }
            }
        }
        Command::Quit => {
            if let Some(hwnd) = capture_window::find_window_by_class(WindowKind::Result.class_name()) {
                let result =
                    unsafe { PostMessageW(hwnd, WM_COMMAND, WPARAM(ID_TRAY_EXIT), LPARAM(0)) };
                if let Err(e) = result {
                    cli::attach_console();
                    eprintln!("无法请求 ScreenWord 退出：{e}");
                    std::process::exit(1);
                }
            }
        }
        Command::Snapshot { window, out } => {
            cli::attach_console();
            if let Err(e) = run_snapshot(window, &out) {
                eprintln!("截图失败：{e}");
                std::process::exit(1);
            }
            println!("已保存 {} 窗口截图到 {}", window.label(), out.display());
        }
        Command::RenderFixture {
            fixture,
            window,
            out,
        } => {
            cli::attach_console();
            if let Err(e) = run_fixture(&fixture, window, &out, options.log_level) {
                eprintln!("渲染样例失败：{e}");
                std::process::exit(1);
            }
            println!("已保存样例窗口截图到 {}", out.display());
        }
        Command::Run { background } => {
            if let Err(e) = run_app(AppMode::Normal { background }, options.log_level) {
                let error = format!("ScreenWord 启动失败：\n{e}");
                if background {
                    eprintln!("{error}");
                    std::process::exit(1);
                } else {
                    message_box(HWND::default(), &error, MB_ICONERROR);
                }
            }
        }
    }
}

fn run_snapshot(window: WindowKind, out: &std::path::Path) -> Result<(), String> {
    let hwnd = capture_window::find_window_by_class(window.class_name())
        .ok_or_else(|| format!("没有找到运行中的 {} 窗口。", window.label()))?;
    capture_window::capture_window_png(hwnd, out)
}

fn run_fixture(
    path: &std::path::Path,
    window: WindowKind,
    out: &std::path::Path,
    level: Level,
) -> Result<(), String> {
    let fixture = Fixture::load(path)?;
    run_app(AppMode::Fixture { fixture, window, out: out.to_path_buf() }, level)
}

enum AppMode {
    Normal { background: bool },
    Fixture { fixture: Fixture, window: WindowKind, out: PathBuf },
}

struct Fonts {
    small: HFONT,
    body: HFONT,
    strong: HFONT,
    button: HFONT,
    latin: HFONT,
    card_small: HFONT,
    card_source: HFONT,
    card_source_cjk: HFONT,
    card_body: HFONT,
    overlay: HFONT,
    icons: HFONT,
}

impl Fonts {
    unsafe fn new(dpi: u32) -> Self {
        theme::load_embedded_fonts();
        let scale = |px: i32| -((px as f64 * dpi as f64 / 96.0).round() as i32).max(9);
        let make = |height: i32, weight: i32, quality: u32, face: PCWSTR| -> HFONT {
            CreateFontW(
                height, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, quality, 0, face,
            )
        };
        let dc = CreateCompatibleDC(None);
        let has_family = |name: PCWSTR| -> bool {
            let font = make(scale(14), 400, 4, name);
            let old = SelectObject(dc, HGDIOBJ(font.0));
            let mut face = [0; 32];
            let _ = GetTextFaceW(dc, Some(&mut face));
            SelectObject(dc, old);
            let _ = DeleteObject(HGDIOBJ(font.0));
            PCWSTR::from_raw(face.as_ptr()).as_wide() == name.as_wide()
        };
        let pick = |candidates: &[PCWSTR], fallback: PCWSTR| -> PCWSTR {
            candidates.iter().copied().find(|&c| has_family(c)).unwrap_or(fallback)
        };
        let latin = pick(&[w!("Google Sans"), w!("Inter")], w!("Segoe UI"));
        let chinese = pick(&[w!("Noto Sans SC")], w!("Microsoft YaHei UI"));
        let chinese_med = pick(&[w!("Noto Sans SC Medium"), w!("Noto Sans SC")], w!("Microsoft YaHei UI"));
        let icons = pick(&[w!("Segoe Fluent Icons")], w!("Segoe MDL2 Assets"));
        let _ = DeleteDC(dc);
        let ct = 5; // CLEARTYPE_QUALITY for standard controls
        let aa = 4; // ANTIALIASED_QUALITY for alpha-blended DIB surfaces
        Self {
            small: make(scale(12), 400, ct, chinese),
            body: make(scale(14), 400, ct, chinese),
            strong: make(scale(14), 600, ct, chinese_med),
            button: make(scale(14), 500, ct, chinese_med),
            latin: make(scale(14), 400, ct, latin),
            card_small: make(scale(12), 400, aa, chinese),
            card_source: make(scale(14), 400, aa, latin),
            card_source_cjk: make(scale(14), 400, aa, chinese),
            card_body: make(scale(15), 400, aa, chinese),
            overlay: make(scale(21), 700, ct, chinese),
            icons: make(scale(14), 400, aa, icons),
        }
    }

    unsafe fn destroy(&self) {
        for f in [
            self.small, self.body, self.strong, self.button, self.latin,
            self.card_small, self.card_source, self.card_source_cjk, self.card_body, self.overlay, self.icons,
        ] {
            let _ = DeleteObject(HGDIOBJ(f.0));
        }
    }
}

#[derive(Default)]
struct SettingsControls {
    backend: HWND,
    mode: HWND,
    base_url: HWND,
    api_key: HWND,
    model: HWND,
    reasoning: HWND,
    timeout: HWND,
    hotkey: HWND,
    save: HWND,
    cancel: HWND,
    open_data: HWND,
    dsh_connect: HWND,
    dsh_new: HWND,
    dsh_status: HWND,
    dsh_session_label: HWND,
    dsh_session: HWND,
    dsh_current_label: HWND,
    dsh_current: HWND,
    transparency: HWND,
    transparency_label: HWND,
    result_max_width: HWND,
    keep_screenshots: HWND,
    openai_labels: [HWND; 3],
    dsh_label: HWND,
    advanced: HWND,
    advanced_open: bool,
    advanced_rows: Vec<(HWND, i32, bool)>,
    shared_rows: Vec<(HWND, i32)>,
    card_rects: [RECT; 2],
    static_controls: Vec<HWND>,
}

#[derive(Default)]
struct HistoryControls {
    search: HWND,
    search_button: HWND,
    list: HWND,
    open: HWND,
    copy: HWND,
    close: HWND,
    status: HWND,
}

#[derive(Default)]
struct DetailControls {
    time: HWND,
    source: HWND,
    translation: HWND,
    open_shot: HWND,
    copy: HWND,
    close: HWND,
}

#[derive(Clone, Copy)]
struct WidthPreview {
    value: u16,
    origin: POINT,
    was_visible: bool,
    scroll: i32,
}

struct App {
    hinstance: HINSTANCE,
    icon: HICON,
    dpi: u32,
    config: Config,
    paths: Paths,
    store: Store,
    fonts: Fonts,
    main: HWND,
    settings: HWND,
    history: HWND,
    detail: HWND,
    overlay: HWND,
    card: card::Card,
    width_preview: Option<WidthPreview>,
    last_selection: Option<RECT>,
    settings_controls: SettingsControls,
    history_controls: HistoryControls,
    detail_controls: DetailControls,
    hotkey: Option<Hotkey>,
    taskbar_created: u32,
    tray_added: bool,
    capture: Option<Capture>,
    multi_selection: bool,
    regions: Vec<RECT>,
    translate_button: Option<RECT>,
    selection_monitor: RECT,
    drag_start: Option<POINT>,
    drag_current: Option<POINT>,
    finishing: bool,
    prev_foreground: HWND,
    result_was_visible: bool,
    esc_hotkey: bool,
    busy: bool,
    dsh: Arc<Mutex<dsh::Connection>>,
    dsh_busy: bool,
    dsh_status: String,
    request_id: u64,
    request_started: Option<Instant>,
    fixture_out: Option<PathBuf>,
    fixture_window: WindowKind,
    fixture_error: Option<String>,
    last_success: Option<(String, String)>,
    last_screenshot: Option<Vec<u8>>,
    last_screenshot_path: Option<String>,
    last_lookup_used_image: bool,
    history_entries: Vec<Entry>,
    detail_entry: Option<Entry>,
    exiting: bool,
}

fn scale_px(dpi: u32, v: i32) -> i32 {
    ((v as f64 * dpi as f64 / 96.0).round() as i32).max(1)
}

impl App {
    fn s(&self, v: i32) -> i32 {
        scale_px(self.dpi, v)
    }

    fn can_retry_with_image(&self) -> bool {
        !self.busy && self.last_screenshot.is_some() && !self.last_lookup_used_image
    }

    unsafe fn render_card(&mut self, target: Option<HDC>) -> windows::core::Result<()> {
        self.card.can_copy_translation = self.has_current_translation();
        self.card.can_retry_image = self.can_retry_with_image();
        let layout = self.card_layout();
        self.card.render(
            self.main, target, self.dpi,
            self.fonts.card(),
            layout,
        )?;
        if target.is_none() && self.width_preview.is_some() {
            self.show_width_preview();
        } else if !self.config.fixed_position && target.is_none() && IsWindowVisible(self.main).as_bool() {
            let mut rect = RECT::default();
            GetWindowRect(self.main, &mut rect)?;
            let POINT { x, y } = self.card_position(rect);
            if (x, y) != (rect.left, rect.top) {
                SetWindowPos(self.main, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER)?;
            }
        }
        Ok(())
    }

    unsafe fn card_snapshot(&mut self) -> Result<Vec<u8>, String> {
        self.card.can_copy_translation = self.has_current_translation();
        self.card.can_retry_image = self.can_retry_with_image();
        let layout = self.card_layout();
        self.card.snapshot(
            self.dpi,
            self.fonts.card(),
            layout,
        )
    }

    unsafe fn card_layout(&self) -> card::Layout {
        let mut layout = card::Layout {
            max_width: self.s(i32::from(self.config.result_max_width)),
            fixed_area: None,
            pinned: self.config.fixed_position,
            preview: self.width_preview.is_some(),
        };
        let mut current = RECT::default();
        if GetWindowRect(self.main, &mut current).is_err() {
            return layout;
        }
        if let Some(preview) = self.width_preview {
            layout.max_width = self.s(i32::from(preview.value));
            if !layout.pinned {
                let work = work_area_near(preview.origin, current);
                layout.max_width = layout.max_width.min(work.right - work.left);
                return layout;
            }
        }
        let anchor = self.config.window_x.zip(self.config.window_y)
            .map_or(POINT { x: current.left, y: current.top }, |(x, y)| POINT { x, y });
        let reference = if layout.pinned {
            RECT { left: anchor.x, top: anchor.y, right: anchor.x + 1, bottom: anchor.y + 1 }
        } else {
            self.last_selection.unwrap_or(current)
        };
        let monitor = MonitorFromRect(&reference, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            layout.max_width = layout.max_width.min(info.rcWork.right - info.rcWork.left);
            if layout.pinned {
                layout.fixed_area = Some(card::fixed_area(anchor, info.rcWork, SIZE {
                    cx: self.s(card::MIN_WIDTH),
                    cy: self.s(card::MIN_HEIGHT),
                }));
            }
        }
        layout
    }

    unsafe fn card_position(&self, rect: RECT) -> POINT {
        if self.config.fixed_position {
            return POINT { x: rect.left, y: rect.top };
        }
        if let Some(selection) = self.last_selection {
            let monitor = MonitorFromRect(&selection, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                return card::avoid(selection, rect, info.rcWork, self.s(12));
            }
        }
        let (mut x, mut y) = (rect.left, rect.top);
        clamp_window_position(&mut x, &mut y, rect.right - rect.left, rect.bottom - rect.top);
        POINT { x, y }
    }

    unsafe fn set_status(&mut self, text: &str) {
        self.card.status = text.into();
        let _ = self.render_card(None);
    }

    unsafe fn set_result(&mut self, source: &str, translation: &str) {
        self.card.source = source.into();
        self.card.translation = translation.into();
        self.card.scroll = 0;
        let _ = self.render_card(None);
    }

    unsafe fn preview_transparency(&mut self, value: u8) {
        self.card.transparency = value;
        let _ = self.render_card(None);
        if !self.settings.0.is_null() {
            theme::settings_surface(self.settings, value);
        }
    }

    unsafe fn preview_width(&mut self, value: u16) {
        if let Some(preview) = &mut self.width_preview {
            preview.value = value;
        } else {
            let mut rect = RECT::default();
            if GetWindowRect(self.main, &mut rect).is_err() {
                return;
            }
            self.width_preview = Some(WidthPreview {
                value,
                origin: POINT { x: rect.left, y: rect.top },
                was_visible: IsWindowVisible(self.main).as_bool(),
                scroll: self.card.scroll,
            });
        }
        let _ = self.render_card(None);
    }

    unsafe fn show_width_preview(&self) {
        let Some(preview) = self.width_preview else { return };
        if self.config.fixed_position {
            let _ = SetWindowPos(self.main, self.settings, 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE);
            return;
        }
        let mut frame = RECT::default();
        let mut settings = RECT::default();
        if GetWindowRect(self.main, &mut frame).is_err() || GetWindowRect(self.settings, &mut settings).is_err() {
            return;
        }
        let preferred = RECT {
            left: preview.origin.x,
            top: preview.origin.y,
            right: preview.origin.x + frame.right - frame.left,
            bottom: preview.origin.y + frame.bottom - frame.top,
        };
        let work = work_area_near(preview.origin, frame);
        let POINT { x, y } = card::avoid(settings, preferred, work, self.s(12));
        let _ = SetWindowPos(self.main, self.settings, x, y, 0, 0, SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE);
    }

    unsafe fn finish_width_preview(&mut self) {
        let Some(preview) = self.width_preview.take() else { return };
        if !self.config.fixed_position {
            let _ = SetWindowPos(self.main, None, preview.origin.x, preview.origin.y, 0, 0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.card.scroll = preview.scroll;
        if !preview.was_visible {
            self.hide_result();
        }
    }

    fn has_current_translation(&self) -> bool {
        self.last_success.as_ref().is_some_and(|(source, translation)| {
            source == &self.card.source && translation == &self.card.translation
        })
    }

    unsafe fn show_result(&self, activate: bool) {
        if self.main.0.is_null() {
            return;
        }
        if self.width_preview.is_some() {
            self.show_width_preview();
            return;
        }
        if IsIconic(self.main).as_bool() {
            let _ = OpenIcon(self.main);
        }
        let mut rc = RECT::default();
        if GetWindowRect(self.main, &mut rc).is_ok() {
            let POINT { x, y } = self.card_position(rc);
            let flags = SET_WINDOW_POS_FLAGS(
                SWP_NOSIZE.0 | SWP_SHOWWINDOW.0
                    | if activate { 0 } else { SWP_NOACTIVATE.0 },
            );
            let _ = SetWindowPos(self.main, HWND_TOPMOST, x, y, 0, 0, flags);
        }
        let _ = ShowWindow(self.main, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
        if activate {
            let _ = SetForegroundWindow(self.main);
        }
    }

    unsafe fn hide_result(&self) {
        let _ = ShowWindow(self.main, SW_HIDE);
    }

    unsafe fn save_window_position(&mut self) {
        if self.main.0.is_null() || self.exiting || self.width_preview.is_some() || self.config.fixed_position {
            return;
        }
        let mut rc = RECT::default();
        if GetWindowRect(self.main, &mut rc).is_ok() {
            self.config.window_x = Some(rc.left);
            self.config.window_y = Some(rc.top);
            let _ = self.config.save(&self.paths.config_file);
        }
    }

    unsafe fn save_config(&self) {
        let _ = self.config.save(&self.paths.config_file);
    }

    unsafe fn toggle_fixed_position(&mut self) {
        let mut config = self.config.clone();
        config.fixed_position = !config.fixed_position;
        let mut rect = RECT::default();
        if GetWindowRect(self.main, &mut rect).is_ok() {
            config.window_x = Some(rect.left);
            config.window_y = Some(rect.top);
        }
        if let Err(error) = config.save(&self.paths.config_file) {
            logging::error(0, "config_save", &error);
            message_box(self.main, &format!("保存浮窗位置设置失败：{error}"), MB_ICONWARNING);
            return;
        }
        self.config = config;
        if let (Some(preview), Some((x, y))) = (
            &mut self.width_preview, self.config.window_x.zip(self.config.window_y),
        ) {
            preview.origin = POINT { x, y };
        }
        self.last_selection = None;
        let _ = self.render_card(None);
    }

    unsafe fn open_settings(&mut self) {
        if !self.settings.0.is_null() {
            let _ = ShowWindow(self.settings, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(self.settings);
            return;
        }
        if let Err(e) = create_settings_window(self) {
            message_box(self.main, &format!("无法打开设置：{e}"), MB_ICONERROR);
        }
    }

    unsafe fn open_history(&mut self) {
        if !self.history.0.is_null() {
            refresh_history(self);
            let _ = ShowWindow(self.history, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(self.history);
            return;
        }
        if let Err(e) = create_history_window(self) {
            message_box(self.main, &format!("无法打开历史：{e}"), MB_ICONERROR);
        }
    }

    unsafe fn open_detail(&mut self, entry: Entry) {
        if !self.detail.0.is_null() {
            let _ = DestroyWindow(self.detail);
            self.detail = HWND::default();
        }
        if let Err(e) = create_detail_window(self, entry) {
            message_box(self.main, &format!("无法打开记录：{e}"), MB_ICONERROR);
        }
    }
}

unsafe fn set_text(hwnd: HWND, text: &str) {
    let wide = util::to_wide(text);
    let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
}

unsafe fn get_text(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd).max(0) as usize;
    let mut buf = vec![0u16; len + 1];
    let n = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

unsafe fn apply_font(hwnd: HWND, font: HFONT) {
    SendMessageW(
        hwnd,
        WM_SETFONT_VALUE,
        WPARAM(font.0 as usize),
        LPARAM(1),
    );
}

unsafe fn hmenu_id(id: usize) -> HMENU {
    HMENU(id as *mut c_void)
}

fn message_box(hwnd: HWND, text: &str, extra: MESSAGEBOX_STYLE) {
    let text_wide = util::to_wide(text);
    let title = util::to_wide("ScreenWord 截图查词");
    unsafe {
        MessageBoxW(
            hwnd,
            PCWSTR(text_wide.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_SETFOREGROUND | MB_TOPMOST | extra,
        );
    }
}

unsafe fn create_control(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: WINDOW_STYLE,
    exstyle: WINDOW_EX_STYLE,
    id: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    hinstance: HINSTANCE,
    font: HFONT,
) -> Result<HWND, String> {
    let text_w = util::to_wide(text);
    let hwnd = CreateWindowExW(
        exstyle,
        class,
        PCWSTR(text_w.as_ptr()),
        style,
        x,
        y,
        w,
        h,
        parent,
        hmenu_id(id),
        hinstance,
        None,
    )
    .map_err(|e| format!("创建控件失败：{e}"))?;
    apply_font(hwnd, font);
    Ok(hwnd)
}

unsafe fn style_with(base: WINDOW_STYLE, bits: u32) -> WINDOW_STYLE {
    WINDOW_STYLE(base.0 | bits)
}

fn run_app(mode: AppMode, log_level: Level) -> Result<(), String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: windows::Win32::UI::Controls::INITCOMMONCONTROLSEX_ICC(
                ICC_LISTVIEW_CLASSES.0 | ICC_STANDARD_CLASSES.0 | ICC_BAR_CLASSES.0,
            ),
        };
        let _ = InitCommonControlsEx(&icc);
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).ok();

        let is_normal = matches!(mode, AppMode::Normal { .. });
        let background = matches!(mode, AppMode::Normal { background: true });
        let system_dpi = GetDpiForSystem().max(96);
        let dpi = if is_normal {
            system_dpi
        } else {
            std::env::var("SCREENWORD_FIXTURE_DPI")
                .ok()
                .and_then(|value| value.parse::<u32>().ok())
                .filter(|value| (96..=192).contains(value))
                .unwrap_or(system_dpi)
        };
        if is_normal {
            if let Ok(existing) = FindWindowW(w!("ScreenWordMain"), PCWSTR::null()) {
                if !existing.0.is_null() {
                    if !background {
                        let _ = PostMessageW(existing, WM_APP_SHOW, WPARAM(0), LPARAM(0));
                    }
                    return Ok(());
                }
            }
        }

        let paths = config::resolve_paths()?;
        let (config, config_warning) = paths.load_or_create()?;
        let store = Store::open(&paths.db_file)?;
        let log_path = match logging::init(&paths.data_dir, log_level) {
            Ok(p) => p,
            Err(e) => {
                let fallback = paths.data_dir.join("screenword.log");
                eprintln!("{e}");
                fallback
            }
        };
        logging::info(
            0,
            &format!(
                "app_start version={} dpi={} data_dir={} portable={} log={}",
                env!("CARGO_PKG_VERSION"),
                dpi,
                paths.data_dir.display(),
                paths.portable,
                log_path.display()
            ),
        );
        let module = GetModuleHandleW(None).map_err(|e| format!("获取模块句柄失败：{e}"))?;
        let hinstance = HINSTANCE(module.0);
        let icon = LoadIconW(hinstance, PCWSTR(1 as _))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default();
        let fonts = Fonts::new(dpi);
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();

        register_class(
            w!("ScreenWordMain"),
            Some(main_wndproc),
            icon,
            cursor,
            HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
            hinstance,
        )?;
        register_class(
            w!("ScreenWordOverlay"),
            Some(overlay_wndproc),
            icon,
            LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            HBRUSH(GetStockObject(BLACK_BRUSH).0),
            hinstance,
        )?;
        register_class(
            w!("ScreenWordSettings"),
            Some(settings_wndproc),
            icon,
            cursor,
            HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
            hinstance,
        )?;
        register_class(
            w!("ScreenWordHistory"),
            Some(history_wndproc),
            icon,
            cursor,
            HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
            hinstance,
        )?;
        register_class(
            w!("ScreenWordDetail"),
            Some(detail_wndproc),
            icon,
            cursor,
            HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
            hinstance,
        )?;

        let (fixture_out, fixture_window, initial_fixture) = match mode {
            AppMode::Normal { .. } => (None, WindowKind::Result, None),
            AppMode::Fixture { fixture, window, out } => (Some(out), window, Some(fixture)),
        };
        let dsh_status = dsh_idle_status(&paths, &config.dsh_session_id);

        let transparency = config.transparency;
        let app = Box::new(App {
            hinstance,
            icon,
            dpi,
            config,
            paths,
            store,
            fonts,
            main: HWND::default(),
            settings: HWND::default(),
            history: HWND::default(),
            detail: HWND::default(),
            overlay: HWND::default(),
            card: card::Card::default(),
            width_preview: None,
            last_selection: None,
            settings_controls: SettingsControls::default(),
            history_controls: HistoryControls::default(),
            detail_controls: DetailControls::default(),
            hotkey: None,
            taskbar_created: if is_normal {
                RegisterWindowMessageW(w!("TaskbarCreated"))
            } else {
                0
            },
            tray_added: false,
            capture: None,
            multi_selection: false,
            regions: Vec::new(),
            translate_button: None,
            selection_monitor: RECT::default(),
            drag_start: None,
            drag_current: None,
            finishing: false,
            prev_foreground: HWND::default(),
            result_was_visible: false,
            esc_hotkey: false,
            busy: false,
            dsh: Arc::new(Mutex::new(dsh::Connection::default())),
            dsh_busy: false,
            dsh_status,
            request_id: 0,
            request_started: None,
            fixture_out,
            fixture_window,
            fixture_error: None,
            last_success: None,
            last_screenshot: None,
            last_screenshot_path: None,
            last_lookup_used_image: false,
            history_entries: Vec::new(),
            detail_entry: None,
            exiting: false,
        });
        let app_ptr: *mut App = Box::into_raw(app);

        create_main_window(app_ptr)?;
        let main = (*app_ptr).main;
        (*app_ptr).card.transparency = transparency;
        (*app_ptr).render_card(None).map_err(|e| format!("绘制浮窗失败：{e}"))?;

        if let Some(fixture) = initial_fixture {
            let display = fixture.display_translation().to_string();
            (*app_ptr).set_status(&fixture.status);
            (*app_ptr).set_result(&fixture.source, &display);
            if !display.trim().is_empty() && !fixture.status.contains("失败") {
                (*app_ptr).last_success = Some((fixture.source.clone(), display));
                (*app_ptr).last_screenshot = Some(vec![0]);
                (*app_ptr).last_lookup_used_image = fixture.source.trim().is_empty();
            }
            if std::env::var("SCREENWORD_FIXTURE_MENU").as_deref() == Ok("1") {
                (*app_ptr).card.menu_open = true;
                (*app_ptr).card.menu_progress = 1.0;
                let _ = (*app_ptr).render_card(None);
            }
            if fixture_window == WindowKind::Settings {
                create_settings_window(&mut *app_ptr)?;
                if std::env::var("SCREENWORD_FIXTURE_ADVANCED").as_deref() == Ok("1") {
                    (*app_ptr).settings_controls.advanced_open = true;
                    layout_settings(&mut *app_ptr);
                }
            } else {
                (*app_ptr).show_result(false);
            }
            if SetTimer(main, FIXTURE_TIMER_ID, 450, None) == 0 {
                (*app_ptr).fixture_error = Some("无法启动样例渲染计时器。".to_string());
                PostQuitMessage(0);
            }
            logging::info(
                0,
                &format!("fixture_render_started window={}", main.0 as isize),
            );
        } else {
            let app = &mut *app_ptr;
            set_initial_text(app);
            if !background {
                app.show_result(true);
            }
            register_initial_hotkey(app, !background);
            if let Some(warning) = config_warning {
                if background {
                    logging::error(0, "config_load", &warning);
                } else {
                    message_box(main, &warning, MB_ICONWARNING);
                }
            }
            if app.config.backend == Backend::OpenAi && app.config.api_key.trim().is_empty() {
                app.set_status("尚未配置 API Key，请点“设置”。");
            } else {
                app.set_status(&format!(
                    "{} 框选英文，松开即查；Esc 或右键取消。",
                    app.hotkey
                        .as_ref()
                        .map(|h| h.label.as_str())
                        .unwrap_or(DEFAULT_HOTKEY)
                ));
            }
            register_tray(app, "startup");
        }

        let mut msg = MSG::default();
        loop {
            let ret = GetMessageW(&mut msg, HWND::default(), 0, 0);
            if ret.0 <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let fixture_mode = (*app_ptr).fixture_out.is_some();
        let fixture_error = (*app_ptr).fixture_error.clone();
        let app = Box::from_raw(app_ptr);
        if fixture_mode && !app.settings.0.is_null() {
            let _ = DestroyWindow(app.settings);
        }
        if fixture_mode && !app.main.0.is_null() {
            let _ = DestroyWindow(app.main);
        }
        app.fonts.destroy();
        logging::info(0, "app_exit");
        drop(app);
        if fixture_mode {
            if let Some(e) = fixture_error {
                return Err(e);
            }
        }
    }
    Ok(())
}

unsafe fn register_class(
    name: PCWSTR,
    proc: WNDPROC,
    icon: HICON,
    cursor: HCURSOR,
    background: HBRUSH,
    hinstance: HINSTANCE,
) -> Result<(), String> {
    let wc = WNDCLASSW {
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: proc,
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: icon,
        hCursor: cursor,
        hbrBackground: background,
        lpszMenuName: PCWSTR::null(),
        lpszClassName: name,
    };
    if RegisterClassW(&wc) == 0 {
        let err = GetLastError();
        if err.0 != 1410 {
            return Err(format!("注册窗口类失败：Win32 {}", err.0));
        }
    }
    Ok(())
}

unsafe fn create_main_window(app_ptr: *mut App) -> Result<(), String> {
    let app = &mut *app_ptr;
    let width = app.s(i32::from(config::DEFAULT_RESULT_WIDTH));
    let height = app.s(100);
    let exstyle = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED;
    let style = WS_POPUP;
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    AdjustWindowRectEx(&mut rc, style, false, exstyle)
        .map_err(|e| format!("计算窗口尺寸失败：{e}"))?;
    let outer_w = rc.right - rc.left;
    let outer_h = rc.bottom - rc.top;
    let screen_w = GetSystemMetrics(SM_CXSCREEN);
    let screen_h = GetSystemMetrics(SM_CYSCREEN);
    let margin = app.s(24);
    let mut x = screen_w - outer_w - margin;
    let mut y = screen_h - outer_h - margin;
    if let (Some(cx), Some(cy)) = (app.config.window_x, app.config.window_y) {
        x = cx;
        y = cy;
    }
    if !app.config.fixed_position {
        clamp_window_position(&mut x, &mut y, outer_w, outer_h);
    }

    let hwnd = CreateWindowExW(
        exstyle,
        w!("ScreenWordMain"),
        w!("ScreenWord 截图查词"),
        style,
        x,
        y,
        outer_w,
        outer_h,
        HWND::default(),
        HMENU::default(),
        app.hinstance,
        Some(app_ptr as *const c_void),
    )
    .map_err(|e| format!("创建主窗口失败：{e}"))?;
    app.main = hwnd;
    Ok(())
}

fn clamp_window_position(x: &mut i32, y: &mut i32, w: i32, h: i32) {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        let max_x = vx + vw - w;
        let max_y = vy + vh - h;
        *x = (*x).max(vx).min(max_x.max(vx));
        *y = (*y).max(vy).min(max_y.max(vy));
    }
}

impl Fonts {
    fn card(&self) -> card::Fonts {
        card::Fonts {
            small: self.card_small,
            source: self.card_source,
            source_cjk: self.card_source_cjk,
            translation: self.card_body,
            icons: self.icons,
        }
    }

    fn clone_ref(&self) -> FontRefs {
        FontRefs {
            small: self.small,
            body: self.body,
            strong: self.strong,
            button: self.button,
            latin: self.latin,
        }
    }
}

#[derive(Clone, Copy)]
struct FontRefs {
    small: HFONT,
    body: HFONT,
    strong: HFONT,
    button: HFONT,
    latin: HFONT,
}

unsafe fn set_initial_text(app: &mut App) {
    if app.config.backend == Backend::OpenAi && app.config.api_key.trim().is_empty() {
        app.set_result("", "打开「⋯ → 设置」配置模型。");
    } else {
        let prompt = format!("按 {} 框选英文", app.config.hotkey);
        app.set_result("", &prompt);
    }
}

unsafe fn register_initial_hotkey(app: &mut App, show_errors: bool) {
    let spec = match hotkey::parse(&app.config.hotkey) {
        Ok(h) if h.label != MULTI_HOTKEY => h,
        _ => match hotkey::parse(DEFAULT_HOTKEY) {
            Ok(h) => h,
            Err(_) => return,
        },
    };
    match try_register_hotkey(app, &spec, true) {
        Ok(()) => {
            app.hotkey = Some(spec.clone());
            app.config.hotkey = spec.label;
            let _ = app.config.save(&app.paths.config_file);
            update_tray_tip(app);
            logging::info(0, &format!("hotkey_registered label={}", app.config.hotkey));
        }
        Err(e) => {
            app.hotkey = None;
            logging::error(0, "hotkey_register", &e);
            if show_errors {
                message_box(
                    app.main,
                    &format!(
                        "全局热键 {} 注册失败，可能被 LunaTranslator 或其他程序占用。\n\n{e}\n\n请在设置中换一个组合键。",
                        spec.label
                    ),
                    MB_ICONWARNING,
                );
            }
            app.open_settings();
        }
    }
    let mods = HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0);
    match RegisterHotKey(app.main, MULTI_HOTKEY_ID, mods, u32::from(b'Q')) {
        Ok(()) => logging::info(0, "multi_hotkey_registered label=Alt+Q"),
        Err(e) => {
            let text = format!("多框热键 {MULTI_HOTKEY} 注册失败：{e}");
            logging::error(0, "multi_hotkey_register", &text);
            if show_errors {
                message_box(app.main, &text, MB_ICONWARNING);
            }
        }
    }
}

unsafe fn try_register_hotkey(app: &mut App, spec: &Hotkey, startup: bool) -> Result<(), String> {
    if spec.label == MULTI_HOTKEY {
        return Err(format!("{MULTI_HOTKEY} 用于多框查词，请为单框选择其他组合键。"));
    }
    let mods = HOT_KEY_MODIFIERS(spec.modifiers | MOD_NOREPEAT.0);
    if let Some(old) = &app.hotkey {
        if old.modifiers == spec.modifiers && old.vk == spec.vk {
            return Ok(());
        }
        let _ = UnregisterHotKey(app.main, HOTKEY_ID);
    }
    match RegisterHotKey(app.main, HOTKEY_ID, mods, spec.vk) {
        Ok(()) => Ok(()),
        Err(e) => {
            let code = (e.code().0 as u32) & 0xffff;
            if !startup {
                if let Some(old) = app.hotkey.clone() {
                    let _ = RegisterHotKey(
                        app.main,
                        HOTKEY_ID,
                        HOT_KEY_MODIFIERS(old.modifiers | MOD_NOREPEAT.0),
                        old.vk,
                    );
                }
            }
            if code == ERROR_HOTKEY_ALREADY_REGISTERED.0 {
                Err("该组合键已被其他程序注册。".to_string())
            } else {
                Err(format!("Win32 错误 {code}。"))
            }
        }
    }
}

unsafe fn update_tray_tip(app: &mut App) {
    if app.tray_added && !tray::update_tip(app.main, &app.config.hotkey) {
        register_tray(app, "update_tip");
    }
}

unsafe fn register_tray(app: &mut App, reason: &str) {
    let hotkey = &app.config.hotkey;
    let registration = tray::add(app.main, app.icon, WM_APP_TRAY, hotkey);
    let added = registration.is_ok();
    let refreshed = !added && app.tray_added && tray::update_tip(app.main, hotkey);
    app.tray_added = added || refreshed;
    let last_error_hint = registration.err().unwrap_or(0);
    logging::info(
        0,
        &format!(
            "tray_registration reason={reason} added={added} refreshed={refreshed} last_error_hint={last_error_hint}"
        ),
    );
    if app.tray_added {
        let _ = KillTimer(app.main, TRAY_RETRY_TIMER_ID);
        if app.card.status == TRAY_UNAVAILABLE {
            app.set_status("托盘图标已恢复。");
        }
    } else {
        app.set_status(TRAY_UNAVAILABLE);
        if reason == "retry" || SetTimer(app.main, TRAY_RETRY_TIMER_ID, 1500, None) == 0 {
            logging::error(0, "tray_register", TRAY_UNAVAILABLE);
        }
    }
}

unsafe fn remove_tray(app: &mut App) {
    if app.tray_added {
        let removed = tray::remove(app.main);
        logging::info(0, &format!("tray_removed removed={removed}"));
        app.tray_added = false;
    }
}

unsafe fn show_tray_menu(app: &mut App) {
    let menu = match CreatePopupMenu() {
        Ok(m) => m,
        Err(_) => return,
    };
    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_SHOW, w!("显示小窗"));
    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_HISTORY, w!("历史记录"));
    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_SETTINGS, w!("设置"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_EXIT, w!("退出"));
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(app.main);
    let _ = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
        pt.x,
        pt.y,
        0,
        app.main,
        None,
    );
    let _ = PostMessageW(app.main, 0, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
}

unsafe fn toggle_card_menu(app: &mut App) {
    app.card.menu_open = !app.card.menu_open;
    if !app.card.menu_open {
        app.card.hovered_menu = None;
    }
    let _ = SetTimer(app.main, MENU_ANIM_TIMER_ID, 16, None);
    if !app.card.step_menu_animation() {
        let _ = KillTimer(app.main, MENU_ANIM_TIMER_ID);
    }
    let _ = app.render_card(None);
}

unsafe fn close_card_menu(app: &mut App) {
    if app.card.menu_open || app.card.menu_progress > 0.0 {
        app.card.menu_open = false;
        app.card.hovered_menu = None;
        let _ = SetTimer(app.main, MENU_ANIM_TIMER_ID, 16, None);
        if !app.card.step_menu_animation() {
            let _ = KillTimer(app.main, MENU_ANIM_TIMER_ID);
        }
        let _ = app.render_card(None);
    }
}

fn message_point(lparam: LPARAM) -> POINT {
    POINT {
        x: lparam.0 as i16 as i32,
        y: (lparam.0 >> 16) as i16 as i32,
    }
}

unsafe fn handle_tray_message(app: &mut App, lparam: LPARAM) {
    let event = (lparam.0 as u32) & 0xffff;
    if event == WM_LBUTTONDBLCLK {
        app.show_result(true);
        let _ = SetForegroundWindow(app.main);
    } else if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
        show_tray_menu(app);
    }
}

unsafe fn show_main_from_second_instance(app: &mut App) {
    app.show_result(true);
    let _ = SetForegroundWindow(app.main);
}

unsafe fn handle_main_command(app: &mut App, id: usize) {
    match id {
        ID_MAIN_HISTORY => app.open_history(),
        ID_MAIN_SETTINGS => app.open_settings(),
        ID_MAIN_COPY => copy_result(app),
        ID_MAIN_HIDE => app.hide_result(),
        ID_MAIN_FIXED_POSITION => app.toggle_fixed_position(),
        ID_MAIN_RETRY_IMAGE => retry_with_image(app),
        ID_MAIN_COPY_SOURCE | ID_MAIN_COPY_TRANSLATION => {
            let text = if id == ID_MAIN_COPY_SOURCE { &app.card.source } else { &app.card.translation };
            if !text.is_empty() && (id == ID_MAIN_COPY_SOURCE || app.has_current_translation()) {
                match copy_to_clipboard(app.main, text) {
                    Ok(()) => app.set_status("已复制"),
                    Err(e) => app.set_status(&format!("复制失败：{e}")),
                }
            }
        }
        ID_MAIN_EXIT | ID_TRAY_EXIT => exit_app(app),
        ID_TRAY_SHOW => show_main_from_second_instance(app),
        ID_TRAY_HISTORY => app.open_history(),
        ID_TRAY_SETTINGS => app.open_settings(),
        _ => {}
    }
}

unsafe fn copy_result(app: &mut App) {
    if app.has_current_translation() {
        let (text, notice) = if app.card.source.is_empty() {
            (app.card.translation.clone(), "已复制释义。")
        } else {
            (format!("{}\n{}", app.card.source, app.card.translation), "已复制原文和释义。")
        };
        match copy_to_clipboard(app.main, &text) {
            Ok(()) => app.set_status(notice),
            Err(e) => app.set_status(&format!("复制失败：{e}")),
        }
    } else {
        app.set_status("当前没有可复制的结果。");
    }
}

unsafe fn copy_to_clipboard(owner: HWND, text: &str) -> Result<(), String> {
    let wide = util::to_wide(text);
    let bytes = wide.len() * std::mem::size_of::<u16>();
    OpenClipboard(owner).map_err(|e| format!("打开剪贴板失败：{e}"))?;
    let result = (|| {
        EmptyClipboard().map_err(|e| format!("清空剪贴板失败：{e}"))?;
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes).map_err(|e| format!("分配剪贴板内存失败：{e}"))?;
        let p = GlobalLock(h);
        if p.is_null() {
            return Err("锁定剪贴板内存失败。".to_string());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p as *mut u16, wide.len());
        let _ = GlobalUnlock(h);
        SetClipboardData(13, HANDLE(h.0))
            .map_err(|e| format!("写入剪贴板失败：{e}"))?;
        Ok(())
    })();
    let _ = CloseClipboard();
    result
}

unsafe fn handle_worker_result(app: &mut App, lparam: LPARAM) {
    let ptr = lparam.0 as *mut JobResult;
    if ptr.is_null() {
        return;
    }
    let result = Box::from_raw(ptr);
    if result.seq != app.request_id {
        return;
    }
    app.busy = false;
    if result.screenshot_png.is_some() {
        app.last_screenshot = result.screenshot_png;
        app.last_screenshot_path = result.screenshot_path.clone();
    }
    app.last_lookup_used_image = result.used_image;
    if let Some(connected) = result.dsh_connected {
        app.dsh_status = if connected {
            if app.config.dsh_session_id.trim().is_empty() {
                "已连接，继续使用已保存的对话".into()
            } else {
                "已连接，继续使用绑定的会话".into()
            }
        } else {
            result.error.clone().unwrap_or_else(|| dsh_idle_status(&app.paths, &app.config.dsh_session_id))
        };
    }
    if !app.settings.0.is_null() {
        refresh_backend_controls(app);
    }
    let total_ms = app
        .request_started
        .take()
        .map(|t| t.elapsed().as_millis())
        .unwrap_or(0);
    if let Some(err) = &result.error {
        app.set_result(&result.source, err);
        app.set_status("查词失败");
        app.show_result(false);
        logging::info(
            result.seq,
            &format!("result_shown status=error total_ms={total_ms}"),
        );
        return;
    }
    let source = result.source.trim().to_string();
    let translation = result.translation.trim().to_string();
    app.set_result(&source, &translation);
    app.last_success = Some((source.clone(), translation.clone()));
    let db_started = Instant::now();
    let history_source = if source.is_empty() { "（截图翻译）" } else { &source };
    match app.store.add_with_screenshot(history_source, &translation, result.screenshot_path.as_deref()) {
        Ok(entry) => {
            app.set_status("查词完成，已保存到历史。");
            logging::info(
                result.seq,
                &format!(
                    "history_saved id={} elapsed_ms={}",
                    entry.id,
                    db_started.elapsed().as_millis()
                ),
            );
        }
        Err(e) => {
            app.set_status(&format!("查词完成，但历史保存失败：{e}"));
            logging::error(result.seq, "history", &e);
        }
    }
    app.show_result(false);
    logging::info(
        result.seq,
        &format!(
            "result_shown status=success total_ms={total_ms} source_chars={} translation_chars={}",
            source.chars().count(),
            translation.chars().count()
        ),
    );
}

unsafe fn work_area_near(point: POINT, fallback: RECT) -> RECT {
    let reference = RECT { left: point.x, top: point.y, right: point.x + 1, bottom: point.y + 1 };
    let monitor = MonitorFromRect(&reference, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(monitor, &mut info).as_bool() { info.rcWork } else { fallback }
}

unsafe fn begin_selection(app: &mut App, multi: bool) {
    let req = app.request_id;
    if !app.overlay.0.is_null() {
        return;
    }
    if app.busy || (app.config.backend == Backend::Dsh && app.dsh_busy) {
        app.set_status("正在查询，请稍候…");
        app.show_result(false);
        logging::info(req, "selection_ignored busy");
        return;
    }
    if app.config.backend == Backend::OpenAi && app.config.api_key.trim().is_empty() {
        app.set_result("", "尚未填写 API Key。请点“设置”填写后再查词。");
        app.set_status("未配置 API Key");
        app.show_result(false);
        logging::error(req, "config", "API key is empty");
        return;
    }
    logging::info(req, &format!("selection_started multi={multi}"));
    app.prev_foreground = GetForegroundWindow();
    app.result_was_visible = IsWindowVisible(app.main).as_bool();
    app.hide_result();
    // SAFETY: hiding our own layered window before BitBlt avoids capturing the result overlay.
    std::thread::sleep(Duration::from_millis(70));
    let cap = match capture::capture_virtual_screen() {
        Ok(c) => c,
        Err(e) => {
            if app.result_was_visible {
                app.show_result(false);
            }
            app.set_result("", &format!("截图失败：{e}"));
            app.set_status("截图失败");
            app.show_result(false);
            logging::error(req, "capture", &e);
            return;
        }
    };
    logging::debug(
        req,
        &format!("capture_done width={} height={}", cap.width, cap.height),
    );
    app.capture = Some(cap);
    app.drag_start = None;
    app.drag_current = None;

    let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
    let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
    let mut cursor = POINT { x: vx, y: vy };
    let _ = GetCursorPos(&mut cursor);
    app.selection_monitor = work_area_near(cursor, RECT { left: vx, top: vy, right: vx + vw, bottom: vy + vh });
    app.multi_selection = multi;
    app.regions.clear();
    app.translate_button = None;
    match CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
        w!("ScreenWordOverlay"),
        w!("ScreenWord 框选"),
        WS_POPUP,
        vx,
        vy,
        vw,
        vh,
        HWND::default(),
        HMENU::default(),
        app.hinstance,
        Some(app as *mut App as *const c_void),
    ) {
        Ok(hwnd) => {
            app.overlay = hwnd;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 92, LWA_ALPHA);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                vx,
                vy,
                vw,
                vh,
                SWP_SHOWWINDOW | SWP_NOACTIVATE,
            );
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(hwnd);
            app.esc_hotkey = RegisterHotKey(
                hwnd,
                ESC_HOTKEY_ID,
                HOT_KEY_MODIFIERS(0),
                VK_ESCAPE.0 as u32,
            )
            .is_ok();
            let _ = InvalidateRect(hwnd, None, true);
            let _ = UpdateWindow(hwnd);
            logging::debug(
                req,
                &format!(
                    "overlay_shown rect={vx},{vy},{vw},{vh} esc_hotkey={}",
                    app.esc_hotkey
                ),
            );
        }
        Err(e) => {
            app.capture = None;
            app.set_result("", &format!("无法打开框选层：{e}"));
            app.set_status("框选失败");
            if app.result_was_visible {
                app.show_result(false);
            }
            logging::error(req, "overlay_create", &e.to_string());
        }
    }
}

unsafe fn destroy_overlay(app: &mut App, restore_result: bool) {
    if app.overlay.0.is_null() {
        return;
    }
    if app.esc_hotkey {
        let _ = UnregisterHotKey(app.overlay, ESC_HOTKEY_ID);
        app.esc_hotkey = false;
    }
    let hwnd = app.overlay;
    app.overlay = HWND::default();
    app.drag_start = None;
    app.drag_current = None;
    app.regions.clear();
    app.translate_button = None;
    let _ = ShowWindow(hwnd, SW_HIDE);
    let _ = DestroyWindow(hwnd);
    if restore_result && app.result_was_visible {
        app.show_result(false);
    }
    if !app.prev_foreground.0.is_null() {
        let _ = SetForegroundWindow(app.prev_foreground);
        app.prev_foreground = HWND::default();
    }
}

unsafe fn cancel_selection(app: &mut App, reason: &str) {
    let req = app.request_id;
    app.capture = None;
    destroy_overlay(app, true);
    app.set_status(&format!(
        "已取消（{reason}）。{} 单框 · {MULTI_HOTKEY} 多框。",
        app.config.hotkey,
    ));
    logging::info(req, &format!("selection_cancelled reason={reason}"));
}

unsafe fn selection_rect(app: &App) -> Option<RECT> {
    let a = app.drag_start?;
    let b = app.drag_current?;
    let r = RECT {
        left: a.x.min(b.x),
        top: a.y.min(b.y),
        right: a.x.max(b.x),
        bottom: a.y.max(b.y),
    };
    if r.right - r.left < 4 || r.bottom - r.top < 4 {
        return None;
    }
    Some(r)
}

unsafe fn finish_selection(app: &mut App, mut regions: Vec<RECT>) {
    capture::reading_order(&mut regions);
    let bounds = regions.iter().copied().reduce(|a, b| RECT {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    });
    let Some(bounds) = bounds else { return };
    logging::info(
        app.request_id,
        &format!(
            "selection_finished regions={} width={} height={}",
            regions.len(),
            bounds.right - bounds.left,
            bounds.bottom - bounds.top
        ),
    );
    let regions = match app.capture.take().and_then(|capture| {
        regions
            .into_iter()
            .map(|rect| capture.crop(rect).map(|crop| capture::RegionCrop { rect, crop }))
            .collect::<Option<Vec<_>>>()
    }) {
        Some(regions) => regions,
        None => {
            app.capture = None;
            destroy_overlay(app, false);
            app.set_result("", "选区无效，请重新框选。");
            app.set_status("框选失败");
            app.show_result(false);
            logging::error(app.request_id, "crop", "selection is outside capture");
            return;
        }
    };
    app.last_selection = Some(bounds);
    destroy_overlay(app, false);
    start_lookup(app, regions);
}

unsafe fn start_lookup(app: &mut App, regions: Vec<capture::RegionCrop>) {
    app.busy = true;
    if !app.settings.0.is_null() {
        refresh_backend_controls(app);
    }
    let seq = app.request_id;
    let config = app.config.clone();
    let image_mode = config.is_image_mode();
    let preparing = if image_mode { "正在准备截图…" } else { "正在识别所选文字…" };
    app.last_success = None;
    app.last_screenshot = None;
    app.last_screenshot_path = None;
    app.last_lookup_used_image = image_mode;
    app.set_result("", preparing);
    app.set_status(preparing);
    app.show_result(false);
    let dsh = Arc::clone(&app.dsh);
    let data_dir = app.paths.data_dir.clone();
    let main_raw = app.main.0 as isize;
    logging::info(
        seq,
        &format!(
            "lookup_started mode={} regions={}",
            config.capture_mode,
            regions.len()
        ),
    );
    std::thread::spawn(move || {
        let main = HWND(main_raw as *mut c_void);
        // 统一按透明底 + 36px 空白带压缩合成单张 PNG，供原图发送、落盘持久化及「截图重译」复用
        let png_result = capture::encode_positioned_regions(&regions, capture::MULTI_REGION_MAX_GAP);
        let (screenshot_png, screenshot_path) = match &png_result {
            Ok(png) => {
                logging::debug(seq, &format!("png_encoded bytes={}", png.len()));
                let saved = match capture::save_screenshot(&data_dir, png, seq, config.keep_screenshots) {
                    Ok(rel) => {
                        if let Some(ref rel_path) = rel {
                            logging::info(seq, &format!("screenshot_saved path={rel_path}"));
                        }
                        rel
                    }
                    Err(e) => {
                        logging::error(seq, "screenshot_save", &e);
                        None
                    }
                };
                (Some(png.clone()), saved)
            }
            Err(e) => {
                logging::error(seq, "png_encode", e);
                (None, None)
            }
        };

        let (source, ocr_error) = if image_mode {
            (String::new(), None)
        } else {
            logging::info(seq, "ocr_started");
            let started = Instant::now();
            let crops: Vec<capture::Crop> = regions.into_iter().map(|r| r.crop).collect();
            match ocr::recognize_regions(&crops) {
                Ok(text) => {
                    logging::info(seq, &format!(
                        "ocr_finished elapsed_ms={} chars={}", started.elapsed().as_millis(), text.chars().count()
                    ));
                    (text, None)
                }
                Err(e) => {
                    logging::error(seq, "ocr", &e);
                    (String::new(), Some(e))
                }
            }
        };
        let source_len = source.chars().count();
        if !source.trim().is_empty() {
            let _ = PostMessageW(main, WM_APP_WORKER_STAGE, WPARAM(1), LPARAM(0));
        }
        let outcome = if !image_mode && source.trim().is_empty() {
            let err = ocr_error.unwrap_or_else(|| "未识别到文字，请重新框选。".to_string());
            JobResult {
                seq,
                dsh_connected: None,
                source,
                translation: String::new(),
                error: Some(if err.starts_with("未识别") {
                    err
                } else {
                    format!("OCR 失败：{err}")
                }),
                used_image: false,
                screenshot_png,
                screenshot_path,
            }
        } else {
            let input = if image_mode {
                match png_result {
                    Ok(png) => screenword::api::Input::Png(png),
                    Err(e) => {
                        post_job_result(main, JobResult {
                            seq,
                            dsh_connected: None,
                            source,
                            translation: String::new(),
                            error: Some(e),
                            used_image: true,
                            screenshot_png,
                            screenshot_path,
                        });
                        return;
                    }
                }
            } else {
                screenword::api::Input::Text(source.clone())
            };
            run_model_lookup(
                main, seq, &config, &dsh, &data_dir, source, source_len, input,
                image_mode, screenshot_png, screenshot_path,
            );
            return;
        };
        post_job_result(main, outcome);
    });
}

unsafe fn retry_with_image(app: &mut App) {
    if !app.can_retry_with_image() {
        return;
    }
    let Some(png) = app.last_screenshot.clone() else {
        return;
    };
    let shot_path = app.last_screenshot_path.clone();
    app.request_id += 1;
    app.request_started = Some(Instant::now());
    app.busy = true;
    app.last_success = None;
    app.last_lookup_used_image = true;
    if !app.settings.0.is_null() {
        refresh_backend_controls(app);
    }
    let seq = app.request_id;
    let config = app.config.clone();
    app.set_result("", "正在用截图重译…");
    app.set_status("正在请求模型…");
    app.show_result(false);
    let dsh = Arc::clone(&app.dsh);
    let data_dir = app.paths.data_dir.clone();
    let main_raw = app.main.0 as isize;
    logging::info(seq, &format!("retry_with_image_started bytes={}", png.len()));
    std::thread::spawn(move || {
        let main = HWND(main_raw as *mut c_void);
        let input = screenword::api::Input::Png(png.clone());
        run_model_lookup(
            main, seq, &config, &dsh, &data_dir, String::new(), 0, input,
            true, Some(png), shot_path,
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn run_model_lookup(
    main: HWND,
    seq: u64,
    config: &Config,
    dsh: &Arc<Mutex<dsh::Connection>>,
    data_dir: &std::path::Path,
    source: String,
    source_len: usize,
    input: screenword::api::Input,
    used_image: bool,
    screenshot_png: Option<Vec<u8>>,
    screenshot_path: Option<String>,
) {
    unsafe {
        let _ = PostMessageW(main, WM_APP_WORKER_STAGE, WPARAM(2), LPARAM(0));
    }
    if config.backend == Backend::Dsh {
        logging::info(seq, &format!("dsh_lookup_started source_chars={source_len}"));
    } else {
        logging::info(
            seq,
            &format!(
                "model_request_started mode={} model={} reasoning={} source_chars={}",
                if used_image { "image" } else { "text" },
                config.model,
                if config.reasoning_effort.is_empty() {
                    "off"
                } else {
                    &config.reasoning_effort
                },
                source_len
            ),
        );
    }
    let api_started = Instant::now();
    let api_result = if config.backend == Backend::Dsh {
        let image = match &input {
            screenword::api::Input::Png(png) => Some(png.as_slice()),
            screenword::api::Input::Text(_) => None,
        };
        let bound = config.dsh_session_id.trim().to_string();
        let bound = (!bound.is_empty()).then_some(bound.as_str());
        dsh.lock().map_err(|_| "DSH 连接无法使用。".to_string()).and_then(|mut client| {
            client.lookup(data_dir, bound, &source, image, Duration::from_secs(config.timeout_secs), seq)
        })
    } else {
        screenword::api::chat(config, &input)
    };
    let dsh_connected = (config.backend == Backend::Dsh).then(|| api_result.is_ok());
    let api_elapsed = api_started.elapsed().as_millis();
    let outcome = match api_result {
        Ok(translation) => {
            logging::info(
                seq,
                &format!(
                    "model_request_finished elapsed_ms={} chars={}",
                    api_elapsed,
                    translation.chars().count()
                ),
            );
            JobResult {
                seq,
                dsh_connected,
                source,
                translation,
                error: None,
                used_image,
                screenshot_png,
                screenshot_path,
            }
        }
        Err(e) => {
            logging::error(seq, "model_request", &e);
            JobResult {
                seq,
                dsh_connected,
                source,
                translation: String::new(),
                error: Some(e),
                used_image,
                screenshot_png,
                screenshot_path,
            }
        }
    };
    post_job_result(main, outcome);
}

struct JobResult {
    seq: u64,
    dsh_connected: Option<bool>,
    source: String,
    translation: String,
    error: Option<String>,
    used_image: bool,
    screenshot_png: Option<Vec<u8>>,
    screenshot_path: Option<String>,
}

fn post_job_result(main: HWND, outcome: JobResult) {
    let ptr = Box::into_raw(Box::new(outcome));
    let ok = unsafe {
        PostMessageW(
            main,
            WM_APP_WORKER_RESULT,
            WPARAM(0),
            LPARAM(ptr as isize),
        )
    };
    if ok.is_err() {
        unsafe {
            drop(Box::from_raw(ptr));
        }
    }
}

unsafe fn exit_app(app: &mut App) {
    if app.exiting {
        return;
    }
    app.exiting = true;
    app.save_window_position();
    app.save_config();
    if app.overlay.0.is_null() {
    } else {
        destroy_overlay(app, false);
    }
    if !app.settings.0.is_null() {
        let _ = DestroyWindow(app.settings);
        app.settings = HWND::default();
    }
    if !app.history.0.is_null() {
        let _ = DestroyWindow(app.history);
        app.history = HWND::default();
    }
    if !app.detail.0.is_null() {
        let _ = DestroyWindow(app.detail);
        app.detail = HWND::default();
    }
    remove_tray(app);
    let _ = UnregisterHotKey(app.main, HOTKEY_ID);
    let _ = DestroyWindow(app.main);
}

fn dsh_idle_status(paths: &Paths, bound: &str) -> String {
    let bound = bound.trim();
    if !bound.is_empty() {
        return "已绑定会话，连接后继续".into();
    }
    match dsh::has_saved_session(&paths.data_dir) {
        Ok(true) => "已保存对话，连接后继续；留空则自动沿用".into(),
        Ok(false) => "未连接；留空则自动新建对话".into(),
        Err(e) => e,
    }
}

unsafe fn selected_backend(controls: &SettingsControls) -> Backend {
    match theme::segmented_selected(controls.backend) {
        1 => Backend::Dsh,
        _ => Backend::OpenAi,
    }
}

unsafe fn refresh_backend_controls(app: &App) {
    let sc = &app.settings_controls;
    let local = selected_backend(sc) == Backend::Dsh;
    for control in [sc.dsh_connect, sc.dsh_new] {
        let _ = EnableWindow(control, local && !app.dsh_busy && !app.busy);
    }
    if local {
        let attached = app.dsh.try_lock().ok()
            .and_then(|connection| connection.attached_session_id().map(str::to_owned));
        let bound = app.config.dsh_session_id.trim();
        let session = attached.or_else(|| {
            if bound.is_empty() {
                dsh::saved_session_id(&app.paths.data_dir).ok().flatten()
            } else {
                Some(bound.to_owned())
            }
        });
        let value = session.as_deref().unwrap_or("尚无会话");
        if get_text(sc.dsh_current) != value {
            set_text(sc.dsh_current, value);
        }
    }
    set_text(sc.dsh_status, &app.dsh_status);
}

unsafe fn place_settings_row(app: &App, control: HWND, y: i32) {
    let mut rect = RECT::default();
    let _ = GetWindowRect(control, &mut rect);
    let mut point = POINT { x: rect.left, y: rect.top };
    let _ = ScreenToClient(app.settings, &mut point);
    let _ = SetWindowPos(control, None, point.x, app.s(y), 0, 0,
        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW);
}

unsafe fn layout_settings(app: &mut App) {
    let local = selected_backend(&app.settings_controls) == Backend::Dsh;
    let dsh_offset = if local { 26 } else { 0 };
    let adv_offset = if app.settings_controls.advanced_open { 84 } else { 0 };
    let offset = dsh_offset + adv_offset;

    let card1_bottom = 268 + offset;
    let card2_top = card1_bottom + 14;
    let card2_bottom = card2_top + 136;
    app.settings_controls.card_rects = [
        RECT { left: app.s(16), top: app.s(14), right: app.s(624), bottom: app.s(card1_bottom) },
        RECT { left: app.s(16), top: app.s(card2_top), right: app.s(624), bottom: app.s(card2_bottom) },
    ];

    let mut bounds = RECT::default();
    let mut client = RECT::default();
    let _ = GetWindowRect(app.settings, &mut bounds);
    let _ = GetClientRect(app.settings, &mut client);
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top - client.bottom + app.s(SETTINGS_CLIENT_HEIGHT + offset);
    let (mut x, mut y) = (bounds.left, bounds.top);
    clamp_window_position(&mut x, &mut y, width, height);
    let _ = SetWindowPos(app.settings, None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW);

    let sc = &app.settings_controls;
    for control in sc.openai_labels.into_iter().chain([sc.base_url, sc.api_key, sc.model]) {
        let _ = ShowWindow(control, if local { SW_HIDE } else { SW_SHOWNA });
    }
    for control in [
        sc.dsh_label, sc.dsh_connect, sc.dsh_new, sc.dsh_session_label, sc.dsh_session,
        sc.dsh_current_label, sc.dsh_current, sc.dsh_status,
    ] {
        let _ = ShowWindow(control, if local { SW_SHOWNA } else { SW_HIDE });
    }
    place_settings_row(app, sc.advanced, 228 + dsh_offset);
    set_text(sc.advanced, if sc.advanced_open { "▾  高级" } else { "▸  高级" });
    for &(control, y, openai_only) in &sc.advanced_rows {
        let visible = sc.advanced_open && (!local || !openai_only);
        let _ = ShowWindow(control, if visible { SW_SHOWNA } else { SW_HIDE });
        if visible {
            place_settings_row(app, control, y + dsh_offset);
        }
    }
    for &(control, y) in &sc.shared_rows {
        place_settings_row(app, control, y + offset);
    }
    refresh_backend_controls(app);
    let _ = RedrawWindow(app.settings, None, None, RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN);
}

unsafe fn connect_dsh(app: &mut App, new: bool) {
    if app.dsh_busy || app.busy || selected_backend(&app.settings_controls) != Backend::Dsh {
        return;
    }
    // 输入框里的会话 ID 立即生效：填完直接点「连接 DSH」不必先保存。
    let typed = get_text(app.settings_controls.dsh_session).trim().to_string();
    if typed.chars().any(char::is_whitespace) {
        message_box(app.settings, "会话 ID 不能包含空格或换行。", MB_ICONWARNING);
        return;
    }
    // 「新建对话」解除绑定，避免刚建的新会话又被旧绑定覆盖。
    if new && !app.config.dsh_session_id.is_empty() {
        let mut cfg = app.config.clone();
        cfg.dsh_session_id.clear();
        if let Err(e) = cfg.save(&app.paths.config_file) {
            logging::error(0, "config_save", &e);
            message_box(app.settings, &format!("保存设置失败：{e}"), MB_ICONERROR);
            return;
        }
        app.config = cfg;
        set_text(app.settings_controls.dsh_session, "");
        app.dsh_status = dsh_idle_status(&app.paths, &app.config.dsh_session_id);
    } else if !new && typed != app.config.dsh_session_id {
        let mut cfg = app.config.clone();
        cfg.dsh_session_id = typed;
        if let Err(e) = cfg.save(&app.paths.config_file) {
            logging::error(0, "config_save", &e);
            message_box(app.settings, &format!("保存设置失败：{e}"), MB_ICONERROR);
            return;
        }
        app.config = cfg;
        if let Ok(mut client) = app.dsh.try_lock() {
            client.disconnect();
        }
        app.dsh_status = dsh_idle_status(&app.paths, &app.config.dsh_session_id);
    }
    app.dsh_busy = true;
    app.dsh_status = if new { "正在新建 DSH 对话…" } else { "正在连接 DSH…" }.into();
    refresh_backend_controls(app);
    let client = Arc::clone(&app.dsh);
    let data_dir = app.paths.data_dir.clone();
    let timeout = Duration::from_secs(app.config.timeout_secs);
    let bound = (!new)
        .then(|| app.config.dsh_session_id.trim().to_string())
        .filter(|id| !id.is_empty());
    let main = app.main.0 as isize;
    std::thread::spawn(move || {
        let result = client.lock().map_err(|_| "DSH 连接无法使用。".to_string())
            .and_then(|mut client| client.connect(&data_dir, new, bound.as_deref(), timeout));
        let ptr = Box::into_raw(Box::new(result));
        if PostMessageW(HWND(main as *mut c_void), WM_APP_DSH_RESULT, WPARAM(0), LPARAM(ptr as isize)).is_err() {
            drop(Box::from_raw(ptr));
        }
    });
}

unsafe fn create_settings_window(app: &mut App) -> Result<(), String> {
    let width = app.s(640);
    let height = app.s(SETTINGS_CLIENT_HEIGHT);
    let exstyle = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED;
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    AdjustWindowRectEx(&mut rc, style, false, exstyle)
        .map_err(|e| format!("计算设置窗口尺寸失败：{e}"))?;
    let ow = rc.right - rc.left;
    let oh = rc.bottom - rc.top;
    let x = (GetSystemMetrics(SM_CXSCREEN) - ow) / 2;
    let y = (GetSystemMetrics(SM_CYSCREEN) - oh) / 2;
    let hwnd = CreateWindowExW(
        exstyle,
        w!("ScreenWordSettings"),
        w!("ScreenWord 设置"),
        style,
        x,
        y,
        ow,
        oh,
        HWND::default(),
        HMENU::default(),
        app.hinstance,
        Some(app as *mut App as *const c_void),
    )
    .map_err(|e| format!("创建设置窗口失败：{e}"))?;
    theme::settings_surface(hwnd, app.config.transparency);
    app.settings = hwnd;
    app.settings_controls = SettingsControls::default();
    create_settings_controls(app)?;
    if app.fixture_out.is_some() {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    } else {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
    Ok(())
}

unsafe fn create_settings_controls(app: &mut App) -> Result<(), String> {
    let parent = app.settings;
    let h = app.hinstance;
    let dpi = app.dpi;
    let s = move |v: i32| scale_px(dpi, v);
    let base = style_with(WS_CHILD, WS_VISIBLE.0);
    let label_style = style_with(base, 0x0200); // SS_CENTERIMAGE for crisp vertical alignment
    let hint_style = style_with(base, 0);
    let edit_style = style_with(base | WS_TABSTOP, 0);
    let button_style = style_with(base, BS_OWNERDRAW as u32 | WS_TABSTOP.0);
    let f = app.fonts.clone_ref();
    let card_bg = theme::SURFACE_CARD;
    let statics = std::cell::RefCell::new(Vec::<HWND>::new());

    let section = |text: &str, x: i32, y: i32| -> Result<HWND, String> {
        let ctrl = create_control(
            parent, w!("STATIC"), text, label_style, WINDOW_EX_STYLE(0), 0,
            s(x), s(y), s(500), s(24), h, f.strong,
        )?;
        theme::set_static_style(ctrl, card_bg, theme::CARD_ACCENT);
        statics.borrow_mut().push(ctrl);
        Ok(ctrl)
    };
    let label = |text: &str, x: i32, y: i32, w: i32, fg: COLORREF| -> Result<HWND, String> {
        let font = if text.is_ascii() { f.latin } else { f.body };
        let ctrl = create_control(
            parent, w!("STATIC"), text, label_style, WINDOW_EX_STYLE(0), 0,
            s(x), s(y), s(w), s(32), h, font,
        )?;
        theme::set_static_style(ctrl, card_bg, fg);
        statics.borrow_mut().push(ctrl);
        Ok(ctrl)
    };
    let hint = |text: &str, x: i32, y: i32, w: i32| -> Result<HWND, String> {
        let ctrl = create_control(
            parent, w!("STATIC"), text, hint_style, WINDOW_EX_STYLE(0), 0,
            s(x), s(y), s(w), s(24), h, f.small,
        )?;
        theme::set_static_style(ctrl, card_bg, theme::MUTED);
        statics.borrow_mut().push(ctrl);
        Ok(ctrl)
    };
    let edit = |text: &str, x: i32, y: i32, w: i32, extra: u32| -> Result<HWND, String> {
        let control = create_control(
            parent, w!("EDIT"), text, style_with(edit_style, extra), WINDOW_EX_STYLE(0),
            0, s(x), s(y), s(w), s(32), h, f.body,
        )?;
        theme::style_edit(control, f.body, card_bg, dpi);
        Ok(control)
    };

    let segmented_style = style_with(base | WS_TABSTOP, 0x0100); // SS_NOTIFY
    let segmented = |choices: &[&str], selected: usize, id, x, y, width| -> Result<HWND, String> {
        let control = create_control(
            parent, w!("STATIC"), "", segmented_style, WINDOW_EX_STYLE(0), id,
            s(x), s(y), s(width), s(32), h, f.body,
        )?;
        theme::style_segmented(control, choices, selected, card_bg, id);
        Ok(control)
    };
    let button = |text, id, x, y, width, height, role: theme::ButtonRole, bg: COLORREF| -> Result<HWND, String> {
        let font = if role == theme::ButtonRole::Primary { f.button } else { f.body };
        let ctrl = create_control(
            parent, w!("BUTTON"), text, button_style, WINDOW_EX_STYLE(0), id,
            s(x), s(y), s(width), s(height), h, font,
        )?;
        theme::style_button(ctrl, role, bg);
        Ok(ctrl)
    };

    // Card 1: 模型与识别
    section("模型与识别", 36, 26)?;
    label("模型后端", 36, 60, 102, theme::FOREGROUND)?;
    let backend = segmented(
        &["OpenAI 兼容", "本地 DSH"], usize::from(app.config.backend == Backend::Dsh),
        ID_SET_BACKEND, 146, 60, 200,
    )?;
    app.settings_controls.backend = backend;
    label("识别方式", 356, 60, 66, theme::FOREGROUND)?;
    app.settings_controls.mode = segmented(
        &["OCR 文本", "原始截图"],
        usize::from(app.config.is_image_mode()),
        0, 426, 60, 178,
    )?;

    let openai_labels = [
        label("Base URL", 36, 102, 102, theme::FOREGROUND)?,
        label("API Key", 36, 144, 102, theme::FOREGROUND)?,
        label("模型", 36, 186, 102, theme::FOREGROUND)?,
    ];
    app.settings_controls.openai_labels = openai_labels;
    app.settings_controls.base_url = edit(&app.config.base_url, 146, 102, 458, ES_AUTOHSCROLL as u32)?;
    app.settings_controls.api_key = edit(&app.config.api_key, 146, 144, 458, (ES_PASSWORD | ES_AUTOHSCROLL) as u32)?;
    app.settings_controls.model = edit(&app.config.model, 146, 186, 458, ES_AUTOHSCROLL as u32)?;
    let effort = match app.config.reasoning_effort.as_str() {
        "" => 0,
        "low" => 1,
        "high" => 3,
        _ => 2,
    };

    app.settings_controls.dsh_label = label("DSH 对话", 36, 102, 102, theme::FOREGROUND)?;
    app.settings_controls.dsh_connect = button("连接 DSH", ID_SET_DSH_CONNECT, 146, 102, 108, 32, theme::ButtonRole::Tonal, card_bg)?;
    app.settings_controls.dsh_new = button("新建对话", ID_SET_DSH_NEW, 264, 102, 100, 32, theme::ButtonRole::Outlined, card_bg)?;
    app.settings_controls.dsh_session_label = label("绑定会话 ID", 36, 144, 102, theme::FOREGROUND)?;
    app.settings_controls.dsh_session = edit(&app.config.dsh_session_id, 146, 144, 458, ES_AUTOHSCROLL as u32)?;
    app.settings_controls.dsh_current_label = label("当前会话", 36, 186, 102, theme::FOREGROUND)?;
    app.settings_controls.dsh_current = edit("", 146, 186, 458, (ES_READONLY | ES_AUTOHSCROLL) as u32)?;
    app.settings_controls.dsh_status = hint("", 146, 224, 458)?;

    app.settings_controls.advanced = button("▸  高级", ID_SET_ADVANCED, 26, 228, 92, 28, theme::ButtonRole::Text, card_bg)?;
    let timeout_label = label("请求超时", 36, 266, 102, theme::FOREGROUND)?;
    let timeout = edit(&app.config.timeout_secs.to_string(), 146, 266, 80, 0)?;
    let seconds = label("秒", 234, 266, 36, theme::MUTED)?;
    let reasoning_label = label("推理强度", 270, 266, 68, theme::FOREGROUND)?;
    let reasoning = segmented(&["关闭", "low", "medium", "high"], effort, 0, 342, 266, 262)?;
    let keep_label = label("保留最近截图", 36, 308, 102, theme::FOREGROUND)?;
    let keep_down = button("−", ID_SET_KEEP_DOWN, 146, 308, 32, 32, theme::ButtonRole::Outlined, card_bg)?;
    let keep_edit = edit(&app.config.keep_screenshots.to_string(), 186, 308, 68, ES_NUMBER as u32)?;
    let keep_up = button("+", ID_SET_KEEP_UP, 262, 308, 32, 32, theme::ButtonRole::Outlined, card_bg)?;
    let keep_unit = label("张", 302, 308, 28, theme::MUTED)?;
    let keep_hint = create_control(
        parent, w!("STATIC"), "0 为仅临时缓存（不落盘）", label_style, WINDOW_EX_STYLE(0), 0,
        s(336), s(308), s(260), s(32), h, f.small,
    )?;
    theme::set_static_style(keep_hint, card_bg, theme::MUTED);
    statics.borrow_mut().push(keep_hint);
    app.settings_controls.reasoning = reasoning;
    app.settings_controls.timeout = timeout;
    app.settings_controls.keep_screenshots = keep_edit;
    app.settings_controls.advanced_rows = vec![
        (timeout_label, 266, false), (timeout, 266, false), (seconds, 266, false),
        (reasoning_label, 266, true), (reasoning, 266, true),
        (keep_label, 308, false), (keep_down, 308, false), (keep_edit, 308, false),
        (keep_up, 308, false), (keep_unit, 308, false), (keep_hint, 308, false),
    ];

    // Card 2: 浮窗 (base card2_top = 282)
    let appearance = section("浮窗", 36, 294)?;
    let slider_label = label("底板透明度", 36, 328, 102, theme::FOREGROUND)?;
    let slider = create_control(
        parent, w!("msctls_trackbar32"), "", base | WS_TABSTOP, WINDOW_EX_STYLE(0), 0,
        s(146), s(328), s(166), s(32), h, f.body,
    )?;
    SendMessageW(slider, TBM_SETRANGEMAX, WPARAM(1), LPARAM(80));
    SendMessageW(slider, TBM_SETPOS, WPARAM(1), LPARAM(app.config.transparency as isize));
    theme::style_slider(slider, card_bg);
    let slider_value = label(&format!("{}%", app.config.transparency), 318, 328, 44, theme::FOREGROUND)?;
    app.settings_controls.transparency = slider;
    app.settings_controls.transparency_label = slider_value;
    let hotkey_label = label("截图热键", 376, 328, 72, theme::FOREGROUND)?;
    let hotkey = edit(&app.config.hotkey, 456, 328, 148, 0)?;
    app.settings_controls.hotkey = hotkey;
    let width_label = label("翻译框最大宽度", 36, 370, 106, theme::FOREGROUND)?;
    let width_down = button("−", ID_SET_WIDTH_DOWN, 146, 370, 32, 32, theme::ButtonRole::Outlined, card_bg)?;
    let max_width = edit(&app.config.result_max_width.to_string(), 186, 370, 82, ES_NUMBER as u32)?;
    let width_up = button("+", ID_SET_WIDTH_UP, 276, 370, 32, 32, theme::ButtonRole::Outlined, card_bg)?;
    let width_unit = label("px", 316, 370, 36, theme::MUTED)?;
    app.settings_controls.result_max_width = max_width;

    // Footer bar (outside cards, parent_bg = theme::BACKGROUND)
    let open_data = button("打开数据目录", ID_SET_OPEN_DATA, 16, 434, 126, 34, theme::ButtonRole::Outlined, theme::BACKGROUND)?;
    app.settings_controls.open_data = open_data;
    let cancel = button("取消", ID_SET_CANCEL, 420, 434, 96, 34, theme::ButtonRole::Outlined, theme::BACKGROUND)?;
    let save = button("保存", ID_SET_SAVE, 526, 434, 98, 34, theme::ButtonRole::Primary, theme::BACKGROUND)?;
    app.settings_controls.save = save;
    app.settings_controls.cancel = cancel;

    app.settings_controls.static_controls = statics.into_inner();
    app.settings_controls.shared_rows = vec![
        (appearance, 294), (slider_label, 328), (slider, 328), (slider_value, 328),
        (hotkey_label, 328), (hotkey, 328), (width_label, 370),
        (width_down, 370), (max_width, 370), (width_up, 370),
        (width_unit, 370), (open_data, 434), (save, 434), (cancel, 434),
    ];
    layout_settings(app);
    Ok(())
}

unsafe fn read_width(control: HWND) -> Option<u16> {
    get_text(control).trim().parse().ok()
        .filter(|width| (config::MIN_RESULT_WIDTH..=config::MAX_RESULT_WIDTH).contains(width))
}

unsafe fn save_settings(app: &mut App) -> bool {
    let sc = &app.settings_controls;
    let base_url = get_text(sc.base_url);
    let api_key = get_text(sc.api_key);
    let model = get_text(sc.model);
    let timeout_text = get_text(sc.timeout);
    let keep_text = get_text(sc.keep_screenshots);
    let hotkey_text = get_text(sc.hotkey);
    let dsh_session = get_text(sc.dsh_session);
    let mode_idx = theme::segmented_selected(sc.mode);
    let reasoning_idx = theme::segmented_selected(sc.reasoning);
    let mut cfg = app.config.clone();
    cfg.backend = selected_backend(sc);
    cfg.transparency = SendMessageW(sc.transparency, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as u8;
    cfg.result_max_width = match read_width(sc.result_max_width) {
        Some(width) => width,
        None => {
            message_box(app.settings, &format!(
                "翻译框最大宽度请输入 {} 到 {} 之间的整数。",
                config::MIN_RESULT_WIDTH, config::MAX_RESULT_WIDTH,
            ), MB_ICONWARNING);
            return false;
        }
    };
    if cfg.backend != app.config.backend && (app.busy || app.dsh_busy) {
        message_box(app.settings, "等待当前查询或连接完成后，再切换模型后端。", MB_ICONWARNING);
        return false;
    }
    cfg.base_url = base_url;
    cfg.api_key = api_key;
    cfg.model = model;
    cfg.capture_mode = if mode_idx == 1 { "image" } else { "ocr" }.into();
    cfg.reasoning_effort = match reasoning_idx {
        0 => String::new(),
        1 => "low".into(),
        3 => "high".into(),
        _ => "medium".into(),
    };
    cfg.dsh_session_id = dsh_session.trim().to_string();
    if cfg.dsh_session_id.chars().any(char::is_whitespace) {
        message_box(app.settings, "会话 ID 不能包含空格或换行。", MB_ICONWARNING);
        return false;
    }
    cfg.timeout_secs = match timeout_text.trim().parse::<u64>() {
        Ok(v) if (5..=600).contains(&v) => v,
        _ => {
            message_box(app.settings, "请求超时必须为 5 到 600 之间的整数。", MB_ICONWARNING);
            return false;
        }
    };
    cfg.keep_screenshots = match keep_text.trim().parse::<u16>() {
        Ok(v) if v <= config::MAX_KEEP_SCREENSHOTS => v,
        _ => {
            message_box(
                app.settings,
                &format!("保留最近截图数量请输入 0 到 {} 之间的整数。", config::MAX_KEEP_SCREENSHOTS),
                MB_ICONWARNING,
            );
            return false;
        }
    };
    if cfg.backend == Backend::OpenAi && cfg.endpoint().is_err() {
        message_box(
            app.settings,
            "Base URL 无效。应以 http:// 或 https:// 开头，例如 http://127.0.0.1:8787/v1。",
            MB_ICONWARNING,
        );
        return false;
    }
    if cfg.backend == Backend::OpenAi && cfg.model.trim().is_empty() {
        message_box(app.settings, "模型名称不能为空。", MB_ICONWARNING);
        return false;
    }
    let new_hotkey = match hotkey::parse(&hotkey_text) {
        Ok(h) => h,
        Err(e) => {
            message_box(app.settings, &format!("热键无效：{e}"), MB_ICONWARNING);
            return false;
        }
    };
    let old_hotkey = app.hotkey.clone();
    if let Err(e) = try_register_hotkey(app, &new_hotkey, false) {
        message_box(
            app.settings,
            &format!(
                "热键 {} 无法注册，可能已被 LunaTranslator 等程序占用。\n{e}\n\n请换一个组合键。",
                new_hotkey.label
            ),
            MB_ICONWARNING,
        );
        if app.hotkey.is_none() {
            app.hotkey = old_hotkey;
        }
        return false;
    }
    cfg.hotkey = new_hotkey.label.clone();
    let switched_to_openai = app.config.backend == Backend::Dsh && cfg.backend == Backend::OpenAi;
    let binding_changed = app.config.dsh_session_id != cfg.dsh_session_id;
    app.hotkey = Some(new_hotkey);
    if let Err(e) = cfg.save(&app.paths.config_file) {
        logging::error(0, "config_save", &e);
        message_box(app.settings, &format!("保存设置失败：{e}"), MB_ICONERROR);
        return false;
    }
    app.config = cfg;
    if app.config.keep_screenshots > 0 {
        let _ = capture::prune_screenshots(&app.paths.data_dir, app.config.keep_screenshots);
    }
    if switched_to_openai || binding_changed {
        if let Ok(mut client) = app.dsh.try_lock() {
            client.disconnect();
        }
        app.dsh_status = dsh_idle_status(&app.paths, &app.config.dsh_session_id);
    }
    update_tray_tip(app);
    logging::info(
        0,
        &format!(
            "settings_saved hotkey={} mode={} model={} reasoning={}",
            app.config.hotkey,
            app.config.capture_mode,
            app.config.model,
            if app.config.reasoning_effort.is_empty() {
                "off"
            } else {
                &app.config.reasoning_effort
            }
        ),
    );
    if !app.settings.0.is_null() {
        let _ = DestroyWindow(app.settings);
        app.settings = HWND::default();
    }
    app.set_status(&format!("设置已保存。{} 框选英文，松开即查。", app.config.hotkey));
    app.show_result(true);
    true
}

unsafe fn create_history_window(app: &mut App) -> Result<(), String> {
    let width = app.s(920);
    let height = app.s(620);
    let exstyle = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    AdjustWindowRectEx(&mut rc, style, false, exstyle)
        .map_err(|e| format!("计算历史窗口尺寸失败：{e}"))?;
    let ow = rc.right - rc.left;
    let oh = rc.bottom - rc.top;
    let x = (GetSystemMetrics(SM_CXSCREEN) - ow) / 2;
    let y = (GetSystemMetrics(SM_CYSCREEN) - oh) / 2;
    let hwnd = CreateWindowExW(
        exstyle,
        w!("ScreenWordHistory"),
        w!("ScreenWord 查词历史"),
        style,
        x,
        y,
        ow,
        oh,
        HWND::default(),
        HMENU::default(),
        app.hinstance,
        Some(app as *mut App as *const c_void),
    )
    .map_err(|e| format!("创建历史窗口失败：{e}"))?;
    theme::title(hwnd);
    app.history = hwnd;
    create_history_controls(app)?;
    refresh_history(app);
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let _ = SetForegroundWindow(hwnd);
    Ok(())
}

unsafe fn create_history_controls(app: &mut App) -> Result<(), String> {
    let parent = app.history;
    let h = app.hinstance;
    let dpi = app.dpi;
    let s = move |v: i32| scale_px(dpi, v);
    let base = style_with(WS_CHILD, WS_VISIBLE.0);
    let f = app.fonts.clone_ref();
    let edit_style = style_with(base | WS_TABSTOP, ES_AUTOHSCROLL as u32);
    let search = create_control(
        parent, w!("EDIT"), "", edit_style,
        WINDOW_EX_STYLE(0), 0, s(22), s(18), s(650), s(32), h, f.body,
    )?;
    theme::style_edit(search, f.body, theme::BACKGROUND, dpi);
    app.history_controls.search = search;
    let button_style = style_with(base, BS_OWNERDRAW as u32 | WS_TABSTOP.0);
    let search_button = create_control(
        parent, w!("BUTTON"), "搜索", button_style, WINDOW_EX_STYLE(0), ID_HIST_SEARCH,
        s(682), s(18), s(88), s(32), h, f.button,
    )?;
    theme::style_button(search_button, theme::ButtonRole::Tonal, theme::BACKGROUND);
    app.history_controls.search_button = search_button;
    let status = create_control(
        parent, w!("STATIC"), "按时间倒序显示。", style_with(base, 0x0200), WINDOW_EX_STYLE(0), 0,
        s(782), s(18), s(120), s(32), h, f.small,
    )?;
    theme::set_static_style(status, theme::BACKGROUND, theme::MUTED);
    app.history_controls.status = status;
    let list_style = style_with(
        base | WS_BORDER | WS_TABSTOP,
        LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS,
    );
    let list = create_control(
        parent, w!("SysListView32"), "", list_style, WINDOW_EX_STYLE(0), 0,
        s(22), s(62), s(876), s(478), h, f.body,
    )?;
    app.history_controls.list = list;
    SendMessageW(list, LVM_SETBKCOLOR, WPARAM(0), LPARAM(theme::SURFACE_CARD.0 as isize));
    SendMessageW(list, LVM_SETTEXTBKCOLOR, WPARAM(0), LPARAM(theme::SURFACE_CARD.0 as isize));
    SendMessageW(list, LVM_SETTEXTCOLOR, WPARAM(0), LPARAM(theme::FOREGROUND.0 as isize));
    let ex = (LVS_EX_FULLROWSELECT | LVS_EX_GRIDLINES) as usize;
    SendMessageW(
        list,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        WPARAM(ex),
        LPARAM(ex as isize),
    );
    let columns: [(&str, i32); 3] = [
        ("查词时间", s(160)),
        ("英文", s(300)),
        ("中文释义", s(400)),
    ];
    for (i, (name, width)) in columns.iter().enumerate() {
        let mut text = util::to_wide(name);
        let mut col = LVCOLUMNW::default();
        col.mask = LVCOLUMNW_MASK(LVCF_TEXT.0 | LVCF_WIDTH.0 | LVCF_SUBITEM.0);
        col.fmt = LVCFMT_LEFT;
        col.cx = *width;
        col.pszText = PWSTR(text.as_mut_ptr());
        col.iSubItem = i as i32;
        SendMessageW(
            list,
            LVM_INSERTCOLUMNW,
            WPARAM(i),
            LPARAM(&mut col as *mut _ as isize),
        );
    }
    theme::style_listview_header(list);
    let open = create_control(
        parent, w!("BUTTON"), "查看", button_style, WINDOW_EX_STYLE(0), ID_HIST_OPEN,
        s(616), s(558), s(88), s(34), h, f.button,
    )?;
    theme::style_button(open, theme::ButtonRole::Tonal, theme::BACKGROUND);
    app.history_controls.open = open;
    let copy = create_control(
        parent, w!("BUTTON"), "复制", button_style, WINDOW_EX_STYLE(0), ID_HIST_COPY,
        s(712), s(558), s(88), s(34), h, f.body,
    )?;
    theme::style_button(copy, theme::ButtonRole::Outlined, theme::BACKGROUND);
    app.history_controls.copy = copy;
    let close = create_control(
        parent, w!("BUTTON"), "关闭", button_style, WINDOW_EX_STYLE(0), ID_HIST_CLOSE,
        s(808), s(558), s(90), s(34), h, f.body,
    )?;
    theme::style_button(close, theme::ButtonRole::Outlined, theme::BACKGROUND);
    app.history_controls.close = close;
    Ok(())
}

unsafe fn refresh_history(app: &mut App) {
    let query = get_text(app.history_controls.search);
    match app.store.list(&query, 500) {
        Ok(entries) => {
            app.history_entries = entries;
            fill_history_list(app);
            let total = app.store.count().unwrap_or(0);
            set_text(
                app.history_controls.status,
                &format!("显示 {} 条 / 共 {} 条", app.history_entries.len(), total),
            );
        }
        Err(e) => set_text(app.history_controls.status, &format!("读取失败：{e}")),
    }
}

unsafe fn fill_history_list(app: &mut App) {
    let list = app.history_controls.list;
    SendMessageW(list, LVM_DELETEALLITEMS, WPARAM(0), LPARAM(0));
    for (idx, entry) in app.history_entries.iter().enumerate() {
        let mut time = util::to_wide(&entry.time_text);
        let mut source = util::to_wide(&util::truncate_chars(&entry.source.replace('\n', " "), 80));
        let mut translation = util::to_wide(&util::truncate_chars(&entry.translation.replace('\n', " "), 100));
        let mut item = LVITEMW::default();
        item.mask = LVIF_TEXT;
        item.iItem = idx as i32;
        item.iSubItem = 0;
        item.pszText = PWSTR(time.as_mut_ptr());
        SendMessageW(
            list,
            LVM_INSERTITEMW,
            WPARAM(0),
            LPARAM(&mut item as *mut _ as isize),
        );
        for (sub, text) in [(1, &mut source), (2, &mut translation)] {
            let mut sub_item = LVITEMW::default();
            sub_item.iSubItem = sub;
            sub_item.pszText = PWSTR(text.as_mut_ptr());
            SendMessageW(
                list,
                LVM_SETITEMTEXTW,
                WPARAM(idx),
                LPARAM(&mut sub_item as *mut _ as isize),
            );
        }
    }
}

unsafe fn selected_history_entry(app: &App) -> Option<Entry> {
    let list = app.history_controls.list;
    let idx = SendMessageW(
        list,
        LVM_GETNEXTITEM,
        WPARAM(usize::MAX),
        LPARAM(LVNI_SELECTED as isize),
    )
    .0;
    if idx < 0 {
        return None;
    }
    app.history_entries.get(idx as usize).cloned()
}

unsafe fn handle_history_command(app: &mut App, id: usize) {
    match id {
        ID_HIST_SEARCH => refresh_history(app),
        ID_HIST_OPEN => {
            if let Some(entry) = selected_history_entry(app) {
                app.open_detail(entry);
            } else {
                set_text(app.history_controls.status, "请先选择一条记录。");
            }
        }
        ID_HIST_COPY => {
            if let Some(entry) = selected_history_entry(app) {
                let text = format!("{}\n{}\n{}", entry.time_text, entry.source, entry.translation);
                match copy_to_clipboard(app.history, &text) {
                    Ok(()) => set_text(app.history_controls.status, "已复制所选记录。"),
                    Err(e) => set_text(app.history_controls.status, &format!("复制失败：{e}")),
                }
            } else {
                set_text(app.history_controls.status, "请先选择一条记录。");
            }
        }
        ID_HIST_CLOSE => {
            let _ = DestroyWindow(app.history);
            app.history = HWND::default();
        }
        _ => {}
    }
}

unsafe fn create_detail_window(app: &mut App, entry: Entry) -> Result<(), String> {
    let width = app.s(690);
    let height = app.s(500);
    let exstyle = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    AdjustWindowRectEx(&mut rc, style, false, exstyle)
        .map_err(|e| format!("计算记录窗口尺寸失败：{e}"))?;
    let ow = rc.right - rc.left;
    let oh = rc.bottom - rc.top;
    let x = (GetSystemMetrics(SM_CXSCREEN) - ow) / 2;
    let y = (GetSystemMetrics(SM_CYSCREEN) - oh) / 2;
    let hwnd = CreateWindowExW(
        exstyle,
        w!("ScreenWordDetail"),
        w!("ScreenWord 查词记录"),
        style,
        x,
        y,
        ow,
        oh,
        HWND::default(),
        HMENU::default(),
        app.hinstance,
        Some(app as *mut App as *const c_void),
    )
    .map_err(|e| format!("创建记录窗口失败：{e}"))?;
    theme::title(hwnd);
    app.detail = hwnd;
    app.detail_entry = Some(entry.clone());
    create_detail_controls(app, &entry)?;
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let _ = SetForegroundWindow(hwnd);
    Ok(())
}

unsafe fn create_detail_controls(app: &mut App, entry: &Entry) -> Result<(), String> {
    let parent = app.detail;
    let h = app.hinstance;
    let dpi = app.dpi;
    let s = move |v: i32| scale_px(dpi, v);
    let f = app.fonts.clone_ref();
    let base = style_with(WS_CHILD, WS_VISIBLE.0);
    let static_s = style_with(base, 0);
    let edit_style = style_with(
        base | WS_BORDER | WS_TABSTOP,
        (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_VSCROLL.0,
    );
    let time = create_control(
        parent, w!("STATIC"), &entry.time_text, static_s, WINDOW_EX_STYLE(0), 0,
        s(22), s(16), s(640), s(24), h, f.small,
    )?;
    theme::set_static_style(time, theme::BACKGROUND, theme::MUTED);
    app.detail_controls.time = time;
    let src_hdr = create_control(
        parent, w!("STATIC"), "英文原文", static_s, WINDOW_EX_STYLE(0), 0,
        s(22), s(50), s(200), s(24), h, f.strong,
    )?;
    theme::set_static_style(src_hdr, theme::BACKGROUND, theme::CARD_ACCENT);
    let dc = CreateCompatibleDC(None);
    let source_font = if theme::covered_glyphs(dc, f.latin, &entry.source).is_some() {
        f.latin
    } else {
        f.body
    };
    let _ = DeleteDC(dc);
    let source = create_control(
        parent, w!("EDIT"), &entry.source, edit_style, WINDOW_EX_STYLE(0), 0,
        s(22), s(76), s(646), s(120), h, source_font,
    )?;
    app.detail_controls.source = source;
    let zh_hdr = create_control(
        parent, w!("STATIC"), "中文释义", static_s, WINDOW_EX_STYLE(0), 0,
        s(22), s(212), s(200), s(24), h, f.strong,
    )?;
    theme::set_static_style(zh_hdr, theme::BACKGROUND, theme::CARD_ACCENT);
    let translation = create_control(
        parent, w!("EDIT"), &entry.translation, edit_style, WINDOW_EX_STYLE(0), 0,
        s(22), s(238), s(646), s(150), h, f.body,
    )?;
    app.detail_controls.translation = translation;
    let button_style = style_with(base, BS_OWNERDRAW as u32 | WS_TABSTOP.0);
    if let Some(rel) = entry.screenshot_path.as_deref() {
        if app.paths.data_dir.join(rel).is_file() {
            let open_shot = create_control(
                parent, w!("BUTTON"), "查看截图", button_style, WINDOW_EX_STYLE(0), ID_DETAIL_OPEN_SHOT,
                s(22), s(418), s(106), s(34), h, f.body,
            )?;
            theme::style_button(open_shot, theme::ButtonRole::Outlined, theme::BACKGROUND);
            app.detail_controls.open_shot = open_shot;
        }
    }
    let copy = create_control(
        parent, w!("BUTTON"), "复制全部", button_style, WINDOW_EX_STYLE(0), ID_DETAIL_COPY,
        s(476), s(418), s(106), s(34), h, f.button,
    )?;
    theme::style_button(copy, theme::ButtonRole::Tonal, theme::BACKGROUND);
    app.detail_controls.copy = copy;
    let close = create_control(
        parent, w!("BUTTON"), "关闭", button_style, WINDOW_EX_STYLE(0), ID_DETAIL_CLOSE,
        s(592), s(418), s(76), s(34), h, f.body,
    )?;
    theme::style_button(close, theme::ButtonRole::Outlined, theme::BACKGROUND);
    app.detail_controls.close = close;
    Ok(())
}

unsafe fn handle_detail_command(app: &mut App, id: usize) {
    match id {
        ID_DETAIL_COPY => {
            if let Some(entry) = &app.detail_entry {
                let text = format!("{}\n{}\n{}", entry.time_text, entry.source, entry.translation);
                match copy_to_clipboard(app.detail, &text) {
                    Ok(()) => {
                        let _ = SetWindowTextW(app.detail, w!("ScreenWord 查词记录（已复制）"));
                    }
                    Err(e) => message_box(app.detail, &format!("复制失败：{e}"), MB_ICONERROR),
                }
            }
        }
        ID_DETAIL_OPEN_SHOT => {
            if let Some(rel) = app.detail_entry.as_ref().and_then(|e| e.screenshot_path.as_deref()) {
                let path = app.paths.data_dir.join(rel);
                if path.is_file() {
                    let _ = std::process::Command::new("explorer.exe").arg(&path).spawn();
                } else {
                    message_box(app.detail, "该截图文件已被清理或不存在。", MB_ICONINFORMATION);
                }
            }
        }
        ID_DETAIL_CLOSE => {
            let _ = DestroyWindow(app.detail);
            app.detail = HWND::default();
        }
        _ => {}
    }
}

unsafe fn open_data_dir(app: &App) {
    let _ = std::process::Command::new("explorer.exe")
        .arg(&app.paths.data_dir)
        .spawn();
}

unsafe fn app_from(hwnd: HWND) -> Option<&'static mut App> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    ptr.as_mut()
}

unsafe fn finish_nccreate(hwnd: HWND, lparam: LPARAM) {
    let cs = &*(lparam.0 as *const CREATESTRUCTW);
    if !cs.lpCreateParams.is_null() {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
    }
}

unsafe extern "system" fn main_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        finish_nccreate(hwnd, lparam);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let Some(app) = app_from(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    match msg {
        WM_NCHITTEST => {
            let mut point = message_point(lparam);
            let _ = ScreenToClient(hwnd, &mut point);
            if !app.config.fixed_position && point.y >= 0 && point.y < app.s(card::HEADER)
                && card::Action::at(point, app.card.rendered_width, app.dpi).is_none()
            {
                LRESULT(HTCAPTION as isize)
            } else {
                LRESULT(HTCLIENT as isize)
            }
        }
        WM_SYSCOMMAND if app.config.fixed_position && (wparam.0 & 0xfff0) == SC_MOVE as usize => LRESULT(0),
        WM_MOUSEMOVE => {
            let point = message_point(lparam);
            let mut tme = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>() as u32,
                dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut tme);
            let next_action = card::Action::at(point, app.card.rendered_width, app.dpi);
            let next_menu = app.card.menu_at(point);
            if app.card.hovered_action != next_action || app.card.hovered_menu != next_menu {
                app.card.hovered_action = next_action;
                app.card.hovered_menu = next_menu;
                let _ = app.render_card(None);
            }
            LRESULT(0)
        }
        0x02A3 => { // WM_MOUSELEAVE
            if app.card.hovered_action.is_some() || app.card.hovered_menu.is_some() {
                app.card.hovered_action = None;
                app.card.hovered_menu = None;
                let _ = app.render_card(None);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let point = message_point(lparam);
            if let Some(item) = app.card.menu_at(point) {
                close_card_menu(app);
                let id = match item {
                    card::MenuItem::CopySource => ID_MAIN_COPY_SOURCE,
                    card::MenuItem::CopyTranslation => ID_MAIN_COPY_TRANSLATION,
                    card::MenuItem::RetryImage => ID_MAIN_RETRY_IMAGE,
                    card::MenuItem::History => ID_MAIN_HISTORY,
                    card::MenuItem::Settings => ID_MAIN_SETTINGS,
                    card::MenuItem::Hide => ID_MAIN_HIDE,
                    card::MenuItem::Exit => ID_MAIN_EXIT,
                };
                handle_main_command(app, id);
                return LRESULT(0);
            }
            match card::Action::at(point, app.card.rendered_width, app.dpi) {
                Some(card::Action::Pin) => app.toggle_fixed_position(),
                Some(card::Action::Copy) => copy_result(app),
                Some(card::Action::More) => toggle_card_menu(app),
                None => {}
            }
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            toggle_card_menu(app);
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == usize::from(VK_ESCAPE.0) => {
            if app.card.menu_open {
                close_card_menu(app);
            } else {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == usize::from(b'C') && GetKeyState(0x11) < 0 => {
            copy_result(app);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = (wparam.0 >> 16) as i16 as i32;
            app.card.scroll_by(-delta * app.s(36) / 120);
            let _ = app.render_card(None);
            LRESULT(0)
        }
        WM_PRINT | WM_PRINTCLIENT => {
            LRESULT(app.render_card(Some(HDC(wparam.0 as _))).is_ok() as isize)
        }
        snapshot::MESSAGE => {
            if !IsWindowVisible(hwnd).as_bool() {
                return LRESULT(0);
            }
            let result = app.card_snapshot().and_then(|png| {
                snapshot::respond(wparam.0 as u32, lparam.0 as usize, &png)
            });
            if let Err(error) = &result {
                logging::error(0, "snapshot", error);
            }
            LRESULT(result.is_ok() as isize)
        }
        WM_HOTKEY => {
            let id = wparam.0 as i32;
            if matches!(id, HOTKEY_ID | MULTI_HOTKEY_ID) {
                let multi = id == MULTI_HOTKEY_ID;
                if multi && !app.overlay.0.is_null() && app.multi_selection {
                    cancel_selection(app, MULTI_HOTKEY);
                    return LRESULT(0);
                }
                if app.overlay.0.is_null() && !app.busy {
                    app.request_id += 1;
                    app.request_started = Some(Instant::now());
                    let label = if multi { MULTI_HOTKEY } else { &app.config.hotkey };
                    logging::info(app.request_id, &format!("hotkey_triggered hotkey={label}"));
                } else {
                    logging::info(app.request_id, "hotkey_ignored busy_or_overlay");
                }
                begin_selection(app, multi);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == FIXTURE_TIMER_ID => {
            let _ = KillTimer(hwnd, FIXTURE_TIMER_ID);
            if let Some(out) = app.fixture_out.clone() {
                let rendered = if app.fixture_window == WindowKind::Settings {
                    capture_window::capture_window_png(app.settings, &out)
                } else {
                    app.card_snapshot().and_then(|png| capture_window::write_png(&out, &png))
                };
                match rendered {
                    Ok(()) => {
                        logging::info(0, &format!("fixture_render_saved {}", out.display()));
                    }
                    Err(e) => {
                        logging::error(0, "fixture_render", &e);
                        app.fixture_error = Some(e);
                    }
                }
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TRAY_RETRY_TIMER_ID => {
            let _ = KillTimer(hwnd, TRAY_RETRY_TIMER_ID);
            register_tray(app, "retry");
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == MENU_ANIM_TIMER_ID => {
            if !app.card.step_menu_animation() {
                let _ = KillTimer(hwnd, MENU_ANIM_TIMER_ID);
            }
            let _ = app.render_card(None);
            LRESULT(0)
        }
        msg if app.taskbar_created != 0 && msg == app.taskbar_created => {
            register_tray(app, "taskbar_created");
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as usize;
            if id != 0 {
                handle_main_command(app, id);
            }
            LRESULT(0)
        }
        WM_APP_TRAY => {
            handle_tray_message(app, lparam);
            LRESULT(0)
        }
        WM_APP_WORKER_RESULT => {
            handle_worker_result(app, lparam);
            LRESULT(0)
        }
        WM_APP_DSH_RESULT => {
            let ptr = lparam.0 as *mut Result<(), String>;
            if ptr.is_null() {
                return LRESULT(0);
            }
            let result = Box::from_raw(ptr);
            app.dsh_busy = false;
            app.dsh_status = match *result {
                Ok(()) => "已连接，继续使用已保存的对话".into(),
                Err(e) => { logging::error(0, "dsh_connect", &e); e }
            };
            if !app.settings.0.is_null() {
                refresh_backend_controls(app);
            }
            LRESULT(0)
        }
        WM_APP_WORKER_STAGE => {
            if wparam.0 == 2 {
                app.set_status("正在请求模型…");
            } else {
                app.set_status("识别完成，正在请求模型…");
            }
            LRESULT(0)
        }
        WM_APP_SHOW => {
            show_main_from_second_instance(app);
            LRESULT(0)
        }
        WM_APP_OPEN_SETTINGS => {
            app.open_settings();
            LRESULT(0)
        }
        WM_CLOSE => {
            app.save_window_position();
            app.hide_result();
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            app.last_selection = None;
            if app.config.fixed_position {
                let _ = app.render_card(None);
            }
            app.save_window_position();
            LRESULT(0)
        }
        WM_DESTROY => {
            remove_tray(app);
            let _ = UnregisterHotKey(hwnd, HOTKEY_ID);
            let _ = UnregisterHotKey(hwnd, MULTI_HOTKEY_ID);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn selection_header(app: &App, hwnd: HWND) -> POINT {
    let monitor = app.selection_monitor;
    let mut origin = POINT { x: monitor.left + (monitor.right - monitor.left) / 2, y: monitor.top };
    let _ = ScreenToClient(hwnd, &mut origin);
    origin
}

unsafe fn translate_button_rect(app: &App, hwnd: HWND) -> Option<RECT> {
    if app.drag_start.is_some() {
        return None;
    }
    let rect = app.translate_button?;
    let mut top = POINT { x: rect.left, y: rect.top };
    let mut bottom = POINT { x: rect.right, y: rect.bottom };
    let _ = ScreenToClient(hwnd, &mut top);
    let _ = ScreenToClient(hwnd, &mut bottom);
    Some(RECT { left: top.x, top: top.y, right: bottom.x, bottom: bottom.y })
}

unsafe fn over_translate_button(app: &App, hwnd: HWND, point: POINT) -> bool {
    translate_button_rect(app, hwnd).is_some_and(|rect| {
        (rect.left..rect.right).contains(&point.x) && (rect.top..rect.bottom).contains(&point.y)
    })
}

unsafe extern "system" fn overlay_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        finish_nccreate(hwnd, lparam);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let Some(app) = app_from(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    match msg {
        WM_HOTKEY => {
            if wparam.0 as i32 == ESC_HOTKEY_ID {
                cancel_selection(app, "Esc");
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            let _ = ScreenToClient(hwnd, &mut point);
            let shape = if over_translate_button(app, hwnd, point) { IDC_ARROW } else { IDC_CROSS };
            if let Ok(cursor) = LoadCursorW(None, shape) {
                SetCursor(cursor);
                LRESULT(1)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_KEYDOWN => {
            if wparam.0 as u32 == VK_ESCAPE.0 as u32 {
                cancel_selection(app, "Esc");
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN | WM_RBUTTONUP => {
            cancel_selection(app, "右键");
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut pt = message_point(lparam);
            if !over_translate_button(app, hwnd, pt) && ClientToScreen(hwnd, &mut pt).as_bool() {
                app.drag_start = Some(pt);
                app.drag_current = Some(pt);
                SetCapture(hwnd);
                let _ = InvalidateRect(hwnd, None, true);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if app.drag_start.is_some() {
                let mut pt = message_point(lparam);
                if ClientToScreen(hwnd, &mut pt).as_bool() {
                    app.drag_current = Some(pt);
                    let _ = InvalidateRect(hwnd, None, true);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if app.drag_start.is_some() {
                let mut pt = message_point(lparam);
                if ClientToScreen(hwnd, &mut pt).as_bool() {
                    app.drag_current = Some(pt);
                }
                app.finishing = true;
                let _ = ReleaseCapture();
                let rect = selection_rect(app);
                if app.multi_selection {
                    if let (Some(rect), Some(released)) = (rect, app.drag_current) {
                        if !app.regions.contains(&rect) {
                            app.regions.push(rect);
                        }
                        app.translate_button = Some(capture::place_translate_button(
                            &app.regions, rect, released, work_area_near(released, app.selection_monitor),
                            SIZE { cx: app.s(104), cy: app.s(30) }, app.s(8),
                        ));
                    }
                    app.drag_start = None;
                    app.drag_current = None;
                    let _ = InvalidateRect(hwnd, None, true);
                } else if let Some(rect) = rect {
                    finish_selection(app, vec![rect]);
                } else {
                    cancel_selection(app, "空选区");
                }
                app.finishing = false;
            } else if !app.regions.is_empty() && over_translate_button(app, hwnd, message_point(lparam)) {
                let regions = std::mem::take(&mut app.regions);
                finish_selection(app, regions);
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if !app.finishing && app.drag_start.is_some() {
                app.drag_start = None;
                app.drag_current = None;
                let _ = InvalidateRect(hwnd, None, true);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let black = GetStockObject(BLACK_BRUSH);
            FillRect(hdc, &rc, HBRUSH(black.0));
            let _ = SetBkMode(hdc, TRANSPARENT);
            let old_font = SelectObject(hdc, HGDIOBJ(app.fonts.overlay.0));
            let _ = SetTextColor(hdc, COLORREF(0x00FFFFFF));
            let origin = selection_header(app, hwnd);
            if app.regions.is_empty() {
                let instruction = if app.multi_selection {
                    "拖动添加选框 · 再按 Alt+Q 或右键取消"
                } else {
                    "拖动框选单词或短语 · 松开识别 · Esc / 右键取消"
                };
                let mut ir = RECT {
                    left: origin.x - app.s(280),
                    top: origin.y + app.s(19),
                    right: origin.x + app.s(280),
                    bottom: origin.y + app.s(55),
                };
                DrawTextW(hdc, &mut util::to_wide(instruction), &mut ir, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
            }
            let active = selection_rect(app);
            let pen = CreatePen(PS_SOLID, app.s(2), COLORREF(0x00F6823B));
            let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
            let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
            for selected in app.regions.iter().copied().chain(active) {
                let mut a = POINT { x: selected.left, y: selected.top };
                let mut b = POINT { x: selected.right, y: selected.bottom };
                let _ = ScreenToClient(hwnd, &mut a);
                let _ = ScreenToClient(hwnd, &mut b);
                let _ = Rectangle(hdc, a.x, a.y, b.x, b.y);
                if !app.multi_selection {
                    let mut dims = util::to_wide(&format!("{} × {}", b.x - a.x, b.y - a.y));
                    let mut dr = RECT {
                        left: a.x,
                        top: (a.y - app.s(28)).max(rc.top + app.s(4)),
                        right: a.x + app.s(180),
                        bottom: (a.y - app.s(4)).max(rc.top + app.s(28)),
                    };
                    let _ = SetTextColor(hdc, COLORREF(0x00F6823B));
                    DrawTextW(
                        hdc,
                        &mut dims,
                        &mut dr,
                        DRAW_TEXT_FORMAT(DT_LEFT.0 | DT_SINGLELINE.0),
                    );
                }
            }
            SelectObject(hdc, old_brush);
            SelectObject(hdc, old_pen);
            let _ = DeleteObject(HGDIOBJ(pen.0));
            if let Some(mut rect) = translate_button_rect(app, hwnd) {
                SelectObject(hdc, HGDIOBJ(app.fonts.body.0));
                let brush = CreateSolidBrush(COLORREF(0x805226));
                FillRect(hdc, &rect, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
                let _ = SetTextColor(hdc, COLORREF(0xffffff));
                let mut label = util::to_wide(&format!("翻译 · {}", app.regions.len()));
                DrawTextW(hdc, &mut label, &mut rect, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
            }
            SelectObject(hdc, old_font);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => {
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn settings_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        finish_nccreate(hwnd, lparam);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let Some(app) = app_from(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    if msg == WM_ERASEBKGND {
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        theme::paint_surface_with_cards(HDC(wparam.0 as _), rect, &app.settings_controls.card_rects, app.dpi);
        return LRESULT(1);
    }
    if let Some(result) = theme::message(hwnd, msg, wparam, lparam) {
        return result;
    }
    match msg {
        WM_HSCROLL if lparam.0 == app.settings_controls.transparency.0 as isize => {
            let value = SendMessageW(app.settings_controls.transparency, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as u8;
            set_text(app.settings_controls.transparency_label, &format!("{value}%"));
            app.preview_transparency(value);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as usize;
            match id {
                ID_SET_BACKEND if (wparam.0 >> 16) == theme::SEG_SELCHANGE => layout_settings(app),
                ID_SET_DSH_CONNECT => connect_dsh(app, false),
                ID_SET_DSH_NEW => connect_dsh(app, true),
                ID_SET_WIDTH_DOWN | ID_SET_WIDTH_UP => {
                    let control = app.settings_controls.result_max_width;
                    let value = read_width(control).unwrap_or(app.config.result_max_width);
                    let width = if id == ID_SET_WIDTH_UP {
                        (value + WIDTH_STEP).min(config::MAX_RESULT_WIDTH)
                    } else {
                        value.saturating_sub(WIDTH_STEP).max(config::MIN_RESULT_WIDTH)
                    };
                    set_text(control, &width.to_string());
                }
                ID_SET_KEEP_DOWN | ID_SET_KEEP_UP => {
                    let control = app.settings_controls.keep_screenshots;
                    let value = get_text(control)
                        .trim()
                        .parse::<u16>()
                        .ok()
                        .filter(|&v| v <= config::MAX_KEEP_SCREENSHOTS)
                        .unwrap_or(app.config.keep_screenshots);
                    let next = if id == ID_SET_KEEP_UP {
                        (value + KEEP_STEP).min(config::MAX_KEEP_SCREENSHOTS)
                    } else {
                        value.saturating_sub(KEEP_STEP)
                    };
                    set_text(control, &next.to_string());
                }
                _ if (wparam.0 >> 16) == EN_CHANGE as usize
                    && lparam.0 == app.settings_controls.result_max_width.0 as isize => {
                    if let Some(width) = read_width(app.settings_controls.result_max_width) {
                        app.preview_width(width);
                    }
                }
                ID_SET_SAVE => {
                    save_settings(app);
                }
                ID_SET_CANCEL => {
                    let _ = DestroyWindow(hwnd);
                    app.settings = HWND::default();
                }
                ID_SET_OPEN_DATA => open_data_dir(app),
                ID_SET_ADVANCED => {
                    app.settings_controls.advanced_open = !app.settings_controls.advanced_open;
                    layout_settings(app);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            app.settings = HWND::default();
            LRESULT(0)
        }
        WM_DESTROY => {
            if app.settings == hwnd {
                theme::clear_static_styles_for_children(&app.settings_controls.static_controls);
                app.settings_controls.static_controls.clear();
                app.settings = HWND::default();
                if !app.exiting {
                    app.finish_width_preview();
                    app.preview_transparency(app.config.transparency);
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn history_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        finish_nccreate(hwnd, lparam);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let Some(app) = app_from(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    if let Some(result) = theme::message(hwnd, msg, wparam, lparam) {
        return result;
    }
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as usize;
            if id != 0 {
                handle_history_command(app, id);
            }
            LRESULT(0)
        }
        WM_NOTIFY => {
            let hdr = &*(lparam.0 as *const NMHDR);
            if hdr.hwndFrom == app.history_controls.list && hdr.code == NM_DBLCLK {
                if let Some(entry) = selected_history_entry(app) {
                    app.open_detail(entry);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            app.history = HWND::default();
            LRESULT(0)
        }
        WM_DESTROY => {
            if app.history == hwnd {
                app.history = HWND::default();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn detail_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        finish_nccreate(hwnd, lparam);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let Some(app) = app_from(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    if let Some(result) = theme::message(hwnd, msg, wparam, lparam) {
        return result;
    }
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as usize;
            if id != 0 {
                handle_detail_command(app, id);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            app.detail = HWND::default();
            LRESULT(0)
        }
        WM_DESTROY => {
            if app.detail == hwnd {
                app.detail = HWND::default();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// Keep Windows' standard edit control handling for double-click word selection,
// context menus and Ctrl+C. All custom behavior above is only for our windows.


