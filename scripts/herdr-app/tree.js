import { View, div, svg } from 'gpui-kit';
import { h_flex, v_flex, Input, InputState, ScrollHandle } from 'gpui-base';
import { checking, layout, home, run, theme, readTextFile, writeTextFile } from 'herdr';
import { current, snapshot, readable } from './data.js';

const find = (node, id) => node?.id === id ? node : node?.children?.map(c => find(c,id)).find(Boolean);
const roles = {user:'用户',assistant:'助手',summary:'摘要'};
const tools = {
  terminal:['终端','terminal'],bash:['终端','terminal'],browser:['浏览器','browser'],
  read:['读取','file'],write:['写入','edit'],edit:['编辑','edit'],apply_patch:['补丁','edit'],
  agentgrep:['检索','file'],swarm:['协作','agent'],codemode:['代码','code'],batch:['批量','code'],
  timeline:['任务','agent'],websearch:['搜索','browser'],webfetch:['网页','browser'],
};
const kind = e => e.kind ?? (Object.hasOwn(roles,e.role) ? e.role : 'tool');
const isTool = e => kind(e) === 'tool';
const role = e => isTool(e) ? tools[e.role]?.[0] || e.role : roles[kind(e)];
const filters = [['全部事件',()=>true],['仅对话',e=>!isTool(e)],['仅工具',isTool],['失败工具',e=>isTool(e)&&e.isError===true]];
function preview(e) {
  let value = e.intent?.trim() || e.text;
  if (isTool(e) && !e.intent?.trim()) {
    value = value.replace(/^\[[\w.-]+\]\s*/, '').replace(/^(?:result|console|query):\s*/i,'');
    if (/^(?:error: )?error: tool outcome unknown/i.test(value)) return '工具执行结果未确认';
    if (/^No terminal event before max wait/i.test(value)) return '等待终端任务完成';
    if (/^Spawned new agent:/i.test(value)) return '启动子智能体';
    if (/^[{[]/.test(value) && value.length < 32768) {
      try {
        const info = JSON.parse(value);
        value = [info.intent,info.error,info.message,info.output,info.state].find(v=>typeof v==='string' && v.trim()) || role(e)+'回执';
      } catch { value = role(e)+'回执'; }
    }
  }
  return value.replace(/^#{1,6}\s+/gm,'').replace(/\*\*(.+?)\*\*/g,'$1')
    .replace(/\x60([^\x60\n]+)\x60/g,'$1').replace(/\[([^\]]+)\]\([^)]+\)/g,'$1')
    .replace(/\s+/g,' ').trim() || '…';
}
const label = e => `${e.number == null ? '' : '#'+e.number+' '}${role(e)}  ${preview(e)}`;
const ROW = 28, RANGE_SIZE = 20;

// Only the selected card has a variable height. Keep it mounted and subtract
// its extra height when mapping scroll positions back to event indices.
function windowRows(scroll, offsets, selected, jumping) {
  const count = offsets.length-1;
  const height = scroll.viewport_size()?.height || 960;
  const extra = Math.max(0, (scroll.content_size()?.height || 0) - offsets[count] - 12);
  const y = scroll.offset()?.y || 0;
  const indexAt = px => {
    if (selected >= 0) px -= Math.min(extra, Math.max(0,px-offsets[selected]));
    let lo=0, hi=count;
    while (lo<hi) {
      const mid = Math.floor((lo+hi)/2);
      if (offsets[mid+1]<=px) lo=mid+1; else hi=mid;
    }
    return lo;
  };
  const from = jumping ? selected - Math.ceil(height/ROW) : indexAt(y);
  const to = jumping ? selected + Math.ceil(height/ROW) : indexAt(y+height);
  return [Math.max(0,from-10),Math.min(count,to+11)];
}

// A branch owns only its suffix. Index forks independently of snapshot order.
function indexTree(tree, liveStart=Infinity) {
  const forks = new Map(), rows = [], seen = new Set();
  for (const b of tree.branches) {
    if (!forks.has(b.parent)) forks.set(b.parent, []);
    forks.get(b.parent).push(b);
  }
  function children(parent, path) {
    const siblings = forks.get(parent) || [];
    // Keep the distinguishing suffix visible when retries start with the same prompt.
    const titles = siblings.length > 1 ? siblings.map(b=>Array.from(b.entries.length ? preview(b.entries[0]) : '')) : [];
    let shared = 0;
    while (titles.length && shared < titles[0].length && titles.every(t=>t[shared] === titles[0][shared])) shared++;
    for (const [i,b] of siblings.entries()) {
      if (seen.has(b.id)) continue;
      seen.add(b.id);
      const first = rows.length;
      visit(b.entries, [...path,b]);
      if (titles.length && rows[first]) {
        rows[first].branchNumber = i+1;
        if (shared >= 12 && shared < titles[i].length) {
          const prefix = titles[i].slice(0,4).join('').trimEnd();
          rows[first].branchTitle = prefix+'…'+titles[i].slice(shared-4).join('').replace(/^[\s，。、,·]+/,'');
        }
      }
    }
  }
  function visit(entries, path) {
    const messages = new Map();
    let previous;
    for (const [i,entry] of entries.entries()) {
      const row = {entry,path,branch:path.at(-1),fork:forks.has(entry.id)};
      if (kind(entry) === 'user' || kind(entry) === 'assistant') {
        row.index = i;
        previous = row;
        messages.set(entry.id,row);
        const g = entry.group;
        if (g) Object.assign(row,{toolCount:g.tools,summaryCount:g.summaries,toolFailed:g.failed,
          groupCurrent:g.containsCurrent && (liveStart === Infinity || (!path.length && i >= liveStart))});
      } else {
        const owner = entry.ownerId == null ? previous : messages.get(entry.ownerId);
        if (owner) {
          row.ownerId = owner.entry.id;
          // A leading live suffix belongs to the last base message but is absent from its totals.
          if (!owner.entry.group || (!path.length && i >= liveStart && owner.index < liveStart)) {
            if (kind(entry) === 'summary') owner.summaryCount = (owner.summaryCount || 0) + 1;
            else owner.toolCount = (owner.toolCount || 0) + 1;
            if (entry.current) owner.groupCurrent = true;
            if (isTool(entry) && entry.isError === true) owner.toolFailed = true;
          }
        }
      }
      rows.push(row);
      children(entry.id,path);
    }
  }
  children(null,[]);
  visit(tree.entries,[]);
  return rows;
}

function scope(tree, row) {
  const {entry,branch} = row;
  const main = branch ? [] : tree.entries.slice(tree.entries.findIndex(e => e.id === entry.id) + (kind(entry) === 'user' ? 0 : 1));
  const branches = branch ? [branch] : [];
  const forks = new Map();
  for (const b of tree.branches) {
    if (!forks.has(b.parent)) forks.set(b.parent,[]);
    forks.get(b.parent).push(b);
  }
  const events = [...main, ...(branch?.entries || [])];
  for (const e of events) {
    for (const b of forks.get(e.id) || []) {
      branches.push(b);
      events.push(...b.entries);
    }
  }
  return {main,branches,count:events.length};
}

export default class Tree extends View {
  async unpack(id, meta) {
    if (meta?.parts == null) return meta;
    const {session,revision,parts} = meta;

    if (!Number.isSafeInteger(parts) || parts < 1 || !/^[\w-]+$/.test(revision)) throw Error('invalid parts');
    // Parts are immutable per revision, but the bridge publishes errors separately.
    const latest = tree => tree.error === meta.error ? tree : {...tree,error:meta.error};
    if (this.id === id && this.base?.revision === revision && this.session === session) return latest(this.base);
    const chunks = [];
    for (let i=0; i<parts; i++) {
      const chunk = JSON.parse(await readTextFile(`${home()}/.jcode/herdr-panels/${id}.tree-${revision}-${i}.json`));
      if (typeof chunk !== 'string') throw Error('missing part');
      chunks.push(chunk);
    }
    const tree = JSON.parse(chunks.join(''));
    if (tree.session !== session || tree.revision !== revision) throw Error('stale parts');
    return latest(tree);
  }
  init(_,cx) {
    this.input = InputState.new({placeholder:'搜索内容、角色或 #编号'});
    this.input.on('change',(_,cx) => { this.stage = null; this.locate(0); cx.notify(); });
    this.input.on('submit',(_,cx) => { this.locate(1); cx.notify(); });
    this.writes = new Map();
    this.reset();
    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(60,cx => {
      // A reveal targets a direct child. Keep the same spacers until GPUI
      // has laid out the new window and consumed the scroll request.
      if (this.active && this.reveal != null) {
        if (this.reveal === this.requested) {
          this.reveal = this.requested = this.jump = null;
          this.readY = this.scroll.offset().y;
        } else {
          this.requested = this.reveal;
          // ScrollHandle reveals a child in one step. Compensate for that
          // movement on the first frame, then ease the rows back to zero.
          if (this.follow && this.arrival && !this.searching) {
            const dy = this.scroll.content_size().height - this.scroll.viewport_size().height - this.scroll.offset().y - 6;
            const motion = this.motion = {id:Date.now(),dy:Math.min(ROW*3,Math.max(0,dy)),start:true};
            cx.timer.after(24,cx => {
              if (this.motion !== motion) return;
              motion.start = false;
              cx.notify();
            });
          }
          this.scroll.scroll_to_item(this.reveal);
        }
        cx.notify();
        return;
      }
      if (this.active) this.trackReading();
      if (this.active && this.windowed && Math.abs(this.scroll.offset().y-this.lastY) >= ROW*3) cx.notify();
    });
    cx.timer.every(500,cx => this.refresh(cx));
  }
  reset() {
    this.scroll = ScrollHandle.new();
    this.origin = null;
    this.past = [];
    this.future = [];
    this.motion = this.arrival = null;
    this.follow = true;
    this.readY = 0;
    this.rows = [];
    this.search = this.requested = null;
    this.lastY = this.rangePage = 0;
    this.filter = 0;
    this.filterMenu = false;
    this.searching = false;
    this.windowed = false;
    this.reveal = null;
    this.open = new Set();
    this.openGroups = new Set();
    this.busy = this.pending = this.receiptError = null;
    this.page = this.detailId = null;
    this.details = false;
    this.selected = this.stage = this.message = this.jump = this.pendingNumber = null;
    this.input.set_value('');
  }
  trackReading() {
    if (this.jump != null) return;
    const y = this.scroll.offset().y;
    // Shorter replies and a new session can clamp the offset at the bottom.
    const remaining = this.scroll.content_size().height - this.scroll.viewport_size().height - y;
    if (y < this.readY && remaining > 1) this.follow = false;
    if (y > this.readY && !this.detailId && !this.searching && !this.input.value().trim() &&
        remaining <= ROW) this.follow = !this.filter;
    this.readY = y;
  }
  watch(cx,id,session,opening) {
    const at = Date.now();
    if (!session || !/^[\w-]+$/.test(id) || (!opening && at-this.watchAt < 3000)) return;
    this.watchAt = at;
    cx.spawn(async () => {
      try {
        await writeTextFile(`${home()}/.jcode/herdr-panels/${id}.tree-watch.json`,JSON.stringify({session,at}),null);
      } catch { /* Retry on the next renewal. */ }
    });
  }
  visible() {
    const panel = find(layout(),'panel');
    return panel && !panel.hidden && find(panel,'panel-body')?.active === 'tree';
  }
  refresh(cx) {
    const id = current()?.address;
    if (!id || !this.visible()) {
      this.active = false;
      this.stage = null;
      return;
    }
    if (this.loading) return;
    this.loading = true;
    const wasActive = this.active;
    cx.spawn(async cx => {
      let data, tree, failed = false;
      try {
        data = await snapshot(id);
        tree = await this.unpack(id,data?.tree);
        failed = !!tree && (!Array.isArray(tree.entries) || !Array.isArray(tree.branches));
      }
      catch { failed = true; }
      this.loading = false;
      if (current()?.address !== id || !this.visible() || (wasActive && !this.active)) return;
      const session = data?.tree?.session || data?.context?.session || data?.treeLive?.session;
      const tail = data?.treeLive;
      const live = session && tail?.session === session && Array.isArray(tail.entries) &&
        (tail.baseRevision == null || tail.baseRevision === (data.tree?.revision ?? '')) ? tail : null;
      const changed = id !== this.id || session !== this.session;
      const opening = !this.active || changed;
      this.watch(cx,id,session,opening);
      const [action, at] = data?.panel || [];
      const explicit = action === 'tree' && at && Date.now()-at < 3000 && (changed || this.at !== at);
      if (changed) this.reset();
      this.receipts = !!data?.treeReceipts;
      const key = JSON.stringify([id,session]);
      const write = this.writes.get(key);
      if (changed && write && !write.unknown) this.pending = write;
      // A read may have its own receipt while a timed-out write remains unresolved.
      for (const request of new Set([this.pending,write])) {
        if (!request) continue;
        const ack = [data?.treeRejected,data?.treeAck].find(a => a?.session === session && a?.requestId === request.id);
        if (ack?.state === 'done' || ack?.state === 'error') {
          if (write?.unknown && request.op === 'list' && ack.state === 'done' && !failed && !live && !tree?.error) {
            write.reviewedRevision = tree?.revision;
          }
          if (request === write) this.writes.delete(key);
          if (this.pending === request) this.pending = null;
          this.receiptError = ack.state === 'error' ? ack.message || '操作失败' : null;
          cx.notify();
        } else if (!request.unknown && Date.now()-request.at > 30000) {
          this.pending = null;
          request.unknown = true;
          this.receiptError = '未收到执行结果，请刷新确认，避免重复操作';
          cx.notify();
        } else if (ack?.state === 'accepted' && !request.accepted) {
          request.accepted = true;
          cx.notify();
        }
      }
      this.write = this.writes.get(key);
      if (explicit) this.pendingNumber = data.treeNumber;
      if (failed && live) {
        tree = changed ? null : this.base;
        failed = false;
      }
      if (failed) {
        this.loadFailed = true;
        Object.assign(this,{id,session,at,active:true});
        this.stage = null;
        if (changed) this.tree = this.base = this.live = null;
        if (opening && !data?.treeWatch && session) this.send('list',cx);
        this.message = data?.tree?.error || '会话树分片尚未就绪，正在重试…';
        cx.notify();
        return;
      }
      const recovered = this.loadFailed;
      if (recovered) this.message = null;
      this.loadFailed = false;
      const base = tree;
      const updated = changed || base?.revision !== this.base?.revision || !!base !== !!this.base ||
        live?.revision !== this.live?.revision || !!live !== !!this.live;
      if (live) {
        const historical = e => e.current ? {...e,current:false} : e;
        tree = updated ? {...base,session,error:null,
          entries:[...(base?.entries || []).map(historical),...live.entries],
          branches:(base?.branches || []).map(b=>({...b,entries:b.entries.map(historical)}))
        } : this.tree;
      }
      const details = data?.treeDetails === true;
      if (details !== this.details) cx.notify();
      this.details = details;
      const p = this.page, reply = data?.treeDetail;
      if (!details || p?.revision !== base?.revision || p?.id !== this.detailId) this.page = null;
      else if (p?.loading) {
        const error = [data.treeRejected,data.treeAck].find(a => a?.requestId === p.requestId && a.session === session && a.state === 'error');
        if (reply?.requestId === p.requestId && reply.revision === p.revision && reply.id === p.id &&
            reply.offset === p.offset && typeof reply.text === 'string' &&
            (reply.next === null || (Number.isSafeInteger(reply.next) && reply.next > p.offset))) {
          Object.assign(p,{loading:false,text:reply.text,next:reply.next});
          cx.notify();
        } else if (error || Date.now() > p.expiresAt) {
          Object.assign(p,{loading:false,error:error?.message || '详情读取超时'});
          cx.notify();
        }
      }
      if (!recovered && !opening && !explicit && !updated && tree?.error === this.tree?.error && data?.title === this.title) return;
      if (updated) {
        if (!opening) this.trackReading();
        if (this.stage) this.follow = false;
        this.rows = tree ? indexTree(tree,live ? base?.entries.length ?? 0 : Infinity) : [];
        this.stage = this.message = null;
      }
      const arrived = tree && !this.tree;
      Object.assign(this,{id,session,base,live,tree,at,active:true,title:data?.title});
      if (opening || explicit) this.endSearch();
      if (opening) this.openGroups.clear();
      if (explicit || opening || arrived) {
        this.stage = null;
        if (tree && this.pendingNumber != null) {
          const target = this.rows.find(r => String(r.entry.number) === String(this.pendingNumber));
          if (!target) this.message = '未找到 #' + this.pendingNumber;
          else this.select(target);
          this.pendingNumber = null;
        } else {
          this.selectCurrent();
          if (opening && !explicit && !data?.treeWatch && session) this.send('list',cx);
        }
      } else if (updated && this.follow && !this.searching && !this.input.value().trim()) {
        const previous = this.selected;
        this.selectCurrent();
        this.arrival = {fresh:previous !== this.selected};
      }
      cx.notify();
    });
  }
  canRead(row) {
    return this.details && this.base?.revision && row.entry.truncated === true &&
      this.detailId === row.entry.id && !this.live?.entries.includes(row.entry);
  }
  send(op,cx,row,offset=0,previous=[]) {
    const {id,session,tree} = this;
    const detail = op === 'detail';
    if (this.live && op !== 'list' && !detail) return;
    if (checking() || this.pending || this.busy || !session || id !== current()?.address || !/^[\w-]+$/.test(id)) return;
    if (!['detail','list','jump','keep','summary','drop','switch','delete'].includes(op)) return;
    const mutation = !['detail','list','jump'].includes(op);
    if (mutation && this.write) return;
    if (op === 'switch' && this.stage !== 'switch') return;
    if (['drop','delete'].includes(op) && this.stage !== 'confirm') return;
    if (op !== 'list' && (!this.rows.includes(row) || (!detail && !!row.branch !== ['switch','delete'].includes(op)))) return;
    const command = {op,session,revision:tree?.revision || '',id:row?.branch?.id ?? row?.entry.id ?? ''};
    if (op === 'jump') {
      if (!command.revision || !command.id || kind(row.entry) === 'summary') return;
    }
    const request = {id:Date.now().toString(36)+'-'+Math.random().toString(36).slice(2),at:Date.now()};
    if (detail) {
      if (!this.canRead(row) || this.page?.loading || !Number.isSafeInteger(offset) || offset < 0) return;
      Object.assign(command,{id:row.entry.id,offset,requestId:request.id,expiresAt:request.at+30000});
      this.page = {...command,previous,loading:true};
      this.follow = false;
    } else if (this.receipts) {
      command.requestId = request.id;
      command.expiresAt = request.at + 30000;
      request.op = op;
      this.pending = request;
      if (mutation) {
        request.key = JSON.stringify([id,session]);
        request.command = command;
        this.writes.set(request.key,request);
        this.write = request;
      }
    }
    this.busy = request;
    this.stage = this.message = this.receiptError = null;
    cx.spawn(async cx => {
      try {
        await writeTextFile(`${home()}/.jcode/herdr-panels/${id}.tree-command.json`,JSON.stringify(command),null);
      } catch {
        if (this.pending === request) this.pending = null;
        if (this.writes.get(request.key) === request) this.writes.delete(request.key);
        if (this.write === request) this.write = null;
        if (detail && this.page?.requestId === request.id) this.page = null;
        if ((!detail || this.detailId === command.id) && session === this.session && id === this.id) this.message = '命令文件忙或无法写入，请稍后重试';
      } finally { if (this.busy === request) this.busy = null; cx.notify(); }
    });
  }
  beginSearch() {
    const {scroll,filter,selected,detailId,full,page,open,openGroups,follow,readY} = this;
    this.origin = {scroll,filter,selected,detailId,full,page,open,openGroups,follow,readY};
    this.scroll = ScrollHandle.new();
    this.open = new Set(open);
    this.openGroups = new Set(openGroups);
    this.searching = true;
    this.follow = this.filterMenu = false;
    this.filter = this.readY = 0;
    this.motion = this.arrival = this.jump = this.requested = this.reveal = this.stage = null;
    this.input.focus();
  }
  endSearch() {
    if (!this.searching) return;
    this.searching = false;
    this.input.set_value('');
    Object.assign(this,this.origin);
    this.origin = this.stage = this.motion = this.arrival = this.jump = this.requested = this.reveal = null;
    if (this.page?.loading || this.page?.revision !== this.base?.revision) this.page = null;
    // An arrival during search must not silently move the restored reading position.
    const restored = this.rows.find(r=>r.entry.id===this.selected);
    if (!restored && this.selected) this.selectCurrent();
    else if (!restored?.entry.current) this.follow = false;
  }
  visit(row) {
    if (!this.searching && this.selected && this.selected !== row.entry.id) {
      this.past.push(this.selected);
      if (this.past.length > 100) this.past.shift();
      this.future.length = 0;
    }
    this.select(row);
  }
  navigate(from,to) {
    while (from.length) {
      const id = from.pop();
      const row = this.rows.find(r=>r.entry.id===id);
      if (!row || id === this.selected) continue;
      if (this.selected) to.push(this.selected);
      this.select(row);
      break;
    }
  }
  selectCurrent(explicit=false) {
    if (explicit) this.endSearch();
    this.filter = 0;
    this.filterMenu = false;
    const row = this.rows.find(r => r.entry.current);
    if (explicit && row?.ownerId) this.openGroups.add(row.ownerId);
    this.select(row,true,false);
  }
  select(row,follow=false,showDetail=true) {
    // Automatic positioning only moves the scroll anchor. Cards require a user selection.
    this.page = null;
    this.detailId = showDetail && row ? row.entry.id : null;
    this.motion = this.arrival = null;
    this.stage = null;
    this.full = false;
    this.requested = null;
    if (!row) return;
    if (!filters[this.filter][1](row.entry)) this.filter = 0;
    this.follow = follow;
    row.path.forEach(b => this.open.add(b.id));
    this.rangePage = 0;
    if (showDetail && row.ownerId && !this.filter && !this.searching) this.openGroups.add(row.ownerId);
    this.jump = this.selected = row.entry.id;
  }
  matches() {
    const q = this.input.value().trim().toLowerCase();
    if (!q) return [];
    if (this.search?.rows !== this.rows || this.search.q !== q) {
      const hits = this.rows.filter(({entry:e}) => `${label(e)} ${e.role}`.toLowerCase().includes(q) ||
        (e.text.replace(/\s+/g,' ').toLowerCase().includes(q)));
      this.search = {rows:this.rows,q,hits};
    }
    return this.search.hits;
  }
  locate(step) {
    const matches = this.matches();
    const i = matches.findIndex(r => r.entry.id === this.selected);
    this.select(matches[i >= 0 ? (i+step+matches.length)%matches.length : 0]);
  }
  render(cx) {
    const t = theme(), accent = t.ansi6, danger = t.ansi1;
    const text = (value,color=t.foreground) => div().text_color(color).child(value);
    const click = (el,id,fn) => el.id('tree-'+id).cursor_pointer().hover(s => s.bg(t.hover))
      .on_mouse_down('left',(_,cx) => cx.stop_propagation()).on_click((event,cx) => { cx.stop_propagation(); fn(cx,event); cx.notify(); });
    const button = (id,name,fn,color=accent) => click(text(name,color).rounded(5).px(6).py(5).flex_none(),id,fn);
    const bar = () => h_flex().items_center().gap(5).flex_none();
    const icon = (name,color=accent) => svg(`mods/jcode-tree/${name}.svg`).size(16).flex_none().text_color(color);
    const action = (id,glyph,name,fn,color=accent) => click(bar().rounded(5).p(4)
      .child(icon(glyph,color)).when(!!name,el=>el.child(text(name,color))),id,fn);
    const root = v_flex().size_full().px(14).text_size(12).text_color(t.foreground).bg(t.surface);
    root.child(bar().h(42).child(icon('fork'))
      .child(text('会话树').font_semibold().text_size(15).flex_1())
      .when(!this.searching && this.past.length,el=>el.child(button('back','←',()=>this.navigate(this.past,this.future)).tooltip('后退')))
      .when(!this.searching && this.future.length,el=>el.child(button('forward','→',()=>this.navigate(this.future,this.past)).tooltip('前进')))
      .child(action('search','search',this.searching?'退出':'',()=>this.searching ? this.endSearch() : this.beginSearch(),
        this.searching?accent:t.muted).tooltip(this.searching?'返回搜索前的位置':'搜索'))
      .child(action('reload','refresh','',cx => this.send('list',cx),t.muted).tooltip('刷新'))
      .child(action('close','close','',() => {this.active=false; this.stage=null; run('layout.hide',{id:'panel'});},t.muted)));
    root.child(div().h(1).bg(t.border).flex_none());
    const agent = current();
    if (!agent || agent.address !== this.id) return root.child(text('请选择本地 Jcode 会话',t.muted));

    const busy = this.tree?.entries?.length && this.tree.error === '会话正忙，请稍后重试';
    const write = this.write;
    const writable = !this.live && !write;
    if (write?.unknown) {
      const {op,id,revision} = write.command;
      const label = {switch:'切换',delete:'删除',keep:'保留分支回溯',summary:'摘要回溯',drop:'舍弃后续回溯'}[op];
      root.child(text(`${label} ${id}（版本 ${revision}）结果待核对`,danger).py(4));
      const head = this.tree?.entries.find(e=>e.current);
      // Never offer manual release against a cached pre-timeout snapshot.
      const version = this.tree?.revision;
      const fresh = version && (version !== revision || version === write.reviewedRevision);
      if (fresh && !this.pending && !this.live && !this.loadFailed && !this.tree.error) {
        const tree = this.tree;
        root.child(text(`当前路径末尾 ${head?.id ?? '无当前事件'} · 版本 ${tree.revision}`,t.muted))
          .child(button('reselect','已核对当前路径，重新选择',()=>{
            if (this.write !== write || this.tree !== tree || this.pending || this.loadFailed || this.live) return;
            this.writes.delete(write.key);
            this.write = this.receiptError = null;
            this.selectCurrent(true);
          }));
      } else if (!this.pending) {
        root.child(text('请刷新并核对当前路径后再操作',t.muted));
      }
    }
    if (this.pending) root.child(text(this.pending.accepted?'正在执行…':'等待会话树响应…',accent).py(6));
    else if (this.receiptError && !write?.unknown) root.child(text(this.receiptError,danger).py(6));
    else if (busy && !this.message) root.child(text('会话正忙，显示上次加载的记录',t.muted).py(6));
    else if (this.message || this.tree?.error) root.child(text(this.message || this.tree.error,danger).py(6));
    if (!this.tree) return this.message ? root : root.child(text('等待会话树数据…',t.muted));
    if (this.tree.error && !this.tree.entries.length) return root;
    const tint = alpha => accent?.startsWith('#') ? accent.slice(0,7)+alpha : t.selected;
    const tree = this.tree, matches = this.matches();
    root.child(bar().h(34).child(text(this.title || readable(agent.title)).text_size(14).font_semibold().flex_1().min_w(0).truncate())
      .child(icon('branch',t.muted).size(13)).child(text(`${tree.branches.length+1} 条分支`,t.muted)));
    const filtered = this.filter ? this.rows.filter(r=>filters[this.filter][1](r.entry)) : this.rows;
    if (!this.searching) root.child(bar().h(26)
      .child(click(bar().child(text(filters[this.filter][0],accent).font_semibold()).child(icon('down').size(12)),
        'filter',()=>{this.filterMenu=!this.filterMenu;}))
      .child(div().flex_1()).when(this.live,el=>el.child(text('实时 · 只读',accent).text_size(11)))
      .child(text(filtered.length+' 个事件',t.muted)));
    if (this.filterMenu && !this.searching) {
      const menu = bar().h(30);
      filters.forEach(([name],i)=>menu.child(button('filter-'+i,name,()=>{
        this.filterMenu=false;
        this.filter=i;
        this.follow=false;
        this.jump=this.reveal=this.requested=this.motion=this.arrival=this.stage=null;
        const last = this.rows.findLast(r=>filters[i][1](r.entry));
        if (last) this.select(last,false,false); else this.detailId=this.selected=null;
      },this.filter===i?accent:t.muted).px(3)));
      root.child(menu);
    }
    root.child(div().h(1).bg(t.border).flex_none());
    const searching = this.searching && !!this.input.value().trim();
    if (this.searching) root.on_key_down((ev,cx)=>{
      if (ev.key === 'escape') this.endSearch();
      else if (ev.key === 'up' || ev.key === 'down') this.locate(ev.key === 'up' ? -1 : 1);
      else return;
      cx.stop_propagation(); cx.notify();
    }).child(bar().h(32).child(div().flex_1().min_w(0).child(Input.new(this.input)))
      .when(searching && matches.length>0,el => el.child(text(`${matches.findIndex(r=>r.entry.id===this.selected)+1}/${matches.length}`,t.muted))
        .child(action('prev','up','',()=>this.locate(-1))).child(action('next','down','',()=>this.locate(1)))));
    const list = v_flex().id('tree-list').flex_1().min_h(0).py(6).overflow_y_scroll().track_scroll(this.scroll)
      .on_scroll_wheel((event,cx) => {
        if (!event.delta.y || !this.arrival) return;
        this.motion = this.arrival = this.jump = this.requested = this.reveal = null;
        if (event.delta.y > 0) this.follow = false;
        cx.notify();
      });
    // Track each visible path through its last child, including variable-height cards.
    const grouped = !this.filter && !this.searching;
    const folded = id => grouped && !this.openGroups.has(id);
    const visible = searching ? matches : this.filter ? filtered : this.rows.filter(({path,branch,entry,ownerId}) =>
      !(ownerId && folded(ownerId)) &&
      path.every(b => this.open.has(b.id) || (b === branch && b.entries[0] === entry)));
    const ends = new Map();
    const offsets = [0];
    visible.forEach(({path,entry},i) => {
      path.forEach(b => ends.set(b,i));
      offsets.push(offsets[i] + (isTool(entry) ? ROW : 36));
    });

    const ownerId = grouped && this.rows.find(r=>r.entry.id===this.selected)?.ownerId;
    const anchor = ownerId && folded(ownerId) ? ownerId : this.selected;
    const selectedIndex = visible.findIndex(r=>r.entry.id===anchor);
    const [lo,hi] = windowRows(this.scroll,offsets,selectedIndex,this.jump && selectedIndex>=0);
    this.windowed = lo>0 || hi<visible.length;
    this.lastY = this.scroll.offset()?.y || 0;
    const jump = this.jump && anchor;
    if (selectedIndex < 0) this.jump = this.requested = null;
    this.reveal = null;
    let child = 0, cursor = 0;
    const gap = end => {
      if (end > cursor) {
        list.child(div().flex_none().h(offsets[end]-offsets[cursor]));
        child++;
      }
    };
    for (let index=0; index<visible.length; index++) {
      if ((index<lo || index>=hi) && index!==selectedIndex) continue;
      gap(index);
      cursor = index+1;
      const row = visible[index];
      const rowHeight = offsets[index+1]-offsets[index];
      const {entry:e,branch:b,path} = row;
      const first = !searching && !this.filter && b && b.entries[0] === e;
      const expanded = b && (searching || this.filter || this.open.has(b.id));
      const isCurrent = e.current;
      const containsCurrent = row.groupCurrent && folded(e.id);
      const selected = this.detailId === e.id && (!b || expanded);
      const depth = searching ? 0 : Math.min(path.length,5);
      const wholeRow = !selected && !(first && !expanded);
      const pad = wholeRow || (first && !expanded) ? 3 : 0;
      const height = rowHeight-2*pad, center = height/2;
      const box = v_flex().relative().flex_none().pl(depth*16+20)
        .when(pad,el=>el.mt(pad).mb(pad).rounded(6));
      // Continue the parent rail beside each local history branch.
      for (let level=0;level<depth;level++) {
        if (!level || ends.get(path[level-1]) > index)
          box.child(div().absolute().left(level*16+7.5).top(-pad).bottom(-pad).w(1).bg(t.border));
      }
      const last = b ? ends.get(b) : visible.length-1;
      const start = first || !index;
      // Leave the node transparent over the row fill. Extend rails through the margins.
      const small = !first && !isCurrent && !selected && !row.fork;
      const radius = small ? 5 : 8;
      const rail = () => div().absolute().left(depth*16+7.5).w(1).bg(t.border);
      if (!start) box.child(rail().top(-pad).h(center+pad-radius));
      if (last !== index) box.child(rail().top(center+radius).bottom(-pad));
      // Join the parent rail at the row midpoint, including shorter tool rows.
      if (first) box.child(div().absolute().left(depth*16-8).top(center).w(10).h(1).bg(t.border));
      const mark = first ? click(div().relative().rounded(4)
        .child(div().absolute().top(2).left(2).size(12).rounded(3).border_1().border_color(expanded?accent:t.muted))
        .child(div().absolute().top(8).left(5).w(6).h(1).bg(expanded?accent:t.muted))
        .when(!expanded,el=>el.child(div().absolute().top(5).left(8).w(1).h(6).bg(t.muted))),`fold-${b.id}`,()=>{
        this.stage=null;
        if (expanded) this.open.delete(b.id); else this.open.add(b.id);
      }) : icon(isCurrent?'current':selected?'selected':row.fork?'fork':kind(e)==='assistant'?'ring':'dot',isCurrent || selected ? accent : isTool(e) ? t.muted : t.foreground);
      const inset = small ? (isTool(e) ? 3 : -2) : 0;
      box.child(mark.size(16-inset*2).absolute().left(depth*16+inset).top(center-8+inset));
      if (first && !expanded) {
        const branchName = row.branchNumber ? '分支 '+row.branchNumber : '分支';
        box.child(click(bar().h(height).rounded(5).px(4).gap(7)
          .when(!!row.branchNumber,el=>el.child(text(branchName,t.muted).text_size(11).flex_none()))
          .child(text(row.branchTitle || preview(e)).text_size(13).flex_1().min_w(0).truncate())
          .child(text(String(b.entries.length),t.muted).text_size(11).rounded(4).bg(t.border).px(5).py(1).flex_none())
          .tooltip(branchName+' · '+b.entries.length+' 个事件\n'+label(e)),`open-${b.id}`,()=>{
            this.stage=null; this.open.add(b.id);
          }));
      } else {
        const user = kind(e) === 'user', assistant = kind(e) === 'assistant';
        const tool = isTool(e);
        const failed = tool && e.isError === true;
        const color = selected || isCurrent ? accent : tool ? t.muted : t.foreground;
        const line = bar().h(height).gap(7).text_size(tool?12:13).when(tool && !selected && !failed,el=>el.opacity(.80));
        if (tool) line.child(icon(tools[e.role]?.[1] || 'tool',color).size(14));
        line.child(text(role(e),color).when(!tool,el=>el.w(38)).when(tool && !tools[e.role],el=>el.w(60))
          .flex_none().truncate().tooltip(e.role).when(selected || user,el=>el.font_semibold()));
        if (selected) {
          if (e.number != null) line.child(text('#'+e.number,accent).text_size(11));
          line.child(div().flex_1());
        } else {
          const title = preview(e);
          line.child(text(title,failed ? danger : color).flex_1().min_w(0).truncate()
            .when(!tool || failed,el=>el.font_semibold()));
        }
        if (tool && typeof e.isError === 'boolean')
          line.child(icon(failed?'error':'check',failed?danger:accent).size(14));
        if (grouped && (row.toolCount || row.summaryCount)) {
          const counts = [row.toolCount && row.toolCount+' 项工具',row.summaryCount && row.summaryCount+' 条摘要'].filter(Boolean).join(' · ');
          const closed = folded(e.id);
          const shade = row.toolFailed ? danger : accent;
          const badge = bar().gap(2).flex_none().rounded(4).px(3).py(3)
            .child(text(counts,shade).text_size(11))
            .child(icon(closed?'right':'down',shade).size(12));
          if (containsCurrent) badge.child(icon('dot',accent).size(10));
          line.child(click(badge,'tools-'+e.id,()=>{
            if (closed) this.openGroups.add(e.id); else this.openGroups.delete(e.id);
            this.stage = null;
          }).tooltip((closed?'展开':'收起')+counts+(row.toolFailed?'（含失败）':'')+(containsCurrent?' · 包含当前事件':'')));
        }
        if (isCurrent) line.child(text('当前',accent).text_size(11).bg(tint('18')).rounded(4).px(4));
        const card = v_flex().rounded(7).when(selected,el=>el.border_1().border_color(tint('88')).pb(4));
        const canJump = !this.live && !b && kind(e) !== 'summary';
        const toggleDetail = (cx,event)=>{
          if (event?.click_count === 2) {
            if (canJump) this.send('jump',cx,row);
            else if (!selected) this.visit(row);
            return;
          }
          if (selected) {
            this.page=this.detailId=this.stage=this.jump=this.reveal=this.requested=null;
            this.follow=!!(isCurrent || containsCurrent) && !this.filter && !this.searching;
          } else this.visit(row);
        };
        const target = wholeRow ? box : line.bg(tint('20')).px(8);
        click(target,'entry-'+e.id,toggleDetail)
          .on_mouse_down('right',(_,cx)=>{
            cx.stop_propagation();
            this.visit(row);
            this.stage='menu';
            cx.notify();
          });
        if (!selected) target.tooltip(canJump?'单击预览 · 双击跳到聊天 · 右键操作':'单击预览 · 右键操作');
        card.child(line);
        if (selected) {
          const detail = v_flex().px(8);
          if (b) {
            const route = ['主线',...path.map(branch=>branch.id)].join(' › ');
            detail.child(text(route,accent).text_size(11).pt(4).truncate().tooltip(route));
            const parent = this.rows.find(r=>r.entry.id===b.parent);
            if (parent) detail.child(text('分叉自 '+label(parent.entry),t.muted).text_size(11).truncate().tooltip(label(parent.entry)));
          }
          // Herdr consumes an element when it is attached to its parent.
          const compact = preview(e);
          const remote = this.canRead(row);
          const clipped = !remote && (compact.length > 96 || e.text.includes('\n') || compact !== e.text);
          const short = compact.length > 96 ? compact.slice(0,96)+'…' : compact;
          const firstLine = !tool && e.text.includes('\n') ? preview({...e,text:e.text.split('\n',1)[0]}) : '';
          const title = firstLine && firstLine.length < 40 && short.startsWith(firstLine+' ') ? firstLine : short;
          detail.child(text(title,failed?danger:t.foreground).font_semibold().text_size(13).py(7));
          if (this.full && clipped) detail.child(text(e.text).py(7));
          else if (short !== title) detail.child(text(short.slice(title.length+1)).pb(7));
          if (clipped || !this.live || b) detail.child(div().h(1).bg(t.border).flex_none());
          const more = () => button('full',this.full?'收起':tool?'查看原始输出':assistant?'查看完整回复':'查看全文',()=>{
            this.full = !this.full;
            this.follow = false;
          },t.muted).text_size(11).px(2);
          const cancel = () => { this.stage=null; };
          if (this.stage === 'menu') {
            const menu = bar().flex_wrap().bg(t.surface).rounded(5);
            if (canJump) menu.child(button('menu-jump','跳到聊天',cx=>this.send('jump',cx,row)));
            if (clipped) menu.child(more());
            if (remote) menu.child(button('menu-read','查看全文',cx=>{cancel(); this.send('detail',cx,row);}));
            if (writable && b) menu.child(button('menu-switch','切换…',()=>{this.stage='switch';}))
              .child(button('menu-delete','删除分支…',()=>{this.stage='confirm';},danger));
            if (writable && !b) menu.child(button('menu-rewind',user?'回溯并编辑':'从此处继续',()=>{this.stage='keep';}));
            detail.child(menu.child(button('cancel','关闭',cancel,t.muted)));
          } else if (writable && b && this.stage === 'switch') {
            detail.child(text('将离开当前路径，切换到此分支末尾（'+b.entries.length+' 个事件）',accent).py(6))
              .child(text('末尾 · '+label(b.entries.at(-1)),t.muted).truncate())
              .child(bar().child(button('cancel','取消',cancel,t.muted))
                .child(button('confirm-switch','确认切换',cx=>this.send('switch',cx,row))));
          } else if (writable && this.stage) {
            const {main,branches,count} = scope(tree,row);
            const deleting = this.stage === 'confirm';
            const color = deleting ? danger : accent;
            detail.child(text(deleting ? `永久删除 ${count} 个事件？` : `将离开 ${main.length} 个事件`,color).font_semibold().py(6));
            const pages = Math.ceil((deleting ? count : main.length)/RANGE_SIZE);
            const page = Math.max(0, Math.min(this.rangePage,pages-1));
            if (pages>1) detail.child(bar()
              .child(button('range-prev','‹',()=>{this.rangePage=Math.max(0,page-1);}))
              .child(text(`${page+1} / ${pages}`,t.muted))
              .child(button('range-next','›',()=>{this.rangePage=Math.min(pages-1,page+1);})));
            let offset = 0;
            const range = (name,entries) => {
              const start = page*RANGE_SIZE-offset;
              offset += entries.length;
              if (start >= entries.length || start+RANGE_SIZE<=0) return;
              detail.child(text(`${name} · ${entries.length} 个事件`,color));
              for (const item of entries.slice(Math.max(0,start),start+RANGE_SIZE)) detail.child(text(label(item),t.muted).truncate().tooltip(item.text));
            };
            if (main.length) range('当前路径',main);
            if (deleting) {
              branches.forEach((branch,i)=>range(`${i ? '子分支' : b ? '历史分支' : '子分支'} ${branch.id}`,branch.entries));
              detail.child(text('以上事件及所列分支将永久移除。工作区文件保持原样。',danger).py(5))
                .child(bar().child(button('cancel','取消',cancel,t.foreground).bg(t.surface))
                  .child(button('confirm','永久删除',cx=>this.send(b?'delete':'drop',cx,row),danger)));
            } else {
              if (user) detail.child(text('首条原文将回填，编辑后再发送。',t.muted));
              for (const [op,name] of [['keep','保留完整分支'],['summary','摘要带入新路径，保留原分支'],['drop',`删除分支及子分支（${count} 个事件）…`]]) {
                if (op !== 'keep' && !main.length) continue;
                detail.child(action(op,this.stage===op?'on':'off',name,()=>{this.stage=op;},op==='drop'?danger:accent));
              }
              detail.child(bar().child(button('cancel','取消',cancel,t.muted)).child(button('continue','确认回溯',cx=>{
                if (this.stage==='drop') this.stage='confirm'; else this.send(this.stage,cx,row);
              })));
            }
          } else if (b) {
            detail.child(bar().child(text('历史分支 · 只读预览',t.muted)).when(clipped,el=>el.child(more())));
            if (writable) detail.child(bar()
              .child(button('switch','切换到末尾…',()=>{this.stage='switch';}))
              .child(button('delete','删除分支…',()=>{this.stage='confirm';},danger)));
          } else if (!this.live) {
            const actions = bar().gap(4);
            const rewind = writable && action('rewind',user?'pencil':'return',user?'回溯并编辑':'从此处继续',()=>{this.stage='keep';}).px(1).text_size(11);
            if (tool && clipped) actions.child(more());
            if (rewind && !tool) actions.child(rewind);
            actions.child(div().flex_1());
            if (kind(e) !== 'summary') actions.child(button('jump','跳到聊天',cx=>this.send('jump',cx,row)).px(2).text_size(11));
            if (tool || clipped) actions.child(div().flex_1());
            if (rewind && tool) actions.child(rewind);
            if (!tool && clipped) actions.child(more());
            detail.child(actions);
          } else if (clipped) detail.child(bar().child(more()));
          if (remote && !this.stage) {
            const p = this.page;
            const nav = bar().flex_wrap();
            const read = (cx,offset,previous) => this.send('detail',cx,row,offset,previous);
            if (!p) nav.child(button('full','查看全文',cx=>read(cx,0,[])));
            else {
              if (p.loading) nav.child(text('读取中…',t.muted));
              else if (p.error) nav.child(button('retry','重试',cx=>read(cx,p.offset,p.previous)));
              else {
                if (p.previous.length) nav.child(button('detail-prev','上一页',cx=>read(cx,p.previous.at(-1),p.previous.slice(0,-1))));
                nav.child(text('第 '+(p.previous.length+1)+' 页',t.muted).flex_none());
                if (p.next !== null) nav.child(button('detail-next','下一页',cx=>read(cx,p.next,[...p.previous,p.offset])));
              }
              nav.child(button('full','收起',()=>{this.page=null;},t.muted));
            }
            detail.child(nav);
            if (p?.error) detail.child(text(p.error,danger));
            if (p?.text) detail.child(div().id('tree-page-'+p.requestId).h(200).overflow_y_scroll().child(text(p.text)));
          }
          card.child(detail);
        }
        box.child(card);
      }
      const motion = this.motion;
      const fresh = (isCurrent || containsCurrent) && this.arrival?.fresh;
      if (motion && (motion.dy || fresh)) {
        const animated = v_flex().relative().flex_none().child(box);
        animated.id('tree-motion-'+motion.id+'-'+e.id);
        if (motion.dy) animated.top(motion.start ? motion.dy : 0).transition('top',{duration:190,easing:'ease-out'});
        if (fresh) animated.opacity(motion.start ? .45 : 1).transition('opacity',{duration:160,easing:'ease-out'});
        list.child(animated);
      } else list.child(box);
      if (jump === e.id) this.reveal = child;
      child++;
    }
    gap(visible.length);
    if (!visible.length) list.child(text(searching ? '没有匹配' : this.filter ? '没有符合筛选的事件' : '暂无会话事件',t.muted));
    return root.child(list).child(div().h(1).bg(t.border).flex_none()).child(bar().h(42)
      .child(action('current','current',this.follow?'定位当前':'返回当前',()=>this.selectCurrent(true)))
      .when(!searching && !this.filter,el=>el.child(action('collapse','collapse','收起分支',()=>{this.open.clear(); this.stage=null;},t.muted))));
  }
}
