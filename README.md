# ScreenWord

Windows x64 轻量级截图查词与翻译工具，基于 Rust、Win32、Windows 原生 OCR 与 SQLite 构建。

## 核心功能

- **快速框选查词**
  - `Alt+W`（可在设置中自定义）：单框框选，松开鼠标立即识别并翻译。
  - `Alt+Q`：多框连续框选，点击最后一框旁的「翻译」统一提交；再按 `Alt+Q`、右键或 `Esc` 取消。
- **两种识别方式**
  - **OCR 文本**：调用 Windows 原生英文 OCR，内置中英混排智能合并——支持彩色词同行坐标重排、句首/句中乱码与异常空隙局部简体中文补识别、全选区 ≥2 汉字证据核对，以及编号/按键/百分比（如 `A-7`、`+10%`、`[Ctrl+J]`）防误替。
  - **原始截图**：跳过 OCR，直接将 PNG 截图发送给支持图片输入的多模态模型；结果浮窗只显示译文，历史记录原文占位记为 `（截图翻译）`。
- **双模型后端**
  - **OpenAI 兼容接口**：支持自定义 Base URL、API Key、模型名、推理强度与超时时间，兼容文本与图片输入。
  - **本地 DeepSeek Harness（DSH）**：通过 ACP 协议直连本地 DSH，支持自动持久化/续接会话、新建对话或绑定已有会话 ID。
- **截图持久化与一键「截图重译」**
  - 每次查词都会将选区合成为 PNG（`Alt+Q` 多选区采用透明底原位合成，仅将超过 `36px` 的纯空白通道折叠到 `36px`，不缩放任何子选区），可在「设置 → 高级」中配置「保留最近截图」数量（默认 `20` 张，保存在 `data\screenshots\`，设为 `0` 仅临时缓存），并同步记录到 SQLite 历史表（详情页支持「查看截图」）。
  - OCR 识别不准确或未识别到文字时，可直接点浮窗 `⋯` 展开区中的 **「截图重译」** 把本次原图发给大模型重译（当前已是截图翻译结果时该按钮自动置灰）。
- **原生深色界面与历史记录**
  - 采用 Google Material Design 3（M3）Dark 风格：内嵌开源 `Google Sans`（搭配 `Noto Sans SC`）、全圆角胶囊按钮、M3 胶囊分段切换条、自绘 M3 滑块与浮窗内联平滑展开操作区，设置窗透明度与查词浮窗实时同步。
  - 支持浮窗位置固定、最大宽度调节、底板透明度调节、快捷键复制（`Ctrl+C`）、系统托盘常驻与 SQLite 本地查词历史搜索。

## 构建与安装

依赖 Rust（`x86_64-pc-windows-gnu`）、MinGW-W64（`gcc`）及 Windows 英文 / 简体中文 OCR 语言包。

```bat
:: 仅编译 Release（双击即可，运行后按任意键关闭；加 --test 可顺带跑全套测试）
scripts\build.cmd

:: 编译 Release、退出旧版、更新安装版、同步桌面快捷方式并后台启动（双击即可）
scripts\publish.cmd
```

安装目录为 `%LOCALAPPDATA%\Programs\ScreenWord\`，配置、历史数据库、日志与 DSH 会话保存在该目录下的 `data\` 子目录中。

## 开发与测试

```powershell
# 编译检查
cargo check --locked

# 运行库单测、二进制单测与 OCR 样例测试
cargo test --locked --lib
cargo test --locked --bins
cargo test --locked --test ocr_fixture

# 查看命令行诊断与样例渲染参数
screenword.exe --help
```

更多架构入口、低完整性目录注意事项与 DSH 验收细节请见 [AGENTS.md](AGENTS.md)。
