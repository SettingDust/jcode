import { View, div, svg } from 'gpui-kit';
import { h_flex, v_flex, ScrollHandle } from 'gpui-base';
import { checking, theme, shared, setShared, layout, run } from 'herdr';
import { current, snapshot } from './data.js';

const glyph = name => svg(`mods/workspace-chrome/${name}.svg`).size(15).flex_none();
const stop = (_, cx) => cx.stop_propagation();
const toggleKey = 'jcode.workers';

export default class Workers extends View {
  init(_, cx) {
    this.scroll = ScrollHandle.new();
    this.expanded = false;
    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(300, cx => this.refresh(cx));
  }
  refresh(cx) {
    const id = current()?.address;
    if (this.loading || !id) return;
    this.loading = true;
    cx.spawn(async cx => {
      const data = await snapshot(id);
      this.loading = false;
      if (current()?.address !== id) return;
      const changed = this.id !== id;
      const [action, at] = data?.panel ?? [];
      if (at && at !== this.data?.panel?.[1] && Date.now() - at < 3000) {
        const find = (n, name) => n.id === name ? n : n.children?.map(c => find(c, name)).find(Boolean);
        const panel = find(layout(), 'panel');
        const active = panel && !panel.hidden ? find(panel, 'panel-body')?.active : null;
        if (action === 'panel') run('layout.toggle', { id:'panel' });
        else if (action === 'hide' || (action === 'timeline' && active === 'timeline')) {
          if (active === 'timeline') run('layout.hide', { id:'panel' });
        } else {
          run('layout.select', {stack:'panel-body', child:'timeline'});
          run('layout.show', {id:'panel'});
        }
      }
      if (changed) this.scroll = ScrollHandle.new();
      if (changed || !this.data) this.expanded = !!data?.agents?.length;
      if (data?.workers && (changed || data.workers !== this.data?.workers)) {
        setShared(toggleKey, true);
        this.expanded = true;
      } else if (!changed && this.data?.workers && data && !data.workers) {
        this.expanded = false;
      }
      if (!changed && JSON.stringify(this.data?.agents) === JSON.stringify(data?.agents)
          && this.data?.workers === data?.workers && this.data?.panel?.[1] === at) return;
      this.id = id;
      this.data = data;
      cx.notify();
    });
  }
  render(cx) {
    const agent = current();
    if (!agent || shared(toggleKey) === false) return div();
    const t = theme();
    const members = agent.address === this.id ? this.data?.agents : null;
    const rows = members ?? [];
    const box = v_flex().w(this.expanded ? 292 : 165).px(5).text_size(12.5).text_color(t.foreground)
      .child(h_flex().id('expand-agents').h(28).px(8).gap(7).items_center().rounded(7).cursor_pointer()
        .text_color(t.muted).hover(s => s.bg(t.hover).text_color(t.foreground))
        .on_mouse_down('left', stop).on_click((_,cx) => { this.expanded = !this.expanded; cx.notify(); })
        .child(div().font_medium().child('子智能体'))
        .child(div().text_size(11.5).text_color(t.dim).child(members ? String(rows.length) : '—'))
        .child(div().flex_1()).child(glyph(this.expanded ? 'chevron-down' : 'chevron-right')));
    if (this.expanded) {
      const list = v_flex().id(`members-${agent.address}`).max_h(310).gap(2).px(8).py(5)
        .overflow_y_scrollbar().mode('hover').track_scroll(this.scroll);
      if (!rows.length) list.child(div().text_color(t.muted).child(members ? '暂无子智能体' : '等待 Jcode 会话数据…'));
      for (const lines of rows) {
        const item = v_flex().gap(3).py(6).flex_none();
        for (const [i, text] of lines.entries()) item.child(div().text_size(i ? 12 : 13).text_color(i ? t.muted : t.foreground).child(text));
        list.child(item);
      }
      box.child(list);
    }
    return box;
  }
}
