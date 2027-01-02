import {div} from 'gpui-kit';
import {h_flex, v_flex, Input, InputState, ScrollHandle} from 'gpui-base';

const closed = item => item.status === 'closed';
const states = {open:'待开始', in_progress:'进行中', blocked:'受阻', deferred:'已推迟', closed:'已完成'};
const row = () => h_flex().flex_none().items_center().gap(6);
const label = (value,color,size=12) => div().min_w(0).text_color(color).text_size(size).child(String(value));
const field = (t,state) => div().flex_1().min_w(0).rounded(5).bg(t.raised).px(8).py(5).child(Input.new(state));

function input(placeholder,change) {
  const state=InputState.new({placeholder});
  state.on('change',(_,cx)=>{change?.();cx.notify();});
  return state;
}

export class BeadsView {
  constructor() {
    this.done=false;
    this.scroll=ScrollHandle.new();
    this.search=input('搜索标题、编号、描述或标签',()=>this.scroll.scroll_to_item(0));
    this.title=input('新任务标题');
    this.title.on('submit',(_,cx)=>this.create?.(cx));
    this.results=new Map();
  }

  // The controller publishes raw snapshots. Only clear a submitted title once
  // a new matching issue appears, preserving edits made while the request ran.
  reconcile(model) {
    if(model.loading) return;
    const pending=this.pending;
    if(model.error || model.missing) {if(!model.missing) this.pending=null;return;}
    if(pending && model.items.some(i=>i.title===pending.title && !pending.ids.has(i.id))) {
      if(this.title.value().trim()===pending.title) this.title.set_value('');
      this.pending=null;
    }
    for(const item of model.items) if(closed(item)) this.results.delete(item.id);
  }

  render(t,cx,model,act) {
    this.reconcile(model);
    const {items,loading,error,missing,detail}=model;
    const button=(id,name,click,active=false,disabled=false)=>{
      const b=row().id('beads-'+id).rounded(4).h(26).px(6).text_size(12)
        .text_color(disabled?t.dim:active?t.accent:t.foreground).child(name);
      if(active) b.bg(t.selected);
      if(!disabled) b.cursor_pointer().hover(s=>s.bg(t.hover)).on_click((_,ctx)=>click(ctx));
      return b;
    };
    const root=v_flex().size_full().min_h(0).rounded(6).bg(t.background).p(10).gap(8)
      .child(row().child(label('任务',t.foreground,16).font_semibold().flex_1())
        .child(button('history','会话记录',ctx=>act('history',{},ctx)))
        .child(button('refresh','刷新',ctx=>act('refresh',{},ctx),false,loading))
        .child(button('exit','×',ctx=>act('closePanel',{},ctx)).tooltip('关闭面板')));
    const path=missing ? model.root : model.project || model.root;
    if(path) root.child(label(path,t.muted,11).id('beads-root').truncate().tooltip(path));
    if(loading) root.child(label('正在加载…',t.muted));
    if(error) root.child(label(error,t.blocked));
    this.create=null;
    if(missing) return loading || !model.waiting ? root : root.child(label('Jcode 收到第一条实质性目标后会自动启用任务管理。仍可查看会话记录。',t.muted));

    const list=v_flex().id('beads-list').flex_1().min_h(0).gap(4).overflow_y_scrollbar().mode('hover').track_scroll(this.scroll);
    const current=items.find(i=>i.id===this.selected);
    const item=detail && detail.id===this.selected ? {...current,...detail,status:current?.status??detail.status,close_reason:current?.close_reason||detail.close_reason,closed_at:current?.closed_at||detail.closed_at} : current;
    const status=i=>label(states[i.status]??i.status,closed(i)?t.done:i.status==='in_progress'?t.working:i.status==='blocked'?t.blocked:t.muted);
    if(item) {
      root.child(row().child(button('back','‹ 返回',ctx=>{this.selected=null;ctx.notify();}))
        .child(status(item)).child(label(item.id,t.muted).truncate()));
      const body=v_flex().id('beads-detail').flex_1().min_h(0).gap(8).overflow_y_scrollbar().mode('hover');
      body.child(label(item.title,t.foreground,15).font_semibold());
      const meta=[item.priority!=null?`P${item.priority}`:'',item.issue_type,item.assignee,...(item.labels||[])].filter(Boolean);
      if(meta.length) body.child(label(meta.join(' · '),t.muted));
      if(!closed(item)) {
        if(item.status!=='in_progress') body.child(row().child(button('start','开始',ctx=>act('start',{id:item.id},ctx),true,loading)));
        if(!this.results.has(item.id)) this.results.set(item.id,input('填写完成结果'));
        const result=this.results.get(item.id);
        body.child(row().child(field(t,result)).child(button('close','完成',ctx=>{
          const reason=result.value().trim();
          if(reason) act('close',{id:item.id,reason},ctx);
        },true,loading||!result.value().trim())));
      }
      for(const [key,name] of [['close_reason','完成结果'],['description','描述'],['acceptance_criteria','验收标准'],['notes','备注'],['closed_at','完成时间']]) {
        if(item[key]) body.child(label(name,t.muted,11)).child(label(item[key],t.foreground));
      }
      if(item.comments?.length) {
        body.child(label('交接与讨论',t.muted,11));
        for(const c of item.comments) body.child(label(c.text,t.foreground))
          .child(label([c.author,c.created_at?.slice(0,10)].filter(Boolean).join(' · '),t.muted,11));
      }
      return root.child(body);
    }

    const count=items.filter(closed).length;
    const tab=(done,name,n)=>button(done?'done':'active',`${name} ${n}`,ctx=>{
      this.done=done;this.scroll.scroll_to_item(0);ctx.notify();
    },this.done===done);
    root.child(row().child(tab(false,'工作中',items.length-count)).child(tab(true,'已完成',count)))
      .child(row().child(field(t,this.search)));
    if(!this.done) {
      this.create=ctx=>{
        const title=this.title.value().trim();
        if(!title || loading) return;
        this.pending={title,ids:new Set(items.map(i=>i.id))};
        act('create',{title},ctx);
      };
      root.child(row().child(field(t,this.title)).child(button('create','创建',this.create,true,loading||!this.title.value().trim())));
    }
    const q=this.search.value().trim().toLowerCase();
    const visible=items.filter(i=>closed(i)===this.done && (!q || [i.id,i.title,i.description,i.labels,i.close_reason,i.notes].join(' ').toLowerCase().includes(q)));
    if(this.done) visible.sort((a,b)=>Date.parse(b.closed_at || b.updated_at)-Date.parse(a.closed_at || a.updated_at));
    if(!visible.length && !loading && !error) list.child(label(q?'没有匹配的任务':this.done?'暂无已完成任务':'暂无工作中的任务',t.muted));
    for(const i of visible) {
      list.child(v_flex().id('beads-item-'+i.id).flex_none().rounded(3).p(7).gap(4).cursor_pointer()
        .hover(s=>s.bg(t.hover)).tooltip(i.title).on_click((_,ctx)=>{
          this.selected=i.id;act('show',{id:i.id},ctx);ctx.notify();
        }).child(label(i.title,t.foreground,13).truncate().font_semibold())
        .when(closed(i) && !!i.close_reason,e=>e.child(label(i.close_reason,t.muted).truncate().tooltip(i.close_reason)))
        .child(row().child(status(i)).child(label(i.id,t.muted,11).truncate().flex_1())
          .when(closed(i) && !!i.closed_at,e=>e.child(label(i.closed_at.slice(0,10),t.muted,11)))
          .child(label(i.priority==null?'':`P${i.priority}`,t.muted,11))));
    }
    return root.child(list);
  }
}
