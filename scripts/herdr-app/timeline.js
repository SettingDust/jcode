import { div, svg } from 'gpui-kit';
import { h_flex, v_flex, Input, InputState, ScrollHandle } from 'gpui-base';
import { checking, home, writeTextFile } from 'herdr';
import { current } from './data.js';

const time = at => {
  const d = new Date(at * 1000);
  return [d.getHours(), d.getMinutes()].map(x=>String(x).padStart(2,'0')).join(':');
};
const day=at=>{const d=new Date(at*1000);return (d.getMonth()+1)+'月'+d.getDate()+'日';};
const mid=r=>Math.floor((r.start+r.end)/2);
const interval=r=>day(r.start)+' '+time(r.start)+' – '+(day(r.start)===day(r.end)?'':day(r.end)+' ')+time(r.end);
function preview(r){
  const [first,second]=r.text.trim().split(/(?<=[。！？\n])/).map(x=>x.trim()).filter(Boolean);
  const legacy=second&&/^目标[：是]/.test(first)?second:first;
  const chars=[...(r.progress?.[0]||legacy||'查看原文')];
  if(chars.length<=32)return chars.join('');
  const head=chars.slice(0,32).join('');
  const cut=Math.max(head.lastIndexOf('，'),head.lastIndexOf('；'));
  return (cut>=12?head.slice(0,cut):head)+'…';
}
const names = {completed:'已完成',failed:'失败',cancelled:'已取消',waiting:'等待',blocked:'依赖中',needs_user:'需要你',needs_review:'待确认',pending:'待开始',in_progress:'执行中'};
export function visibleNodes(feed, objective, task) {
  return feed.nodes.filter(n => n.objective_id === objective && (!task || n.task_ids.includes(task))).reverse();
}
export function prepareTimeline(s,feed){
  s.tasks ||= ScrollHandle.new();
  const id=s.goal||feed?.current;
  if(feed && s.events && s.activeGoal===id && !s.goal && s.frozen==null && s.events.offset().y>1){
    s.frozen=s.lastRevision;
  }
  if(s.activeGoal!==id)s.frozen=null;
  if(feed)s.lastRevision=feed.revision;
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
  const allNodes = visibleNodes(feed,goal?.id,s.task);
  const nodes=s.frozen==null?allNodes:allNodes.filter(n=>n.seq<=s.frozen);
  const unseen=allNodes.length-nodes.length;
  const accent=t.ansi4, muted=t.muted;
  const label = (text,color=t.foreground)=>div().text_color(color).child(text);
  const row = ()=>h_flex().gap(6).items_center().flex_none();
  const motion=(el,prop,duration)=>s.reduce?el:el.transition(prop,{duration,easing:'ease-out'});
  const click = (el,id,fn)=>el.id('timeline-'+id).cursor_pointer().rounded(4)
    .hover(st=>st.bg(t.hover))
    .on_hover((hot,cx)=>{if(hot)s.hot=id;else if(s.hot===id){s.hot=null;s.pressed=null;}cx.notify();})
    .on_mouse_down('left',(_,cx)=>{s.pressed=id;cx.stop_propagation();cx.notify();})
    .on_mouse_up('left',(_,cx)=>{s.pressed=null;cx.notify();})
    .opacity(s.pressed===id ? .72 : s.hot===id ? 1 : .94)
    .when(!s.reduce,e=>motion(e,'opacity',s.pressed===id?70:120))
    .on_click((_,cx)=>{cx.stop_propagation();fn(cx);cx.notify();});
  const button=(id,name,fn)=>click(label(name,accent).px(4).py(4).text_size(12),id,fn);
  const glyph=(name,color)=>svg('mods/jcode-panel/'+name+'.svg').size(14).flex_none().text_color(color);
  const status = st => {
    const [name,color] = ({completed:['done',t.done],in_progress:['active',accent],waiting:['wait',t.ansi3],blocked:['wait',t.ansi3],needs_user:['warn',t.ansi3],needs_review:['warn',t.ansi3],failed:['fail',t.ansi1],pending:['pending',muted]})[st] || ['event',muted];
    return glyph(name,color);
  };
  const root=v_flex().flex_1().min_h(0).gap(6).py(6);
  const entering=!!(s.node||s.report||s.settings);
  motion(root.id('timeline-page').relative().left(entering?0:-3),'left',entering?160:120);
  const scroll=handle=>v_flex().flex_1().min_h(0).gap(5).overflow_y_scrollbar().mode('hover').track_scroll(handle);
  const openNode=(id,cx)=>{
    s.node=id;s.detail=ScrollHandle.new();
    s.drafts ||= new Map();
    if(!s.drafts.has(id))s.drafts.set(id,InputState.new({placeholder:'追问或补充要求'}));
    submit(id,'open','',cx);
  };
  const resetHistory=()=>{s.events=ScrollHandle.new();s.frozen=null;s.limit=30;};
  const choose=id=>{s.goal=id===feed.current?null:id;s.activeGoal=id;s.task=s.node=null;s.filter=0;resetHistory();};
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
  const selected=(s.reports?feed.nodes:nodes).find(n=>n.id===s.node);
  if (selected) {
    const n=selected;
    const draft=s.drafts.get(n.id);
    const send=(action,cx)=>submit(n.id,action,draft.value(),cx);
    root.child(row().child(button('back',s.reports?'‹ 返回报告':'‹ 时间线',()=>{s.node=null;s.notice='';})).child(label(time(n.at),muted)));
    const detail=scroll(s.detail).child(label(n.title).font_semibold()).child(label(n.detail||names[n.status]||'',muted));
    if(feed.thread?.id===n.id){for(const c of feed.thread.comments)detail.child(label(c.role==='user'?'你':'助手',accent)).child(label(c.text));}
    root.child(detail).child(Input.new(draft));
    const thread=feed.thread?.id===n.id?feed.thread:null;
    const message=thread?.error || (thread?.busy?'正在回答…':s.notice==='正在请求讨论'&&thread?.comments?.length?'':s.notice);
    const notice=motion(div().id('timeline-notice').flex_none().overflow_hidden().h(message?22:0),'height',180);
    if(message)notice.child(label(message,muted).text_size(11).truncate());
    root.child(notice);
    return root.child(row().child(button('ask','追问',cx=>send('ask',cx))).child(button('quote','引用到输入栏',cx=>send('quote',cx))));
  }
  if(s.reports){
    const reports=feed.reports||[], minutes=s.minutes||15;
    const nav=(name,action)=>row().child(button('return','‹ 返回',action)).child(label(name).flex_1().font_semibold());
    if(s.settings){
      return root.child(nav('报告设置',()=>s.settings=false))
        .child(label('自动报告 · 已开启',t.done)).child(label('15 分钟、1 小时、4 小时'))
        .child(label('无新进展时跳过该时段',muted)).child(label('模型 · '+(feed.reportModel||'本地摘要')))
        .child(label('用 /timeline model 设置模型',muted))
        .child(button('reduce','减少动态效果 · '+(s.reduce?'开':'关'),()=>s.reduce=!s.reduce));
    }
    const report=reports.find(r=>r.id && r.id===s.report);
    if(s.report&&!report)return root.child(nav('报告已移出历史',()=>{s.report=null;s.stack=[];}));
    if(report){
      const back=()=>{const prev=s.stack.pop();s.report=prev?.id;s.reader=prev?.scroll;s.raw=false;};
      root.child(nav(interval(report),back));
      const body=scroll(s.reader).gap(10);
      if(report.progress?.length){
        body.child(label(report.progress[0]).font_semibold());
        for(const [name,items] of [['进展',report.progress.slice(1)],['仍待确认',report.uncertainties],['需要你',report.userActions],['下一步',report.next]]){
          if(!items?.length)continue;
          body.child(label(name,name==='需要你'?t.ansi3:accent).text_size(12));
          for(const item of items)body.child(label(item));
        }
      }else body.child(label(report.text));
      const ids=new Set(report.nodeIds||[]);
      if(ids.size||report.childReportIds?.length)body.child(label('来源',accent));
      for(const n of feed.nodes)if(ids.delete(n.id))body.child(button('source-'+n.id,time(n.at)+'  '+n.title,cx=>openNode(n.id,cx)));
      if(ids.size)body.child(label(ids.size+' 条节点已移出历史',muted));
      for(const id of report.childReportIds||[]){
        const child=reports.find(r=>r.id===id);
        if(!child){body.child(label('子报告已移出历史',muted));continue;}
        body.child(button('child-'+id,time(child.start)+'  '+preview(child),()=>{
          s.stack.push({id:report.id,scroll:s.reader});s.report=id;s.reader=ScrollHandle.new();s.raw=false;
        }));
      }
      body.child(button('raw',(s.raw?'⌄ ':'› ')+(report.progress?.length?'原文与模型':'报告信息'),()=>s.raw=!s.raw));
      if(s.raw){if(report.progress?.length)body.child(label(report.text));body.child(label(report.id+' · '+report.model,muted).text_size(11));}
      return root.child(body);
    }
    root.child(nav('定时报告',()=>s.reports=false).child(button('settings','⚙ 设置',()=>s.settings=true)));
    const bar=row().relative();
    bar.child(motion(div().id('period-indicator').absolute().left([15,60,240].indexOf(minutes)*82).bottom(0).w(70).h(2).bg(accent),'left',210));
    for(const m of [15,60,240])bar.child(button('period'+m,m===15?'15 分钟':m/60+' 小时',()=>{
      s.anchor=anchor;s.minutes=m;s.reportScroll=ScrollHandle.new();
      const i=reports.filter(r=>r.minutes===m).reverse().findIndex(r=>r.start<=anchor&&anchor<r.end);
      if(i>0)s.reportScroll.scroll_to_item(i);
    }).w(76).text_center().when(minutes===m,e=>e.bg(t.hover).font_semibold()));
    const rows=reports.filter(r=>r.minutes===minutes).reverse();
    const anchor=s.anchor??(rows.length?mid(rows[0]):null);
    const active=rows.find(r=>r.start<=anchor&&anchor<r.end);
    root.child(bar);
    if(anchor!=null)root.child(label('阅读时刻  '+day(anchor)+' '+time(anchor),accent).text_size(12));
    if(active){
      const axis=div().relative().h(16).flex_none();
      for(let i=0;i<=15;i++)axis.child(div().absolute().left(i*16).top(5).h(6).w(1).bg(muted));
      axis.child(motion(div().id('report-pointer').absolute().left(240*(anchor-active.start)/(active.end-active.start)).w(2).h(16).bg(accent),'left',210));
      root.child(axis).child(row().child(label(time(active.start),muted).flex_1()).child(label(time(active.end),muted)));
    }else if(rows.length)root.child(label('此时刻无报告，请选择其他区间',muted));
    const list=scroll(s.reportScroll);
    if(!rows.length)list.child(label('当前粒度暂无报告',muted));
    for(const r of rows){
      const count=(r.nodeIds?.length||0)+(r.childReportIds?.length||0);
      const title=row().child(label(interval(r),r===active?accent:t.foreground).text_size(12).flex_1());
      if(r.userActions?.length)title.child(label('需要你',t.ansi3).text_size(11));
      title.child(label(count?count+' 来源 ›':'详情 ›',muted).text_size(11));
      const card=v_flex().flex_none().gap(6).px(6).py(10).child(title).child(label(preview(r))).when(r===active,e=>e.bg(t.hover));
      list.child(click(card,'report-'+r.id,()=>{if(r!==active||s.anchor==null)s.anchor=mid(r);s.report=r.id;s.stack=[];s.reader=ScrollHandle.new();s.raw=false;}));
    }
    return root.child(list).child(row().child(label('自动报告 · 已开启',t.done).text_size(11).flex_1()).child(button('latest','最新',()=>{s.anchor=rows.length?mid(rows[0]):null;s.reportScroll=ScrollHandle.new();})));
  }
  root.child(row().child(label(goal?.title||data.title||'当前目标').font_semibold().flex_1().min_w(0).truncate())
    .child(label(goal?.status==='completed'&&tasks.some(t=>['pending','in_progress','waiting'].includes(t.status))?'已完成 · 仍有任务':names[goal?.status]||'',accent).text_size(11))
    .child(button('reports','报告 ›',()=>{s.reports=true;s.reportScroll=ScrollHandle.new();s.report=null;s.anchor=null;s.settings=false;})));
  const banner=motion(v_flex().id('timeline-brief').flex_none().overflow_hidden().h(s.brief?26+s.brief.important.length*21:0),'height',180);
  if(s.brief){
    const {count,important}=s.brief;
    const brief=v_flex().px(5).py(3).child(label((important.length?'离开期间 · ':'')+'新增 '+count+' 条',accent).text_size(12));
    for(const n of important)brief.child(label(n.title).truncate());
    banner.child(click(brief,'catch-up',()=>s.brief=null));
  }
  root.child(banner);
  const currentTask=tasks.find(x=>x.id===s.task)||tasks.find(x=>x.status==='needs_user')||tasks.find(x=>x.status==='in_progress')||tasks[0];
  const shown=s.folded?[currentTask].filter(Boolean):tasks;
  const hero=nodes.find(n=>['decision','verification','result','progress','discovery'].includes(n.kind))||nodes[0];
  const target=hero&&shown.some(t=>hero.task_ids.includes(t.id))?hero:null;
  const origin=shown.findIndex(t=>target?.task_ids.includes(t.id));
  const rail=(start,end,key)=>{
    const bar=div().relative().w(9).flex_none().h_full();
    if(key){
      motion(bar.id('rail-'+key).opacity(start?1:0),'opacity',150);
      if(!start){start='top';end='bottom';}
    }else if(!start&&!end)return bar;
    const stem=div().absolute().left(2).w(1).bg(accent);
    if(start==='top')stem.top(0);else stem.top(start);
    stem.bottom(end==='bottom'?0:end);
    bar.child(stem);
    if(start!=='top'||end!=='bottom')bar.child(div().absolute().left(2).top(start==='top'?end:start).h(1).w(7).bg(accent));
    return bar;
  };
  if(tasks.length){
    root.child(click(row().child(label((s.folded?'› ':'⌄ ')+'Todo',muted).flex_1()).child(label(tasks.filter(x=>x.status==='completed').length+' / '+tasks.length,muted)),'fold',()=>s.folded=!s.folded));
    const box=motion(v_flex().id('timeline-tasks').flex_none().h(Math.min(6,s.folded?1:tasks.length)*28).overflow_y_scrollbar().mode('hover').track_scroll(s.tasks),'height',180);
    for(const [i,task] of shown.entries()){
      const on=s.task===task.id;
      box.child(click(row().h(28).relative()
        .child(motion(div().id('selection-'+task.id).absolute().inset_0().rounded(4).bg(t.hover).opacity(on||i===origin?1:0),'opacity',150))
        .child(i<origin||origin<0?rail(null,null,task.id):rail(i===origin?14:'top','bottom',task.id)).child(motion(div().id('task-state-'+task.id).opacity(task.status==='completed'?1:.84).child(status(task.status)),'opacity',240))
        .child(label(task.title,on?accent:t.foreground).flex_1().min_w(0).truncate()).child(label(names[task.status]||'',muted).text_size(11)),
        'task'+task.id,()=>{s.task=on?null:task.id;resetHistory();}));
    }
    root.child(box);
  }
  const header=row().h(28).child(target?rail('top','bottom'):rail()).child(label(s.task?'时间线 · 已筛选':'时间线',muted).flex_1());
  if(s.task)header.child(button('clear','清除筛选',()=>{s.task=null;resetHistory();}));
  root.gap(0).child(header);
  if(hero){
    const copy=v_flex().min_w(0).flex_1().gap(5).py(9).px(6)
      .child(row().child(label(hero.kind==='task'?names[hero.status]||'任务进展':'最新进展',accent).flex_1()).child(label(time(hero.at),muted).text_size(11)))
      .child(label(hero.title).font_semibold().truncate());
    if(hero.detail)copy.child(label(hero.detail,muted).text_size(12).truncate());
    root.child(click(row().bg(t.hover).child(target?rail('top',12):rail()).child(copy),hero.id,cx=>openNode(hero.id,cx)));
  }
  const filters=['全部','结果','需关注'];
  root.child(row().child(label('历史 · 最新在前',muted).flex_1().text_size(12)).child(button('filter',filters[s.filter||0]+' ⌄',()=>{s.filter=((s.filter||0)+1)%3;resetHistory();})));
  const history=nodes.filter(n=>n!==hero&&(!s.filter||(s.filter===1?['verification','result','decision'].includes(n.kind)||n.status==='completed':['failed','needs_user','blocked','needs_review'].includes(n.status))));
  const list=scroll(s.events).gap(0);
  if(!history.length)list.child(label(nodes.length?'暂无对应历史':'暂无进展',muted));
  for(const n of history.slice(0,s.limit||30)){
    const copy=v_flex().min_w(0).flex_1().child(label(n.title).truncate());
    const detail=[names[n.status],n.detail].filter(Boolean).join(' · ');
    const related=n.task_ids.map(id=>tasks.find(t=>t.id===id)?.title).filter(title=>title&&title!==n.title).join(' · ');
    if(related&&!s.task)copy.child(label(related,muted).text_size(11).truncate());
    if(detail)copy.child(label(detail,muted).text_size(12).truncate());
    const h=30+(detail?18:0)+(related&&!s.task?16:0);
    const track=rail();
    list.child(click(row().h(h).child(track).child(status(n.status)).child(copy).child(label(time(n.at),muted).text_size(11)),n.id,cx=>openNode(n.id,cx)));
  }
  if(history.length>(s.limit||30))list.child(button('more','更早的进展',()=>s.limit=(s.limit||30)+30));
  for(const o of [...feed.objectives].reverse())if(o.id!==goal?.id)list.child(button('goal'+o.id,'› '+o.title+' · '+(names[o.status]||''),()=>choose(o.id)));
  return root.child(list).child(row().child(label(s.goal&&s.goal!==feed.current?'历史目标':'● 实时',muted).flex_1().text_size(11))
    .child(button('now',unseen?'新增 '+unseen+' 条 · 返回当前':'返回当前',()=>choose(feed.current))));
}
