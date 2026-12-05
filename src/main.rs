#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod card;
mod dialog;
mod menu;

use screenword::capture::{self, Capture};
use screenword::capture_window;
use screenword::cli::{self, Command, WindowKind};
use screenword::config::{self, Backend, Config, Paths, DEFAULT_HOTKEY};
use screenword::db::{Entry, Store};
use screenword::diagnostics;
use screenword::dsh;
use screenword::fixture::Fixture;
use screenword::glass::{self, AppearanceSetting, Quality, Tier};
use screenword::hotkey::{self, Hotkey};
use screenword::logging::{self, Level};
use screenword::ocr;
use screenword::tray;
use screenword::util;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
    WPARAM, ERROR_HOTKEY_ALREADY_REGISTERED,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, CreateFontW, CreatePen, DeleteDC, DeleteObject, DrawTextW,
    EndPaint, FillRect,
    GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    GetStockObject, InvalidateRect, Rectangle, ScreenToClient,
    SelectObject, SetBkMode, SetTextColor, UpdateWindow, BLACK_BRUSH, COLOR_WINDOW,
    DT_CALCRECT, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK,
    DRAW_TEXT_FORMAT, HBRUSH, HDC, HFONT, HGDIOBJ,
    NULL_BRUSH, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, RegisterHotKey, ReleaseCapture, SetCapture, SetFocus,
    UnregisterHotKey,
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, VK_ESCAPE,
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

const ID_MAIN_HISTORY: usize = 1001;
const ID_MAIN_SETTINGS: usize = 1002;
const ID_MAIN_COPY: usize = 1003;
const ID_MAIN_EXIT: usize = 1004;
const ID_MAIN_COPY_SOURCE: usize = 1005;
const ID_MAIN_COPY_TRANSLATION: usize = 1006;
const ID_MAIN_HIDE: usize = 1007;

// 设置面板：分段控件、滑块、按钮的 id 同时也是它们发出的通知 id。
const ID_SET_SAVE: usize = 1101;
const ID_SET_CANCEL: usize = 1102;
const ID_SET_OPEN_DATA: usize = 1103;
const ID_SET_BACKEND: usize = 1104;
const ID_SET_DSH_CONNECT: usize = 1105;
const ID_SET_DSH_NEW: usize = 1106;
const ID_SET_MODE: usize = 1107;
const ID_SET_REASONING: usize = 1108;
const ID_SET_APPEARANCE: usize = 1109;
const ID_SET_QUALITY: usize = 1110;
const ID_SET_TRANSPARENCY: usize = 1111;
// 设置面板：输入框与纯文字项（只用来取句柄、改文字、切换可见性）。
const ID_SET_BASE_URL: usize = 1120;
const ID_SET_API_KEY: usize = 1121;
const ID_SET_MODEL: usize = 1122;
const ID_SET_HOTKEY: usize = 1123;
const ID_SET_TIMEOUT: usize = 1124;
const ID_SET_DATA_PATH: usize = 1125;
const ID_SET_DSH_STATUS: usize = 1126;
const ID_SET_TRANSPARENCY_LABEL: usize = 1127;
const ID_SET_TIER_HINT: usize = 1128;
const ID_SET_SEC_MODEL: usize = 1130;
const ID_SET_LBL_BACKEND: usize = 1131;
const ID_SET_LBL_MODE: usize = 1132;
const ID_SET_LBL_BASE_URL: usize = 1133;
const ID_SET_LBL_API_KEY: usize = 1134;
const ID_SET_LBL_MODEL: usize = 1135;
const ID_SET_LBL_REASONING: usize = 1136;
const ID_SET_LBL_DSH: usize = 1137;
const ID_SET_SEC_LOOK: usize = 1140;
const ID_SET_LBL_TRANSPARENCY: usize = 1141;
const ID_SET_LBL_APPEARANCE: usize = 1142;
const ID_SET_LBL_QUALITY: usize = 1143;
const ID_SET_LBL_HOTKEY: usize = 1144;
const ID_SET_LBL_TIMEOUT: usize = 1145;
const ID_SET_LBL_SECONDS: usize = 1146;
const ID_SET_SEC_DATA: usize = 1150;
const ID_SET_LBL_DATA: usize = 1151;

const ID_HIST_SEARCH: usize = 1201;
const ID_HIST_OPEN: usize = 1202;
const ID_HIST_COPY: usize = 1203;
const ID_HIST_CLOSE: usize = 1204;
const ID_HIST_LIST: usize = 1205;
const ID_HIST_SEARCH_FIELD: usize = 1206;
const ID_HIST_STATUS: usize = 1207;

const ID_DETAIL_COPY: usize = 1301;
const ID_DETAIL_CLOSE: usize = 1302;
const ID_DETAIL_SOURCE: usize = 1303;
const ID_DETAIL_TRANSLATION: usize = 1304;
const ID_DETAIL_TIME: usize = 1305;
const ID_DETAIL_SEC_SOURCE: usize = 1306;
const ID_DETAIL_SEC_TRANSLATION: usize = 1307;

// 玻璃提示弹窗。
const ID_MSG_TEXT: usize = 1501;
const ID_MSG_OK: usize = 1502;

const ID_TRAY_SHOW: usize = 1401;
const ID_TRAY_HISTORY: usize = 1402;
const ID_TRAY_SETTINGS: usize = 1403;
const ID_TRAY_EXIT: usize = 1404;

const FIXTURE_TIMER_ID: usize = 1;
const TRAY_RETRY_TIMER_ID: usize = 2;
const GLASS_TIMER_ID: usize = 3;
const TRAY_UNAVAILABLE: &str = "托盘图标暂不可用，可从浮窗底部退出。";

// 面板尺寸（DIP）。
const SETTINGS_WIDTH: i32 = 700;
/// OpenAI 布局的高度；DSH 布局少一行。
const SETTINGS_HEIGHT: i32 = 520;
const HISTORY_WIDTH: i32 = 900;
const HISTORY_HEIGHT: i32 = 558;
const DETAIL_WIDTH: i32 = 700;
const DETAIL_HEIGHT: i32 = 524;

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
    /// 输入框里的文字：中文用微软雅黑，稍加粗，16px 下更清楚。
    field: HFONT,
    overlay: HFONT,
    card_source: HFONT,
    card_translation: HFONT,
}

impl Fonts {
    unsafe fn new(dpi: u32) -> Self {
        let scale = |px: i32| -((px as f64 * dpi as f64 / 96.0).round() as i32).max(9);
        let make = |height: i32, weight: i32, face: PCWSTR| -> HFONT {
            CreateFontW(
                height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                1,
                0,
                0,
                4,
                0,
                face,
            )
        };
        Self {
            small: make(scale(14), 400, w!("Segoe UI")),
            body: make(scale(16), 400, w!("Segoe UI")),
            strong: make(scale(17), 600, w!("Segoe UI")),
            field: make(scale(16), 500, w!("Microsoft YaHei UI")),
            overlay: make(scale(21), 700, w!("Microsoft YaHei UI")),
            card_source: make(scale(16), 400, w!("Segoe UI")),
            card_translation: make(scale(17), 500, w!("Microsoft YaHei UI")),
        }
    }

    unsafe fn destroy(&self) {
        for f in [self.small, self.body, self.strong, self.field, self.overlay, self.card_source, self.card_translation] {
            let _ = DeleteObject(HGDIOBJ(f.0));
        }
    }
}

struct App {
    hinstance: HINSTANCE,
    icon: HICON,
    dpi: u32,
    config: Config,
    paths: Paths,
    store: Store,
    log_path: PathBuf,
    fonts: Fonts,
    main: HWND,
    settings: HWND,
    history: HWND,
    detail: HWND,
    overlay: HWND,
    card: card::Card,
    menu: menu::Menu,
    profile: glass::Profile,
    last_selection: Option<RECT>,
    settings_dialog: Option<dialog::Dialog>,
    history_dialog: Option<dialog::Dialog>,
    detail_dialog: Option<dialog::Dialog>,
    /// 玻璃提示弹窗（替代系统消息框）及其所属窗口。
    message: HWND,
    message_dialog: Option<dialog::Dialog>,
    message_owner: HWND,
    /// 设置面板关闭时是否已经保存（没保存就按配置还原外观预览）。
    settings_saved: bool,
    /// 是否正处于系统移动/缩放循环中（拖动浮窗时为 true）。
    moving: bool,
    /// 样例渲染模式下的历史数据（不读写真实数据库）。
    fixture_history: Option<Vec<Entry>>,
    hotkey: Option<Hotkey>,
    taskbar_created: u32,
    tray_added: bool,
    capture: Option<Capture>,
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

