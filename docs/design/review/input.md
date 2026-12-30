# P0 静态审查 · Composer 与 Settings

范围为本仓 TUI 与 `scripts/herdr-app`。本节按源码和断言审查，测试运行范围见[总评](../interaction-review.md)。Herdr 脚本中未见独立聊天输入框或通用设置页，两者由 TUI 承载。时间线另有局部设置。

## Composer

**事实**

- [enter_inserts_newline](../../../crates/jcode-tui/src/tui/app/input/newline.rs) 收到 Shift/Alt + Enter 时插入换行。终端无法区分修饰键时，可在末尾输入单个反斜杠再按 Enter，反斜杠被换行替代。双反斜杠不触发续行。
- 本地 [handle_enter](../../../crates/jcode-tui/src/tui/app/input.rs) 先处理登录、拖入图片和选择器。非空输入可转到新会话，否则 `send_action` 决定提交、排队或插入当前轮。`submit_input` 展开粘贴占位符，检查空白、密钥误贴和云端交接。
- 远程 [submit_with_receipt_check](../../../crates/jcode-tui/src/tui/app/remote/input_dispatch.rs) 在模型切换或认证刷新期间写 `pending_prompt_after_model_switch`，历史未加载时写 `pending_prompt_before_history`。两处都直接赋值。服务重载分支则检查已有待发项，有冲突时恢复新草稿。普通消息先本地回显再调用 `begin_remote_send_with_origin`，回显不能证明送达。
- [hosted_input_block、recall_hosted_draft](../../../crates/jcode-tui/src/tui/app/hosted_input.rs) 对远程托管会话检查待确认回执或未知结果，跳过回放和 SSH。延迟发送受阻时保留输入。空框 Ctrl+S 可调回复核，有文字、有效附件或启动待发时拒绝覆盖。调回会重排图片标记，不自动重发。
- [simultaneous_hosted_reload_only_consumes_one_copy_of_a_draft](../../../crates/jcode-tui/src/tui/app/remote/server_events/hosted_input_tests.rs) 检查并发重载消费副本，[hosted_reload_rearms_held_input_on_quiet_socket_without_clobbering_draft](../../../crates/jcode-tui/src/tui/app/remote_tests/history_bootstrap.rs) 检查静默连接下保护现有草稿。两者触发条件不同，不能按相似的草稿断言去重。

## Settings

**事实**

- TUI [handle_config_command](../../../crates/jcode-tui/src/tui/app/commands.rs) 将 `/config` 的配置摘要显示为系统消息。`/config init` 或 `/config create` 调用 `Config::create_default_config_file`，成功后提示编辑文件。
- 有内联图片时，Alt+Shift+I 经 [handle_inline_image_toggle_shortcut](../../../crates/jcode-tui/src/tui/app/image_shortcuts.rs) → [toggle_inline_images](../../../crates/jcode-tui/src/tui/app/navigation.rs) 改内存值，再由 [save_inline_images_visible](../../../crates/jcode-tui/src/tui/app/ui_prefs.rs) 写 `ui_preferences.json`。路径不可用时直接返回，写失败只记日志，`load` 读取失败回退默认显示。[快捷键测试](../../../crates/jcode-tui/src/tui/app/tests/scroll_copy_02/part_02.rs) 分别覆盖 `test_alt_shift_i_toggles_inline_images_and_persists` 和 `test_alt_shift_i_is_inert_without_inline_images`。
- Herdr [reportButton、footer、motion](../../../scripts/herdr-app/timeline.js) 的路径为「时段摘要 → 设置 → 减少动态效果」。`s.settings` 控制展开，`s.reduce` 控制过渡。自动报告显示固定开启文案，模型设置指向 `/timeline model`。此处未见写入 TUI 偏好文件。[时间线测试](../../../scripts/herdr-app/timeline.test.mjs#L328) 点击设置、切换动效、关闭设置，再返回实时视图折叠，检查动效数为零。该断言未验证重启持久化。

## 优先修正与验收（建议，未执行）

1. **Composer 先验证连续提交。** 推测同一等待阶段若能两次进入赋值分支，后一次会覆盖前一次。分别延迟历史加载和模型切换，连续提交带不同图片的 A、B。若可复现，统一两处占用检查，保留 A，将 B 连附件恢复到编辑框并提示，避免同时加入自动队列。验收时解除等待，A 仅发送一次，B 等待手动确认。另模拟托管回执未知，确认无自动重发，切换会话不能取出原会话草稿。保留回执检查与调回前的非空检查，两者分别约束发送和覆盖。
2. **Settings 优先保护原文件。** [偏好测试](../../../crates/jcode-tui/src/tui/app/ui_prefs.rs) 中 `save_preserves_unknown_future_fields_via_load_modify_write` 只写入并读取已知布尔值，与 `inline_images_visibility_round_trips_through_disk` 部分重复。`UiPreferences` 没有收纳未知字段，推测旧版本回写会丢失新增项。改造前一测试，预置嵌套未知字段，切换后直接比较原始 JSON。保存时保留未知键，区分文件缺失与解析失败，读取损坏文件时禁止覆盖。验收可写时重启保持选择且未知值不变，损坏或只读时原文件不变并提示仅本次生效。Herdr 单独验证开关前有过渡、开启减少动效后为零、关闭后恢复，切换不改变 TUI 图片偏好。
