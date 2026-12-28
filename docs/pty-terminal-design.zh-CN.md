# Jcode 常驻终端与 Herdr 分屏设计

## Windows 预览版

Windows 在 PATH 中有 PowerShell 7 (`pwsh.exe`) 时默认启用。Herdr 内由 Core 托管，需要 `hc`，分屏还需 `herdr-app`。没有 Herdr 时 Jcode 通过本地独立进程持有 ConPTY。在 `$JCODE_HOME/config.toml`（默认 `~/.jcode/config.toml`）添加以下配置，使用包含此改动的构建新建会话。

```toml
[terminal.pty]
enabled = true
layout = "workers"
```

设置 `enabled = false` 可恢复原工具。`workers` 复用协调会话的 Workers 分组，`separate` 创建 Terminals 分组，`hidden` 不自动开窗。模型原本同时可用本机 `bash` 和 `bg` 时，工具列表改为 `terminal`。旧工具仍可处理历史请求。远程执行、受管沙箱和非 Windows 会话保留原工具。

| 操作 | 当前行为 |
|---|---|
| `run` | `command` 使用 PowerShell，所有操作都需要 `intent`。按会话和初始工作目录串行，`wait_ms=0` 立即移交，默认取自动后台预算。等待到期后返回原 `task_id`。 |
| `input` | `task_id` 和 `text`，只向当前运行任务提交一行并回车。 |
| `read` | 用 `task_id` 读取正在运行的命令屏幕或完成时保存的输出。 |
| `wait` | `task_id` 或 `task_ids`，沿用 `max_wait_seconds`、`wait_mode` 等后台工具参数。 |
| `list` | 列出当前会话后台任务，包括非终端任务。 |
| `cancel` | 指定 `task_id`。取消 PTY 任务会终止整台 Shell，下一条命令使用新终端，临时环境丢失。 |

宿主持有进程。`terminal.ps1` 在同一作用域执行脚本，命令正文通过本地临时文件提交。Jcode 按任务读取原子写入的完成回执，按屏幕标记截取输出。`$JCODE_HOME/pty` 存放驱动、实例映射和回执。`BackgroundTaskManager` 的 detached 记录负责等待、通知和重载后恢复。不可通过静默推断成功。命令结束时输出最多读取约 2000 行，重绘、清屏和全屏应用可能造成文本缺失。

Herdr 查看器在运行中的任务上按 `F6` 或直接打字接管，按回车提交一行，`Esc` 丢弃未发送输入并交还，再按 `Esc` 关闭。接管期间阻止模型输入、取消和读取实时屏幕。提交人工输入后，该命令的完整输出不会发给模型。终端自身可能回显输入，后续命令仍可访问同一个 Shell 的状态。关闭 pane 释放控制权，保留后台进程。在本地还可使用 `jcode __pty-view <task_id>` 打开查看器。暂不支持全屏程序逐键接管、自动回收空闲 Shell 或同一初始目录下的多终端并行。通用危险命令检查额外处理常见 PowerShell 删除别名，不能替代执行隔离。仅用于受信任的本地工作区。

以下为原始方案与参考资料，包含未来设想。上方列出的接口与配置是预览版支持的范围。

## 用户体验

以 Duck 会话正在改代码、Giraffe 在跑测试为例。第一次需要命令行时创建一个常驻终端。后续命令在空闲终端中继续执行，保留工作目录、环境变量和命令历史。短命令直接返回，长命令在同一终端继续跑。用户可以看实时输出、接管输入、隐藏面板，或明确停止命令。

默认复用当前协调会话在同一 Herdr space 的 Workers 页签。没有 worker 时也可先创建该页签。分栏布局可配置为两个独立 tab，均在后台打开，主对话不分屏、不切焦点。

```text
合并模式   [ Duck ]  [ Workers · duck · … ]
                    ┌──────────────────┬──────────────────┐
                    │ Giraffe · worker │ Duck · pwsh      │
                    │                  ├──────────────────┤
                    │                  │ Giraffe · tests  │
                    └──────────────────┴──────────────────┘

分开模式   [ Duck ]  [ Workers · duck · … ]  [ Terminals · duck · … ]
                    ┌──────────────────┐    ┌──────────┬───────────┐
                    │ Giraffe · worker │    │ Duck     │ Giraffe   │
                    │                  │    │ pwsh     │ tests     │
                    └──────────────────┘    └──────────┴───────────┘
```

