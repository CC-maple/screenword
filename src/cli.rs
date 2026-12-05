use crate::logging::Level;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKind {
    Result,
    History,
    Settings,
    Detail,
}

impl WindowKind {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.to_ascii_lowercase().as_str() {
            "result" => Ok(Self::Result),
            "history" => Ok(Self::History),
            "settings" => Ok(Self::Settings),
            "detail" => Ok(Self::Detail),
            _ => Err(format!(
                "未知窗口“{value}”，可用 result、history、settings、detail。"
            )),
        }
    }

    pub fn class_name(self) -> &'static str {
        match self {
            Self::Result => "ScreenWordMain",
            Self::History => "ScreenWordHistory",
            Self::Settings => "ScreenWordSettings",
            Self::Detail => "ScreenWordDetail",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Result => "result",
            Self::History => "history",
            Self::Settings => "settings",
            Self::Detail => "detail",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Command {
    Run { background: bool },
    Quit,
    Help,
    Version,
    Diagnose,
    Snapshot { window: WindowKind, out: PathBuf },
    RenderFixture {
        fixture: PathBuf,
        window: WindowKind,
        out: PathBuf,
    },
}

#[derive(Clone, Debug)]
pub struct Options {
    pub command: Command,
    pub log_level: Level,
}

pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut command: Option<Command> = None;
    let mut log_level = Level::Info;
    let mut out: Option<PathBuf> = None;
    let mut fixture_window = WindowKind::Result;
    let mut window_was_set = false;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => {
                return Ok(Options {
                    command: Command::Help,
                    log_level,
                });
            }
            "--version" | "-V" => {
                return Ok(Options {
                    command: Command::Version,
                    log_level,
                });
            }
            "--diagnose" => {
                ensure_no_command(&command)?;
                command = Some(Command::Diagnose);
            }
            "--background" => {
                ensure_no_command(&command)?;
                command = Some(Command::Run { background: true });
            }
            "--quit" => {
                ensure_no_command(&command)?;
                command = Some(Command::Quit);
            }
            "--snapshot-window" => {
                ensure_no_command(&command)?;
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--snapshot-window 需要 result/history/settings/detail。".to_string())?;
                let window = WindowKind::parse(value)?;
                command = Some(Command::Snapshot {
                    window,
                    out: PathBuf::new(),
                });
            }
            "--render-fixture" => {
                ensure_no_command(&command)?;
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--render-fixture 需要样例 JSON 路径。".to_string())?;
                command = Some(Command::RenderFixture {
                    fixture: PathBuf::from(value),
                    window: fixture_window,
                    out: PathBuf::new(),
                });
            }
            "--window" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--window 需要 result/history/settings/detail。".to_string())?;
                fixture_window = WindowKind::parse(value)?;
                window_was_set = true;
            }
            "--out" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--out 需要 PNG 输出路径。".to_string())?;
                out = Some(PathBuf::from(value));
            }
            "--log-level" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| "--log-level 需要 error/info/debug。".to_string())?;
                log_level = Level::parse(value)?;
            }
            other => {
                return Err(format!(
                    "未知参数“{other}”。运行 ScreenWord.exe --help 查看用法。"
                ));
            }
        }
        i += 1;
    }

    let command = match command {
        Some(Command::Snapshot { window, .. }) => Command::Snapshot {
            window,
            out: out.ok_or_else(|| "--snapshot-window 缺少 --out <文件.png>。".to_string())?,
        },
        Some(Command::RenderFixture { fixture, .. }) => Command::RenderFixture {
                fixture,
                window: fixture_window,
                out: out.ok_or_else(|| "--render-fixture 缺少 --out <文件.png>。".to_string())?,
            },
        Some(c) => {
            if out.is_some() || window_was_set {
                return Err("--out 和 --window 只用于截图类命令。".to_string());
            }
            c
        }
        None => {
            if out.is_some() || window_was_set {
                return Err("--out 和 --window 只用于截图类命令。".to_string());
            }
            Command::Run { background: false }
        }
    };
    Ok(Options { command, log_level })
}

