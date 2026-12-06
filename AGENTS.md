# ScreenWord

Windows x64 截图查词工具。使用 Rust、Win32、Windows OCR 和 SQLite。默认模型后端是 OpenAI 兼容接口，设置中也可选择本地 DeepSeek Harness（DSH）。

## 运行和构建

- `cargo check --locked` 检查所有编译目标。
- `cargo test --locked --lib` 运行库单元测试，`cargo test --locked --bins` 运行二进制内单元测试（浮窗卡片布局等）。
- 双击或执行 `scripts\build.cmd` 编译 Release（加 `--test` 顺带运行全套测试）；双击或执行 `scripts\publish.cmd` 编译 Release、退出旧进程、更新安装版、同步桌面快捷方式并后台启动（两者结束后默认 `pause` 等待按任意键退出，传 `--no-pause` 可不暂停）。
- `screenword.exe --help` 查看诊断、样例渲染和窗口截图命令。
- `Alt+W` 单框，松手即查。按 `Alt+Q` 可以拖出多个框，点最后一框旁的「翻译」提交。再按 `Alt+Q` 或右键取消。
- 两种识别方式：
  - 「OCR 文本」内置中英混排智能合并：保留同行彩色词坐标重排、句首/句中乱码与异常空隙局部简体中文补识别、全选区 ≥2 汉字证据核对以及编号/按键/百分比保护；
  - 「原始截图」跳过 OCR 直接发送 PNG 给模型，浮窗仅显示译文、复制时仅复制译文，历史记录原文占位记为 `（截图翻译）`。
