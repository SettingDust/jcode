# Workers 与 Terminals 执行审查

本次 P0 静态审查只覆盖本仓库。本节按源码和断言审查，测试运行范围见[总评](../interaction-review.md)。外部客户端的实际焦点、通知和重载效果待验收。

## 用户流程与跨端行为（事实）

1. **派工。** [resolve_swarm_spawn_mode](../../../crates/jcode-app-core/src/server/spawn_policy.rs) 尊重显式 inline、visible、headless。省略或选 auto 时沿用配置，Herdr 下配置为 inline 时提升为 auto。用户看不到 Workers 标签时，应先核对模式和宿主。
2. **查看 Worker。** [spawn](../../../crates/jcode-terminal-launch/src/herdr.rs) 区分 Herdr TUI 的工作区窗格和 Herdr App 的 Core 地址。App 的 [source、group、title](../../../crates/jcode-terminal-launch/src/herdr_app.rs) 用客户端环境定位来源终端所在的本地空间，按协调者生成 `Workers · 名称 · 后缀`，拒绝重名歧义和包含来源终端的目标页。[command、launch](../../../crates/jcode-terminal-launch/src/herdr_app/child.rs) 用 `hc run --bg --parent … --no-notify --outlive-parent` 启动，等待具体地址出现。派发后若结果未确认，[prepare_visible_spawn_session 及其调用方](../../../crates/jcode-app-core/src/server/comm_session.rs) 保留会话并返回错误，跳过无界面补启。
3. **观察命令。** Windows 本地启用持久 PTY 后，[available、Terminal::execute](../../../crates/jcode-app-core/src/tool/terminal.rs) 排除远端、预留 Worker 范围和沙箱。`run` 新建非 `local-` 的 shell 且有客户端环境时，Hidden 跳过开窗，Separate 使用 `Terminals`，其他可见布局共用 `Workers`。[open_herdr_terminal、placement](../../../crates/jcode-terminal-launch/src/herdr_app.rs) 启动 `__pty-view`，新页请求 `focus:false`，已有页交替向右、向下拆分。观察窗打开失败只记警告，命令仍按任务 ID 查询。
4. **交互与退出。** `input` 送入一行，`list/read/wait` 查询任务，`cancel` 结束 shell。关闭观察窗只关闭观察进程。[release_worker_resources](../../../crates/jcode-app-core/src/server/swarm.rs) 触发 [close_worker_panes、Pane::target](../../../crates/jcode-terminal-launch/src/herdr_app/cleanup.rs)，按本地标签名和终端地址定位单个窗格。Windows 有 Tokio 运行时时还异步调用 [retire_worker_terminals、retire_if_idle](../../../crates/jcode-base/src/background/terminal.rs)，按工作目录槽位检查最新命令，缺完成标记时暂不回收。

## 测试证据与防御边界（事实）

- [unconfirmed_herdr_run_preserves_the_prepared_session](../../../crates/jcode-app-core/src/server/comm_session_tests.rs) 注入未确认错误并验证会话仍可加载。[balances_splits_and_never_targets_parent](../../../crates/jcode-terminal-launch/src/herdr_app.rs) 检查观察窗布局，不能据此断言 Core 子进程的布局。
- [closes_only_owned_pane_even_in_focused_tab、late_open_belongs_to_finished_generation](../../../crates/jcode-terminal-launch/src/herdr_app/cleanup.rs) 分别检查目标选择和新旧句柄隔离，未实际执行外部关窗。不要用标签名批量关闭。
- [registry_round_trip](../../../crates/jcode-app-core/src/tool/terminal.rs) 和 [herdr_reload_and_input、worker_exit_preserves_running_command_until_output_saved](../../../crates/jcode-base/src/background/terminal.rs) 均标记 `#[ignore]`。前两者重复交互输入，但分别验证工具返回状态和管理器重建后的任务语义。可抽取 `hc kill/rm` 清理夹具，保留两层断言。`execute` 逐项检查任务归属，`terminal_for` 再查归属、工具类型及运行态，保留底层独立校验。

## 优先修正与验收（推测，未复现）

### 1. Workers 先固定观察窗归属

`Terminal::execute` 在提交阻塞任务前查 `worker_viewer`，未命中时却在任务内读取 `parent_id` 并调用 `track_worker_pane`。若 `close_worker_panes` 已移除旧组，迟到的观察窗可能注册到新组，留下孤窗。建议将父会话解析和句柄登记移到异步开窗前，把同一个句柄传给 `opened`。让 `GROUPS` 只记录本次开窗归属，避免另存一份 Worker 完成状态。

**验收**　在无预登记句柄、有父会话的路径暂停开窗，结束 Worker，再以同一会话恢复并放行旧请求。断言只关闭迟到的旧窗格，新窗格和同页用户窗格保留。另模拟 `hc` 已派发但回执丢失，统计可见启动一次、无界面补启零次。

### 2. Terminals 对齐串行范围与重试语义

[description](../../../crates/jcode-app-core/src/tool/terminal.rs) 声明每会话一次一条命令。[start_terminal](../../../crates/jcode-base/src/background/terminal.rs) 按会话和传入目录加锁，再用调用 ID 派生任务 ID。若上层允许同一会话切换传入目录，可能绕过原槽位的忙碌检查。先核对工具调用是否能改变起始目录。若允许独立目录并行，更新说明并标明槽位。若要求同一会话串行，在管理器内原子检查会话级运行任务，目录槽位仍保存 shell。先返回已有调用回执，再判忙，避免额外维护忙碌标志。

**验收**　目录 A 启动长命令，同参数重放返回原任务 ID。相同会话在目录 B 发新调用，按确认的规则提示忙或创建独立终端，其他会话独立运行。关观察窗后仍能读取 A 的输出，取消 A 后 B 可执行。用另一会话的任务 ID 请求输入或混合批量等待，均应拒绝。
