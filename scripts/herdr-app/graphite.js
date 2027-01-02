import {graphiteStatusGlyph} from './graphite-status.js';
import SheetSide from './base-side.js';
import {div, svg, image} from 'gpui-kit';
import {h_flex, v_flex, Input, InputState, ScrollHandle} from 'gpui-base';
import {agents, panes, spaces, theme, updates, exec, shared, setShared, run, knownAgents, openOverlay,
  closeOverlay, props, checking, setAgentOrder, layout, keys, window, terminals} from 'herdr';
import {findNode, toggleSidebar} from './sidebar.js';
import {formatShortcut, icon} from './menus.js';
import {icons} from './icons.js';
import {readable, snapshot} from './data.js';
import {mainAgents, matches, moveTarget, navigation, priority, projectLabel, projectTint, pathKey} from './graphite-model.js';

const topHeight = 60;
// Inset the picker frame, keeping all header content at its original coordinates.
const pickerInset = 6;
const activeSpace = () => spaces().find(s => s.active);
const stop = (_, cx) => cx.stop_propagation();
const text = (s, color, size=12) => div().min_w(0).truncate().text_size(size).text_color(color).child(s);
const hint = action => formatShortcut(keys().find(k => k.section === 'global' && k.action === action)?.keys, window()?.platform === 'macos');
const badge = (n, t) => h_flex().flex_none().items_center().justify_center().h(18).px(6).rounded(4)
  .bg(t.raised).text_size(10.5).text_color(t.muted).child(String(n));
const panel = (id, name, width, height, at) => openOverlay({mod:'jcode-side', kind:name==='spaces'?'window':'popup', width, height, at,
  frame:'none', props:{graphite:name, space:id}});
const button = (t,id,glyph,label,fn) => h_flex().id(id).size(24).flex_none().rounded(4).items_center().justify_center()
  .text_color(t.muted).cursor_pointer().tooltip(label).hover(s => s.bg(t.hover).text_color(t.foreground))
  .on_mouse_down('left',stop).on_click(fn).child(icon(glyph,14));

function identity(a) {
  const title = a?.title || '';
  const parts = title.match(/^(\S+) ([\w-]+)(?: · |$)/u);
  if (parts && icons[parts[2].toLowerCase()] === parts[1]) return `${parts[1]} ${parts[2]}`;
  if (a?.app === 'jcode') {
    const name=title.match(/(?:jcode:[cd]:(?:[^/]+\/)?|jcode(?:\/\S+)?\s+)([\w-]+)$/i)?.[1];
    return name && icons[name.toLowerCase()] ? `${icons[name.toLowerCase()]} ${name}` : '💫 Jcode';
  }
  return a?.pane_name || a?.program?.name || a?.app || 'Tabs';
}
function titleFor(tab, lead) {
  const program = lead?.program?.name;
  const live=lead?.app==='jcode' && lead.title ? readable(lead.title) : '';
  if (tab.named && tab.name !== program) {
    const emoji=live.match(/^\p{Extended_Pictographic}\uFE0F?/u)?.[0];
    return emoji && !/^\p{Extended_Pictographic}/u.test(tab.name) ? `${emoji} ${tab.name}` : tab.name;
  }
  if (live) return live;
  if (lead?.name) return lead.name;
  const title = lead?.title?.trim();
  if (title && title !== lead.terminal && !/^(?:[A-Za-z]:[\\/]|[~/])/.test(title)) return title;
  return program || tab.name || 'Terminal';
}
// Same compact status vocabulary as Herdr's Priority rows.
// GPUI animates opacity natively. Keep background layers behind the live input
// targets so changing a selection never changes hit testing or row height.
function fade(el,id,visible,duration=140) {
  return el.id(id).opacity(visible?1:0).transition('opacity',{duration,easing:'ease-out'});
}
function projectColors(t,path) {
  return {
    base:projectTint(path,t.canvas),
    selected:projectTint(path,t.canvas,true),
    hover:projectTint(path,t.raised,true),
    stripe:projectTint(path,t.foreground,true,true),
  };
}
function wash(id,color,visible,duration) {
  return fade(div().absolute().inset_0().rounded(3).bg(color),id,visible,duration);
}
function statusMark(t,a,previous) {
  const slot=h_flex().relative().w(14).h(18).flex_none();
  for(const state of ['working','blocked','done','idle']) {
    const mark=h_flex().absolute().inset_0().items_center().justify_center();
    if(state===a.status || state===previous) mark.child(graphiteStatusGlyph(t,state));

    slot.child(fade(mark,`mark-${a.address}-${state}`,a.status===state,150));
  }
  return slot;
}
function age(ms) {
  const min=Math.max(0, Math.floor(ms/60000));
  if(min<1) return '<1m';
  if(min<60) return min+'m';
  return min<1440 ? Math.floor(min/60)+'h' : Math.floor(min/1440)+'d';
}

