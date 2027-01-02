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

点击右侧圆圈勾选图标，核对项目路径。在「工作中」可以直接输入标题、领取或完成任务。「已完成」支持按标题、编号、描述、标签、备注和完成结果搜索。详情包含交接评论。原时间线仍在「会话记录」中。面板定期刷新，也可以手动刷新。

## 验证

    cargo test -p jcode-app-core --lib beads
    cargo test -p jcode-app-core --lib beads::tests::lifecycle -- --ignored --exact
    node --test scripts/herdr-app/beads*.test.mjs
    python scripts/check_beads_autosync.py target/debug/jcode.exe

最后一条命令使用本机回环模型、独立用户目录和真实 bd。第一次执行 Jcode 触发建库和关闭，第二个新会话必须能读到结果，并且库里仍只有一条任务。非 Windows 环境请将参数换成本机构建的可执行文件路径。

第二条命令要求本机已安装 bd，使用临时 Git 仓库和隔离的用户目录。设置 HERDR_TEST_BD 为 bd 可执行文件绝对路径后，Node 测试也会运行独立的 CLI 生命周期测试。
