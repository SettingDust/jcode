import { View, div } from 'gpui-kit';
import { h_flex, v_flex, ScrollHandle } from 'gpui-base';
import { checking, props, run, theme } from 'herdr';
import { current, readable, snapshot } from './data.js';

const counts = n => String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ',');
const caption = (t, text) => div().text_size(11.5).text_color(t.muted).child(text);
const line = (t, label, value) => h_flex().gap(10).items_center().py(4)
  .child(caption(t, label)).child(div().flex_1().min_w(0).truncate().text_right().child(value));

function timeline(t, tasks) {
  if (!tasks.length) return caption(t, 'No tasks in this session');
  const done = tasks.filter(x => x.status === 'completed').length;
  const list = v_flex().gap(5).child(caption(t, `${done} of ${tasks.length} complete`));
  let group;
  for (const task of tasks) {
    if (task.group && task.group !== group)
      list.child(div().pt(10).pb(3).text_size(12).font_semibold().child(task.group));
    group = task.group;
    const active = task.status === 'in_progress', complete = task.status === 'completed';
    const color = active ? t.working : complete ? t.done : t.dim;
    list.child(h_flex().items_start().gap(9).rounded(6).px(7).py(6).flex_none()
      .when(active, el => el.bg(t.selected))
      .child(div().w(14).text_color(color).child(complete ? '✓' : active ? '●' : task.status === 'cancelled' ? '×' : '○'))
      .child(div().flex_1().min_w(0).text_color(complete ? t.muted : t.foreground).child(task.content)));
  }
  return list;
}

function context(t, data) {
  const ratio = data.limit > 0 && data.used != null ? data.used / data.limit : null;
  const box = v_flex().gap(7);
  if (data.model) box.child(div().font_semibold().child(data.model));
  if (data.effort) box.child(line(t, 'Reasoning', data.effort));
  box.child(div().pt(10).text_size(24).font_semibold().child(ratio == null ? '—' : `${(100 * ratio).toFixed(1)}%`));
  box.child(h_flex().w_full().h(6).rounded(3).bg(t.raised).overflow_hidden()
    .when(ratio != null, el => el.child(div().h_full().w(`${Math.min(100, 100 * ratio)}%`).rounded(3).bg(ratio >= 0.85 ? t.blocked : t.working))));
  box.child(line(t, 'Tokens used', data.used == null ? '—' : counts(data.used)));
  box.child(line(t, 'Window', data.limit ? counts(data.limit) : '—'));
  if (ratio != null) box.child(line(t, 'Remaining', counts(Math.max(0, data.limit - data.used))));
  return box.child(line(t, 'Compaction', data.compacting ? 'Running' : 'Idle'));
}

export default class Panel extends View {
  init(_, cx) {
    this.kind = props()?.page ?? 'Timeline';
    this.scroll = ScrollHandle.new();
    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(1000, cx => this.refresh(cx));
  }
  refresh(cx) {
    const id = current()?.address;
    if (!id || this.loading) return;
    this.loading = true;
    cx.spawn(async cx => {
      const data = await snapshot(id);
      this.loading = false;
      if (current()?.address !== id) return;
      if (this.id !== id) this.scroll = ScrollHandle.new();
      this.id = id;
      this.data = data;
      cx.notify();
    });
  }
  render(cx) {
    const t = theme(), agent = current();
    const data = agent && agent.address === this.id ? this.data : null;
    const close = () => run('layout.hide', {id:'panel'});
    const title = data?.title || readable(agent?.title ?? '');
    const head = h_flex().h(36).items_center().flex_none().gap(8)
      .child(div().font_semibold().child(this.kind)).child(div().flex_1())
      .when(Boolean(agent), el => el.child(div().text_size(11.5).text_color(t[agent.status] ?? t.muted).child(agent.status)))
      .child(div().id('close-panel').w(24).h(24).rounded(5).flex().items_center().justify_center().cursor_pointer()
        .hover(s => s.bg(t.hover)).on_mouse_down('left', (_,cx) => cx.stop_propagation()).on_click(close).child('×'));
    const content = v_flex().id('jcode-scroll').flex_1().min_h(0).gap(8).py(8).pr(5)
      .overflow_y_scrollbar().mode('hover').track_scroll(this.scroll);
    if (!agent) content.child(caption(t, 'Select a local Jcode tab'));
    else if (!data) content.child(caption(t, 'Waiting for Jcode session data…'));
    else if (this.kind === 'Timeline') content.child(timeline(t, data.tasks));
    else content.child(context(t, data));
    return v_flex().size_full().px(15).pb(8).text_size(13).text_color(t.foreground).bg(t.surface)
      .child(head).when(Boolean(title), el => el.child(div().text_color(t.muted).truncate().pb(8).child(title)))
      .child(div().h(1).bg(t.border).flex_none()).child(content);
  }
}
