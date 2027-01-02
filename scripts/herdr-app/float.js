import { View, div, svg } from 'gpui-kit';
import { h_flex, v_flex } from 'gpui-base';
import { agents, checking, theme, settings, shared, setShared, layout, run, props, openOverlay, closeOverlay, notify } from 'herdr';
import { current, snapshot } from './data.js';

const glyph = name => svg(`mods/workspace-chrome/${name}.svg`).size(15).flex_none();
const stop = (_, cx) => cx.stop_propagation();
const findPanel = (n, name) => n.id === name ? n : n.children?.map(c => findPanel(c, name)).find(Boolean);
function rightInset() {
  const root = layout();
  const visibleWidth = (id, fallback) => {
    const node = findPanel(root, id);
    return node && !node.hidden ? node.size?.px ?? fallback : 0;
  };
  return visibleWidth('panel', 368) + visibleWidth('graphite-tools', 50);
}
const toggleKey = 'jcode.workers';

const cardWidth = 224;
const positionKey = key => 'jcode.cardPosition.'+key;
const ownerKey = key => 'jcode.cardWindow.'+key;
const snapRange = 28;
const motion = (duration, easing='ease-out') => ({duration,easing});
const fade = (id, visible, policy, child) => div().id('fade-'+id).opacity(visible ? 1 : 0)
  .transition('opacity',policy).child(child);

// Snap the native frame on release so its hit area stays flush with the cards.
function snapDistance(start, size, edges) {
  let nearest = 0;
  for (const d of edges) {
    const delta = d - start - (d > start + size/2 ? size : 0);
    if (Math.abs(delta) <= snapRange && (!nearest || Math.abs(delta)<Math.abs(nearest))) nearest = delta;
  }
  return nearest;
}

// Only explicit completion can use the success mark. Decode old and new snapshots alike.
const workerIconColors = {
  'circle-dot': 'ansi2', 'circle-check': 'ansi2', clock: 'ansi3',
  'circle-stop': 'accent', 'circle-minus': 'accent', 'circle-help': 'ansi4',
};

function workerState(worker) {
  const status = String(worker.status ?? '').trim().toLowerCase().replace(/[- ]/g,'_');
  const reason = worker.reason?.trim();
  const state = (symbol, color, caption, fallback='', attention=false) => ({
    symbol, color, caption, attention, detail: fallback ? reason || fallback : '',
  });
  switch (status) {
    case 'running': case 'working': case 'streaming': case 'thinking': case 'busy': case 'in_progress':
      return state('spinner','ansi6',worker.progress || '');
    case 'completed': case 'done': case 'success': case 'succeeded':
      return state('circle-check','ansi6','完成');
    case 'failed': case 'crashed': case 'error':
      return state('circle-x','ansi1','失败','打开会话查看失败详情',true);
    case 'blocked': case 'needs_input': case 'waiting_for_input':
      return state('circle-pause','ansi3','阻塞','需要输入，请查看原窗口',true);
    case 'waiting_network': return state('circle-pause','ansi3','等待','等待网络恢复');
    case 'stalled': case 'unresponsive': case 'suspected_stall': case 'possibly_stuck': case 'stuck': case 'suspected_stalled':
      return state('circle-alert','ansi3','停滞','暂未收到新进展',true);
    case 'disconnected': case 'lost': case 'offline':
      return state('circle-slash','ansi3','断开','暂时无法确认连接',true);
    case 'stopped': case 'terminated': return state('circle-stop','muted','停止');
    case 'cancelled': case 'canceled': return state('circle-minus','muted','取消');
    case 'queued': case 'pending': return state('clock','muted','排队',reason);
    case 'starting': case 'spawned': case 'spawning': case 'initializing': return state('loader','accent','启动',reason);
    case 'waiting': return state('clock','muted','等待',reason);
    case 'ready': case 'idle': return state('circle-dot','muted',status==='ready'?'就绪':'空闲');
    default: return state('circle-help','muted','未知','暂时无法确认任务状态');
  }
}

