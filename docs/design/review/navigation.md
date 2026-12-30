# 会话树和通知

[总评](../interaction-review.md) · [交互规范](../interaction-guidelines.md)

## 会话树 · 结果未明时应先核对原操作

**已复现，限面板投递层。** 在 [Herdr 测试夹具](../../../scripts/herdr-app/tree.test.cjs) 中，模拟切换已受理、最终回执迟到。面板提示「未收到执行结果，请刷新确认，避免重复操作」，用户仍能再次点切换、确认。两次写入的目标都是 child，版本都是 r，请求编号不同。没有自动重放，也没有证明真实分支被切换两次。

在现有测试文件的临时副本中追加下列场景即可复查。夹具只写内存。当前第二次确认后 writes 长度为 2。修复后应先检查界面没有可提交的确认入口，再断言仍只有 1 条写入。

```js
test('inspect switch after an accepted request times out', async () => {
  const h = await harness(true, undefined, {treeReceipts:true, treeWatch:true});
  h.click('switch','confirm-switch'); await h.flush();
  h.data.treeAck = {session:'s', requestId:h.writes[0].requestId, state:'accepted'};
  await h.refresh(); h.advance(31001); await h.refresh();
  assert.match(h.view.receiptError, /未收到/);
  h.click('switch','confirm-switch'); await h.flush();
  assert.equal(h.writes.length, 2); // 本次观察值
});
```

- [tree.js](../../../scripts/herdr-app/tree.js) 的 refresh 在 30 秒后清空 pending。send 随后允许新请求，晚到的原回执也失去了匹配对象。[TUI 的 send_tree_command](../../../crates/jcode-tui/src/tui/app/session_tree.rs) 另有忙碌、过期和处理状态检查。[文件桥](../../../crates/jcode-tui/src/tui/app/herdr_panels/tree.rs) 检查会话归属。保留这些边界。
- 建议把原请求标为「结果待核对」。允许预览和刷新，暂停同一会话中的切换、回溯与删除。匹配的终态或明确能证明结果的新快照才解除。普通刷新成功不代表上次操作成功。若客户端已重启且结果不可查，显示当前路径和版本，提供重新选择并确认的出口。无回执能力的旧客户端单独处理。
- 验收覆盖迟到成功、明确拒绝、核对期间换会话。扩展已有 commands wait for matching execution receipts 用例即可。不要把只读 jump 的重试规则套到 switch 上。

## 搜索 · 把确认留给改变路径的操作

[Herdr](../../../scripts/herdr-app/tree.js) 的 locate(0) 取首项，输入框提交调用 locate(1)。夹具从 note5 删到 note 时，e5 还在六个结果里，预览却跳到了 e1。[TUI](../../../crates/jcode-tui/src/tui/app/session_tree.rs) 在 Mode::Search 编辑后也重置为第零行，但 Enter 保留命中并进入浏览。两端的「确认当前命中」成本不同。

建议已有选择仍匹配时按事件 ID 保留，失配才取第一项。Herdr 的 Enter 若继续用于下一项，应明确标注「Enter 下一项」，并保留定位按钮。另一方案是让 Enter 固定选择并退出输入，箭头移到相邻项。推荐后者，可直接沿用 TUI 的键盘习惯。搜索无结果时两种方案都不能提交，Esc 恢复搜索前的筛选、展开与位置。用 [既有跨端流程](../session-tree.md) 验证中文改词、同名事件、新消息到达和换会话。

## 通知 · 谁负责提醒，谁能证明送达

| 环节 | 可以确认的事实 | 不能推断的事 |
| --- | --- | --- |
| [terminal_title.rs](../../../crates/jcode-tui/src/tui/app/terminal_title.rs) 的 sync_herdr_agent_state | 处理中优先显示 Working，否则依据待授权摘要显示 Blocked 或 Idle | Idle 等于任务成功 |
| [herdr.rs](../../../crates/jcode-tui/src/tui/herdr.rs) 的 report_core、connected、release | Core 路径写入并刷新标准输出成功会设置 CORE_REPORTED，release 清除它 | Herdr 窗口已显示弹窗或播放声音 |
| [turn_notify.rs](../../../crates/jcode-tui/src/tui/app/turn_notify.rs) 的 maybe_notify_turn_complete | 非回放远程客户端连上 Herdr 后默认让出完成通知。显式设置 JCODE_HERDR_NOTIFICATIONS=both 时仍检查配置、焦点和时长 | 开启 both 以后必然播两次 |
| [启动器](../../../crates/jcode-terminal-launch/src/herdr_app/child.rs) 与 [弹窗安装逻辑](../../../scripts/herdr-app/install.py) | 原生子终端使用 --parent 和 --no-notify。update_toast 还会按应用、动作及 Workers 页签名隐藏弹窗 | 隐藏弹窗一定静音 |

**静态风险。** [侧栏分组](../../../scripts/herdr-app/worker-tree.js) 还核对空间、所有者唯一性和固定状态。仅按页签名匹配的弹窗过滤可能误伤名称相似的主会话。此轮没有复现真实漏报。优先补一项可查的通知来源说明，复用原生归属，旧版兼容逻辑仅在身份可靠时静默。避免再建常驻轮询器，也不要因缺少系统送达回执就补响一次。

**验收。** 分开观察主会话和 Worker 的完成与待授权，记录状态、弹窗、进程音量三个结果。设置一个同名普通页签作反例，检查重命名与重连。另用无 Herdr 的远程客户端分别验证前台、后台和时长阈值。保留启动参数、弹窗策略与真实音量三层证据，三者覆盖的故障不同。