fn ensure_no_command(command: &Option<Command>) -> Result<(), String> {
    if command.is_some() {
        Err("一次只能运行一个命令。".to_string())
    } else {
        Ok(())
    }
}

pub fn help() -> String {
    format!(
        "ScreenWord 截图查词 {}\n\n\
用法:\n\
  ScreenWord.exe\n\
      启动常驻程序（托盘、热键、浮窗、历史）。\n\
  ScreenWord.exe --log-level debug\n\
      启动常驻程序并使用调试日志级别。\n\
  ScreenWord.exe --background\n\
      启动托盘和热键，保持结果窗口隐藏。\n\
  ScreenWord.exe --quit\n\
      请求正在运行的 ScreenWord 正常退出。\n\
  ScreenWord.exe --diagnose\n\
      输出 JSON 状态：托盘、窗口、热键、OCR 语言、模型后端、DSH 对话、数据库、日志、最近错误。\n\
  ScreenWord.exe --snapshot-window <result|history|settings|detail> --out <文件.png>\n\
      对正在运行的应用窗口截图，不抢焦点。\n\
  ScreenWord.exe --render-fixture <样例.json> --window <result|history|settings|detail> --out <文件.png>\n\
      渲染固定样例的窗口，不调用模型；历史与记录窗口使用样例里的 history / detail 字段。\n\
  ScreenWord.exe --help\n\
  ScreenWord.exe --version\n\n\
全局选项:\n\
  --log-level error|info|debug    默认 info；日志位于 data\\screenword.log。\n\n\
示例:\n\
  .\\ScreenWord.exe --diagnose\n\
  .\\ScreenWord.exe --snapshot-window result --out .\\result.png\n\
  .\\ScreenWord.exe --render-fixture .\\fixtures\\normal.json --window result --out .\\normal.png\n\
  .\\ScreenWord.exe --log-level debug\n",
        env!("CARGO_PKG_VERSION")
    )
}

pub fn print_version() {
    println!("ScreenWord {}", env!("CARGO_PKG_VERSION"));
}

pub fn attach_console() {
    unsafe {
        use windows::Win32::System::Console::{
            AllocConsole, AttachConsole, SetConsoleOutputCP, ATTACH_PARENT_PROCESS,
        };
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            let _ = AllocConsole();
        }
        let _ = SetConsoleOutputCP(65001);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn parse_run_and_log_level() {
        let o = parse(&args(&["--log-level", "debug"])).unwrap();
        assert!(matches!(o.command, Command::Run { background: false }));
        assert_eq!(o.log_level, Level::Debug);
    }

    #[test]
    fn parse_background_start_and_quit() {
        let start = parse(&args(&["--background", "--log-level", "debug"])).unwrap();
        assert!(matches!(start.command, Command::Run { background: true }));
        assert_eq!(start.log_level, Level::Debug);
        assert!(matches!(parse(&args(&["--quit"])).unwrap().command, Command::Quit));
        assert!(parse(&args(&["--background", "--quit"])).is_err());
    }

    #[test]
    fn parse_snapshot() {
        let o = parse(&args(&[
            "--snapshot-window",
            "result",
            "--out",
            "C:\\temp\\a.png",
        ]))
        .unwrap();
        match o.command {
            Command::Snapshot { window, out } => {
                assert_eq!(window, WindowKind::Result);
                assert_eq!(out, PathBuf::from("C:\\temp\\a.png"));
            }
            _ => panic!("unexpected command"),
        }
    }

    #[test]
    fn missing_out_is_error() {
        assert!(parse(&args(&["--snapshot-window", "result"])).is_err());
    }

    #[test]
    fn combined_commands_are_rejected() {
        assert!(parse(&args(&["--diagnose", "--snapshot-window", "result"])).is_err());
    }
}
