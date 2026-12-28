# 在 Herdr 中使用 Jcode

## 桌面版 Herdr App 与 herdr-core（`hc`）

在桌面端的终端中启动 `jcode`。Jcode 通过 OSC 7501 上报状态，Agents 列表据此识别会话。默认标签页跟随终端标题，手动命名的标签页保留原名。设置 `JCODE_HERDR_TITLE=0` 可关闭标题同步。用 `hc ls` 查看 Agent 和状态，用 `hc get <地址>` 查看 `title`。下文的侧栏 TOML 仅适用于 Herdr TUI。

在 Herdr App 中，第一个可见的 Worker 会在主会话所在的工作区新建后台标签 `Workers · 会话名 · ID 后缀`。Herdr 会把同一主会话的后续 Worker 横向并排放在这个标签里。同一项目的不同主会话各用一个标签。请保留自动生成的标签名，方便 Jcode 识别并复用。显式使用无头模式时不会打开标签。

Jcode 通过 `hc` 将可见 Worker 注册为主会话的子终端。Worker 完成或等待操作时，Herdr 仍显示状态，但不响铃或弹窗。主会话保留原有提醒。已有 Jcode 布局可运行 `python scripts/herdr-app/install.py --update-agents` 更新侧栏，保留紧凑的 Worker 行样式。

在仓库根目录运行 `python scripts/herdr-app/install.py`，将 `main` 布局复制为 `jcode`。切换到 `jcode` 使用面板，切回 `main` 恢复原布局。

- 单列浮窗默认可见，点击右上角按钮可显示或隐藏。浮窗只显示子智能体。进入有成员的会话时默认展开，点击标题可切换展开和收起。用 `/workers on` 打开子智能体列表，用 `/workers off` 收起。
- `Timeline` 和 `Context` 标签与 `Files`、`Changes` 并列。默认按 `Alt+X` 切换 Timeline，按 `Alt+M` 切换右栏。
- 点击加号可选择 Jcode。标签页和 Agents 列表显示动物图标和任务名，暂无任务名时显示「新会话」。

已有布局可运行 `python scripts/herdr-app/install.py --update-tree` 更新会话树。配合新版 Jcode，在空输入框双按 Esc 或输入 `/tree` 打开右栏。回复期间「实时 · 只读」显示本轮最近 128 个事件的预览，每条最多取前 180 个字符，约每秒更新一次。回复结束后自动切回正式记录，才可回溯、切换或删除分支。上滚、选中历史事件或搜索时暂停跟随，退出搜索后点击「定位当前」可恢复。关闭或切走后停止续约，客户端在 7 秒内停止生成实时预览。事件摘录和分片保存在本机 `~/.jcode/herdr-panels/`。

已有 `jcode` 布局可运行 `python scripts/herdr-app/install.py --update-documents` 添加「文档」页签，并使用支持此功能的 Jcode 客户端。`panel` 和 `side_panel` 打开的 Markdown 会显示在 Herdr 右栏。点击标题可切换文档，文档聚焦时按 `Alt+M` 可开关该页签。普通内容更新会保留手选页，也不会重新打开已关闭的右栏。

客户端运行时，文档标题和正文写入本机 `~/.jcode/herdr-panels/<终端编号>.documents.json`。删除 `~/.jcode/herdr-panels/documents` 可恢复终端内查看。PDF、交互式终端页面、SSH 会话和快照超过 Herdr 1 MiB 上限的文档仍在终端中显示。

已有布局可运行 `python scripts/herdr-app/install.py --update-panel` 更新 Timeline 和 Context。

- 在 Context 点击图例或色带切换来源。色块面积表示当前图内的估算用量。点击工具结果色块可在下方查看命令或参数和输出。对话色块按用户、助手显示可见正文。用「较早」「较新」切换记录，用「下一段」阅读长内容。仅按需读取已保存的活动消息，切换会话时清除正文。仅有统计的来源不提供正文。来源按已保存内容估算，同一会话内两次统计至少间隔 30 秒，缓存率取最近请求的缓存读取量与输入量之比。
- 摘要图最多展示最近 24 个脱敏预览，每块上限 4096 字节。点击「历史摘要」标题可按时间查看，点击消息范围可读取对应可见对话。完整摘要用量可能高于可见预览合计。
- 点击 Context 标题收起或展开占用图。

面板仅支持本机默认的 `JCODE_HOME`。客户端快照包含任务名、模型、上下文和成员活动，仅保存在本机。要停用客户端快照，请删除 `~/.jcode/herdr-panels/enabled`。

## 终端版 Herdr TUI（`herdr`）

在 Herdr 的终端中运行 `jcode` 即可，无需配置侧栏。在 Herdr 侧栏的 Agents 列表查看会话。Jcode 默认在编辑时保持聊天阅读位置，按 `Alt+S` 可切换输入滚动锁。Jcode 会上报空闲（`idle`）、工作中（`working`）或等待授权（`blocked`）等状态。

有会话标题时，Jcode 将 `title` 设为会话标题，将 `display_agent` 设为 `Jcode · 会话标题`，供侧栏的 `agent` 字段显示。这是展示信息，不会重命名工作区或标签页。

通过 Herdr 启动可见的 swarm 成员时，Jcode 在当前工作区新建标签页（Tab），保持当前标签页的焦点。默认配置 `inline` 在 Herdr 内按 `auto` 处理，显式指定的单次 `inline`、`headless` 或全局 `headless` 仍然生效。若提示无法确认启动结果，先检查新标签页再重试，以免重复启动。自定义的 `[terminal].spawn_hook` 优先于内置启动方式。

## 标题和通知

按需在启动 Jcode 前设置环境变量。

- `JCODE_HERDR_TITLE=0` 不向 Herdr 展示会话标题，仍上报状态。
- `JCODE_HERDR_NOTIFICATIONS=both` 保留 Jcode 自身的回合完成通知，仍遵循 Jcode 的通知设置。默认在状态上报正常时只由 Herdr 通知，避免重复提醒。

## 自定义侧栏信息

如果还想查看任务进度、swarm 和上下文用量，可将以下内容合并到 Herdr 配置中。**这会改变所有 agent 的侧栏布局**，不只影响 Jcode。已有 `[ui.sidebar.agents]` 时只替换 `rows`。

```toml
[ui.sidebar.agents]
rows = [["state_icon", "machine", "workspace", "tab"], ["agent"], ["state_text", "$jcode_progress", "$jcode_swarm", "$jcode_ctx"]]
```

`$jcode_progress` 表示已完成任务数和任务总数，`$jcode_swarm` 表示活跃成员数和成员总数。还可选用 `$jcode_title`、`$jcode_model`、`$jcode_provider`、`$jcode_effort`、`$jcode_bg`、`$jcode_compaction`、`$jcode_diff`。

Herdr 0.9.5 已验证能加载上述配置。该版本不将 `jcode` 识别为规范 agent ID，使用 `rows_by_agent.jcode` 会报 `unknown canonical agent id`。`display_agent` 只是显示名称，不能用于注册 ID。

Herdr 0.9.2 之前的版本可能拒绝带恢复命令的状态上报。遇到该参数错误时，Jcode 会去掉恢复命令重试。需要手动恢复时，运行 `jcode --resume <会话 ID>`。
