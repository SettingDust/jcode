# Beads 项目任务

Jcode 服务与 Herdr 面板各自使用 PATH 上的 [bd](https://github.com/gastownhall/beads/releases)。验证版本为 Windows bd 1.5.1，使用嵌入式 Dolt。自动同步由运行会话的 Jcode 进程负责。只更新面板不能启用内核同步。

## 何时开始记录

打开会话只会预读已有项目。第一次保存含计划任务、决定、发现、验证或成果的公开工作目标时，Jcode 在所属 Git 仓库启用本地 Beads。普通聊天、只读查询和未产生上述事件的请求不会建单。同步依赖 Jcode 的结构化工作事件，无需 Agent 自己运行 bd。

- 复用已有数据库。普通 Git worktree 共用主检出目录的数据库，分支写入备注。嵌套 Git 仓库按自身边界处理。非 Git 目录跳过。远程会话需在实际执行 Jcode 的主机安装 bd，Herdr 本地面板不向远程路径写入。
- 新库通过 bd init --stealth --skip-hooks --skip-agents --no-adopt 初始化。数据位于 .beads，默认仅本地存储。Jcode 不配置远程、安装 Git 钩子或写入项目 AGENTS.md。已有数据库保留自身配置。迁移机器时请单独备份数据。
- 同一会话的同一目标通过 external_ref 复用任务。委派的计划项关联为子任务。目标明确完成时记录完成结果，取消会标明取消。手动关闭的条目不会因后台刷新而重新打开。不同会话不会仅凭相同标题合并任务。
- 公开决策、验证、结果、交付事实和证据随任务追加。交付声明已提交时可附带同步时的 Git HEAD 作为参考，不能据此推断整个提交属于该任务。提交、验证、部署分别记录。不会自动导入旧历史或复制聊天全文。
- 交互会话在后台同步。单次 `jcode run` 输出结果后，如果仍有待写任务，会额外等待最多 90 秒。超时保留队列。
- 同步队列与摘要缓存保存在 Jcode 数据目录的 beads-sync 下。bd 缺失或超时不会阻塞对话，后续任务更新或再次准备该目录会重试。首次访问没有缓存时，当前首条消息可能还看不到摘要。新会话读取有限的近期进行中任务和历史成果，作为不可信参考数据。

## 设置

在启动 Jcode 服务前设置环境变量。各项默认启用，设置为 0、false 或 off 关闭。

| 变量 | 作用 |
| --- | --- |
| JCODE_BEADS | 自动同步和会话恢复总开关 |
| JCODE_BEADS_AUTO_INIT | 是否为没有 Beads 的 Git 项目自动初始化 |
| JCODE_BEADS_CONTEXT | 是否在新会话加入有长度限制的缓存摘要 |
| JCODE_BEADS_COMMITS | 是否在已提交的成果中补充同步时的 HEAD |

## Herdr 面板

点击右侧圆圈勾选图标，任务跟随当前会话。悬停标题可核对项目路径。「工作中」按状态分组，默认只统计顶层任务。点击箭头在原行展开子任务，已完成的步骤默认收起。搜索会直接列出匹配的子任务，旗帜和筛选按钮标识 P0、P1。点击加号新建任务，更多菜单可刷新。

点击标题直接查看列表已返回的任务详情。展开交接讨论时按需读取评论。可开始任务、填写交接备注、手动完成或重新打开。手动完成时备注可留空，确认后由 bd 处理关闭。自动完成由 Jcode 记录成果，不要求人工填写。验证、提交和部署只展示记录中的事实，交付时的 HEAD 是参考快照。只有关联会话仍在运行且能唯一定位时才能直接跳转。

「已完成」按本地日期分组，支持按标题、编号、描述、标签、备注和成果搜索。面板定期刷新，原时间线保留在「会话记录」中。

## 可选的本机常驻服务

`beads-live` 加快 Herdr 的任务列表刷新。每个实例只服务一个明确登记的本机项目。其他项目继续使用 `bd`。在已有 `.beads` 的主检出目录运行以下命令，将占位符换成 Dolt 可执行文件的绝对路径。

    python scripts/herdr-app/install_beads_live.py --repo . --dolt <绝对路径> --port 56619

安装目录为 `~/.jcode/beads-live`，`~/.jcode/mcp.json` 登记 `beads-live`。适配器使用 `shared=false`，新会话会主动连接，即使 Jcode 已缓存工具清单也会启动。各会话通过本机文件锁共用一个数据库进程和一个 HTTP 服务。持锁会话退出时，其他会话可接管服务。最后一个会话退出时恢复嵌入式访问。已加载该配置的会话也可以用 `mcp connect` 连接 `beads-live`。MCP 只提供状态查询工具 `beads_live_status`。

启用前确认 `bd` 支持 `serve`，本机 SQL 端口 `56619` 空闲，项目有 `project_id` 且使用独占的本地 embedded Dolt 库。已有 server 模式、重定向、多个库共用数据目录、Dolt 远程仓库或冲突的数据库配置均不适用。切换期间暂停其他写入，避免前后校验失败。

服务直接在 `.beads/embeddeddolt` 上启动 Dolt SQL，临时修改 `.beads/metadata.json` 并写入 `dolt-server.port`。切换前后按任务 ID 比对 `bd list --all --limit 0 --json` 的全部记录。运行期间 `bd` 仍写入同一库，正常退出恢复 embedded 配置，保留新增和修改的任务。

SQL 和 `bd serve` 都只监听 `127.0.0.1`。后者使用临时端口和随机令牌。服务核对项目 ID、目录和 server 模式后，分页读取包括已关闭任务在内的列表，每轮成功后等待约 3 秒。完整快照原子替换 `~/.jcode/beads-live/<项目路径哈希>.json`。文件含项目路径和任务内容，按本机私有数据保管。备份时仍需保存项目数据库。

当前目录与新鲜快照的项目根目录完全匹配时，Herdr 直接读取快照。子目录和关联 worktree 通过 Git 定位，后台刷新最多复用 15 秒的定位结果。快照缺失、超过 15 秒、时间在未来、路径不符或格式无效时，面板自动改用 `bd list`。读取评论和所有写操作都重新核对项目并调用 `bd`。写入后立即通过 CLI 重读，直到快照时间晚于该次写入才重新采用快照。如果提示已写入但刷新失败，请刷新列表，避免重复提交。

### 维护检查

- 连接后调用 `beads_live_status`。等待 `state` 变成 `ready`，确认 `generated_ms` 持续更新。`count` 是任务数，`read_ms` 是最近一次生成快照的耗时，`sql_pid` 和 `http_pid` 可用于核对本机进程。
- 若状态为 `retrying`，查看 `error`，核对项目 ID、端口占用和数据库配置。服务会自动重试，间隔最长 60 秒。面板回退到 CLI 时仍依赖数据库可用。
- 正常断开共享服务后，检查 `.beads/metadata.json` 已恢复 `embedded`，SQL 端口已释放，并用 `bd list --all --limit 0 --json` 核对历史任务。若异常退出留下 `.beads/herdr-recovery.lock`，重新连接时服务会尝试恢复。端口仍被占用或元数据、端口标记与记录冲突时会保留恢复文件。先核对进程和配置，勿直接删除恢复文件。

### 隔离测试常驻服务

在 PowerShell 中将两个环境变量设为本机可执行文件的绝对路径，再从仓库根目录运行以下命令。

    $env:HERDR_TEST_BD = (Get-Command bd.exe).Source
    $env:HERDR_TEST_DOLT = (Get-Command dolt.exe).Source
    python -m unittest discover -s scripts/herdr-app -p test_beads_live.py

缺少任一变量时会跳过真实服务测试。该测试使用临时用户目录和独立 Git 仓库，检查子任务关闭结果、HTTP 进程重启、退出后元数据还原、端口释放及任务保留。无需在实际项目安装服务。

## 验证

    cargo test -p jcode-app-core --lib beads
    cargo test -p jcode-app-core --lib beads::tests::lifecycle -- --ignored --exact
    node --test scripts/herdr-app/beads*.test.mjs
    python scripts/check_beads_autosync.py target/debug/jcode.exe

最后一条命令使用本机回环模型、独立用户目录和真实 bd。第一次执行 Jcode 触发建库和关闭，第二个新会话必须能读到结果，并且库里仍只有一条任务。非 Windows 环境请将参数换成本机构建的可执行文件路径。

第二条命令要求本机已安装 bd，使用临时 Git 仓库和隔离的用户目录。设置 HERDR_TEST_BD 为 bd 可执行文件绝对路径后，Node 测试也会运行独立的 CLI 生命周期测试。