布局图表示分组，实际分割方向沿用现有均衡分屏。两种模式均按协调会话分组，主代理与每个 worker 各自拥有终端。相同项目下不同会话互不复用。显式 headless worker 默认不打开 pane。

## 参考实现与取舍

DSH 指 DeepSeek Harness 官方仓库，核对版本为 [`a27af8b`](https://github.com/deepseek-ai/deepseek-harness/tree/a27af8b2726eccfcbdbffc1c79b5100248bb81bc)。以下是可组合的不同插件，不能把它们当成一条默认调用链。

| 参考 | 实际做法 | Jcode 的取舍 |
|---|---|---|
| [DSH 常驻 Bash](https://github.com/deepseek-ai/deepseek-harness/blob/a27af8b2726eccfcbdbffc1c79b5100248bb81bc/packages/shell/tool-bash-persistent/src/index.ts) | 每个 Agent 一个串行 Bash。将多行命令转义成一行，在当前 shell 中执行，用每次生成的起止标记和 `$?` 提取结果。取消、超时或退出会重置 shell。 | 借用每个 Agent 的默认终端和命令边界。PowerShell 要有自己的适配器。放弃等待保留进程，只有执行期限或明确取消才中断。 |
| [DSH 终端注册表](https://github.com/deepseek-ai/deepseek-harness/tree/a27af8b2726eccfcbdbffc1c79b5100248bb81bc/packages/terminal/terminal) 与 [交互工具](https://github.com/deepseek-ai/deepseek-harness/tree/a27af8b2726eccfcbdbffc1c79b5100248bb81bc/packages/experimental/tool-terminal) | 按创建者隔离，同一终端最多一次活跃 send。工具分 open、send、read、signal、close、list。后台 send 交给通用 jobs 管理。注册表在进程内，Harness 重启会丢失。 | 保留工具、终端、任务三层，模型只见一个 `terminal`。单独持有 PTY，允许 Jcode server 重载重连。 |
| [DSH 侧栏实验包](https://github.com/deepseek-ai/deepseek-harness/tree/a27af8b2726eccfcbdbffc1c79b5100248bb81bc/packages/experimental/terminal-bundle) 和 [控制器](https://github.com/deepseek-ai/deepseek-harness/tree/a27af8b2726eccfcbdbffc1c79b5100248bb81bc/packages/api/terminal-controller) | Web 和 Desktop 设置 `enabled = false` 可恢复原工具。Agent 创建的终端自动出现，人首次打字或粘贴即接管。接管后 Agent 仍能读，不能写或发信号。用户可交还。普通用户终端另有只读工具。 | 采用自动接管和明确交还。首版只展示 Jcode 创建的终端，不枚举用户私人终端。人工接管期间暂停向模型暴露新增屏幕内容。 |
| [DSH 侧栏后端](https://github.com/deepseek-ai/deepseek-harness/blob/a27af8b2726eccfcbdbffc1c79b5100248bb81bc/packages/experimental/terminal-panel/src/backend.ts) | 子代理在用户当前会话中不可见，因此拒绝子代理打开这个后端。 | Jcode 已有协调会话级 Workers 分屏，允许可见 worker 挂载自己的终端。分组共享，输入权限独立。 |
| [Codex Unified Exec](https://github.com/openai/codex/blob/main/codex-rs/core/src/unified_exec/process_manager.rs) | `yield_time_ms` 控制何时返回，运行中的进程保留句柄，`write_stdin` 可继续输入或通过空输入轮询。 | 复用等待预算与执行期限分离的做法，查询明确用 `read` 或 `wait`。进程句柄和跨命令复用的 shell 是两种生命周期。 |
| [VS Code PtyHost](https://github.com/microsoft/vscode/blob/main/src/vs/platform/terminal/node/ptyHostMain.ts) | 独立入口注册 PTY 服务和心跳，配置重连窗口。 | 将进程存活、输出留存、查看器挂载拆开。具体重载恢复保证由 Jcode 自己实现并验证。 |

### 最值得借鉴的等待协议

DSH [侧栏 session](https://github.com/deepseek-ai/deepseek-harness/blob/a27af8b2726eccfcbdbffc1c79b5100248bb81bc/packages/experimental/terminal-panel/src/session.ts) 在发送前先 `drain` 再 `mark`，写入后等待输出修订号变化或探测时点。按[默认配置](https://github.com/deepseek-ai/deepseek-harness/blob/a27af8b2726eccfcbdbffc1c79b5100248bb81bc/packages/experimental/terminal-panel/src/config.ts)，静默 300 ms 后才检查前台进程，两次探测至少间隔 1 s。检查期间又有输出就放弃该次推断。静默 3 s 返回 `inferred_idle`，等待 30 s 返回 `timeout`。`stdin_read` 可能是 shell 已回到提示符，也可能是前台程序在等输入。`session_exit` 表示整个终端已结束。这四个值都不能直接当成上一条命令的退出码。另一套 [terminal-bash](https://github.com/deepseek-ai/deepseek-harness/tree/a27af8b2726eccfcbdbffc1c79b5100248bb81bc/packages/terminal/terminal-bash) 会装私有提示符标记，不能将其检测方式套到侧栏后端上。

Jcode 的 `run` 和 `input` 使用同一个 PTY，但返回契约不同。`run` 只在收到该次命令的完成回执后报告命令成功或失败。`input` 只表明输入是否投递以及为何返回，继续跟踪原 `task_id`。不支持命令集成的 shell 只能以交互方式打开，不能合成退出码。

| 情况 | `state` | `wait_reason` | `exit_code` | 可再执行 `run` |
|---|---|---|---|---|
| 构建安静了 3 秒，已到等待预算 | `running` | `yield` | `null` | 否 |
| 有可靠证据表明前台程序等输入 | `running` | `input_requested` | `null` | 否，只能向原任务输入 |
| 正在交互，只观测到静默 | `running` | `inferred_idle` | `null` | 否 |
| 用户接管执行中的任务 | `running` | `user_control` | `null` | 否 |
| 收到命令完成回执和尾部输出 | `completed` 或 `failed` | `command_exit` | 实际退出码 | 已交还且 shell 可用时允许 |
| 宿主丢失，结果不可确认 | `unknown` | `host_lost` | `null` | 原实例不再接收命令 |

`control=agent|user` 与任务状态独立。Windows 上第一版不假定能精确探测 stdin 等待。只在交互请求需要提前返还控制权时启用静默探测。普通构建按等待预算返回，空闲时不轮询屏幕。示例场景为 Python REPL 启动后显示 `>>>`，此时原任务仍在运行，`input` 复用其 ID，直到用户或模型退出 REPL 并收到外层 shell 的回执。

## 一个模型工具，两类标识

`terminal` 接管命令执行和后台任务管理。模型通常只需要 `run`，需要追踪或干预时再用其他操作。ID 由服务端生成，返回的 `terminal_id` 指向一个终端实例，`task_id` 指向一次执行。一次执行从登记到结束始终用同一个任务 ID。绝不按当前焦点、最新进程或页签标题猜测写入目标。

| 操作 | 输入与行为 |
|---|---|
| `run` | `command, intent`，可选 `terminal_id, cwd, wait_ms, timeout_ms, notify, wake`。省略终端时复用当前代理的默认终端。`terminal_id="new"` 显式申请独立终端。`cwd` 只在新建时有效，已存在的终端用 shell 自己的切目录命令。 |
| `list` | 返回有权查看的终端、当前目录、输入归属、活跃任务和可用的非终端后台任务。默认只列本会话。 |
| `read` | `task_id, cursor?, limit_bytes?` 返回本次执行的增量文本、下一游标和截断标记。交互界面用 `terminal_id, view="screen"` 获取最新屏幕。 |
| `wait` | `task_id` 或 `task_ids`，支持 `any/all/first_failure`、等待预算和进度提前返回。免于通用自动转后台。等待超时只返回当前状态。 |
| `input` | 只对已授权的运行中交互任务，要求 `terminal_id + task_id + generation`，区分粘贴文本、按键和提交。不得借此向空闲 shell 发命令。 |
| `cancel` | 只针对指定 `task_id`，先中断，等待确认。无法确认时返回 `unknown`，显式强制终止会同时丢失该终端的 shell 状态。 |
| `show / hide` | 分别挂载或移除查看器。`show` 可显式请求聚焦，不重新执行命令。 |
| `close` | 仅关闭空闲终端。繁忙时返回当前任务，要求先取消。 |
| `delivery / cleanup` | 沿用现有通知、唤醒、停滞提醒与已结束任务清理语义。清理历史不会杀掉运行中的终端。 |

示例为 Windows PowerShell 7 会话。

```json
{"action":"run","command":"cargo test --locked -p jcode-tui --lib","intent":"运行界面回归","wait_ms":3000}
```

```json
{"terminal_id":"term_2","generation":1,"task_id":"job_7","state":"running","wait_reason":"yield","control":"agent","shell":"pwsh","cwd":"E:/Projects/jcode","output":"Compiling jcode-tui…","next_cursor":312,"exit_code":null}
```

```json
{"action":"wait","task_id":"job_7","wait_ms":60000}
```

例如默认终端正在编译，代理可以用 `{"action":"run","terminal_id":"new","command":"git status --short","intent":"检查工作区"}` 在另一个终端查看状态。若本次编译依赖上一条命令设置的环境变量，则必须复用原终端。按 `task_id` 读取旧输出时，即使终端已被下一条命令复用，也只返回原任务的记录。

`wait_ms=0` 立即返回任务句柄。省略时沿用 `[tools].auto_background_timeout_ms`，当前默认 3000 ms，配置值 0 沿用禁用自动移交的语义。`timeout_ms` 才是执行期限。完成响应包含 `state, exit_code, output, next_cursor, truncated, cwd`。PTY 天然合流，明确标注 `stream="combined"`，不能凭颜色猜 stdout/stderr。

## 进程和协议

```text
Jcode server ── 权限、任务索引、通知 ── 本机 IPC ── jcode terminal-host
                                                      ├─ PTY 1 ─ pwsh
Herdr pane ── jcode terminal-view ─────── 本机 IPC ────┤
                                                      └─ PTY 2 ─ bash
```

每个本机用户、JCODE_HOME 和执行隔离域懒启动一个独立 host，单实例锁防止并发重复启动。Host 不属于会被 server reload 回收的子进程组。Windows 使用 ConPTY 和每终端 Job Object，Unix 使用 PTY、独立会话与进程组。host 持有 PTY 主端、输入租约、尺寸、屏幕和有界输出日志。Jcode server 保留工具校验、执行授权、会话归属和消息投递。Herdr pane 内只运行 `terminal-view`。关闭 pane 结束查看器，后台任务继续。无 Herdr、布局失败或用户切走时命令也能运行。

Herdr Core 的 `terminal.attach` 能提供原始流，`terminal.read` 是屏幕和历史，`terminal.wait` 看终端状态。常驻 shell 的终端退出与一条命令结束是两个事件。`terminal.send` 还会等待草稿并追加回车。第一版避免用这些操作拼接命令协议。先以独立 host 统一各环境的语义，后续可单独评估 Herdr Core 托管后端。

### 一条命令从提交到完成

1. Registry 校验会话、工作区、执行设备、工具策略、危险命令与授权。根据已知 shell 返回对应命令语法。创建任务记录，以 `(session_id, tool_call_id)` 去重，禁止重试后再次执行。
2. Host 原子占用空闲终端。省略目标始终指向该代理的默认终端。目标繁忙时返回 `busy`、当前 `task_id` 和 cwd，绝不将命令写入正在运行的程序。依赖上一条命令的操作先 `wait`，独立工作可显式用 `terminal_id="new"` 并行。新终端从会话工作目录或显式 `cwd` 启动，不复制其他终端的临时变量。超过配额返回可等待的任务列表，不隐式排队。
3. Shell 由受控启动脚本初始化。命令正文经专用通道传输，由 shell 在当前作用域执行，避免模拟键入、多行粘贴、引用和命令行长度问题。PowerShell 7 用当前作用域执行脚本块，Bash 用当前 shell 的脚本入口。禁止使用 `pwsh -Command` 每次重启。先验证 `cd`、变量、函数和交互程序能否跨调用保留。
4. Shell 集成经独立控制通道提交 `started/finished`，包含任务序号、实例代次、cwd 和退出状态。Bash 在运行钩子前保存 `$?`。PowerShell 区分原生程序退出码、cmdlet 的 `$?`、异常和旧 `$LASTEXITCODE`，无法确定时保留未知状态。发送前先排空已到达的输出并记录屏幕修订号和日志游标。输出边界用按次随机的 PTY 起止帧与控制回执配对，处理跨包和控制回执先到。只有确认完成且输出已排空后才释放终端。禁止解析提示符、按静默时间推定完成或把终端打印的 JSON 当作授权。钩子失效、shell `exit/exec` 或连接丢失必须明确报告，不能自动重放。
5. Host 持续读取 PTY，不因模型等待结束、查看器阻塞或输出截断而停止排空。查看器使用屏幕快照和有序增量，模型得到去控制序列的文本、明确的截断/缺口和可续读游标。全屏程序使用 VT 屏幕状态，不能只去掉 ANSI。只允许前台单写者调整尺寸。测试中文宽字符、回车进度条、备用屏幕和窗口缩放。
6. 长任务留在原 PTY，后台管理器只持有其引用。保留 `JCODE_PROGRESS`、完成通知、`wake` 和停滞提醒。`run` 的自动移交由同一处负责，防止两套后台 ID。禁止用 `&`、`Start-Job` 等逃离追踪来实现常规并行。需要独立生命周期的服务使用新终端。迟到的子进程输出可能混入同一 PTY，不能保证每个字节的进程归属。

### 归属、接管和恢复

- 读取、写入、取消、打开视图都以服务端会话权限为准。协调者能看 worker 状态，不能自动向其终端输入。不同工作区、执行设备、凭据或沙箱边界不能复用终端。会话环境在新建时注入，变更权限时禁止复用旧实例。IPC 限本用户访问，授权信息不放在 pane 标题、argv、日志或 Herdr 标签里。
- 查看器允许滚动、复制和选中，不转移输入权。首次真实按键或粘贴原子切换到用户控制，先撤销 Agent 输入租约再投递首键，丢弃过期的待发输入。终端协议自动回包和窗口缩放不触发接管。接管后 `run/input/cancel/close` 返回 `user_owned`，正执行的命令保留原任务 ID。用户显式交还后通知 Agent 并增加输入租约版本。仍有交互程序时只恢复对该任务的输入，重新确认 shell 空闲、cwd 和命令边界后才能接受新的 `run`。禁止自动提交人的草稿。口令和交互授权由人输入，接管期间暂停模型输出记录并在历史中标记缺口。普通 PTY 无法可靠识别所有密码提示，禁止把静默当作等待输入的证据。
- 输出只回放经过允许的终端控制，禁止透传宿主剪贴板写入等副作用。历史按终端设容量和过期时间，临时文件限制为当前用户可读。重连不重放有副作用的控制序列。危险操作在新入口也要过原有审批，不能把 POSIX 检查器原样用于 PowerShell。Shell 钩子不承担安全隔离。
- 关闭 pane 或退出 TUI 仅解绑。server reload 后按 host 实例、terminal_id、generation、task_id 和最后事件序号重新订阅，补齐遗漏完成事件且去重通知。对 host 实例消失或机器重启返回 `lost/unknown`，不伪造成功、不自动重跑。空闲回收仅针对已解绑、无活跃任务且超期的终端。会话删除前显式处理仍在运行的任务。

## Herdr 对接

沿用 `crates/jcode-terminal-launch/src/herdr_app.rs` 的来源检测、空间查找和均衡分屏。把当前 worker 专用的 `title/placement` 拆成共享放置函数，传入协调会话、视图种类、来源终端和 argv。以当前客户端的 `HC_TERMINAL_ID` 定位 space，禁止用 daemon 环境或当前屏幕焦点推断。

- 首个视图使用 `tab.new` 和 `focus=false`，后续通过指定 `pane` 的 `pane.split`。实际 `pane.split` 没有 `focus` 参数，要实测并避免覆盖用户中途切换的焦点。
- 同一 space、协调会话、目标分组的创建请求串行化。查看器启动后用自身 Herdr 地址回报绑定，缓存 tab、pane、terminal 三种 ID。用户改名后优先按绑定找到目标。布局找不到、重名或用户已关闭时保守退回后台，`show` 可手动重挂。不能分割主会话 pane，不能因重试创建重复查看器。
- 用户关掉 pane 后普通输出不得再次弹窗。`show` 恢复同一个终端的当前屏幕，`hide` 仅关闭经绑定验证的查看器。worker 会话退出只移除自己的视图，禁止整组关 tab。新视图达到可见上限时后台继续，`list` 展示未挂载终端。

建议配置如下，`layout` 接受 `workers`、`separate`、`hidden`。`show` 接受 `first_use`、`long_running`、`manual`。`long_running` 在首次超出前台预算或明确要求后台执行时展示。`hidden` 不自动创建 pane。

```toml
[terminal.pty]
layout = "workers"
show = "first_use"
max_terminals_per_agent = 3
max_visible_per_group = 4
idle_ttl_minutes = 60
history_mib = 8
# Windows 默认使用 PowerShell 7，Unix 默认使用 Bash
# shell = ["pwsh", "-NoLogo", "-NoProfile"]
```

## 迁移和验收

1. **先做可行性验证。** 在 Windows 真实 ConPTY 下跑 PowerShell 7，确认无 shell 重启、跨命令状态、异步取消后可恢复、UTF-8、非零退出码、输出顺序和无焦点打扰的分屏。同步验证 Unix Bash。无法确定边界时隔离故障终端，禁止接着写入。
2. **替换执行入口。** 在 `crates/jcode-app-core/src/tool` 注册 `terminal`，替换 `bash`、`bg` 的模型定义。复用 `crates/jcode-base/src/background` 的任务索引和 `server/background_tasks.rs` 的通知。`agentgrep`、`selfdev` 等任务仍可通过统一工具管理，无需分配 PTY。保留旧记录读取及旧客户端协议映射。旧 POSIX 命令不能静默送到 PowerShell。无可用指定 shell 时报告缺失，不回退到 fastsh。
3. **接入 Herdr 和恢复。** 将 `terminal-view` 接入共享放置逻辑，实现关闭重挂、接管归还、重载重连与通知去重。改动 `crates/jcode-config-types/src/lib.rs` 中的 `TerminalConfig`。补充非 Herdr、headless 和多会话覆盖。
4. **收尾。** 同步更新模型提示、工具权限和显示、`codemode`、批量调用、SDK、超时提醒和历史恢复。远端或反向 worker 先协商能力，禁止远端任务静默落到本机。移除 fastsh 自动探测、专用命令和安装提示。先灰度，再切换默认。

验收时用一个有可观察副作用的长任务，在运行中分别关 pane、关闭 TUI 和重载 server。必须只执行一次、拿到同一 task_id 的真实退出码、输出可续读且完成通知只出现一次。同时用两个 worker 在不同目录运行命令，验证目录、环境和输出互不污染。检查默认合并与双 tab、同名项目不同会话、用户改名、主动接管、取消、宿主丢失、输出溢出及非 shell 后台任务等待。补测无输出 30 秒后返回 7 的命令、Python REPL、探测时又有输出、接管时 Agent 仍有排队输入、接管中取消和交还后旧租约写入。记录首次启动和热执行延迟、查看器挂载耗时、空闲占用与大输出时的峰值内存，再决定默认配额。