    /// 当前浮窗里是否有一条成功的翻译结果（查询开始时清空，出结果时写入）。
    fn has_current_translation(&self) -> bool {
        self.last_success.is_some()
    }

    fn look(&self) -> card::Look {
        card::Look {
            appearance: self.profile.appearance,
            tier: self.profile.tier(),
            low_gamut: self.profile.low_gamut(),
        }
    }

    fn dialog_fonts(&self) -> [HFONT; 4] {
        [self.fonts.small, self.fonts.body, self.fonts.strong, self.fonts.field]
    }

    /// 外观变化后，让浮窗和已打开的对话框都用上新的外观。
    unsafe fn apply_look(&mut self) {
        let look = self.look();
        self.menu.set_look(look, self.card.transparency);
        self.card.set_look(look);
        self.card.invalidate();
        let _ = self.render_card(None);
        for dialog in [
            self.settings_dialog.as_mut(),
            self.history_dialog.as_mut(),
            self.detail_dialog.as_mut(),
        ] {
            if let Some(dialog) = dialog {
                dialog.set_look(look);
            }
        }
        if let Some(dialog) = self.message_dialog.as_mut() {
            dialog.set_look(look);
        }
        if self.menu.is_open() {
            self.menu.refresh();
        }
    }

    /// 按配置重建外观档位（设置保存或取消后调用）。
    unsafe fn reload_profile(&mut self) {
        self.profile = glass::Profile::new(
            Quality::parse(&self.config.glass_quality),
            AppearanceSetting::parse(&self.config.appearance),
        );
        self.card.transparency = self.config.transparency;
        self.apply_look();
    }

    unsafe fn sync_looks(&mut self) {
        if self.profile.sync_system_appearance() {
            self.apply_look();
        }
    }

    unsafe fn render_card(&mut self, target: Option<HDC>) -> windows::core::Result<()> {
        let fonts = [self.fonts.small, self.fonts.card_source, self.fonts.card_translation];
        self.card.set_look(self.look());
        self.card.set_frozen(self.moving);
        self.card.render(self.main, target, self.dpi, fonts)?;
        if target.is_none() && IsWindowVisible(self.main).as_bool() {
            let mut rect = RECT::default();
            GetWindowRect(self.main, &mut rect)?;
            let POINT { x, y } = self.card_position(rect);
            if (x, y) != (rect.left, rect.top) {
                SetWindowPos(self.main, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER)?;
                // 位置变了，背景要按新位置重新抓取。
                self.card.render(self.main, None, self.dpi, fonts)?;
            }
        }
        Ok(())
    }

    unsafe fn card_position(&self, rect: RECT) -> POINT {
        let m = self.card.margin;
        let panel = RECT {
            left: rect.left + m,
            top: rect.top + m,
            right: rect.right - m,
            bottom: rect.bottom - m,
        };
        if let Some(selection) = self.last_selection {
            let monitor = MonitorFromRect(&selection, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                let at = card::avoid(selection, panel, info.rcWork, self.s(14));
                return POINT { x: at.x - m, y: at.y - m };
            }
        }
        let (mut x, mut y) = (panel.left, panel.top);
        clamp_window_position(&mut x, &mut y, panel.right - panel.left, panel.bottom - panel.top);
        POINT { x: x - m, y: y - m }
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
    }

