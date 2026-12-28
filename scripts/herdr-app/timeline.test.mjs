import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';

const source=readFileSync(new URL('./timeline.js',import.meta.url),'utf8').replace(/^import .*$/gm,'').replaceAll('export function','function');
function fixture(){
  const timers=[], calls=[], jobs=[], buttons=new Map(), texts=[], motions=[];
  let terminal='t1';
  function element(){
    let id;
    const proxy=new Proxy({}, {get:(_,name)=>(a,b)=>{
      if(name==='id')id=a;
      if(name==='transition')motions.push([id,a,b.duration]);
      if(name==='child'&&typeof a==='string')texts.push(a);
      if(name==='on_click')buttons.set(id,b??a);
      if(name==='when'&&a)b(proxy);
      return proxy;
    }});
    return proxy;
  }
  let rendering=false;
  const {timeline,prepareTimeline}=runInNewContext(source+'\n;({timeline,prepareTimeline})',{
    div:element,svg:element,h_flex:element,v_flex:element,
    checking:()=>false,current:()=>({address:terminal}),home:()=>'/tmp',
    ScrollHandle:{new:()=>{assert.ok(!rendering);return {scroll_to_item(i){this.index=i;},offset(){return {y:this.y||0};}};}},InputState:{new:()=>{assert.ok(!rendering);return {value:()=> '核对一下'};}},Input:{new:element},
    writeTextFile:async(path,body)=>calls.push(JSON.parse(body))
  });
  const panel={id:'t1',selection:{away:false}};
  const feed={current:'g',objectives:[{id:'g',title:'目标',tasks:[{id:'a',title:'构建',status:'completed'}]},{id:'old',title:'旧目标',tasks:[]}],
    nodes:['old','other','linked'].map((id,i)=>({id,at:123,title:id,task_ids:i===2?['a']:[],objective_id:i?'g':'old'})),
    thread:{id:'other',comments:[{role:'user',text:'其他讨论'}]},reports:[{minutes:60,start:1,end:3601,text:'小时报告'}]};
  const cx={timer:{after(ms,fn){timers.push(()=>fn(cx));}},notify(){},stop_propagation(){},spawn(fn){jobs.push(fn(cx));}};
  function render(){motions.length=0;texts.length=0;buttons.clear();prepareTimeline(panel.selection,feed,cx);rendering=true;timeline(panel,{timeline:feed,context:{session:'s'}},{},cx);rendering=false;}
  render();
  return {timers,texts,motions,calls,feed,state:panel.selection,leave:()=>terminal='t2',render,async click(name){const fn=buttons.get('timeline-'+name);assert.ok(fn,name);fn(null,cx);await Promise.all(jobs);render();}};
}
test('filter preserves plan, reset, history and report period',async()=>{
  const {click,texts}=fixture();
  await click('taska');assert.ok(texts.includes('linked')&&texts.includes('构建')&&!texts.includes('other'));
  await click('clear');assert.ok(texts.includes('other'));
  await click('goalold');assert.ok(texts.includes('old')&&!texts.includes('linked'));
  await click('reports');assert.ok(!texts.includes('小时报告'));await click('period60');assert.ok(texts.includes('小时报告'));
});
test('thread, quote and question use stable session and node even after a refresh',async()=>{
  const {click,texts,calls,feed,render,leave}=fixture();await click('linked');
  assert.ok(!texts.includes('其他讨论'));
  feed.nodes.push({...feed.nodes.at(-1),id:'latest'});render();
  await click('quote');assert.equal(calls.length,1);await click('confirm-quote');assert.deepEqual(calls[1],{session:'s',node:'linked',action:'quote',text:'核对一下'});
  await click('ask');assert.equal(calls[2].action,'ask');
  leave();await click('quote');await click('confirm-quote');assert.equal(calls.length,3);
  await click('cancel-quote');await click('back');assert.ok(texts.includes('other'));
});

