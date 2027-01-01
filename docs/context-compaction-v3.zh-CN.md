# Jcode 上下文压缩与请求布局 V3

本文说明 Jcode 自管压缩且历史可读时的行为。提供方原生加密压缩使用独立路径。

## 选择性遗忘（V4 实验功能）

`[compaction.adaptive]` 下的 `selective_forgetting` 默认开启。Jcode 在发布新的自管 adaptive 摘要时，允许模型建议保留、摘要替换、合并冗余轮次、删除过期片段或删除已有记忆覆盖的问答。模型可能误判信息价值。如需保留完整历史，请设置 `selective_forgetting = false`。关闭开关无法恢复已删除的原文。

- 仅处理完整的本地 SQLite 会话。保留近期轮次、共享分支前缀、含附件或非只读工具的片段，以及标有约束、待办、决策或重要事实的摘要单元。判断语义依赖仍依赖模型正确标注。
- 记忆核对要求当前可用的项目或全局记忆与用户文本完全一致，仅限一问一答。调试会话和子会话跳过此项。压缩器不写长期记忆。
- 可复用已完成的分段摘要。预览不请求删除建议，内存缓存和磁盘缓存均不保存删除授权。命中缓存的片段保留原文。历史消息与重建的摘要索引在同一个 SQLite 事务中保存。恢复会话不会重新执行删除建议。历史重写会清空会话的回放事件和记忆注入记录。
- 这是逻辑删除。已导出的记录、旧缓存文件、外部备份和服务商保存的副本不在清理范围内。提供方原生加密压缩不执行此操作。

## 当前实现与配置

[compaction] 下的 strategy 默认为 adaptive，也支持 legacy 和 shadow。legacy 发布普通累计摘要。shadow 在准备阶段试算分级摘要，试算不会发布；实际自动和手动压缩沿用 legacy。旧值 hierarchical 自动映射至 adaptive，五叉合并和 merge_model 已停用。mode 继续控制常规触发条件，摘要模型 model 和 reasoning_effort 可独立配置，模型需由同一提供方支持。

~~~toml
[compaction]
strategy = "adaptive"
mode = "reactive"
chunk_tokens = 8192
keep_recent_turns = 2
target_ratio = 0.25
summary_timeout_secs = 120

[compaction.adaptive]
prepare_threshold = 0.50
execute_threshold = 0.65
force_threshold = 0.88
# 默认连续空闲 25 分钟后，在下次请求时评估是否合并发布。
cache_ttl_secs = 1500
persist_previews = true
# 开启后，合格的旧片段可能永久从 SQLite 会话中删除或被摘要替代。
selective_forgetting = true
cache_aware = true
tool_reduction = true
agent_reduction = true
decay = true
archive = true
~~~

## 请求边界的调度

调度器用有效输入量 U 除以可用容量 C 判断压力。下表按优先级排列。准备和执行都可能产生摘要模型费用，启动后台任务不代表已发布。

|默认条件|动作|
|---|---|
|U 达到真实模型窗口的 95%|优先尝试本地回收，必要时走紧急截断路径。用户软上限不降低这条应急线。|
|正在等待新消息以解除压缩抑制|延后普通调度。|
|U/C 达到 88%，或达到 65% 且近期最大增量足以耗尽余量|强制进入执行阶段，无需等待缓存机会。取最近至多三次相邻采样的正增量，下降按零计。|
|有缓存机会且 U/C 达到 65%|尝试合并发布历史摘要和工具回收。|
|有缓存机会且有待收起的工具标签|尝试本地回收，无需为此请求新摘要。|
|U/C 达到 80% 或命中绝对阈值|提前准备最后一个尚未填满的块，仍保留最近完整轮次。|
|U/C 达到 50%，或命中非 reactive 模式的常规触发条件|准备完整旧块，保持已发布前缀。|
|其他情况|延后处理。|

80% 和 400000 token 分别取自 reactive_threshold 和 reactive_threshold_tokens，支持提供方覆盖。准备阶段只在可摘要的边界推进时启动新任务。

### 如何判断缓存机会

本地间隔达到 1500 秒，或提供方本次报告的缓存读取量**低于上次有效读数的一半**，下次调度即可利用该机会。比如 8000 降至 3999 会触发，降至 4000 则不会。缺失读数不当作零。调度会消费这个信号，空闲期间没有定时发布。关闭 cache_aware 后每次都按有机会处理。上述信号无法证明服务端缓存已失效。

