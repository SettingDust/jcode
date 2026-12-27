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
    this.sections = {};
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
      if (changed || !this.data || (!this.data.overview && data?.overview)) {
        this.expanded = !!(data?.overview || data?.agents?.length);
        this.sections = {};
      }
      if (data?.workers && (changed || data.workers !== this.data?.workers)) {
        setShared(toggleKey, true);
        this.sections.agents = true;
        this.expanded = true;
      } else if (!changed && this.data?.workers && data && !data.workers) {
        this.sections.agents = false;
      }
      if (!changed && JSON.stringify(this.data?.agents) === JSON.stringify(data?.agents)
          && JSON.stringify(this.data?.commits) === JSON.stringify(data?.commits)
          && JSON.stringify(this.data?.overview) === JSON.stringify(data?.overview)
          && this.data?.unpushed === data?.unpushed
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
    const data = agent.address === this.id ? this.data : null;
    const members = data?.agents ?? null;
    const rows = members ?? [];
    const commits = data?.commits ?? [];
    const overview = data?.overview;
    const section = (key, title, count, body, open = true) => h_flex().id(`section-${key}`).h(28).px(8).gap(7).items_center()
      .rounded(7).cursor_pointer().text_color(t.foreground).hover(s => s.bg(t.hover))
      .on_mouse_down('left', stop).on_click((_, cx) => { this.sections[key] = !(this.sections[key] ?? open); cx.notify(); })
      .child(div().font_medium().child(title))
      .child(div().text_size(11).text_color(t.dim).child(count == null ? '' : String(count)))
      .child(div().flex_1()).child(glyph(this.sections[key] ?? open ? 'chevron-down' : 'chevron-right'));
    const content = (key, title, count, body, open = true) => v_flex().gap(2).child(section(key, title, count, body, open))
      .when(this.sections[key] ?? open, e => e.child(body));
    const list = v_flex().id(`members-${agent.address}`).max_h(155).gap(2).px(8).py(5)
      .overflow_y_scrollbar().mode('hover').track_scroll(this.scroll);
    if (!rows.length) list.child(div().px(3).py(6).text_color(t.muted).child(members ? '暂无子智能体' : '等待 Jcode 会话数据…'));
    for (const lines of rows) {
      const item = v_flex().gap(2).py(5).px(3).flex_none();
      for (const [i, text] of lines.entries()) item.child(div().text_size(i ? 12 : 13).text_color(i ? t.muted : t.foreground).child(text));
      list.child(item);
    }
    const commitList = v_flex().id('commit-list').gap(1).px(8).py(5).max_h(180).overflow_y_scrollbar().mode('hover');
    for (const commit of commits) commitList.child(h_flex().gap(7).items_center().h(25).flex_none().id(`commit-${commit.hash}`).tooltip(commit.subject)
      .child(div().w(8).h(8).flex_none().rounded(8).bg(t.ansi6))
      .child(div().w(54).flex_none().truncate().text_size(11).text_color(t.dim).child(commit.hash.slice(0, 7)))
      .child(div().flex_1().min_w(0).truncate().text_color(t.foreground).child(commit.subject))
      .child(div().text_size(11).text_color(t.dim).child(commit.age)));
    if (data?.unpushed != null) commitList.child(div().px(3).py(4).text_size(11).text_color(t.dim).child(`${data.unpushed} unpushed`));
    const overviewList = v_flex().id('overview-list').max_h(172).gap(3).px(8).py(5).overflow_y_scrollbar().mode('hover');
    if (overview?.usage) overviewList.child(div().text_color(t.foreground).child(overview.usage));
    if (overview?.remaining) overviewList.child(div().text_size(11).text_color(t.dim).child(overview.remaining));
    for (const file of overview?.files ?? []) overviewList.child(h_flex().gap(7).items_center().h(23).flex_none().id(`file-${file.path}`).tooltip(file.path)
      .child(div().w(14).text_size(11).text_color(file.status === 'D' ? t.ansi1 : file.status === 'M' ? t.blocked : t.ansi2).child(file.status))
      .child(div().flex_1().min_w(0).truncate().text_color(t.muted).child(file.path.split(/[\\/]/).pop()))
      .when(file.added != null, e => e.child(div().text_size(11).text_color(t.ansi2).child(`+${file.added}`)))
      .when(file.removed != null, e => e.child(div().text_size(11).text_color(t.ansi1).child(`−${file.removed}`))));
    if (overview?.files?.length) overviewList.child(div().text_size(11).text_color(t.dim).child(`${overview.files.length} changed files`));
    const box = v_flex().w(this.expanded ? 326 : 165).max_h(720).px(5).py(5).gap(4)
      .text_size(12.5).text_color(t.foreground)
      .child(h_flex().id('toggle-jcode').h(30).px(8).items_center().gap(7).rounded(7).cursor_pointer()
        .on_mouse_down('left', stop).on_click((_, cx) => { this.expanded = !this.expanded; cx.notify(); })
        .child(div().font_medium().child('Jcode'))
        .child(div().flex_1().min_w(0).truncate().text_size(11).text_color(t.muted).child(data?.title || ''))
        .child(glyph(this.expanded ? 'chevron-down' : 'chevron-right')));
    if (this.expanded) {
      box.child(content('agents', '子智能体', members ? rows.length : null, list, !!rows.length))
        .when(commits.length > 0 || data?.unpushed != null, e => e.child(content('commits', 'Commits', commits.length, commitList)))
        .when(Boolean(overview), e => e.child(content('overview', 'Overview', overview?.files?.length ?? null, overviewList)));
    }
    return box;
  }
}