test('quote confirmation preserves the draft and cancel never submits',async()=>{
  const {feed,click,state,texts,calls}=fixture();
  feed.thread={id:'linked',busy:true,comments:[{role:'assistant',text:'回答'}]};
  feed.nodes[2].evidence='测试记录';
  await click('linked');await click('ask');assert.equal(calls.length,1);
  await click('reference');assert.equal(state.detail.index,0);assert.ok(texts.includes('依据 · 测试记录'));
  const draft=state.drafts.get('linked');
  await click('quote');assert.equal(state.quoteDraft,draft);assert.ok(texts.includes('不会自动发送'));
  await click('cancel-quote');assert.equal(state.drafts.get('linked'),draft);assert.equal(calls.length,1);
  assert.ok(texts.includes('回答'));
});

test('source preview expands and restores parent after child and discussion',async()=>{
  const {feed,click,texts,state}=fixture();
  feed.reports=[{id:'child',minutes:15,start:0,end:900,text:'子正文'},
    {id:'parent',minutes:60,start:0,end:3600,text:'父正文',progress:['摘要'],nodeIds:['old','other','linked'],childReportIds:['child']}];
  await click('reports');await click('period60');await click('report-parent');
  assert.ok(texts.includes('查看全部来源  ›')&&!texts.join('').includes('linked'));
  await click('all-sources');await click('source-linked');await click('return-node');
  assert.equal(state.report,'parent');await click('raw');await click('child-child');
  assert.ok(!state.allSources&&!state.raw);await click('detail-back');
  assert.ok(texts.includes('父正文')&&texts.includes('收起来源 ‹'));
  await click('all-sources');assert.ok(!texts.join('').includes('linked'));
});

test('unfinished period keeps reading time and fallback only reads saved reports',async()=>{
  const {feed,click,texts,state,calls}=fixture();
  const start=Math.floor(Date.now()/14400000)*14400;
  feed.reports=[{id:'short',minutes:15,start,end:start+900,text:'已存摘要'}];
  await click('reports');await click('period240');
  assert.ok(texts.includes('当前时段尚未结束'));assert.equal(state.anchor,start+450);
  await click('fallback');assert.equal(state.minutes,15);assert.ok(texts.includes('已存摘要'));
  await click('period240');await click('return-list');assert.equal(state.anchor,start+450);
  assert.equal(calls.length,0);
});

test('return distinguishes routine events from important updates and supports dismissal',async()=>{
  const {state,feed,render,texts,click}=fixture();
  feed.revision=1;render();state.away=true;
  feed.revision=2;feed.nodes.push({...feed.nodes.at(-1),seq:2,id:'new',kind:'progress'});render();
  assert.ok(texts.includes('新增 1 条'));assert.equal(state.brief.important.length,0);
  await click('catch-up');state.away=true;
  feed.revision=3;feed.nodes.push({...feed.nodes.at(-1),seq:3,id:'choice',kind:'decision',title:'回访判断'});render();
  assert.ok(texts.includes('离开期间 · 新增 1 条'));assert.equal(state.brief.important[0].id,'choice');
  await click('catch-up');render();assert.equal(state.brief,null);
});
test('reading stays anchored through rollups, sources, node discussion and back',async()=>{
  const {click,feed,state,texts,render,motions}=fixture();
  feed.reports=[
    {id:'a',minutes:15,start:0,end:900,text:'旧报告。后续内容'},
    {id:'b',minutes:15,start:900,end:1800,text:'正文',progress:['已提交，未部署。'],userActions:['选一个窗口'],nodeIds:['old']},
    {id:'h',minutes:60,start:0,end:3600,text:'小时报告',childReportIds:['a','b']}
  ];
  await click('reports');assert.ok(texts.indexOf('已提交，未部署。')<texts.indexOf('旧报告。'));
  assert.ok(!texts.includes('正文')&&texts.includes('需要你'));
  assert.ok(motions.some(([id,k,d])=>id==='report-pointer'&&k==='left'&&d===210));
  await click('period60');assert.equal(state.anchor,1350);
  await click('report-h');const scroll=state.reader;
  await click('child-b');assert.ok(texts.includes('选一个窗口'));
  await click('source-old');assert.equal(state.node,'old');await click('back');assert.equal(state.report,'b');
  await click('raw');assert.ok(texts.includes('正文'));await click('return');assert.equal(state.reader,scroll);
  await click('return');await click('period15');assert.equal(state.anchor,1350);
  feed.reports.push({id:'c',minutes:15,start:1800,end:2700,text:'新报告'});render();
  await click('period60');await click('period15');assert.equal(state.reportScroll.index,1);
  await click('period240');assert.ok(texts.includes('当前粒度暂无报告'));
  await click('settings');await click('reduce');await click('return');assert.equal(motions.length,0);
  await click('return');await click('fold');assert.equal(motions.length,0);
});
test('history stays put until return to current and worker updates do not steal focus',async()=>{
  const {feed,state,click,render,texts,motions}=fixture();
  feed.nodes.forEach((n,i)=>n.seq=i+1);feed.revision=3;render();state.events.y=22;
  feed.nodes.push({...feed.nodes.at(-1),seq:4,title:'新结果',kind:'result',id:'new'});feed.revision=4;render();
  assert.ok(!texts.includes('新结果')&&texts.includes('新增 1 条 · 返回当前'));
  await click('now');assert.ok(texts.includes('新结果'));
  assert.ok(motions.some(([id,k,d])=>id==='rail-a'&&k==='opacity'&&d===150));
  await click('filter');assert.ok(!texts.includes('other'));
  await click('fold');assert.ok(motions.some(([id,k,d])=>id==='timeline-tasks'&&k==='height'&&d===180));
});