缓存诊断逐条比较本次与基准请求的消息指纹，报告已核对的共同前缀长度和首个差异位置（含尾部删除）。仅追加消息不算改变前缀。指纹不足时无法核实剩余部分，也不能据此推断服务端实际复用了多少 token。

## 容量、目标与实际收益

取模型窗口和已配置软上限中的较小值为 W，未设上限时用模型窗口。预留量为 min(⌊W/12⌋, 22000)，C = max(1, W − 预留量)。默认软目标 T = ⌊0.25 × C⌋。先扣除固定开销估算，再按校准比例换算为文本预算，扣除回收后仍保留的原生消息及摘要包装。剩余空间供 M0、M1 和 W0 使用。

例如 W 为 272000 token 时，C 为 250000。U 为 220000 时达到 88%，目标为 62500。普通自动发布的最低估算净节省为 max(16000, ⌊C/10⌋)，本例为 25000 token。即使进入强制执行阶段，也仍要检查净收益。手动发布跳过此检查，紧急回收或关闭缓存感知时仅要求至少节省 1 个估算 token。

普通与流式请求在加入提醒和时间戳后，按模型窗口复查估算大小。超窗时仅截短发送副本中的大型工具结果和图片。如果仍超窗，则停止发送并报告原因。

净收益比较前后两份摘要及原生尾部的估算大小。已收起的回执随后被摘要覆盖时只计一次。必要内容可能超过软目标，实际节省量以发布结果为准。

校准仅在 adaptive 下启用，使用提供方的完整输入用量，缓存命中仅计一次。训练时扣除固定开销，排除小样本和极端异常，按 1 至 3 倍校准字符估算。模型、提供方或模型窗口改变时重新采样。真实观测仍作为下限。该估算无法等同提供方分词器。

## 请求布局与保护项

~~~text
现有系统及工具协议    S0  角色、权限、项目规则、工具定义
历史上下文           M0  已冻结的历史单元，按原时间顺序排列
                     M1  冻结边界后的新增单元
                     W0  这次发布时仍有效的工作状态快照
原生对话             R0  最近完整轮次，含可还原的回执占位符
                     C0  本轮用户原话、调用链、回执和主动取回的证据
~~~

S0 由宿主组装，R0/C0 沿用原生消息。历史按完整工具配对划分，默认以 8192 估算 token 为软分块目标，保留最近两轮。摘要返回的单元边界必须递增且完整覆盖输入块。

- M0 保留旧版累计摘要。已有冻结文本能放入预算时，M1 在余量中选档。手动发布、应急处理、关闭缓存感知、无冻结文本或冻结文本超预算时重新选档。
- W0 优先保留任务、进度、约束和未完成项。历史锚点从新到旧按文本去重，文件操作和工具列表有余量才加入。相互冲突的不同表述仍需核对原文。
- 历史单元有 P1 至 P4 四档正文。P5 表示本次省略，仍可检索。关闭 archive 时最多降到 P4。年龄 a 按后续历史单元数计算，空闲时间不计入年龄。重要性 I 默认为 50。

~~~text
H = 24 × 2^((I − 50) / 25)
z = a × pressure / H
z < 0.201 → P1，< 0.729 → P2，< 1.322 → P3，< 2.587 → P4，其余 P5
~~~

### 工具回执

只替换请求中的结果正文，保留调用、角色和工具 ID。自动回收限于至少 4096 **字节**且确认成功的结果，支持 read、agentgrep、grep、edit、write、apply_patch、webfetch、websearch，以及 bash（含 shell）、exec_command、bg、batch、codemode。普通回收需要已有三个后续用户轮或后续内容达到约四分之一窗口，并在上次更新书签时也符合距离条件。紧急自动回收可跳过距离和书签。

执行类工具按结构化回执区分成功、失败和未确认（`is_error` 分别为 `false`、`true` 和缺失）。命令退出码为 0 表示成功，非零表示失败。仍在后台运行、转入后台或缺少完成信息时为未确认。多项结果中，任一失败即失败，其次是未确认，全部成功才算成功。旧执行回执缺少状态时，正文中的非零退出码可提示失败，退出码 0 不能证明成功。

显式指定标签可跳过自动名单和大小条件，仍须能节省空间并通过保护检查。以下内容不独立收起。

