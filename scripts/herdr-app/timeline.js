import { div, svg } from 'gpui-kit';
import { h_flex, v_flex, Input, InputState, ScrollHandle } from 'gpui-base';
import { checking, settings, home, writeTextFile } from 'herdr';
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
export function prepareTimeline(s,feed,cx){
  // Reopen on the current objective, preserving explicit detail and report navigation.
  if(feed && s.goal && (s.goal===feed.current || !feed.objectives.some(o=>o.id===s.goal) || (s.away&&!s.node&&!s.reports)))s.goal=null;
  const id=s.goal||feed?.current;
  if(feed && s.events && s.activeGoal===id && !s.goal && s.frozen==null && s.events.offset().y>1){
    s.frozen=s.lastRevision;
  }
  if(s.activeGoal!==id)s.frozen=null;
  // Only new events fade in. Refreshes and history navigation stay still.
  if(cx && !s.reduce && !s.away && !s.node && !s.reports && !s.goal && s.frozen==null &&
      s.activeGoal===id && feed?.revision>s.lastRevision){
    const arrivals=new Set();
    for(let i=feed.nodes.length-1;i>=0 && feed.nodes[i].seq>s.lastRevision;i--){
      if(feed.nodes[i].objective_id===id)arrivals.add(feed.nodes[i].id);
    }
    if(arrivals.size){
      s.arrivals=arrivals;
      cx.timer.after(32,cx=>{if(s.arrivals===arrivals){s.arrivals=null;cx.notify();}});
    }
  }
  if(feed)s.lastRevision=feed.revision;
  if(!s.events||s.activeGoal!==id){
    s.activeGoal=id;s.task=null;s.filter=0;s.limit=30;
    if(!s.reports)s.node=null;
    s.tasks=ScrollHandle.new();s.events=ScrollHandle.new();
  }
}
export function catchUp(s,feed){
  if(s.away && s.seen!=null && feed.revision>s.seen){
    const updates=feed.nodes.filter(n=>n.seq>s.seen);
    const important=updates.filter(n=>['verification','decision','result'].includes(n.kind)||['blocked','needs_user','needs_review','failed'].includes(n.status)).slice(-2).reverse();
    if(updates.length)s.brief={count:updates.length,important};
  }
  s.away=false;s.seen=feed.revision;
}
export function timeline(panel, data, t, cx,close) {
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
  const tint=(color,alpha)=>color?.startsWith('#')?color.slice(0,7)+alpha:t.hover;
  const selectedBg=tint(accent,'28');
  const divider=()=>div().flex_none().h(1).bg(t.border);
  const detailOf=n=>n.kind==='delegation'?(n.detail||'').replace(/^session_([^_]+)_.+$/,'$1'):n.detail;
  const attention=n=>['failed','needs_user','blocked','needs_review'].includes(n.status);
  const outcome=(copy,n)=>{
    if(n.metric){
      const pair=n.metric.split(/\s*→\s*/);
      if(pair.length===2)copy.child(row().gap(10).child(label(pair[0],muted).text_size(17)).child(label('→',muted)).child(label(pair[1],t.done).text_size(17).font_semibold()));
      else copy.child(label(n.metric,accent).text_size(16).font_semibold());
    }
    if(detailOf(n))copy.child(label(detailOf(n),muted).text_size(12));
    if(n.verification)copy.child(label(n.verification,accent).text_size(12));
    if(n.evidence)copy.child(label('依据 · '+n.evidence,muted).text_size(11));
    return copy;
  };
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
  motion(root.id('timeline-page').relative().left(entering?2:0),'left',entering?160:120);
  const scroll=handle=>v_flex().flex_1().min_h(0).gap(5).overflow_y_scrollbar().mode('hover').track_scroll(handle);
  const insert=(el,n)=>motion(el.id('arrival-'+n.id).opacity(!s.reduce&&s.arrivals?.has(n.id) ? .36 : 1),'opacity',180);
  const openNode=(id,cx)=>{
    s.node=id;s.detail=ScrollHandle.new();
    s.drafts ||= new Map();
    if(!s.drafts.has(id))s.drafts.set(id,InputState.new({placeholder:'追问或补充要求'}));
    submit(id,'open','',cx);
  };
  const resetHistory=()=>{s.events=ScrollHandle.new();s.frozen=null;s.limit=30;};
  const choose=id=>{s.goal=id===feed.current?null:id;s.activeGoal=id;s.task=s.node=null;s.tasks=ScrollHandle.new();s.filter=0;resetHistory();};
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
    const detail=outcome(scroll(s.detail).gap(10).child(label(n.title).text_size(16).font_semibold()),n);
    if(n.status)detail.child(label(names[n.status]||'',attention(n)?t.ansi3:muted));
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
    const icon=feed.label?.split(' ')[0];
    const identity=icon&&icon!==feed.label?icon+'  ':'';
    const nav=(name,action)=>row().h(38).child(button('return','‹',action).text_size(20)).child(label(name).flex_1().font_semibold());
    if(s.settings){
      return root.child(nav('报告设置',()=>s.settings=false)).child(divider()).gap(14)
        .child(label('自动报告 · 已开启',t.done)).child(label('15 分钟、1 小时、4 小时'))
        .child(label('无新进展时跳过该时段',muted)).child(label('模型 · '+(feed.reportModel||'本地摘要')))
        .child(label('用 /timeline model 设置模型',muted))
        .child(button('reduce','减少动态效果 · '+(s.reduce?'开':'关'),()=>s.reduce=!s.reduce));
    }
    const report=reports.find(r=>r.id && r.id===s.report);
    if(s.report&&!report)return root.child(nav('报告已移出历史',()=>{s.report=null;s.stack=[];}));
    if(report){
      const back=()=>{const prev=s.stack.pop();s.report=prev?.id;s.reader=prev?.scroll;s.raw=false;};
      root.child(nav(identity+'报告详情',back).child(label(time(report.start)+' – '+time(report.end),accent).text_size(12))).child(divider());
      const body=scroll(s.reader).gap(12).pt(10);
      if(report.progress?.length){
        body.child(label(report.progress[0]).text_size(16).font_semibold());
        for(const [name,items] of [['进展',report.progress.slice(1)],['覆盖范围',report.uncertainties],['需要你',report.userActions],['下一步',report.next]]){
          if(!items?.length)continue;
          if(name==='覆盖范围')body.child(divider());
          if(name!=='进展')body.child(label(name,name==='下一步'?accent:t.ansi3).text_size(12));
          for(const item of items)body.child(label(item));
        }
      }else body.child(label(report.text));
      const ids=new Set(report.nodeIds||[]);
      const count=ids.size+(report.childReportIds?.length||0);
      if(count)body.child(divider()).child(label('来源  ·  '+count+' 条',muted).text_size(12));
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
      return root.child(body).child(divider())
        .child(row().py(8).child(label('模型  '+(report.model||'本地摘要'),muted).flex_1().min_w(0).truncate().text_size(11)).child(label(day(report.start),muted).text_size(11)))
        .child(divider()).child(row().child(label('已保存',muted).flex_1().text_size(11)).child(button('detail-back',s.stack.length?'‹ 上级报告':'‹ 返回列表',back)));
    }
    const leave=()=>s.reports=false;
    root.child(nav(identity+'定时报告',leave).child(click(row().child(glyph('settings',accent)).child(label('设置',accent).text_size(12)),'settings',()=>s.settings=true))).child(divider());
    const width=s.measuredWidth||Math.max(1,(panel.timelineWidth||300)-30);
    root.on_size_change((size,cx)=>{
      const measured=size.width/(settings().zoom||1);
      if(measured>0&&measured!==s.measuredWidth){s.measuredWidth=measured;cx.notify();}
    });
    const bar=row().gap(0).py(10).relative();
    bar.child(motion(div().id('period-indicator').absolute().left([15,60,240].indexOf(minutes)*width/3).top(10).w(width/3).h(32).rounded(4).bg(selectedBg),'left',210));
    const switchPeriod=m=>{
      s.anchor=anchor;s.minutes=m;s.reportScroll=ScrollHandle.new();
      const i=reports.filter(r=>r.minutes===m).reverse().findIndex(r=>r.start<=anchor&&anchor<r.end);
      if(i>0)s.reportScroll.scroll_to_item(i);
    };
    for(const m of [15,60,240])bar.child(button('period'+m,m===15?'15 分钟':m/60+' 小时',()=>switchPeriod(m)).flex_1().h(32).py(6).text_center().text_color(minutes===m?accent:muted));
    const rows=reports.filter(r=>r.minutes===minutes).reverse();
    const anchor=s.anchor??(rows.length?mid(rows[0]):null);
    const active=rows.find(r=>r.start<=anchor&&anchor<r.end);
    root.child(bar);
    if(anchor!=null)root.child(row().h(26).child(label('阅读时刻  '+time(anchor),accent).text_size(12).flex_1()).child(label(day(anchor)===day(Date.now()/1000)?'今天':day(anchor),muted).text_size(12)));
    if(active){
      const axis=div().relative().h(20).flex_none();
      const span=width-2;
      for(let i=0;i<=15;i++)axis.child(div().absolute().left(i*span/15).bottom(0).h(i%5?5:10).w(1).bg(muted));
      axis.child(motion(div().id('report-pointer').absolute().left(span*(anchor-active.start)/Math.max(1,active.end-active.start)).w(2).h(19).bg(accent),'left',210));
      root.child(axis).child(row().pb(12).child(label(time(active.start),muted).flex_1().text_size(11)).child(label(time(active.end),muted).text_size(11)));
    }else if(rows.length)root.child(label('此时刻无报告，请选择其他区间',muted));
    root.child(divider());
    const list=scroll(s.reportScroll).gap(0);
    if(!rows.length)list.child(label('当前粒度暂无报告',muted));
    if(anchor!=null&&!active){
      const fallback=reports.find(r=>r.start<=anchor&&anchor<r.end);
      if(fallback)list.child(button('fallback','查看 '+time(anchor)+' 所在的 '+(fallback.minutes===15?'15 分钟':fallback.minutes/60+' 小时')+' 报告 ›',()=>switchPeriod(fallback.minutes)));
      list.child(label('切换区间只读取已保存的报告。',muted).text_size(11).py(10));
    }
    for(const r of rows){
      const count=(r.nodeIds?.length||0)+(r.childReportIds?.length||0);
      const activeRow=r===active;
      const stamp=day(r.start)===day(anchor)&&day(r.end)===day(anchor)?time(r.start)+' – '+time(r.end):interval(r);
      const title=row().child(label(stamp,activeRow?accent:t.foreground).text_size(13).font_semibold().flex_1().min_w(0).truncate());
      if(r.userActions?.length)title.child(label('需要你',t.ansi3).text_size(11));
      title.child(label(count?count+' 条来源 ›':'原文 ›',activeRow?accent:muted).text_size(11));
      const card=v_flex().flex_none().gap(10).px(9).py(15).relative().child(title).child(label(preview(r)).text_size(12).truncate())
        .when(activeRow,e=>e.bg(selectedBg).child(div().absolute().left(0).top(0).bottom(0).w(3).bg(accent)));
      list.child(v_flex().flex_none().py(9).child(click(card,'report-'+r.id,()=>{if(r!==active||s.anchor==null)s.anchor=mid(r);s.report=r.id;s.stack=[];s.reader=ScrollHandle.new();s.raw=false;})).child(divider()));
    }
    const footer=row().child(label('阅读时刻固定',muted).text_size(11).flex_1());
    if(active!==rows[0]&&rows.length)footer.child(button('latest','最新',()=>{s.anchor=mid(rows[0]);s.reportScroll=ScrollHandle.new();}));
    return root.child(list).child(divider()).child(row().pt(12).child(label('自动报告',muted).flex_1().text_size(12)).child(label('已开启',t.done).text_size(12)))
      .child(label('没有新进展时跳过该时段。',muted).text_size(11).py(10)).child(divider()).child(footer.child(button('return-live','返回时间线',leave)));
  }
  const historical=!!s.goal&&s.goal!==feed.current;
  const head=row().h(34).child(label(feed.label||'Timeline').font_semibold().flex_1().min_w(0).truncate());
  if(feed.label)head.child(label('Timeline',muted).text_size(12));
  head.child(click(row().px(5).h(27).child(glyph('report',accent)).child(label('报告',accent).text_size(12)),'reports',()=>{s.reports=true;s.reportScroll=ScrollHandle.new();s.report=null;s.anchor=null;s.settings=false;}));
  if(close)head.child(button('close','×',close));
  root.gap(0).child(head);
  if(historical)root.child(row().bg(selectedBg).child(label('正在查看历史目标',accent).text_size(12).flex_1()).child(button('now','返回当前',()=>choose(feed.current))));
  const state=goal?.status;
  root.child(row().py(12).child(label(goal?.title||data.title||'当前目标').text_size(17).font_semibold().flex_1().min_w(0))
    .child(label(state==='in_progress'?'进行中':names[state]||'',state==='completed'?t.done:accent).text_size(12))).child(divider());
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
  const origin=shown.findIndex(t=>s.task?t.id===s.task:hero?.task_ids.includes(t.id));
  const target=hero&&origin>=0;
  const completed=new Map();
  for(const n of nodes)if(['task','delegation'].includes(n.kind)&&n.status==='completed'){
    for(const id of n.task_ids)if(!completed.has(id))completed.set(id,time(n.at));
  }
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
    root.child(click(row().h(34).child(label((s.folded?'› ':'⌄ ')+'Todo',muted).flex_1()).child(label(tasks.filter(x=>x.status==='completed').length+' / '+tasks.length,muted)),'fold',()=>{s.folded=!s.folded;s.tasks=ScrollHandle.new();}));
    const box=motion(v_flex().id('timeline-tasks').flex_none().h(Math.min(6,s.folded?1:tasks.length)*25).overflow_y_scrollbar().mode('hover').track_scroll(s.tasks),'height',180);
    for(const [i,task] of shown.entries()){
      const on=s.task===task.id;
      const highlight=on||i===origin;
      const state=task.status==='completed'?completed.get(task.id)||'':names[task.status]||'';
      box.child(click(row().h(25).gap(5).relative()
        .child(motion(div().id('selection-'+task.id).absolute().inset_0().rounded(4).bg(selectedBg).opacity(highlight?1:0),'opacity',150))
        .child(i<origin||origin<0?rail(null,null,task.id):rail(i===origin?12:'top','bottom',task.id)).child(motion(div().id('task-state-'+task.id).opacity(task.status==='completed'?1:.84).child(status(task.status)),'opacity',240))
        .child(label(task.title,highlight?t.foreground:muted).flex_1().min_w(0).truncate().when(highlight,e=>e.font_semibold()))
        .child(label(state,highlight?accent:muted).text_size(11).pr(6)),
        'task'+task.id,()=>{s.task=on?null:task.id;resetHistory();}));
    }
    root.child(box);
  }
  if(hero){
    if(target)root.child(row().h(38).child(rail('top','bottom')));
    else root.child(div().flex_none().h(16));
    const tone=attention(hero)?t.ansi3:accent;
    const header=row().child(label(target?'时间线  /  '+shown[origin].title:'时间线  /  最新进展',tone).text_size(12).flex_1().min_w(0).truncate()).child(label(time(hero.at),muted).text_size(11));
    const copy=v_flex().min_w(0).flex_1().max_h(246).overflow_y_scroll().gap(10).py(15).px(10).child(header)
      .child(label(hero.title).font_semibold().text_size(17));
    insert(outcome(copy,hero),hero);
    const track=div().absolute().left(2).top(0).bottom(0).w(2).bg(tone);
    const pin=div().absolute().left(-2).top(19).size(10).rounded(5).bg(tone);
    const card=row().relative().bg(tint(tone,'18')).child(track).child(pin).child(div().w(9).flex_none()).child(copy);
    root.child(click(card,hero.id,cx=>openNode(hero.id,cx)));
  }
  const filters=['全部动态','结果','需关注'];
  const header=row().h(42).child(label('历史 · 最新在前',muted).flex_1().text_size(12));
  if(s.task)header.child(button('clear','清除筛选',()=>{s.task=null;resetHistory();}));
  root.child(header.child(button('filter',filters[s.filter||0]+' ⌄',()=>{s.filter=((s.filter||0)+1)%3;resetHistory();}))).child(divider());
  const echoesTodo=n=>!s.filter&&!s.task&&n.kind==='task'&&!n.detail&&shown.some(task=>
    n.task_ids.includes(task.id)&&n.status===task.status&&n.title===task.title);
  const history=nodes.filter(n=>n!==hero&&!echoesTodo(n)&&(!s.filter||(s.filter===1?['verification','result','decision'].includes(n.kind)||n.status==='completed':['failed','needs_user','blocked','needs_review'].includes(n.status))));
  const list=scroll(s.events).gap(0);
  if(!history.length)list.child(label(nodes.length?'暂无对应历史':'暂无进展',muted));
  let date=hero&&day(hero.at);
  for(const n of history.slice(0,s.limit||30)){
    if(day(n.at)!==date){date=day(n.at);list.child(label(date,muted).text_size(11).py(6));}
    const detail=[!n.detail||['task','delegation'].includes(n.kind)?names[n.status]:'',n.metric||detailOf(n)||n.verification].filter(x=>x&&x!==n.title).join(' · ');
    const copy=v_flex().min_w(0).flex_1().gap(5).py(12).child(label(n.title,attention(n)?t.ansi3:t.foreground).font_semibold().truncate());
    if(detail)copy.child(label(detail,muted).text_size(12).truncate());
    insert(copy,n);
    list.child(click(row().child(label(time(n.at),muted).text_size(11).w(50)).child(v_flex().flex_1().min_w(0).child(copy).child(divider())),n.id,cx=>openNode(n.id,cx)));
  }
  if(history.length>(s.limit||30))list.child(button('more','更早的进展',()=>s.limit=(s.limit||30)+30));
  for(const o of [...feed.objectives].reverse())if(o.id!==goal?.id)list.child(button('goal'+o.id,'› '+(o.id===feed.current?'当前目标':'历史目标')+' · '+o.title,()=>choose(o.id)).py(12));
  root.child(list);
  if(!historical&&(unseen||s.frozen!=null||s.task||s.filter))root.child(button('now',unseen?'新增 '+unseen+' 条 · 返回当前':'返回当前',()=>choose(feed.current)));
  return root;
}