test('current goal resumes after leaving history, preserving explicit browsing until then',async()=>{
  const {click,texts,render,state}=fixture();
  await click('goalold');render();assert.ok(texts.includes('正在查看历史目标'));
  state.away=true;render();assert.equal(state.activeGoal,'g');assert.ok(texts.includes('linked'));
});
test('separate result fields survive details and delegation IDs stay private',async()=>{
  const {feed,texts,render,click}=fixture();
  Object.assign(feed.nodes[2],{metric:'38 px → 10 px',verification:'缩放通过',evidence:'位置截图',detail:'长说明'.repeat(60)});
  Object.assign(feed.nodes[1],{kind:'delegation',detail:'session_hog_124_xyz'});render();
  assert.ok(texts.includes('hog')&&!texts.join('').includes('session_hog'));
  for(const key of ['38 px','10 px','缩放通过','依据 · 位置截图','长说明'.repeat(60)])assert.ok(texts.includes(key));
  await click('linked');assert.ok(texts.join('').includes('位置截图'));
  await click('proof');assert.ok(texts.includes('缩放通过'));
});
test('legacy reports have no invented sources, footer returns to live',async()=>{
  const {click,texts}=fixture();await click('reports');await click('period60');
  assert.ok(texts.includes('原文 ›')&&!texts.join('').includes('条来源'));
  await click('return-live');assert.ok(texts.includes('linked'));
});
test('fade only for new events, never polling, replay or reduced motion',()=>{
  const {feed,render,state,timers}=fixture();
  feed.revision=3;render();
  feed.nodes.push({...feed.nodes.at(-1),id:'added',kind:'result',seq:4});
  feed.revision=4;render();render();
  assert.ok(state.arrivals.has('added'));assert.equal(timers.length,1);
  timers.pop()();render();assert.equal(state.arrivals,null);
  state.reduce=true;feed.revision=5;feed.nodes.push({...feed.nodes.at(-1),id:'silent',seq:5});render();
  assert.equal(timers.length,0);
});