    unsafe fn show_result(&self, activate: bool) {
        if self.main.0.is_null() {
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
        let _ = SetTimer(self.main, GLASS_TIMER_ID, 400, None);
        let _ = ShowWindow(self.main, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
        if activate {
            let _ = SetForegroundWindow(self.main);
        }
    }

    unsafe fn hide_result(&mut self) {
        self.menu.close();
        let _ = KillTimer(self.main, GLASS_TIMER_ID);
        let _ = ShowWindow(self.main, SW_HIDE);
    }

    /// 玻璃提示弹窗：替代系统消息框。打开时禁用所属窗口，关闭时恢复。
    unsafe fn show_message(&mut self, owner: HWND, text: &str) {
        close_message(self);
        match create_message_window(self, text) {
            Ok(()) => {
                self.message_owner = owner;
                if !owner.0.is_null() {
                    let _ = EnableWindow(owner, false);
                }
                if let Some(dlg) = self.message_dialog.as_mut() {
                    dlg.show(true);
                }
            }
            Err(e) => {
                logging::error(0, "message_dialog", &e);
                // 退路：玻璃弹窗建不起来时仍然用系统消息框，保证提示能被看到。
                message_box(owner, text, MB_ICONWARNING);
            }
        }
    }

    unsafe fn save_window_position(&mut self) {
        if self.main.0.is_null() || self.exiting {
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

    unsafe fn open_settings(&mut self) {
        if !self.settings.0.is_null() {
            if let Some(dialog) = self.settings_dialog.as_mut() {
                dialog.show(true);
            }
            return;
        }
        if let Err(e) = create_settings_window(self) {
            self.show_message(self.main, &format!("无法打开设置：{e}"));
        }
    }

    unsafe fn open_history(&mut self) {
        if !self.history.0.is_null() {
            refresh_history(self);
            if let Some(dialog) = self.history_dialog.as_mut() {
                dialog.show(true);
            }
            return;
        }
        if let Err(e) = create_history_window(self) {
            self.show_message(self.main, &format!("无法打开历史：{e}"));
        }
    }

    unsafe fn open_detail(&mut self, entry: Entry) {
        if !self.detail.0.is_null() {
            let _ = DestroyWindow(self.detail);
            self.detail = HWND::default();
        }
        if let Err(e) = create_detail_window(self, entry) {
            self.show_message(self.main, &format!("无法打开记录：{e}"));
        }
    }
}

unsafe fn get_text(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd).max(0) as usize;
    let mut buf = vec![0u16; len + 1];
    let n = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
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

fn run_app(mode: AppMode, log_level: Level) -> Result<(), String> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).ok();

        let is_normal = matches!(mode, AppMode::Normal { .. });
        let background = matches!(mode, AppMode::Normal { background: true });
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
                GetDpiForSystem(),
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
        let dpi = GetDpiForSystem().max(96);
        let fonts = Fonts::new(dpi);
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();

        register_class(
            w!("ScreenWordMain"),
            Some(main_wndproc),
            icon,
            cursor,
            HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
            WNDCLASS_STYLES(0),
            hinstance,
        )?;
        register_class(
            w!("ScreenWordOverlay"),
            Some(overlay_wndproc),
            icon,
            LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            HBRUSH(GetStockObject(BLACK_BRUSH).0),
            WNDCLASS_STYLES(0),
            hinstance,
        )?;
        // 三个对话框要接收双击（历史列表双击打开详情），必须带 CS_DBLCLKS。
        register_class(
            w!("ScreenWordSettings"),
            Some(settings_wndproc),
            icon,
            cursor,
            HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
            CS_DBLCLKS,
            hinstance,
        )?;
        register_class(
            w!("ScreenWordHistory"),
            Some(history_wndproc),
            icon,
            cursor,
            HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
            CS_DBLCLKS,
            hinstance,
        )?;
        register_class(
            w!("ScreenWordMenu"),
            Some(menu_wndproc),
            icon,
            cursor,
            HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
            WNDCLASS_STYLES(0),
            hinstance,
        )?;
        register_class(
            w!("ScreenWordMessage"),
            Some(message_wndproc),
            icon,
            cursor,
            HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
            WNDCLASS_STYLES(0),
            hinstance,
        )?;
        register_class(
            w!("ScreenWordDetail"),
            Some(detail_wndproc),
            icon,
            cursor,
            HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
            CS_DBLCLKS,
            hinstance,
        )?;

        let (fixture_out, fixture_window, initial_fixture) = match mode {
            AppMode::Normal { .. } => (None, WindowKind::Result, None),
            AppMode::Fixture { fixture, window, out } => (Some(out), window, Some(fixture)),
        };
        let dsh_status = dsh_idle_status(&paths);

        let transparency = config.transparency;
        let profile = glass::Profile::new(
            Quality::parse(&config.glass_quality),
            AppearanceSetting::parse(&config.appearance),
        );
        logging::info(0, &format!("display {}", profile.display.describe()));
        let fixture_history = initial_fixture.as_ref().map(|fixture| {
            fixture
                .history
                .iter()
                .enumerate()
                .map(|(index, row)| Entry {
                    id: index as i64,
                    source: row.source.clone(),
                    translation: row.translation.clone(),
                    created_at: 0,
                    time_text: row.time_text.clone(),
                })
                .collect::<Vec<_>>()
        });
        let app = Box::new(App {
            hinstance,
            icon,
            dpi,
            config,
            paths,
            store,
            log_path,
            menu: menu::Menu::new(
                hinstance,
                dpi,
                fonts.body,
                card::Look {
                    appearance: profile.appearance,
                    tier: profile.tier(),
                    low_gamut: profile.low_gamut(),
                },
                transparency,
            ),
            fonts,
            main: HWND::default(),
            settings: HWND::default(),
            history: HWND::default(),
            detail: HWND::default(),
            overlay: HWND::default(),
            card: card::Card::default(),
            profile,
            last_selection: None,
            settings_dialog: None,
            history_dialog: None,
            detail_dialog: None,
            message: HWND::default(),
            message_dialog: None,
            message_owner: HWND::default(),
            settings_saved: false,
            moving: false,
            fixture_history,
            hotkey: None,
            taskbar_created: if is_normal {
                RegisterWindowMessageW(w!("TaskbarCreated"))
            } else {
                0
            },
            tray_added: false,
            capture: None,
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
            (*app_ptr).set_status(&fixture.status);
            (*app_ptr).set_result(&fixture.source, fixture.display_translation());
            match fixture_window {
                WindowKind::Settings => create_settings_window(&mut *app_ptr)?,
                WindowKind::History => create_history_window(&mut *app_ptr)?,
                WindowKind::Detail => {
                    let entry = fixture.detail.map(|row| Entry {
                        id: 0,
                        source: row.source,
                        translation: row.translation,
                        created_at: 0,
                        time_text: row.time_text,
                    });
                    let entry = match entry {
                        Some(entry) => entry,
                        None => (*app_ptr)
                            .fixture_history
                            .as_ref()
                            .and_then(|rows| rows.first().cloned())
                            .ok_or_else(|| {
                                "样例缺少 detail 或 history 字段，无法渲染记录窗口。".to_string()
                            })?,
                    };
                    create_detail_window(&mut *app_ptr, entry)?;
                }
                WindowKind::Result => (*app_ptr).show_result(false),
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
                    app.show_message(main, &warning);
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
        if fixture_mode {
            for hwnd in [app.settings, app.history, app.detail, app.main] {
                if !hwnd.0.is_null() {
                    let _ = DestroyWindow(hwnd);
                }
            }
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
    style: WNDCLASS_STYLES,
    hinstance: HINSTANCE,
) -> Result<(), String> {
    let wc = WNDCLASSW {
        style,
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
    let width = app.s(card::WIDTH);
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
    clamp_window_position(&mut x, &mut y, outer_w, outer_h);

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
        Ok(h) => h,
        Err(_) => match hotkey::parse(DEFAULT_HOTKEY) {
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
                app.show_message(
                    app.main,
                    &format!(
                        "全局热键 {} 注册失败，可能被 LunaTranslator 或其他程序占用。\n\n{e}\n\n请在设置中换一个组合键。",
                        spec.label
                    ),
                );
            }
            app.open_settings();
        }
    }
}

unsafe fn try_register_hotkey(app: &mut App, spec: &Hotkey, startup: bool) -> Result<(), String> {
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

unsafe fn close_message(app: &mut App) {
    if !app.message.0.is_null() {
        let _ = DestroyWindow(app.message);
    }
}

/// 量出文字换行后的高度（DIP），按内容撑开面板。
unsafe fn create_message_window(app: &mut App, text: &str) -> Result<(), String> {
    use dialog::{Item, Role};
    const WIDTH: i32 = 440;
    const PAD: i32 = 24;
    let dc = CreateCompatibleDC(None);
    if dc.is_invalid() {
        return Err("无法创建测量用的设备上下文。".into());
    }
    let old = SelectObject(dc, HGDIOBJ(app.fonts.body.0));
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let mut rc = RECT { left: 0, top: 0, right: app.s(WIDTH - 2 * PAD), bottom: 0 };
    DrawTextW(dc, &mut units, &mut rc, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
    SelectObject(dc, HGDIOBJ(old.0));
    let _ = DeleteDC(dc);
    let text_h = ((rc.bottom - rc.top).max(1) as f64 * 96.0 / app.dpi as f64).ceil() as i32;
    let text_top = dialog::TITLE_HEIGHT + 14;
    let button_top = text_top + text_h + 22;
    let height = button_top + 36 + 20;

    let mut dlg = dialog::Dialog::new(
        app.hinstance,
        app.dpi,
        app.dialog_fonts(),
        app.look(),
        app.config.transparency,
    );
    dlg.create(
        w!("ScreenWordMessage"),
        "ScreenWord 截图查词",
        WIDTH,
        height,
        app as *mut App as *const c_void,
    )?;
    app.message = dlg.hwnd;

    let mut paragraph = Item::text(ID_MSG_TEXT, text, Role::Paragraph);
    paragraph.rect = RECT {
        left: PAD,
        top: text_top,
        right: WIDTH - PAD,
        bottom: text_top + text_h,
    };
    dlg.push(paragraph);
    let mut ok = Item::button(ID_MSG_OK, "确定", ID_MSG_OK, true);
    ok.rect = RECT {
        left: WIDTH - PAD - 96,
        top: button_top,
        right: WIDTH - PAD,
        bottom: button_top + 36,
    };
    dlg.push(ok);
    // 默认焦点放在“确定”上，回车直接关掉。
    dlg.focus = Some(ID_MSG_OK);
    app.message_dialog = Some(dlg);
    Ok(())
}

unsafe fn handle_message_command(app: &mut App, wparam: WPARAM) {
    let id = wparam.0 & 0xffff;
    let code = wparam.0 >> 16;
    if (code == dialog::NOTIFY_CLICK && id == ID_MSG_OK) || code == dialog::NOTIFY_ENTER {
        close_message(app);
    }
}

unsafe extern "system" fn message_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        finish_nccreate(hwnd, lparam);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let Some(app) = app_from(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    if let Some(dlg) = app.message_dialog.as_mut() {
        if let Some(result) = dlg.dispatch(hwnd, msg, wparam, lparam) {
            return result;
        }
    }
    match msg {
        WM_COMMAND => {
            handle_message_command(app, wparam);
            LRESULT(0)
        }
        WM_CLOSE => {
            close_message(app);
            LRESULT(0)
        }
        WM_DESTROY => {
            if app.message == hwnd {
                app.message = HWND::default();
                app.message_dialog = None;
                let owner = app.message_owner;
                app.message_owner = HWND::default();
                if !owner.0.is_null() {
                    let _ = EnableWindow(owner, true);
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 打开卡片「⋯」菜单：玻璃浮层，排在卡片外侧，不遮挡卡片。
unsafe fn show_card_menu(app: &mut App) {
    if app.menu.is_open() {
        app.menu.close();
        return;
    }
    let mut rc = RECT::default();
    if GetWindowRect(app.main, &mut rc).is_err() {
        return;
    }
    let m = app.card.margin;
    let card = RECT {
        left: rc.left + m,
        top: rc.top + m,
        right: rc.right - m,
        bottom: rc.bottom - m,
    };
    let items = vec![
        menu::MenuItem { id: ID_MAIN_COPY_SOURCE, label: "复制原文", separator: false },
        menu::MenuItem { id: ID_MAIN_COPY_TRANSLATION, label: "复制释义", separator: false },
        menu::MenuItem { id: ID_MAIN_HISTORY, label: "历史记录", separator: true },
        menu::MenuItem { id: ID_MAIN_SETTINGS, label: "设置", separator: false },
        menu::MenuItem { id: ID_MAIN_HIDE, label: "隐藏", separator: true },
        menu::MenuItem { id: ID_MAIN_EXIT, label: "退出", separator: false },
    ];
    app.menu.owner = app.main;
    app.menu.set_look(app.look(), app.card.transparency);
    let param = app as *mut App as *const c_void;
    if let Err(e) = app.menu.open(param, card, items) {
        logging::error(0, "card_menu", &e);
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
    app.moving = false;
    app.show_result(true);
    let _ = SetForegroundWindow(app.main);
}

unsafe fn handle_main_command(app: &mut App, id: usize) {
    match id {
        ID_MAIN_HISTORY => app.open_history(),
        ID_MAIN_SETTINGS => app.open_settings(),
        ID_MAIN_COPY => copy_result(app),
        ID_MAIN_HIDE => app.hide_result(),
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
        let text = format!("{}\n{}", app.card.source, app.card.translation);
        match copy_to_clipboard(app.main, &text) {
            Ok(()) => app.set_status("已复制原文和释义。"),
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
    if let Some(connected) = result.dsh_connected {
        app.dsh_status = if connected {
            "已连接，继续使用已保存的对话".into()
        } else {
            result.error.clone().unwrap_or_else(|| dsh_idle_status(&app.paths))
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
    match app.store.add(&source, &translation) {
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

unsafe fn begin_selection(app: &mut App) {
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
    logging::info(req, "selection_started");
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
        "已取消（{reason}）。按 {} 重新框选。",
        app.config.hotkey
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

unsafe fn finish_selection(app: &mut App) {
    let rect = match selection_rect(app) {
        Some(r) => r,
        None => {
            cancel_selection(app, "空选区");
            return;
        }
    };
    logging::info(
        app.request_id,
        &format!(
            "selection_finished width={} height={}",
            rect.right - rect.left,
            rect.bottom - rect.top
        ),
    );
    let crop = match app.capture.as_ref().and_then(|c| c.crop(rect)) {
        Some(c) => c,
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
    app.capture = None;
    app.last_selection = Some(rect);
    destroy_overlay(app, false);
    start_lookup(app, crop);
}

unsafe fn start_lookup(app: &mut App, crop: screenword::capture::Crop) {
    app.busy = true;
    if !app.settings.0.is_null() {
        refresh_backend_controls(app);
    }
    let seq = app.request_id;
    app.last_success = None;
    app.set_result("", "正在识别所选文字…");
    app.set_status("正在识别…");
    app.show_result(false);
    let config = app.config.clone();
    let dsh = Arc::clone(&app.dsh);
    let data_dir = app.paths.data_dir.clone();
    let image_mode = config.is_image_mode();
    let main_raw = app.main.0 as isize;
    logging::info(
        seq,
        &format!(
            "lookup_started mode={} width={} height={}",
            if image_mode { "image" } else { "ocr" },
            crop.width,
            crop.height
        ),
    );
    std::thread::spawn(move || {
        let main = HWND(main_raw as *mut c_void);
        logging::info(seq, "ocr_started");
        let ocr_started = Instant::now();
        let ocr_result = ocr::recognize(&crop);
        let ocr_elapsed = ocr_started.elapsed().as_millis();
        let (source, ocr_error) = match ocr_result {
            Ok(text) => {
                logging::info(
                    seq,
                    &format!(
                        "ocr_finished elapsed_ms={} chars={}",
                        ocr_elapsed,
                        text.chars().count()
                    ),
                );
                (text, None)
            }
            Err(e) => {
                if image_mode {
                    logging::info(seq, &format!("ocr_unavailable image_mode_continues error={e}"));
                } else {
                    logging::error(seq, "ocr", &e);
                }
                (String::new(), Some(e))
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
            }
        } else {
            if image_mode && source.trim().is_empty() {
                logging::info(seq, "ocr_empty image_mode_continues");
            }
            let input = if image_mode {
                match capture::encode_png(&crop) {
                    Ok(png) => {
                        logging::debug(seq, &format!("png_encoded bytes={}", png.len()));
                        screenword::api::Input::Png(png)
                    }
                    Err(e) => {
                        logging::error(seq, "png_encode", &e);
                        let outcome = JobResult {
                            seq,
                            dsh_connected: None,
                            source: if source.trim().is_empty() {
                                "（截图）".to_string()
                            } else {
                                source
                            },
                            translation: String::new(),
                            error: Some(e),
                        };
                        post_job_result(main, outcome);
                        return;
                    }
                }
            } else {
                screenword::api::Input::Text(source.clone())
            };
            let _ = PostMessageW(main, WM_APP_WORKER_STAGE, WPARAM(2), LPARAM(0));
            if config.backend == Backend::Dsh {
                logging::info(seq, &format!("dsh_lookup_started source_chars={source_len}"));
            } else {
                logging::info(
                seq,
                &format!(
                    "model_request_started mode={} model={} reasoning={} source_chars={}",
                    if image_mode { "image" } else { "text" },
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
                dsh.lock().map_err(|_| "DSH 连接无法使用。".to_string()).and_then(|mut client| {
                    client.lookup(&data_dir, &source, image, Duration::from_secs(config.timeout_secs), seq)
                })
            } else {
                screenword::api::chat(&config, &input)
            };
            let dsh_connected = (config.backend == Backend::Dsh).then(|| api_result.is_ok());
            let api_elapsed = api_started.elapsed().as_millis();
            match api_result {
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
                        source: if source.trim().is_empty() {
                            "（截图）".to_string()
                        } else {
                            source
                        },
                        translation,
                        error: None,
                    }
                }
                Err(e) => {
                    logging::error(seq, "model_request", &e);
                    JobResult {
                        seq,
                        dsh_connected,
                        source: if source.trim().is_empty() {
                            "（截图）".to_string()
                        } else {
                            source
                        },
                        translation: String::new(),
                        error: Some(e),
                    }
                }
            }
        };
        post_job_result(main, outcome);
    });
}

struct JobResult {
    seq: u64,
    dsh_connected: Option<bool>,
    source: String,
    translation: String,
    error: Option<String>,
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
    app.menu.close();
    close_message(app);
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

fn dsh_idle_status(paths: &Paths) -> String {
    match dsh::has_saved_session(&paths.data_dir) {
        Ok(true) => "已保存对话，连接后继续".into(),
        Ok(false) => "未连接".into(),
        Err(e) => e,
    }
}

unsafe fn selected_backend(app: &App) -> Backend {
    match app.settings_dialog.as_ref().map(|d| d.segmented(ID_SET_BACKEND)).unwrap_or(0) {
        1 => Backend::Dsh,
        _ => Backend::OpenAi,
    }
}

unsafe fn refresh_backend_controls(app: &mut App) {
    let enabled = selected_backend(app) == Backend::Dsh && !app.dsh_busy && !app.busy;
    let status = app.dsh_status.clone();
    let Some(dlg) = app.settings_dialog.as_mut() else {
        return;
    };
    dlg.set_enabled(ID_SET_DSH_CONNECT, enabled);
    dlg.set_enabled(ID_SET_DSH_NEW, enabled);
    dlg.set_text(ID_SET_DSH_STATUS, &status);
}

/// 设置面板的布局：OpenAI 与 DSH 两套行按后端切换，面板高度随之变化。
unsafe fn layout_settings(app: &mut App) {
    let local = selected_backend(app) == Backend::Dsh;
    let offset = if local { -SETTINGS_ROW_PITCH } else { 0 };
    let Some(dlg) = app.settings_dialog.as_mut() else {
        return;
    };
    for &(id, ..) in SETTINGS_OPENAI_LAYOUT {
        dlg.set_visible(id, !local);
    }
    for &(id, ..) in SETTINGS_DSH_LAYOUT {
        dlg.set_visible(id, local);
    }
    for &(id, left, top, right, bottom) in SETTINGS_SHARED_LAYOUT {
        dlg.set_rect(id, RECT { left, top: top + offset, right, bottom: bottom + offset });
    }
    dlg.set_size(SETTINGS_WIDTH, SETTINGS_HEIGHT + offset);
    refresh_backend_controls(app);
}

unsafe fn connect_dsh(app: &mut App, new: bool) {
    if app.dsh_busy || app.busy || selected_backend(app) != Backend::Dsh {
        return;
    }
    app.dsh_busy = true;
    app.dsh_status = if new { "正在新建 DSH 对话…" } else { "正在连接 DSH…" }.into();
    refresh_backend_controls(app);
    let client = Arc::clone(&app.dsh);
    let data_dir = app.paths.data_dir.clone();
    let timeout = Duration::from_secs(app.config.timeout_secs);
    let main = app.main.0 as isize;
    std::thread::spawn(move || {
        let result = client.lock().map_err(|_| "DSH 连接无法使用。".to_string())
            .and_then(|mut client| client.connect(&data_dir, new, timeout));
        let ptr = Box::into_raw(Box::new(result));
        if PostMessageW(HWND(main as *mut c_void), WM_APP_DSH_RESULT, WPARAM(0), LPARAM(ptr as isize)).is_err() {
            drop(Box::from_raw(ptr));
        }
    });
}

/// 设置面板的布局表：(控件 id, 左, 上, 右, 下)，单位 DIP。
/// 固定行不随布局变化；OpenAI / DSH 两套行按后端二选一；其余行在 DSH 布局下整体上移一行。
const SETTINGS_ROW_PITCH: i32 = 34;
const SETTINGS_FIXED_LAYOUT: &[(usize, i32, i32, i32, i32)] = &[
    (ID_SET_SEC_MODEL, 24, 56, 676, 78),
    (ID_SET_LBL_BACKEND, 24, 86, 142, 114),
    (ID_SET_BACKEND, 150, 86, 400, 114),
    (ID_SET_LBL_MODE, 420, 86, 500, 114),
    (ID_SET_MODE, 510, 86, 676, 114),
];
const SETTINGS_OPENAI_LAYOUT: &[(usize, i32, i32, i32, i32)] = &[
    (ID_SET_LBL_BASE_URL, 24, 120, 142, 148),
    (ID_SET_BASE_URL, 150, 120, 676, 148),
    (ID_SET_LBL_API_KEY, 24, 154, 142, 182),
    (ID_SET_API_KEY, 150, 154, 676, 182),
    (ID_SET_LBL_MODEL, 24, 188, 142, 216),
    (ID_SET_MODEL, 150, 188, 300, 216),
    (ID_SET_LBL_REASONING, 316, 188, 400, 216),
    (ID_SET_REASONING, 404, 188, 676, 216),
];
const SETTINGS_DSH_LAYOUT: &[(usize, i32, i32, i32, i32)] = &[
    (ID_SET_LBL_DSH, 24, 120, 142, 148),
    (ID_SET_DSH_CONNECT, 150, 120, 250, 148),
    (ID_SET_DSH_NEW, 262, 120, 358, 148),
    (ID_SET_DSH_STATUS, 150, 154, 676, 182),
];
const SETTINGS_SHARED_LAYOUT: &[(usize, i32, i32, i32, i32)] = &[
    (ID_SET_SEC_LOOK, 24, 226, 676, 248),
    (ID_SET_LBL_TRANSPARENCY, 24, 256, 142, 284),
    (ID_SET_TRANSPARENCY, 150, 256, 400, 284),
    (ID_SET_TRANSPARENCY_LABEL, 412, 256, 470, 284),
    (ID_SET_LBL_APPEARANCE, 24, 290, 142, 318),
    (ID_SET_APPEARANCE, 150, 290, 400, 318),
    (ID_SET_LBL_QUALITY, 24, 324, 142, 352),
    (ID_SET_QUALITY, 150, 324, 470, 352),
    (ID_SET_TIER_HINT, 482, 324, 676, 352),
    (ID_SET_LBL_HOTKEY, 24, 358, 142, 386),
    (ID_SET_HOTKEY, 150, 358, 306, 386),
    (ID_SET_LBL_TIMEOUT, 330, 358, 410, 386),
    (ID_SET_TIMEOUT, 420, 358, 496, 386),
    (ID_SET_LBL_SECONDS, 506, 358, 540, 386),
    (ID_SET_SEC_DATA, 24, 396, 676, 418),
    (ID_SET_LBL_DATA, 24, 426, 142, 454),
    (ID_SET_DATA_PATH, 150, 426, 560, 454),
    (ID_SET_OPEN_DATA, 572, 424, 676, 456),
    (ID_SET_SAVE, 484, 468, 576, 500),
    (ID_SET_CANCEL, 584, 468, 676, 500),
];

fn settings_rect(id: usize) -> RECT {
    for table in [
        SETTINGS_FIXED_LAYOUT,
        SETTINGS_OPENAI_LAYOUT,
        SETTINGS_DSH_LAYOUT,
        SETTINGS_SHARED_LAYOUT,
    ] {
        if let Some(&(_, left, top, right, bottom)) = table.iter().find(|row| row.0 == id) {
            return RECT { left, top, right, bottom };
        }
    }
    RECT { left: 0, top: 0, right: 10, bottom: 10 }
}

fn push_settings_item(dlg: &mut dialog::Dialog, mut item: dialog::Item) {
    item.rect = settings_rect(item.id);
    dlg.push(item);
}

unsafe fn add_settings_field(
    dlg: &mut dialog::Dialog,
    id: usize,
    text: &str,
    password: bool,
    readonly: bool,
) -> Result<(), String> {
    let rect = settings_rect(id);
    dlg.add_field(id, rect, text, password, readonly, false).map(|_| ())
}

fn tier_label(tier: Tier, low_gamut: bool) -> String {
    let name = match tier {
        Tier::High => "完整效果",
        Tier::Medium => "精简效果",
        Tier::Low => "低质屏模式",
        Tier::Off => "已关闭",
    };
    if low_gamut && tier != Tier::Off {
        format!("当前：{name} · 低色域屏")
    } else {
        format!("当前：{name}")
    }
}

unsafe fn create_settings_window(app: &mut App) -> Result<(), String> {
    use dialog::{Item, Role};
    let mut dlg = dialog::Dialog::new(
        app.hinstance,
        app.dpi,
        app.dialog_fonts(),
        app.look(),
        app.config.transparency,
    );
    dlg.create(
        w!("ScreenWordSettings"),
        "ScreenWord 设置",
        SETTINGS_WIDTH,
        SETTINGS_HEIGHT,
        app as *mut App as *const c_void,
    )?;
    app.settings = dlg.hwnd;
    app.settings_saved = false;

    let backend = usize::from(app.config.backend == Backend::Dsh);
    let mode = usize::from(app.config.is_image_mode());
    let reasoning = match app.config.reasoning_effort.as_str() {
        "" => 0,
        "low" => 1,
        "high" => 3,
        _ => 2,
    };
    let appearance = match app.config.appearance.as_str() {
        "light" => 1,
        "dark" => 2,
        _ => 0,
    };
    let quality = match app.config.glass_quality.as_str() {
        "high" => 1,
        "medium" => 2,
        "low" => 3,
        "off" => 4,
        _ => 0,
    };
    let transparency = app.config.transparency as i32;
    let tier_hint = tier_label(app.profile.tier(), app.profile.low_gamut());
    let dsh_status = app.dsh_status.clone();

    // 按 Tab 顺序逐项加入：纯文字项不进焦点序列。
    push_settings_item(&mut dlg, Item::text(ID_SET_SEC_MODEL, "模型与识别", Role::Section));
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_BACKEND, "模型后端", Role::Label));
    push_settings_item(
        &mut dlg,
        Item::segmented(ID_SET_BACKEND, &["OpenAI 兼容", "本地 DSH"], backend, ID_SET_BACKEND),
    );
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_MODE, "识别方式", Role::Label));
    push_settings_item(
        &mut dlg,
        Item::segmented(ID_SET_MODE, &["OCR 文本", "原始截图"], mode, ID_SET_MODE),
    );
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_BASE_URL, "Base URL", Role::Label));
    add_settings_field(&mut dlg, ID_SET_BASE_URL, &app.config.base_url, false, false)?;
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_API_KEY, "API Key", Role::Label));
    add_settings_field(&mut dlg, ID_SET_API_KEY, &app.config.api_key, true, false)?;
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_MODEL, "模型", Role::Label));
    add_settings_field(&mut dlg, ID_SET_MODEL, &app.config.model, false, false)?;
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_REASONING, "推理强度", Role::Label));
    push_settings_item(
        &mut dlg,
        Item::segmented(ID_SET_REASONING, &["关闭", "low", "medium", "high"], reasoning, ID_SET_REASONING),
    );
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_DSH, "DSH 对话", Role::Label));
    push_settings_item(&mut dlg, Item::button(ID_SET_DSH_CONNECT, "连接 DSH", ID_SET_DSH_CONNECT, false));
    push_settings_item(&mut dlg, Item::button(ID_SET_DSH_NEW, "新建对话", ID_SET_DSH_NEW, false));
    push_settings_item(&mut dlg, Item::text(ID_SET_DSH_STATUS, &dsh_status, Role::Hint));
    push_settings_item(&mut dlg, Item::text(ID_SET_SEC_LOOK, "外观与快捷键", Role::Section));
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_TRANSPARENCY, "底板透明度", Role::Label));
    push_settings_item(
        &mut dlg,
        Item::slider(ID_SET_TRANSPARENCY, transparency, 0, 80, ID_SET_TRANSPARENCY),
    );
    push_settings_item(
        &mut dlg,
        Item::text(ID_SET_TRANSPARENCY_LABEL, &format!("{transparency}%"), Role::Label),
    );
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_APPEARANCE, "外观", Role::Label));
    push_settings_item(
        &mut dlg,
        Item::segmented(ID_SET_APPEARANCE, &["跟随系统", "浅色", "深色"], appearance, ID_SET_APPEARANCE),
    );
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_QUALITY, "玻璃效果", Role::Label));
    push_settings_item(
        &mut dlg,
        Item::segmented(ID_SET_QUALITY, &["自动", "高", "中", "低", "关闭"], quality, ID_SET_QUALITY),
    );
    push_settings_item(&mut dlg, Item::text(ID_SET_TIER_HINT, &tier_hint, Role::Hint));
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_HOTKEY, "全局热键", Role::Label));
    add_settings_field(&mut dlg, ID_SET_HOTKEY, &app.config.hotkey, false, false)?;
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_TIMEOUT, "请求超时", Role::Label));
    add_settings_field(&mut dlg, ID_SET_TIMEOUT, &app.config.timeout_secs.to_string(), false, false)?;
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_SECONDS, "秒", Role::Label));
    push_settings_item(&mut dlg, Item::text(ID_SET_SEC_DATA, "数据", Role::Section));
    push_settings_item(&mut dlg, Item::text(ID_SET_LBL_DATA, "数据目录", Role::Label));
    add_settings_field(&mut dlg, ID_SET_DATA_PATH, &app.paths.data_dir.to_string_lossy(), false, true)?;
    push_settings_item(&mut dlg, Item::button(ID_SET_OPEN_DATA, "打开", ID_SET_OPEN_DATA, false));
    push_settings_item(&mut dlg, Item::button(ID_SET_SAVE, "保存", ID_SET_SAVE, true));
    push_settings_item(&mut dlg, Item::button(ID_SET_CANCEL, "取消", ID_SET_CANCEL, false));

    app.settings_dialog = Some(dlg);
    layout_settings(app);
    let activate = app.fixture_out.is_none();
    if let Some(dlg) = app.settings_dialog.as_mut() {
        dlg.show(activate);
    }
    Ok(())
}

