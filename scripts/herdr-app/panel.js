import { View, div } from 'gpui-kit';
import { h_flex, v_flex, ScrollHandle } from 'gpui-base';
import { checking, props, run, theme } from 'herdr';
import { current, readable, snapshot } from './data.js';

import { context } from './context.js';

const caption = (t, text) => div().text_size(11.5).text_color(t.muted).child(text);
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

export default class Panel extends View {
  init(_, cx) {
    this.sessions = new Map();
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
      if (this.id !== id || this.data?.context?.session !== data?.context?.session) {
        this.scroll = ScrollHandle.new();
        if (this.selection) { this.selection.page = null; this.selection.entry = null; }
        const session = data?.context?.session;
        this.selection = this.sessions.get(session) || {};
        if (session) {
          this.sessions.delete(session);
          this.sessions.set(session, this.selection);
          if (this.sessions.size > 32) this.sessions.delete(this.sessions.keys().next().value);
        }
      }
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
    const isContext = this.kind === 'Context';
    const head = h_flex().h(isContext ? 42 : 36).items_center().flex_none().gap(8)
      .child(h_flex().flex_1().h_full().items_center().font_semibold().child(this.kind).when(isContext && !!data,el=>el.id('toggle-context')
        .cursor_pointer().on_mouse_down('left',(_,cx)=>cx.stop_propagation()).tooltip(this.selection.folded?'展开上下文占用':'收起上下文占用')
        .on_click((_,cx)=>{this.selection.folded=!this.selection.folded;cx.notify();})))
      .when(Boolean(agent), el => {
        const color=t[agent.status] ?? t.muted;
        if (!isContext) return el.child(div().text_size(11.5).text_color(color).child(agent.status));
        const status={working:'工作中', idle:'空闲', done:'已完成', blocked:'等待中'}[agent.status];
        return el.child(h_flex().items_center().gap(6)
          .child(div().size(6).rounded(3).bg(agent.status==='idle'?'#6DDBB8':color))
          .child(div().text_size(11).text_color(t.muted).child(status || agent.status)));
      })
      .child(div().id('close-panel').w(24).h(24).rounded(5).flex().items_center().justify_center().cursor_pointer()
        .hover(s => s.bg(t.hover)).on_mouse_down('left', (_,cx) => cx.stop_propagation()).on_click(close).when(isContext,e=>e.text_size(18).text_color(t.muted)).child(isContext ? '✕' : '×'));
    const content = v_flex().id('jcode-scroll').flex_1().min_h(0).gap(8).py(8).pr(isContext ? 0 : 5)
      // The hover scrollbar overlays the rightmost Context actions on long entries.
      .when(isContext, el => el.overflow_y_scroll())
      .when(!isContext, el => el.overflow_y_scrollbar().mode('hover'))
      .track_scroll(this.scroll);
    if (!agent) content.child(caption(t, 'Select a local Jcode tab'));
    else if (!data) content.child(caption(t, 'Waiting for Jcode session data…'));
    else if (this.kind === 'Timeline') content.child(timeline(t, data.tasks));
    else content.child(context(t, data, this.selection));
    return v_flex().size_full().px(15).pb(8).text_size(13).text_color(t.foreground).bg(t.surface)
      .child(head).when(this.kind === 'Timeline' && Boolean(title), el => el.child(div().text_color(t.muted).truncate().pb(8).child(title)))
      .child(div().h(1).bg(t.border).flex_none()).child(content);
  }
}