test('finished goal leads with the result and opens later verification separately',async()=>{
  const {feed,render,click,state,texts}=fixture();
  const goal=feed.objectives[0];
  goal.status='completed';
  const base=feed.nodes[2];
  feed.nodes=[
    {...base,id:'before',seq:1,kind:'verification',title:'初检',evidence:'初检截图'},
    {...base,id:'release',seq:2,kind:'result',title:'发布完成',detail:'版本已上线',evidence:'发布日志'},
    {...base,id:'check',seq:3,kind:'verification',title:'回归通过',evidence:'回归截图'}
  ];
  render();
  const summary=texts.slice(0,texts.indexOf('关键进展'));
  assert.ok(texts.includes('关键进展'));
  assert.deepEqual(summary.filter(t=>['已交付','发布完成','版本已上线','发布日志','回归截图','初检截图'].includes(t)),
    ['已交付','发布完成','版本已上线','发布日志','回归截图']);
  for(const [button,id] of [['outcome','release'],['proof-release','release'],['proof-check','check']]){
    await click(button);assert.equal(state.node,id);
    await click('back');assert.ok(texts.includes('版本已上线'));
  }
  await click('raw-events');assert.ok(!texts.includes('已交付')&&texts.includes('发布完成'));
  await click('release');assert.equal(state.node,'release');
  await click('back');assert.ok(texts.includes('关键进展 ↗'));
  await click('raw-events');assert.ok(texts.includes('已交付')&&texts.includes('回归截图'));
  goal.status='needs_review';render();
  assert.ok(texts.includes('待确认')&&texts.includes('前往主对话反馈 ↗')&&!texts.includes('已交付'));
  goal.status='completed';render();
  assert.ok(texts.includes('已交付')&&!texts.includes('前往主对话反馈 ↗'));
});

test('multi-phase focus survives folding and clearing restores all events',async()=>{
  const {feed,render,click,state,texts}=fixture();
  const goal=feed.objectives[0];
  goal.status='in_progress';
  goal.tasks[0].phase=1;
  goal.tasks.push({id:'b',phase:2,title:'验收',status:'in_progress'});
  feed.nodes[1].task_ids=['b'];
  render();
  assert.ok(!texts.includes('构建')&&texts.includes('验收'));
  await click('phase-1');assert.ok(texts.includes('构建'));
  await click('taska');assert.equal(state.task,'a');
  assert.ok(texts.includes('linked')&&!texts.includes('other'));
  await click('fold');assert.ok(texts.includes('构建')&&!texts.includes('验收'));
  await click('fold');assert.ok(texts.includes('构建')&&texts.includes('验收'));
  assert.ok(texts.includes('linked')&&!texts.includes('other'));
  await click('clear');assert.equal(state.task,null);
  assert.ok(texts.includes('linked')&&texts.includes('other'));
  await click('phase-1');await click('fold');await click('fold');
  assert.ok(!texts.includes('构建')&&texts.includes('验收'));
  await click('taskb');assert.ok(texts.includes('other')&&!texts.includes('linked'));
  await click('taskb');assert.ok(texts.includes('other')&&texts.includes('linked'));
});

test('review keeps stale worker snapshots in raw history and shows the submitted evidence',async()=>{
  const {feed,render,click,texts,state}=fixture();
  feed.objectives[0].status='needs_review';
  Object.assign(feed.nodes[1],{kind:'delegation',title:'旧委派',status:'pending',task_ids:['retired']});
  Object.assign(feed.nodes[2],{kind:'result',title:'已提交',verification:'待手测',metric:'12 项通过'});
  render();
  assert.ok(texts.includes('待确认')&&texts.includes('待手测')&&texts.includes('12 项通过'));
  assert.ok(!texts.includes('旧委派')&&!texts.includes('构建'));
  await click('review-tasks');assert.ok(texts.includes('构建'));
  await click('review-tasks');await click('outcome');assert.equal(state.proof,true);
  await click('back');await click('raw-events');assert.ok(texts.includes('旧委派'));
  await click('raw-events');assert.ok(!texts.includes('旧委派'));
});

test('archived delivery has a compact count and preserves navigation and raw evidence',async()=>{
  const {feed,render,click,texts,state}=fixture();
  Object.assign(feed.objectives[1],{status:'completed',tasks:[{id:'b',title:'核查',status:'completed'}]});
  Object.assign(feed.nodes[0],{kind:'result',metric:'12 项通过',verification:'待手测'});
  render();await click('goalold');
  assert.ok(texts.includes('1 / 1 项完成')&&texts.includes('12 项通过'));
  await click('review-evidence');assert.equal(state.proof,true);assert.ok(texts.includes('待手测'));
  await click('back');await click('now');assert.equal(state.activeGoal,'g');
});
test('review separates measured counts and explicit checks without inferring passes',()=>{
  const {feed,render,texts}=fixture();feed.objectives[0].status='needs_review';
  Object.assign(feed.nodes[2],{kind:'result',title:'请试用拖动手感',detail:'位置恢复已通过，可选快 / 慢',metric:'92 项定向测试通过，16 个原生场景，11 个终端状态检查'});
  render();for(const part of ['位置恢复','已通过','拖动手感','请试用','快 / 慢','定向测试','92 项通过','原生场景','16 个','终端状态检查','11 个'])assert.ok(texts.includes(part),part);
  assert.ok(!texts.includes('16 个通过'));
});

