import {div, svg} from 'gpui-kit';
import {h_flex, v_flex, Input, InputState, ScrollHandle} from 'gpui-base';
import {icons} from './icons.js';
import {closed, taskTree, when, sectioned} from './beads-list.js';
import {taskMeta} from './beads-meta.js';

const row = () => h_flex().flex_none().items_center().gap(6);
const label = (value,color,size=12) => div().min_w(0).text_color(color).text_size(size).child(String(value));
const clip = (value,color,size) => label(value,color,size).flex_1().truncate().tooltip(String(value));
const field = (t,state) => div().flex_1().min_w(0).rounded(5).bg(t.background).px(8).py(6).child(Input.new(state));
const chrome = new Set(['chevron-left','chevron-down','chevron-right','search','plus','x','check','spinner','circle-check','clock','file-text','folder']);
function icon(name,color,size=15) {
  const path=chrome.has(name)?'workspace-chrome/':'jcode-panel/beads-';
  const el=svg(`mods/${path}${name}.svg`).size(size).flex_none().text_color(color);
  return name==='spinner'?el.spin(900):el;
}
function input(placeholder,change) {
  const state=InputState.new({placeholder});
  state.on('change',(_,cx)=>{change?.();cx.notify();});
  return state;
}
function owner(item,meta) {
  const name=meta.name;
  return name ? [icons[name],name[0].toUpperCase()+name.slice(1)].filter(Boolean).join(' ') : item.assignee || '';
}
function waitLabel(item) {
  const minutes=Math.floor((Date.now()-Date.parse(item.updated_at))/60000);
  if(!Number.isFinite(minutes) || minutes<0 || minutes>=1440) return when(item).text;
  if(!minutes) return '刚刚';
  return minutes<60?`${minutes} 分钟前`:`${Math.floor(minutes/60)} 小时前`;
}
function toggle(set,key) { if(!set.delete(key)) set.add(key); }
function control(t,id,glyph,text,click,options={}) {
  const {primary,active,disabled,tip}=options;
  const color=disabled?t.dim:primary?t.background:active?t.accent:t.foreground;
  const b=row().id('beads-'+id).rounded(5).h(primary?35:29).px(primary?12:6).justify_center();
  if(primary) b.bg(disabled?t.raised:t.accent);
  if(tip) b.tooltip(tip);
  if(glyph) b.child(icon(glyph,color));
  if(text) b.child(label(text,color,13).font_semibold());
  if(!disabled) b.cursor_pointer().hover(e=>e.bg(primary?t.accent:t.hover)).on_click((_,cx)=>click(cx));
  return b;
}
const interactive=(el,t,id,cb)=>el.id('beads-'+id).cursor_pointer().rounded(5)
  .hover(e=>e.bg(t.hover)).on_click((_,ctx)=>cb(ctx));
function statusIcon(t,i,child=false) {
  if(closed(i)) return icon(child?'check':'circle-check',child?t.dim:t.done,child?13:16);
  if(i.status==='blocked') return label('!',t.blocked,11).font_semibold().px(5).rounded(4).bg(t.blocked+'26');
  if(i.status==='in_progress') return icon('spinner',t.working,13);
  return icon(i.status==='deferred'?'clock':'circle',t.dim,13);
}
const divider=t=>div().flex_none().h(1).bg(t.border);
const mutedGroups=['等待依赖','已推迟','近 7 天的其他任务','更早'];