- 当前轮、带签名调用所在消息对应的结果、用户问答和授权操作。
- 缺失、已截断、已替换、空正文，以及调用 ID 为空、重复、顺序错误或无法配对的结果。
- 失败、未确认或待审批的结果。

## 分段超时与续算

`summary_timeout_secs` 限制单段摘要生成，默认每段 120 秒，范围为 1 至 1800 秒。自动任务总预算为单段时限的四倍，通常最多 600 秒，且不短于一段。手动压缩和重建总预算为 1800 秒。

- 自动发布一次最多新生成 4 段，命中缓存的段不计入这个数量。后续请求仍满足压缩条件时，再处理余下的历史。预览只准备摘要，不发布。
- 遇到超时或模型失败，自动任务只尝试发布已连续完成的前缀。仍须通过原文指纹、受保护尾部和节省量检查。未发布的完整摘要可在下一次匹配时复用。手动压缩和重建不会发布半成品。
- 自动任务未能取得可发布结果时，通常会退避 60 秒。下一次尝试取决于后续请求和上下文用量。缓存过期、淘汰、原文变化或路由切换都可能需要重新计算。

## 摘要缓存与恢复

预览缓存与提供方的输入缓存各自独立。预览键包含版本、消息角色与正文、参考摘要、模型路由、凭据模式、窗口和推理强度。切换会话会重置调度与准备状态。发布前重新核对来源指纹，避免把旧结果应用于已改写的原文。

- 同会话的摘要按原文、参考摘要及模型路由指纹复用。缓存目录为 JCODE_HOME/cache/compaction-previews，未配置 JCODE_HOME 时位于 ~/.jcode 下。文件保存结构化摘要，带校验和但未加密，24 小时后不再复用，最多 128 个条目，每个最多 192 KiB。关闭 persist_previews 禁止后续磁盘读写，不删除已有文件。手工重建绕过缓存。
- /context 显示已发布档位与估算用量。/compact rebuild 可从原文重建，范围需对齐摘要单元。conversation_search 支持 status、reduce、tag。手工重建涉及额外模型费用。

## 实现与参考

调度见 [scheduler.rs](../crates/jcode-base/src/compaction/scheduler.rs)，预算与发布见 [adaptive.rs](../crates/jcode-base/src/compaction/adaptive.rs)，档位和回执保护分别见 [tree.rs](../crates/jcode-base/src/compaction/tree.rs) 和 [reduction.rs](../crates/jcode-base/src/compaction/reduction.rs)。以下链接为 Magic Context 0.49.176 的设计参考，未对照运行真实模型。

上游入口包括 [调度](https://github.com/cortexkit/magic-context/blob/8e182a736/crates/mc-module/src/scheduler.rs)、[工具距离](https://github.com/cortexkit/magic-context/blob/8e182a736/crates/mc-module/src/reclaim_distance.rs) 和 [M1 拼接](https://github.com/cortexkit/magic-context/blob/8e182a736/crates/mc-module/src/m1_compose.rs)。

- [历史衰减与 P5](https://github.com/cortexkit/magic-context/blob/8e182a736/crates/mc-core/src/decay.rs) 和 [渲染预算](https://github.com/cortexkit/magic-context/blob/8e182a736/crates/mc-module/src/decay_render.rs)
- [M0/M1 重放和更新](https://github.com/cortexkit/magic-context/blob/8e182a736/packages/plugin/src/hooks/magic-context/inject-compartments.ts) 和 [Historian 提示词](https://github.com/cortexkit/magic-context/blob/8e182a736/packages/plugin/src/hooks/magic-context/historian-prompt.source.md)
- [工具记录构造](https://github.com/cortexkit/magic-context/blob/8e182a736/crates/mc-module/src/historian_chunk.rs)、[特殊工具模板](https://github.com/cortexkit/magic-context/blob/8e182a736/packages/plugin/src/shared/historian-tool-defaults.json)、[回收](https://github.com/cortexkit/magic-context/blob/8e182a736/packages/plugin/src/tools/ctx-reduce/constants.ts) 和 [恢复](https://github.com/cortexkit/magic-context/blob/8e182a736/packages/plugin/src/tools/ctx-expand/constants.ts)
- [局部原文重建](https://github.com/cortexkit/magic-context/blob/8e182a736/packages/plugin/src/hooks/magic-context/compartment-runner-partial-recomp.ts)