test('folded history keeps the reading position and opens a past objective',async()=>{
  const {feed,click,render,state,texts}=fixture();
  feed.revision=3;feed.nodes.forEach((n,i)=>n.seq=i+1);
  feed.objectives[0].tasks.push({id:'b',phase:2,status:'in_progress',title:'测试'});
  render();state.events.y=-60;render();await click('fold');
  assert.ok(texts.includes('已暂停跟随')&&texts.includes('1 条'));
  await click('past-old');assert.equal(state.activeGoal,'old');
  await click('now');assert.equal(state.activeGoal,'g');assert.equal(state.frozen,null);
  await click('resume-b');assert.equal(state.task,'b');assert.equal(state.folded,false);
});

test('extra tracks expand without hiding the selected task',async()=>{
  const {feed,click,render,state,texts}=fixture();
  feed.objectives[0].tasks=Array.from({length:6},(_,i)=>({id:String(i),phase:i<4?1:2,title:'任务'+i,status:'in_progress'}));
  render();assert.ok(texts.includes('另有 2 项 · 展开')&&!texts.includes('任务5'));
  await click('expand-tracks');await click('task5');await click('expand-tracks');
  assert.equal(state.task,'5');assert.ok(texts.includes('任务5')&&texts.includes('另有 1 项 · 展开'));
});

test('sparse delivery preserves real milestones and leaves goal updates unnumbered',async()=>{
  const {feed,render,click,texts,state}=fixture();
  const goal=feed.objectives[0];goal.status='completed';
  const node=(id,kind,seq,data={})=>({id,kind,seq,at:seq,objective_id:'g',title:id,task_ids:[],...data});
  const completed={status:'completed',task_ids:['a']};
  const verification='交接记录显示 11 个连接会话，0 次保存失败，0 个忙碌会话跳过。';
  feed.nodes=[node('旧快照','task',1,completed),node('旧委派','delegation',2,completed),
    node('构建完成','task',3,completed),node('原生回放','verification',4),
    node('已上线','result',5,{verification,metric:'74 项定向测试通过，22 张原生图，20 张终端图'})];
  render();
  for(const text of ['74 项通过','22 张','20 张','查看证据 ↗','构建完成','原生回放'])assert.ok(texts.includes(text),text);
  assert.ok(!texts.includes('旧快照')&&!texts.includes('旧委派')&&!texts.includes('22 张通过'));
  assert.equal(texts.filter(t=>t==='01').length,1);
  await click('proof-已上线');assert.ok(state.proof&&texts.includes(verification));
  await click('back');await click('raw-events');assert.ok(texts.includes('旧快照')&&texts.includes('旧委派'));
});

test('delivery connects real task boundaries and keeps the full handoff behind evidence',async()=>{
  const {feed,render,click,texts}=fixture();
  feed.objectives[0].status='completed';
  const base={objective_id:'g',kind:'task',task_ids:['a'],title:'发布'};
  const verification='交接记录显示 11 个连接会话，0 次保存失败，0 个忙碌会话跳过。';
  feed.nodes=[
    {...base,id:'start',seq:1,at:10,status:'in_progress'},
    {...base,id:'update',seq:2,at:12,task_ids:[],kind:'progress',title:'回放'},
    {...base,id:'end',seq:3,at:20,status:'completed'},
    {...base,id:'published',seq:4,at:21,task_ids:[],kind:'result',title:'双端已部署，版本为 b347b8a18',verification,metric:'74 项测试通过，22 张原生图，20 张终端图'}
  ];
  render();
  assert.equal(texts.filter(t=>t==='01').length,2);
  assert.ok(texts.indexOf('开始执行')<texts.indexOf('回放')&&texts.includes('开始执行'));
  assert.ok(texts.includes('版本  b347b8a18')&&!texts.includes(verification));
  await click('proof-published');assert.ok(texts.includes(verification));
});