// The shell may report its launch folder instead of the resumed session's cwd.
// Fetch only local active sessions in one read-only query, never on a render.
const projectQuery = `
import json, pathlib, sqlite3, sys
root=pathlib.Path.home()/'.jcode'
ids={}
for addr in sys.argv[1:]:
    try:
        data=json.loads((root/'herdr-panels'/(addr+'.json')).read_bytes())
        ids[addr]=data['context']['session']
    except (OSError,ValueError,TypeError,KeyError):
        continue
with sqlite3.connect((root/'session-metadata-v1.sqlite3').as_uri()+'?mode=ro',uri=True,timeout=.3) as db:
    dirs=dict(db.execute('SELECT session_id, working_dir FROM recent_sessions WHERE session_id IN ('+','.join('?'*len(ids))+')',list(ids.values())))
print(json.dumps({a:dirs[s] for a,s in ids.items() if dirs.get(s)}))`;
export default class Graphite extends SheetSide {
  init(options, cx) {
    this.popup = props()?.graphite;
    if (!this.popup) super.init(options,cx);
    if (this.popup === 'spaces') {
      this.spaceScroll=ScrollHandle.new();
      this.spaceIndex=0;
      this.spaceKeyboard=false;
      this.lookup=InputState.new({placeholder:'搜索工作区名称或路径'});
      this.lookup.on('change',(_,cx)=>{this.spaceIndex=0;this.spaceKeyboard=false;this.spaceScroll.scroll_to_item(0);cx.notify();});
      this.lookup.on('submit',()=>{if (this.firstSpace) this.pickSpace(this.firstSpace);});
      this.lookup.focus();
    }
    if (this.part !== 'agents' && this.popup !== 'new') return;
    this.scrollTabs = ScrollHandle.new();
    this.scrollAgents = ScrollHandle.new();
    this.searchTabs = InputState.new({placeholder:'搜索标签'});
    this.searchTabs.on('change',(_,cx)=>cx.notify());
    this.searchTabs.on('submit',(_,cx)=>{if(this.first) this.select(this.first,cx);});
    this.rename = InputState.new();
    this.rename.on('submit',(_,cx)=>{
      const id=this.editing;
      if (id && activeSpace()?.tabs.some(t=>t.id===id)) run('tab.rename',{id,name:this.rename.value().trim()});
      this.endEdit(cx);
    });
    this.rename.on('blur',(_,cx)=>this.endEdit(cx));
    this.projects={};
    if (!this.popup && !checking()) {
      this.refreshProjects(cx);
      cx.timer.every(5000,ctx=>{if(window()?.visible) {this.refreshProjects(ctx);this.refreshCaption(ctx);}});
    }
    this.lastAgent = new Map();
    this.lastTabs = new Map();
    if(this.popup) {
      this.handle = cx.focus_handle();
      this.handle.focus();
    }
    if (this.popup || !activeSpace()?.tabs.length) this.loadChoices(cx);
  }
  caption(agent,cx) {
    const id=agent?.app==='jcode' && /^[\w-]+$/.test(agent.address || '') ? agent.address : null;
    if(this.captionState?.id!==id) {
      this.captionState={id};
      if(id && !checking()) this.refreshCaption(cx);
    }
    return this.captionState.label || identity(agent);
  }
  refreshCaption(cx) {
    const state=this.captionState;
    if(!state?.id || state.loading) return;
    state.loading=true;
    cx.spawn(async ctx=>{
      try {
        const data=await snapshot(state.id);
        if(state!==this.captionState) return;
        const raw=data?.timeline?.label ?? data?.timelineLabel;
        let label=typeof raw==='string' ? raw.trim() : '';
        const animal=label.match(/^(\S+) ([a-z][\w-]*)$/);
        if(animal && icons[animal[2]]===animal[1]) label=`${animal[1]} ${animal[2][0].toUpperCase()}${animal[2].slice(1)}`;
        if(label!==state.label) {state.label=label;ctx.notify();}
      } finally {state.loading=false;}
    });
  }
  refreshProjectBranch(cx) {
    const pane=panes().find(p=>p.focused);
    const path=pane?.app==='jcode' && this.projects[pane.terminal];
    const key=path && pathKey(path)!==pathKey(pane.cwd) && !activeSpace()?.machine ? path : null;
    if(key===this.branchPath && (!key || Date.now()<this.branchDue)) return;
    this.branchPath=key;
    this.branchDue=Date.now()+15000;
    const request=this.branchRequest={};
    if(!key) return;
    cx.spawn(async ctx=>{
      let branch='';
      try {
        const res=await exec('git',['-C',key,'symbolic-ref','--quiet','--short','HEAD'],{timeout:3000});
        if(res.code===0) branch=res.stdout.trim();
      } catch { /* No local branch available. */ }
      if(this.branchRequest!==request) return;
      setShared('jcode.projectBranch',{path:key,branch});
      ctx.notify();
    });
  }
  refreshProjects(cx) {
    this.refreshProjectBranch(cx);
    if(this.loadingProjects) return;
    const ids=agents().filter(a=>a.app==='jcode' && /^t[a-z0-9]+$/i.test(a.address)).map(a=>a.address).sort();
    const key=ids.join(',');
    if(this.projectKey===key && Date.now()<this.nextProjects) return;
    this.projectKey=key;
    this.nextProjects=Date.now()+15000;
    if(!ids.length) {
      this.projects={};
      setShared('jcode.projectPaths',{});
      return;
    }
    this.loadingProjects=true;
    cx.spawn(async ctx=>{
      try {
        const res=await exec(window()?.platform==='windows'?'python':'python3',['-I','-S','-c',projectQuery,...ids],{timeout:5000});
        this.projects=res.code===0 ? JSON.parse(res.stdout) : {};
      } catch { this.projects={}; }
      finally { this.loadingProjects=false; }
      setShared('jcode.projectPaths',this.projects);
      this.refreshProjectBranch(ctx);
      ctx.notify();
    });
  }
  endEdit(cx) {this.editing=null; cx.notify();}
  loadChoices(cx) {
    const on=activeSpace()?.machine ?? null;
    if (checking() || this.loaded===on) return;
    this.loaded=on;
    this.failed=false;
    this.choices=shared('new-menu.agents')?.[on ?? ''] || [];
    cx.spawn(async cx=>{
      try {
        const result=await knownAgents({on});
        if(this.loaded!==on) return;
        this.choices=result;
        setShared('new-menu.agents',{...shared('new-menu.agents'),[on ?? '']:result});
      } catch {this.failed=true;}
      cx.notify();
    });
  }
  project(t,width,expanded=false) {
    const space=activeSpace();
    const name=space?.name || '工作区';
    const dismiss=()=>closeOverlay(props().overlay);
    const action=fn=>()=>{if(expanded) dismiss();fn();};
    const menu=()=>{
      if(!space) return;
      dismiss();
      openOverlay({mod:'jcode-side',kind:'popup',width:216,height:260,props:{menu:'space',space:space.id}});
    };
    const inset=expanded?pickerInset:0;
    return h_flex().w_full().h(topHeight-2*inset).flex_none().px(10-inset).items_center().gap(6)
      .when(!expanded,e=>e.bg(t.canvas))
      .child(h_flex().id('graphite-collapse').size(24).flex_none().items_center().justify_center().rounded(4)
        .cursor_pointer().tooltip('折叠侧栏').hover(e=>e.bg(t.hover)).text_color(t.muted)
        .on_mouse_down('left',stop).on_click(action(toggleSidebar)).child(svg('mods/workspace-chrome/sidebar.svg').size(15)))
      .child(div().w(1).h(16).flex_none().bg(t.border))
      .child(v_flex().id('graphite-project').min_w(0).flex_1().h(expanded?48:52).px(expanded?11:12).py(expanded?4:7).gap(2)
        .when(!expanded,e=>e.rounded(5))
        .when(expanded,e=>e.rounded_t(8).border_t(1).border_l(1).border_r(1).border_color(t.border).bg(t.popover))
        .cursor_pointer().when(!expanded,e=>e.hover(s=>s.bg(t.hover))).tooltip(expanded?'收起工作区':space?.folder || name)
        .on_mouse_down('left',stop).on_click(expanded?dismiss:()=>panel(space?.id,'spaces',width-2*pickerInset,topHeight+500-2*pickerInset,{x:pickerInset,y:pickerInset}))
        .when(expanded,e=>e.on_mouse_down('right',menu))
        .child(h_flex().min_w(0).h(20).items_center().gap(8).child(icon('folder',16).text_color(t.accent).flex_none())
          .child(text(name,t.foreground,14).font_semibold().line_height('20px')).child(icon(expanded?'x':'chevron-down',12).text_color(t.muted).flex_none()))
        .child(text((space?.folder || '~').replaceAll('\\','/'),t.muted,12).line_height('16px').text_ellipsis_middle()))
      .child(button(t,'graphite-palette','search',`搜索会话或路径 (${hint('app.palette') || 'Ctrl P'})`,action(()=>run('app.palette'))))
      .child(button(t,'graphite-space-new','plus','新建工作区',action(()=>run('space.new'))));
  }
  pickSpace(id) {closeOverlay(props().overlay);run('space.select',{id});}
  spacePicker(t) {
    const normalize=s=>s.replaceAll('\\','/').toLowerCase();
    const query=normalize(this.lookup.value().trim());
    const all=spaces(), recent=all.filter(s=>!s.active);
    const rows=query ? all.filter(s=>normalize(`${s.name} ${s.folder || ''}`).includes(query))
      : recent;
    this.spaceIndex=Math.min(this.spaceIndex,Math.max(0,rows.length-1));
    this.firstSpace=rows[this.spaceIndex]?.id;
    const add=()=>{closeOverlay(props().overlay);run('space.new');};
    const clear=()=>{this.lookup.set_value('');this.lookup.focus();};
    const move=(ev,cx)=>{
      if(ev.key==='escape') closeOverlay(props().overlay);
      else if(rows.length && (ev.key==='up' || ev.key==='down')) {
        this.spaceKeyboard=true;
        this.spaceIndex=(this.spaceIndex+(ev.key==='up'?-1:1)+rows.length)%rows.length;
        this.spaceScroll.scroll_to_item(this.spaceIndex);
        cx.notify();
      } else return;
      cx.stop_propagation();
    };
    const heading=(label,count='')=>h_flex().h(36).items_center().px(12)
      .child(text(label,t.muted,11).font_semibold().flex_1()).child(text(count,t.muted,11));
    // A native popup adds an 8px inset. Use an anchored window to keep header content fixed.
    return v_flex().size_full().on_mouse_down('left',stop).on_mouse_down_out(()=>closeOverlay(props().overlay)).on_key_down(move)
      .child(this.project(t,null,true))
      .child(v_flex().flex_1().min_h(0).rounded(8).border(1).border_color(t.border).bg(t.popover).px(8).pb(8)
      .child(h_flex().h(42).flex_none().gap(10).items_center().px(12)
        .child(icon('search',15).text_color(query?t.accent:t.muted))
        .child(div().flex_1().min_w(0).child(Input.new(this.lookup)))
        .child(query?button(t,'clear-space','x','清空搜索',clear):badge('Esc',t)))
      .child(v_flex().id('graphite-spaces').min_h(0).flex_1().overflow_y_scrollbar().mode('hover').track_scroll(this.spaceScroll)
        .children(rows.map((s,i)=>v_flex().flex_none()
          .when(!!query && i===0,e=>e.child(heading(`匹配工作区  ·  ${rows.length}`)))
          .when(!query && s===recent[0],e=>e.child(heading('最近使用',`共 ${all.length} 个`)))
          .child(h_flex().id(`space-${s.id}`).h(36).items_center().px(12).py(8).gap(10).rounded(5)
          .tooltip([s.machine,s.folder,s.branch].filter(Boolean).join(' · ') || s.name).cursor_pointer()
          .when(this.spaceKeyboard && i===this.spaceIndex,e=>e.bg(t.selected)).hover(e=>e.bg(t.hover))
          .on_click(()=>this.pickSpace(s.id)).on_mouse_down('right',()=>{
            closeOverlay(props().overlay);
            openOverlay({mod:'jcode-side',kind:'popup',width:216,height:260,props:{menu:'space',space:s.id}});
          }).child(icon('folder',15).text_color(s.active?t.accent:t.muted)).child(text(s.name,t.foreground,13).flex_1().line_height('20px'))
          .child(text([s.machine,s.folder?.replaceAll('\\','/')].filter(Boolean).join(' · '),t.muted,12).flex_1().line_height('20px').text_ellipsis_middle())
          .child(h_flex().w(16).flex_none().when(s.active,e=>e.child(icon('check',14).text_color(t.accent)))
            .when(!s.active && this.spaceKeyboard && i===this.spaceIndex,e=>e.child(text('↵',t.muted).line_height('20px')))))))
        .when(!rows.length && !!query,e=>e.child(v_flex().flex_1().items_center().justify_center().gap(12)
          .child(icon('folder',30).text_color(t.accent)).child(text('没有匹配的工作区',t.foreground,14).font_semibold())
          .child(text('试试其他名称，或输入部分目录路径',t.muted))
          .when(!!query,v=>v.child(text('清空搜索',t.accent).id('reset-space').rounded(4).bg(t.raised).px(18).py(7).cursor_pointer().on_click(clear)))))
        .when(!rows.length && !query,e=>e.child(text('暂无其他工作区',t.muted).p(12))))
      .child(h_flex().h(44).flex_none().pr(12).items_center()
        .child(h_flex().id('add-workspace').h(36).px(12).py(8).gap(10).items_center().rounded(5).cursor_pointer()
          .hover(e=>e.bg(t.hover)).on_click(add).child(icon('plus',15).text_color(t.accent)).child(text('添加工作区',t.accent,13).font_semibold().line_height('20px')))
        .child(div().flex_1()).when(!!rows.length,e=>e.child(text('↑↓  选择      ↵  切换',t.muted)))))
      .child(div().absolute().left(42).right(65).top(topHeight-2*pickerInset).h(1).bg(t.popover));
  }
  newItems(t,space) {
    const execute=action=>{
      if (this.popup) closeOverlay(props().overlay);
      if (space?.id===activeSpace()?.id) action();
    };
    const row=(id,g,name,action,key='',enabled=true)=>h_flex().id(`create-${id}`).h(33).px(6).gap(6).items_center().rounded(3).flex_none()
      .text_color(enabled?t.muted:t.dim).tooltip(name)
      .when(enabled,e=>e.cursor_pointer().hover(s=>s.bg(t.raised)).on_click(()=>execute(action)))
      .child(g).child(text(name,enabled?t.foreground:t.dim).flex_1())
      .when(Boolean(key),e=>e.child(text(key,t.dim,10).flex_none()));
    const start=argv=>run('tab.new',{space:space?.id,argv});
    const programs=(this.loaded===(space?.machine ?? null)?this.choices:[]) || [];
    const local={key:'jcode',name:'Jcode',run:['jcode'],installed:true,tint:true,icon:'mods/jcode-menu/jcode-mark.svg'};
    const installed=programs.filter(p=>p.installed && (space?.machine || p.key!=='jcode'));
    if (!space?.machine) installed.unshift(local);
    const choices=installed.concat(programs.filter(p=>!p.installed && p.key!=='jcode').slice(0,2));
    const worktree=action=>openOverlay({mod:'worktree',kind:'dialog',width:action==='new'?460:560,height:action==='new'?280:480,
      props:{space:space?.id,folder:panes().find(p=>p.focused)?.cwd || space?.folder,action}});
    return v_flex().id('graphite-create').min_h(0).flex_1().w_full().p(5).overflow_y_scrollbar().mode('hover')
      .when(!!this.popup,e=>e.track_focus(this.handle).on_key_down(ev=>{
        if(ev.modifiers.control || ev.modifiers.alt || ev.modifiers.platform || !/^[1-9]$/.test(ev.key)) return;
        const agent=installed[Number(ev.key)-1];
        if(agent) execute(()=>start(agent.run));
      }))
      .child(row('terminal',icon('terminal',14),'Terminal',()=>start(),hint('tab.new')))
      .child(text('Start an agent',t.dim,11).flex_none().px(6).py(7))
      .children(choices.map((p,i)=>row(p.key,p.tint?svg(p.icon).size(14).text_color(t.foreground):image(p.icon).size(14),p.name,
        ()=>start(p.run),p.installed?(i<9?String(i+1):''):'未安装',p.installed)))
      .when(this.failed,e=>e.child(text('无法检查已安装的 Agent',t.dim,11)))
      .child(div().h(1).bg(t.border).my(6).flex_none())
      .child(row('space',icon('plus',14),'New space',()=>run('space.new'),hint('space.new')))
      .child(row('new-tree',icon('git-branch',14),'New worktree…',()=>worktree('new'),'',!!space))
      .child(row('open-tree',icon('branch',14),'Open worktree…',()=>worktree('open'),'',!!space));
  }
  select(id,cx) {
    this.searching=false;
    this.searchTabs.set_value('');
    if(activeSpace()?.tabs.some(t=>t.id===id)) run('tab.select',{id});
    cx.notify();
  }
  hoverRow(key) {
    return (over,cx)=>{
      const next=over?key:(this.hoverKey===key?null:this.hoverKey);
      if (this.hoverKey!==next) {this.hoverKey=next;cx.notify();}
    };
  }
  tabRow(t,tab,colors) {
    const {id,title,active,program}=tab;
    const root=h_flex().id(`graphite-tab-${id}`).h(38).py(1).flex_none().items_center();
    if (this.editing===id) return root.child(div().flex_1().min_w(0).child(Input.new(this.rename)));
    const ink=active?t.foreground:t.muted;
    return root.child(h_flex().id(`title-${id}`).h(36).flex_1().min_w(0).pl(8).pr(3).items_center().rounded(3)
      .relative().on_hover(this.hoverRow(`tab-${id}`))
      .child(wash(`hover-${id}`,colors.hover,!active && this.hoverKey===`tab-${id}`,100))
      .child(wash(`picked-${id}`,colors.selected,active,140))
      .when(this.over===id,e=>e.border_t(2).border_color(t.accent)).cursor_pointer().tooltip(title)
      .on_mouse_down('left',(ev,cx)=>{
        cx.stop_propagation();
        if(ev.click_count===2) {
          this.drag=null;
          this.editing=id;
          this.rename.set_value(title);
          this.rename.set_selected_range({start:0,end:title.length});
          this.rename.focus();
          cx.notify();
        } else this.drag=id;
      }).on_mouse_move((ev,cx)=>{
        if(this.drag && this.drag!==id && ev.pressed_button==='left' && this.over!==id){this.over=id;cx.notify();}
      }).on_mouse_up('left',(_,cx)=>{
        const from=this.drag;
        this.drag=this.over=null;
        if(from===id) this.select(id,cx);
        else {
          const move=moveTarget(activeSpace()?.tabs ?? [],from,id);
          if(move) run('tab.move',move);
          cx.notify();
        }
      })
      .when(Boolean(program?.icon),e=>e.child(div().id(`logo-${id}`).flex_none().mr(6).opacity(active?1:0.6)
        .child(program.tint ? svg(program.icon).size(14).text_color(ink) : image(program.icon).size(14))))
      .child(text(title,ink).flex_1().when(active,e=>e.font_semibold()))
      .when(active,e=>e.child(h_flex().id(`close-${id}`).size(21).items_center().justify_center().rounded(3)
        .relative().text_color(ink).tooltip('关闭标签').on_hover(this.hoverRow(`close-${id}`))
        .child(wash(`close-bg-${id}`,colors.hover,this.hoverKey===`close-${id}`,110))
        .on_mouse_down('left',stop).on_mouse_up('left',stop).on_click((_,cx)=>{cx.stop_propagation();run('tab.close',{id});})
        .child(icon('x',12)))));
  }
  // Only displaced rows animate. Keep positions local to the scroll region and
  // cap large jumps so an urgent agent doesn't travel across the entire list.
  updateMotion(rows,cx) {
    const last=this.motionRows;
    if(last && last.length===rows.length && rows.every((a,i)=>last[i].address===a.address && last[i].status===a.status)) return;
    this.motionRows=rows;
    if(!last) return;
    const old=new Map(last.map((a,i)=>[a.address,{index:i,status:a.status}]));
    const changes=new Map();
    rows.forEach((a,i)=>{
      const prev=old.get(a.address);
      if(!prev || (prev.index===i && prev.status===a.status)) return;
      const offset=Math.max(-2,Math.min(2,prev.index-i))*42;
      changes.set(a.address,{offset,previous:prev.status});
    });
    const motion=this.motion={changes,start:true,seq:(this.motion?.seq ?? 0)+1};
    if(!changes.size) return;
    cx.timer.after(24,ctx=>{
      if(this.motion!==motion) return;
      motion.start=false;
      ctx.notify();
    });
    cx.timer.after(230,ctx=>{
      if(this.motion!==motion) return;
      changes.clear();
      ctx.notify();
    });
  }
  focusAgent(a,active,cx) {
    this.searching=false;
    this.searchTabs.set_value('');
    const prior=this.lastTabs.get(a.address);
    const worker=prior && shared('jcode.workerParents')?.[prior]===a.address;
    this.lastAgent.set(a.space,a.address);
    if(!active && worker && a.space===activeSpace()?.id && activeSpace().tabs.some(t=>t.id===prior)) run('tab.select',{id:prior});
    else run('pane.focus',{pane:a.pane});
    cx.notify();
  }
  compactAgent(t,a,active) {
    const avatar=a.label.trim().split(/\s/)[0];
    const mark=/^\p{Extended_Pictographic}/u.test(avatar) && avatar.length<=8 ? avatar : Array.from(a.label.trim())[0] || '·';
    const status={working:'运行中',blocked:'待确认',done:'已完成',idle:'空闲'}[a.status];
    const label=[a.label,status,a.cwd || a.space_name].filter(Boolean).join(' · ');
    return h_flex().id(`agent-${a.address}`).size(36).flex_none().relative().rounded(6)
      .items_center().justify_center().cursor_pointer().tooltip(label).accessibility_label(label)
      .when(active,e=>e.bg(t.selected).child(div().absolute().left(0).w(3).h(18).rounded(2).bg(t.accent)))
      .hover(e=>e.bg(active?t.selected:t.hover)).on_mouse_down('right',(_,cx)=>this.agents.togglePin(a,cx))
      .on_click((_,cx)=>this.focusAgent(a,active,cx))
      .child(div().text_size(17).text_color(t.foreground).child(mark))
      .when(status && a.status!=='idle',e=>e.child(div().absolute().bottom(2).right(2).size(10).rounded_full()
        .border(2).border_color(active?t.selected:t.canvas).bg(t[a.status])));
  }
  compactRail(t,rows,agent) {
    const machine=activeSpace()?.machine;
    const {app,mode}=updates();
    return v_flex().size_full().min_h(0).items_center().bg(t.canvas).pb(8).gap(4)
      .child(v_flex().id('graphite-compact-agents').w_full().flex_1().min_h(0).items_center().gap(4)
        .overflow_y_scrollbar().mode('hover').track_scroll(this.scrollAgents)
        .children(rows.map(a=>this.compactAgent(t,a,a.address===agent?.address))))
      .child(button(t,'sheet-machines',machine?'server':'monitor','切换设备 · '+(machine || '本机'),()=>this.openMachines()).size(32))
      .child(button(t,'sheet-settings','settings','设置',()=>run('app.settings')).size(32).relative()
        .when(app.ready || (app.available && !(mode==='auto' && app.downloading)),e=>e.child(div().absolute().top(4).right(4).size(5).rounded_full().bg(t.accent))));
  }
  openMachines() {
    openOverlay({mod:'jcode-side',kind:'popup',width:220,height:320,props:{menu:'machines'}});
  }
  agentRow(t,a,active) {
    const colors=projectColors(t,a.cwd || a.space_name);
    const tooltip=[identity(a),a.label,a.space_name,a.cwd,a.branch,a.address].filter(Boolean).join(' · ');
    const change=this.motion?.changes.get(a.address);
    const row=h_flex().h(42).flex_none().items_center();
    if(change?.offset) row.id(`shift-${a.address}-${this.motion.seq}`).relative()
      .top(this.motion.start?change.offset:0).transition('top',{duration:175,easing:'ease-out'});
    return row.child(h_flex().id(`agent-${a.address}`).h(40).min_w(0).flex_1()
      .items_center().rounded(3).gap(5).pr(5).cursor_pointer().tooltip(tooltip)
      .relative().bg(colors.base).on_hover(this.hoverRow(`agent-${a.address}`))
      .child(wash(`picked-${a.address}`,colors.selected,active,150))
      .child(wash(`hover-${a.address}`,colors.hover,this.hoverKey===`agent-${a.address}`,110))
      .on_mouse_down('right',(_,cx)=>this.agents.togglePin(a,cx))
      .on_click((_,cx)=>this.focusAgent(a,active,cx))
      .child(fade(div().w(3).flex_none().rounded(1).bg(colors.stripe)
        .h(active?19:5).transition('height',{duration:160,easing:'ease-out'}),`stripe-${a.address}`,active))
      .child(v_flex().flex_1().min_w(0)
        .child(text(a.label,t.foreground,13).line_height('17px').when(active,e=>e.font_semibold()))
        .child(h_flex().gap(4).items_center()
          .child(text(projectLabel(a.cwd,a.space_name),t.muted,11).flex_1().line_height('15px'))
          .when(a.pinned,e=>e.child(icon('pin',10).text_color(t.dim)))
          .child(text(age(Date.now()-(a.since || this.agents.changed[a.address]?.at || Date.now())),t.dim,10).flex_none())))
      .child(statusMark(t,a,change?.previous)));
  }
  machineBar(t) {
    const machine=activeSpace()?.machine, label=machine || '本机';
    const {app,mode}=updates();
    const notify=app.ready || (app.available && !(mode==='auto' && app.downloading));
    return h_flex().id('graphite-machine-bar').h(32).flex_none().px(10).gap(4).items_center()
      .child(h_flex().id('sheet-machines').h(26).min_w(0).px(5).gap(6).rounded(4).items_center()
        .text_color(t.muted).cursor_pointer().tooltip('切换设备 · '+label).hover(s=>s.bg(t.hover))
        .on_click(()=>this.openMachines()).child(icon(machine?'server':'monitor',14).flex_none())
        .child(text(label,t.muted)).child(icon('chevron-down',12).flex_none()))
      .child(div().flex_1())
      .child(button(t,'sheet-settings','settings','设置',()=>run('app.settings')).relative()
        .when(notify,e=>e.child(div().absolute().top(2).right(2).size(5).rounded_full().bg(t.accent))));
  }
  columns(t,width,cx) {
    const all=spaces(), space=all.find(s=>s.active), ps=panes(), list=agents(), terms=terminals();
    if(this.agents.persist) this.agents.restorePins(terms);
    const byPane=new Map(ps.map(p=>[p.pane,p]));
    const byTab=new Map();
    for (const p of ps) if (!byTab.has(p.tab) || p.program?.agent && !byTab.get(p.tab).program?.agent) byTab.set(p.tab,p);
    const tabs=new Map(all.flatMap(s=>s.tabs).map(t=>[t.id,t]));
    const parents={...shared('jcode.workerParents')};
    const nativeParents=new Map(terms.filter(k=>k.parent).map(k=>[k.address,k.parent]));
    const roots=mainAgents(list,tabs,parents,nativeParents);
    const rootTabs=new Set(roots.map(a=>a.tab));
    for(const p of ps) if(!rootTabs.has(p.tab) && !parents[p.tab] && nativeParents.has(p.terminal)) parents[p.tab]=nativeParents.get(p.terminal);
    const nav=navigation(space,roots,ps,parents,this.lastAgent.get(space?.id));
    const agent=nav.selected;
    if (agent) {
      this.lastAgent.set(space.id,agent.address);
      if(nav.active && (nav.active.id===agent.tab || parents[nav.active.id]===agent.address)) this.lastTabs.set(agent.address,nav.active.id);
    }
    this.agents.track(list,Date.now());
    const rows=roots.map(a=>{
      const p=byPane.get(a.pane),tab=tabs.get(a.tab);
      const title=tab?titleFor(tab,p || a):a.title || a.address;

      const cwd=(a.app==='jcode' && this.projects[a.address]) || p?.cwd || all.find(s=>s.id===a.space)?.folder;
      const git=shared('jcode.projectBranch');
      const branch=p?.cwd && pathKey(cwd)===pathKey(p.cwd) ? p.branch : git?.path===cwd ? git.branch : null;
      return {...a,label:title,cwd,branch};
    });
    if (!this.bySpace) rows.sort(priority);
    this.updateMotion(rows,cx);
    setAgentOrder(rows.map(a=>a.address));
    if (agent?.address!==this.selectedId || this.compact!==(width<160)) {
      this.compact=width<160;
      this.selectedId=agent?.address;
      const at=rows.findIndex(a=>a.address===agent?.address);
      if(at>=0) this.scrollAgents.scroll_to_item(at);
    }
    if(width<160) return this.compactRail(t,rows,agent);
    const names=new Map(rows.map(a=>[a.address,a.label]));
    const visible=nav.visible.map(tab=>{
      const lead=byTab.get(tab.id);
      const parent=names.get(parents[tab.id]);
      const title=parent && tab.name.startsWith('Workers · ')?`${parent} · Workers`:titleFor(tab,lead);
      return {...tab,title,program:lead?.program};
    });
    const selectedRow=rows.find(a=>a.address===agent?.address);
    const colors=projectColors(t,selectedRow?.cwd || selectedRow?.space_name || nav.path);
    const filtered=matches(visible,this.searching?this.searchTabs.value():'');
    this.first=filtered[0]?.id;
    const left=Math.round(width*164/344), right=width-left;
    if (nav.active?.id!==this.activeId) {
      this.activeId=nav.active?.id;
      const at=filtered.findIndex(t=>t.active);
      if(at>=0) this.scrollTabs.scroll_to_item(at);
    }
    const order=(_,cx)=>{this.bySpace=!this.bySpace;cx.notify();};
    const search=(_,cx)=>{
      this.searching=!this.searching;
      this.searchTabs.set_value('');
      if(this.searching) this.searchTabs.focus();
      else this.searchTabs.blur();
      cx.notify();
    };
    const picker=()=>panel(space?.id,'new',right,446,{x:left,y:topHeight+40});
    if(!visible.length) this.loadChoices(cx);
    const caption=this.caption(agent,cx);
    return h_flex().size_full().min_h(0).bg(t.canvas).text_color(t.foreground).pb(8)
      .on_window_mouse_move((ev,cx)=>{if(this.drag && ev.pressed_button!=='left'){this.drag=this.over=null;cx.notify();}})
      .on_mouse_up('left',(_,cx)=>{this.drag=this.over=null;cx.notify();})
      .on_key_down((ev,cx)=>{
        if(ev.key!=='escape') return;
        if(this.editing) this.endEdit(cx);
        else if(this.searching) search(ev,cx);
        else return;
        cx.stop_propagation();
      })
      .child(v_flex().w(left).h_full().min_h(0).flex_none()
        .child(h_flex().h(40).flex_none().px(14).items_center().gap(7)
          .child(text('Agents',t.foreground,14).font_semibold()).child(badge(rows.length,t))
          .child(div().flex_1()).child(button(t,'sort-agents','clock',
            this.bySpace?'按工作区排列，点击切换为优先级':'按优先级排列，点击切换为工作区',order)))
        .child(v_flex().id('graphite-agents').flex_1().min_h(0).px(7).overflow_y_scrollbar().mode('hover').track_scroll(this.scrollAgents)
          .children(rows.map(a=>this.agentRow(t,a,a.address===agent?.address)))
          .when(!rows.length,e=>e.child(text('暂无 Agent',t.dim).p(8))))
        .child(this.machineBar(t)))
      .child(v_flex().flex_1().min_w(0).h_full().min_h(0).mr(4).rounded(6).bg(t.background)
        .child(v_flex().h(40).flex_none().pl(10).pr(5).pt(8)
          .child(h_flex().h(24).items_center().gap(4)
            .child(text(caption,t.foreground,14).font_semibold().tooltip(caption+' · '+(this.projects[agent?.address] || nav.path)))
            .child(badge(visible.length,t).tooltip('当前工作区的标签总数'))
            .child(div().flex_1()).when(visible.length>0,e=>e.child(button(t,'find-tab','search','搜索标签',search)))
            .child(button(t,'new-tab','plus','新建标签',picker).text_color(t.accent)))
          )
        .when(this.searching,e=>e.child(h_flex().px(5).gap(2).h(34).items_center().flex_none()
          .child(div().flex_1().min_w(0).child(Input.new(this.searchTabs))).child(button(t,'clear-tab','x','退出搜索',search)))
          .child(text(`${filtered.length} 个匹配项`,t.dim,11).px(11).py(6).flex_none()))
        .when(!visible.length,e=>e.child(this.newItems(t,space)))
        .when(visible.length>0,e=>e.child(v_flex().id('graphite-tabs').flex_1().min_h(0).px(6).overflow_y_scrollbar().mode('hover').track_scroll(this.scrollTabs)
          .children(filtered.map(tab=>this.tabRow(t,tab,colors)))
          .when(!filtered.length,box=>box.child(text('没有匹配的标签',t.dim).px(8).py(12))
            .child(text('清除搜索',t.accent).id('clear-search').px(8).cursor_pointer().on_click(search))))));
  }
  render(cx) {
    const t=theme();
    if(this.popup==='spaces') return this.spacePicker(t);
    if(this.popup==='new') return v_flex().size_full().rounded(6).border(1).border_color(t.border).bg(t.popover).child(this.newItems(t,activeSpace()));
    if(this.menu) return super.render(cx);
    const width=findNode(layout(),'sidebar')?.size?.px ?? 344;
    if (this.part==='top' && width>=300 && window()?.platform!=='macos') return this.project(t,width);
    if (this.part==='top' && width<160 && window()?.platform!=='macos') return h_flex().size_full().items_center().justify_center().bg(t.canvas)
      .child(h_flex().id('graphite-expand').size(32).items_center().justify_center().rounded(6).cursor_pointer()
        .tooltip('展开侧栏').hover(e=>e.bg(t.hover)).text_color(t.muted).on_mouse_down('left',stop)
        .on_click(toggleSidebar).child(svg('mods/workspace-chrome/sidebar.svg').size(16)));
    if (this.part==='agents' && (width>=300 || width<160)) return this.columns(t,width,cx);
    if (this.part==='agents') return v_flex().size_full().min_h(0).bg(t.canvas).pb(8)
      .child(div().flex_1().min_h(0).child(super.render(cx)))
      .child(div().h(32).flex_none().child(this.machineBar(t)));
    return super.render(cx);
  }
}
