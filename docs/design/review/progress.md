# P0 静态审查 · Timeline 与 Context

范围为 Herdr 桌面面板、TUI 本地与远程命令及相关数据读取。除下述模拟分片实验外，结论来自静态审查。测试运行范围见[总评](../interaction-review.md)。

## Timeline｜查看进度与回看

**现有路径与差异**

- TUI 输入 `/timeline` 切换，`live` 看实时进度，`reports` 查报告，`agents` 看工作成员。见 [handle_todos_view_command](../../../crates/jcode-tui/src/tui/app/todos_view.rs) 和 [journal_command](../../../crates/jcode-tui/src/tui/app/timeline_journal.rs)。Herdr 接受请求时，`expand`、`live` 映射为显示，`collapse` 映射为隐藏并提前返回。纯 TUI 的 `collapse` 保留启用状态并收起内容，`live` 显式切回实时视图。
- Herdr 选中本地标签后打开 Timeline，可筛任务、回看节点、引用讨论。查看历史时，[prepareTimeline、timeline](../../../scripts/herdr-app/timeline.js) 用 `readingFeed` 和 `frozen` 保留阅读位置，版本回退会清理部分阅读状态。[Panel.refresh、leaveTimeline](../../../scripts/herdr-app/panel.js) 每秒检查，隐藏或非活动时跳过 Timeline 读取，按会话保留至多 32 份选择状态。分片复用要求地址、会话和版本匹配且已有节点。

**测试证据**　[远程 TUI](../../../crates/jcode-tui/src/tui/app/tests/todo_card_remote.rs) 的 `timeline_only_shows_public_nodes_and_clears_on_session_reset` 覆盖公开节点和重置，`timeline_renders_remote_plan_and_follows_until_manual_scroll` 覆盖手动滚动。[桌面测试](../../../scripts/herdr-app/timeline.test.mjs) 的 `thread, quote and question use stable session and node even after a refresh` 检查刷新后的引用目标。它们分别约束传输后的显示和阅读交互，不能据此认定桌面命令转发已覆盖。

## Context｜从占用下钻到记录

**现有路径与差异**

- TUI 的 `/context` 帮助列出提示组成、压缩、运行时、队列及任务等快照内容，远程端映射到 `context` 运行时命令。见 [command_help](../../../crates/jcode-tui/src/tui/app/input_help.rs) 和 [ssh_runtime_command](../../../crates/jcode-tui/src/tui/app/remote/key_handling_runtime_commands.rs)。
- Herdr 点[浮窗上下文卡片](../../../scripts/herdr-app/float.js) 的标题或用量条打开面板。点[Panel.render](../../../scripts/herdr-app/panel.js) 中的 Context 标题折叠，展开后点图例或色条选来源，再选可读条目。[usage、loadEntry](../../../scripts/herdr-app/context.js) 按需调用 `jcode.exe session context-entry`，仅当前条目响应触发刷新。[CLI run](../../../src/cli/commands/context_entry.rs) 对传入范围核对压缩起点和消息上界，对正文调用 `redact_preview_secrets`。
- [Projection::capture、Composition::attach、compose](../../../crates/jcode-tui/src/tui/app/herdr_panels/context.rs) 区分最近一次请求的 `cache` 和会话累计 `sessionCache`。浮窗显示累计值并有提示，面板 `capacity` 和折叠态 `context` 显示前者。来源按字符估算，已压缩部分单列摘要。同会话版本变化或重试距上次检查至少 30 秒才重算来源，切会话立即重算。面板每秒轮询不代表来源每秒更新。

**测试证据**　[聚合单测](../../../crates/jcode-tui/src/tui/app/herdr_panels/context.rs) 的 `session_cache_weights_history_and_live_prompts`、`legacy_summary_excludes_covered_results_and_groups_live_tools` 分别检查累计权重和压缩去重。[浮窗测试](../../../scripts/herdr-app/float.test.cjs) 的 `folding and commit expansion stay local, session cache changes refresh` 检查累计值变化、零值与缺失值，未在该用例中核对展开面板口径。

## 优先修正与验收（建议，未执行）

1. **先隔离 Timeline 旧数据。** `Panel.refresh` 读分片失败时直接返回，`render` 按地址判断旧数据能否显示。模拟固定地址 t1，先载入会话 A 的内联节点，再提供会话 B 的元数据（version 为字符串 2，parts 为 1）。让 readTextFile 首轮返回空，次轮返回 B 的节点。每轮等待 refresh 完成后调用 render，记录传给 timeline 的 data.context.session，实测依次为 A、A、B。中间一帧应显示 B 的加载态。实验使用真实 Panel 和模拟渲染出口，未测试窗口像素或实际发信。建议收到新会话标识即隔离旧视图，保留同会话阅读快照及分片校验。验收时在 A 打开引用草稿，同地址切 B 并暂缺一片，确认不显示或发送 A 的引用。补齐后只显示 B，切回 A 再核对草稿归属。
2. **明确 Timeline 命令意图。** 显示面板可能无法退出历史阅读。建议转发 `live` 时保留切回实时的意图，面板独立管理阅读位置，避免 TUI 再维护一份桌面展开状态。验收时分别在纯 TUI 和 Herdr 回看旧报告，执行 `/timeline live` 后追加事件，均应看到当前目标的新事件。普通隐藏再打开仍可恢复阅读位置。
3. **标明 Context 时间范围。** 两种命中率和延迟更新的估算容易被当成同一时点的数据。建议浮窗标“会话累计”，面板两态标“最近请求”，来源标“估算”及更新时间，沿用发布端聚合。验收时给出累计 80%、最近 20%，核对浮窗、展开和折叠。再将最近值依次改为零和缺失，应分别显示零与 `—`。追加工具结果后，核对重算前时间不变、满 30 秒后下一次有效发布更新来源。
4. **保留 Context 明细读取边界。** 首次读取可不带范围，之后若压缩发生变化，重试旧范围可能持续失败。建议失效时提示重新选择并清空旧分页。验收时读首屏、触发压缩改变覆盖数、用原范围翻页，应拒绝旧范围。重新选取可读记录后切换条目，迟到响应不得覆盖新选择，预览仍需脱敏。

**测试取舍**　同一组命令别名可用表驱动验证映射，跨端只补一次真实转发与恢复流程。聚合计算留在 Rust 单测，桌面复用同一快照验证字段选择与交互，避免逐端重写公式断言。会话切换、缺片恢复和范围失效各有独立失败条件，应分别保留。
