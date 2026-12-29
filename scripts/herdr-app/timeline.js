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
  const [first,second]=(r.text||'').trim().split(/(?<=[。！？\n])/).map(x=>x.trim()).filter(Boolean);
  const legacy=second&&/^目标[：是]/.test(first)?second:first;
  const chars=[...(r.progress?.[0]||legacy||'查看原文')];
  if(chars.length<=32)return chars.join('');
  const head=chars.slice(0,32).join('');
  const cut=Math.max(head.lastIndexOf('，'),head.lastIndexOf('；'));
  return (cut>=12?head.slice(0,cut):head)+'…';
}
const names = {completed:'已完成',failed:'失败',cancelled:'已取消',waiting:'等待',blocked:'依赖中',needs_user:'需要你',needs_review:'待确认',pending:'待开始',in_progress:'执行中'};
const pad=n=>String(n).padStart(2,'0');
const waitingForUser=t=>['needs_user','needs_review'].includes(t.status);
const isRunning=t=>t.status==='in_progress';
const isDone=t=>t.status==='completed';
const sessionName=x=>(x||'').replace(/^session_([^_]+)_.+$/,'$1');
const relevant=n=>!['task','delegation'].includes(n.kind);
const measuredPair=n=>{
  const text=[n.metric,n.detail].filter(Boolean).join(' ');
  const match=text.match(/目标\s*[:：]?\s*(\d+(?:\.\d+)?)\s*([a-zA-Z%]+).*?实测\s*[:：]?\s*(\d+(?:\.\d+)?)\s*\2/);
  return match?[match[1],match[3],match[2]]:null;
};
// Results written before structured acceptance rows use a few common forms.
// Preserve unmatched prose verbatim and never infer a pass from a count.
function acceptanceRows(n){
  const rows=[];
  const add=(name,value,passed=false)=>rows.push({name,value,passed});
  if(!n)return rows;
  const request=n.title.match(/^请(试用|确认|检查)(.+)$/);
  for(const clause of (n.detail||'').split(/[，。\n]/).filter(Boolean)){
    const check=clause.match(/^([^未不否]{1,16})已通过$/);
    if(check)add(check[1],'已通过',true);
    else if(/^可选[^：]+：.+/.test(clause))add(clause.slice(0,clause.indexOf('：')),clause.slice(clause.indexOf('：')+1).trim());
    else if(clause.startsWith('可选')&&request)add('可选项',clause.slice(2).trim());
    else add('说明',clause);
  }
  if(request)rows.splice(Math.min(1,rows.length),0,{name:request[2],value:'请'+request[1]});
  for(const metric of (n.metric||'').split(/[，\n]/).filter(Boolean)){
    const count=metric.match(/^(\d+)\s*(项|个)\s*(.+?)(通过)?$/);
    if(count&&count[3]==='通过')add('指标',metric,true);
    else if(count&&!/未|不|失败|没有/.test(count[3])&&/^[\p{L}]+$/u.test(count[3]))add(count[3],count[1]+' '+count[2]+(count[4]?'通过':''),!!count[4]);
    else add(metric.includes('→')?'变化':'指标',metric);
  }
  if(!rows.length&&n.title!=='待确认')add('成果',n.title);
  return rows;
}
// Completion fixes the task count. Keep later assignments and local Todo
// updates in raw history, including explicit references to previous work.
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
// Compact the delivery caption without inventing tasks or extra events.
function deliveryCaption(node,result){
  const [lead,...rest]=node.title.split('，');
  if(node.kind==='result')return [lead,[...rest,node.evidence].filter(Boolean).join(' · ')];
  const check=rest.length===1&&rest[0].match(/^(\d+)\s*项(?:交互|定向|回归|测试|检查|验证)*通过$/);
  const checked=check&&result?.verification?.match(/^(\d+)\s*项通过/)?.[1]===check[1];
  return [checked?lead:node.title,node.detail||node.metric];
}
export function visibleNodes(feed, objective, task) {
  return feed.nodes.filter(n => n.objective_id === objective && (!task || n.task_ids.includes(task))).reverse();
}
// Keep user choices separate from the defaults of a particular view.
function activateGoal(s,id){
  s.views ||= new Map();
  if(s.activeGoal!=null){
    const {folded,phases,task,filter,allTracks}=s;
    s.views.set(s.activeGoal,{folded,phases,task,filter,allTracks});
  }
  Object.assign(s,{folded:undefined,phases:{},task:null,filter:0,allTracks:false},s.views.get(id));
  s.activeGoal=id;s.locate=null;s.limit=30;s.rawEvents=s.goalsOpen=false;s.frozen=null;s.past=null;s.laterOpen=false;
  if(!s.reports)s.node=null;
  s.tasks=ScrollHandle.new();s.events=ScrollHandle.new();
}
function planTasks(feed,goal){
  return (feed.projection?goal.tasks:visibleTasks(feed,goal)).filter(t=>t.status!=='cancelled');
}
export function prepareTimeline(s,feed,cx){
  // Reopen on the current objective, preserving explicit detail and report navigation.
  if(feed && s.goal && (s.goal===feed.current || !feed.objectives.some(o=>o.id===s.goal) || (s.away&&!s.node&&!s.reports)))s.goal=null;
  if(feed && s.readingFeed && s.events && !s.goal && s.frozen==null && Math.abs(s.events.offset().y)>1){
    s.frozen=s.lastRevision;
  }
  const id=s.goal||(s.frozen!=null?s.readingFeed?.current:feed?.current);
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
  if(!s.events||s.activeGoal!==id)activateGoal(s,id);
  if(feed&&s.frozen==null)s.readingFeed={...feed,nodes:feed.nodes.slice(),reports:feed.reports?.slice(),projection:feed.projection?.slice()};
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
  const prefix='follow-up:'+goal?.id;
  const followUp=feed.objectives.find(o=>o.title==='后续计划'&&o.id.startsWith(prefix)&&/^_*$/.test(o.id.slice(prefix.length)));
  const later=followUp?planTasks(feed,followUp):goal?.tasks?.filter(t=>!isDone(t)&&t.status!=='cancelled'&&!tasks.includes(t))||[];
  if (!tasks.some(x=>x.id===s.task)) s.task=null;
  const nodes=visibleNodes(feed,goal?.id,s.task);
  const mixed=!s.goal&&!s.task;
  const projected=Array.isArray(feed.projection)&&!s.rawEvents;
  const levels=['overview','standard','detail'];
  const level=s.level??'standard';
  const local=n=>n.objective_id===goal?.id;
  const others=mixed&&!projected?feed.nodes.filter(n=>!local(n)&&(s.rawEvents||relevant(n)||n.kind==='delegation')).reverse():[];
  const frozenReports=s.frozen!=null&&mixed&&!s.filter&&!s.rawEvents?new Set((feed.reports||[]).map(r=>r.id)):null;
  const unseenSummaries=frozenReports?(live.reports||[]).filter(r=>r.minutes===(s.minutes||15)&&!frozenReports.has(r.id)).length:0;
  const unseen=s.frozen==null?0:unseenSummaries+live.nodes.filter(n=>n.seq>s.frozen&&(local(n)?!s.task||n.task_ids.includes(s.task):mixed&&(s.rawEvents||relevant(n)||n.kind==='delegation'))).length;

  const historical=!!s.goal&&s.goal!==feed.current;
  const state=goal?.status;
  const review=state==='needs_review';
  const finished=state==='completed'||review;
  const showTasks=s.folded==null?!(review||historical&&finished):!s.folded;
  const chosen=tasks.find(x=>x.id===s.task);
  const waiting=tasks.find(waitingForUser);
  const phases=[...new Set(tasks.map(t=>t.phase||1))];
  const active=tasks.filter(t=>isRunning(t)||waitingForUser(t)||t.status==='waiting');
  const parallel=phases.length>1||active.filter(isRunning).length>1||tasks.length>6;
  const tracks=parallel||finished||historical||!tasks.length;
  const accent=t.ansi4, muted=t.muted;
  const label = (text,color=t.foreground)=>div().text_color(color).child(text);
  const row = ()=>h_flex().gap(6).items_center().flex_none();
  const tint=(color,alpha)=>color?.startsWith('#')?color.slice(0,7)+alpha:t.hover;
  const selectedBg=tint(accent,'26');
  const divider=()=>div().flex_none().h(1).bg(t.border);
  const detailOf=n=>n.kind==='delegation'?(n.detail||'').replace(/^session_([^_]+)_.+$/,'$1'):n.detail;
  const attention=n=>['failed','needs_user','blocked','needs_review'].includes(n.status);
  const outcome=(copy,n)=>{
    if(n.metric){
      const pair=n.metric.split(/\s*→\s*/);
      if(pair.length===2)copy.child(row().gap(10).child(label(pair[0],muted).text_size(17).font_semibold()).child(label('→',muted)).child(label(pair[1],t.done).text_size(17).font_semibold()));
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
    .opacity(s.pressed===id ? .72 : 1)
    .when(!s.reduce,e=>motion(e,'opacity',s.pressed===id?70:120))
    .on_click((_,cx)=>{cx.stop_propagation();fn(cx);cx.notify();});
  const button=(id,name,fn)=>click(label(name,accent).px(4).py(4).text_size(12),id,fn);
  const glyph=(name,color)=>svg('mods/jcode-panel/'+name+'.svg').size(14).flex_none().text_color(color);
  const status = st => {
    const [name,color] = ({completed:['done',t.done],in_progress:['active',accent],waiting:['wait',t.ansi3],blocked:['wait',t.ansi3],needs_user:['warn',t.ansi3],needs_review:['warn',t.ansi3],failed:['fail',t.ansi1],pending:['pending',muted]})[st] || ['event',muted];
    return glyph(name,color);
  };
  const frame=v_flex().flex_1().min_h(0);
  const root=v_flex().flex_1().min_h(0).gap(6).py(6).mx(7);
  const entering=!!(s.node||s.report||s.settings);
  motion(root.id('timeline-page').relative().left(entering?2:0),'left',entering?160:120);
  const scroll=handle=>v_flex().flex_1().min_h(0).gap(5).overflow_y_scrollbar().mode('hover').track_scroll(handle);
  const insert=(el,n)=>motion(el.id('arrival-'+n.id).opacity(!s.reduce&&s.arrivals?.has(n.id) ? .36 : 1),'opacity',180);
  const sourceNode=id=>feed.sources===undefined?feed.nodes.find(n=>n.id===id):feed.sources?.[id];
  const openNode=(id,cx,source=false)=>{
    s.fromSource=source;
    s.proof=false;s.node=id;s.detail=ScrollHandle.new();
    s.drafts ||= new Map();
    if(!s.drafts.has(id))s.drafts.set(id,InputState.new({placeholder:'追问或补充要求'}));
    submit(id,'open','',cx);
  };
  const resetHistory=()=>{s.events=ScrollHandle.new();s.frozen=null;s.limit=30;};
  const choose=id=>{s.goal=id===feed.current?null:id;activateGoal(s,id);};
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
  const one=(text,color)=>label(text,color).flex_1().min_w(0).truncate();
  const number=id=>{const i=tasks.findIndex(task=>task.id===id);return i<0?'':pad(i+1);};
  const small=(text,color=muted)=>label(text,color).text_size(11);
  const detailButton=(n,id,name)=>button(id,name,cx=>openNode(n.id,cx));
  const selected=s.node&&(s.fromSource?sourceNode(s.node):feed.nodes.find(n=>n.id===s.node));
  if (selected) {
    const n=selected;
    const draft=s.drafts.get(n.id);
    const send=(action,cx)=>submit(n.id,action,draft.value(),cx);
    const thread=feed.thread?.id===n.id?feed.thread:null;
    const origin=feed.objectives.find(o=>o.id===n.objective_id);
    const sourceTasks=!origin?[]:origin!==goal?planTasks(feed,origin):tasks;
    const task=sourceTasks.find(x=>n.task_ids.includes(x.id));
    const back=()=>{s.node=null;s.notice='';s.proof=false;};
    const icon=feed.label?.split(' ')[0];
    const identity=icon&&icon!==feed.label?icon+'  ':'';
    const taskNo=task?pad(sourceTasks.indexOf(task)+1)+'  ':'';
    const composing=s.quoteDraft===draft;
    const cancel=()=>{s.quoteDraft=s.quoteScroll=null;};
    const header=row().h(36).pt(6);
    root.py(0).left(0);
    if(composing){
      header.child(one(identity+'补充要求').font_semibold()).child(small('引用节点',accent));
      return root.child(header).child(divider())
        .child(scroll(s.quoteScroll).gap(18).pt(14)
          .child(label(taskNo+n.title+' · '+time(n.at),accent).text_size(12))
          .child(v_flex().flex_none().mx(-6).p(12).gap(20).rounded(5).bg(selectedBg).child(Input.new(draft))
            .child(row().child(one('保留原草稿',muted).text_size(11)).child(button('confirm-quote','引用到输入栏 ↗',cx=>{
              if(!s.busy&&!checking()&&panel.id===current()?.address&&session){send('quote',cx);cancel();}
            }))))
          .child(small('追加引用和补充要求，可继续编辑。')))
        .child(divider()).child(row().h(30).child(one('不会自动发送',muted).text_size(11)).child(button('cancel-quote','取消',cancel)));
    }
    root.child(header.child(button('back','‹',back).text_size(19).text_color(t.foreground)).child(one(identity+'节点讨论').font_semibold().text_size(14)).child(small(time(n.at),accent))).child(divider());
    const detail=scroll(s.detail).gap(16).py(10);
    if(task)detail.child(label(taskNo+task.title).text_size(15).font_semibold());
    detail.child(row().gap(4).child(status(n.status)).child(one(n.title,attention(n)?t.ansi1:t.foreground).font_semibold().tooltip(n.title)).child(button('source',s.proof?'收起详情':n.evidence||n.verification?'查看证据':'查看详情',()=>s.proof=!s.proof).text_size(11)));
    if(n.detail||n.evidence||n.metric||n.verification||s.proof){
      const proof=motion(v_flex().id('node-evidence').flex_none(),'height',180).mx(-6).gap(9).bg(t.hover).rounded(5).p(10);
      if(s.proof)outcome(proof.child(label(n.title)),n);
      else{
        proof.child(label('›  证据   '+(n.evidence||n.verification||names[n.status]||'节点记录')).truncate());
        if(n.metric||n.detail)proof.child(small(n.metric||detailOf(n)).truncate());
      }
      detail.child(click(proof,'proof',()=>s.proof=!s.proof));
    }
    if(level==='detail'&&n.history?.length){
      detail.child(small('历史版本 · '+n.history.length));
      for(const version of n.history){
        detail.child(small(day(version.at)+' '+time(version.at))).child(label(version.title));
        outcome(detail,version);
      }
    }
    detail.child(divider()).child(row().child(one('讨论 '+(thread?.comments?.length||0)).font_semibold()).child(small('仅此节点',accent)));
    for(const c of thread?.comments||[]){
      const user=c.role==='user';
      const line=row().child(one(user?'你':feed.label?.slice(identity.length?icon.length+1:0)||'助手',user?accent:t.ansi3));
      if(typeof c.at==='number')line.child(small(time(c.at)));
      detail.child(v_flex().flex_none().gap(12).py(6).child(line).child(label(c.text)));
    }
    if(thread?.comments?.length&&(n.evidence||n.verification||n.detail)){
      detail.child(button('reference','查看节点依据  ·  '+time(n.at)+'  '+n.title+' ↗',()=>{s.proof=true;s.detail.scroll_to_item(0);}).truncate());
    }
    root.child(detail).child(divider()).child(small('在这里追问，或将补充要求带回主对话。').py(10));
    const message=thread?.error || (thread?.busy?'正在回答…':s.notice==='正在请求讨论'&&thread?.comments?.length?'':s.notice);
    const notice=motion(div().id('timeline-notice').flex_none().overflow_hidden().h(message?22:0),'height',180);
    if(message)notice.child(small(message).truncate());
    const composer=v_flex().flex_none().mx(-6).rounded(5).p(12).gap(14).bg(t.hover).child(Input.new(draft));
    if(message)composer.child(notice);
    root.child(composer.child(row().child(button('quote','引用到输入栏 ↗',()=>{s.quoteDraft=draft;s.quoteScroll=ScrollHandle.new();}))
      .child(div().flex_1()).child(button('ask','追问 ↑',cx=>{if(!thread?.busy)send('ask',cx);}).text_color(thread?.busy?muted:accent))));
    return root.child(div().flex_none().h(40)).child(divider()).child(row().h(38).child(one(time(n.at)+' · '+(n.status==='failed'?'异常节点':names[n.status]||'节点'),muted).text_size(11)).child(button('return-node',s.reports?'返回报告 ↩':'返回原事件 ↩',back).text_size(11)));
  }
  if(s.reports){
    const reports=feed.reports||[], minutes=s.minutes||15;
    const icon=feed.label?.split(' ')[0];
    const identity=icon&&icon!==feed.label?icon+'  ':'';
    root.py(0).left(0);
    const nav=(name,action)=>row().h(36).pt(6).child(button('return','‹',action).text_size(19).text_color(t.foreground)).child(label(name).flex_1().font_semibold());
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
      const back=()=>{const prev=s.stack.pop();s.report=prev?.id;s.reader=prev?.scroll;s.raw=prev?.raw;s.allSources=prev?.expanded;};
      root.child(nav(identity+'报告详情',back).child(label(time(report.start)+' – '+time(report.end),accent).text_size(12))).child(divider());
      const body=scroll(s.reader).gap(14).pt(14);
      if(report.progress?.length){
        body.child(label(report.progress[0]).text_size(13).font_semibold());
        for(const [name,items] of [['进展',report.progress.slice(1)],['覆盖范围',report.uncertainties],['需要你',report.userActions],['下一步',report.next]]){
          if(!items?.length)continue;
          if(name==='覆盖范围')body.child(divider());
          if(name!=='进展')body.child(label(name,name==='下一步'?accent:t.ansi3).text_size(12));
          for(const item of items)body.child(label(item).text_size(12));
        }
      }else body.child(label(report.text));
      const ids=new Set(report.nodeIds||[]);
      const children=report.childReportIds||[];
      const count=ids.size+children.length;
      const sources=[...ids].map(sourceNode).filter(Boolean);
      const more=s.allSources;
      if(count)body.child(small('来源  ·  '+count+' 条'));
      for(const n of sources.slice(0,more?sources.length:2)){
        body.child(button('source-'+n.id,time(n.at)+'  '+n.title+'  ↗',cx=>openNode(n.id,cx,true)).truncate().py(0).px(0).tooltip(n.title));
      }
      if(ids.size>sources.length)body.child(small(ids.size-sources.length+' 条节点已移出历史'));
      for(const id of children.slice(0,more?children.length:Math.max(0,2-sources.length))){
        const child=reports.find(r=>r.id===id);
        if(!child){body.child(small('子报告已移出历史'));continue;}
        body.child(button('child-'+id,time(child.start)+'  '+preview(child)+'  ›',()=>{
          s.stack.push({id:report.id,scroll:s.reader,expanded:more,raw:s.raw});
          s.report=id;s.reader=ScrollHandle.new();s.raw=s.allSources=false;
        }).truncate().py(0).px(0));
      }
      if(sources.length+children.length>2)body.child(button('all-sources',more?'收起来源 ‹':'查看全部来源  ›',()=>s.allSources=!more).py(0).px(0));
      if(s.raw){
        if(report.progress?.length)body.child(label(report.text));
        body.child(small(report.id+' · '+(report.model||'本地摘要')));
      }
      const model=click(row().py(6).child(one('模型  '+(report.model||'本地摘要')+(s.raw?'  ⌄':'  ›'),muted).text_size(11))
        .child(small('截至 '+time(report.end))),'raw',()=>s.raw=!s.raw).tooltip(report.progress?.length?'原文与模型':'报告信息');
      return root.child(body).child(divider()).child(model)
        .child(divider()).child(row().child(label('已保存',muted).flex_1().text_size(11)).child(button('detail-back',s.stack.length?'‹ 上级报告':'‹ 返回列表',back)));
    }
    const rows=reports.filter(r=>r.minutes===minutes).reverse();
    const anchor=s.anchor??(rows.length?mid(rows[0]):null);
    if(anchor!=null)s.anchor=anchor;
    const active=rows.find(r=>r.start<=anchor&&anchor<r.end);
    if(s.resumeReport){
      s.resumeReport=false;
      if(active)s.reportScroll.scroll_to_item(rows.indexOf(active));
    }
    const period=minutes*60;
    const base=rows[0]?.start??0;
    const start=active?.start??base+Math.floor((anchor-base)/period)*period;
    const end=active?.end??start+period;
    const now=Date.now()/1000;
    const pending=anchor!=null&&!active&&start<=now&&now<end;
    const reading='阅读时刻  '+time(anchor);
    const leave=()=>{s.anchor=anchor;s.reports=false;};
    const header=nav(identity+'定时报告',leave);
    if(pending)header.child(small(reading,accent));
    else header.child(click(row().child(glyph('settings',accent)).child(label('设置',accent).text_size(12)),'settings',()=>s.settings=true));
    root.child(header).child(divider());
    const width=s.measuredWidth||Math.max(1,(panel.timelineWidth||300)-30);
    root.on_size_change((size,cx)=>{
      const measured=size.width/(settings().zoom||1);
      if(measured>0&&measured!==s.measuredWidth){s.measuredWidth=measured;cx.notify();}
    });
    const bar=row().gap(0).py(10).relative();
    if(!pending)bar.child(motion(div().id('period-indicator').absolute().left([15,60,240].indexOf(minutes)*width/3).top(10).w(width/3).h(32).rounded(4).bg(selectedBg),'left',210));
    const switchPeriod=m=>{
      s.anchor=anchor;s.minutes=m;s.reportScroll=ScrollHandle.new();
      const i=reports.filter(r=>r.minutes===m).reverse().findIndex(r=>r.start<=anchor&&anchor<r.end);
      if(i>0)s.reportScroll.scroll_to_item(i);
    };
    const periodName=m=>m===15?'15 分钟':m/60+' 小时';
    for(const m of [15,60,240]){
      if(pending&&m===minutes)continue;
      const tab=button('period'+m,periodName(m),()=>switchPeriod(m)).text_color(minutes===m?accent:muted);
      bar.child(pending?tab.px(8):tab.flex_1().h(32).py(6).text_center());
    }
    if(pending){
      root.child(v_flex().flex_none().pt(10).gap(0).child(bar.py(0))
        .child(label(periodName(minutes)+'   '+time(start)+' – '+time(end),accent).text_size(12).mx(-8).px(8).h(20).bg(selectedBg)));
    }else root.child(bar);
    if(anchor!=null&&!pending)root.child(row().h(26).child(label(reading,accent).text_size(12).flex_1()).child(label(day(anchor)===day(Date.now()/1000)?'今天':day(anchor),muted).text_size(12)));
    if(anchor!=null){
      const axis=div().relative().h(20).flex_none();
      const span=width-2;
      const ticks=pending?48:15;
      for(let i=0;i<=ticks;i++)axis.child(div().absolute().left(i*span/ticks).bottom(0).h(i%5?5:10).w(1).bg(muted));
      axis.child(motion(div().id('report-pointer').absolute().left(span*(anchor-start)/Math.max(1,end-start)).w(2).h(19).bg(accent),'left',210));
      const bounds=row().child(small(time(start)).flex_1()).child(small(time(end)));
      if(pending)root.child(bounds.pt(30)).child(axis);
      else root.child(axis).child(bounds.pb(9));
    }
    if(pending){
      const fallback=reports.filter(r=>r.start<=anchor&&anchor<r.end).sort((a,b)=>a.minutes-b.minutes)[0];
      const message=scroll(s.reportScroll).gap(20).pt(18).child(label('当前时段尚未结束'));
      if(fallback)message.child(label('可先看 '+time(anchor)+' 所在的 '+(fallback.minutes===15?'15 分钟':fallback.minutes/60+' 小时')+' 报告。',muted).text_size(12))
        .child(button('fallback','‹ 切换区间',()=>switchPeriod(fallback.minutes)));
      message.child(divider()).child(label('打开与切换均不请求模型。',muted).text_size(12));
      if(rows.length)message.child(button('latest','查看最近已保存报告 ›',()=>{s.anchor=mid(rows[0]);s.reportScroll=ScrollHandle.new();}));
      return root.child(message).child(divider()).child(row().child(button('return-list','返回报告列表 ›',()=>switchPeriod(fallback?.minutes||15)))
        .child(div().flex_1()).child(button('return-live','返回时间线 ›',leave)));
    }
    if(!active&&rows.length)root.child(label('此时刻无报告，请选择其他区间',muted));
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
      const card=v_flex().flex_none().gap(10).px(9).py(13).relative().child(title).child(label(preview(r)).text_size(12).truncate())
        .when(activeRow,e=>e.bg(selectedBg).child(div().absolute().left(1).top(0).bottom(0).w(3).bg(accent)));
      list.child(v_flex().flex_none().h(100).pt(10).child(click(card.mx(-6).h(80),'report-'+r.id,()=>{if(r!==active||s.anchor==null)s.anchor=mid(r);s.report=r.id;s.stack=[];s.reader=ScrollHandle.new();s.raw=s.allSources=false;})).when(!activeRow,e=>e.child(divider())));
    }
    const footer=row().child(label('阅读时刻固定',muted).text_size(11).flex_1());
    if(active!==rows[0]&&rows.length)footer.child(button('latest','最新',()=>{s.anchor=mid(rows[0]);s.reportScroll=ScrollHandle.new();}));
    return root.child(list).child(row().pt(18).child(label('自动报告',muted).flex_1().text_size(12)).child(label('已开启',t.done).text_size(12)))
      .child(label('没有新进展时跳过该时段。',muted).text_size(11).pt(14).pb(35)).child(divider()).child(footer.h(38).child(button('return-live','返回时间线',leave)));
  }
  const liveTask=chosen||waiting||active.find(isRunning)||active[0];
  const title=goal?.title||data.title||'当前目标';
  const done=tasks.filter(isDone).length;
  const completeAt=new Map();
  const journal=visibleNodes(feed,goal?.id,null);
  for(const n of journal)if(['task','delegation'].includes(n.kind)&&isDone(n)){
    for(const id of n.task_ids)if(!completeAt.has(id))completeAt.set(id,time(n.at));
  }
  const start=journal.at(-1)?.at;
  const end=journal.find(n=>n.kind==='result')?.at??journal.find(relevant)?.at??journal[0]?.at;
  const minutes=start?Math.floor(((finished?end:Date.now()/1000)-start)/60):0;
  const reset=()=>{s.task=null;s.filter=0;s.rawEvents=false;resetHistory();};
  const focus=id=>{reset();s.task=id;s.folded=false;const task=tasks.find(t=>t.id===id);if(task)s.phases[task.phase||1]=false;};
  const reportButton=()=>click(tracks?label('报告 ›',accent).py(4):row().px(4).h(28).child(glyph('report',accent)).child(label('报告',accent)),'reports',()=>{
    s.reports=true;s.resumeReport=true;s.reportScroll ||= ScrollHandle.new();s.report=null;s.settings=false;
  });
  const countText=done+' / '+tasks.length;
  const reviewing=finished&&(review||historical)&&!chosen&&!s.rawEvents;
  const compactResult=reviewing&&!showTasks;
  const delivery=finished&&!reviewing&&!chosen&&!s.rawEvents;
  const head=row().h(tracks?36:38).child(one(feed.label||'Timeline').font_semibold().text_size(13));
  if(!tracks){
    if(feed.label)head.child(label('Timeline',muted).pr(10));
    head.child(reportButton());
  }else if(minutes>0)head.child(small((finished?'耗时 ':'已用 ')+minutes+' 分钟'));

  root.gap(0).py(0);
  if(projected){
    const tabs=row().h(32);
    levels.forEach((key,i)=>tabs.child(button('level-'+key,['概览','标准','详细'][i],()=>{
      s.level=key;s.limit=30;s.events=ScrollHandle.new();
    }).text_color(level===key?accent:muted).flex_1()));
    root.child(tabs);
  }
  if(compactResult){
    const icon=feed.label?.split(' ')[0];
    const bar=row().h(59).gap(5);
    if(icon&&icon!==feed.label&&!/^[a-z0-9]/i.test(icon))bar.child(label(icon).text_size(15).tooltip(feed.label));
    bar.child(glyph(review?'pending':'done',review?muted:t.done));
    bar.child(one(review?'待确认':'已交付',review?t.foreground:t.done).font_semibold().text_size(13).tooltip(title));
    bar.child(small(review?'等待体验反馈':tasks.length?countText+' 项完成':'已完成'));

    root.child(bar).child(divider());
  }else root.pt(tracks?10:4).child(head);
  const heading=row().pb(delivery?5:tracks?8:16).pt(tracks?4:8).child(label(title).text_size(tracks?15:17).font_semibold().flex_1().min_w(0).max_h(56).overflow_hidden().tooltip(title));
  if(!tracks)heading.child(small(state==='in_progress'?'进行中':names[state]||'',accent).pr(14));
  if(!compactResult)root.child(heading).child(divider());
  if(historical&&!compactResult)root.child(row().bg(selectedBg).child(one('正在查看历史目标',accent)).child(button('now','返回当前',()=>choose(feed.current))));
  const pendingGoals=feed.objectives.filter(o=>o!==goal&&(waitingForUser(o)||!['completed','cancelled'].includes(o.status)&&o.tasks?.some(waitingForUser)));
  if(pendingGoals.length){
    const next=pendingGoals.at(-1);
    root.child(button('attention-goal','需要你 · '+next.title+(pendingGoals.length>1?' 等 '+pendingGoals.length+' 项':'')+'  ›',()=>choose(next.id)).text_color(t.ansi3).truncate().tooltip(next.title));
  }
  if(waiting&&chosen&&chosen!==waiting)root.child(button('attention-task','需要你 · '+number(waiting.id)+' '+waiting.title,()=>focus(waiting.id)).text_color(t.ansi3).truncate());
  const banner=motion(v_flex().id('timeline-brief').flex_none().overflow_hidden().h(s.brief?26+s.brief.important.length*21:0),'height',180);
  if(s.brief){
    const {count,important}=s.brief;
    const brief=v_flex().px(5).py(3).child(label((important.length?'离开期间 · ':'')+'新增 '+count+' 条',accent));
    for(const n of important)brief.child(label(n.title).truncate());
    banner.child(click(brief,'catch-up',()=>s.brief=null));
  }
  root.child(banner);
  const taskColor=id=>[accent,t.ansi5,t.done,t.ansi1][Math.max(0,active.findIndex(t=>t.id===id))%4]||accent;
  const issues=task=>waitingForUser(task)||task.status==='failed';
  const segments=()=>{
    const strip=row().gap(tasks.length>36?1:3).h(5).mb(6);
    if(tasks.length>64){
      // A dense plan uses a continuous proportional bar over the entire plan.
      strip.gap(0);
      if(done)strip.child(div().flex_1().flex_grow(done).h(4).bg(t.done));
      if(done<tasks.length)strip.child(div().flex_1().flex_grow(tasks.length-done).h(4).bg(t.border));
      return strip;
    }
    for(const task of tasks)strip.child(div().flex_1().rounded(1).h(4).bg(isDone(task)?t.done:issues(task)?t.ansi3:isRunning(task)?taskColor(task.id):t.border));
    return strip;
  };
  const todoHead=()=>click(row().h(tracks?46:41).pt(tracks?7:4).child(tracks?glyph('todo',accent):label(s.folded?'›':'⌄',muted))
    .child(one('Todo',tracks?t.foreground:muted).font_semibold().text_size(13)).child(small(countText).pr(tracks?0:22)),'fold',()=>{
      s.folded=showTasks;
      s.tasks=ScrollHandle.new();
    });
  const historyFooter=list=>{
    if(later.length){
      list.child(button('later',(s.laterOpen?'⌄':'›')+' 后续计划 · '+later.length,()=>{
        s.laterOpen=!s.laterOpen;
        if(delivery&&s.laterOpen&&!s.goalsOpen&&later.length<=8)s.events.scroll_to_item(1);
      }).py(9));
      if(s.laterOpen){
        for(const [i,t] of later.entries())list.child(row().h(24).child(status(t.status)).child(small(pad(i+1),accent).w(22)).child(one(t.title).tooltip(t.title)).child(small(names[t.status]||'')));
        if(followUp)list.child(button('later-open','查看后续记录 ›',()=>choose(followUp.id)));
      }
    }
    const others=feed.objectives.filter(o=>o.id!==goal?.id&&o!==followUp&&(!compactResult||o.id!==feed.current)).reverse();
    if(!others.length)return;
    if(delivery&&!tasks.length&&!s.goalsOpen){
      const prev=others[0];
      const links=row().pt(4).child(button('goal'+prev.id,'‹  上一目标',()=>choose(prev.id)).text_color(muted).px(0).tooltip(prev.title)).child(div().flex_1());
      if(others.length>1)links.child(button('goals','更早目标 ›',()=>s.goalsOpen=true).px(0));
      list.child(links);return;
    }
    if(finished&&!compactResult&&!s.goalsOpen&&others.length>1){
      const prev=others[0];
      list.child(row().pt(delivery?0:10).child(button('goal'+prev.id,'›  上一目标 · '+prev.title,()=>choose(prev.id)).text_color(muted).flex_1().min_w(0).truncate().tooltip(prev.title))
        .child(button('goals','更早目标 · '+(others.length-1),()=>s.goalsOpen=true)));
      return;
    }
    const amount=s.goalsOpen?others.length:1;
    for(const o of others.slice(0,amount))list.child(button('goal'+o.id,'›  '+(o.id===feed.current?'当前目标':'上一目标')+' · '+o.title,()=>choose(o.id)).text_color(muted).py(14).truncate());
    if(others.length>1)list.child(button('goals',s.goalsOpen?'收起历史目标':'更早目标 · '+(others.length-1),()=>s.goalsOpen=!s.goalsOpen));
  };
  const backNow=()=>{s.past=null;resetHistory();};
  const footer=(text,action,color=muted)=>{
    const bottom=delivery?v_flex().flex_none().mx(7):root;
    bottom.child(divider());
    const bar=row().h(38).when(text==='实时',el=>el.child(glyph('live',color))).child(one(text,color).text_size(11));
    if(!historical&&(unseen||s.frozen!=null))bar.child(button('now',unseen?'新增 '+unseen+' 条 · 返回当前':'返回当前',backNow));
    else if(action)bar.child(action);
    if(close)bar.child(button('close','×',close).text_color(muted).tooltip('关闭侧栏'));
    bottom.child(bar);
    return delivery?frame.child(bottom):root;
  };
  const continueChat=()=>{if(close)close();};
  const reason=task=>task.reason||journal.find(n=>n.task_ids.includes(task.id)&&n.detail&&n.status===task.status)?.detail;
  const needsLogin=task=>/登录|登陆|login|sign.in|认证|凭据/i.test(task.title+' '+(reason(task)||''));
  const taskStatus=task=>isDone(task)?completeAt.get(task.id)||'':waitingForUser(task)&&needsLogin(task)?'需登录':names[task.status]||'';
  const phaseName=phase=>{
    const group=tasks.filter(t=>(t.phase||1)===phase);
    return group[0]?.phase_name?pad(phase)+' '+group[0].phase_name:'阶段 '+pad(phase);
  };
  const filterMatch=n=>!s.filter||(s.filter===1?['verification','result','decision'].includes(n.kind)||isDone(n):attention(n));
  const pageMore=(list,length)=>{if(length>s.limit)list.child(button('more','更多进展',()=>s.limit+=30));};
  const note=n=>[(!n.detail||!relevant(n))&&names[n.status],n.metric||detailOf(n)||n.verification].filter(x=>x&&x!==n.title).join(' · ');
  const fitText=(text,color=muted)=>label(text,color).truncate().tooltip(text).text_size(11);
  const threadCount=n=>feed.thread?.id===n.id?feed.thread.comments?.length:0;
  const compare=(box,n)=>{
    const pair=measuredPair(n);
    if(!pair)return;
    for(const [i,name] of ['目标','实测'].entries()){
      const color=i?t.ansi3:t.done;
      box.child(row().child(small(name+'  '+pair[i]+' '+pair[2],color).w(95)).child(div().h(5).rounded(2).w(94*Number(pair[i])/Math.max(1,Number(pair[0]),Number(pair[1]))).bg(color)));
    }
  };
  const labels=new Map();
  const badge=n=>{
    if(labels.has(n.id))return labels.get(n.id);
    const origin=feed.objectives.find(o=>o.id===n.objective_id);
    if(!origin)return '';
    return [...new Set(n.task_ids)].map(id=>{
      if(origin.id===feed.current)return number(id);
      const title=origin.tasks?.find(t=>t.id===id)?.title;
      return title?[...title].slice(0,8).join(''):'';
    }).filter(Boolean).join(' / ');
  };
  const summaries=!projected&&mixed&&!s.filter&&!s.rawEvents?(feed.reports||[])
    .filter(r=>r.id&&r.minutes===(s.minutes||15)&&(r.text?.trim()||r.progress?.length))
    .map(report=>({report,at:report.end,task_ids:[]})):[];
  const summaryRow=({report:r,entry})=>{
    const open=s.inlineReport===r.id;
    const card=v_flex().flex_none().gap(5).py(8).px(6).rounded(4).bg(selectedBg);
    const heading=v_flex().gap(4).child(small('时段摘要 · '+interval(r),accent)).child(label(preview(r)));
    if(entry)heading.child(small([entry.minutes&&entry.minutes+' 分钟',...entry.labels].filter(Boolean).join(' · ')));
    card.child(click(heading,'summary-'+r.id,()=>s.inlineReport=open?null:r.id));
    if(open){
      if(r.text&&r.text!==preview(r))card.child(label(r.text));
      for(const id of new Set(r.nodeIds||[])){
        const n=sourceNode(id);
        card.child(n?button('summary-source-'+r.id+'-'+id,'来源 · '+n.title,cx=>openNode(id,cx,true)).truncate():small('来源已移出历史'));
      }
      for(const id of r.childReportIds||[]){
        const child=feed.reports.find(c=>c.id===id);
        card.child(small(child?'来源 · '+preview(child):'子报告已移出历史'));
      }
    }
    return card;
  };
  const merge=items=>{
    if(!projected)return items.concat(others,summaries).filter(filterMatch).sort((a,b)=>b.at-a.at||(b.seq??0)-(a.seq??0));
    const work=new Map((mixed?feed.nodes:nodes).map(n=>[n.id,n]));
    const reports=new Map((feed.reports||[]).map(r=>[r.id,r]));
    const rows=[];
    for(const entry of feed.projection){
      if(levels.indexOf(entry.level)>levels.indexOf(level))continue;
      if(entry.kind==='summary'){
        const report=reports.get(entry.id);
        if(mixed&&!s.filter&&report&&entry.minutes===(s.minutes||15))rows.push({report,entry,at:report.end,task_ids:[]});
      }else{
        const node=work.get(entry.id);
        if(!node||!filterMatch(node))continue;
        labels.set(node.id,entry.labels.join(' / '));
        rows.push(node);
      }
    }
    return rows;
  };
  if(tracks){
    const reading=s.frozen!=null||historical;
    const delivered=nodes.find(n=>n.kind==='result');
    const latestCheck=delivery&&!delivered?nodes.find(n=>n.kind==='verification'):null;
    const keyProgress=finished&&!chosen;
    const meaningful=nodes.filter(n=>{
      if(!keyProgress)return !!chosen||relevant(n)||attention(n)||n.kind==='delegation';
      // A finished goal can contain superseded worker snapshots. Keep those in raw history.
      if(tasks.length&&n===latestCheck)return false;
      if(n===delivered)return delivery&&!tasks.length&&nodes.some(other=>other.seq<n.seq&&relevant(other));
      if(!relevant(n))return false;
      return !(delivered&&n.kind==='verification'&&n.seq>delivered.seq);
    });
    // Keep chronological milestones when a result has only goal-level updates.
    // Use actual completion events, never guess which task an update belongs to.
    const milestones=new Set();
    if(keyProgress&&!reviewing&&!s.rawEvents&&meaningful.length<5){
      const covered=new Set(meaningful.flatMap(n=>n.task_ids));
      const titles=new Set([...meaningful,delivered].filter(Boolean).map(n=>n.title));
      for(const n of nodes){
        if(milestones.size+meaningful.length>=5)break;
        if(!['task','delegation'].includes(n.kind)||!isDone(n)||titles.has(n.title)||delivered&&n.seq>delivered.seq)continue;
        const task=tasks.find(t=>isDone(t)&&n.task_ids.includes(t.id));
        if(!task||covered.has(task.id))continue;
        covered.add(task.id);titles.add(n.title);milestones.add(n);
      }
    }
    // Pair completions only with a recorded start for the same task in this run.
    const starts=new Set();
    for(const end of [...milestones]){
      const prior=nodes.find(n=>n.kind==='task'&&n.seq<end.seq&&n.task_ids.some(id=>end.task_ids.includes(id)));
      if(prior&&isRunning(prior)&&prior.at<end.at)starts.add(prior);
    }
    if(starts.size){
      for(const end of milestones){
        if(milestones.size+starts.size+meaningful.length<=6)break;
        if(![...starts].some(n=>n.task_ids.some(id=>end.task_ids.includes(id))))milestones.delete(end);
      }
    }
    const included=new Set([...meaningful,...milestones,...starts]);
    const highlights=milestones.size?nodes.filter(n=>included.has(n)):meaningful;
    const records=merge(s.rawEvents||(!keyProgress&&!highlights.length)?nodes:highlights);
    const page=records.slice(0,s.limit);
    const expanded=delivery&&showTasks;
    // Only join visible expanded Todo rows to events that actually cite their IDs.
    const shownIds=new Set(page.filter(local).flatMap(n=>n.task_ids));
    // Match the displayed timeline, not every status snapshot in raw history.
    // Keep the full plan for stable numbers, phase totals and overall progress.
    if(reviewing&&delivered)for(const id of delivered.task_ids)shownIds.add(id);
    const visibleRows=tasks.filter(t=>!isDone(t)||shownIds.has(t.id));
    const visiblePhases=phases.filter(p=>visibleRows.some(t=>(t.phase||1)===p));
    const lanes=expanded?visibleRows.filter(t=>shownIds.has(t.id)&&!(phases.length>1&&s.phases?.[t.phase||1])).slice(0,3):active.slice(0,4);
    if(chosen&&!lanes.includes(chosen))lanes.splice(3,1,chosen);
    const linked=lanes.filter(t=>(!chosen||chosen===t)&&(s.folded||phases.length===1||!s.phases[t.phase||1]));
    const bridge=(element,through=linked)=>{
      if(s.folded||finished&&!expanded)return element;
      element.relative();
      for(const lane of through)element.child(div().absolute().left(9+16*lanes.indexOf(lane)).top(0).bottom(0).w(1).bg(tintFor(lane)));
      return element;
    };

    const viewport=scroll(s.events).gap(0);
    const list=delivery?v_flex().flex_none().px(7):viewport;
    const unplanned=delivery&&!tasks.length;
    if(unplanned)viewport.pt(19);

    const tintFor=task=>expanded&&lanes.includes(task)?[accent,t.ansi5,t.done][lanes.indexOf(task)]:issues(task)?t.ansi3:lanes.includes(task)?taskColor(task.id):muted;
    const gutter=expanded?Math.max(55,lanes.length*16+25):unplanned?31:!tasks.length?26:Math.min(78,Math.max(55,lanes.length*16+23));
    const taskLine=(task,indent=true)=>{
      const isSelected=task===liveTask;
      const color=issues(task)?t.ansi3:chosen&&task!==chosen?muted:tintFor(task);
      const owner=sessionName(task.owner);
      const tag=issues(task)||isDone(task)?taskStatus(task):owner||taskStatus(task);
      const rail=div().w(gutter-5).h(20).relative().flex_none();
      if(indent)for(const [k,lane] of lanes.entries()){
        if(!linked.includes(lane)||tasks.indexOf(lane)>=tasks.indexOf(task))continue;
        rail.child(div().absolute().left(9+16*k).top(0).bottom(0).w(1).bg(tint(tintFor(lane),'80')));
      }
      const column=lanes.includes(task)?lanes.indexOf(task):expanded?lanes.filter(t=>tasks.indexOf(t)<tasks.indexOf(task)).length:0;
      const x=indent?4+column*16:4;
      if(indent&&linked.includes(task))rail.child(div().absolute().top(11).bottom(0).left(x+5).w(1).bg(color));
      if(!chosen||chosen===task||!active.includes(task))rail.child(div().absolute().left(x-2).top(3).bg(t.surface).child(isRunning(task)?glyph('active',color):status(task.status)));
      return click(row().h(20).gap(4).child(rail).child(small(number(task.id),color)).child(one(task.title,isDone(task)?muted:t.foreground).tooltip(task.title))
        .child(small(tag,color).max_w(85).truncate().pr(3)).when(isSelected,e=>e.bg(tint(color,'26'))),'task'+task.id,()=>chosen===task?reset():focus(task.id));
    };
    const lookingBack=s.frozen!=null&&!finished&&!historical;
    const condensed=lookingBack&&s.folded&&tasks.length>0;
    const locate=()=>{
      resetHistory();s.folded=false;
      if(!liveTask)return;
      s.phases[liveTask.phase||1]=false;
      if(active.indexOf(liveTask)>=4)s.allTracks=true;
      s.locate=liveTask.id;
    };
    if(condensed){
      const caption=liveTask?'   '+number(liveTask.id)+'  '+liveTask.title:'';
      root.child(button('fold','›  Todo  '+done+'/'+tasks.length+caption,()=>{s.folded=false;s.tasks=ScrollHandle.new();}).truncate().bg(selectedBg).my(12));
    }else if(tasks.length&&!compactResult&&!visibleRows.length){
      root.child(row().h(46).child(glyph('todo',accent)).child(one('Todo').font_semibold()).child(small(countText))).child(segments());
    }else if(tasks.length&&!compactResult){
      root.child(todoHead()).child(segments());
      if(finished&&!showTasks){
        const caption=phases.length===1&&!tasks[0].phase_name?'展开任务':visiblePhases.map(phaseName).join('   /   ');
        root.child(button('expand-tasks','›  '+caption,()=>{s.folded=false;}).text_color(muted).pt(3).pb(delivery?20:12).truncate());
      }else if(s.folded){
        if(liveTask)root.child(taskLine(liveTask,false));
      }else{
        const box=v_flex().flex_none().id('timeline-tasks');
        let height=0,rowIndex=0;
        const append=el=>{box.child(el);rowIndex++;};
        const phaseSet=s.phases||={};
        for(const phase of visiblePhases){
          const group=visibleRows.filter(t=>(t.phase||1)===phase);
          const phaseTasks=tasks.filter(t=>(t.phase||1)===phase);
          const completed=phaseTasks.filter(isDone).length;
          const compact=phases.length>1&&(phaseSet[phase]??(!group.some(t=>active.includes(t)||t===chosen)&&!finished));
          if(phases.length>1){
            const dep=group.flatMap(t=>t.depends_on||[]).map(id=>tasks.find(t=>t.id===id)).find(t=>t&&!isDone(t));
            const summary=completed+' / '+phaseTasks.length+(dep&&dep.phase!==phase?' · 等待 '+pad(dep.phase||1):'');
            const prior=linked.filter(t=>tasks.indexOf(t)<tasks.indexOf(group[0]));
            if(!s.allTracks&&group.every(t=>active.indexOf(t)>=4&&t!==chosen))continue;
            const phaseHeight=expanded||waiting||phase===visiblePhases[0]?20:40;
            height+=phaseHeight;
            append(bridge(click(row().h(phaseHeight).pl(prior.length?gutter:0).child(one((compact?'›  ':'⌄  ')+phaseName(phase),compact?muted:t.foreground)).child(small(summary,completed===phaseTasks.length?t.done:muted)),'phase-'+phase,()=>phaseSet[phase]=!compact),prior));
          }
          if(compact)continue;
          const completedGroup=group.filter(isDone);
          const collapse=chosen&&completedGroup.length>1&&!completedGroup.includes(chosen)&&phaseSet[phase]==null;
          if(collapse){height+=20;append(button('completed-'+phase,'↑  '+completedGroup.map(t=>number(t.id)).join('、')+' 已完成',()=>phaseSet[phase]=false).text_color(muted).h(20));}
          for(const task of group){
            if(collapse&&isDone(task))continue;
            if(active.indexOf(task)>=4&&!s.allTracks&&task!==chosen)continue;
            if(!waiting&&active.length===2&&task===active[1]&&group.includes(active[0])){
              append(bridge(div().h(20).flex_none(),linked.filter(t=>t===active[0])));
              height+=20;
            }
            if(task.id===s.locate){s.tasks.scroll_to_item(rowIndex);s.locate=null;}
            height+=20;append(taskLine(task));
          }
        }
        const overflow=active.slice(4).filter(t=>t!==chosen).length;
        if(overflow)append(bridge(row().h(28).pl(gutter).child(button('expand-tracks',s.allTracks?'收起额外任务':'另有 '+overflow+' 项 · 展开',()=>s.allTracks=!s.allTracks).bg(selectedBg))));
        const taskHeight=height+(overflow?28:0);
        // A separate scroller would clip the starts of the delivery rails.
        // Keep the summary pinned and scroll long plans with their milestones.
        if(expanded&&taskHeight>224){
          list.child(box.h(taskHeight));
        }else{
          box.overflow_y_scrollbar().mode('hover').track_scroll(s.tasks);
          root.child(motion(box.h(Math.min(224,taskHeight)),'height',180));
        }
      }
    }
    const carry=element=>expanded&&lanes.length?bridge(v_flex().flex_none().pl(gutter).child(element)):element;
    const deliveryBody=expanded?list:viewport;
    if(reviewing){
      const summary=v_flex().flex_none().pt(10).pb(9);
      const entries=acceptanceRows(delivered);
      if(!compactResult)summary.child(row().h(40).child(one(review?'待确认':'已交付').font_semibold()).child(small(review?'等待体验反馈':countText+' 项完成')));
      for(const {name,value,passed} of entries){
        const line=row().min_h(40).py(5).gap(12);
        line.child(label(name).flex_1().min_w(0));
        line.child(label(value,passed?t.done:muted).max_w(176).text_right());
        summary.child(line);
      }
      if(delivered){
        viewport.child(click(summary,'outcome',cx=>{openNode(delivered.id,cx);s.proof=true;}));
      }else list.child(summary.child(label(title)));
      for(const check of nodes.filter(n=>n.kind==='verification'&&(!delivered||n.seq>delivered.seq))){
        list.child(click(row().py(6).child(label(check.title).flex_1().min_w(0)).child(small('详情 ↗',accent)),'proof-'+check.id,cx=>{openNode(check.id,cx);s.proof=true;}));
      }
      const actions=row().h(60);
      if(review)actions.child(button('feedback','前往主对话反馈 ↗',continueChat).px(0)).child(div().flex_1());
      if(delivered&&(!review||delivered.evidence||delivered.verification))actions.child(button('review-evidence','查看证据 ›',cx=>{openNode(delivered.id,cx);s.proof=true;}).px(0));
      list.child(divider()).child(actions);
      if(compactResult){
        list.child(divider()).child(row().h(44).child(one(title).font_semibold().tooltip(title))
          .when(visibleRows.length>0,el=>el.child(button('review-tasks','展开 Todo  '+countText,()=>{s.folded=false;}))));
        if(historical)list.child(row().h(32).child(one('正在查看历史目标',muted)).child(button('now','返回当前',()=>choose(feed.current))));
      }else if(visibleRows.length)list.child(button('review-tasks','收起 Todo  '+countText,()=>s.folded=true));
      if(delivered&&delivered.title!=='待确认'&&!entries.some(r=>r.value===delivered.title||r.value+r.name===delivered.title))list.child(label(delivered.title).py(6));
      if(delivered?.verification)list.child(label(delivered.verification,muted).text_size(12).py(8));
      if(delivered?.evidence)list.child(label(delivered.evidence,muted).text_size(11).truncate().tooltip(delivered.evidence).pb(8));
    }else if(finished&&!chosen&&!s.rawEvents){
      const result=delivered||latestCheck;
      const color=delivered?t.done:accent;
      const version=result?.title.match(/^(.+?)[，,]([^，,]*?)\s+([0-9a-f]{7,40})$/i);
      const summary=v_flex().flex_none().rounded(5).bg(tint(color,'1c')).gap(10).py(6).px(9)
        .child(row().child(delivered?status('completed'):glyph('todo',color)).child(label(delivered?'已交付':result?'最近验收':'已完成',color).font_semibold()));
      if(result){
        if(!['已交付','已完成','待确认'].includes(result.title))summary.child(label(version?version[1]:result.title).tooltip(result.title));

        if(result.detail)summary.child(label(result.detail));
        deliveryBody.child(carry(click(summary,'outcome',cx=>openNode(result.id,cx))));
      }else deliveryBody.child(carry(summary.child(label('未单独记录交付结论',muted))));
      const evidence=[result,...nodes.filter(n=>n!==result&&n.kind==='verification'&&(!result||n.seq>result.seq))].filter(Boolean);
      for(const n of evidence){
        const proof=[n!==result&&n.title,n.evidence,n.verification,n.metric].filter(Boolean).flatMap(v=>v.split(/ · (?=未|尚未)|\n/));
        if(!proof.length)continue;
        const rows=v_flex().flex_none().pt(20).pb(10).gap(12);
        const metrics=(n.metric||'').split(/[，\n]/).map(x=>x.trim()).filter(Boolean);
        const counts=metrics.map(x=>x.match(/^(\d+)\s*(项|张|个)\s*(.+?)(通过)?$/));
        const structured=counts.length>1&&counts.every(c=>c&&!/未|不|失败|没有/.test(c[3]));
        const link=()=>small('查看证据 ↗',accent);
        const build=n===result&&version;
        if(build)rows.child(row().child(one('版本  '+build[3],t.foreground).tooltip(n.title)).child(link()));
        if(structured){
          const items=counts.map(([,amount,unit,name,passed])=>({name,value:amount+' '+unit+(passed||''),shade:passed?t.done:muted}));
          const line=(item)=>row().gap(4).child(small(item.name,item.shade)).child(small(item.value,item.shade));
          const first=row().child(line(items.shift())).child(div().flex_1());
          if(!build)first.child(link());
          rows.child(first);
          if(items.length===2&&items.reduce((size,x)=>size+x.name.length+x.value.length,0)<=28)rows.child(row().child(line(items[0])).child(div().flex_1()).child(line(items[1])));
          else for(const item of items)rows.child(line(item));
        }
        let linked=!!build||structured;
        const pending=text=>/^(未|尚未|待确认)/.test(text);
        for(const text of [...new Set(proof)].sort((a,b)=>Number(pending(a))-Number(pending(b)))){
          if(structured&&text===n.metric)continue;
          const caution=/未|失败|不通过/.test(text.replace(/\b0\s*(次|项|个)?[^，。；、,\d]{0,6}失败/g,''));
          if(text===n.verification&&text.length>24){
            const check=text.match(/^(\d+\s*项(?:测试|回归)?通过)[，,](.+)$/);
            if(check){
              const regression=unplanned&&nodes.some(e=>e.kind==='progress'&&e.title.endsWith(check[1].replace('通过','交互回归通过')));
              const first=row().child(one((regression?'交互回归  ':'')+check[1],t.done));
              if(!linked)first.child(link());
              rows.child(first).child(label(check[2],muted));
              linked=true;continue;
            }
            if(linked&&structured&&!caution)continue;
            rows.child(label(text,muted));
            if(!linked)rows.child(link());
            linked=true;continue;
          }
          const shade=caution?muted:attention(n)?t.ansi3:text===n.metric?t.done:t.foreground;
          const caption=text===n.evidence&&/^[0-9a-f]{7,40}$/i.test(text)?'版本  '+text:text;
          const entry=row().child(one(caption,shade).tooltip(text));
          if(!linked)entry.child(link());
          linked=true;rows.child(entry);
        }
        list.child(carry(click(rows,'proof-'+n.id,cx=>{openNode(n.id,cx);s.proof=true;})));
      }
    }else if(waiting&&!finished&&(!chosen||waiting===chosen)){
      root.child(bridge(v_flex().flex_none().py(9).child(click(v_flex().ml(gutter).flex_none().rounded(5).bg(tint(t.ansi3,'19')).p(10).gap(6)
        .child(label('需要你 · '+(needsLogin(waiting)?'等待登录确认':'等待确认'),t.ansi3).font_semibold())
        .child(label(reason(waiting)||waiting.title).text_size(11)).child(small('前往主对话 ↗',t.ansi3)),'continue',continueChat))));
    }
    const tools=row().h(finished?42:waiting?48:56).child(one(finished&&!chosen&&!s.rawEvents?'关键进展':reading?'时间线 · 回看中':'时间线').font_semibold());
    if(finished&&!chosen)tools.child(button('raw-events',s.rawEvents?'关键进展 ↗':'原始记录 ↗',()=>{s.rawEvents=!s.rawEvents;resetHistory();}));
    else tools.child(reportButton());

    const controls=v_flex().flex_none().pl((tasks.length||delivery)&&!condensed?gutter:0);
    if(delivery){(unplanned||expanded?controls:list).child(divider());tools.mb(3);}else if(tasks.length)controls.child(divider());
    controls.child(tools);
    if(chosen)controls.child(click(row().h(28).px(8).mb(32).bg(selectedBg).child(glyph('filter',accent)).child(label(number(chosen.id)+'  '+chosen.title,accent).truncate()).child(small('×',accent)),'focus-chip',reset));
    if(s.folded&&!lookingBack&&!finished&&!chosen){
      for(const lane of linked){
        const color=tintFor(lane);
        const item=row().h(22).relative().child(small(number(lane.id),color)).child(one(lane.title))
          .child(small(sessionName(lane.owner)||taskStatus(lane),color));
        for(const [k,prior] of linked.entries()){
          if(prior===lane){
            item.child(div().absolute().left(9+16*k-gutter).top(10).bottom(0).w(1).bg(color));
            item.child(div().absolute().left(16*k-gutter+2).top(3).bg(t.surface).child(glyph('active',color)));
            break;
          }
          item.child(div().absolute().left(9+16*k-gutter).top(0).bottom(0).w(1).bg(tintFor(prior)));
        }
        controls.child(click(item,'resume-'+lane.id,()=>focus(lane.id)));
      }
    }
    if(finished)list.child(bridge(controls));else root.child(bridge(controls));
    if(condensed){
      const counts=new Map();
      for(const n of feed.nodes){
        const bucket=counts.get(n.objective_id)||{count:0,at:n.at};
        bucket.count++;counts.set(n.objective_id,bucket);
      }
      for(const o of feed.objectives.filter(o=>o!==goal&&counts.has(o.id)).reverse().slice(0,2)){
        const {at,count}=counts.get(o.id);
        list.child(click(row().h(40).child(one('›  '+time(at)+'  '+o.title,muted)).child(small(count+' 条',isDone(o)?t.done:muted)),'past-'+o.id,()=>s.past=s.past===o.id?null:o.id));
        if(s.past===o.id){
          for(const n of visibleNodes(feed,o.id).slice(0,s.limit)){
            list.child(click(row().h(32).child(small(time(n.at))).child(one(n.title).tooltip(n.title)),'past-node-'+n.id,cx=>openNode(n.id,cx)));
          }
          if(count>s.limit)list.child(button('past-more','更多记录',()=>s.limit+=30));
          list.child(button('switch-'+o.id,'查看此目标的计划 ›',()=>choose(o.id)));
        }
      }
      list.child(row().h(40).child(one('⌄  '+(start?time(start)+'  ':'')+title)));
    }
    if(!page.length)list.child(label(keyProgress&&!s.rawEvents?'暂无其他关键进展':'暂无对应进展',muted).py(12));
    const related=n=>!local(n)?null:tasks.find(t=>t.id===chosen?.id&&n.task_ids.includes(t.id))||tasks.find(t=>n.task_ids.includes(t.id));
    const objectiveRail=keyProgress&&!s.rawEvents&&page.length>1&&page.every(n=>!related(n));
    const span=new Map();
    const lastIssue=waiting?page.findLastIndex(attention):-1;
    for(const [i,n] of page.entries()){
      const task=related(n);
      if(!task)continue;
      if(!span.has(task))span.set(task,{from:i});
      span.get(task).to=i;
    }
    const singleAxis=delivery&&!expanded&&keyProgress&&!s.rawEvents&&!unplanned&&page.length>1&&
      [...span.values()].every(b=>b.from===b.to);
    page.forEach((n,i)=>{
      if(n.report){list.child(summaryRow(n));return;}
      const task=related(n);
      const color=task?tintFor(task):muted;
      const rail=div().relative().h_full().flex_none().w(gutter-6);
      const laneIndex=t=>Math.max(0,lanes.indexOf(t));
      const x=t=>lanes.includes(t)?9+16*laneIndex(t):expanded?gutter-14:finished&&t?25-16*([...span.keys()].indexOf(t)%2):gutter-18;
      const goalEvent=unplanned;
      const endpoint=goalEvent&&n===delivered;
      const [headline,subline]=goalEvent?deliveryCaption(n,delivered):[n.title,null];
      const long=finished&&!task&&(goalEvent||!objectiveRail)&&!starts.size&&headline.length>15;
      const hasDetail=!!(n.detail||n.metric||n.verification);
      const next=page[i+1]&&related(page[i+1]);
      const branchGap=task&&next&&next!==task&&isRunning(task)&&isRunning(next);
      const pendingCheck=hasDetail&&i<=lastIssue;
      const detailSpace=hasDetail&&note(n)&&note(n)!==n.title?22:0;
      const axisHeight=long?Math.min(104,12+20*Math.ceil(headline.length/(panel.timelineWidth>=360?19:14)))+detailSpace:hasDetail?52:34;
      const height=singleAxis?axisHeight:goalEvent?80:delivery&&starts.size?52:objectiveRail?(hasDetail?68:44):long?90:finished?(next&&next!==task||i>0&&related(page[i-1])!==task?80:60):chosen||!tasks.length?60:
        (hasDetail?40:20)+(branchGap&&!waiting?20:0)+(pendingCheck?20:0);
      for(const lane of linked){
        const range=span.get(lane);
        if(!range||range.to<i)continue;
        rail.child(div().absolute().left(x(lane)).top(0).bottom(i===range.to?height-14:0).w(1).bg(tint(tintFor(lane),'a0')));
      }
      const range=span.get(task);
      for(const [owner,bounds] of span){
        if((!delivery&&owner!==task)||lanes.includes(owner)||bounds.from===bounds.to||i<bounds.from||i>bounds.to)continue;
        rail.child(div().absolute().left(x(owner)).top(bounds.from===i?15:0).bottom(bounds.to===i?height-14:0).w(1).bg(tint(t.ansi5||color,'b0')));
      }
      const first=range?.from===i;
      const mark=endpoint?status('completed'):
        goalEvent&&!n.status&&n.kind==='progress'?glyph('active',accent):
        delivery&&task&&range.from<i&&range.to>i&&isDone(n)?glyph('active',accent):n.kind==='decision'||(first&&range?.to>i&&isDone(n))?glyph('event',color):
        (objectiveRail||singleAxis)&&!n.status&&n.kind==='verification'?glyph('todo',accent):status(n.status);
      const alongside=delivery&&!task&&[...span].find(([,bounds])=>bounds.from<i&&bounds.to>i);
      const markX=expanded&&!task?gutter-14:singleAxis||goalEvent?9:objectiveRail?21:task?x(task):delivery&&alongside&&x(alongside[0])===9?25:9;
      if(singleAxis||objectiveRail||(!tasks.length&&page.length>1))rail.child(div().absolute().left(markX).top(i===0?14:0).bottom(i===page.length-1?height-14:0).w(1).bg(t.border));
      rail.child(div().absolute().left(markX-7).top(7).bg(t.surface).child(mark));
      const line=row().gap(delivery?10:5);
      if(singleAxis)line.items_start();
      const titleColor=delivery&&!goalEvent?t.foreground:n.status==='failed'?t.ansi1:attention(n)?t.ansi3:t.foreground;
      const title=long?label(headline,titleColor).flex_1().min_w(0).max_h(singleAxis?height-detailSpace-8:goalEvent?48:54).overflow_hidden():one(headline,titleColor);
      if(delivery&&!task&&starts.size)line.child(small('—',muted).w(14));
      line.child(title.tooltip(n.title)).child(small(time(n.at)).pt(singleAxis?2:0));
      if(badge(n))line.child(small(badge(n),t.ansi5));
      const copy=v_flex().flex_1().min_w(0).gap(1).child(line);
      const indent=singleAxis?0:delivery&&(task||starts.size)?24:task?21:0;
      if(subline)copy.child(fitText(subline));
      else if(!singleAxis&&(starts.has(n)||milestones.has(n)))copy.child(small(starts.has(n)?'开始执行':'已完成').pl(indent));
      else if(!(singleAxis&&milestones.has(n))&&hasDetail&&note(n)&&height>=40&&note(n)!==n.title)copy.child(fitText(note(n)).pl(indent));
      list.child(click(row().h(height).items_start().pt(0).child(rail).child(insert(copy.pt(3),n)),n.id,cx=>openNode(n.id,cx)));
    });
    pageMore(list,records.length);
    if(delivery){
      viewport.child(list);
      if(!chosen&&!condensed){
        const history=v_flex().flex_none().px(7);
        historyFooter(history);
        viewport.child(history);
      }
      frame.child(root.flex_none()).child(viewport);
    }else{
      if(!chosen&&!condensed)historyFooter(list);
      root.child(viewport);
    }
    if(lookingBack)return footer('已暂停跟随',null,muted);
    if(chosen)return footer('仅看 '+number(chosen.id),button('clear','清除筛选 ×',reset));
    if(finished)return footer(compactResult?feed.label||'Timeline':review?'待确认':'已完成',reportButton(),muted);
    if(!tasks.length)return footer('实时',button('locate','回到当前 ↓',resetHistory),t.done);
    if(waiting)return footer(tasks.filter(waitingForUser).length+' 项等待确认',small(active.filter(isRunning).length+' 项仍在运行',accent));
    return footer(reading?'回看中':'点击任务只看相关记录',button('locate','定位当前 ↑',locate));
  }
  const pendingTask=chosen?waitingForUser(chosen)&&chosen:waiting;
  const combined=merge(nodes);
  const hero=combined[0]?.report?null:combined[0];
  const anchor=chosen||(hero&&local(hero)&&tasks.find(t=>hero.task_ids.includes(t.id)));
  const blocking=(!hero||anchor===pendingTask&&attention(hero))&&pendingTask;
  const history=combined.slice(hero?1:0).filter(n=>projected||!(!s.filter&&!s.task&&local(n)&&n.kind==='task'&&!n.detail&&tasks.some(task=>n.task_ids.includes(task.id)&&n.status===task.status&&n.title===task.title)));
  const linkedIds=new Set(combined.slice(0,s.limit+1).filter(local).flatMap(n=>n.task_ids));
  const available=tasks.filter(t=>!isDone(t)||linkedIds.has(t.id));
  const shown=s.folded?[anchor||liveTask||available[0]].filter(Boolean):available;
  const origin=shown.indexOf(anchor);
  const tone=blocking?t.ansi3:accent;
  const line=(top=0)=>div().absolute().left(0).top(top).bottom(0).w(1).bg(tone);
  root.child(todoHead());
  const box=motion(v_flex().id('timeline-tasks').flex_none().mx(-9).h(shown.length*24).overflow_hidden(),'height',180);
  for(const [i,task] of shown.entries()){
    const on=task===anchor;
    const rail=div().relative().w(7).h(24).flex_none();
    rail.child(line(on?12:0));
    if(on)rail.child(div().absolute().left(0).top(12).h(1).w(12).bg(tone));
    motion(rail.id('rail-'+task.id).opacity(origin>=0&&i>=origin?1:0),'opacity',150);
    const text=task===chosen?'已筛选':isRunning(task)?'运行中':taskStatus(task);
    box.child(click(row().h(24).relative().gap(3)
      .child(motion(div().id('selection-'+task.id).absolute().inset_0().rounded(4).bg(tint(tone,'27')).opacity(on?1:0),'opacity',150))
      .child(rail).child(status(task.status)).child(one(task.title,on?t.foreground:muted).pl(6).tooltip(task.title).when(on,e=>e.font_semibold()))
      .child(small(text,on?tone:muted).w(64)), 'task'+task.id,()=>task===chosen?reset():focus(task.id)));
  }
  root.child(box);
  if(hero||blocking){
    const gap=div().mx(-9).relative().flex_none().h(s.folded?12:Math.max(14,139-24*shown.length));
    if(anchor)gap.child(line());
    root.child(gap);
    const heading=blocking?'需要你 · '+blocking.title:anchor?'时间线  /  '+anchor.title:'时间线  /  最新进展';
    const copy=v_flex().flex_1().min_w(0).max_h(246).overflow_y_scroll().gap(10).py(15).pr(22).pl(40)
      .child(row().child(one(heading,tone).text_size(11)).child(small(hero?time(hero.at)+(badge(hero)?' · '+badge(hero):''):'')))
      .child(label(blocking&&(!hero||hero.kind==='task')?(needsLogin(blocking)?'登录后继续':'等待确认'):hero.title).font_semibold().text_size(17).pt(3));
    if(blocking){
      const why=hero?.detail||reason(blocking);
      if(why)copy.child(label(why,muted).pt(2));
      copy.child(label(needsLogin(blocking)?'前往主对话登录 ↗':'前往主对话 ↗',tone).pt(20));
    }else outcome(copy,hero);
    const card=row().mx(-16).relative().items_start().min_h(185).bg(tint(tone,'16'))
      .child(div().absolute().left(7).top(0).bottom(0).w(2).bg(tone))
      .child(div().absolute().left(7).top(25).h(2).w(21).bg(tone))
      .child(div().absolute().left(3).top(21).size(10).rounded(5).bg(tone))
      .child(hero?insert(copy,hero):copy);
    root.child(click(card,hero?.id||'continue',blocking?continueChat:cx=>openNode(hero.id,cx)));
  }
  const filters=['全部动态','结果','需关注'];
  const header=row().h(48).child(one(chosen?'仅看 · '+chosen.title:(day(hero?.at||0)===day(Date.now()/1000)?'今天':'历史')+' · 最新在前',muted).text_size(11));
  if(chosen)header.child(button('clear','清除筛选 ×',reset));
  else header.child(button('filter',filters[s.filter||0]+' ⌄',()=>{s.filter=((s.filter||0)+1)%3;resetHistory();}));
  root.child(header).child(divider());
  const list=scroll(s.events).gap(0);
  if(!history.length)list.child(label(nodes.length?'暂无对应历史':'暂无进展',muted).py(10));
  let date=hero&&day(hero.at);
  const expanded=chosen&&history.find(attention);
  for(const n of history.slice(0,s.limit||30)){
    if(n.report){list.child(summaryRow(n));continue;}
    if(day(n.at)!==date){date=day(n.at);list.child(small(date).py(6));}
    const copy=v_flex().min_w(0).flex_1().gap(4).pt(14).pb(11);
    copy.child(one(n.title,attention(n)?t.ansi3:t.foreground).font_semibold().tooltip(n.title));
    const subtitle=detailOf(n)||note(n);
    if(subtitle)copy.child(fitText(subtitle));
    const item=row().items_start().child(small(time(n.at)).pt(12).w(53)).child(insert(copy,n));
    if(badge(n))item.child(small(' · '+badge(n),accent));
    const card=v_flex().flex_none().when(expanded===n,e=>e.bg(tint(t.ansi5||accent,'14')).rounded(5));
    card.child(click(item,n.id,cx=>openNode(n.id,cx)));
    if(expanded===n){
      const controls=v_flex().pl(60).gap(10).pt(3).pb(18);
      compare(controls,n);
      controls.child(row().child(detailButton(n,'discuss','讨论 '+(threadCount(n)||''))).child(button('inline-quote','引用到输入栏 ↗',cx=>{openNode(n.id,cx);s.quoteDraft=s.drafts.get(n.id);s.quoteScroll=ScrollHandle.new();})));
      card.child(controls);
    }
    list.child(card.child(divider().ml(59)));
  }
  pageMore(list,history.length);historyFooter(list);
  root.child(list);
  return footer(s.frozen!=null?'回看中':'实时',chosen?button('clear-all','返回全部动态',reset):hero?detailButton(hero,'detail','查看节点详情 ›'):null,s.frozen!=null?t.ansi3:t.done);
}