function workerRows(workers) {
  const titles = workers.map(w => String(w.task || w.label || 'Worker').replace(/\s+/g,' ').trim());
  const names = workers.map(w => w.label && w.label !== w.session ? w.label : w.session?.split('_')[1]);
  const short = titles.map(task => {
    // Leave the distinguishing suffix visible even when the full title is long.
    const chars = Array.from(task);
    return chars.length > 11 ? chars.slice(0,4).join('')+'…'+chars.slice(-6).join('') : task;
  });
  return workers.map((worker,i) => {
    const task = titles[i], name = names[i];
    const state = workerState(worker);
    const same = short.indexOf(short[i]) !== short.lastIndexOf(short[i]);
    const who = name && names.indexOf(name) === names.lastIndexOf(name) ? name : '#'+(i+1);
    const title = same ? who+' · '+short[i] : short[i];
    const time = worker.lastActivity && new Date(worker.lastActivity*1000);
    const last = time && Number.isFinite(time.getTime()) ? '最近活动 '+time.toTimeString().slice(0,8) : '';
    const inactive = /^(starting|spawned|spawning|initializing|queued|pending)$/i.test(worker.status)
      || (!worker.session && /^cancelled$|^canceled$/i.test(worker.status));
    const action = worker.session ? '点击定位窗口或打开原会话' : '点击定位窗口';
    const tip = [task,name,state.caption,worker.activity,worker.reason || state.detail,last,
      inactive ? '' : action].filter(Boolean).join(' · ');
    return {...state, title, tip, inactive, height:state.detail ? 44 : 26};
  });
}

