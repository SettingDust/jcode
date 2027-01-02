import { View, div } from 'gpui-kit';
import { h_flex, v_flex, ScrollHandle } from 'gpui-base';
import { Beads, target } from './beads.js';
import { BeadsView } from './beads-view.js';
import { agents, checking, props, run, theme, layout, readTextFile, home, spaces, panes, exec, shared } from 'herdr';
import { current, readable, snapshot } from './data.js';

import { context } from './context.js';

const caption = (t, text) => div().text_size(11.5).text_color(t.muted).child(text);
import { timeline, prepareTimeline } from './timeline.js';
function leaveTimeline(selection){
  if(!selection||selection.away)return;
  selection.leftAt=Math.floor(Date.now()/1000);
  selection.away=true;
  selection.awaitingSnapshot=true;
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
  retireTimeline() {
    if (this.timelineTarget) this.timelineTarget.id = null;
    this.timelineTarget = null;
    leaveTimeline(this.selection);
  }
  taskRoot() {
    const agent = current();
    return target(spaces(), panes(), agent && shared('jcode.projectPaths')?.[agent.address]);
  }
  taskAction(board, action, args, cx) {
    if (board !== this.board || board.model.root !== this.taskRoot()) return;
    if (action === 'closePanel') return run('layout.hide',{id:'panel'});
    if (action === 'history') {
      this.history = true;
      this.refresh(cx);
      cx.notify();
      return;
    }
    if (action === 'session' && board.model.root) {
      const {session} = args || {};
      const request = this.sessionRequest = {};
      const root = board.model.root;
      const active = () => agents().filter(a => a.app === 'jcode' && /^[\w-]+$/.test(a.address));
      board.model.sessionError = null;
      cx.notify();
      cx.spawn(async ctx => {
        const matches = typeof session === 'string' && session.trim() ?
          (await Promise.all(active().map(async ({address}) =>
            (await snapshot(address))?.context?.session === session ? address : null))).filter(Boolean) : [];
        if (request !== this.sessionRequest || board !== this.board || this.history ||
            root !== board.model.root || root !== this.taskRoot()) return;
        const [terminal] = matches;
        const project = shared('jcode.projectPaths')?.[terminal];
        if (matches.length === 1 && active().some(a => a.address === terminal) && (!project || project === root)) {
          return run('agent.focus', {terminal});
        }
        board.model.sessionError = '无法在当前项目中定位唯一的活动会话。';
        ctx.notify();
      });
      return;
    }
    if (board.model.loading || !board.model.root) return;
    cx.spawn(async ctx => {
      const result = board.run(action,args);
      ctx.notify();
      await result;
      if (board === this.board) ctx.notify();
    });
  }
  refresh(cx) {
    const id = current()?.address;
    if (this.kind==='Timeline') {
      const find=(n,key)=>n?.id===key?n:n?.children?.map(c=>find(c,key)).find(Boolean);
      const panel=find(layout(),'panel');
      this.timelineWidth=panel?.size?.px;
      const visible = panel && !panel.hidden && find(panel,'panel-body')?.active==='timeline';
      if (visible && !this.history) {
        const root = this.taskRoot();
        if (this.board?.model.root !== root) {
          this.board = new Beads(root, exec, key => readTextFile(home()+'/.jcode/beads-live/'+key+'.json'));
          this.tasks = new BeadsView();
          cx.notify();
        }
        if (!this.board.reading && Date.now() >= this.board.next)
          this.taskAction(this.board,'refresh',{background:!this.board.model.missing},cx);
        return;
      }
      const active = id && visible && this.history;
      if (this.address !== (active ? id : null)) {
        this.retireTimeline();
        this.address = active ? id : null;
        this.loading = null;
        this.interrupted = false;
        cx.notify();
      }
      if (!active) return;
    }
    if (this.kind==='Context' && this.address !== id) {
      this.address = id;
      this.interrupted = false;
    }
    if (!id || this.loading) return;
    const request = this.loading = {};
    const valid = () => this.loading === request && current()?.address === id;
    const isTimeline = this.kind === 'Timeline';
    cx.spawn(async cx => {
      let confirmed = false;
      try {
        const data = await snapshot(id);
        if (!valid()) return;
        if (!data) throw Error('missing snapshot');
        let nextVersion = null;
        if (isTimeline) {
          const session = data?.context?.session;
          if (!session) throw Error('missing session');
          confirmed = true;
          if (this.id !== id || this.data?.context?.session !== session) {
            // Quote callbacks read their target at click time. Retire it before any part read.
            this.retireTimeline();
            this.data = this.version = this.id = null;
            cx.notify();
          }
          const {version, parts} = data.timeline ?? {};
          if (parts !== undefined) {
            if(!/^\d+$/.test(version)||!Number.isSafeInteger(parts)||parts<1)throw Error('invalid history');
            nextVersion = version;
            if (this.version === version && this.data?.timeline?.nodes) {
              data.timeline = this.data.timeline;
            } else {
              const chunks=[];
              for(let i=0;i<parts;i++){
                const chunk=await readTextFile(home()+'/.jcode/herdr-panels/'+id+'.timeline-'+version+'-'+i+'.part');
                if (!valid()) return;
                if(!chunk)throw Error('history changed');
                chunks.push(chunk);
              }
              data.timeline=JSON.parse(chunks.join(''));
            }
          }
          if ((parts !== undefined || data.timeline != null) && !Array.isArray(data.timeline?.nodes)) throw Error('invalid history');
        }
        if (this.id !== id || this.data?.context?.session !== data?.context?.session) {
          this.scroll = ScrollHandle.new();
          if (this.selection) { if(this.kind==='Timeline')leaveTimeline(this.selection); this.selection.page = null; this.selection.entry = null; }
          const session = data?.context?.session;
          this.selection = this.sessions.get(session) || {};
          if (session) {
            this.sessions.delete(session);
            this.sessions.set(session, this.selection);
            if (this.sessions.size > 32) this.sessions.delete(this.sessions.keys().next().value);
          }
        }
        if(this.kind==='Timeline'&&this.selection)prepareTimeline(this.selection,data?.timeline,cx);
        this.id = id;
        this.data = data;
        this.version = nextVersion;
        if (isTimeline) {
          this.timelineTarget ??= { id, selection: this.selection };
          this.lastRead = new Date();
        }
        this.interrupted = false;
      } catch (error) {
        if (valid()) {
          // Keep the last readable Context or Timeline snapshot visible.
          if (isTimeline && !confirmed) this.retireTimeline();
          this.interrupted = true;
        }
      } finally {
        if (this.loading === request) {
          this.loading = null;
          if (isTimeline && current()?.address !== id) this.retireTimeline();
          cx.notify();
        }
      }
    });
  }
  render(cx) {
    const t = theme();
    if (this.kind !== 'Timeline') return this.sessionView(cx,t);
    if (this.history) return v_flex().size_full().bg(t.background)
      .child(div().id('beads-return').px(14).py(7).flex_none().text_color(t.accent).cursor_pointer()
        .child('‹ 任务').on_click((_,ctx)=>{
          this.history=false;
          this.loading=null;
          this.retireTimeline();
          this.address=null;
          this.refresh(ctx);
          ctx.notify();
        }))
      .child(div().flex_1().min_h(0).child(this.sessionView(cx,t)));
    const board=this.board;
    if (!board || board.model.root!==this.taskRoot()) return caption(t,'正在切换项目…');
    return this.tasks.render(t,cx,board.model,(action,args,ctx)=>this.taskAction(board,action,args,ctx));
  }
  sessionView(cx,t) {
    const agent = current();
    const data = agent && agent.address === this.id && (this.kind === 'Context' || this.timelineTarget) ? this.data : null;
    const close = () => run('layout.hide', {id:'panel'});
    const title = data?.title || readable(agent?.title ?? '');
    const isContext = this.kind === 'Context';
    const head = h_flex().h(isContext ? 42 : 36).items_center().flex_none().gap(8)
      .child(h_flex().flex_1().h_full().items_center().font_semibold().child(isContext ? this.kind : (data?.timeline?.label || this.kind)).when(isContext && !!data,el=>el.id('toggle-context')
        .cursor_pointer().on_mouse_down('left',(_,cx)=>cx.stop_propagation()).tooltip(this.selection.folded?'展开上下文占用':'收起上下文占用')
        .on_click((_,cx)=>{this.selection.folded=!this.selection.folded;cx.notify();})))
      .when(Boolean(agent), el => {
        const color=t[agent.status] ?? t.muted;
        const status={working:'工作中', idle:'空闲', done:'已完成', blocked:'等待中'}[agent.status];
        return el.child(h_flex().items_center().gap(6)
          .child(div().size(6).rounded(3).bg(agent.status==='idle'?t.ansi6:color))
          .child(div().text_size(11).text_color(t.muted).child(status || agent.status)));
      })
      .child(div().id('close-panel').w(24).h(24).rounded(5).flex().items_center().justify_center().cursor_pointer()
        .hover(s => s.bg(t.hover)).on_mouse_down('left', (_,cx) => cx.stop_propagation()).on_click(close).when(isContext,e=>e.text_size(18).text_color(t.muted)).child(isContext ? '✕' : '×'));
    const interrupted = this.interrupted && agent?.address === this.address;
    const retry = () => h_flex().items_center().gap(8).py(6).flex_none()
      .child(caption(t, this.timelineTarget ? '读取中断，上次读取 '+[this.lastRead.getHours(),this.lastRead.getMinutes()].map(v=>String(v).padStart(2,'0')).join(':') : '读取中断，上次内容仍可查看'))
      .child(div().id('retry-timeline').cursor_pointer().child('重试').on_click((_, cx) => this.refresh(cx)));
    if (!isContext && data && this.timelineTarget) {
      return v_flex().size_full().px(9).text_size(12).text_color(t.foreground).bg(t.surface)
        .when(interrupted, el => el.child(retry()))
        .child(timeline(this.timelineTarget,data,t,cx,close));
    }
    const content = v_flex().id('jcode-scroll').flex_1().min_h(0).gap(8).py(8).pr(isContext ? 0 : 5)
      // The hover scrollbar overlays the rightmost Context actions on long entries.
      .when(isContext, el => el.overflow_y_scroll())
      .when(!isContext, el => el.overflow_y_scrollbar().mode('hover'))
      .track_scroll(this.scroll);
    if (!agent) content.child(caption(t, 'Select a local Jcode tab'));
    else if (!isContext) content.child(interrupted ? retry() : caption(t, '正在加载时间线…'));
    else if (!data) content.child(interrupted ? retry() : caption(t, 'Waiting for Jcode session data…'));

    else {
      if (isContext && interrupted) content.child(retry());
      content.child(context(t, data, this.selection));
    }
    return v_flex().size_full().px(15).pb(8).text_size(13).text_color(t.foreground).bg(t.surface)
      .child(head).when(this.kind === 'Timeline' && Boolean(title), el => el.child(div().text_color(t.muted).truncate().pb(8).child(title)))
      .child(div().h(1).bg(t.border).flex_none()).child(content);
  }
}
