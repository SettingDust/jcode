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
  const [first,second]=(r.text||'').trim().split(/(?<=[。！？\n])/).map(x=>x.trim()).filter(Boolean);
  const legacy=second&&/^目标[：是]/.test(first)?second:first;
  const chars=[...(r.progress?.[0]||legacy||'查看原文')];
  if(chars.length<=48)return chars.join('');
  const head=chars.slice(0,48).join('');
  const cut=Math.max(head.lastIndexOf('，'),head.lastIndexOf('；'));
  return (cut>=12?head.slice(0,cut):head)+'…';
}
const conclusion=r=>r.progress?.[0]||r.text?.trim().split('\n')[0];
function summaryBody(r){
  const groups=[['进展',r.progress],['仍待确认',r.uncertainties],['需要你',r.userActions],['下一步',r.next]].filter(([,a])=>a?.length);
  const items=new Set(groups.flatMap(([,values])=>values.map(x=>x.trim())));
  const raw=r.progress?.length&&r.text?.split('\n').some(line=>{
    const value=line.trim().replace(/^(进展|仍待确认|需要你|下一步) · /,'');
    return value&&!items.has(value);
  });
  const seen=new Set();
  const extra=groups.map(([name,values])=>{
    const lines=[];
    for(const item of values){
      const fresh=item.split(/(?<=[。！？\n])/).filter(sentence=>{
        const key=sentence.trim().replace(/[。.!！]+$/,'');
        if(!key||seen.has(key))return false;
        seen.add(key);return true;
      }).join('').trim();
      if(fresh&&item!==r.progress?.[0])lines.push(fresh);
    }
    return [name==='仍待确认'?'待确认':name,lines];
  });
  return {extra,raw};
}
const names = {completed:'已完成',failed:'失败',cancelled:'已取消',waiting:'等待',blocked:'依赖中',needs_user:'需要你',needs_review:'待确认',pending:'待开始',in_progress:'执行中'};
const pad=n=>String(n).padStart(2,'0');
const waitingForUser=t=>['needs_user','needs_review'].includes(t.status);
const isRunning=t=>t.status==='in_progress';
const isDone=t=>t.status==='completed';
const relevant=n=>!['task','delegation'].includes(n.kind);
function deliverySnapshot(feed,goal){
  const events=feed.nodes.filter(n=>n.objective_id===goal.id);
  const result=goal.status==='completed'&&events.findLast(n=>n.kind==='result');
  let tasks=goal.tasks;
  // Some older goals closed with a verification in the same batch as the last
  // task completion. Keep the unstarted tail of a later plan out of that view.
  if(!result&&goal.status==='completed'){
    const check=events.findLast(relevant);
    if(check?.kind==='verification'&&events.some(n=>!relevant(n)&&isDone(n)&&n.at===check.at)){
      const first=tasks.findIndex(t=>!isDone(t));
      const tail=tasks.slice(first),ids=new Set(tail.map(t=>t.id));
      const updates=events.filter(n=>n.task_ids.some(id=>ids.has(id)));
      if(first>0&&tail.every(t=>['pending','in_progress'].includes(t.status))&&
        updates.length&&updates.every(n=>!relevant(n)&&n.at>check.at&&n.seq>check.seq)&&
        tasks.slice(0,first).every(t=>events.some(n=>isDone(n)&&n.task_ids.includes(t.id)&&n.seq<=check.seq)))tasks=tasks.slice(0,first);
    }
  }
  if(result){
    const late=new Set(),known=new Set();
    for(const n of events){
      const group=n.seq>result.seq&&!relevant(n)?late:known;
      for(const id of n.task_ids)group.add(id);
    }
    tasks=tasks.filter(t=>known.has(t.id)||!late.has(t.id));
  }
  return {tasks,events};
}

