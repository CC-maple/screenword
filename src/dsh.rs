use crate::{config::DEFAULT_SYSTEM_PROMPT, logging};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

#[derive(Serialize, Deserialize)]
struct SavedSession {
    session_id: String,
}

fn session_file(data_dir: &Path) -> PathBuf {
    data_dir.join("dsh-session.json")
}

fn saved_session(data_dir: &Path) -> Result<Option<SavedSession>, String> {
    match fs::read(session_file(data_dir)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| "DSH 对话记录无法读取，请在设置中主动新建对话。".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("读取 DSH 对话记录失败：{e}")),
    }
}

pub fn has_saved_session(data_dir: &Path) -> Result<bool, String> {
    saved_session(data_dir).map(|s| s.is_some())
}

fn save_session(data_dir: &Path, session: &SavedSession) -> Result<(), String> {
    let path = session_file(data_dir);
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(session).map_err(|e| format!("编码 DSH 对话记录失败：{e}"))?;
    fs::write(&temporary, bytes)
        .and_then(|()| fs::rename(&temporary, path))
        .map_err(|e| format!("保存 DSH 对话记录失败：{e}"))
}

// 一个目录是不是完整的 DSH 桌面端安装。
fn is_dsh_app(app: &Path) -> bool {
    app.join("DeepSeek Harness.exe").is_file() && app.join("resources").join("app.asar").is_file()
}

fn installed_dsh() -> Option<PathBuf> {
    let default = std::env::var_os("LOCALAPPDATA")
        .map(|dir| PathBuf::from(dir).join("Programs").join("DeepSeek Harness"));
    default.into_iter().chain(registered_dsh()).find(|app| is_dsh_app(app))
}

// DSH 可以装到任意目录，安装器把位置写进卸载注册表；默认路径找不到时再查注册表。
fn registered_dsh() -> Vec<PathBuf> {
    let mut found = Vec::new();
    unsafe {
        let uninstall = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall");
        for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let mut list = HKEY::default();
            if RegOpenKeyExW(root, uninstall, 0, KEY_READ, &mut list) != ERROR_SUCCESS {
                continue;
            }
            let mut index = 0u32;
            loop {
                let mut name = [0u16; 256];
                let mut len = name.len() as u32;
                if RegEnumKeyExW(
                    list,
                    index,
                    PWSTR(name.as_mut_ptr()),
                    &mut len,
                    None,
                    PWSTR::null(),
                    None,
                    None,
                ) != ERROR_SUCCESS
                {
                    break;
                }
                index += 1;
                let sub: Vec<u16> =
                    name[..len as usize].iter().copied().chain(std::iter::once(0)).collect();
                let mut entry = HKEY::default();
                if RegOpenKeyExW(list, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut entry) != ERROR_SUCCESS {
                    continue;
                }
                let display = reg_text(entry, "DisplayName");
                let location = reg_text(entry, "InstallLocation");
                let _ = RegCloseKey(entry);
                let is_dsh = display
                    .map(|name| name.to_ascii_lowercase().contains("deepseek harness"))
                    .unwrap_or(false);
                if is_dsh {
                    if let Some(dir) = location {
                        let dir = dir.trim();
                        if !dir.is_empty() {
                            found.push(PathBuf::from(dir));
                        }
                    }
                }
            }
            let _ = RegCloseKey(list);
        }
    }
    found
}

// 读注册表里的 REG_SZ 字符串值。
fn reg_text(key: HKEY, name: &str) -> Option<String> {
    unsafe {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let value = PCWSTR(wide.as_ptr());
        let mut size = 0u32;
        if RegQueryValueExW(key, value, None, None, None, Some(&mut size)) != ERROR_SUCCESS
            || !(2..=1024).contains(&size)
        {
            return None;
        }
        let mut buffer = vec![0u8; size as usize];
        let mut kind = REG_VALUE_TYPE(0);
        if RegQueryValueExW(
            key,
            value,
            None,
            Some(&mut kind),
            Some(buffer.as_mut_ptr()),
            Some(&mut size),
        ) != ERROR_SUCCESS
            || kind != REG_SZ
        {
            return None;
        }
        buffer.truncate(size as usize);
        // REG_SZ 按 UTF-16 存，结尾可能带一个 0。
        let units: Vec<u16> =
            buffer.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        let len = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
        Some(String::from_utf16_lossy(&units[..len]))
    }
}

pub fn launcher_detected() -> bool {
    installed_dsh().is_some() || dsh_on_path().is_some()
}

fn dsh_on_path() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .flat_map(|dir| [dir.join("dsh.exe"), dir.join("dsh.cmd")])
        .find(|path| path.is_file())
}

