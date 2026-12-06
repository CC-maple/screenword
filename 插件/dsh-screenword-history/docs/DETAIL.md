# ScreenWord 查词记录

在 DSH 侧栏打开一个只读面板，快速翻看 ScreenWord 的查词会话；同时给模型提供两个只读工具。

## 入口

- **侧栏**：左下角「设置」旁边的「查词记录」按钮（折叠成 rail 时只显示图标）。点开是一个从右侧滑出的面板，`Esc` 或右上角 `×` 关闭。
- **模型工具**：`screenword_sessions`（列出会话）、`screenword_history`（读取对话记录）。

## 面板能做什么

- 顶部显示模型 · 轮次 · 条数 · 输出 token · 缓存命中率 · 预估费用 · 上下文占用。
- 「正序 / 倒序」按钮切换消息顺序（最新在上或最早在上），选择会记住。
- 有多个会话时，上方出现会话切换条，圆点绿色表示 live、灰色表示 cold。
- 消息按角色分成「用户 / 助手」两类，保留原始换行的同时 `pre-wrap` 展示。
- 底部固定显示消息总数与「只读快照」。

## 为什么不会和 ScreenWord 抢锁

面板和工具都只调用 `ctx.sessionQuery` 的冷读接口（`listSessions` / `readSession`）。写句柄是内核级的独占锁，只在 `open(id, 'write')` 时持有；冷读走 `open(id, 'read')`，observes without ownership。

## 已知限制

- 只读：不能从这里给会话回话。
- 只显示已经落盘的内容，ScreenWord 正在进行的那一轮可能还没写进去。
- 在 DSH 里正常打开同一个会话仍然会拿写句柄，ScreenWord 随后连接会失败；这个面板替代不了会话页。

## 配置

| 字段 | 默认值 | 含义 |
| --- | --- | --- |
| `cwd` | 自动推导 `%LOCALAPPDATA%\Programs\ScreenWord\data` | ScreenWord 的数据目录，也是它会话的工作目录；默认留空即可自动定位，便携版或自定义目录时再通过 `cwd` 或 `SCREENWORD_DATA_DIR` 指定 |
| `listLimit` | `20` | `screenword_sessions` 默认返回条数 |
| `historyLimit` | `60` | `screenword_history` 默认显示的最新消息条数 |
| `billing.currency` | `CNY` | 费用展示币种；`USD` 时不乘汇率 |
| `billing.usdToCny` | `7.2` | 人民币展示时的汇率 |
| `billing.offPeakRatio` | `0.5` | 谷时价格占峰值的比例 |
| `billing.prices` | `deepseek-flash: [0.150065, 0.003001, 0.600262]` | 每百万 token 的 USD 峰值价：[未缓存输入, 缓存命中, 输出] |
| `billing.aliases` | `deepseek-v4.1-flash` 等 → `deepseek-flash` | 模型名归一 |
| `billing.schedule` | UTC 周一至周五 01:00–04:00、06:00–10:00 | 峰值时段；其余时间按 `offPeakRatio` 计费 |

费用按**每条回复自己的时间戳**判断峰谷后逐条累加，模型不在价目表里时不显示费用。
