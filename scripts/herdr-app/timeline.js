import { div, svg } from 'gpui-kit';
import { h_flex, v_flex, Input, InputState, ScrollHandle } from 'gpui-base';
import { checking, home, writeTextFile } from 'herdr';
import { current } from './data.js';

const time = at => {
  const d = new Date(at * 1000);
  return [d.getHours(), d.getMinutes()].map(x=>String(x).padStart(2,'0')).join(':');
};
const names = {completed:'已完成',failed:'失败',cancelled:'已取消',waiting:'等待',blocked:'依赖中',needs_user:'需要你',needs_review:'待确认',pending:'待开始',in_progress:'执行中'};
export function visibleNodes(feed, objective, task) {
  return feed.nodes.filter(n => n.objective_id === objective && (!task || n.task_ids.includes(task))).reverse();
}
export function prepareTimeline(s,feed){
  s.tasks ||= ScrollHandle.new();
  const id=s.goal||feed?.current;
  if(!s.events||s.activeGoal!==id){s.activeGoal=id;s.task=s.node=null;s.events=ScrollHandle.new();s.limit=30;}
}
export function catchUp(s,feed){
  if(s.away && s.seen!=null && feed.revision>s.seen){
    const updates=feed.nodes.filter(n=>n.seq>s.seen);
    const important=updates.filter(n=>['verification','decision','result'].includes(n.kind)||['blocked','needs_user','needs_review','failed'].includes(n.status)).slice(-2).reverse();
    if(updates.length)s.brief={count:updates.length,important};
  }
  s.away=false;s.seen=feed.revision;
}
export function timeline(panel, data, t, cx) {
  const feed = data.timeline || {objectives:[], nodes:[]};
  const s = panel.selection;
  const session = data.context?.session;
  catchUp(s,feed);
  const goal = feed.objectives.find(o=>o.id===(s.goal || feed.current));
  const tasks = (goal?.tasks || (data.tasks || []).map((x,i)=>({...x,id:String(i),title:x.content}))).filter(x=>x.status!=='cancelled');
  if (!tasks.some(x=>x.id===s.task)) s.task=null;
  const nodes = visibleNodes(feed,goal?.id,s.task);
  const accent=t.ansi4, muted=t.muted;
  const label = (text,color=t.foreground)=>div().text_color(color).child(text);
  const row = ()=>h_flex().gap(6).items_center().flex_none();
  const click = (el,id,fn)=>el.id('timeline-'+id).cursor_pointer().rounded(4)
    .hover(st=>st.bg(t.hover)).on_mouse_down('left',(_,cx)=>cx.stop_propagation())
    .on_click((_,cx)=>{cx.stop_propagation();fn(cx);cx.notify();});
  const button=(id,name,fn)=>click(label(name,accent).px(4).py(4).text_size(12),id,fn);
  const glyph=(name,color)=>svg('mods/jcode-panel/'+name+'.svg').size(14).flex_none().text_color(color);
  const status = st => {
    const [name,color] = ({completed:['done',t.done],in_progress:['active',accent],waiting:['wait',t.ansi3],blocked:['wait',t.ansi3],needs_user:['warn',t.ansi3],needs_review:['warn',t.ansi3],failed:['fail',t.ansi1],pending:['pending',muted]})[st] || ['event',muted];
    return glyph(name,color);
  };
  const root=v_flex().flex_1().min_h(0).gap(6).py(6);
  const scroll=handle=>v_flex().flex_1().min_h(0).gap(5).overflow_y_scrollbar().mode('hover').track_scroll(handle);
  const openNode=(id,cx)=>{
    s.node=id;s.detail=ScrollHandle.new();
    s.drafts ||= new Map();
    if(!s.drafts.has(id))s.drafts.set(id,InputState.new({placeholder:'追问或补充要求'}));
    submit(id,'open','',cx);
  };
  const choose=id=>{s.goal=s.activeGoal=id;s.task=s.node=null;s.events=ScrollHandle.new();s.limit=30;};
  const submit=(node,action,text,cx)=>{
    const id=panel.id;
    if(checking() || id!==current()?.address || !session || s.busy || (action==='ask'&&!text.trim()))return;
    s.busy=true;s.notice='';
    cx.spawn(async cx=>{
      try {
        await writeTextFile(home()+'/.jcode/herdr-panels/'+id+'.timeline-action.json',JSON.stringify({session,node,action,text}),null);
        if(node===s.node) s.notice=action==='quote'?'已请求追加到主输入栏':action==='ask'?'正在请求讨论':'';
      }catch{ s.notice='请求未写入，请稍后重试'; }
      finally{s.busy=false;cx.notify();}
    });
  };
  const selected=nodes.find(n=>n.id===s.node);
  if (selected) {
    const n=selected;
    const draft=s.drafts.get(n.id);
    const send=(action,cx)=>submit(n.id,action,draft.value(),cx);
    root.child(row().child(button('back','‹ 时间线',()=>{s.node=null;s.notice='';})).child(label(time(n.at),muted)));
    const detail=scroll(s.detail).child(label(n.title).font_semibold()).child(label(n.detail||names[n.status]||'',muted));
    if(feed.thread?.id===n.id){for(const c of feed.thread.comments)detail.child(label(c.role==='user'?'你':'助手',accent)).child(label(c.text));}
    root.child(detail).child(Input.new(draft));
    const thread=feed.thread?.id===n.id?feed.thread:null;
    const message=thread?.error || (thread?.busy?'正在回答…':s.notice==='正在请求讨论'&&thread?.comments?.length?'':s.notice);
    if(message)root.child(label(message,muted).text_size(11));
    return root.child(row().child(button('ask','追问',cx=>send('ask',cx))).child(button('quote','引用到输入栏',cx=>send('quote',cx))));
  }
  if(s.reports){
    const bar=row().child(button('return','‹ 返回',()=>s.reports=false));
    for(const m of [15,60,240])bar.child(button('period'+m,(m===15?'15 分钟':m/60+' 小时')+((s.minutes||15)===m?' ·':''),()=>s.minutes=m));
    const list=scroll(s.reportScroll);
    const rows=(feed.reports||[]).filter(r=>r.minutes===(s.minutes||15)).reverse();
    if(!rows.length)list.child(label('当前时段暂无报告',muted));
    for(const r of rows)list.child(label(time(r.start)+' – '+time(r.end),accent)).child(label(r.text));
    return root.child(bar).child(list);
  }
  root.child(row().child(label(goal?.title||data.title||'当前目标').font_semibold().flex_1().min_w(0).truncate())
    .child(button('reports','报告 ›',()=>{s.reports=true;s.reportScroll=ScrollHandle.new();})));
  if(s.brief){
    const {count,important}=s.brief;
    const brief=v_flex().px(5).py(3).child(label((important.length?'离开期间 · ':'')+'新增 '+count+' 条',accent).text_size(12));
    for(const n of important)brief.child(label(n.title).truncate());
    root.child(click(brief,'catch-up',()=>s.brief=null));
  }
  const currentTask=tasks.find(x=>x.status==='needs_user')||tasks.find(x=>x.status==='in_progress')||tasks[0];
  const shown=s.folded?[currentTask].filter(Boolean):tasks;
  const target=nodes.find(n=>shown.some(t=>n.task_ids.includes(t.id)));
  const origin=shown.findIndex(t=>target?.task_ids.includes(t.id));
  const rail=(start,end)=>{
    const bar=div().relative().w(9).flex_none().h_full();
    if(!start&&!end)return bar;
    const stem=div().absolute().left(2).w(1).bg(accent);
    if(start==='top')stem.top(0);else stem.top(start);
    stem.bottom(end==='bottom'?0:end);
    bar.child(stem);
    if(start!=='top'||end!=='bottom')bar.child(div().absolute().left(2).top(start==='top'?end:start).h(1).w(7).bg(accent));
    return bar;
  };
  if(tasks.length){
    root.child(click(row().child(label((s.folded?'› ':'⌄ ')+'Todo',muted).flex_1()).child(label(tasks.filter(x=>x.status==='completed').length+' / '+tasks.length,muted)),'fold',()=>s.folded=!s.folded));
    const box=v_flex().flex_none().h(Math.min(6,s.folded?1:tasks.length)*28).overflow_y_scrollbar().mode('hover').track_scroll(s.tasks);
    for(const [i,task] of shown.entries()){
      const on=s.task===task.id;
      box.child(click(row().h(28).when(on,el=>el.bg(t.hover)).child(i<origin||origin<0?rail():rail(i===origin?14:'top','bottom')).child(status(task.status))
        .child(label(task.title,on?accent:t.foreground).flex_1().min_w(0).truncate()).child(label(names[task.status]||'',muted).text_size(11)),
        'task'+task.id,()=>{s.task=on?null:task.id;s.events=ScrollHandle.new();s.limit=30;}));
    }
    root.child(box);
  }
  const header=row().h(28).child(target?rail('top','bottom'):rail()).child(label('时间线',muted).flex_1());
  if(s.task)header.child(button('clear','清除筛选',()=>s.task=null));
  root.gap(0).child(header);
  const list=scroll(s.events).gap(0);
  let linking=!!target;
  if(!nodes.length)list.child(label('暂无进展',muted));
  for(const n of nodes.slice(0,s.limit||30)){
    const copy=v_flex().min_w(0).flex_1().child(label(n.title).truncate());
    const detail=[names[n.status],n.detail].filter(Boolean).join(' · ');
    const related=n.task_ids.map(id=>tasks.find(t=>t.id===id)?.title).filter(title=>title&&title!==n.title).join(' · ');
    if(related&&!s.task)copy.child(label(related,muted).text_size(11).truncate());
    if(detail)copy.child(label(detail,muted).text_size(12).truncate());
    const h=30+(detail?18:0)+(related&&!s.task?16:0);
    const track=linking?rail('top',n===target?h/2:'bottom'):rail();
    if(n===target)linking=false;
    list.child(click(row().h(h).child(track).child(status(n.status)).child(copy).child(label(time(n.at),muted).text_size(11)),n.id,cx=>openNode(n.id,cx)));
  }
  if(nodes.length>(s.limit||30))list.child(button('more','更早的进展',()=>s.limit=(s.limit||30)+30));
  for(const o of [...feed.objectives].reverse())if(o.id!==goal?.id)list.child(button('goal'+o.id,'› '+o.title+' · '+(names[o.status]||''),()=>choose(o.id)));
  return root.child(list);
}