fn command() -> Result<Command, String> {
    let mut program = if let Some(app) = installed_dsh() {
        let mut child = Command::new(app.join("DeepSeek Harness.exe"));
        child
            .env("ELECTRON_RUN_AS_NODE", "1")
            .arg("--expose-internals")
            .arg(app.join("resources/app.asar/dsh/node_modules/@deepseek-ai/dsh-desktop-host/lib/cli.js"));
        child
    } else if let Some(path) = dsh_on_path() {
        Command::new(path)
    } else {
        return Err("找不到本地 DeepSeek Harness 或 PATH 中的 dsh。".into());
    };
    program.args(["--profile", "acp"]);
    Ok(program)
}

struct AcpProcess {
    child: Child,
    input: ChildStdin,
    output: Receiver<Frame>,
    issue: Option<&'static str>,
    next_id: u64,
}

enum Frame {
    Message(Value),
    StartupIssue(&'static str),
}

fn rpc_error(method: &str, error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("").to_lowercase();
    if message.contains("no api key") || message.contains("invalid api key") {
        return "DSH 模型没有可用的 API Key。请在 DSH 的模型页面配置当前供应商的凭据。".into();
    }
    if method == "session/resume"
        && ["session not found", "unknown session", "invalid session"]
            .iter()
            .any(|reason| message.contains(reason))
    {
        return "保存的 DSH 对话已不可用，请在设置里主动新建对话。".into();
    }
    format!("DSH {method} 返回错误（{}）。", error["code"])
}

impl AcpProcess {
    fn start(cwd: &Path) -> Result<Self, String> {
        let mut child = command()?
            .current_dir(cwd)
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("启动本地 DSH 失败：{e}"))?;
        let input = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let (sender, output) = mpsc::channel();
        let errors = sender.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let issue = if line.contains("EPERM") || line.contains("EACCES") {
                    Some("DSH 没有权限读取或写入本机 ACP 配置。已保留原对话。")
                } else if line.contains("MODULE_NOT_FOUND") {
                    Some("DSH 的 ACP 启动组件缺失。已保留原对话。")
                } else {
                    None
                };
                if let Some(issue) = issue {
                    if errors.send(Frame::StartupIssue(issue)).is_err() {
                        break;
                    }
                }
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(message) = serde_json::from_str(&line) {
                    if sender.send(Frame::Message(message)).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(Self { child, input, output, issue: None, next_id: 1 })
    }

    fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn send(&mut self, message: Value) -> Result<(), String> {
        writeln!(self.input, "{message}")
            .and_then(|()| self.input.flush())
            .map_err(|_| "DSH 连接已断开，已保留原对话。".into())
    }

    fn call(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
        mut update: impl FnMut(&Value),
    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))?;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("DSH {method} 超时，已保留原对话。"));
            }
            let frame = self.output.recv_timeout(remaining).map_err(|e| match e {
                RecvTimeoutError::Timeout => format!("DSH {method} 超时，已保留原对话。"),
                RecvTimeoutError::Disconnected => self.issue.unwrap_or("DSH 连接已断开，已保留原对话。").into(),
            })?;
            let message = match frame {
                Frame::Message(message) => message,
                Frame::StartupIssue(issue) => {
                    self.issue = Some(issue);
                    continue;
                }
            };
            match (message["method"].as_str(), message.get("id")) {
                (Some("session/request_permission"), Some(request_id)) => {
                    self.send(json!({"jsonrpc":"2.0", "id":request_id, "result":{"outcome":{"outcome":"cancelled"}}}))?;
                }
                (Some(_), Some(request_id)) => {
                    self.send(json!({"jsonrpc":"2.0", "id":request_id, "error":{"code":-32601, "message":"Client operation unavailable"}}))?;
                }
                (Some("session/update"), None) => update(&message["params"]),
                (None, Some(response_id)) if response_id.as_u64() == Some(id) => {
                    if let Some(error) = message.get("error") {
                        return Err(rpc_error(method, error));
                    }
                    return message.get("result").cloned().ok_or_else(|| format!("DSH {method} 返回格式无效。"));
                }
                _ => {}
            }
        }
    }
}

impl Drop for AcpProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub struct Connection {
    process: Option<AcpProcess>,
    attached: Option<String>,
    image_capable: bool,
}

impl Connection {
    pub fn disconnect(&mut self) {
        self.process = None;
        self.attached = None;
        self.image_capable = false;
    }

    pub fn connect(&mut self, data_dir: &Path, new: bool, timeout: Duration) -> Result<(), String> {
        let result = self.attach(data_dir, new, true, Instant::now() + timeout, 0);
        if result.is_err() {
            self.disconnect();
        }
        result.map(|_| ())
    }