// Older snapshots replayed a closed plan in a single batch when logging a new goal.
// Keep the batch in raw events. Any genuine transition or task reference wins.
function visibleTasks(feed,goal){
  const {tasks,events}=deliverySnapshot(feed,goal);
  if(!tasks.length||!tasks.every(isDone))return tasks;
  const prior=feed.objectives.slice(0,feed.objectives.indexOf(goal)).findLast(o=>o.tasks?.length);
  if(!prior||!['completed','cancelled'].includes(prior.status))return tasks;
  const before=deliverySnapshot(feed,prior).tasks;
  // A cumulative plan may extend a closed snapshot or finish pending work.
  // Only drop the unchanged completed prefix when its entire replay is proven.
  if(before.length>tasks.length||!before.every((t,i)=>t.id&&t.id===tasks[i].id))return tasks;
  let count=0;
  for(const t of before){
    const item=tasks[count];
    if(!isDone(t)||t.title!==item.title||t.owner!==item.owner||t.phase!==item.phase||t.reason!==item.reason)break;
    count++;
  }
  if(!count||count===1&&tasks.length>1)return tasks;
  const ids=new Set(tasks.slice(0,count).map(t=>t.id));
  if(ids.size!==count||tasks.slice(count).some(t=>ids.has(t.id)))return tasks;
  const refs=new Set(),batch=[];
  for(const n of events){
    if(!n.task_ids.some(id=>ids.has(id)))continue;
    if(relevant(n))for(const id of n.task_ids)refs.add(id);
    else batch.push(n);
  }
  const copy=batch.length===count&&batch.every((n,i)=>{
    const t=tasks[i];
    const automatic=t.owner?n.kind==='delegation'&&n.source===`worker:${t.id}:${t.owner}`:
      n.kind==='task'&&!n.source&&(n.detail||'')===(t.reason||'');
    return automatic&&isDone(n)&&n.at===batch[0].at&&n.task_ids.length===1&&n.task_ids[0]===t.id&&n.title===t.title;
  });
  return copy?tasks.filter((t,i)=>i>=count||refs.has(t.id)):tasks;
}
export function visibleNodes(feed, objective, task) {
  return feed.nodes.filter(n => n.objective_id === objective && (!task || n.task_ids.includes(task))).reverse();
}
// Keep user choices separate from the defaults of a particular view.
function activateGoal(s,id){
  s.views ||= new Map();
  if(s.activeGoal!=null){
    const {folded,task,allTasks}=s;
    s.views.set(s.activeGoal,{folded,task,allTasks});
  }
  Object.assign(s,{folded:false,task:null,allTasks:false},s.views.get(id));
  s.activeGoal=id;s.limit=30;s.goalsOpen=false;s.frozen=null;s.parents=[];s.periodOpen=false;
  s.node=s.hovered=s.selected=s.expanded=s.quoteDraft=s.inlineReport=s.returnTo=null;
  s.tasks=ScrollHandle.new();s.events=ScrollHandle.new();
}
function planTasks(feed,goal){
  return (feed.projection?goal.tasks:visibleTasks(feed,goal)).filter(t=>t.status!=='cancelled');
}
export function prepareTimeline(s,feed,cx){
  // Reopen on the current objective, preserving explicit detail and report navigation.
  if(feed && s.goal && (s.goal===feed.current || !feed.objectives.some(o=>o.id===s.goal) || (s.away&&!s.node)))s.goal=null;
  if(feed && s.readingFeed && s.events && !s.goal && s.frozen==null && Math.abs(s.events.offset().y)>1){
    s.frozen=s.lastRevision;
  }
  const id=s.goal||(s.frozen!=null?s.readingFeed?.current:feed?.current);
  if(s.activeGoal!==id)s.frozen=null;
  // Only new events fade in. Refreshes and history navigation stay still.
  if(cx && !s.reduce && !s.away && !s.node && !s.goal && s.frozen==null &&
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
  if(!s.events||s.activeGoal!==id)activateGoal(s,id);
  if(feed&&s.frozen==null)s.readingFeed={...feed,nodes:feed.nodes.slice(),reports:feed.reports?.slice(),sources:feed.sources&&{...feed.sources},projection:feed.projection?.slice()};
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
  const live = data.timeline || {objectives:[], nodes:[]};
  const s = panel.selection;
  const session = data.context?.session;
  catchUp(s,live);
  const feed=s.frozen!=null&&s.readingFeed?{...s.readingFeed,thread:live.thread}:live;
  const goal = feed.objectives.find(o=>o.id===(s.goal || feed.current));
  const tasks=goal?.tasks?planTasks(feed,goal):(data.tasks||[]).filter(t=>t.status!=='cancelled').map((x,i)=>({...x,id:String(i),title:x.content}));
  if (!tasks.some(x=>x.id===s.task)) s.task=null;
  const nodes=visibleNodes(feed,goal?.id,s.task);
  const mixed=!s.goal&&!s.task;
  const projected=Array.isArray(feed.projection);
  const levels=['overview','standard','detail'];
  const level=s.level??'standard';
  const local=n=>n.objective_id===goal?.id;
  const others=mixed&&!projected?feed.nodes.filter(n=>!local(n)&&(relevant(n)||n.kind==='delegation')).reverse():[];
  const historical=!!s.goal&&s.goal!==feed.current;
  const state=goal?.status;
  const chosen=tasks.find(x=>x.id===s.task);
  const accent=t.ansi4, muted=t.muted;
  const label = (text,color=t.foreground)=>div().text_color(color).child(text);
  const row = ()=>h_flex().gap(6).items_center().flex_none();
  const tint=(color,alpha)=>color?.startsWith('#')?color.slice(0,7)+alpha:t.hover;
  const selectedBg=tint(accent,'26');
  const divider=()=>div().flex_none().h(1).bg(t.border);
  const detailOf=n=>n.kind==='delegation'?(n.detail||'').replace(/^session_([^_]+)_.+$/,'$1'):n.detail;
  const attention=n=>['failed','needs_user','blocked','needs_review'].includes(n.status);
  const motion=(el,prop,duration)=>s.reduce?el:el.transition(prop,{duration,easing:'ease-out'});
  const click = (el,id,fn)=>el.id('timeline-'+id).cursor_pointer().rounded(4)
    .hover(st=>st.bg(t.hover))
    .on_hover((hot,cx)=>{if(hot)s.hot=id;else if(s.hot===id){s.hot=null;s.pressed=null;}cx.notify();})
    .on_mouse_down('left',(_,cx)=>{s.pressed=id;cx.stop_propagation();cx.notify();})
    .on_mouse_up('left',(_,cx)=>{s.pressed=null;cx.notify();})
    .opacity(s.pressed===id ? .72 : 1)
    .when(!s.reduce,e=>motion(e,'opacity',s.pressed===id?70:120))
    .on_click((_,cx)=>{cx.stop_propagation();fn(cx);cx.notify();});
  const button=(id,name,fn)=>click(label(name,accent).px(4).py(4).text_size(12),id,fn);
  const root=v_flex().flex_1().min_h(0).gap(0).mx(7);
  const entering=!!s.node;
  motion(root.id('timeline-page').relative().left(entering?2:0),'left',entering?160:120);
  const scroll=handle=>v_flex().flex_1().min_h(0).gap(5).overflow_y_scrollbar().mode('hover').track_scroll(handle);
  const insert=(el,n)=>motion(el.id('arrival-'+n.id).opacity(!s.reduce&&s.arrivals?.has(n.id) ? .36 : 1),'opacity',180);
  const sourceNode=id=>feed.sources===undefined?feed.nodes.find(n=>n.id===id):feed.sources?.[id];
  const openNode=(id,cx,source=false,quote=false,report=false)=>{
    s.reportQuote=report;
    s.fromSource=source;s.quickQuote=quote;s.discuss=false;s.hovered=null;
    s.node=id;s.detail=ScrollHandle.new();
    s.drafts ||= new Map();
    if(!s.drafts.has(id))s.drafts.set(id,InputState.new({placeholder:'追问或补充要求'}));
    if(quote){s.quoteDraft=s.drafts.get(id);s.quoteScroll=ScrollHandle.new();}
    else submit(id,'open','',cx);
  };
  const resetHistory=()=>{s.events=ScrollHandle.new();s.frozen=null;s.limit=30;s.hovered=null;};
  const choose=id=>{s.goal=id===live.current?null:id;activateGoal(s,id);};
  const submit=(node,action,text,cx)=>{
    const id=panel.id;
    if(checking() || id!==current()?.address || !session || s.busy || (action==='ask'&&!text.trim()))return;
    s.busy=true;s.notice='';
    cx.spawn(async cx=>{
      try {
        await writeTextFile(home()+'/.jcode/herdr-panels/'+id+'.timeline-action.json',JSON.stringify({session,node,action,text}),null);
        if(node===s.node&&action==='quote'){
          s.quoteDraft=s.quoteScroll=null;
          if(s.quickQuote)back();
        }
        if(node===s.node) s.notice=action==='quote'?'已请求追加到主输入栏':action==='ask'?'正在请求讨论':'';
      }catch{ s.notice='请求未写入，请稍后重试'; }
      finally{s.busy=false;cx.notify();}
    });
  };
  const one=(text,color)=>label(text,color).flex_1().min_w(0).truncate();
  const number=id=>{const i=tasks.findIndex(task=>task.id===id);return i<0?'':pad(i+1);};
  const small=(text,color=muted)=>label(text,color).text_size(11);
  // Put the full verdict before a long identifier in single-line rows.
  // The tooltip, proof and quoted source retain the original wording.
  const checkTitle=(n,text)=>{
    if(n.kind!=='verification')return text;
    const check=text.match(/^`([^`]+)`\s*(测试失败|复测失败|测试通过|复测通过|测试未通过|复测未通过|未通过|tests passed|tests failed)[。.!！]?$/);
    return check?check[2]+' · '+check[1]:text;
  };
  // A rollup cannot be attributed to a task when any source is missing or unrelated.
  const supportsSelection=r=>{

    if(mixed)return true;
    return !r.childReportIds?.length&&r.nodeIds?.length&&r.nodeIds.every(id=>{
      const n=sourceNode(id);
      return n&&local(n)&&(!chosen||n.task_ids.includes(chosen.id));
    });
  };
  const frozenReports=s.frozen!=null?new Set((feed.reports||[]).map(r=>r.id)):null;
  const unseenSummaries=frozenReports?(live.reports||[]).filter(r=>r.minutes===(s.minutes||15)&&!frozenReports.has(r.id)&&supportsSelection(r)).length:0;
  const unseen=s.frozen==null?0:unseenSummaries+live.nodes.filter(n=>n.seq>s.frozen&&(local(n)?!s.task||n.task_ids.includes(s.task):mixed&&(relevant(n)||n.kind==='delegation'))).length;

  const projectedIds=projected?new Set(feed.projection.filter(e=>e.kind==='summary'&&levels.indexOf(e.level)<=levels.indexOf(level)).map(e=>e.id)):null;
  const reports=(feed.reports||[]).filter(r=>r.id&&(!projectedIds||projectedIds.has(r.id))&&supportsSelection(r));
  const period=s.minutes||15;
  const latest=reports.filter(r=>r.minutes===period).sort((a,b)=>b.end-a.end)[0];
  const stamp=s.anchor??(latest?mid(latest):null);
  const covers=r=>stamp!=null&&r.start<=stamp&&stamp<r.end;
  const currentReport=reports.find(r=>covers(r)&&r.minutes===period);
  const switchPeriod=(minutes,target=reports.find(r=>covers(r)&&r.minutes===minutes))=>{
    s.minutes=minutes;s.anchor=target&&!covers(target)?mid(target):stamp;
    s.inlineReport=null;s.parents=[];s.raw=s.allSources=false;
    s.jumpSummary=target?.id;
    if(target)s.events=ScrollHandle.new();
  };
  const title=goal?.title||data.title||'当前目标';
  const done=tasks.filter(isDone).length;
  const reportButton=()=>button('reports','摘要 · '+(period===15?'15 分钟':period/60+' 小时')+' ⌄',()=>{
    s.periodOpen=!s.periodOpen;
    if(!s.periodOpen)return;
    s.anchor??=stamp;
  });
  const countText=done+' / '+tasks.length;
  const line=()=>divider().mx(-16);
  const space=()=>div().flex_1();
  const marked=(el,color)=>el.relative().bg(tint(color===t.ansi5?t.ansi5:accent,'14')).px(8)
    .child(div().absolute().left(0).top(0).bottom(0).w(2).bg(color));
  const quoted=s.node&&s.reportQuote&&reports.find(r=>r.id===s.node);
  const selected=quoted?{at:quoted.end,title:conclusion(quoted)}:s.node&&(s.fromSource?sourceNode(s.node):feed.nodes.find(n=>n.id===s.node));
  const draft=selected&&s.drafts?.get(s.node);
  const composing=!!draft&&s.quoteDraft===draft;
  const back=()=>{s.node=null;s.notice='';s.quoteDraft=s.quoteScroll=null;};
  const focus=id=>{
    if(!s.task)s.returnTo={events:s.events,limit:s.limit,selected:s.selected,expanded:s.expanded};
    s.task=id;s.events=ScrollHandle.new();s.limit=30;s.hovered=s.selected=s.expanded=null;
  };
  const clear=()=>{s.task=null;if(s.returnTo)Object.assign(s,s.returnTo);else resetHistory();s.returnTo=null;};
  const now=()=>{s.brief=s.returnTo=null;resetHistory();};
  const header=row().h(40).child(one(feed.label||'Timeline').font_semibold().text_size(13));
  header.child(button('goals','目标 ⌄',()=>s.goalsOpen=!s.goalsOpen));
  if(close)header.child(button('close','×',close).text_color(muted).tooltip('关闭侧栏'));
  root.child(header).child(row().h(41).pb(12).child(one(title).font_semibold().text_size(14).tooltip(title))
    .child(small(goal?.caption||names[state]||'',attention(goal||{})?t.ansi3:isDone(goal||{})?t.ansi6:accent))).child(line());
  if(s.goalsOpen){
    const list=scroll(s.tasks);
    for(const o of feed.objectives.slice().reverse()){
      const waiting=waitingForUser(o)||(!isDone(o)&&o.tasks?.some(waitingForUser));
      const tag=o.id===feed.current?'当前目标':waiting?'待确认':'历史目标';
      list.child(button('goal'+o.id,tag+' · '+o.title,()=>choose(o.id)).text_color(waiting?t.ansi3:o===goal?accent:t.foreground).py(9).truncate().tooltip(o.title));
    }
    return root.child(list).child(line()).child(button('goals-back','‹ 返回',()=>s.goalsOpen=false));
  }
  if(composing){
    const n=selected;
    const cancel=()=>{s.quoteDraft=s.quoteScroll=null;if(s.quickQuote)back();};
    const box=scroll(s.quoteScroll).gap(12).mx(-8).px(8);
    box.child(row().h(32).child(one('引用到主输入栏',t.ansi6)).child(small(time(n.at))));
    const ref=marked(v_flex().flex_none().py(12).gap(14),t.ansi3).child(label(n.title).font_semibold());
    if(detailOf(n))ref.child(label(detailOf(n),muted));
    box.child(ref.child(button('remove-quote','移除引用 ×',cancel)));
    box.child(label('原有草稿',t.ansi6)).child(label(data.context?.draft||'保留主输入栏中的原有内容。',muted));
    box.child(row().child(one('补充内容',t.ansi6)).child(small('可选')))
      .child(marked(v_flex().flex_none().gap(14).py(12),t.ansi3).child(Input.new(draft)).child(small('加入草稿后可编辑，不会自动发送。')))
      .child(small('取消后保留补充内容。'));
    if(s.notice)box.child(small(s.notice));
    return root.child(box).child(line()).child(row().h(41).child(button('cancel-quote','‹ 返回',cancel)).child(space()).child(button('confirm-quote','加入草稿 ›',cx=>{
      if(!s.busy&&!checking()&&panel.id===current()?.address&&session)submit(s.node,'quote',draft.value(),cx);
    })));
  }
  // Keep the plan independent of the filtered or paginated event list.
  if(tasks.length){
    const linked=new Set(feed.nodes.filter(n=>local(n)&&(!projected||relevant(n))).flatMap(n=>n.task_ids));
    const visible=tasks.filter(task=>!isDone(task)||linked.has(task.id)||task===chosen);
    const pinned=visible.filter(task=>waitingForUser(task)||isRunning(task));
    const rest=visible.filter(task=>!isDone(task));
    const compact=new Set(pinned.length?pinned.slice(0,3):[...rest,...visible.filter(isDone).reverse()].slice(0,3));
    if(chosen&&!compact.has(chosen)){compact.delete([...compact].at(-1));compact.add(chosen);}
    const plan=s.allTasks?tasks:tasks.filter(task=>compact.has(task));
    root.child(row().h(34).child(button('fold','Todo',()=>s.folded=!s.folded).px(0).text_color(t.foreground).font_semibold().text_size(13))
      .child(small(tasks.filter(isRunning).length>1?'并行中':countText)).child(space()).child(button('all-tasks',s.allTasks?'收起任务 ⌃':'全部任务 ›',()=>{s.allTasks=!s.allTasks;s.folded=false;s.tasks=ScrollHandle.new();})));
    if(!s.folded&&plan.length){
      const list=v_flex().id('timeline-tasks').flex_none().h(30*Math.min(plan.length,s.allTasks?6:3)).overflow_y_scrollbar().mode('hover').track_scroll(s.tasks);
      for(const task of plan){
        const no=number(task.id);
        const item=row().h(28).mb(2).px(8).child(label(no,task===chosen?t.ansi3:accent).w(26).font_semibold())
          .child(one(task.title).tooltip(task.reason||task.title)).child(small(task.caption||(isDone(task)?'完成':isRunning(task)?'进行中':names[task.status]||''),attention(task)?t.ansi3:muted));
        if(task===chosen)item.bg(selectedBg).border_l(2).border_color(t.ansi3).pl(6);
        list.child(click(item,'task'+task.id,()=>{back();if(task===chosen)clear();else focus(task.id);}));
      }
      root.child(v_flex().flex_none().mx(-8).child(list)).child(div().flex_none().h(plan.length===2?26:16));
    }
    root.child(line());
  }else if(goal?.detail)root.child(row().h(50).child(small('交付范围').w(74)).child(one(goal.detail).font_semibold().tooltip(goal.detail)));
  if(selected&&draft){
    const n=selected;
    const thread=feed.thread?.id===s.node?feed.thread:null;
    const detail=scroll(s.detail).gap(12).mx(-8).px(8);
    root.child(row().h(45).child(label('工作来源').font_semibold().text_size(13))).child(divider());
    detail.child(row().h(34).child(one('公开进展原文',t.ansi6)).child(small(time(n.at))));
    const references=local(n)?n.task_ids.map(number).filter(Boolean).join('  '):'';
    detail.child(row().child(one(n.title).tooltip(n.title)).child(small(references,accent)));
    const proof=marked(v_flex().flex_none().gap(10).py(14),t.ansi3);
    if(!detailOf(n)||[...n.title].length>18)proof.child(label(n.title).font_semibold());
    for(const text of new Set([detailOf(n),n.metric,n.verification,n.evidence]))if(text&&text!==n.title)proof.child(label(text,muted));
    detail.child(proof.child(small((feed.label||'')+' · '+day(n.at)+' '+time(n.at))));
    if(n.history?.length){
      detail.child(label('较早的记录',t.ansi6));
      for(const v of n.history.slice().reverse()){
        detail.child(row().child(small(time(v.at)).w(38)).child(label(v.title).flex_1()));
        for(const text of [detailOf(v),v.verification,v.evidence])if(text)detail.child(label(text,muted).pl(44));
      }
    }
    detail.child(divider()).child(button('discussion','讨论 '+(thread?.comments?.length||0),()=>s.discuss=!s.discuss));
    if(s.discuss||thread?.comments?.length){
      for(const c of thread?.comments||[])detail.child(label((c.role==='user'?'你':'助手')+' · '+c.text));
      detail.child(v_flex().flex_none().p(10).bg(t.hover).child(Input.new(draft)))
        .child(button('ask','追问 ↑',cx=>{if(!thread?.busy)submit(s.node,'ask',draft.value(),cx);}));
    }
    if(s.notice||thread?.error)detail.child(small(thread?.error||s.notice));
    return root.child(detail).child(line()).child(row().h(41).child(button('back','‹ 返回',back)).child(space())
      .child(button('quote','引用 ↗',()=>{s.quickQuote=false;s.quoteDraft=draft;s.quoteScroll=ScrollHandle.new();})));
  }
  const footer=()=>{
    const bottom=root.child(line());

    if(s.periodOpen){
      const bar=row().h(32);
      for(const m of [15,60,240])bar.child(button('period'+m,m===15?'15 分钟':m/60+' 小时',()=>switchPeriod(m)).text_color(m===period?accent:muted));
      bottom.child(bar.child(button('settings','设置',()=>s.settings=!s.settings)));
      if(s.settings)bottom.child(v_flex().flex_none().gap(5)
        .child(small('自动报告 · 已开启 · 无新进展时跳过该时段'))
        .child(small('模型 · '+(feed.reportModel||'本地摘要')+' · 用 /timeline model 设置模型'))
        .child(button('reduce','减少动态效果 · '+(s.reduce?'开':'关'),()=>s.reduce=!s.reduce)));
      const nav=row().h(30).child(one(stamp==null?'当前粒度暂无报告':'阅读时刻  '+time(stamp),muted));
      if(currentReport)nav.child(button('jump-summary','定位摘要',()=>switchPeriod(period)));
      else if(stamp!=null){
        const now=Date.now()/1000, span=period*60;
        const pending=stamp<=now&&Math.floor(stamp/span)===Math.floor(now/span);
        bottom.child(small(pending?'当前时段尚未结束':latest?'此时刻无报告':'当前粒度暂无报告'));
        const fallback=reports.find(covers);
        if(fallback)nav.child(button('fallback','查看 '+fallback.minutes+' 分钟摘要',()=>switchPeriod(fallback.minutes)));
      }
      if(latest&&latest!==currentReport)nav.child(button('latest','最新',()=>switchPeriod(period,latest)));
      bottom.child(nav.child(button('return-live','返回当前',()=>{s.periodOpen=false;s.inlineReport=null;resetHistory();})));
    }

    const name=historical?'返回当前 ↑':chosen?'查看最新匹配 ↑':unseen?'查看更新 ↑':'回到最新 ↑';
    return bottom.child(row().h(41).child(button('now',name,()=>historical?choose(live.current):now()).px(0)).child(space()).child(reportButton()));
  };
  const tools=row().h(45).child(one('时间线').text_size(13).font_semibold());
  levels.forEach((key,i)=>{
    const tab=button('level-'+key,['概览','标准','详细'][i],()=>{
      s.level=key;s.limit=30;s.events=ScrollHandle.new();
    }).w(48).px(10).py(8).text_color(level===key?accent:muted);
    if(key===level)tab.bg(tint(accent,'14')).border_b(2).border_color(accent).font_semibold();
    tools.child(tab);
  });
  root.child(tools).child(divider());

  const note=n=>[(!n.detail||!relevant(n))&&names[n.status],n.metric||detailOf(n)||n.verification].filter(x=>x&&x!==n.title).join(' · ');
  const labels=new Map();
  const badge=n=>{
    if(labels.get(n.id))return labels.get(n.id);
    const origin=feed.objectives.find(o=>o.id===n.objective_id);
    if(!origin)return '';
    if(mixed&&!local(n)&&!n.task_ids.length){
      const name=origin.title?.trim();
      const chars=[...(!name||name==='当前目标'?'其他目标':name)];
      return chars.length>8?chars.slice(0,4).join('')+'…'+chars.slice(-3).join(''):chars.join('');
    }

    return [...new Set(n.task_ids)].map(id=>{
      if(origin.id===feed.current)return number(id);
      const title=origin.tasks?.find(t=>t.id===id)?.title;
      return title?[...title].slice(0,8).join(''):'';
    }).filter(Boolean).join(' / ');
  };
  const summaries=!projected?reports
    .filter(r=>r.id&&r.minutes===(s.minutes||15)&&(r.text?.trim()||r.progress?.length))
    .map(report=>({report,at:report.end,task_ids:[]})):[];
  const summaryRow=({report:r,repeated})=>{
    const open=s.inlineReport===r.id;
    const card=marked(v_flex().flex_none().gap(6).py(7),t.ansi5);
    const title=open?(s.raw?r.text:r.progress?.[0]||r.text)||preview(r):preview(r);
    const heading=v_flex().flex_none().gap(5);
    heading.child(row().h(20).child(small('摘要',t.ansi5).w(38).font_semibold())
      .child(one(time(r.start)+' – '+time(r.end),t.ansi5).font_semibold().tooltip(interval(r))).child(small(open?'收起 ⌃':'展开 ⌄',accent)));
    if(open||!repeated){
      const text=label(title).ml(44);
      heading.child(open&&s.raw?text:text.font_semibold().tooltip(title));
    }
    card.child(click(heading,'summary-'+r.id,()=>{
      s.anchor=covers(r)?stamp:mid(r);s.selected=s.expanded=null;
      s.inlineReport=open?null:r.id;s.parents=[];s.raw=s.allSources=false;
    }));
    if(open){
      const {extra,raw}=summaryBody(r);
      if(!s.raw)for(const [name,items] of extra){
        if(!items?.length)continue;
        if(name!=='进展')card.child(small(name,accent).pl(44));
        for(const item of items)card.child(label(item,muted).ml(44));
      }
      if(s.raw)card.child(small('截至 '+day(r.end)+' '+time(r.end)));
      const ids=[...new Set(r.nodeIds||[])], children=[...new Set(r.childReportIds||[])];
      const actions=row().pl(40), count=ids.length+children.length;
      if(count)actions.child(button('all-sources',s.allSources?'收起来源 ⌃':'查看 '+count+' 条来源 ›',()=>s.allSources=!s.allSources));
      if(raw)actions.child(button('raw',s.raw?'摘要':'原文',()=>s.raw=!s.raw));
      if(conclusion(r))actions.child(space()).child(button('quote-summary-'+r.id,'引用 ↗',cx=>openNode(r.id,cx,false,true,true)).tooltip('引用摘要结论'));
      card.child(actions);
      if(s.allSources)for(const id of ids){
        const n=sourceNode(id);
        if(!n){card.child(small('来源已移出历史').pl(44));continue;}
        card.child(row().pl(40).child(button('summary-source-'+r.id+'-'+id,time(n.at)+'  '+n.title,cx=>openNode(id,cx,true)).flex_1().min_w(0).truncate().tooltip(n.title))
          .child(button('summary-quote-'+r.id+'-'+id,'引用 ↗',cx=>{
            openNode(id,cx,true,true);
          })));
      }
      if(s.allSources)for(const id of children){
        const child=reports.find(c=>c.id===id);
        card.child(child?button('child-'+id,time(child.start)+'–'+time(child.end)+'  '+preview(child)+' ›',()=>{
          const parents=[...(s.parents||[]),{inlineReport:r.id,minutes:period,anchor:stamp,raw:s.raw,allSources:s.allSources,events:s.events,limit:s.limit}];
          switchPeriod(child.minutes,child);s.parents=parents;s.inlineReport=id;
        }).ml(40).truncate().tooltip(conclusion(child)):small('子报告已移出历史').pl(44));
      }
      if(s.parents?.length)card.child(button('detail-back','‹ 上级摘要',()=>Object.assign(s,s.parents.pop())));
    }
    return card;
  };
  const pageRows=rows=>{
    if(s.jumpSummary){
      const index=rows.findIndex(n=>n.report?.id===s.jumpSummary);
      if(index>=0){s.limit=Math.max(s.limit,index+1);s.events.scroll_to_item(index);}
      s.jumpSummary=null;
    }
    const page=rows.slice(0,s.limit||30);
    // Compare only visible neighbors so filtering never hides a standalone preview.
    const normalize=text=>text.replace(/\s+/g,'').replace(/[。.!！…]+$/,'');
    return page.map((item,i)=>{
      if(!item.report)return item;
      const excerpt=preview(item.report);
      const title=normalize(excerpt);
      const first=normalize(excerpt.split(' · ')[0]);
      const repeated=title&&[page[i-1],page[i+1]].some(n=>n&&!n.report&&(
        normalize(n.title)===first||[n.title,detailOf(n),note(n)].some(text=>text&&(normalize(text)===title||
          excerpt.endsWith('…')&&title.length>=12&&normalize(text).startsWith(title)))));
      return {...item,repeated};
    });
  };
  const merge=items=>{
    if(!projected)return items.concat(others,summaries).sort((a,b)=>b.at-a.at||(b.seq??0)-(a.seq??0));
    const work=new Map((mixed?feed.nodes:nodes).map(n=>[n.id,n]));
    const byId=new Map(reports.map(r=>[r.id,r]));
    const rows=[];
    for(const entry of feed.projection){
      if(levels.indexOf(entry.level)>levels.indexOf(level))continue;
      if(entry.kind==='summary'){
        const report=byId.get(entry.id);
        if(report&&entry.minutes===(s.minutes||15))rows.push({report,entry,at:report.end,task_ids:[]});
      }else{
        const node=work.get(entry.id);
        if(!node)continue;
        labels.set(node.id,(entry.labels||[]).join(' / '));
        rows.push(node);
      }
    }
    return rows;
  };
  const records=merge(nodes);
  const page=pageRows(records);
  if(chosen)root.child(row().h(34).child(one('仅任务 '+number(chosen.id)+' · '+records.length+' 项',t.ansi3)).child(button('clear','清除筛选 ×',clear).text_color(muted)));
  if(s.frozen!=null){
    const anchor=records.find(n=>n.id===s.selected)||records[0];
    root.child(row().h(34).child(one('回看'+(anchor?' · '+time(anchor.at):''),t.ansi3)).child(button('updates',unseen?unseen+' 项更新 ↑':'回到最新 ↑',now)));
  }else if(s.brief)root.child(button('catch-up','新增 '+s.brief.count+' 条 ↑',()=>s.brief=null).tooltip(s.brief.important.map(n=>n.title).join('\n')));
  const list=scroll(s.events).gap(0);
  let previous;
  for(const n of page){
    if(n.report){list.child(summaryRow(n));previous=null;continue;}
    const open=s.expanded===n.id;
    const hot=open||s.selected===n.id;
    const minute=Math.floor(n.at/60);
    const stamp=previous===minute?'':time(n.at);
    previous=minute;
    const card=v_flex().flex_none().gap(5).py(11).px(8);
    if(hot)marked(card,t.ansi3);
    else card.relative().child(div().absolute().left(8).right(8).bottom(0).h(1).bg(t.border));
    // A hover shortcut uses the fixed time column without moving adjacent work.
    const left=!hot&&s.hovered===n.id
      ?button('quote-'+n.id,'引用 ↗',cx=>openNode(n.id,cx,false,true)).py(0).px(0).text_size(11)
      :small(stamp,hot?t.ansi3:muted);
    const headline=row().items_start().child(left.w(38).flex_none().tooltip(day(n.at)+' '+time(n.at)));
    const caption=label(checkTitle(n,n.title),attention(n)?t.ansi3:t.foreground).font_semibold().flex_1().min_w(0).tooltip(n.title);
    if(!open&&n.kind!=='verification')caption.max_h(40).overflow_hidden();
    headline.child(caption);
    const tag=badge(n);
    const ids=n.task_ids.filter(id=>local(n)&&number(id));
    if(tag||ids.length){
      if(ids.length&&ids.length<=3){
        for(const id of ids)headline.child(button('tag-'+n.id+'-'+id,number(id),()=>{s.allTasks=true;s.folded=false;focus(id);s.tasks.scroll_to_item(tasks.findIndex(t=>t.id===id));}).py(0).px(0));
      }else headline.child(small(tag,ids.length?accent:t.ansi6).max_w(75).truncate().tooltip(tag));
    }
    const body=v_flex().flex_none().gap(5).child(headline);
    const facts=new Set([detailOf(n),n.metric,n.verification]);
    if(open)facts.add(n.evidence);
    for(const text of facts){
      if(!text||text===n.title)continue;
      const fact=label(text,text===n.verification?t.ansi3:muted).ml(44).tooltip(text);
      if(!open&&n.kind!=='verification')fact.truncate();
      body.child(fact);
    }
    if(open||level==='detail'){
      for(const v of (n.history||[]).slice().reverse()){
        body.child(row().pl(44).child(div().size(6).bg(accent)).child(small(time(v.at))).child(label(v.title).flex_1()));
        if(open&&detailOf(v))body.child(small(detailOf(v)).pl(56));
      }
    }
    const toggle=()=>{s.selected=n.id;s.expanded=open?null:n.id;};
    card.child(click(body,n.id,toggle));
    if(hot){
      const actions=row().pl(40).child(button('toggle-'+n.id,open?'收起':'展开',toggle));
      if(open)actions.child(button('proof-'+n.id,'查看来源',cx=>openNode(n.id,cx)));
      actions.child(space()).child(button('quote-'+n.id,'引用 ↗',cx=>openNode(n.id,cx,false,true)));
      card.child(actions);
    }
    card.on_hover((over,cx)=>{
      if(over)s.hovered=n.id;
      else if(s.hovered===n.id)s.hovered=null;
      cx.notify();
    });
    list.child(insert(card,n));
  }
  if(!page.length)list.child(small(chosen?'暂无对应进展':'暂无进展').py(14));
  if(records.length>s.limit)list.child(button('more','更多进展',()=>s.limit+=30));
  root.child(v_flex().flex_1().min_h(0).mx(-8).child(list));
  return footer();
}
