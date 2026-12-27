import { View, div } from 'gpui-kit';
import { h_flex, v_flex, ScrollHandle, TextView } from 'gpui-base';
import { checking, run, theme } from 'herdr';
import { current, snapshot } from './data.js';

export default class Documents extends View {
  init(_, cx) {
    this.sessions = new Map();
    this.scroll = ScrollHandle.new();
    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(1000, cx => this.refresh(cx));
  }

  refresh(cx) {
    const id = current()?.address;
    if (!id) {
      if (this.id) {
        this.updateDocuments(undefined, null);
        cx.notify();
      }
      return;
    }
    if (this.loading) return;
    this.loading = true;
    cx.spawn(async cx => {
      try {
        const data = await snapshot(`${id}.documents`);
        if (current()?.address !== id) return;
        this.updateDocuments(id, data?.documents);
        cx.notify();
      } finally {
        this.loading = false;
      }
    });
  }

  updateDocuments(id, docs) {
    const pages = Array.isArray(docs?.pages) ? docs.pages : [];
    const session = docs?.session;
    const previous = this.sessions.get(session);
    const keep = previous && previous.revision === docs?.focus_revision &&
      previous.focus === docs?.focused_page_id;
    const page = (keep && pages.find(p => p.id === previous.page)) ||
      pages.find(p => p.id === docs?.focused_page_id) || pages[0];
    if (this.id !== id || this.docs?.session !== session || this.selection?.page !== page?.id)
      this.scroll = ScrollHandle.new();
    this.id = id;
    this.docs = docs;
    this.pages = pages;
    this.selection = { page: page?.id, revision: docs?.focus_revision, focus: docs?.focused_page_id };
    if (session) {
      this.sessions.delete(session);
      this.sessions.set(session, this.selection);
      if (this.sessions.size > 32) this.sessions.delete(this.sessions.keys().next().value);
    }
  }

  render(cx) {
    const t = theme(), agent = current();
    const docs = agent && agent.address === this.id ? this.docs : null;
    const pages = docs ? this.pages : [];
    const active = pages.find(p => p.id === this.selection.page);
    const tabs = h_flex().id('document-tabs').flex_1().min_w(0).items_center().gap(4)
      .overflow_x_scrollbar().mode('hover');
    for (const page of pages) {
      tabs.child(div().id(`tab-${page.id}`).flex_none().rounded(5).px(9).py(5)
        .bg(page === active ? t.selected : t.surface).cursor_pointer().hover(s => s.bg(t.hover))
        .on_mouse_down('left', (_, cx) => cx.stop_propagation())
        .on_click((_, cx) => {
          if (this.docs !== docs || this.selection.page === page.id) return;
          this.selection.page = page.id;
          this.scroll = ScrollHandle.new();
          cx.notify();
        }).child(page.title || '未命名文档'));
    }
    const head = h_flex().h(42).flex_none().items_center().gap(8).child('文档').child(tabs)
      .child(div().id('close-documents').size(24).rounded(5).flex().items_center().justify_center()
        .cursor_pointer().hover(s => s.bg(t.hover)).on_mouse_down('left', (_, cx) => cx.stop_propagation())
        .on_click(() => run('layout.hide', { id: 'panel' })).child('✕'));
    const body = v_flex().id('documents-scroll').flex_1().min_h(0).py(10)
      .overflow_y_scrollbar().mode('hover').track_scroll(this.scroll);
    if (active?.content) {
      // Disable inline and reference images before the native Markdown parser sees them.
      const text = active.content.replace(/!\[/g, '&#33;[');
      body.child(TextView.markdown(JSON.stringify([docs.session, active.id]), text)
        .raw_html(false).on_link_click(() => {}).selectable(true).scrollable(false).flex_none());
    } else {
      const message = !agent ? '请选择本地 Jcode 终端' : active ? '此文档暂无内容' : '当前会话暂无文档';
      body.child(div().text_color(t.muted).child(message));
    }
    return v_flex().size_full().px(15).pb(8).text_size(13).text_color(t.foreground).bg(t.surface)
      .child(head).child(div().h(1).bg(t.border).flex_none()).child(body);
  }
}