- 中文补识别使用本机的简体中文 OCR 语言包。
- 截图持久化与「截图重译」：
  - `Alt+Q` 多选区通过 `capture::encode_positioned_regions` 按透明底原位合成，仅压缩无选区经过的纯空白带（上限 `36px`），选区像素 1:1 无损；
  - 设置「高级」中的 `keep_screenshots` 控制 `data\screenshots\` 保留张数（默认 `20`，`0` 为仅临时内存缓存不落盘），文件路径同步记录到 SQLite `history.screenshot_path`（自动兼容迁移旧库）；
  - OCR 识别不准或失败时可从浮窗 `⋯` 展开区点击「截图重译」临时按原图重译（不改写全局模式，当前已是截图翻译结果时自动置灰）。
- `assets/fonts/` 下内嵌了开源 `Google Sans`（Regular / Medium，SIL OFL 1.1），通过 `include_bytes!` 编入可执行文件并在启动时由 `AddFontMemResourceEx` 加载；中文搭配 `Noto Sans SC`（回退 `Microsoft YaHei UI`）。

## 构建目录

- 本仓库所在的 `Downloads\screenword` 目录带「低完整性」标签（`icacls` 可见 `Mandatory Label\Low Mandatory Level`），`target` 和产物都继承它。带 Low 标签的 exe 启动后进程同样是 Low（IL 4096），写不了 `%USERPROFILE%\.dsh` 这类 Medium 对象，DSH 子进程会继承同一个 Low 令牌并以 `EPERM`/`EACCES` 失败。
- 用安装目录里的 exe 作为日常启动入口。
- 调试构建复用仓库的 `target/`，发布构建复用 `%LOCALAPPDATA%\ScreenWordBuild` 中的 Cargo 缓存。本机目标为 `x86_64-pc-windows-gnu`，由 WinGet 安装的 MinGW-W64（`gcc`）负责 `libsqlite3-sys` 的编译和最终链接。
- `cargo test --locked --lib` 中的 `db::tests::add_list_search_and_persist` 在 Low 目录下会因进程是 Low、写不进 `%TEMP%`（Medium）而报 `PermissionDenied`；在部分受限终端下直接运行 Low 目录的测试二进制还可能报 `0xc0000142`。这是环境问题，不是代码缺陷，可通过 `--target-dir "$env:LOCALAPPDATA\ScreenWordBuild\test-target"` 在 Medium 目录运行测试绕开。

## 安装和桌面快捷方式同步

发布脚本在安装目录的临时子目录编译。编译成功后正常退出旧进程，原子替换 `%LOCALAPPDATA%\Programs\ScreenWord\screenword.exe`，同步桌面的 `ScreenWord.lnk`，再后台启动并核对托盘注册。发布成功后清理临时目录，桌面入口始终指向安装版。

安装目录内的 `data\` 保存设置、SQLite 历史和 DSH 会话，发布时继续使用这份数据。

设置点「保存」后写入安装目录的 `data\config.json`。已安装 ScreenWord 时，各构建目录使用这份数据。调试用 `SCREENWORD_DATA_DIR` 指向独立目录。

## 代码入口

| 功能 | 入口 |
| --- | --- |
| Win32 设置、浮窗、历史/详情、截图流程与后台任务 | `src/main.rs` |
| Google M3 Dark 主题、内嵌字体加载与自绘控件（胶囊按钮、M3 分段切换条、圆角输入框、M3 滑块、暗色表头） | `src/theme.rs` |
| 半透明圆角结果浮窗渲染、内联平滑展开操作区、避让与固定位置布局 | `src/card.rs` |
| Windows OCR、同行重排、句首/句中局部中文补识别与中英混排智能合并 | `src/ocr.rs`、`src/ocr/mixed.rs` |
| 屏幕截图、多选区裁剪与 PNG 编码 | `src/capture.rs` |
| OpenAI 兼容请求 | `src/api.rs` |
| DSH ACP 子进程、会话持久化与续接 | `src/dsh.rs` |
| 后端选择、设置和数据目录 | `src/config.rs` |
| SQLite 历史 | `src/db.rs` |
| 命令行及本地诊断 | `src/cli.rs`、`src/diagnostics.rs` |
| Win32 托盘图标 | `src/tray.rs` |

## 后台调试

- 可通过 `SCREENWORD_DATA_DIR` 指定临时数据目录，使用独立的配置、日志和历史。
- `--render-fixture --window result|settings` 渲染原生预览。将 PowerShell 环境变量 `$env:SCREENWORD_FIXTURE_DPI` 分别设为 `96`、`120`、`144`，可检查 100%、125%、150% 的布局。
- `screenword.exe --background --log-level debug` 保持结果窗口隐藏。`--diagnose` 输出 JSON，`result_window_visible` 是结果窗口状态，`tray.icon_rect` 或 `tray.query_error` 是 Windows 的托盘查询结果。`--quit` 请求正常退出。
- 查 `screenword.log` 的 `tray_registration` 和 `tray_removed` 可核对图标注册和移除。
- 托盘日志出现 `last_error_hint=5` 时，核对 ScreenWord 和 Explorer 的进程完整性。低完整性的调试进程可能被 Windows 拒绝注册托盘图标。
- OCR 可用 `cargo test --test ocr_fixture` 处理固定图片。需要手工框选时，`run-test/game.ps1` 会打开带关闭按钮的小测试窗。

## DSH 验收

- 在设置中选择「本地 DSH」，点击「连接 DSH」，再保存后端设置。
- 未绑定时，会话 ID 记在应用数据目录的 `dsh-session.json`：连接使用该 ID，「新建对话」成功后才替换它，断线时保留原 ID。
- 词典指令由 DSH 侧提供：`~/.dsh/profiles/acp/cordis.patch.yml` 里 `system-prompt` 的 `personaPrefix`。`session/prompt` 只发送待查词的字词或截图，不带任何指令；「原始截图」模式下只发送 `image` 内容块，若当前 DSH 模型不支持图片输入则直接报错，不回退空文本；要改提示词就改那个 profile，不用改本程序。
- 设置里的「绑定会话 ID」留空即沿用上面的自动会话；填写后先用 `session/list` 查出该会话自己的工作目录再 `session/resume`（日志 `dsh_bound_workspace`）。「新建对话」会清空绑定并新建会话。
- 绑定会话与 DSH 桌面端互斥：同一会话同一时刻只能被一个 DSH 进程持有。桌面端会常驻最近用过的会话并持有写句柄，关掉标签页也不释放，这时连接会报 `already owned by an active write handle`；需要重启 DSH 桌面端才能让 ScreenWord 接管。
- 同一个 ACP 进程连续查词直接发送 `session/prompt`。连接重建时恢复会话。日志 `dsh_initialize_finished`、`dsh_resume_finished`、`dsh_first_text` 和 `dsh_prompt_finished` 分别记录各阶段耗时。
- `cargo test --locked --lib dsh::tests` 可在后台验证会话逻辑。真实后端验证单独运行 `cargo test --locked --lib live_connection_keeps_the_session_across_prompts_and_reconnect -- --ignored --nocapture`，会创建一个测试对话并发送两次请求。
