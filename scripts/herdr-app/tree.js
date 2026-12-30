import { View, div, svg } from 'gpui-kit';
import { h_flex, v_flex, Input, InputState, ScrollHandle } from 'gpui-base';
import { checking, layout, home, run, theme, readTextFile, writeTextFile } from 'herdr';
import { current, snapshot, readable } from './data.js';

const find = (node, id) => node?.id === id ? node : node?.children?.map(c => find(c,id)).find(Boolean);
const role = e => ({user:'用户', assistant:'助手', summary:'摘要'})[e.role] || e.role;
const preview = e => (e.intent?.trim() || e.text).replace(/\s+/g,' ').trim() || '…';
const label = e => `${e.number == null ? '' : '#'+e.number+' '}${role(e)}  ${preview(e)}`;
const ROW = 28, RANGE_SIZE = 20;

// Only the selected card has a variable height. Keep it mounted and subtract
// its extra height when mapping scroll positions back to event indices.
function windowRows(scroll, count, selected, jumping) {
  const height = scroll.viewport_size()?.height || 960;
  const extra = Math.max(0, (scroll.content_size()?.height || 0) - count*ROW - 12);
  const y = scroll.offset()?.y || 0;
  const indexAt = px => Math.floor((px - (selected < 0 ? 0 : Math.min(extra, Math.max(0,px-selected*ROW)))) / ROW);
  const from = jumping ? selected - Math.ceil(height/ROW) : indexAt(y);
  const to = jumping ? selected + Math.ceil(height/ROW) : indexAt(y+height);
  return [Math.max(0,from-10),Math.min(count,to+11)];
}

// A branch owns only its suffix. Index forks independently of snapshot order.
function indexTree(tree) {
  const forks = new Map(), rows = [], seen = new Set();
  for (const b of tree.branches) {
    if (!forks.has(b.parent)) forks.set(b.parent, []);
    forks.get(b.parent).push(b);
  }
  function children(parent, path) {
    for (const b of forks.get(parent) || []) {
      if (seen.has(b.id)) continue;
      seen.add(b.id);
      visit(b.entries, [...path,b]);
    }
  }
  function visit(entries, path) {
    for (const entry of entries) {
      rows.push({entry,path,branch:path.at(-1),fork:forks.has(entry.id)});
      children(entry.id,path);
    }
  }
  children(null,[]);
  visit(tree.entries,[]);
  return rows;
}

