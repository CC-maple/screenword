use crate::logging;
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

pub fn saved_session_id(data_dir: &Path) -> Result<Option<String>, String> {
    saved_session(data_dir).map(|session| session.map(|session| session.session_id))
}

pub fn has_saved_session(data_dir: &Path) -> Result<bool, String> {
    saved_session_id(data_dir).map(|session| session.is_some())
}

fn save_session(data_dir: &Path, session: &SavedSession) -> Result<(), String> {
    let path = session_file(data_dir);
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(session).map_err(|e| format!("编码 DSH 对话记录失败：{e}"))?;
    fs::write(&temporary, bytes)
        .and_then(|()| fs::rename(&temporary, path))
        .map_err(|e| format!("保存 DSH 对话记录失败：{e}"))
}

/// 决定本次连接要续接哪个会话：新建对话一律不续接；设置里填了绑定 ID 就优先用它；
/// 否则沿用数据目录里保存的会话。绑定模式下不读取（也不改写）`dsh-session.json`。
fn resolve_persisted(
    new: bool,
    bound: Option<&str>,
    saved: impl FnOnce() -> Result<Option<SavedSession>, String>,
) -> Result<Option<SavedSession>, String> {
    if new {
        return Ok(None);
    }
    match bound.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => Ok(Some(SavedSession { session_id: id.to_string() })),
        None => saved(),
    }
}

fn installed_dsh() -> Option<PathBuf> {
    let app = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
        .join("Programs")
        .join("DeepSeek Harness");
    let exe = app.join("DeepSeek Harness.exe");
    (exe.is_file() && app.join("resources").join("app.asar").is_file()).then_some(app)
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
    let details = error["data"]["details"].as_str().unwrap_or("").to_lowercase();
    if message.contains("no api key") || message.contains("invalid api key") {
        return "DSH 模型没有可用的 API Key。请在 DSH 的模型页面配置当前供应商的凭据。".into();
    }
    if method == "session/resume" {
        if details.contains("active write handle") || message.contains("active write handle") {
            return "绑定的 DSH 会话被 DSH 桌面端占用（即使没打开它的标签页，桌面端也会常驻最近用过的会话）。请重启 DSH 桌面端后再连接。".into();
        }
        if message.contains("cwd does not match") || details.contains("cwd does not match") {
            return "绑定的 DSH 会话工作目录不匹配，请核对绑定的会话 ID。".into();
        }
        if ["session not found", "unknown session", "invalid session"]
            .iter()
            .any(|reason| message.contains(reason))
        {
            return "保存的 DSH 对话已不可用，请在设置里主动新建对话。".into();
        }
    }
    format!("DSH {method} 返回错误（{}）。", error["code"])
}