    pub fn lookup(
        &mut self,
        data_dir: &Path,
        text: &str,
        image: Option<&[u8]>,
        timeout: Duration,
        seq: u64,
    ) -> Result<String, String> {
        let result = self.prompt(data_dir, text, image, Instant::now() + timeout, seq);
        if result.is_err() {
            self.disconnect();
        }
        result
    }

    fn attach(&mut self, data_dir: &Path, new: bool, allow_new: bool, deadline: Instant, seq: u64) -> Result<String, String> {
        let persisted = if new { None } else { saved_session(data_dir)? };
        if persisted.is_none() && !allow_new {
            return Err("尚未连接 DSH，请在设置中点击「连接 DSH」。".into());
        }
        let cwd = std::path::absolute(data_dir).map_err(|e| format!("读取 DSH 工作目录失败：{e}"))?;
        if !self.process.as_mut().is_some_and(AcpProcess::running) {
            self.disconnect();
            let started = Instant::now();
            let mut process = AcpProcess::start(&cwd)?;
            let response = process.call("initialize", json!({
                "protocolVersion":1,
                "clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false},
                "clientInfo":{"name":"ScreenWord","version":env!("CARGO_PKG_VERSION")}
            }), deadline, |_| {})?;
            if response["protocolVersion"].as_u64() != Some(1)
                || response["agentCapabilities"]["sessionCapabilities"].get("resume").is_none()
            {
                return Err("本地 DSH 未提供兼容的 ACP 1 会话恢复接口。".into());
            }
            let image_capable = response["agentCapabilities"]["promptCapabilities"]["image"]
                .as_bool()
                .unwrap_or(false);
            logging::info(
                seq,
                &format!(
                    "dsh_initialize_finished elapsed_ms={} image={image_capable}",
                    started.elapsed().as_millis()
                ),
            );
            self.process = Some(process);
            self.image_capable = image_capable;
        }
        let process = self.process.as_mut().expect("initialized DSH connection");
        if let Some(saved) = persisted {
            if self.attached.as_deref() == Some(saved.session_id.as_str()) {
                logging::debug(seq, "dsh_live_session_reused");
                return Ok(saved.session_id);
            }
            let started = Instant::now();
            process.call("session/resume", json!({
                "sessionId":saved.session_id, "cwd":cwd, "mcpServers":[]
            }), deadline, |_| {}).map_err(|e| format!("{e} 原 DSH 对话 ID 已保留，可重连或在设置里主动新建。"))?;
            logging::info(seq, &format!("dsh_resume_finished elapsed_ms={}", started.elapsed().as_millis()));
            self.attached = Some(saved.session_id.clone());
            return Ok(saved.session_id);
        }
        let started = Instant::now();
        let value = process.call("session/new", json!({"cwd":cwd,"mcpServers":[]}), deadline, |_| {})?;
        let session_id = value["sessionId"].as_str().filter(|id| !id.is_empty())
            .ok_or_else(|| "DSH 没有返回新对话 ID。".to_string())?.to_owned();
        save_session(data_dir, &SavedSession { session_id: session_id.clone() })?;
        self.attached = Some(session_id.clone());
        logging::info(seq, &format!("dsh_new_finished elapsed_ms={}", started.elapsed().as_millis()));
        Ok(session_id)
    }

    fn prompt(
        &mut self,
        data_dir: &Path,
        text: &str,
        image: Option<&[u8]>,
        deadline: Instant,
        seq: u64,
    ) -> Result<String, String> {
        let session_id = self.attach(data_dir, false, false, deadline, seq)?;
        let image_capable = self.image_capable;
        let process = self.process.as_mut().expect("attached DSH connection");
        let started = Instant::now();
        let mut output = String::new();
        let image = match image {
            Some(png) if image_capable => Some(png),
            Some(_) => {
                logging::info(seq, "dsh_image_unsupported_falls_back_to_text");
                None
            }
            None => None,
        };
        let text = if image.is_some() {
            format!("{DEFAULT_SYSTEM_PROMPT}\n\n输入是截图，请识别其中的文字并按要求输出。\n\n{text}")
        } else {
            format!("{DEFAULT_SYSTEM_PROMPT}\n\n{text}")
        };
        let mut prompt = vec![json!({"type":"text","text":text})];
        if let Some(png) = image {
            logging::info(seq, &format!("dsh_prompt_image bytes={}", png.len()));
            prompt.push(json!({
                "type":"image",
                "mimeType":"image/png",
                "data": base64::engine::general_purpose::STANDARD.encode(png),
            }));
        }
        let response = process.call("session/prompt", json!({
            "sessionId":session_id,
            "prompt":prompt,
        }), deadline, |params| {
            if let Some(chunk) = assistant_text(params, &session_id) {
                if output.is_empty() && !chunk.is_empty() {
                    logging::info(seq, &format!("dsh_first_text elapsed_ms={}", started.elapsed().as_millis()));
                }
                output.push_str(chunk);
            }
        })?;
        logging::info(seq, &format!("dsh_prompt_finished elapsed_ms={}", started.elapsed().as_millis()));
        if response["stopReason"].as_str() == Some("cancelled") || output.trim().is_empty() {
            return Err("DSH 没有返回查词结果。".into());
        }
        Ok(output.trim().to_owned())
    }
}