unsafe fn save_settings(app: &mut App) -> bool {
    let (
        base_url,
        api_key,
        model,
        timeout_text,
        hotkey_text,
        mode_idx,
        reasoning_idx,
        appearance_idx,
        quality_idx,
        transparency,
    ) = {
        let Some(dlg) = app.settings_dialog.as_ref() else {
            return false;
        };
        (
            get_text(dlg.field(ID_SET_BASE_URL)),
            get_text(dlg.field(ID_SET_API_KEY)),
            get_text(dlg.field(ID_SET_MODEL)),
            get_text(dlg.field(ID_SET_TIMEOUT)),
            get_text(dlg.field(ID_SET_HOTKEY)),
            dlg.segmented(ID_SET_MODE),
            dlg.segmented(ID_SET_REASONING),
            dlg.segmented(ID_SET_APPEARANCE),
            dlg.segmented(ID_SET_QUALITY),
            dlg.slider(ID_SET_TRANSPARENCY) as u8,
        )
    };
    let mut cfg = app.config.clone();
    cfg.backend = selected_backend(app);
    cfg.transparency = transparency;
    cfg.appearance = match appearance_idx {
        1 => "light".into(),
        2 => "dark".into(),
        _ => "system".into(),
    };
    cfg.glass_quality = match quality_idx {
        1 => "high".into(),
        2 => "medium".into(),
        3 => "low".into(),
        4 => "off".into(),
        _ => "auto".into(),
    };
    if cfg.backend != app.config.backend && (app.busy || app.dsh_busy) {
        app.show_message(app.settings, "等待当前查询或连接完成后，再切换模型后端。");
        return false;
    }
    cfg.base_url = base_url;
    cfg.api_key = api_key;
    cfg.model = model;
    cfg.capture_mode = if mode_idx == 1 { "image".into() } else { "ocr".into() };
    cfg.reasoning_effort = match reasoning_idx {
        0 => String::new(),
        1 => "low".into(),
        3 => "high".into(),
        _ => "medium".into(),
    };
    cfg.timeout_secs = match timeout_text.trim().parse::<u64>() {
        Ok(v) if (5..=600).contains(&v) => v,
        _ => {
            app.show_message(app.settings, "请求超时必须为 5 到 600 之间的整数。");
            return false;
        }
    };
    if cfg.backend == Backend::OpenAi && cfg.endpoint().is_err() {
        app.show_message(
            app.settings,
            "Base URL 无效。应以 http:// 或 https:// 开头，例如 http://127.0.0.1:8787/v1。",
        );
        return false;
    }
    if cfg.backend == Backend::OpenAi && cfg.model.trim().is_empty() {
        app.show_message(app.settings, "模型名称不能为空。");
        return false;
    }
    let new_hotkey = match hotkey::parse(&hotkey_text) {
        Ok(h) => h,
        Err(e) => {
            app.show_message(app.settings, &format!("热键无效：{e}"));
            return false;
        }
    };
    let old_hotkey = app.hotkey.clone();
    if let Err(e) = try_register_hotkey(app, &new_hotkey, false) {
        app.show_message(
            app.settings,
            &format!(
                "热键 {} 无法注册，可能已被 LunaTranslator 等程序占用。\n{e}\n\n请换一个组合键。",
                new_hotkey.label
            ),
        );
        if app.hotkey.is_none() {
            app.hotkey = old_hotkey;
        }
        return false;
    }
    cfg.hotkey = new_hotkey.label.clone();
    let switched_to_openai = app.config.backend == Backend::Dsh && cfg.backend == Backend::OpenAi;
    app.hotkey = Some(new_hotkey);
    if let Err(e) = cfg.save(&app.paths.config_file) {
        logging::error(0, "config_save", &e);
        app.show_message(app.settings, &format!("保存设置失败：{e}"));
        return false;
    }
    app.config = cfg;
    app.settings_saved = true;
    if switched_to_openai {
        if let Ok(mut client) = app.dsh.try_lock() {
            client.disconnect();
        }
        app.dsh_status = dsh_idle_status(&app.paths);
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
    app.reload_profile();
    app.set_status(&format!("设置已保存。{} 框选英文，松开即查。", app.config.hotkey));
    app.show_result(true);
    true
}

unsafe fn create_history_window(app: &mut App) -> Result<(), String> {
    let mut dlg = dialog::Dialog::new(
        app.hinstance,
        app.dpi,
        app.dialog_fonts(),
        app.look(),
        app.config.transparency,
    );
    dlg.create(
        w!("ScreenWordHistory"),
        "ScreenWord 查词历史",
        HISTORY_WIDTH,
        HISTORY_HEIGHT,
        app as *mut App as *const c_void,
    )?;
    app.history = dlg.hwnd;
    dlg.add_field(
        ID_HIST_SEARCH_FIELD,
        RECT { left: 24, top: 60, right: 600, bottom: 90 },
        "",
        false,
        false,
        false,
    )?;
    let mut search = dialog::Item::button(ID_HIST_SEARCH, "搜索", ID_HIST_SEARCH, false);
    search.rect = RECT { left: 612, top: 58, right: 700, bottom: 92 };
    dlg.push(search);
    let mut status = dialog::Item::text(ID_HIST_STATUS, "", dialog::Role::Hint);
    status.rect = RECT { left: 712, top: 62, right: 876, bottom: 90 };
    dlg.push(status);
    let mut list = dialog::Item::list(
        ID_HIST_LIST,
        &["查词时间", "英文", "中文释义"],
        &[172, 280, 358],
        34,
        ID_HIST_LIST,
    );
    list.rect = RECT { left: 24, top: 104, right: 876, bottom: 480 };
    dlg.push(list);
    for (id, text, left, right) in [
        (ID_HIST_OPEN, "查看", 604, 690),
        (ID_HIST_COPY, "复制", 698, 784),
        (ID_HIST_CLOSE, "关闭", 792, 876),
    ] {
        let mut button = dialog::Item::button(id, text, id, false);
        button.rect = RECT { left, top: 500, right, bottom: 534 };
        dlg.push(button);
    }
    app.history_dialog = Some(dlg);
    refresh_history(app);
    let activate = app.fixture_out.is_none();
    if let Some(dlg) = app.history_dialog.as_mut() {
        dlg.show(activate);
    }
    Ok(())
}

unsafe fn refresh_history(app: &mut App) {
    let query = match app.history_dialog.as_ref() {
        Some(dlg) => get_text(dlg.field(ID_HIST_SEARCH_FIELD)),
        None => return,
    };
    let needle = query.trim().to_string();
    let (entries, total) = match app.fixture_history.clone() {
        Some(rows) => {
            let shown = rows
                .iter()
                .filter(|entry| {
                    needle.is_empty()
                        || entry.source.contains(&needle)
                        || entry.translation.contains(&needle)
                })
                .cloned()
                .collect::<Vec<_>>();
            (shown, rows.len() as i64)
        }
        None => match app.store.list(&query, 500) {
            Ok(entries) => {
                let total = app.store.count().unwrap_or(0);
                (entries, total)
            }
            Err(e) => {
                set_history_status(app, &format!("读取失败：{e}"));
                return;
            }
        },
    };
    app.history_entries = entries;
    let rows = app
        .history_entries
        .iter()
        .map(|entry| {
            vec![
                entry.time_text.clone(),
                util::truncate_chars(&entry.source.replace('\n', " "), 80),
                util::truncate_chars(&entry.translation.replace('\n', " "), 100),
            ]
        })
        .collect();
    let status = format!("显示 {} 条 / 共 {} 条", app.history_entries.len(), total);
    let Some(dlg) = app.history_dialog.as_mut() else {
        return;
    };
    dlg.set_list(ID_HIST_LIST, rows);
    dlg.set_text(ID_HIST_STATUS, &status);
}

unsafe fn set_history_status(app: &mut App, text: &str) {
    if let Some(dlg) = app.history_dialog.as_mut() {
        dlg.set_text(ID_HIST_STATUS, text);
    }
}

unsafe fn selected_history_entry(app: &App) -> Option<Entry> {
    let index = app.history_dialog.as_ref()?.list_selected(ID_HIST_LIST)?;
    app.history_entries.get(index).cloned()
}

unsafe fn handle_history_command(app: &mut App, wparam: WPARAM) {
    let code = wparam.0 >> 16;
    let id = wparam.0 & 0xffff;
    if code < dialog::NOTIFY_CLICK {
        // 输入框发来的 EN_* 通知：引擎已经重绘。
        return;
    }
    match (id, code) {
        (ID_HIST_SEARCH, dialog::NOTIFY_CLICK) | (0, dialog::NOTIFY_ENTER) => refresh_history(app),
        (ID_HIST_OPEN, dialog::NOTIFY_CLICK) | (ID_HIST_LIST, dialog::NOTIFY_LIST_OPEN) => {
            match selected_history_entry(app) {
                Some(entry) => app.open_detail(entry),
                None => set_history_status(app, "请先选择一条记录。"),
            }
        }
        (ID_HIST_COPY, dialog::NOTIFY_CLICK) => match selected_history_entry(app) {
            Some(entry) => {
                let text = format!("{}\n{}\n{}", entry.time_text, entry.source, entry.translation);
                match copy_to_clipboard(app.history, &text) {
                    Ok(()) => set_history_status(app, "已复制所选记录。"),
                    Err(e) => set_history_status(app, &format!("复制失败：{e}")),
                }
            }
            None => set_history_status(app, "请先选择一条记录。"),
        },
        (ID_HIST_CLOSE, dialog::NOTIFY_CLICK) => {
            let _ = DestroyWindow(app.history);
        }
        _ => {}
    }
}

unsafe fn create_detail_window(app: &mut App, entry: Entry) -> Result<(), String> {
    let mut dlg = dialog::Dialog::new(
        app.hinstance,
        app.dpi,
        app.dialog_fonts(),
        app.look(),
        app.config.transparency,
    );
    dlg.create(
        w!("ScreenWordDetail"),
        "ScreenWord 查词记录",
        DETAIL_WIDTH,
        DETAIL_HEIGHT,
        app as *mut App as *const c_void,
    )?;
    app.detail = dlg.hwnd;
    app.detail_entry = Some(entry.clone());
    let mut time = dialog::Item::text(ID_DETAIL_TIME, &entry.time_text, dialog::Role::Hint);
    time.rect = RECT { left: 24, top: 54, right: 676, bottom: 82 };
    dlg.push(time);
    let mut source_title =
        dialog::Item::text(ID_DETAIL_SEC_SOURCE, "英文原文", dialog::Role::Section);
    source_title.rect = RECT { left: 24, top: 88, right: 300, bottom: 116 };
    dlg.push(source_title);
    dlg.add_field(
        ID_DETAIL_SOURCE,
        RECT { left: 24, top: 118, right: 676, bottom: 258 },
        &entry.source,
        false,
        true,
        true,
    )?;
    let mut translation_title =
        dialog::Item::text(ID_DETAIL_SEC_TRANSLATION, "中文释义", dialog::Role::Section);
    translation_title.rect = RECT { left: 24, top: 268, right: 300, bottom: 296 };
    dlg.push(translation_title);
    dlg.add_field(
        ID_DETAIL_TRANSLATION,
        RECT { left: 24, top: 298, right: 676, bottom: 448 },
        &entry.translation,
        false,
        true,
        true,
    )?;
    let mut copy = dialog::Item::button(ID_DETAIL_COPY, "复制全部", ID_DETAIL_COPY, true);
    copy.rect = RECT { left: 476, top: 468, right: 580, bottom: 504 };
    dlg.push(copy);
    let mut close = dialog::Item::button(ID_DETAIL_CLOSE, "关闭", ID_DETAIL_CLOSE, false);
    close.rect = RECT { left: 588, top: 468, right: 676, bottom: 504 };
    dlg.push(close);
    app.detail_dialog = Some(dlg);
    let activate = app.fixture_out.is_none();
    if let Some(dlg) = app.detail_dialog.as_mut() {
        dlg.show(activate);
    }
    Ok(())
}

unsafe fn handle_detail_command(app: &mut App, wparam: WPARAM) {
    let code = wparam.0 >> 16;
    let id = wparam.0 & 0xffff;
    if code < dialog::NOTIFY_CLICK {
        return;
    }
    match (id, code) {
        (ID_DETAIL_COPY, dialog::NOTIFY_CLICK) => {
            if let Some(entry) = &app.detail_entry {
                let text = format!("{}\n{}\n{}", entry.time_text, entry.source, entry.translation);
                match copy_to_clipboard(app.detail, &text) {
                    Ok(()) => {
                        if let Some(dlg) = app.detail_dialog.as_mut() {
                            dlg.set_title("ScreenWord 查词记录（已复制）");
                        }
                    }
                    Err(e) => app.show_message(app.detail, &format!("复制失败：{e}")),
                }
            }
        }
        (ID_DETAIL_CLOSE, dialog::NOTIFY_CLICK) => {
            let _ = DestroyWindow(app.detail);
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
            let (x, y) = (point.x - app.card.margin, point.y - app.card.margin);
            let (w, h) = (app.card.rendered_width, app.card.rendered_height);
            if x < 0 || y < 0 || x >= w || y >= h {
                LRESULT(HTTRANSPARENT as isize)
            } else if y < app.s(card::HEADER) && x < w - app.s(card::ACTIONS) {
                LRESULT(HTCAPTION as isize)
            } else {
                LRESULT(HTCLIENT as isize)
            }
        }
        WM_LBUTTONUP => {
            let point = message_point(lparam);
            let (x, y) = (point.x - app.card.margin, point.y - app.card.margin);
            let from_right = app.card.rendered_width - x;
            if y >= 0 && y < app.s(card::HEADER) {
                if from_right < app.s(card::MENU) {
                    show_card_menu(app);
                } else if from_right < app.s(card::ACTIONS) {
                    copy_result(app);
                }
            }
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            show_card_menu(app);
            LRESULT(0)
        }
        WM_KEYDOWN if app.menu.is_open() => {
            app.menu.key_down(wparam.0 as u16);
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == usize::from(VK_ESCAPE.0) => {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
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
        WM_HOTKEY => {
            if wparam.0 as i32 == HOTKEY_ID {
                if app.overlay.0.is_null() && !app.busy {
                    app.request_id += 1;
                    app.request_started = Some(Instant::now());
                    let label = app
                        .hotkey
                        .as_ref()
                        .map(|h| h.label.clone())
                        .unwrap_or_else(|| app.config.hotkey.clone());
                    logging::info(app.request_id, &format!("hotkey_triggered hotkey={label}"));
                } else {
                    logging::info(app.request_id, "hotkey_ignored busy_or_overlay");
                }
                begin_selection(app);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == FIXTURE_TIMER_ID => {
            let _ = KillTimer(hwnd, FIXTURE_TIMER_ID);
            if let Some(out) = app.fixture_out.clone() {
                let target = match app.fixture_window {
                    WindowKind::Settings => app.settings,
                    WindowKind::History => app.history,
                    WindowKind::Detail => app.detail,
                    WindowKind::Result => hwnd,
                };
                match capture_window::capture_window_png(target, &out) {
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
        WM_TIMER if wparam.0 == GLASS_TIMER_ID => {
            // 定时重抓背景，让玻璃跟上背后内容的变化；拖动期间不抓，避免闪屏。
            if !app.moving && IsWindowVisible(hwnd).as_bool() && !app.busy && app.overlay.0.is_null() {
                app.card.invalidate();
                let _ = app.render_card(None);
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            app.sync_looks();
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
        WM_ENTERSIZEMOVE => {
            app.menu.close();
            // 拖动期间冻结玻璃背景：不再抓屏，避免提交全透明帧造成的闪屏。
            app.moving = true;
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            app.moving = false;
            app.last_selection = None;
            app.save_window_position();
            // 拖完重抓一次，让玻璃对齐最终位置（抓屏不再需要隐藏窗口，不会闪）。
            app.card.invalidate();
            let _ = app.render_card(None);
            LRESULT(0)
        }
        WM_DESTROY => {
            app.menu.close();
            remove_tray(app);
            let _ = UnregisterHotKey(hwnd, HOTKEY_ID);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn menu_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        finish_nccreate(hwnd, lparam);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let Some(app) = app_from(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    app.menu
        .dispatch(hwnd, msg, wparam, lparam)
        .unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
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
            if let Ok(cursor) = LoadCursorW(None, IDC_CROSS) {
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
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                app.drag_start = Some(pt);
                app.drag_current = Some(pt);
                SetCapture(hwnd);
                let _ = InvalidateRect(hwnd, None, true);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if app.drag_start.is_some() {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    app.drag_current = Some(pt);
                    let _ = InvalidateRect(hwnd, None, true);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if app.drag_start.is_some() {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    app.drag_current = Some(pt);
                }
                app.finishing = true;
                let _ = ReleaseCapture();
                finish_selection(app);
                app.finishing = false;
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if !app.finishing && app.drag_start.is_some() {
                app.drag_start = None;
                app.drag_current = None;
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
            let mut instr = util::to_wide("拖动框选单词或短语 · 松开识别 · Esc / 右键取消");
            let mut ir = RECT {
                left: rc.left,
                top: app.s(28),
                right: rc.right,
                bottom: app.s(28) + app.s(36),
            };
            DrawTextW(
                hdc,
                &mut instr,
                &mut ir,
                DRAW_TEXT_FORMAT(DT_CENTER.0 | DT_SINGLELINE.0 | DT_VCENTER.0),
            );
            SelectObject(hdc, old_font);
            if let (Some(start), Some(end)) = (app.drag_start, app.drag_current) {
                let mut a = start;
                let mut b = end;
                let _ = ScreenToClient(hwnd, &mut a);
                let _ = ScreenToClient(hwnd, &mut b);
                let r = RECT {
                    left: a.x.min(b.x),
                    top: a.y.min(b.y),
                    right: a.x.max(b.x),
                    bottom: a.y.max(b.y),
                };
                if r.right - r.left >= 2 && r.bottom - r.top >= 2 {
                    let pen = CreatePen(PS_SOLID, app.s(2), COLORREF(0x00F6823B));
                    let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
                    let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                    let _ = Rectangle(hdc, r.left, r.top, r.right, r.bottom);
                    SelectObject(hdc, old_brush);
                    SelectObject(hdc, old_pen);
                    let _ = DeleteObject(HGDIOBJ(pen.0));
                    let mut dims = util::to_wide(&format!(
                        "{} × {}",
                        (r.right - r.left).max(0),
                        (r.bottom - r.top).max(0)
                    ));
                    let mut dr = RECT {
                        left: r.left,
                        top: (r.top - app.s(28)).max(rc.top + app.s(4)),
                        right: r.left + app.s(180),
                        bottom: (r.top - app.s(4)).max(rc.top + app.s(28)),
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
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => {
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 在设置面板里切换外观或玻璃效果时立即预览（不落盘，取消或关闭时按配置还原）。
unsafe fn preview_look(app: &mut App) {
    let (appearance, quality) = {
        let Some(dlg) = app.settings_dialog.as_ref() else {
            return;
        };
        let appearance = match dlg.segmented(ID_SET_APPEARANCE) {
            1 => AppearanceSetting::Light,
            2 => AppearanceSetting::Dark,
            _ => AppearanceSetting::System,
        };
        let quality = match dlg.segmented(ID_SET_QUALITY) {
            1 => Quality::High,
            2 => Quality::Medium,
            3 => Quality::Low,
            4 => Quality::Off,
            _ => Quality::Auto,
        };
        (appearance, quality)
    };
    app.profile = glass::Profile::new(quality, appearance);
    let hint = tier_label(app.profile.tier(), app.profile.low_gamut());
    app.apply_look();
    if let Some(dlg) = app.settings_dialog.as_mut() {
        dlg.set_text(ID_SET_TIER_HINT, &hint);
    }
}

unsafe fn handle_settings_command(app: &mut App, wparam: WPARAM) {
    let code = wparam.0 >> 16;
    let id = wparam.0 & 0xffff;
    if code < dialog::NOTIFY_CLICK {
        // 输入框发来的 EN_* 通知：引擎已经重绘。
        return;
    }
    match (id, code) {
        (ID_SET_BACKEND, dialog::NOTIFY_SELECT) => layout_settings(app),
        (ID_SET_APPEARANCE | ID_SET_QUALITY, dialog::NOTIFY_SELECT) => preview_look(app),
        (ID_SET_TRANSPARENCY, dialog::NOTIFY_SLIDE) => {
            let value = app
                .settings_dialog
                .as_ref()
                .map(|dlg| dlg.slider(ID_SET_TRANSPARENCY))
                .unwrap_or(0) as u8;
            if let Some(dlg) = app.settings_dialog.as_mut() {
                dlg.set_text(ID_SET_TRANSPARENCY_LABEL, &format!("{value}%"));
                dlg.set_clear(value);
            }
            app.preview_transparency(value);
        }
        (ID_SET_DSH_CONNECT, dialog::NOTIFY_CLICK) => connect_dsh(app, false),
        (ID_SET_DSH_NEW, dialog::NOTIFY_CLICK) => connect_dsh(app, true),
        (ID_SET_SAVE, dialog::NOTIFY_CLICK) | (0, dialog::NOTIFY_ENTER) => {
            save_settings(app);
        }
        (ID_SET_CANCEL, dialog::NOTIFY_CLICK) => {
            let _ = DestroyWindow(app.settings);
        }
        (ID_SET_OPEN_DATA, dialog::NOTIFY_CLICK) => open_data_dir(app),
        _ => {}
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
    if let Some(dlg) = app.settings_dialog.as_mut() {
        if let Some(result) = dlg.dispatch(hwnd, msg, wparam, lparam) {
            return result;
        }
    }
    match msg {
        WM_COMMAND => {
            handle_settings_command(app, wparam);
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            app.sync_looks();
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            if app.settings == hwnd {
                app.settings = HWND::default();
                app.settings_dialog = None;
                if !app.exiting && !app.settings_saved {
                    app.reload_profile();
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
    if let Some(dlg) = app.history_dialog.as_mut() {
        if let Some(result) = dlg.dispatch(hwnd, msg, wparam, lparam) {
            return result;
        }
    }
    match msg {
        WM_COMMAND => {
            handle_history_command(app, wparam);
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            app.sync_looks();
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            if app.history == hwnd {
                app.history = HWND::default();
                app.history_dialog = None;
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
    if let Some(dlg) = app.detail_dialog.as_mut() {
        if let Some(result) = dlg.dispatch(hwnd, msg, wparam, lparam) {
            return result;
        }
    }
    match msg {
        WM_COMMAND => {
            handle_detail_command(app, wparam);
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            app.sync_looks();
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            if app.detail == hwnd {
                app.detail = HWND::default();
                app.detail_dialog = None;
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// Keep Windows' standard edit control handling for double-click word selection,
// context menus and Ctrl+C. All custom behavior above is only for our windows.