/// 从 `session/list` 的结果里取出某个会话自己的工作目录。
fn session_workspace(list: &Value, session_id: &str) -> Option<String> {
    list["sessions"]
        .as_array()?
        .iter()
        .find(|session| session["sessionId"].as_str() == Some(session_id))
        .and_then(|session| session["cwd"].as_str())
        .filter(|cwd| !cwd.is_empty())
        .map(str::to_owned)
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
    pub fn attached_session_id(&self) -> Option<&str> {
        self.attached.as_deref()
    }

    pub fn disconnect(&mut self) {
        self.process = None;
        self.attached = None;
        self.image_capable = false;
    }

    pub fn connect(
        &mut self,
        data_dir: &Path,
        new: bool,
        bound: Option<&str>,
        timeout: Duration,
    ) -> Result<(), String> {
        let result = self.attach(data_dir, new, true, bound, Instant::now() + timeout, 0);
        if result.is_err() {
            self.disconnect();
        }
        result.map(|_| ())
    }

    pub fn lookup(
        &mut self,
        data_dir: &Path,
        bound: Option<&str>,
        text: &str,
        image: Option<&[u8]>,
        timeout: Duration,
        seq: u64,
    ) -> Result<String, String> {
        let result = self.prompt(data_dir, bound, text, image, Instant::now() + timeout, seq);
        if result.is_err() {
            self.disconnect();
        }
        result
    }

    fn attach(
        &mut self,
        data_dir: &Path,
        new: bool,
        allow_new: bool,
        bound: Option<&str>,
        deadline: Instant,
        seq: u64,
    ) -> Result<String, String> {
        let persisted = resolve_persisted(new, bound, || saved_session(data_dir))?;
        if persisted.is_none() && !allow_new {
            return Err("尚未连接 DSH，请在设置中点击「连接 DSH」。".into());
        }
        let mut cwd = std::path::absolute(data_dir).map_err(|e| format!("读取 DSH 工作目录失败：{e}"))?;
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
            if bound.is_some() {
                // 绑定的会话可能属于别的工作区，先取它自己的工作目录再 resume。
                match process.call("session/list", json!({}), deadline, |_| {}) {
                    Ok(list) => match session_workspace(&list, &saved.session_id) {
                        Some(workspace) => {
                            logging::info(seq, &format!("dsh_bound_workspace cwd={workspace}"));
                            cwd = PathBuf::from(workspace);
                        }
                        None => {
                            return Err("绑定的 DSH 会话不存在，请核对设置里的会话 ID。".to_string());
                        }
                    },
                    Err(e) => logging::info(seq, &format!("dsh_session_list_failed error={e}")),
                }
            }
            let started = Instant::now();
            process.call("session/resume", json!({
                "sessionId":saved.session_id, "cwd":cwd, "mcpServers":[]
            }), deadline, |_| {}).map_err(|e| {
                if bound.is_some() {
                    e
                } else {
                    format!("{e} 原 DSH 对话 ID 已保留，可重连或在设置里主动新建。")
                }
            })?;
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
        bound: Option<&str>,
        text: &str,
        image: Option<&[u8]>,
        deadline: Instant,
        seq: u64,
    ) -> Result<String, String> {
        let session_id = self.attach(data_dir, false, false, bound, deadline, seq)?;
        let image_capable = self.image_capable;
        let process = self.process.as_mut().expect("attached DSH connection");
        let started = Instant::now();
        let mut output = String::new();
        // 系统提示词由 acp profile 的 system-prompt 提供，这里只发待查词的内容。
        let prompt = match image {
            Some(png) if image_capable => {
                logging::info(seq, &format!("dsh_prompt_image bytes={}", png.len()));
                vec![json!({
                    "type":"image",
                    "mimeType":"image/png",
                    "data": base64::engine::general_purpose::STANDARD.encode(png),
                })]
            }
            Some(_) => return Err("当前 DSH 模型不支持图片输入。".into()),
            None if text.trim().is_empty() => return Err("未识别到文字，请重新框选。".into()),
            None => vec![json!({"type":"text","text":text})],
        };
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
        assert!(dsh.lookup(&dir, None, "test", None, Duration::from_secs(5), 0).unwrap_err().contains("尚未连接"));
        assert!(dsh.process.is_none());
    }

    #[test]
    fn bound_session_takes_precedence_over_the_saved_one() {
        let bound = resolve_persisted(false, Some(" cbb37439 "), || {
            panic!("绑定模式不应读取 dsh-session.json")
        })
        .unwrap()
        .unwrap();
        assert_eq!(bound.session_id, "cbb37439");

        let saved = resolve_persisted(false, None, || Ok(Some(SavedSession { session_id: "auto".into() })))
            .unwrap()
            .unwrap();
        assert_eq!(saved.session_id, "auto");

        assert!(resolve_persisted(true, Some("ignored"), || panic!("新建对话不应读取旧会话"))
            .unwrap()
            .is_none());
        assert!(resolve_persisted(false, Some("   "), || Ok(None)).unwrap().is_none());
    }

    #[test]
    fn finds_the_bound_sessions_own_workspace() {
        let list = json!({"sessions":[
            {"sessionId":"a","cwd":"C:\\one"},
            {"sessionId":"b","cwd":"C:\\two"}
        ]});
        assert_eq!(session_workspace(&list, "b").as_deref(), Some("C:\\two"));
        assert_eq!(session_workspace(&list, "missing"), None);
        assert_eq!(session_workspace(&json!({}), "a"), None);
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
        client.connect(&dir, false, None, timeout).unwrap();
        let session = saved_session(&dir).unwrap().unwrap().session_id;
        println!("cold_connect_ms={}", start.elapsed().as_millis());

        for word in ["adventure", "frozen ruins"] {
            let started = Instant::now();
            let result = client.lookup(&dir, None, word, None, timeout, 0).unwrap();
            assert!(!result.is_empty());
            assert_eq!(saved_session(&dir).unwrap().unwrap().session_id, session);
            println!("warm_lookup_ms={} result_chars={}", started.elapsed().as_millis(), result.chars().count());
        }

        client.disconnect();
        let started = Instant::now();
        client.connect(&dir, false, None, timeout).unwrap();
        assert_eq!(client.attached.as_deref(), Some(session.as_str()));
        println!("reconnect_resume_ms={}", started.elapsed().as_millis());
        client.disconnect();
        fs::remove_file(session_file(&dir)).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