fn assistant_text<'a>(params: &'a Value, session_id: &str) -> Option<&'a str> {
    (params["sessionId"].as_str() == Some(session_id)
        && params["update"]["sessionUpdate"].as_str() == Some("agent_message_chunk")
        && params["update"]["content"]["type"].as_str() == Some("text"))
        .then(|| params["update"]["content"]["text"].as_str())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_selected_sessions_answer() {
        let make = |id, kind| json!({"sessionId":id,"update":{"sessionUpdate":kind,"content":{"type":"text","text":"释义"}}});
        assert_eq!(assistant_text(&make("s1", "agent_message_chunk"), "s1"), Some("释义"));
        assert_eq!(assistant_text(&make("s2", "agent_message_chunk"), "s1"), None);
        assert_eq!(assistant_text(&make("s1", "agent_thought_chunk"), "s1"), None);
    }

    #[test]
    fn reports_missing_dsh_credentials_without_including_the_raw_error() {
        let error = json!({"code":-32603,"message":"no API key for provider route deepseek-official"});
        let message = rpc_error("session/prompt", &error);
        assert!(message.contains("模型页面"));
        assert!(!message.contains("deepseek-official"));
    }

    #[test]
    fn lookup_without_a_session_does_not_start_dsh() {
        let mut dsh = Connection::default();
        let dir = std::env::temp_dir().join(format!("screenword-unused-dsh-{}", std::process::id()));
        assert!(dsh.lookup(&dir, "test", None, Duration::from_secs(5), 0).unwrap_err().contains("尚未连接"));
        assert!(dsh.process.is_none());
    }

    #[test]
    fn session_id_is_replaced_only_by_saving_a_new_id() {
        let dir = Path::new(".tmp").join(format!("screenword-dsh-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let first = SavedSession { session_id: "old".into() };
        save_session(&dir, &first).unwrap();
        let mut client = Connection::default();
        client.disconnect();
        assert_eq!(saved_session(&dir).unwrap().unwrap().session_id, "old");
        save_session(&dir, &SavedSession { session_id: "new".into() }).unwrap();
        assert_eq!(saved_session(&dir).unwrap().unwrap().session_id, "new");
        fs::remove_file(session_file(&dir)).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    #[ignore = "creates one local DSH test session and sends two prompts"]
    fn live_connection_keeps_the_session_across_prompts_and_reconnect() {
        let dir = Path::new(".tmp").join(format!("screenword-live-dsh-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let timeout = Duration::from_secs(120);
        let mut client = Connection::default();
        let start = Instant::now();
        client.connect(&dir, false, timeout).unwrap();
        let session = saved_session(&dir).unwrap().unwrap().session_id;
        println!("cold_connect_ms={}", start.elapsed().as_millis());

        for word in ["adventure", "frozen ruins"] {
            let started = Instant::now();
            let result = client.lookup(&dir, word, None, timeout, 0).unwrap();
            assert!(!result.is_empty());
            assert_eq!(saved_session(&dir).unwrap().unwrap().session_id, session);
            println!("warm_lookup_ms={} result_chars={}", started.elapsed().as_millis(), result.chars().count());
        }

        client.disconnect();
        let started = Instant::now();
        client.connect(&dir, false, timeout).unwrap();
        assert_eq!(client.attached.as_deref(), Some(session.as_str()));
        println!("reconnect_resume_ms={}", started.elapsed().as_millis());
        client.disconnect();
        fs::remove_file(session_file(&dir)).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn only_a_complete_install_directory_is_accepted() {
        let dir = Path::new(".tmp").join(format!("screenword-dsh-app-{}", std::process::id()));
        fs::create_dir_all(dir.join("resources")).unwrap();
        assert!(!is_dsh_app(&dir));
        fs::write(dir.join("DeepSeek Harness.exe"), b"").unwrap();
        assert!(!is_dsh_app(&dir));
        fs::write(dir.join("resources").join("app.asar"), b"").unwrap();
        assert!(is_dsh_app(&dir));
        fs::remove_file(dir.join("resources").join("app.asar")).unwrap();
        fs::remove_file(dir.join("DeepSeek Harness.exe")).unwrap();
        fs::remove_dir(dir.join("resources")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