test('activity-only delivery keeps the original handoff and hides a copied terminal batch',async()=>{
  const {feed,render,click,texts}=fixture();
  const goal=feed.objectives[0];goal.status='completed';
  feed.objectives.unshift({...goal,id:'prior'});
  const event={objective_id:'g',task_ids:[],status:''};
  const verification='39 项通过，原生复拍 300 和 388 px，模块错误 0。';
  feed.nodes=[{...event,id:'work',title:'压缩版本证据',at:1,seq:1,kind:'progress'},
    {...event,id:'stale',at:2,seq:2,kind:'task',title:'构建',status:'completed',task_ids:['a']},
    {...event,id:'done',at:2,seq:3,kind:'result',title:'已更新',evidence:'c119f97df',verification}];
  render();assert.ok(texts.includes('按记录整理')&&!texts.includes('构建'));
  for(const label of ['39 项通过','原生复拍 300 和 388 px，模块错误 0。','版本  c119f97df'])assert.ok(texts.includes(label),label);
  assert.ok(texts.lastIndexOf('已更新')>texts.indexOf('压缩版本证据'));
  await click('index-expand');await click('index-work');assert.ok(texts.includes('压缩版本证据'));await click('back');await click('index-fold');
  await click('index-line-done-0');assert.ok(texts.includes(verification));await click('back');
  await click('proof-done');assert.ok(texts.includes(verification));await click('back');
  await click('raw-events');assert.ok(texts.includes('构建'));await click('raw-events');
  goal.tasks=[...goal.tasks,{id:'b',owner:'bee',status:'pending',title:'后续任务'}];
  feed.nodes.push({...event,id:'later',kind:'delegation',title:'后续任务',seq:4,at:3,source:'worker:b:bee',task_ids:['b']});
  render();assert.ok(texts.includes('2 组')&&!texts.includes('后续任务'));
  await click('raw-events');assert.ok(texts.includes('后续任务'));await click('raw-events');
  goal.tasks.push({id:'c',title:'候选版',phase:2,status:'completed'});
  feed.nodes.push({...event,id:'release',kind:'task',title:'候选版',status:'completed',seq:5,at:4,task_ids:['c']});
  render();assert.ok(texts.includes('2 组')&&!texts.includes('候选版')&&!texts.includes('构建'));
  await click('raw-events');assert.ok(texts.includes('候选版'));await click('raw-events');
  feed.nodes[0].task_ids=['a'];render();assert.ok(texts.includes('Todo')&&texts.includes('1 / 1'));
});


test('grouped delivery lines open their original node and never promote a negative check',async()=>{
  const {feed,render,click,texts,state}=fixture();
  Object.assign(feed.objectives[0],{tasks:[],status:'completed'});
  const common={objective_id:'g',task_ids:[],status:''};
  feed.nodes=[{...common,id:'a',at:1,seq:1,kind:'progress',title:'调整轨道并压缩证据，39 项交互回归通过',detail:'同宽回放继续核对节点。'},
    {...common,id:'b',at:2,seq:2,kind:'result',title:'面板已更新，恢复分组',verification:'39 项通过，原生复拍两个宽度，模块错误 0。'}];
  render();for(const v of ['调整轨道','交互回归','同宽回放','原生复拍两个宽度','面板已更新'])assert.ok(texts.includes(v),v);
  for(const [name,id] of [['a-2','a'],['b-1','b']]){
    await click('index-line-'+name);assert.equal(state.node,id);assert.ok(state.proof);await click('back');
  }
  feed.nodes[0].title='调整轨道，3 项未通过';render();assert.ok(texts.includes('调整轨道，3 项未通过')&&!texts.includes('3 项通过'));
});
