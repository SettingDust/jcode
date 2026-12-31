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
// Strip paired emphasis before display-only splitting or truncation.
const reportText=text=>text?.replace(/\*\*([^*\r\n]+)\*\*|`([^`\r\n]+)`/g,'$1$2');
function preview(r){
  const [first,second]=reportText(r.text||'').trim().split(/(?<=[。！？\n])/).map(x=>x.trim()).filter(Boolean);
  const legacy=second&&/^目标[：是]/.test(first)?second:first;
  const chars=[...(reportText(r.progress?.[0])||legacy||'查看原文')];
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
      const fresh=reportText(item).split(/(?<=[。！？\n])/).filter(sentence=>{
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
function readingPosition(s){
  const {events,limit,selected,expanded,foldOverrides}=s;
  return {events,limit,selected,expanded,foldOverrides};
}
function activateGoal(s,id){
  s.levelAnchor=s.restoreAt=s.levelPositions=null;
  s.views ||= new Map();
  if(s.activeGoal!=null){
    const {folded,task,allTasks}=s;
    s.views.set(s.activeGoal,{folded,task,allTasks});
  }
  Object.assign(s,{folded:false,task:null,allTasks:false},s.views.get(id));
  s.activeGoal=id;s.brief=null;s.limit=30;s.goalsOpen=false;s.frozen=null;s.parents=[];s.periodOpen=false;
  s.node=s.hovered=s.selected=s.expanded=s.inlineReport=s.returnTo=null;
  s.taskPicker=s.previewTask=s.foldOverrides=s.reveal=s.toast=null;
  s.tasks=ScrollHandle.new();s.events=ScrollHandle.new();
}
function planTasks(feed,goal){
  return (feed.projection?goal.tasks:visibleTasks(feed,goal)).filter(t=>t.status!=='cancelled');
}
const isPriorityTask=task=>waitingForUser(task)||isRunning(task);
function taskPage(s,data,feed,goal){
  const projected=Array.isArray(feed.projection);
  const historical=!!s.goal&&s.goal!==feed.current;
  const local=n=>n.objective_id===goal?.id;
  const tasks=goal?.tasks?planTasks(feed,goal):(data.tasks||[]).filter(t=>t.status!=='cancelled').map((x,i)=>({...x,id:String(i),title:x.content}));
  // Preserve first-match numbering even for repeated IDs in old snapshots.
  const positions=new Map();
  let done=0;
  tasks.forEach((task,i)=>{
    if(!positions.has(task.id))positions.set(task.id,i);
    if(isDone(task))done++;
  });
  const lookup=id=>tasks[positions.get(id)];
  const number=id=>positions.has(id)?pad(positions.get(id)+1):'';
  const chosen=lookup(s.task);
  const corePlan=projected&&!historical&&Array.isArray(feed.todoSummary)
    ?feed.todoSummary.map(lookup).filter(Boolean):null;
  return {tasks,chosen,feed,local,projected,historical,corePlan,positions,lookup,number,done};
}
function homeTasks(s,{tasks,chosen,feed,local,projected,corePlan}){
  if(s.periodOpen||!tasks.length)return null;
  if(projected){
    if(s.taskPicker||s.node||!corePlan?.length)return null;
    if(!chosen||corePlan.includes(chosen))return corePlan;
    const plan=corePlan.slice();
    plan.splice(2,1,chosen);
    return plan;
  }
  if(s.allTasks)return tasks;
  const linked=new Set(feed.nodes.filter(local).flatMap(n=>n.task_ids));
  const visible=tasks.filter(task=>!isDone(task)||linked.has(task.id)||task===chosen);
  const pinned=visible.filter(isPriorityTask);
  const rest=visible.filter(task=>!isDone(task));
  const compact=new Set(pinned.length?pinned.slice(0,3):[...rest,...visible.filter(isDone).reverse()].slice(0,3));
  if(chosen&&!compact.has(chosen)){compact.delete([...compact].at(-1));compact.add(chosen);}
  return tasks.filter(task=>compact.has(task));
}
function initialPreview({tasks,chosen,corePlan,feed,local,positions}){
  if(chosen)return chosen.id;
  // An empty Core summary still overrides the legacy ranking.
  if(corePlan)return corePlan[0]?.id??tasks[0].id;
  const priority=tasks.find(isPriorityTask);
  if(priority)return priority.id;
  const nodes=feed.nodes;
  for(let i=nodes.length-1;i>=0;i--){
    const node=nodes[i];
    if(!local(node)||!relevant(node))continue;
    const id=node.task_ids.find(id=>positions.has(id));
    if(id)return id;
  }
  return tasks[0].id;
}
function taskPreview({feed,lookup,local},id,work,mixed){
  const target=lookup(id);
  // A new preview can be outside the active task filter.
  const byId=mixed?work:new Map(feed.nodes.map(n=>[n.id,n]));
  const related=target?feed.projection.map(e=>byId.get(e.id)).filter(n=>n&&local(n)&&n.task_ids.includes(id)):[];
  return {target,count:related.length,node:related.find(relevant)||related[0]};
}
function taskControls(s,view){
  const fold=()=>s.folded=!s.folded;
  const toggleAll=()=>{s.allTasks=!s.allTasks;s.folded=false;s.tasks=ScrollHandle.new();};
  const preview=id=>s.previewTask=id;
  const picker=()=>{
    s.goalsOpen=false;s.taskPicker=!s.taskPicker;
    if(!s.taskPicker)return;
    preview(initialPreview(view));
    s.tasks=ScrollHandle.new();
    s.tasks.scroll_to_item(view.positions.get(s.previewTask)??-1);
  };
  const resetHistory=()=>{s.levelPositions=null;s.events=ScrollHandle.new();s.frozen=null;s.limit=30;s.hovered=null;};
  const focus=id=>{
    s.taskPicker=false;
    if(!s.task)s.returnTo={...readingPosition(s),levelPositions:s.levelPositions,
      level:s.level,brief:s.brief};
    s.levelPositions=null;
    s.brief=s.foldOverrides=null;
    s.task=id;s.events=ScrollHandle.new();s.limit=30;s.hovered=s.selected=s.expanded=null;
  };
  const clear=()=>{
    s.taskPicker=false;s.brief=s.task=null;
    if(s.returnTo)Object.assign(s,s.returnTo);
    else resetHistory();
    s.returnTo=null;
  };
  const now=()=>{s.taskPicker=false;s.brief=s.returnTo=null;resetHistory();};
  const followTag=id=>{
    s.allTasks=true;s.folded=false;focus(id);
    s.tasks.scroll_to_item(view.positions.get(id)??-1);
  };
  return {picker,focus,clear,now,fold,toggleAll,preview,followTag};
}
export function prepareTimeline(s,feed,cx){
  s.level??='overview';
  if(feed&&feed.revision<s.lastRevision){
    s.levelPositions=s.returnTo=s.taskPicker=s.frozen=s.readingFeed=s.seen=s.brief=s.pendingBrief=null;
    s.events=ScrollHandle.new();
  }
  if(feed?.revision!=null)s.awaitingSnapshot=false;
  // Reopen on the current objective, preserving explicit detail and report navigation.
  if(feed && !s.periodOpen && s.goal && (s.goal===feed.current || !feed.objectives.some(o=>o.id===s.goal) || (s.away&&!s.node)))s.goal=null;
  const hold=s.taskPicker||(s.returnTo&&s.readingFeed?.projection);
  if(!hold&&s.temporaryFreeze&&s.frozen===feed?.revision)s.frozen=null;
  if(!hold)s.temporaryFreeze=false;
  if(feed && !s.periodOpen && s.readingFeed && s.events && !s.goal && s.frozen==null && (Math.abs(s.events.offset().y)>1 || hold)){
    s.temporaryFreeze=!!hold&&Math.abs(s.events.offset().y)<=1;
    s.frozen=s.lastRevision;
  }
  const id=s.goal||(s.periodOpen||s.frozen!=null?s.readingFeed?.current:feed?.current);
  if(s.activeGoal!==id)s.frozen=null;
  // Only new events fade in. Refreshes and history navigation stay still.
  if(cx && !s.periodOpen && !s.reduce && !s.away && !s.node && !s.goal && s.frozen==null &&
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
  if(feed&&!s.periodOpen&&s.frozen==null)s.readingFeed={...feed,nodes:feed.nodes.slice(),reports:feed.reports?.slice(),sources:feed.sources&&{...feed.sources},projection:feed.projection?.slice()};
}
function deliveryParts(value){
  if(typeof value==='string')return {scope:value,text:value};
  const status={not_deployed:'尚未部署',deployed:'已部署',rolled_back:'已回滚'}[value?.deployment];
  const scope=[value?.scope,value?.committed===true&&'已提交',value?.verified===true&&'验证通过'].filter(Boolean).join(' · ');
  return {scope,status,text:[scope,status].filter(Boolean).join(' · ')};
}
export function catchUp(s,feed){
  if(s.awaitingSnapshot||feed.revision==null)return;
  const reading=s.frozen!=null||s.periodOpen||s.goal||s.node;
  if(s.away){
    s.brief=s.pendingBrief=null;
    const end=Math.floor(Date.now()/1000),start=s.leftAt;
    const short=start!=null&&end-start<60;
    const entries=new Map(feed.projection?.map(e=>[e.id,e]));
    const ranks={action:0,failure:0,recovery:1,result:1,decision:2};
    const changed=new Set();
    let featured,best=3;
    for(const n of feed.nodes){
      const row=entries.get(n.id);
      if(s.seen==null||!(n.seq>s.seen&&n.seq<=feed.revision&&n.at<=end&&(start==null||n.at>=start))||
        (feed.projection&&!row)||(s.task&&(n.objective_id!==feed.current||!n.task_ids.includes(s.task))))continue;
      const reason=row?row.attention:n.kind;
      const rank=row?.rank??ranks[reason]??3;
      if(rank===3&&['task','delegation'].includes(n.kind))continue;
      changed.add(n.id);
      if(rank>=3||rank>best)continue;
      if(short&&rank!==0&&reason!=='recovery'&&!(reason==='result'&&deliveryParts(row?.delivery).status))continue;
      if(rank===best&&(n.at<featured.at||n.at===featured.at&&n.seq<=featured.seq))continue;
      featured=n;best=rank;
    }
    if(featured||(!short&&changed.size))s.pendingBrief={count:changed.size,important:featured?[{...featured}]:[],
      before:featured?.history?.findLast(v=>v.seq<=s.seen&&(start==null||v.at<=start)),
      action:[...changed].some(id=>entries.get(id)?.attention==='action'),
      entry:featured&&{...entries.get(featured.id)},
      delivery:deliveryParts(entries.get(featured?.id)?.delivery).text,
      headline:entries.get(featured?.id)?.headline,summary:entries.get(featured?.id)?.summary,
      start,end,cutoff:feed.revision};
  }
  s.away=false;s.leftAt=null;
  if(reading)return;
  if(s.pendingBrief){s.brief=s.pendingBrief;s.pendingBrief=null;}
  s.seen=feed.revision;
}
export function timeline(panel, data, t, cx,close) {
  const live = data.timeline || {objectives:[], nodes:[]};
  const s = panel.selection;
  const session = data.context?.session;

  const feed=(s.periodOpen||s.frozen!=null)&&s.readingFeed?{...s.readingFeed,thread:live.thread}:live;
  const goal = feed.objectives.find(o=>o.id===(s.goal || feed.current));
  const taskView=taskPage(s,data,feed,goal);
  const {tasks,chosen,number,done,projected,historical,local}=taskView;
  if(!chosen)s.task=null;
  if(data.timeline)catchUp(s,live);
  const nodes=visibleNodes(feed,goal?.id,s.task);
  const mixed=!s.goal&&!s.task;

  const levels=['overview','standard','detail'];
  const level=s.level??'overview';

  const others=mixed&&!projected?feed.nodes.filter(n=>!local(n)&&(relevant(n)||n.kind==='delegation')).reverse():[];

  // Match the Pencil palette to the host's light/dark surface. Leave opaque theme tokens alone.
  const rgb=/^#?([0-9a-f]{6})(?:[0-9a-f]{2})?$/i.exec(t.surface);
  if(projected&&rgb){
    const [r,g,b]=rgb[1].match(/../g).map(x=>parseInt(x,16));
    const light=299*r+587*g+114*b>=128000;
    t={...t,...(light?
      {surface:'#F1F3F9',foreground:'#202A44',muted:'#55627C',border:'#CDD3E0',accent:'#6044B2',selected:'#E0E3F1',hover:'#E0E3F1',ansi6:'#006E66',ansi3:'#885200',ansi1:'#AD263D'}:
      {surface:'#1D2131',foreground:'#EEF2FF',muted:'#ADB7D0',border:'#3A4157',accent:'#C4B8FF',selected:'#343A53',hover:'#343A53',ansi6:'#70E2D2',ansi3:'#FFCA81',ansi1:'#FF959D'})};
  }
  const state=goal?.status;
  const accent=t.accent??t.ansi4, muted=t.muted;
  const label = (text,color=t.foreground)=>div().text_color(color).child(text);
  const row = ()=>h_flex().gap(6).items_center().flex_none();
  const divider=()=>div().flex_none().h(1).bg(t.border);
  const detailOf=n=>n.kind==='delegation'?(n.detail||'').replace(/^session_([^_]+)_.+$/,'$1'):n.detail;
  const attention=n=>['failed','needs_user','blocked','needs_review'].includes(n.status);
  const motion=(el,prop,duration)=>s.reduce?el:el.transition(prop,{duration,easing:'ease-out'});
  const click = (el,id,fn,feedback=true)=>el.id('timeline-'+id).cursor_pointer().rounded(4)
    .when(feedback,e=>e.hover(st=>st.bg(t.hover)))
    .on_hover((hot,cx)=>{
      if(hot)s.hot=id;
      else{if(s.hot===id)s.hot=null;if(s.pressed===id)s.pressed=null;}
      cx.notify();
    })
    .on_mouse_down('left',(_,cx)=>{s.pressed=id;cx.stop_propagation();cx.notify();})
    .on_mouse_up('left',(_,cx)=>{s.pressed=null;cx.notify();})
    .when(feedback,e=>motion(e.opacity(s.pressed===id ? .72 : 1),'opacity',s.pressed===id?70:120))
    .on_click((_,cx)=>{
      cx.stop_propagation();

      fn(cx);cx.notify();
    });
  const button=(id,name,fn)=>click(label(name,accent).px(4).py(4).text_size(12),id,fn);
  const choice=(el,id,active,fn)=>click(el,id,fn,!active).when(active,e=>e.bg(t.selected));
  const segment=(id,name,active,fn)=>choice(h_flex().justify_center().items_center().px(8).py(6).child(label(name,active?accent:muted).text_size(projected?14:12)),id,active,()=>{
    if(!active)fn();
  }).when(active,e=>e.font_semibold());
  const taskRow=(item,task,active,fn)=>choice(item,'task'+task.id,active,fn)
    .when(active,e=>e.border_l(2).border_color(accent).pl(6));
  const taskHint=task=>[...new Set([task.title,task.reason].filter(Boolean))].join('\n');
  const quoteIcon=(id,fn,visible=true)=>{
    const key='quote-'+id;
    const icon=svg('mods/jcode-panel/quote.svg').size(15).text_color(s.hot===key?accent:muted);
    const hit=click(h_flex().flex_none().w(26).h(20).items_center().justify_center().child(icon),key,fn,false)
      .tooltip('引用到主输入栏');
    return motion(hit.opacity(!visible?0:s.pressed===key ? .6 : 1),'opacity',90);
  };
  const root=v_flex().flex_1().min_h(0).gap(0).mx(7).when(projected,e=>e.mx(-9).px(13).bg(t.surface));
  const entering=!!s.node;
  const animate=(key,cx)=>{
    if(s.reduce)return;
    const start=s.reveal={key};
    cx.timer.after(24,cx=>{if(s.reveal===start){s.reveal=null;cx.notify();}});
  };
  motion(root.id('timeline-page').relative().left(entering?2:0),'left',entering?160:120);
  const scroll=handle=>v_flex().flex_1().min_h(0).gap(5).overflow_y_scrollbar().mode('hover').track_scroll(handle);
  const insert=(el,n)=>motion(el.id('arrival-'+n.id).opacity(!s.reduce&&s.arrivals?.has(n.id) ? .36 : 1),'opacity',180);
  const sourceNode=id=>{
    const snapshot=s.periodOpen?live:feed;
    return !snapshot.projection&&snapshot.sources===undefined?snapshot.nodes.find(n=>n.id===id):snapshot.sources?.[id];
  };
  const openNode=(id,cx,source=false)=>{
    s.fromSource=source;s.discuss=false;s.hovered=null;
    s.node=id;s.detail=ScrollHandle.new();
    s.drafts ||= new Map();
    if(!s.drafts.has(id))s.drafts.set(id,InputState.new({placeholder:'追问或补充要求'}));
    submit(id,'open','',cx);
  };
  const quoteNode=(id,cx)=>submit(id,'quote','',cx);
  const notifyQuote=(text,cx,failed=false)=>{
    const toast=s.toast={text,failed};
    cx.timer.after(2000,cx=>{if(s.toast===toast){s.toast=null;cx.notify();}});
  };
  const choose=id=>{s.goal=id===live.current?null:id;activateGoal(s,id);};
  const submit=(node,action,text,cx)=>{
    const id=panel.id;
    if(checking() || id!==current()?.address || !session || s.busy || (action==='ask'&&!text.trim())){
      if(action==='quote')notifyQuote('引用请求未发送，请稍后重试',cx,true);
      return;
    }
    s.busy=true;s.notice='';
    cx.spawn(async cx=>{
      try {
        await writeTextFile(home()+'/.jcode/herdr-panels/'+id+'.timeline-action.json',JSON.stringify({session,node,action,text}),null);
        if(action==='quote')notifyQuote('已请求追加到主输入栏',cx);
        else if(node===s.node)s.notice=action==='ask'?'正在请求讨论':'';
      }catch{
        if(action==='quote')notifyQuote('引用请求未写入，请稍后重试',cx,true);
        else s.notice='请求未写入，请稍后重试';
      }
      finally{s.busy=false;cx.notify();}
    });
  };
  const one=(text,color)=>label(text,color).flex_1().min_w(0).truncate();
  const small=(text,color=muted)=>label(text,color).text_size(11);
  // Put the full verdict before a long identifier in single-line rows.
  // The tooltip, proof and quoted source retain the original wording.
  const checkTitle=(n,text)=>{
    if(n.kind!=='verification')return text;
    const check=text.match(/^`([^`]+)`\s*(测试失败|复测失败|测试通过|复测通过|测试未通过|复测未通过|未通过|tests passed|tests failed)[。.!！]?$/);
    return check?check[2]+' · '+check[1]:text;
  };
  const unseen=s.frozen==null?0:live.nodes.filter(n=>n.seq>s.frozen&&(mixed||local(n)&&(!s.task||n.task_ids.includes(s.task)))).length;
  const reports=(live.reports||[]).filter(r=>r.id).sort((a,b)=>b.end-a.end);
  const period=s.minutes||15;
  const latest=reports.filter(r=>r.minutes===period).sort((a,b)=>b.end-a.end)[0];
  const stamp=s.anchor??(latest?mid(latest):null);
  const covers=r=>stamp!=null&&r.start<=stamp&&stamp<r.end;
  const currentReport=reports.find(r=>covers(r)&&r.minutes===period);
  const switchPeriod=(minutes,target=reports.find(r=>covers(r)&&r.minutes===minutes))=>{
    s.minutes=minutes;s.anchor=target&&!covers(target)?mid(target):stamp;
    s.inlineReport=null;s.parents=[];s.raw=s.allSources=false;
    s.jumpSummary=target?.id;
    s.journal=ScrollHandle.new();
  };
  const title=goal?.title||data.title||'当前目标';
  const reportButton=()=>button('reports','时段摘要 ›',()=>{
    s.periodOpen=true;s.journal=ScrollHandle.new();
    const selectedWork=records.find(n=>n.id===s.selected);
    if(selectedWork&&s.journalWork!==selectedWork.id)s.anchor=selectedWork.at;
    s.journalWork=selectedWork?.id;
    s.anchor??=stamp;
    s.jumpSummary=reports.find(r=>r.minutes===period&&r.start<=s.anchor&&s.anchor<r.end)?.id;
  });
  const countText=done+' / '+tasks.length;
  const line=()=>divider().mx(projected?-13:-16);
  const space=()=>div().flex_1();
  const marked=(el,color)=>el.relative().px(8)
    .child(div().absolute().left(0).top(0).bottom(0).w(2).bg(color));
  const selected=s.node&&(s.fromSource?sourceNode(s.node):feed.nodes.find(n=>n.id===s.node));
  const draft=selected&&s.drafts?.get(s.node);
  const back=()=>{s.node=null;s.notice='';};
  const {picker,focus,clear,now,fold,toggleAll,preview:previewTask,followTag}=taskControls(s,taskView);
  const plan=homeTasks(s,taskView);
  const showPlan=plan&&!(projected&&done===tasks.length&&!chosen&&!feed.todoAttention&&!waitingForUser(goal));
  const confirm=projected&&typeof feed.todoAttention==='boolean'?feed.todoAttention:
    tasks.some(waitingForUser)||waitingForUser(goal);
  const header=row().h(projected?38:33);
  if(projected&&!s.periodOpen&&!s.node){
    header.child(click(one((feed.label&&feed.label!==title?feed.label:'时间线')+'    /    目标 ⌄',muted).text_size(13).font_semibold().py(4),'goals',()=>s.goalsOpen=!s.goalsOpen));
    if(showPlan&&!confirm)header.child(button('fold',s.folded?'⌄':'⌃',fold).text_size(15).text_color(muted)
      .tooltip(s.folded?'展开任务摘要':'收起任务摘要'));
    if(tasks.length)header.child(button('all-tasks','任务  '+done+'/'+tasks.length+'  ›',picker).text_size(13).font_semibold());
  }else{
    header.child(one(feed.label||'Timeline').font_semibold().text_size(13));
    if(!s.periodOpen&&!s.node)header.child(button('goals','目标 ⌄',()=>s.goalsOpen=!s.goalsOpen));
  }
  if(close)header.child(button('close','×',close).text_color(muted).text_size(projected?16:12).tooltip('关闭侧栏'));
  root.child(header).child(row().h(projected?40:30).pb(6).child(one(title).font_semibold().text_size(projected?18:14).tooltip(title))
    .child(label((projected&&isDone(goal||{})?'✓ ':'')+(goal?.caption||names[state]||''),attention(goal||{})?t.ansi3:isDone(goal||{})?t.ansi6:projected?muted:accent).when(projected,e=>e.text_size(13).font_semibold().pr(6)))).child(line());
  if(s.goalsOpen){
    const list=scroll(s.tasks);
    for(const o of feed.objectives.slice().reverse()){
      const waiting=waitingForUser(o)||(!isDone(o)&&o.tasks?.some(waitingForUser));
      const tag=o.id===feed.current?'当前目标':waiting?'待确认':'历史目标';
      list.child(button('goal'+o.id,tag+' · '+o.title,()=>choose(o.id)).text_color(waiting?t.ansi3:o===goal?accent:t.foreground).py(9).truncate().tooltip(o.title));
    }
    return root.child(list).child(line()).child(button('goals-back','‹ 返回',()=>s.goalsOpen=false));
  }
  if(s.node&&!selected){
    return root.child(label('来源已移出历史',muted)).child(button('back','‹ 返回',back));
  }
  const finish=()=>{
    if(s.toast)root.child(label(s.toast.text,s.toast.failed?t.ansi1:t.foreground).absolute().bottom(46).left(8).bg(t.surface).p(8).rounded(6));
    return root;
  };
  // Keep the plan independent of the filtered or paginated event list.
  if(showPlan&&(!projected||confirm||!s.folded)){
    const bar=projected&&!confirm?div().flex_none().h(15):projected?row().h(24).child(click(label('需要确认'+(s.folded?'  ⌄':'  ⌃'),
      t.ansi3).text_size(12).py(3),'fold',fold,false)):
      row().h(34).child(button('fold','Todo',fold).px(0).text_color(t.foreground).font_semibold().text_size(13));
    if(!projected)bar.child(small(tasks.filter(isRunning).length>1?'并行中':countText)).child(space()).child(button('all-tasks',s.allTasks?'收起任务 ⌃':'全部任务 ›',toggleAll));
    const complete=projected&&done===tasks.length;
    if(complete&&confirm)bar.child(small('✓ 已完成',t.ansi6));
    root.child(bar);
    if(!s.folded&&plan.length){
      if(projected&&!complete){
        const progress=div().flex_none().h(4).mb(9).bg(t.border).rounded(2);
        if(done)progress.child(div().h(4).w((100*done/tasks.length)+'%').rounded(2).bg(confirm||state==='blocked'?t.ansi3:accent));
        root.child(progress);
      }
      const summaryTasks=complete?[chosen||plan[0]]:plan;
      const height=projected?29:30;
      const list=v_flex().id('timeline-tasks').flex_none().h(height*Math.min(summaryTasks.length,s.allTasks?6:3)).overflow_y_scrollbar().mode('hover').track_scroll(s.tasks);
      for(const task of summaryTasks){
        const no=number(task.id);
        const item=row().h(height-2).mb(2).px(8);
        if(projected){
          const [mark,color]=isDone(task)?['✓',t.ansi2]:isRunning(task)?['●',accent]:
            attention(task)?['!',t.ansi3]:task.status==='waiting'?['◷',muted]:['○',muted];
          const ink=attention(task)?t.ansi3:isRunning(task)||task===chosen?accent:muted;
          item.child(label(mark,color).w(14)).child(label(no,ink).text_size(14).w(20))
            .child(one(task.title,ink).text_size(14)
              .when(isRunning(task)||waitingForUser(task),e=>e.font_semibold())
              .tooltip([task.caption||names[task.status],taskHint(task)].filter(Boolean).join('\n')));
        }else{
          item.child(label(no,task===chosen?accent:muted).w(26).font_semibold())
            .child(one(task.title).tooltip(taskHint(task))).child(small(task.caption||(isDone(task)?'完成':isRunning(task)?'进行中':names[task.status]||''),attention(task)?t.ansi3:muted));
        }
        list.child(taskRow(item,task,task===chosen,()=>{back();if(task===chosen)clear();else focus(task.id);}));
      }
      root.child(v_flex().flex_none().mx(-8).child(list)).child(div().flex_none().h(projected?14:plan.length===2?26:16));
    }
    root.child(line());
  }
  if(selected&&draft){
    const n=selected;
    const thread=feed.thread?.id===s.node?feed.thread:null;
    const detail=scroll(s.detail).gap(12).mx(-8).px(8);
    if(projected){
      root.child(row().h(52).child(button('back-top',s.periodOpen?'‹ 返回摘要':'‹ 返回成果',back)).child(space()).child(small('工作来源')));
    }else root.child(row().h(45).child(label('工作来源').font_semibold().text_size(13))).child(divider());
    detail.child(row().h(34).child(one('公开进展原文',t.ansi6)).child(small(time(n.at))));
    const references=local(n)?n.task_ids.map(number).filter(Boolean).join('  '):'';
    if(projected){
      detail.child(label(n.title).text_size(16).font_semibold());
      if(references)detail.child(small('关联任务  '+references,accent));
    }else if(references)detail.child(small(references,accent));
    const proof=projected?v_flex().flex_none().gap(12).py(10).child(divider()):marked(v_flex().flex_none().gap(10).py(14),t.ansi3);
    if(projected&&n.metric)proof.child(label(n.metric).font_semibold().text_size(14));
    if(!projected)proof.child(label(n.title).font_semibold());
    for(const text of new Set([detailOf(n),n.metric,n.verification,n.evidence]))if(text&&text!==n.title&&(!projected||text!==n.metric))proof.child(label(text,muted));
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
      detail.child(v_flex().flex_none().p(10).border_1().border_color(t.border).rounded(5).child(Input.new(draft)))
        .child(button('ask','追问 ↑',cx=>{if(!thread?.busy)submit(s.node,'ask',draft.value(),cx);}));
    }
    if(projected&&!s.periodOpen)detail.child(button('back-work','回到这条工作  ↑',back));
    if(s.notice||thread?.error)detail.child(small(thread?.error||s.notice));
    root.child(detail).child(line()).child(row().h(41).child(button('back','‹ 返回',back)).child(space())
      .child(button('quote','引用 ↗',cx=>quoteNode(n.id,cx))));
    return finish();
  }
  const footer=()=>{
    const bottom=root.child(line());

    if(s.periodOpen){
      const bar=row().h(32);
      for(const m of [15,60,240])bar.child(segment('period'+m,m===15?'15 分钟':m/60+' 小时',m===period,()=>switchPeriod(m)));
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
      return bottom.child(nav.child(button('return-live','‹ 返回',()=>{
        if(s.allSources){s.allSources=false;return;}
        if(s.parents?.length){Object.assign(s,s.parents.pop());return;}
        if(s.inlineReport){s.inlineReport=null;return;}
        s.periodOpen=false;
        if(s.frozen==null&&feed.current!==live.current)s.frozen=feed.revision;
        s.restoreAt=feed.nodes.find(n=>n.id===s.selected)?.at;
      })));
    }

    if(projected&&!historical){
      const filter=chosen?button('clear-footer',chosen.title+'  ×',clear):tasks.length?button('filter','全部工作  ⌄',picker):small('全部工作');
      bottom.child(row().h(43).child(filter.text_size(13).px(0).flex_1().min_w(0).truncate().text_color(muted).when(!!chosen,e=>e.tooltip(chosen.title))).child(reportButton().text_size(13).px(0)));
      return bottom;
    }
    const name=historical?'返回当前 ↑':chosen?'查看最新匹配 ↑':unseen?'查看更新 ↑':'回到最新 ↑';
    return bottom.child(row().h(41).child(button('now',name,()=>historical?choose(live.current):now()).px(0)).child(space()).child(reportButton()));
  };
  const projectedRows=new Map(feed.projection?.map(e=>[e.id,e]));
  const badge=n=>{
    const entry=projectedRows.get(n.id);
    if(entry)return (entry.labels||[]).join(' / ')||entry.origin||'';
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
  const summaryRow=r=>{
    const open=s.inlineReport===r.id;
    const card=marked(v_flex().flex_none().gap(6).py(7),t.ansi5);
    const title=open?(s.raw?r.text:r.progress?.[0]||r.text)||preview(r):preview(r);
    const heading=v_flex().flex_none().gap(5);
    heading.child(row().h(20).child(small('摘要',t.ansi5).w(38).font_semibold())
      .child(one(time(r.start)+' – '+time(r.end),t.ansi5).font_semibold().tooltip(interval(r))).child(small(open?'收起 ⌃':'展开 ⌄',accent)));
    const text=label(open&&!s.raw?reportText(title):title).ml(44);
    heading.child(open&&s.raw?text:text.font_semibold());
    card.child(choice(heading,'summary-'+r.id,open,()=>{
      s.anchor=covers(r)?stamp:mid(r);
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
      if(conclusion(r))actions.child(space()).child(button('quote-summary-'+r.id,'引用 ↗',cx=>quoteNode(r.id,cx)));
      card.child(actions);
      if(s.allSources)for(const id of ids){
        const n=sourceNode(id);
        if(!n){card.child(small('来源已移出历史').pl(44));continue;}
        card.child(row().pl(40).child(button('summary-source-'+r.id+'-'+id,time(n.at)+'  '+n.title,cx=>openNode(id,cx,true)).flex_1().min_w(0).truncate().tooltip(n.title))
          .child(button('summary-quote-'+r.id+'-'+id,'引用 ↗',cx=>{
            quoteNode(id,cx);
          })));
      }
      if(s.allSources)for(const id of children){
        const child=reports.find(c=>c.id===id);
        card.child(child?button('child-'+id,time(child.start)+'–'+time(child.end)+'  '+preview(child)+' ›',()=>{
          const parents=[...(s.parents||[]),{inlineReport:r.id,minutes:period,anchor:stamp,raw:s.raw,allSources:s.allSources,journal:s.journal}];
          switchPeriod(child.minutes,child);s.parents=parents;s.inlineReport=id;
        }).ml(40).truncate().tooltip(reportText(conclusion(child))):small('子报告已移出历史').pl(44));
      }
      if(s.parents?.length)card.child(button('detail-back','‹ 上级摘要',()=>Object.assign(s,s.parents.pop())));
    }
    return card;
  };
  if(s.periodOpen){
    const rows=reports.filter(r=>r.minutes===period);
    const index=rows.findIndex(r=>r.id===s.jumpSummary);
    if(index>=0)s.journal.scroll_to_item(index);
    s.jumpSummary=null;
    const list=scroll(s.journal);
    for(const r of rows)list.child(summaryRow(r));
    root.child(list);
    footer();return finish();
  }
  const tools=row().h(projected?44:40).when(projected,e=>e.mx(-5).gap(0));
  if(!projected)tools.child(one('时间线').text_size(13).font_semibold());
  levels.forEach((key,i)=>{
    const tab=segment('level-'+key,['概览','标准','详细'][i],level===key,()=>{
      const positions=s.levelPositions??=new Map();
      positions.set(level,readingPosition(s));
      s.level=key;s.hovered=null;
      if(positions.has(key)){
        Object.assign(s,positions.get(key));
        return;
      }
      // GPUI exposes scroll geometry but no first-visible child index.
      const y=Math.abs(s.events.offset().y);
      let anchor=page.find(n=>n.id===s.selected);
      if(!anchor&&y>1&&page.length){
        const height=s.events.content_size()?.height;
        if(height>0)anchor=page[Math.min(page.length-1,Math.floor(y/height*page.length))];
      }
      s.events=ScrollHandle.new();
      if(projected)s.foldOverrides=s.expanded=null;
      if(anchor)s.levelAnchor=anchor;
    }).w(48).px(10);
    if(projected)tab.flex_1().h(30).py(0).rounded(6);
    tools.child(tab);
  });
  if(!projected)root.child(tools).child(divider());

  const work=new Map((mixed?feed.nodes:nodes).map(n=>[n.id,n]));
  const entries=feed.projection?.filter(e=>work.has(e.id))||[];
  const presentation=(n,entry)=>{
    const effective=n.status||entry?.display_status;
    const failed=effective==='failed'||entry?.attention==='failure';
    const alert=failed||attention({status:effective})||effective==='rolled_back'||entry?.attention==='action';
    const doneRow=!alert&&(effective==='completed'||(!effective&&(entry?.delivery?.deployment==='deployed'||entry?.attention==='recovery')));
    const shape=failed?'failed':alert?'waiting':isRunning(n)?'active':doneRow?'done':'ring';
    const color=failed?t.ansi1:alert?t.ansi3:isRunning(n)?accent:doneRow?t.ansi6:muted;
    const warning=failed?'失败':effective==='rolled_back'?'已回滚':attention({status:effective})?names[effective]:'待确认';
    return {effective,alert,doneRow,shape,color,warning};
  };
  const visible=entries.filter(e=>chosen||levels.indexOf(e.level)<=levels.indexOf(level));
  if(!visible.length&&level==='overview'){
    const fallback=entries.find(e=>e.level==='standard');
    if(fallback)visible.push(fallback);
  }
  const records=projected?visible.map(e=>work.get(e.id)):nodes.concat(others).sort((a,b)=>b.at-a.at||(b.seq??0)-(a.seq??0));
  if(s.levelAnchor||s.restoreAt!=null){
    if(s.levelAnchor||!records.some(n=>n.id===s.selected)){
      const at=s.levelAnchor?.at??s.restoreAt;
      const distance=n=>Math.abs(n.at-at);
      const nearest=records.find(n=>n.id===s.levelAnchor?.id)||records.reduce((a,n)=>!a||distance(n)<distance(a)?n:a,null);
      if(s.expanded!==nearest?.id)s.expanded=null;
      s.selected=nearest?.id;
      const index=records.indexOf(nearest);
      if(index>=0){s.limit=Math.max(s.limit,index+1);s.events.scroll_to_item(index);}
    }
    s.levelAnchor=s.restoreAt=null;
  }
  const page=records.slice(0,s.limit||30);
  const delivery=!historical&&entries.find(e=>local(work.get(e.id))&&work.get(e.id).kind==='result')?.delivery;
  if(projected){
    const rail=(color,more,shape='ring')=>{
      const line=div().absolute().left(8).top(0).bottom(0).w(10);
      if(more)line.child(div().absolute().left(4).top(10).bottom(-10).w(1).bg(t.border));
      if(shape==='failed'||shape==='waiting')return line.child(label(shape==='failed'?'⊗':'◆',color).absolute().top(0).left(-2).text_size(14));
      if(shape==='active')line.child(div().absolute().left(-4).top(2).size(18).rounded(9).bg(color).opacity(.18));
      const dot=div().absolute().top(6).size(10).rounded(5).bg(color);
      if(shape==='ring')dot.child(div().absolute().top(2).left(2).size(6).rounded(3).bg(t.surface));
      return line.child(dot);
    };
    if(s.taskPicker){
      root.child(row().h(56).child(one('按任务筛选').text_size(15).font_semibold()).child(button('cancel-filter','取消',picker)));
      const plan=scroll(s.tasks).id('timeline-tasks').gap(2);
      const {target,count,node:n}=taskPreview(taskView,s.previewTask,work,mixed);
      for(const task of tasks){
        const active=target===task;
        const item=row().px(8).h(36).child(small(number(task.id),active?accent:muted).w(24))
          .child(one(task.title,active?accent:t.foreground).text_size(13).tooltip(taskHint(task)))
          .child(small(isDone(task)?'✓':task.caption||names[task.status]||'',isDone(task)?t.ansi6:attention(task)?t.ansi3:muted));
        plan.child(taskRow(item,task,active,()=>previewTask(task.id)));
      }
      const pane=v_flex().flex_none().gap(10).py(16).max_h('50%').overflow_y_scrollbar().mode('hover');
      pane.child(small('关联 '+count+' 项工作'));
      if(n){
        const entry=projectedRows.get(n.id);
        pane.child(label(time(n.at)+'    '+(entry.headline||n.title)).font_semibold().text_size(14));
        const summary=entry.summary||detailOf(n)||n.verification||n.metric;
        if(summary&&summary!==n.title)pane.child(label(summary,muted));
      }
      if(target)pane.child(button('apply-filter','只看此任务  →',()=>focus(target.id)));
      root.child(v_flex().min_h(0).flex_1().mx(-8).child(plan)).child(divider()).child(pane);
      footer();return finish();
    }
    const brief=s.brief,featured=brief?.important[0];
    const list=scroll(s.events).gap(0).pt(12);
    const titleBar=row().h(40);
    if(brief){
      titleBar.child(one('离开期间').text_size(15).font_semibold());
      if(brief.start!=null)titleBar.child(small(time(brief.start)+'  至  '+time(brief.end)));
      titleBar.child(button('catch-up','×',()=>s.brief=null).tooltip('关闭回顾'));
      const card=v_flex().flex_none().px(8).gap(6).pb(12);
      card.child(label(brief.count+' 项工作有变化').text_size(18).font_semibold());
      const view=featured&&presentation(featured,brief.entry);
      if(view?.alert)card.child(label(view.warning,view.color));
      else if(brief.action)card.child(label('需要你确认',t.ansi3));
      else if(view?.doneRow&&brief.count===1)card.child(label('已完成',t.ansi6));
      if(featured){
        const before=brief.before;
        if(before)card.child(v_flex().relative().ml(-8).pl(34).min_h(54).gap(3).child(rail(muted,true))
          .child(small('离开时  /  '+time(brief.start??before.at))).child(label(before.title,muted).text_size(14)));
        const step=v_flex().relative().ml(-8).pl(34).gap(4).child(rail(view.color,false,view.shape))
          .child(label('现在  /  '+time(featured.at),view.color)).child(label(brief.headline||featured.title).text_size(15).font_semibold());
        for(const text of new Set([brief.delivery,brief.summary||detailOf(featured)]))if(text&&text!==(brief.headline||featured.title))step.child(label(text,muted).text_size(13));
        step.child(button('changes','定位到这项工作  ↓',cx=>{
          const needed=Math.max(levels.indexOf(level),levels.indexOf(projectedRows.get(featured.id)?.level));
          const rows=entries.filter(e=>chosen||levels.indexOf(e.level)<=needed);
          const index=rows.findIndex(e=>e.id===featured.id);
          s.brief=null;if(index<0)return;
          s.level=levels[needed];s.limit=Math.max(s.limit||30,index+1);
          s.selected=s.expanded=featured.id;(s.foldOverrides??=new Map()).set(featured.id,true);
          s.events=ScrollHandle.new();s.events.scroll_to_item(index);animate(featured.id,cx);
        }).px(0));
        card.child(step);
      }
      list.child(card).child(divider().mx(8));
    }else if(chosen){
      titleBar.child(one(number(chosen.id)+'  '+chosen.title,accent).font_semibold().tooltip(chosen.title))
        .child(button('clear','清除筛选 ×',clear));
    }
    root.child(brief||chosen?titleBar:tools);
    if(s.frozen!=null&&(unseen||live.revision!==s.frozen||historical||!s.temporaryFreeze)){
      root.child(row().h(34).px(8).mb(8).child(one(unseen?'有 '+unseen+' 项更新':'回看',accent))
        .child(button('updates','回到最新  ↑',now)));
    }
    const rows=page.filter(n=>!featured||n.id!==featured.id||n.seq!==featured.seq||projectedRows.get(n.id)?.headline!==brief.headline);
    const release=entries.find(e=>local(work.get(e.id))&&work.get(e.id).kind==='result');
    for(const [i,n] of rows.entries()){
      const main=!brief&&i===0;
      const entry=projectedRows.get(n.id);
      const open=s.foldOverrides?.get(n.id)??(s.expanded===n.id||level==='detail'||main&&(level==='standard'||!!chosen));
      const hot=s.hovered===n.id;
      const toggle=cx=>{
        s.selected=n.id;s.expanded=open?null:n.id;
        (s.foldOverrides??=new Map()).set(n.id,!open);
        if(!open)animate(n.id,cx);
      };
      const block=v_flex().flex_none();
      // Keep headings inside the work item so scroll indices stay stable.
      const previous=rows[i-1]||featured;
      const crossed=previous&&new Date(previous.at*1000).toDateString()!==new Date(n.at*1000).toDateString();
      const section=crossed?day(n.at):i===(brief?0:1)?brief?'其他工作':'较早的工作':'';
      if(section)block.child(label(section,muted).text_size(12).font_semibold().pt(10).pb(12).pl(8));
      const down=s.pressed===n.id;
      const lit=open||hot||down;
      const {effective,alert,doneRow,shape,color,warning}=presentation(n,entry);
      // Each row draws its own halves so differing node heights never leave a gap.
      const next=rows[i+1];
      const connects=next&&new Date(next.at*1000).toDateString()===new Date(n.at*1000).toDateString();
      const track=rail(color,false,shape);
      const glow=(el,key,opacity)=>motion(el.id('work-'+key+'-'+n.id).bg(alert||doneRow?color:accent).opacity(lit?opacity:0),'opacity',down?70:120);
      track.child(glow(div().absolute().left(4).top(0).bottom(0).w(2),'line',down ? 1 : open ? .65 : .35));
      track.child(glow(div().absolute().left(-4).top(2).size(18).rounded(9),'halo',down ? .36:.18));
      track.child(glow(div().absolute().top(6).size(10).rounded(5),'dot',alert?0:1));
      const compact=level==='overview'&&!main&&!alert&&!isRunning(n)&&!open;
      const card=v_flex().relative().flex_none().gap(4).pl(32).pr(8).pb(10).min_h(compact?44:54).rounded(6).when(hot||down,e=>e.bg(t.hover));
      const meta=row().h(20).child(label(time(n.at),main||alert?color:lit?accent:muted).text_size(12).when(compact,e=>e.w(44)).when(main,e=>e.font_semibold()).tooltip(day(n.at)+' '+time(n.at)));
      const parts=deliveryParts(!brief&&release?.id===n.id?delivery:null);
      const status=alert?warning:parts.status||n.caption||names[effective];
      const shortTitle=level==='overview'&&!open&&entry.overview_title;
      const title=shortTitle||entry.headline||(entry.rank==null?checkTitle(n,n.title):n.title);
      // Keep short history rows aligned with the 44 px track. Longer conclusions wrap below the time.
      const inline=compact&&!parts.status&&!parts.scope&&[...title].length<=12;
      if(inline){
        meta.child(one(title).text_size(14).font_semibold()
          .when(!!shortTitle||[...title].length>10,e=>e.tooltip(entry.headline||n.title)));
        meta.h(42);
        track.top(10);card.pb(2);
      }
      else if(status)meta.child(one(status,alert?color:parts.status?parts.status==='已部署'?t.ansi6:t.ansi3:color).text_size(12).font_semibold().tooltip(status));
      else meta.child(space());
      const ids=n.task_ids.filter(id=>local(n)&&number(id));
      if(ids.length&&ids.length<=(inline?1:3)){
        for(const id of ids)meta.child(button('tag-'+n.id+'-'+id,number(id),()=>focus(id)).py(0).px(0));
      }else if(!inline&&badge(n))meta.child(small(badge(n)).max_w(80).truncate().tooltip(badge(n)));
      const quote=(visible=true)=>quoteIcon(n.id,cx=>quoteNode(n.id,cx),visible);
      if(!open)meta.child(quote(hot));
      const arrow=label(open?'⌃':'›',lit?accent:muted).text_size(17).w(12).id('work-arrow-'+n.id).relative().left(down?3:hot&&!open?2:0);
      motion(arrow,'left',down?70:120);
      const summary=entry.summary||detailOf(n);
      if(inline)meta.child(arrow);
      const body=v_flex().flex_none().gap(main?4:2).child(meta);
      if(!inline)body.child(row().items_start().child(label(title,alert?color:t.foreground).text_size(main?16:14).when(compact||!!shortTitle,e=>e.tooltip(entry.headline||n.title)).font_semibold().flex_1().min_w(0))
        .child(arrow));
      const shown=new Set([title,status]);
      if(alert&&parts.status&&!shown.has(parts.status)){
        body.child(small(parts.status));shown.add(parts.status);
      }
      if(!compact&&summary&&!shown.has(summary)&&summary!==parts.text){
        body.child(label(summary,muted).text_size(13));shown.add(summary);
      }
      if(parts.scope&&!shown.has(parts.scope)&&title!==parts.text){
        body.child(label(parts.scope,muted).text_size(12));shown.add(parts.scope);
      }
      const center=inline?21:11;
      if(!main&&!section)card.child(div().absolute().left(12).top(0).h(center).w(1).bg(t.border));
      if(!main&&connects)card.child(div().absolute().left(12).top(center).bottom(0).w(1).bg(t.border));
      card.child(track).child(motion(click(body,n.id,toggle,false).opacity(down ? .72:1),'opacity',down?70:120));
      if(open){
        const start=s.reveal?.key===n.id;
        const proof=v_flex().id('proof-body-'+n.id).relative().flex_none().gap(5).pt(2).top(start?8:0).opacity(start ? .2:1);
        motion(motion(proof,'top',160),'opacity',160);
        proof.child(divider());
        if(n.history?.length)proof.child(small('变更记录').font_semibold());
        for(const v of n.history||[]){
          proof.child(row().items_start().child(small(time(v.at)).w(48)).child(label(v.title,muted).flex_1().text_size(13)));
          if(detailOf(v)&&detailOf(v)!==v.title)proof.child(small(detailOf(v)).pl(54));
        }
        if(n.history?.length||!shown.has(n.title))proof.child(row().items_start().child(small(time(n.at)).w(48)).child(label(n.title,alert||doneRow?color:t.foreground).flex_1().text_size(13)));
        shown.add(n.title);
        for(const [name,text] of [['详情',detailOf(n)],['指标',n.metric],['验证',n.verification],['依据',n.evidence]]){
          if(!text||shown.has(text)||text===parts.text)continue;
          shown.add(text);
          proof.child(small(name).font_semibold()).child(label(text).text_size(13));
        }
        proof.child(row().child(button('toggle-'+n.id,'收起 ↑',toggle)).child(space()).child(button('proof-'+n.id,'查看来源',cx=>openNode(n.id,cx))).child(space()).child(quote()));
        card.child(proof);
      }
      card.on_hover((over,cx)=>{
        if(over)s.hovered=n.id;else if(s.hovered===n.id)s.hovered=null;
        cx.notify();
      });
      list.child(block.child(insert(card,n)));
    }
    if(!page.length&&!brief)list.child(small(chosen?'此任务暂无关联进展':entries.length?'此档位暂无进展，切换到详细查看':'当前目标还没有公开进展').p(14));
    if(records.length>s.limit)list.child(button('more','更多进展',()=>s.limit+=30));
    if(chosen)list.child(small('仅 '+records.length+' 项关联工作').p(12)).child(button('all-work','查看全部工作 ↑',clear));
    root.child(v_flex().flex_1().min_h(0).mx(-8).child(list));
    footer();return finish();
  }
  if(chosen)root.child(row().h(34).child(one('仅任务 '+number(chosen.id)+' · '+records.length+' 项',t.ansi3)).child(button('clear','清除筛选 ×',clear).text_color(muted)));
  if(s.frozen!=null){
    const anchor=records.find(n=>n.id===s.selected)||records[0];
    root.child(row().h(34).child(one('回看'+(anchor?' · '+time(anchor.at):''),t.ansi3)).child(button('updates',unseen?unseen+' 项更新 ↑':'回到最新 ↑',now)));
  }else if(s.brief){
    const {count,important,start,end}=s.brief;
    const featured=important[0];
    const dismiss=()=>s.brief=null;
    if(featured){
      const card=v_flex().flex_none().gap(2).px(10).py(4);
      card.child(row().child(small('离开期间',accent)).child(small(start==null?'':time(start)+' – '+time(end))).child(space()).child(button('catch-up','×',dismiss).tooltip('关闭回顾')));
      const heading=s.brief.headline??featured.title,description=s.brief.summary??detailOf(featured);
      card.child(label(s.brief.delivery||heading).text_size(13).font_semibold());
      if(!s.brief.delivery&&!page.some(n=>n.id===featured.id)&&description&&description!==heading)
        card.child(label(description,t.ansi3).text_size(12));
      card.child(row().child(button('changes','查看变化 ↓',()=>{
        const needed=Math.max(levels.indexOf(level),levels.indexOf(projectedRows.get(featured.id)?.level));
        const index=records.findIndex(e=>e.id===featured.id);
        dismiss();
        if(index<0)return;
        s.level=levels[needed];s.limit=Math.max(s.limit||30,index+1);
        s.selected=s.expanded=featured.id;s.events.scroll_to_item(index);
      })).child(space()).child(small(start==null||end-start<60?count+' 项':Math.floor((end-start)/60)+' 分钟')));
      root.child(card);
    }else root.child(button('catch-up','新增 '+count+' 条 ↑',dismiss));
  }else if(delivery){
    const {scope,status}=deliveryParts(delivery);
    const bar=row().py(9).child(label(scope,t.ansi6).text_size(12).flex_1().min_w(0));
    if(status)bar.child(label(status,status==='已部署'?t.ansi6:t.ansi3).text_size(12));
    root.child(bar).child(line());
  }
  const list=scroll(s.events).gap(0);
  let previous;
  for(const n of page){
    const open=s.expanded===n.id;
    const hot=open||(s.selected??page[0]?.id)===n.id;
    const minute=Math.floor(n.at/60);
    const stamp=previous===minute?'':time(n.at);
    previous=minute;
    const card=v_flex().flex_none().gap(2).py(5).px(8);
    if(hot)marked(card,accent);
    else card.relative().child(div().absolute().left(8).right(8).bottom(0).h(1).bg(t.border));
    const left=small(stamp,muted);
    const headline=row().items_start().child(left.w(38).flex_none().tooltip(day(n.at)+' '+time(n.at)));
    const title=open?n.title:checkTitle(n,n.title);
    const caption=label(title,attention(n)?t.ansi3:t.foreground).text_size(13).font_semibold().flex_1().min_w(0);
    headline.child(caption);
    const tag=badge(n);
    const ids=n.task_ids.filter(id=>local(n)&&number(id));
    if(tag||ids.length){
      if(ids.length&&ids.length<=3){
        for(const id of ids)headline.child(button('tag-'+n.id+'-'+id,number(id),()=>followTag(id)).py(0).px(0));
      }else headline.child(small(tag,ids.length?accent:t.ansi6).max_w(75).truncate().tooltip(tag));
    }
    if(!open)headline.child(quoteIcon(n.id,cx=>quoteNode(n.id,cx),s.hovered===n.id));
    headline.child(small(open?'⌃':'›',accent));
    const body=v_flex().flex_none().gap(2).child(headline);
    const facts=new Set(open?[detailOf(n),n.metric,n.verification,n.evidence]:[detailOf(n)]);
    for(const text of facts){
      if(!text||text===title)continue;
      const fact=label(text,text===n.verification?t.ansi3:muted).ml(44).text_size(12);
      body.child(fact);
    }
    if(open||level==='detail'){
      for(const v of (n.history||[]).slice().reverse()){
        body.child(row().pl(44).child(div().size(6).bg(accent)).child(small(time(v.at))).child(label(v.title).flex_1()));
        if(open&&detailOf(v))body.child(small(detailOf(v)).pl(56));
      }
    }
    const toggle=()=>{s.selected=n.id;s.expanded=open?null:n.id;};
    card.child(click(body,n.id,toggle,false));
    if(open){
      const actions=row().pl(40).child(button('toggle-'+n.id,'收起',toggle));
      actions.child(button('proof-'+n.id,'查看来源',cx=>openNode(n.id,cx)));
      actions.child(space()).child(quoteIcon(n.id,cx=>quoteNode(n.id,cx)));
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
  footer();return finish();
}