export class BeadsView {
  constructor() {
    this.done=false;
    this.scroll=ScrollHandle.new();
    this.search=input('搜索任务、编号或成果',()=>this.scroll.scroll_to_item(0));
    this.title=input('新任务标题');
    this.title.on('submit',(_,cx)=>this.create?.(cx));
    this.results=new Map();
    this.comments=new Map();
    this.folds=new Set(mutedGroups);
    this.expanded=new Set();
    this.completed=new Set();
    this.stack=[];
  }
  reconcile(model) {
    if(model.loading || model.missing) return;
    const pending=this.pending;
    if(pending && !model.error && model.items.some(i=>i.title===pending.title && !pending.ids.has(i.id))) {
      if(this.title.value().trim()===pending.title) {
        this.title.set_value('');this.creating=false;
      }
      this.pending=null;
    }
    const comment=this.sent;
    if(comment && model.detail?.id===comment.id && !model.error &&
        model.detail.comments?.filter(c=>c.text===comment.text).length>comment.before) {
      if(comment.state.value().trim()===comment.text) comment.state.set_value('');
      this.sent=null;
    }
    for(const item of model.items) if(closed(item)) {
      this.results.delete(item.id);
      if(this.confirm===item.id) this.confirm=null;
    }
  }
  render(t,cx,model,act) {
    this.reconcile(model);
    const {items,loading,error,missing,detail}=model;
    if(items!==this.snapshot) {
      this.snapshot=items;
      this.meta=new Map(items.map(i=>[i.id,taskMeta(i)]));
      this.tree=taskTree(items,this.meta);
    }
    const current=!missing && this.tree.byId.get(this.selected);
    const item=current && detail?.id===current.id?{...current,...detail,status:current.status}:current;
    const open=(id,ctx)=>{
      if(loading) return;
      this.confirm=null;this.more=false;this.discuss=false;this.notes=false;
      this.selected=id;model.sessionError=null;
      // The long list already contains task details. Fetch comments on demand.
      ctx.notify();
    };
    const change=fn=>ctx=>{fn();ctx.notify();};
    const btn=(...args)=>control(t,...args);
    const toggleDiscussion=ctx=>{
      this.discuss=!this.discuss;
      if(this.discuss && !item.comments && item.comment_count!==0 && detail?.id!==item.id)
        act('show',{id:item.id},ctx);
      ctx.notify();
    };
    const root=v_flex().size_full().min_h(0).rounded(6).bg(t.background).px(item?9:8);
    const bar=row().h(item?49:50).gap(item?3:9);
    if(item) bar.child(btn('back','chevron-left','',ctx=>open(this.stack.pop(),ctx),{tip:'返回'}));
    else bar.child(div().pl(8).child(icon('list-checks',t.accent,18)));
    bar.child(label(item?'任务详情':'任务',t.foreground,16).font_semibold().flex_1().truncate()
      .tooltip(model.project || model.root || '任务'));
    if(!item) {
      bar.child(btn('search','search','',change(()=>{
        this.searching=!this.searching;
        if(this.searching) this.search.focus();else this.search.set_value('');
      }),{active:this.searching,disabled:missing,tip:'搜索任务'}));
      bar.child(btn('new','plus','',change(()=>{
        this.creating=!this.creating;this.done=false;
        if(this.creating) this.title.focus();
      }),{tip:'新建任务',disabled:missing,active:this.creating}));
    }
    bar.child(btn('more','ellipsis','',change(()=>this.more=!this.more),{tip:'更多操作',active:this.more}));
    bar.child(btn('exit','x','',ctx=>act('closePanel',{},ctx),{tip:'关闭面板'}));
    root.child(bar).child(divider(t).mx(item?0:8));
    if(this.more || error || (missing && !loading && model.waiting)) root.child(row().py(4)
      .child(btn('refresh','refresh-cw','刷新',ctx=>{this.more=false;act(item?'show':'refresh',item?{id:item.id}:{},ctx);},{disabled:loading}))
      .when(!!item,e=>e.child(btn('discussion','messages-square','交接备注',toggleDiscussion))));
    if(loading && item) root.child(row().px(7).py(5).child(icon('spinner',t.dim,12)).child(label('正在加载…',t.muted)));
    if(error || model.sessionError) root.child(label(error || model.sessionError,t.blocked).p(7).flex_none());
    this.create=null;
    const env={t,model,open,btn,act,change,loading,toggleDiscussion};
    if(item) return this.details(root,item,env);
    this.list(root,env);
    return root.child(divider(t).mx(8)).child(interactive(row().h(49).px(9).gap(11),t,'history',ctx=>act('history',{},ctx))
      .child(icon('history',t.dim)).child(label('会话记录',t.muted,13).flex_1()).child(icon('chevron-right',t.dim,14)));
  }
  list(root,env) {
    const {model,t,btn,act,change,loading}=env;
    const q=this.search.value().trim().toLowerCase();
    const active=model.missing?[]:sectioned(this.tree,false,q,this.priorityOnly,this.meta);
    const done=model.missing?[]:sectioned(this.tree,true,q,this.priorityOnly,this.meta);
    const tab=(isDone,name,groups)=>{
      const on=this.done===isDone;
      const count=groups.reduce((total,[,items])=>total+items.length,0);
      return interactive(row().h(48).gap(11).w(68),t,isDone?'done':'active',change(()=>{
        this.done=isDone;this.scroll.scroll_to_item(0);
      })).rounded(0).border_b(2).border_color(on?t.accent:t.background)
        .child(label(name,on?t.accent:t.muted,13).font_semibold()).child(label(model.missing?'–':count,t.dim));
    };
    root.child(row().pl(8).gap(0).child(tab(false,'工作中',active)).child(div().w(31).flex_none()).child(tab(true,'已完成',done)).child(div().flex_1())
      .child(btn('filter','list-filter','',change(()=>{this.priorityOnly=!this.priorityOnly;this.scroll.scroll_to_item(0);}),
        {tip:this.priorityOnly?'显示全部优先级':'只看高优先级 P0 / P1',active:this.priorityOnly}))).child(divider(t).mx(8));
    if(model.missing) {
      const area=v_flex().flex_1().p(8);
      if(model.waiting) area.child(label('Jcode 收到第一条实质性目标后会自动启用任务管理。仍可查看会话记录。',t.muted));
      else if(!model.error) area.child(row().h(38).child(icon('spinner',t.dim,12)).child(label('正在加载…',t.muted)));
      root.child(area);
      return;
    }
    if(this.priorityOnly) root.child(row().child(btn('reset-filter','x','仅 P0 / P1',change(()=>this.priorityOnly=false),{active:true})));
    if(this.searching) root.child(row().mt(7).rounded(5).bg(t.raised).p(3).child(field(t,this.search)));
    if(this.creating && !this.done) {
      this.create=ctx=>{
        const title=this.title.value().trim();
        if(!title || loading) return;
        this.pending={title,ids:new Set(model.items.map(i=>i.id))};
        act('create',{title},ctx);
      };
      root.child(row().mt(7).rounded(5).bg(t.raised).p(4).child(field(t,this.title))
        .child(btn('create',null,'创建',this.create,{primary:true,disabled:loading||!this.title.value().trim()})));
    }
    const list=v_flex().id('beads-list').flex_1().min_h(0).overflow_y_scrollbar().mode('hover').track_scroll(this.scroll);
    const groups=this.done?done:active;
    if(!groups.length && !loading && !model.error) list.child(label(q||this.priorityOnly?'没有匹配的任务':this.done?'暂无已完成任务':'暂无工作中的任务',t.muted).p(12));
    let groupGap=8;
    for(const [name,items] of groups) {
      const key=q || this.priorityOnly?'filter-'+name:name;
      const folded=this.folds.has(key);
      const color=name==='需要处理'||name==='受阻'?t.blocked:name==='进行中'?t.working:t.dim;
      list.child(interactive(row().h(38).px(6).gap(8).mt(groupGap),t,'group-'+name,change(()=>toggle(this.folds,key)))
        .child(icon(folded?'chevron-right':'chevron-down',t.dim,13)).child(label(name,color).font_semibold()).child(label(items.length,t.dim)));
      groupGap=folded?8:14;
      if(!folded) for(const item of items) list.child(this.entry(item,env));
    }
    root.child(list);
  }
  entry(item,env) {
    const {t,open,change}=env, meta=this.meta.get(item.id), id=item.id;
    const kids=this.tree.children.get(id)||[], done=kids.filter(closed), expanded=kids.length && this.expanded.has(id);
    const group=this.tree.groups.get(id), needs=group==='需要处理';
    const person=owner(item,meta);
    const progress=!expanded && kids.find(i=>i.status==='in_progress')?.title;
    const note=this.done?meta.summary:needs&&!meta.needsUser?'子任务等待确认':meta.blockedReason||progress;
    const byline=!this.done && (!needs || !note) && person;
    const subtitle=note && note!==item.title?note:'';
    const twoLines=byline || subtitle;
    const height=expanded?61:twoLines?54:38;
    const card=v_flex().flex_none().rounded(6).mb(expanded?11:twoLines?(this.done?5:4):0);
    if(expanded) card.bg(t.raised);
    else card.id('beads-card-'+id).hover(e=>e.bg(t.raised));
    const top=row().gap(0).items_start();
    const inset=expanded?11:twoLines?7:8;
    if(kids.length && !this.done) top.child(interactive(row().w(25).h(22+2*inset).justify_center(),t,'expand-'+id,change(()=>toggle(this.expanded,id)))
      .child(icon(expanded?'chevron-down':'chevron-right',t.dim,13)).tooltip(expanded?'收起子任务':'展开子任务'));
    else top.child(div().w(this.done?9:25).flex_none());
    const main=v_flex().id('beads-item-'+id).cursor_pointer().min_w(0).flex_1().h(height).pt(inset).pr(this.done?0:16)
      .on_click((_,ctx)=>{this.stack=[];open(id,ctx);});
    const status=needs||item.status==='blocked'
      ?row().size(16).justify_center().rounded(4).bg(t.blocked).child(label('!',t.background,12).font_semibold())
      :this.done?icon('circle-check',t.done,15):statusIcon(t,item);
    const offset=this.done?28:26;
    const first=row().h(22).gap(0).child(row().w(17).justify_center().child(status))
      .child(div().w(offset-17).flex_none()).child(clip(item.title,t.foreground,14).when(!!expanded||needs,e=>e.font_semibold()));
    if(kids.length && !this.done) first.child(label(`${done.length} / ${kids.length}`,t.muted).pl(6).flex_none());
    if(this.done) first.child(div().w(6));
    else if(needs) first.child(icon('chevron-right',t.dim,14));
    else if(item.priority!=null && item.priority<=1) first.child(icon('flag',item.priority===0?t.blocked:t.working,13));
    main.child(first);
    if(twoLines) {
      const second=row().h(19).pl(offset);
      if(byline) second.child(label(person,t.muted,12).truncate().tooltip(person)
        .when(!!subtitle,e=>e.flex_none().max_w(100)));
      if(byline && subtitle) second.child(label('·',t.dim));
      if(subtitle) second.child(clip(subtitle,needs?t.blocked:t.dim,12));
      if(needs && item.updated_at) second.child(label(waitLabel(item),t.dim,11).flex_none());
      main.child(second);
    }
    top.child(main);
    if(this.done) {
      const side=row().h(22+2*inset).pr(16);
      if(kids.length) side.child(interactive(row().h(26).gap(2).px(4),t,'expand-'+id,change(()=>toggle(this.expanded,id)))
        .child(label(done.length+'/'+kids.length,t.muted,11))
        .child(icon(expanded?'chevron-down':'chevron-right',t.dim,12)).tooltip(expanded?'收起子任务':'展开子任务'));
      top.child(side.child(label(when(item).text,t.dim,11).pl(6).flex_none()));
    }
    card.child(top);
    if(expanded) {
      const box=v_flex().flex_none().px(16).pb(8).child(divider(t).mb(5));
      const show=this.completed.has(id);
      if(done.length) box.child(interactive(row().h(27).px(12).gap(10),t,'completed-'+id,change(()=>toggle(this.completed,id)))
        .child(icon(show?'chevron-down':'chevron-right',t.dim,13)).child(label(`已完成 ${done.length} 项`,t.dim)));
      if(show) for(const child of done) box.child(this.childRow(child,env,30,id));
      for(const child of kids) if(!closed(child)) box.child(this.childRow(child,env,12,id));
      card.child(box);
    }
    return card;
  }
  childRow(child,env,padding,parentId) {
    const {t,open}=env;
    const el=interactive(row().h(this.selected?28:27).pl(padding).pr(5).gap(10),t,'child-'+parentId+'-'+child.id,ctx=>{
      if(this.selected) this.stack.push(this.selected);
      open(child.id,ctx);
    });
    return el.child(statusIcon(t,child,true)).child(clip(child.title,closed(child)?t.dim:t.foreground,13)
      .when(child.status==='in_progress',n=>n.font_semibold()));
  }
  details(root,item,env) {
    const {t,btn,act,model,change,loading}=env, id=item.id;
    const meta=taskMeta(item), isDone=closed(item), kids=this.tree.children.get(id)||[];
    const count=kids.filter(closed).length, waiting=!isDone && meta.needsUser;
    const confirming=!isDone && this.confirm===id;
    const body=v_flex().id('beads-detail-'+id).flex_1().min_h(0).gap(10).px(7).overflow_y_scrollbar().mode('hover');
    const heading=name=>label(name,t.foreground,14).font_semibold().flex_none().mt(10);
    const para=(s,color=t.muted)=>label(s,color,13).flex_none().line_height('21px');
    const section=(title,value)=>{if(value) body.child(heading(title)).child(para(value));};
    const state=isDone?'已完成':waiting?'待确认':this.tree.groups.get(id);
    const color=isDone?t.done:waiting||item.status==='blocked'?t.blocked:item.status==='in_progress'?t.working:t.dim;
    body.child(row().mt(12).child(clip(id,t.dim)).child(statusIcon(t,item)).child(label(state,color).font_semibold()));
    body.child(label(item.title,t.foreground,18).font_semibold().flex_none());
    const info=[owner(item,meta),isDone?when(item).full:item.priority!=null?'P'+item.priority:null,...(item.labels||[])].filter(Boolean);
    if(info.length) body.child(para(info.join('  ·  '),t.dim));
    if(isDone) {
      const summary=row().mt(8).child(label('工作成果',t.foreground,14).font_semibold().flex_1());
      if(meta.session && meta.summary && item.notes?.includes('result · '+meta.summary))
        summary.child(icon('sparkles',t.accent,13)).child(label('Agent 自动记录',t.dim,11));
      body.child(divider(t)).child(summary).child(para(meta.summary || '未记录成果摘要',t.foreground));
      body.child(heading('交付记录'));
      for(const [glyph,name,value,yes,no] of [
        ['circle-check','验证',meta.verified,'验证通过','未通过'],
        ['git-commit-horizontal','提交',meta.committed,'已提交','尚未提交'],
        ['cloud','部署',meta.deployed,'已部署','未部署或已回滚']]) {
        body.child(row().h(28).child(icon(glyph,t.dim)).child(label(name,t.muted,13).flex_1())
          .child(label(value==null?'未记录':value?yes:no,value==null?t.dim:value?t.done:t.muted,13)));
      }
      if(meta.head) body.child(label('交付时 HEAD  ·  '+meta.head.slice(0,9),t.dim).tooltip(meta.head).flex_none());
    } else if(waiting || item.status==='blocked' || state==='等待依赖') {
      const reason=meta.blockedReason || item.blocked_by?.join?.('、') || (waiting?'请到关联会话确认。':'尚未记录阻塞原因。');
      body.child(v_flex().flex_none().rounded(6).bg(t.raised).p(12).gap(8)
        .child(label(waiting?'需要你确认':state,t.blocked,14).font_semibold()).child(para(reason)));
    }
    section('任务描述',item.description);
    section('验收标准',item.acceptance_criteria);
    if(kids.length) {
      body.child(row().mt(10).child(label('子任务',t.foreground,14).font_semibold().flex_1())
        .child(label(`${count} / ${kids.length}`,t.muted)));
      const list=v_flex().flex_none();
      for(const child of kids) list.child(this.childRow(child,env,2,id));
      body.child(list);
    }
    const disclosure=(key,glyph,text,fn)=>interactive(row().h(36).px(4),t,key,fn)
      .child(icon(glyph,t.dim)).child(label(text,t.foreground,13).flex_1())
      .child(icon(this[key]?'chevron-down':'chevron-right',t.dim,13));
    body.child(divider(t));
    if(meta.notes) {
      body.child(disclosure('notes','file-text','工作记录',change(()=>this.notes=!this.notes)));
      if(this.notes) body.child(para(meta.notes));
    }
    const comments=item.comments || [];
    body.child(disclosure('discuss','messages-square','交接与讨论  ·  '+(item.comment_count??comments.length),env.toggleDiscussion));
    if(this.discuss) {
      for(const c of comments) body.child(label([c.author,c.created_at?.slice(0,10)].filter(Boolean).join(' · '),t.dim).flex_none()).child(para(c.text,t.foreground));
      if(!this.comments.has(id)) this.comments.set(id,input('添加交接备注'));
      const state=this.comments.get(id);
      body.child(row().bg(t.raised).p(4).rounded(5).child(field(t,state))
        .child(btn('send','send','',ctx=>{
          const text=state.value().trim();
          if(!text) return;
          this.sent={id,text,state,before:comments.filter(c=>c.text===text).length};
          act('comment',{id,text},ctx);
        },{disabled:loading||!state.value().trim(),tip:'发送备注'})));
    }
    body.child(div().h(8).flex_none());
    root.child(body);
    if(confirming) {
      if(!this.results.has(id)) this.results.set(id,input('补充备注（选填）'));
      const result=this.results.get(id);
      const confirm=v_flex().flex_none().rounded(6).bg(t.raised).p(12).gap(10).mb(8)
        .child(label('完成任务',t.foreground,14).font_semibold());
      if(kids.length) confirm.child(label(count===kids.length?`${count} 个子任务均已完成，可直接确认。`:
        `仍有 ${kids.length-count} 个子任务未完成。`,count===kids.length?t.muted:t.working));
      confirm.child(row().child(field(t,result))).child(row()
        .child(btn('cancel',null,'取消',change(()=>this.confirm=null),{disabled:loading})).child(div().flex_1())
        .child(btn('confirm','check','确认完成',ctx=>act('close',{id,reason:result.value().trim()},ctx),{primary:true,disabled:loading})));
      return root.child(confirm);
    }
    const footer=row().py(10).gap(2);
    if(meta.session) footer.child(btn('session',waiting?'arrow-up-right':'messages-square',waiting?'前往处理':'打开会话',ctx=>act('session',{session:meta.session},ctx),{primary:waiting,tip:meta.session}));
    if(!isDone && item.status==='open') footer.child(btn('start',null,'开始',ctx=>act('start',{id},ctx),{disabled:loading,primary:true}));
    footer.child(div().flex_1());
    if(isDone) footer.child(btn('reopen','rotate-ccw','重新打开',ctx=>act('reopen',{id},ctx),{disabled:loading}));
    else footer.child(btn('close','check','完成任务',change(()=>this.confirm=id),{primary:!waiting&&item.status!=='open',disabled:loading}));
    return root.child(divider(t)).child(footer);
  }
}