function scope(tree, row) {
  const {entry,branch} = row;
  const main = branch ? [] : tree.entries.slice(tree.entries.findIndex(e => e.id === entry.id) + (entry.role === 'user' ? 0 : 1));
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
    this.scroll = ScrollHandle.new();
    this.input = InputState.new({placeholder:'搜索内容、角色或 #编号'});
    this.input.on('change',(_,cx) => { this.stage = null; this.locate(0); cx.notify(); });
    this.input.on('submit',(_,cx) => { this.locate(1); cx.notify(); });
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
    this.motion = this.arrival = null;
    this.follow = true;
    this.readY = 0;
    this.rows = [];
    this.search = this.requested = null;
    this.lastY = this.rangePage = 0;
    this.searching = false;
    this.windowed = false;
    this.reveal = null;
    this.open = new Set();
    this.selected = this.stage = this.message = this.jump = this.pendingNumber = null;
    this.input.set_value('');
  }
  trackReading() {
    if (this.jump != null) return;
    const y = this.scroll.offset().y;
    // Shorter replies and a new session can clamp the offset at the bottom.
    const remaining = this.scroll.content_size().height - this.scroll.viewport_size().height - y;
    if (y < this.readY && remaining > 1) this.follow = false;
    if (y > this.readY && !this.searching && !this.input.value().trim() &&
        remaining <= ROW) this.follow = true;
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
      if (!recovered && !opening && !explicit && !updated && tree?.error === this.tree?.error && data?.title === this.title) return;
      if (updated) {
        if (!opening) this.trackReading();
        if (this.stage) this.follow = false;
        this.rows = tree ? indexTree(tree) : [];
        this.stage = this.message = null;
      }
      const arrived = tree && !this.tree;
      Object.assign(this,{id,session,base,live,tree,at,active:true,title:data?.title});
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
  send(op,cx,row) {
    const {id,session,tree} = this;
    if (this.live && op !== 'list') return;
    if (checking() || this.busy || !session || id !== current()?.address || !/^[\w-]+$/.test(id)) return;
    if (!['list','jump','keep','summary','drop','switch','delete'].includes(op)) return;
    if (['drop','delete'].includes(op) && this.stage !== 'confirm') return;
    if (op !== 'list' && (!this.rows.includes(row) || !!row.branch !== ['switch','delete'].includes(op))) return;
    const command = {op,session,revision:tree?.revision || '',id:row?.branch?.id ?? row?.entry.id ?? ''};
    if (op === 'jump') {
      if (!command.revision || !command.id || row.entry.role === 'summary') return;
    }
    this.busy = true;
    this.stage = this.message = null;
    cx.spawn(async cx => {
      try {
        await writeTextFile(`${home()}/.jcode/herdr-panels/${id}.tree-command.json`,JSON.stringify(command),null);
      } catch {
        if (session === this.session && id === this.id) this.message = '命令文件忙或无法写入，请稍后重试';
      } finally { this.busy = false; cx.notify(); }
    });
  }
  selectCurrent() {
    this.select(this.rows.find(r => r.entry.current),true);
  }
  select(row,follow=false) {
    this.motion = this.arrival = null;
    this.stage = null;
    this.full = false;
    this.requested = null;
    if (!row) return;
    this.follow = follow;
    row.path.forEach(b => this.open.add(b.id));
    this.rangePage = 0;
    this.jump = this.selected = row.entry.id;
  }
  matches() {
    const q = this.input.value().trim().toLowerCase();
    if (!q) return [];
    if (this.search?.rows !== this.rows || this.search.q !== q) {
      const hits = this.rows.filter(({entry:e}) => `${label(e)} ${e.role}`.toLowerCase().includes(q) ||
        (e.intent?.trim() && e.text.replace(/\s+/g,' ').toLowerCase().includes(q)));
      this.search = {rows:this.rows,q,hits};
    }
    return this.search.hits;
  }
  locate(step) {
    const matches = this.matches();
    const i = matches.findIndex(r => r.entry.id === this.selected);
    this.select(matches[step && i >= 0 ? (i+step+matches.length)%matches.length : 0]);
  }
  render(cx) {
    const t = theme(), accent = t.ansi6, danger = t.ansi1;
    const text = (value,color=t.foreground) => div().text_color(color).child(value);
    const click = (el,id,fn) => el.id('tree-'+id).cursor_pointer().hover(s => s.bg(t.hover))
      .on_mouse_down('left',(_,cx) => cx.stop_propagation()).on_click((_,cx) => { cx.stop_propagation(); fn(cx); cx.notify(); });
    const button = (id,name,fn,color=accent) => click(text(name,color).rounded(5).px(6).py(5).flex_none(),id,fn);
    const bar = () => h_flex().items_center().gap(5).flex_none();
    const icon = (name,color=accent) => svg(`mods/jcode-tree/${name}.svg`).size(16).flex_none().text_color(color);
    const action = (id,glyph,name,fn,color=accent) => click(bar().rounded(5).p(4)
      .child(icon(glyph,color)).when(!!name,el=>el.child(text(name,color))),id,fn);
    const root = v_flex().size_full().px(12).text_size(12).text_color(t.foreground).bg(t.surface);
    root.child(bar().h(38).child(icon('fork'))
      .child(text('会话树').font_semibold().text_size(15).flex_1())
      .child(action('search','search','',()=>{
        this.motion = this.arrival = this.jump = this.requested = this.reveal = null;
        this.searching = !this.searching;
        if (this.searching) this.input.focus(); else this.input.set_value('');
      },this.searching?accent:t.muted).tooltip('搜索'))
      .child(action('reload','refresh','',cx => this.send('list',cx),t.muted).tooltip('刷新'))
      .child(action('close','close','',() => {this.active=false; this.stage=null; run('layout.hide',{id:'panel'});},t.muted)));
    root.child(div().h(1).bg(t.border).flex_none());
    const agent = current();
    if (!agent || agent.address !== this.id) return root.child(text('请选择本地 Jcode 会话',t.muted));
    if (this.live) root.child(text('实时 · 只读',accent).py(6));
    const busy = this.tree?.entries?.length && this.tree.error === '会话正忙，请稍后重试';
    if (busy && !this.message) root.child(text('会话正忙，显示上次加载的记录',t.muted).py(6));
    else if (this.message || this.tree?.error) root.child(text(this.message || this.tree.error,danger).py(6));
    if (!this.tree) return root.child(text('等待会话树数据…',t.muted));
    const tint = alpha => accent?.startsWith('#') ? accent.slice(0,7)+alpha : t.selected;
    const tree = this.tree, matches = this.matches();
    root.child(bar().h(34).child(text(this.title || readable(agent.title)).text_size(14).font_semibold().flex_1().min_w(0).truncate())
      .child(text(`${tree.branches.length+1} 条分支`,t.muted)));
    if (this.searching) root.child(bar().h(32).child(div().flex_1().min_w(0).child(Input.new(this.input)))
      .when(!!this.input.value(),el => el.child(text(`${matches.findIndex(r=>r.entry.id===this.selected)+1}/${matches.length}`,t.muted))
        .child(action('prev','up','',()=>this.locate(-1))).child(action('next','down','',()=>this.locate(1)))));
    const list = v_flex().id('tree-list').flex_1().min_h(0).py(6).overflow_y_scroll().track_scroll(this.scroll)
      .on_scroll_wheel((event,cx) => {
        if (!event.delta.y || !this.arrival) return;
        this.motion = this.arrival = this.jump = this.requested = this.reveal = null;
        if (event.delta.y > 0) this.follow = false;
        cx.notify();
      });
    // Track each visible path through its last child, including variable-height cards.
    const visible = this.rows.filter(({path,branch,entry}) =>
      path.every(b => this.open.has(b.id) || (b === branch && b.entries[0] === entry)));
    const ends = new Map();
    visible.forEach(({path},i) => path.forEach(b => ends.set(b,i)));
    const toolWidth = 44;
    const selectedIndex = visible.findIndex(r=>r.entry.id===this.selected);
    const [lo,hi] = windowRows(this.scroll,visible.length,selectedIndex,this.jump && selectedIndex>=0);
    this.windowed = lo>0 || hi<visible.length;
    this.lastY = this.scroll.offset()?.y || 0;
    const jump = this.jump;
    this.reveal = null;
    let child = 0, cursor = 0;
    const gap = end => {
      if (end > cursor) {
        list.child(div().flex_none().h((end-cursor)*ROW));
        child++;
      }
    };
    for (let index=0; index<visible.length; index++) {
      if ((index<lo || index>=hi) && index!==selectedIndex) continue;
      gap(index);
      cursor = index+1;
      const row = visible[index];
      const {entry:e,branch:b,path} = row;
      const first = b && b.entries[0] === e;
      const expanded = b && this.open.has(b.id);
      const selected = this.selected === e.id && (!b || expanded);
      const depth = Math.min(path.length,5);
      const box = v_flex().relative().flex_none().pl(depth*16+20);
      // Interrupt the parent track while showing a historical suffix.
      const last = b ? ends.get(b) : visible.length-1;
      const start = first || !index;
      if (!start || last !== index) {
        const rail = div().absolute().left(depth*16+7.5).w(1).bg(t.border).top(start ? 14 : 0);
        box.child(last === index ? rail.h(14) : rail.bottom(0));
      }
      if (first) box.child(icon('bend',t.muted).absolute().left(depth*16-8).top(0));
      const mark = first ? click(div().size(16).child(icon(expanded?'down':'right',t.muted)),`fold-${b.id}`,()=>{
        this.stage=null;
        if (expanded) this.open.delete(b.id); else this.open.add(b.id);
      }) : icon(e.current?'current':selected?'selected':row.fork?'fork':b?'ring':'dot',e.current || selected ? accent : e.role==='user' ? t.foreground : t.muted);
      const small = !first && !e.current && !selected && !row.fork;
      if (small) box.child(div().absolute().left(depth*16).top(10).w(16).h(8).bg(t.surface));
      box.child(mark.absolute().left(depth*16).top(6).when(!small,el=>el.bg(t.surface)));
      if (first && !expanded) {
        box.child(click(bar().h(ROW).bg(t.selected).rounded(5).px(4)
          .child(text(label(e),t.muted).flex_1().min_w(0).truncate())
          .child(text(`${b.entries.length} 个事件`,t.muted)),`open-${b.id}`,()=>{
            this.stage=null; this.open.add(b.id);
          }));
      } else {
        const user = e.role === 'user', assistant = e.role === 'assistant';
        const tool = !user && !assistant && e.role !== 'summary';
        const color = selected || e.current ? accent : user ? t.foreground : t.muted;
        const line = bar().h(ROW)
          .child(text(role(e),color).w(toolWidth).flex_none().truncate().tooltip(e.role))
          .when(tool && typeof e.isError === 'boolean',el=>el.child(
            text(e.isError?'失败':'成功',e.isError?danger:t.muted).flex_none().px(2)))
          .child(text(selected ? (e.number != null ? `#${e.number}` : '') : preview(e),
            selected || e.current ? accent : tool ? t.muted : t.foreground)
            .flex_1().min_w(0).truncate().when(user,el=>el.font_semibold()))
          .when(e.current,el=>el.child(text('当前',accent).bg(tint('18')).rounded(4).px(4)));
        const card = v_flex().rounded(7).when(selected,el=>el.border_1().border_color(tint('88')).pb(4));
        card.child(click(line.when(selected,el=>el.bg(tint('20')).px(8)),`entry-${e.id}`,()=>{
          if (selected) {this.follow=false; this.selected=this.stage=this.jump=this.reveal=null;}
          else this.select(row,e.current===true);
        }));
        if (selected) {
          const detail = v_flex().px(8);
          card.child(detail);
          const compact = preview(e);
          const hasIntent = tool && !!e.intent?.trim();
          const clipped = hasIntent || compact.length > 96 || e.text.includes('\n');
          detail.child(text(hasIntent ? compact : this.full || !clipped ? e.text : compact.slice(0,96)+(compact.length>96?'…':''))
            .py(7).when(user,el=>el.font_semibold()));
          if (hasIntent && this.full) detail.child(text(e.text).py(7));
          detail.child(div().h(1).bg(t.border).flex_none());
          const more = () => button('full',this.full?'收起':tool?'查看原始输出':assistant?'查看完整回复':'查看全文',()=>{
            this.full = !this.full;
            this.follow = false;
          },t.muted).text_size(11).px(2);
          const cancel = () => { this.stage=null; };
          if (!this.live && this.stage) {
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
            if (!this.live) detail.child(bar()
              .child(button('switch','切换到末尾',cx=>this.send('switch',cx,row)))
              .child(button('delete','删除分支…',()=>{this.stage='confirm';},danger)));
          } else if (!this.live) {
            const actions = bar().gap(4);
            const rewind = button('rewind',user?'回溯并编辑':'从此处继续',()=>{this.stage='keep';}).px(2).text_size(11);
            if (tool && clipped) actions.child(more());
            if (!tool) actions.child(rewind);
            if (e.role !== 'summary') actions.child(button('jump','跳到聊天',cx=>this.send('jump',cx,row)).px(2).text_size(11));
            if (tool) actions.child(rewind);
            if (!tool && clipped) actions.child(more());
            detail.child(actions);
          } else if (clipped) detail.child(bar().child(more()));
        }
        box.child(card);
      }
      const motion = this.motion;
      if (motion && (motion.dy || (selected && this.arrival.fresh))) {
        box.id('tree-motion-'+motion.id+'-'+e.id);
        if (motion.dy) box.top(motion.start ? motion.dy : 0).transition('top',{duration:190,easing:'ease-out'});
        if (selected && this.arrival.fresh) box.opacity(motion.start ? .45 : 1).transition('opacity',{duration:160,easing:'ease-out'});
      }
      list.child(box);
      if (jump === e.id) this.reveal = child;
      child++;
    }
    gap(visible.length);
    if (!visible.length) list.child(text('暂无会话事件',t.muted));
    return root.child(list).child(div().h(1).bg(t.border).flex_none()).child(bar().h(36)
      .child(action('current','current','定位当前',()=>this.selectCurrent()))
      .child(action('collapse','collapse','收起分支',()=>{this.open.clear(); this.stage=null;},t.muted)));
  }
}