export default class Workers extends View {
  init(_, cx) {
    this.workerFirst = 0;
    this.more = false;
    if (checking()) return;
    // Layout floats always receive a frame. Use this zero-size view to host native frameless windows.
    this.host = !props().overlay;
    if (this.host) {
      this.windows = new Map();
      cx.timer.every(250, () => this.syncWindows());
      return;
    }
    this.single = props().card;
    this.key = this.single || 'stack';
    const id = props().overlay;
    // Hot reload recreates the host, but previously opened overlays can survive it.
    this.refresh(cx);
    cx.timer.every(300, cx => {
      const owner = shared(ownerKey(this.key));
      if (!props().tightFrame || (owner && owner !== id)) return closeOverlay(id);
      this.refresh(cx);
      if (this.highlightUntil <= Date.now()) {
        this.highlight = this.highlightUntil = undefined;
        cx.notify();
      }
    });
  }
  syncWindows() {
    if (!this.viewport) return;
    const pins = shared('jcode.cardPins') ?? [];
    const wanted = current() ? ['stack', ...pins] : [];
    for (const [key,{id}] of this.windows) {
      if (!wanted.includes(key)) {
        closeOverlay(id);
        this.windows.delete(key);
      }
    }
    const zoom = settings().zoom || 1;
    const width = this.viewport.width/zoom;
    const height = this.viewport.height/zoom;
    const sidebar = rightInset();
    for (const key of wanted) {
      const pinned = key !== 'stack';
      const x = Math.max(0,width-sidebar-23-cardWidth-(pinned ? cardWidth+8 : 0));
      const pinnedOffset = pins.slice(0,pins.indexOf(key)).reduce((y,k) => y + ({agents:140,changes:162,commits:184,context:82}[k] ?? 0),0);
      const y = pinned ? Math.max(40,(height-570)/2)+pinnedOffset : Math.max(40,(height-490)/2);
      // A keyed native window restores the unsnapped outer frame and ignores `at`.
      // Persist the visible top left instead, in logical units.
      const saved = shared(positionKey(key));
      const place = (value, limit, size) => Math.max(0,Math.min(value,limit-size-10));
      const left = place(saved?.x ?? x,width-sidebar,cardWidth);
      const top = place(saved?.y ?? y,height,saved?.height ?? 82);
      const live = this.windows.get(key);
      if (live) {
        // A drag already moved the native frame. Reopen only for a layout correction.
        if (saved && live.drag !== saved.drag) {
          live.drag = saved.drag;
          live.left = saved.dropX;
          live.top = saved.dropY;
        }
        if (live.left === left && live.top === top && live.zoom === zoom) continue;
        closeOverlay(live.id);
      }
      const id = openOverlay({mod:'jcode-float',kind:'window',frame:'none',
        at:{x:left*zoom,y:top*zoom},props:{card:pinned ? key : null,tightFrame:true}});
      this.windows.set(key,{id,left,top,zoom,drag:saved?.drag});
      setShared(ownerKey(key),id);
    }
  }
  jumpWorker(worker, index, cx) {
    const source = current();
    const parent = this.data?.context?.session;
    if (!source || source.address !== this.id || !parent || this.jumping) return;
    const session = worker.session;
    if (session && (session === parent || !/^session_[\w-]+$/.test(session))) {
      notify({title:'无法确认子智能体身份',body:'请刷新任务列表后重试。'});
      return;
    }
    // Older clients publish the display label in the parallel agents list.
    // Only use it within this coordinator's own Workers tab.
    const label = worker.label || this.data.agents?.[index]?.[0]?.split(' · ')[0];
    const tab = `Workers · ${parent.split('_')[1]} · ${parent.slice(-10)}`;
    const candidates = () => agents().filter(a => a.app === 'jcode' && a.address !== source.address &&
      /^[\w-]+$/.test(a.address) && (session || (a.space === source.space && a.tab_name === tab)));
    this.jumping = true;
    cx.spawn(async () => {
      try {
        const identities = new Map();
        await Promise.all(candidates().map(async a => {
          const data = await snapshot(a.address).catch(() => null);
          const id = session ? data?.context?.session : data?.timeline?.label ?? data?.timelineLabel;
          if (typeof id === 'string' && id.trim()) identities.set(a.address,id);
        }));
        const focus = current();
        if (focus?.address !== source.address || focus.space !== source.space || this.id !== source.address ||
            this.data?.context?.session !== parent) return;
        // New or unreadable terminals may already host the requested session.
        const live = candidates();
        const unknown = live.some(a => !identities.has(a.address));
        const targets = live.filter(a => identities.has(a.address) && identities.get(a.address) === (session || label));
        const target = targets.find(a => a.space === source.space) ?? targets[0];
        if (target && (session || (!unknown && targets.length === 1))) {
          run('agent.focus', {terminal:target.address});
        } else if (unknown) {
          notify({title:'暂时无法确认子智能体窗口', body:'部分窗口快照不可用，请稍后重试。'});
        } else if (session) {
          // A new tab takes time to register. Suppress rapid repeated clicks across overlays.
          const key = 'jcode.openWorker.'+session;
          if (Date.now()-shared(key) < 4000) {
            notify({title:'正在打开原会话',body:'请稍候再定位窗口。'});
            return;
          }
          setShared(key,Date.now());
          run('tab.new', {space:source.space, argv:['jcode','--fresh-spawn','--resume',session]});
        } else {
          notify({title:'未找到对应的子智能体窗口', body:'请更新 Jcode 客户端以按会话打开。'});
        }
      } finally { this.jumping = false; }
    });
  }
  refresh(cx) {
    const id = current()?.address;
    if (this.loading || !id) return;
    this.loading = true;
    cx.spawn(async cx => {
      const data = await snapshot(id).catch(() => null);
      this.loading = false;
      if (current()?.address !== id) return;
      const changed = this.id !== id;
      const [action, at] = data?.panel ?? [];
      const focus = JSON.stringify(data?.documentFocus ?? null);
      const focusChanged = focus !== JSON.stringify(this.data?.documentFocus ?? null);
      const panelRequest = 'jcode.lastPanelRequest.' + id;
      const explicit = !this.single && at && at !== shared(panelRequest) && Date.now() - at < 3000;
      if (explicit) setShared(panelRequest,at);
      if (!this.single && (explicit || (data && focusChanged))) {
        const panel = findPanel(layout(), 'panel');
        const active = panel && !panel.hidden ? findPanel(panel, 'panel-body')?.active : null;
        if (!explicit || action === 'documents') {
          // A content refresh must not reopen a manually dismissed panel.
          const key = 'jcode.documentFocus.' + id;
          const open = explicit ? active !== 'documents' : !!data.documentFocus && shared(key) !== focus;
          if (open) {
            run('layout.select', {stack:'panel-body', child:'documents'});
            run('layout.show', {id:'panel'});
          } else if (active === 'documents' && (explicit || (!changed && !data.documentFocus))) {
            run('layout.hide', {id:'panel'});
          }
          setShared(key, focus);
        } else if (action === 'panel') run('layout.toggle', { id:'panel' });
        else if (action === 'tree') {
          run('layout.select', {stack:'panel-body', child:'tree'});
          run('layout.show', {id:'panel'});
        } else if (action === 'hide' || (action === 'timeline' && active === 'timeline')) {
          if (active === 'timeline' || active === 'tree') run('layout.hide', { id:'panel' });
        } else {
          run('layout.select', {stack:'panel-body', child:'timeline'});
          run('layout.show', {id:'panel'});
        }
      }
      if (changed || this.data?.context?.session !== data?.context?.session) {
        this.workerFirst = 0;
        this.workerAnchor = undefined;
        this.highlight = this.highlightUntil = undefined;
      }
      if (changed) this.more = false;
      // Replaying a terminal snapshot must not undo a later manual collapse.
      const requestKey = 'jcode.lastWorkerRequest.' + id;
      if (!this.single && data?.workers && data.workers !== shared(requestKey)) {
        setShared(requestKey,data.workers);
        setShared(toggleKey,true);
        setShared('jcode.collapsed.agents',false);
      } else if (!this.single && !changed && this.data?.workers && data && !data.workers) {
        setShared('jcode.collapsed.agents',true);
      }
      if (!changed && !focusChanged && this.data?.used === data?.used && this.data?.limit === data?.limit
          && this.data?.context?.session === data?.context?.session
          && this.data?.context?.sessionCache === data?.context?.sessionCache
          && JSON.stringify(this.data?.workerTasks) === JSON.stringify(data?.workerTasks)
          && JSON.stringify(this.data?.agents) === JSON.stringify(data?.agents)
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
    if (this.host) {
      this.viewport = globalThis.window.viewport_size();
      return div();
    }
    const agent = current();
    if (!agent || shared(toggleKey) === false) return div();
    const data = agent.address === this.id ? this.data : null;
    if (!data) return div();
    const t = theme();
    const cacheColor = t.ansi6;
    const pins = shared('jcode.cardPins') ?? [];
    const visible = key => this.single ? key === this.single : !pins.includes(key);
    const overview = data.overview;
    const files = overview?.files ?? [];
    const commits = data.commits ?? [];
    const workers = data.workerTasks ?? (data.agents ?? []).map(([title, detail]) => ({
      task: detail && !detail.startsWith('turn-step:') ? detail : title.split(' · ')[0],
      status: title.split(' · ')[1] ?? ''
    }));
    const closed = key => shared('jcode.collapsed.'+key) === true;
    const showWorkers = workers.length > 0 || data.workers || this.single==='agents';
    const showCommits = commits.length > 0 || data.unpushed != null;
    const stack = v_flex().id('motion-stack').relative().w(cardWidth).gap(4).text_size(12).text_color(t.foreground)
      .on_mouse_down('left',e=>{ this.press = e.position; })
      .on_window_mouse_up('left',e=>{
        const down = this.press;
        this.press = null;
        if (!down || !e.bounds || Math.hypot(e.position.x-down.x,e.position.y-down.y)<3) return;
        const zoom = settings().zoom || 1;
        const view = globalThis.window.viewport_size();
        const inset = rightInset();
        const right = view.width/zoom-10;
        const edges = [10,right];
        if (inset) edges.push(right-inset-10);
        const b = e.bounds;
        const dx = snapDistance(b.x/zoom,b.width/zoom,edges);
        const dy = snapDistance(b.y/zoom,b.height/zoom,[10,view.height/zoom-10]);
        const dropX = b.x/zoom, dropY = b.y/zoom;
        setShared(positionKey(this.key),{
          drag:Date.now(), dropX, dropY, x:dropX+dx, y:dropY+dy, height:b.height/zoom,
        });
      });
    const card = key => v_flex().w_full().flex_none().rounded(10).bg(t.surface).border_1().border_color(this.hover===key ? t.ansi4 : t.border);
    const text = (s, color=t.foreground, size=12) => div().text_size(size).text_color(color).child(String(s));
    const click = (el,id,fn) => el.id(id).cursor_pointer().on_mouse_down('left',stop)
      .on_click((_,cx) => { cx.stop_propagation(); fn(); cx.notify(); });
    const openTab = child => {
      run('layout.select', {stack:'panel-body', child});
      run('layout.show', {id:'panel'});
    };
    const icon = (name, color=t.muted) => svg('mods/jcode-float/'+name+'.svg').size(15).flex_none().text_color(color);
    const colors = {agents:t.accent,changes:t.working,commits:t.ansi2,context:t.ansi4};
    const heading = (key,title,summary,action,toggle,summaryAction) => {
      const hot = this.hover === key;
      const timing = hot ? motion(120) : motion(100,'ease-in-out');
      const pinned = pins.includes(key);
      const link = key==='changes' || key==='context';
      const titleRow = h_flex().items_center().gap(5).h(28).flex_1().min_w(0)
        .child(text(title,t.foreground,13).font_semibold())
        .when(link && !hot && !pinned, e => e.child(text('↗',t.muted,11)));
      const pin = () => {
        this.hover = null;
        setShared('jcode.cardPins',pinned ? pins.filter(id=>id!==key) : [...pins,key]);
      };
      const control = (symbol,fn,id,tip,color) => click(h_flex().w(22).h(26).items_center().justify_center()
        .rounded(5).hover(s=>s.bg(t.selected)).child(glyph(symbol).text_color(color)),id,fn).tooltip(tip);
      const group = h_flex().items_center().gap(3).h(28).rounded(6).pr(5)
        .relative().child(fade('header-'+key,hot,timing,div().size_full().rounded(6).bg(t.hover)).absolute().top(0).left(0).size_full())
        .child(h_flex().w(27).h(28).relative().items_center().justify_center().cursor_grab()
          .child(fade('symbol-'+key,!hot,timing,icon(key,colors[key])))
          .child(fade('grip-'+key,hot,timing,icon('grip',t.ansi4)).absolute().left(6).top(6)))
        .child(click(titleRow,'head-'+key,action))
        .child(fade('pin-'+key,hot || pinned,timing,hot || pinned
          ? control('pin',pin,'pin-'+key,pinned ? '取消固定，返回卡片组' : '固定为独立浮窗',pinned ? t.ansi4 : t.foreground)
          : h_flex().w(22).h(26).items_center().justify_center().child(glyph('pin').text_color(t.foreground))))
        .child(click(summary,'summary-'+key,summaryAction || action))
        .when(!!toggle,e=>e.child(control(closed(key)?'chevron-right':'chevron-down',toggle,'toggle-'+key,
          closed(key)?'展开':'收起',t.muted)));
      const pad = key==='agents' ? 3 : 5;
      return v_flex().h(28+2*pad).px(4).py(pad).id('header-'+key).on_hover((over,cx)=>{
        if (over) this.hover=key;
        else if (this.hover===key) this.hover=null;
        cx.notify();
      }).child(group);
    };
    const row = () => h_flex().h(22).flex_none().items_center().gap(8).px(7).rounded(5).hover(s=>s.bg(t.hover));
    const list = (key,rows) => v_flex().id('list-'+key).max_h(rows*22).px(6).overflow_y_scrollbar().mode('hover');
    const section = (key,title,summary,body,bodyHeight,summaryAction) => {
      const toggle = () => setShared('jcode.collapsed.'+key,!closed(key));
      const changes = key === 'changes';
      if (!visible(key)) return;
      const panel = card(key).child(heading(key,title,summary,changes ? () => openTab(key) : toggle,toggle,summaryAction));
      // Keep the clipped body mounted so a second click can reverse the native transition.
      const rows = changes ? Math.min(5,Math.max(1,files.length))
        : Math.min(6,Math.min(commits.length,this.more ? 8 : 3)
          + Number(commits.length>3));
      // The 224px frame includes a 1px border on both sides.
      const bottomPadding = key==='agents' ? 2 : 8;
      const content = v_flex().id('fold-'+key).flex_none().overflow_hidden()
        .h(closed(key) ? 0 : (bodyHeight ?? rows*22)+bottomPadding)
        .transition('height',closed(key) ? motion(140,'ease-in-out') : motion(180))
        .child(v_flex().flex_none().pb(bottomPadding).child(changes ? click(body,'open-changes',()=>openTab(key)) : body));
      panel.child(content);
      stack.child(panel);
    };
    if (showWorkers) {
      const items = workerRows(workers);
      const running = items.filter(r => r.symbol === 'spinner').length;
      const attention = items.filter(r => r.attention).length;
      const count = [running && running+' 运行',attention && attention+' 待办'].filter(Boolean).join(' · ')
        || (items.length && items.every(r => r.symbol === 'circle-check') ? items.length+' 完成' : items.length+' 项');
      // A native scroll offset can change before the overlay repaints. Derive both
      // the visible rows and the footer from one cursor, including variable heights.
      const last = Math.max(0,items.length-4);
      const move = index => {
        this.workerFirst = Math.max(0,Math.min(last,index));
        this.workerAnchor = this.workerFirst ? workers[this.workerFirst]?.session : undefined;
      };
      const anchor = this.workerAnchor ? workers.findIndex(w=>w.session===this.workerAnchor) : -1;
      const first = Math.min(anchor >= 0 ? anchor : this.workerFirst || 0,last);
      const end = Math.min(items.length,first+4);
      const page = items.slice(first,end);
      const height = page.reduce((h,item)=>h+item.height,0) || 30;
      const listBody = v_flex().id('list-agents').h(height).px(6).on_scroll_wheel((event,cx)=>{
        if (!last || !event.delta.y) return;
        move(first + (event.delta.y > 0 ? -1 : 1));
        cx.stop_propagation();
        cx.notify();
      });
      if (!items.length) listBody.child(text('暂无子智能体',t.muted).px(7));
      page.forEach(({symbol,color,caption,title,detail,tip,height:rowHeight},index) => {
        const i = first+index;
        const busy = symbol === 'spinner';
        const tint = t[workerIconColors[symbol] || color] ?? t[color];
        const mark = busy || symbol === 'clock' || symbol === 'circle-check'
          ? glyph(symbol).text_color(tint) : icon(symbol,tint);
        const line = h_flex().h(detail ? 20 : 26).items_center().gap(4)
          .child(text(title, color==='muted' || symbol==='circle-check' ? t.muted : t.foreground).min_w(0).flex_1().truncate());
        if (caption) line.child(text(caption,busy ? t.muted : t[color],11).flex_none());
        const copy = v_flex().flex_1().min_w(0).pt(detail ? 2 : 0).child(line);
        if (detail) copy.child(text(detail,t[color],11).truncate());
        const target = workers[i].session || i;
        const entry = h_flex().items_start().h(rowHeight).flex_none().pl(7).pr(10).gap(6).rounded(5)
          .when(this.highlight === target,e=>e.bg(t.selected)).hover(s=>s.bg(t.hover))
          .id('worker-'+i).tooltip(tip).on_mouse_down('left',stop)
          .child(busy && !closed('agents') ? mark.mt(5).spin(900) : mark.mt(5)).child(copy);
        if (!items[i].inactive) entry.cursor_pointer().on_click((_,cx)=>{
          cx.stop_propagation();
          this.jumpWorker(workers[i],i,cx);
        });
        listBody.child(entry);
      });
      const body = v_flex().child(listBody);
      const more = items.length>4;
      if (more) {
        const bottom = end === items.length;
        const hint = bottom ? '回到顶部' : first ? '下一组' : '下方还有 '+(items.length-end)+' 项';
        body.child(click(h_flex().h(26).px(12).items_center().justify_between().hover(s=>s.bg(t.hover))
          .child(text((first+1)+'–'+end+' / '+items.length,t.muted,11))
          .child(h_flex().items_center().gap(4).child(text(hint,t.muted,11))
            .child(icon(bottom ? 'arrow-up' : 'arrow-down').size(13))),
          'workers-more',()=>move(bottom ? 0 : end)));
      }
      const locate = () => {
        setShared('jcode.collapsed.agents',false);
        const i = items.findIndex(item=>item.attention);
        move(i);
        this.highlight = workers[i].session || i;
        this.highlightUntil = Date.now()+1300;
      };
      section('agents','子智能体',text(count,attention ? t.ansi3 : t.muted,11).flex_none(),body,
        height+(more ? 26 : 0),attention ? locate : null);
    }
    const diff = (added,removed) => h_flex().items_center().gap(6)
      .child(text(added == null ? '–' : '+'+added,t.ansi2,11))
      .child(text(removed == null ? '–' : '−'+removed,removed ? t.ansi1 : t.muted,11));
    if (overview) {
      const body = list('changes',5);
      for (const file of files) body.child(row().id('file-'+file.path).tooltip(file.path)
        .child(text(file.status,file.status==='M' ? t.ansi3 : file.status==='D' ? t.ansi1 : t.ansi2,11).w(15))
        .child(text(file.path.split(/[\\/]/).pop()).min_w(0).flex_1().truncate())
        .child(diff(file.added,file.removed)));
      if (!files.length) body.child(text('暂无文件变更',t.muted).px(7));
      const total = k => files.reduce((n,f)=>n+f[k],0);
      const stats = closed('changes') && files.length && files.every(f=>f.added!=null && f.removed!=null)
        ? diff(total('added'),total('removed')) : text(files.length+' 个文件',t.muted,11);
      section('changes','Changes',stats,body);
    }
    if (showCommits) {
      const body = list('commits',6);
      const more = this.more;
      const shown = commits.slice(0,more ? commits.length : 3);
      shown.forEach((c,i) => {
        const color = i<data.unpushed ? cacheColor : t.muted;
        const mark = h_flex().w(15).h(22).relative().items_center().justify_center();
        if (shown.length>1) mark.child(div().absolute().left(7).top(i===0 ? 11 : 0)
          .w(1).h(i===0 || i===shown.length-1 ? 11 : 22).bg(t.border));
        mark.child(div().size(7).rounded(4).bg(color));
        body.child(row().id('commit-'+c.hash).tooltip(c.hash+'  '+c.subject).child(mark)
          .child(text(c.hash.slice(0,7),color,10).flex_none())
          .child(text(c.subject).flex_1().min_w(0).truncate()).child(text(c.age,t.muted,11)));
      });
      if (commits.length>3) body.child(click(row().pl(30).child(text(more ? '收起' : '查看全部 '+commits.length+' 条',t.muted,11))
        .child(glyph(more ? 'chevron-up' : 'chevron-right')),'more-commits',()=>{this.more=!more;}));
      section('commits','Commits',text(data.unpushed==null ? '' : data.unpushed ? data.unpushed+' 未推送' : '已同步',t.muted,11),body);
    }
    if (visible('context') && (overview || data.context)) {
      const used = data.limit>0 && data.used!=null ? Math.max(0,data.used/data.limit) : null;
      const cache = data.context?.sessionCache;
      const amount = n => n>=1000 ? Math.round(n/1000)+'K' : String(n);
      const remaining = used==null ? '—' : amount(Math.max(0,data.limit-data.used));
      const stats = h_flex().gap(4).items_center().child(text(used==null?'—':(100*used).toFixed(1)+'%',t.ansi4).font_semibold())
        .child(text('剩余 '+remaining,t.muted,11));
      const bar = div().relative().w_full().h(5).rounded(3).bg(t.border).overflow_hidden();
      if (used) bar.child(div().h_full().w((100*Math.min(1,used)).toFixed(2)+'%').bg(t.ansi4).rounded(3));
      // One tick per 16K tokens, thinning only when ticks would overlap.
      const step = 16000 * Math.max(1, Math.ceil(data.limit / (16000 * 64)));
      for (let n=step; n<data.limit; n+=step) {
        bar.child(div().absolute().top(0).left((100*n/data.limit)+'%').w(1).h(5).bg(t.surface+'88'));
      }
      const footer = h_flex().h(34).items_center().gap(6);
      footer.child(text(used==null?'—':amount(data.used)+' / '+amount(data.limit)));
      footer.child(div().flex_1()).child(h_flex().items_center().gap(5).id('cache-hit').tooltip('会话累计缓存读取量占累计提示词量的比例')
        .child(icon('cache',cacheColor)).child(text(cache==null ? '—' : (cache*100).toFixed(2)+'%',cacheColor).font_semibold()));
      const open = () => openTab('context');
      stack.child(card('context').child(heading('context','上下文',stats,open))
        .child(click(v_flex().px(13).child(bar).child(footer),'open-context',open)));
    }
    return stack;
  }
}
