import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';

const source=readFileSync(new URL('./timeline.js',import.meta.url),'utf8').replace(/^import .*$/gm,'').replaceAll('export function','function');
function fixture(theme={},clock=Date,writeError=false){
  const styles=new Map();
  const hovered=new Set(),tooltips=[],tips=new Map(), timers=[], calls=[], jobs=[], buttons=new Map(), texts=[], motions=[];
  let terminal='t1';
  const mounted=new WeakSet();
  function element(){
    let id,text;
    const props={};
    const proxy=new Proxy({}, {get:(_,name)=>(a,b)=>{
      assert.ok(!mounted.has(proxy),'Cannot change a GPUI element after adding it to a parent');
      if(name==='child'&&a&&typeof a==='object'){
        assert.ok(!mounted.has(a),'GPUI elements are single use');
        mounted.add(a);
      }
      if(name==='id')styles.set(id=a,props);
      if(['bg','opacity','top','bottom','left','size','on_hover','on_mouse_down','on_mouse_up'].includes(name))props[name]=b??a;
      if(name==='hover'){hovered.add(id);a({bg:color=>props.hoverBg=color});}
      if(name==='tooltip')tooltips.push(a);
      if(name==='tooltip'&&id)tips.set(id,a);
      if(id==='timeline-tasks'&&(name==='h'||name==='track_scroll'))callsForTasks.push([name,a]);
      if(name==='transition'){assert.ok(['opacity','width','height','left','top'].includes(a),a);motions.push([id,a,b.duration]);}
      if(name==='child'&&typeof a==='string')texts.push(text=a);
      if(name==='truncate'&&text)truncated.add(text);
      if(name==='on_click')buttons.set(id,b??a);
      if(name==='when'&&a)b(proxy);
      return proxy;
    }});
    return proxy;
  }
  const callsForTasks=[],truncated=new Set();
  let rendering=false;
  const {timeline,prepareTimeline}=runInNewContext(source+'\n;({timeline,prepareTimeline})',{
    Date:clock,div:element,svg:element,h_flex:element,v_flex:element,
    checking:()=>false,current:()=>({address:terminal}),home:()=>'/tmp',
    ScrollHandle:{new:()=>{assert.ok(!rendering);return {scroll_to_item(i){this.index=i;},offset(){return {y:this.y||0};},content_size(){return {height:300};}};}},InputState:{new:()=>{assert.ok(!rendering);return {value:()=> '核对一下'};}},Input:{new:element},
    writeTextFile:async(path,body)=>{if(writeError)throw Error('write');calls.push(JSON.parse(body));}
  });
  const panel={id:'t1',selection:{away:false}};
  const feed={current:'g',objectives:[{id:'g',title:'目标',tasks:[{id:'a',title:'构建',status:'completed'}]},{id:'old',title:'旧目标',tasks:[]}],
    nodes:['old','other','linked'].map((id,i)=>({id,at:123,title:id,task_ids:i===2?['a']:[],objective_id:i?'g':'old'})),
    thread:{id:'other',comments:[{role:'user',text:'其他讨论'}]},reports:[{id:'legacy',minutes:60,start:1,end:3601,text:'小时报告'}]};
  const cx={timer:{after(ms,fn){timers.push(()=>fn(cx));}},notify(){},stop_propagation(){},spawn(fn){jobs.push(fn(cx));}};
  function render(){styles.clear();hovered.clear();tooltips.length=0;truncated.clear();motions.length=0;texts.length=0;tips.clear();buttons.clear();prepareTimeline(panel.selection,feed,cx);rendering=true;timeline(panel,{timeline:feed,context:{session:'s'}},theme,cx);rendering=false;}
  render();
  return {
    styles,cx,hovered,tooltips,hasButton:name=>buttons.has('timeline-'+name),
    hasSource:(report,id,title)=>tips.get(`timeline-summary-source-${report}-${id}`)===title,
    panel,truncated,timers,texts,motions,calls,callsForTasks,feed,state:panel.selection,leave:()=>terminal='t2',render,async click(name){const fn=buttons.get('timeline-'+name);assert.ok(fn,name);fn(null,cx);await Promise.all(jobs);render();}};
}
test('long deliveries keep only linked completed tasks and preserve their original numbers',async()=>{
  for(const size of [11,46]){
    const {feed,callsForTasks,render,click,texts}=fixture();
    const tasks=Array.from({length:size},(_,i)=>({id:String(i+1),phase:i<2?1:2,title:'工作'+(i+1),status:'completed'}));
    Object.assign(feed.objectives[0],{tasks,status:'completed'});
    feed.nodes=tasks.slice(-3).map(t=>({id:'node'+t.id,objective_id:'g',title:t.title,kind:'task',at:10,seq:+t.id,status:'completed',task_ids:[t.id]}));
    callsForTasks.length=0;render();
    assert.equal(callsForTasks.find(([name])=>name==='h')[1],90);
    assert.ok(!texts.includes('工作1')&&!texts.includes('阶段 01'));
    assert.ok(texts.includes(size+' / '+size));
    for(const t of tasks.slice(-3))assert.equal(texts.filter(x=>x===t.id.padStart(2,'0')).length,2);
    await click('all-tasks');assert.ok(texts.includes('工作1'));
    assert.equal(callsForTasks.filter(([name])=>name==='h').at(-1)[1],180);
    await click('all-tasks');assert.ok(!texts.includes('工作1'));
  }
});

test('projected Todo uses Core order, keeps plan numbers and restores reading',async()=>{
  const {feed,render,texts,click,state,hasButton,tooltips}=fixture();
  feed.objectives[0].tasks=['completed','pending','in_progress','completed'].map((status,i)=>({
    id:'abcd'[i],title:'任务'+(i+1),status
  }));
  feed.projection=[{id:'linked',level:'overview',labels:['01']}];
  feed.todoSummary=['c','a','b'];
  const titles=()=>texts.filter(x=>/^任务[1-4]$/.test(x));
  render();assert.deepEqual(titles(),['任务3','任务1','任务2']);
  assert.ok(hasButton('fold')&&tooltips.includes('收起任务摘要'));
  assert.ok(!texts.includes('任务摘要  ⌃'));
  const start=texts.indexOf('任务3')-2;
  assert.deepEqual(texts.slice(start,start+9),['●','03','任务3','✓','01','任务1','○','02','任务2']);
  const scroll=state.events;
  await click('fold');assert.deepEqual(titles(),[]);await click('fold');
  await click('all-tasks');assert.deepEqual(titles(),['任务1','任务2','任务3','任务4']);
  await click('cancel-filter');await click('taska');assert.equal(state.task,'a');
  await click('clear');assert.equal(state.events,scroll);
  await click('all-tasks');await click('taskd');await click('apply-filter');
  assert.deepEqual(titles(),['任务3','任务1','任务4']);
  await click('clear');assert.deepEqual(titles(),['任务3','任务1','任务2']);
  feed.todoSummary=[];render();assert.deepEqual(titles(),[]);
});
test('Core puts review ahead of parallel work without taking over a preview or filter',async()=>{
  const {feed,state,texts,render,click}=fixture();
  feed.objectives[0].tasks=['in_progress','needs_review','pending'].map((status,i)=>({id:'abc'[i],title:'任务'+i,status}));
  Object.assign(feed,{projection:[],todoSummary:['b','a','c'],todoAttention:true});
  render();
  assert.deepEqual(texts.filter(x=>/^任务\d$/.test(x)),['任务1','任务0','任务2']);
  const anchor=state.events;
  await click('all-tasks');
  assert.equal(state.previewTask,'b');assert.equal(state.tasks.index,1);assert.equal(state.task,null);
  await click('taskc');feed.todoSummary=['a','c'];render();
  assert.equal(state.previewTask,'c');assert.equal(state.task,null);
  await click('apply-filter');await click('all-tasks');
  assert.equal(state.previewTask,'c');assert.equal(state.task,'c');
  await click('cancel-filter');await click('clear');assert.equal(state.events,anchor);
});
test('picker previews another task across levels without leaking work from another goal',async()=>{
  const {feed,state,render,click,texts}=fixture();
  feed.objectives[0].tasks.push({id:'b',title:'检查',status:'pending'});
  const check={...feed.nodes[2],id:'check',task_ids:['b'],title:'检查结果'};
  feed.nodes.push({...check,id:'foreign',objective_id:'old'},check);
  feed.projection=['foreign','check','linked'].map(id=>({id,level:id==='linked'?'overview':'detail',headline:id+' headline'}));
  feed.todoSummary=['a','b'];
  render();const anchor=state.events;
  await click('taska');await click('all-tasks');await click('taskb');
  assert.equal(state.task,'a');
  assert.ok(texts.includes('关联 1 项工作'));
  assert.ok(texts.some(text=>text.endsWith('check headline')));
  await click('apply-filter');assert.equal(state.task,'b');
  await click('clear');assert.equal(state.events,anchor);
});
test('old snapshots with repeated task IDs keep the first title, number and scroll target',async()=>{
  const {feed,state,render,click,texts}=fixture();
  feed.objectives[0].tasks.push({id:'a',title:'重复项',status:'pending'});
  Object.assign(feed,{projection:[],todoSummary:['missing','a']});
  render();
  assert.ok(texts.includes('构建')&&texts.includes('01')&&!texts.includes('重复项'));
  await click('all-tasks');assert.equal(state.tasks.index,0);
});
test('legacy preview skips unrelated work and replacing a filter retains the original reading position',async()=>{
  const {feed,state,render,click}=fixture();
  feed.objectives[0].tasks.unshift({id:'b',title:'检查',status:'pending'});
  feed.projection=[{id:'linked',level:'overview'}];
  feed.nodes.push({...feed.nodes[2],id:'foreign',objective_id:'old',task_ids:['b']});
  const events=state.events,foldOverrides=new Map([['linked',true]]);
  Object.assign(state,{selected:'linked',expanded:'linked',limit:60,level:'standard',foldOverrides});
  render();await click('filter');
  assert.equal(state.previewTask,'a');assert.equal(state.tasks.index,1);
  await click('apply-filter');await click('all-tasks');await click('taskb');await click('apply-filter');
  assert.equal(state.task,'b');await click('clear-footer');
  assert.equal(state.events,events);assert.equal(state.foldOverrides,foldOverrides);
  assert.equal(state.selected,'linked');assert.equal(state.expanded,'linked');
  assert.equal(state.limit,60);assert.equal(state.level,'standard');
});
test('projected blocked goal keeps progress and task selection across header folding',async()=>{
  for(const [surface,selected] of [['#ffffff','#E0E3F1'],['#111111','#343A53']]){
    const {feed,render,click,texts,styles,tooltips,hasButton}=fixture({surface});
    Object.assign(feed.objectives[0],{status:'blocked',tasks:['completed','blocked','pending'].map((status,i)=>({
      id:'abc'[i],title:'步骤'+i,status
    }))});
    feed.projection=[];render();assert.ok(!hasButton('taskb'));
    Object.assign(feed,{todoSummary:['b','c'],todoAttention:false});
    render();
    assert.ok(hasButton('taskb')&&hasButton('taskc')&&texts.includes('步骤1'));
    const progress='任务  1/3  ›';
    assert.ok(texts.includes(progress)&&texts.includes('依赖中'));
    assert.equal(texts[texts.indexOf(progress)-1],'⌃');
    await click('taskb');
    assert.equal(styles.get('timeline-taskb').bg,selected);
    await click('fold');
    assert.ok(!hasButton('taskb')&&tooltips.includes('展开任务摘要'));
    assert.ok(texts.includes(progress)&&texts.includes('依赖中'));
    assert.equal(texts[texts.indexOf(progress)-1],'⌄');
    await click('fold');
    assert.ok(hasButton('taskb')&&tooltips.includes('收起任务摘要'));
    assert.equal(styles.get('timeline-taskb').bg,selected);
  }
});
test('blocked work follows Core attention and empty summaries differ from legacy snapshots',async()=>{
  const {feed,state,texts,render,click}=fixture();
  feed.objectives[0].tasks=['cancelled','pending','blocked'].map((status,i)=>({id:'abc'[i],title:'任务'+i,status}));
  Object.assign(feed,{projection:[],todoSummary:['c','b'],todoAttention:false});
  render();assert.ok(texts.includes('⌃')&&texts.includes('!'));
  assert.ok(!texts.includes('需要确认  ⌃'));
  await click('all-tasks');assert.equal(state.previewTask,'c');await click('cancel-filter');
  feed.todoAttention=true;render();assert.ok(texts.includes('需要确认  ⌃'));
  await click('fold');assert.ok(texts.includes('需要确认  ⌄'));
  feed.objectives[0].tasks[2].status='in_progress';feed.todoSummary=[];render();
  await click('all-tasks');assert.equal(state.previewTask,'b');await click('cancel-filter');
  delete feed.todoSummary;delete feed.todoAttention;render();
  await click('all-tasks');assert.equal(state.previewTask,'c');
});
test('compact summary hides completed rows and signals confirmation when folded',async()=>{
  const {feed,texts,tooltips,render,click,hasButton,callsForTasks,hovered}=fixture();
  feed.projection=[];
  feed.todoSummary=['a'];
  const tasks=feed.objectives[0].tasks=Array.from({length:38},(_,i)=>({
    id:i===35?'a':'t'+i,title:'任务'+(i+1),status:'completed',caption:'完成'
  }));
  render();
  assert.ok(!hasButton('fold')&&hasButton('all-tasks')&&!texts.includes('任务36'));
  Object.assign(tasks[35],{status:'needs_review',caption:'待确认'});
  render();assert.ok(texts.includes('需要确认  ⌃')&&texts.includes('!'));
  await click('fold');assert.ok(texts.includes('需要确认  ⌄')&&!texts.includes('任务36'));
  tasks[35].status='completed';tasks[37].status='needs_user';render();
  assert.ok(texts.includes('需要确认  ⌄'));
  feed.todoSummary=[];feed.objectives[0].tasks=[];render();
  assert.ok(!hasButton('fold')&&!hasButton('all-tasks'));
});
test('filter preserves plan, reset, history and report period',async()=>{
  const {click,texts}=fixture();
  await click('taska');assert.ok(texts.includes('linked')&&texts.includes('构建')&&!texts.includes('other'));
  await click('clear');assert.ok(texts.includes('other'));
  await click('goals');await click('goalold');assert.ok(texts.includes('old')&&!texts.includes('linked'));
  await click('goals');await click('goalg');await click('reports');assert.ok(!texts.includes('小时报告'));await click('period60');assert.ok(texts.includes('小时报告'));
});
test('thread, quote and question use stable session and node even after a refresh',async()=>{
  const {click,texts,calls,feed,render,leave,state}=fixture();
  await click('linked');assert.equal(calls.length,0);await click('proof-linked');
  assert.ok(!texts.join('').includes('其他讨论'));
  feed.nodes.push({...feed.nodes.at(-1),id:'latest'});render();
  await click('discussion');await click('ask');assert.deepEqual(calls[1],{session:'s',node:'linked',action:'ask',text:'核对一下'});
  await click('quote');
  assert.deepEqual(calls[2],{session:'s',node:'linked',action:'quote',text:''});
  assert.equal(state.node,'linked');await click('back');
  assert.equal(state.expanded,'linked');
  leave();await click('quote-linked');assert.equal(calls.length,3);
});

test('one click quotes only the source and preserves unsent discussion text',async()=>{
  const {feed,click,state,texts,calls}=fixture();
  feed.thread={id:'linked',busy:true,comments:[{role:'assistant',text:'回答'}]};
  feed.nodes[2].evidence='测试记录';
  await click('linked');assert.ok(texts.includes('测试记录'));
  await click('proof-linked');await click('ask');assert.equal(calls.length,1);
  assert.ok(texts.includes('公开进展原文')&&texts.includes('测试记录'));
  const draft=state.drafts.get('linked');
  await click('quote');assert.equal(state.drafts.get('linked'),draft);
  assert.deepEqual(calls.slice(1),[{session:'s',node:'linked',action:'quote',text:''}]);
  assert.ok(texts.includes('助手 · 回答'));
});

test('source preview expands and restores parent after child and discussion',async()=>{
  const {hasSource,feed,click,texts,state}=fixture();
  feed.reports=[{id:'child',minutes:15,start:0,end:900,text:'子正文'},
    {id:'parent',minutes:60,start:0,end:3600,text:'父正文',progress:['摘要'],nodeIds:['old','other','linked'],childReportIds:['child']}];
  await click('reports');await click('period60');await click('summary-parent');
  assert.ok(texts.includes('查看 4 条来源 ›')&&!hasSource('parent','linked','linked'));
  await click('all-sources');await click('summary-source-parent-linked');await click('back');
  assert.equal(state.inlineReport,'parent');await click('raw');await click('child-child');
  assert.ok(!state.allSources&&!state.raw);await click('detail-back');
  assert.ok(texts.includes('父正文')&&texts.includes('收起来源 ⌃'));
  await click('all-sources');assert.ok(!hasSource('parent','linked','linked'));
});

test('unfinished period keeps reading time and fallback only reads saved reports',async()=>{
  // A saved 15-minute report inside a still-open four-hour window.
  const start=14400;
  const {feed,click,texts,state,calls}=fixture({},class extends Date {
    static now(){return (start+1800)*1000;}
  });
  feed.reports=[{id:'short',minutes:15,start,end:start+900,text:'已存摘要'}];
  await click('reports');await click('period240');
  assert.ok(texts.includes('当前时段尚未结束'));assert.equal(state.anchor,start+450);
  await click('fallback');assert.equal(state.minutes,15);assert.ok(texts.includes('已存摘要'));
  await click('period240');await click('fallback');assert.equal(state.anchor,start+450);
  assert.equal(calls.length,0);
});

test('return distinguishes routine events from important updates and supports dismissal',async()=>{
  const {state,feed,render,texts,click}=fixture();
  feed.revision=1;render();state.away=true;
  feed.revision=2;feed.nodes.push({...feed.nodes.at(-1),seq:2,id:'new',kind:'progress'});render();
  assert.ok(texts.includes('新增 1 条 ↑'));assert.equal(state.brief.important.length,0);
  await click('catch-up');state.away=true;
  feed.revision=3;feed.nodes.push({...feed.nodes.at(-1),seq:3,id:'choice',kind:'decision',title:'回访判断'});render();
  assert.ok(texts.includes('离开期间'));assert.equal(state.brief.important[0].id,'choice');
  await click('catch-up');render();assert.equal(state.brief,null);
});

test('mixed objectives are ordered by event.at across target groups',()=>{
  const {feed,render,texts}=fixture();
  feed.nodes=[
    {id:'old-target',objective_id:'old',kind:'progress',title:'旧目标事件',at:300,task_ids:[]},
    {id:'current-target',objective_id:'g',kind:'progress',title:'当前目标事件',at:100,task_ids:[]},
    {id:'new-target',objective_id:'old',kind:'decision',title:'跨目标较新事件',at:200,task_ids:[]},
  ];
  feed.current='g';
  // Expected contract: visible feed order is 300, 200, 100 while target selection
  // remains available for task filtering.
  render();
  assert.deepEqual(texts.filter(x=>x.endsWith('事件')),['旧目标事件','跨目标较新事件','当前目标事件']);
});

test('event task_ids render task numbers at the end of the row',()=>{
  const {feed,render,texts}=fixture();
  feed.objectives[0].tasks=[{id:'a',title:'构建',status:'completed'}];
  feed.nodes=[{id:'ref',objective_id:'g',kind:'progress',title:'已完成构建',at:100,task_ids:['a']}];
  render();
  assert.equal(texts[texts.indexOf('已完成构建')+1],'01');
});

test('collapsed summaries preserve deployment status and similar product names',async()=>{
  const {feed,render,texts,truncated,click}=fixture();await click('reports');
  for(const title of ['桌面和终端窄栏结论截断已修复并在回放中验证，本地提交未推送或部署。','白鹭洲站 Luma-Q7 已完成声学校准，白鹭州站 Luma-Q7S 暂缓校准。']){
    feed.reports=[{id:'brief',minutes:15,start:0,end:900,progress:[title],text:'进展 · '+title}];
    render();assert.ok(texts.includes(title)&&!truncated.has(title));
  }
});

test('structured summary keeps one conclusion and quotes it separately from the sources',async()=>{
  const {feed,state,texts,calls,click,render,hasButton}=fixture();
  feed.reports=[{id:'brief',minutes:15,start:0,end:900,progress:['测试通过。'],next:['测试通过','检查正式窗口。'],
    text:'进展 · 测试通过。\n下一步 · 测试通过\n检查正式窗口。',nodeIds:['linked'],model:'internal'}];
  render();await click('reports');await click('summary-brief');
  assert.ok(!hasButton('raw')&&!hasButton('summary-source-brief-linked'));
  assert.ok(texts.includes('检查正式窗口。')&&!texts.includes('测试通过')&&!texts.includes('internal'));
  const scroll=state.events;
  await click('quote-summary-brief');
  assert.deepEqual(calls,[{session:'s',node:'brief',action:'quote',text:''}]);
  assert.equal(state.inlineReport,'brief');assert.equal(state.events,scroll);
});

test('saved summary opens separately and links back to its source event',async()=>{
  const {hasSource,feed,render,texts,click,state,calls}=fixture();
  feed.reports=[{id:'summary',minutes:15,start:0,end:900,text:'阶段摘要',nodeIds:['linked']}];
  render();
  assert.ok(!texts.includes('阶段摘要'));await click('reports');assert.ok(texts.includes('阶段摘要')&&!texts.includes('linked'));
  await click('summary-summary');await click('all-sources');assert.ok(hasSource('summary','linked','linked')&&texts.some(x=>/^\d\d:\d\d  linked$/.test(x)));
  assert.equal(calls.length,0);assert.ok(!state.reports);
  await click('summary-source-summary-linked');assert.equal(state.node,'linked');
  await click('back');assert.ok(hasSource('summary','linked','linked'));
});

test('events without objective or task references remain visible in raw feed',()=>{
  const {feed,render,texts}=fixture();
  feed.nodes=[{id:'unlinked',objective_id:'',kind:'progress',title:'无关联事件',at:100,task_ids:[]}];
  render();
  assert.ok(texts.includes('无关联事件'));
});
test('reading stays anchored through rollups, sources, node discussion and back',async()=>{
  const {click,feed,state,texts,render,motions}=fixture();
  feed.reports=[
    {id:'a',minutes:15,start:0,end:900,text:'旧报告。后续内容'},
    {id:'b',minutes:15,start:900,end:1800,text:'正文',progress:['已提交，未部署。'],userActions:['选一个窗口'],nodeIds:['old']},
    {id:'h',minutes:60,start:0,end:3600,text:'小时报告',childReportIds:['a','b']}
  ];
  await click('reports');assert.ok(texts.indexOf('已提交，未部署。')>=0&&texts.indexOf('已提交，未部署。')<texts.indexOf('旧报告。'));
  await click('summary-b');assert.ok(!texts.includes('正文')&&texts.includes('需要你'));
  assert.ok(!texts.includes('linked')&&!texts.includes('报告详情'));
  await click('period60');assert.equal(state.anchor,1350);
  await click('summary-h');await click('all-sources');const scroll=state.events;
  await click('child-b');await click('all-sources');assert.ok(texts.includes('选一个窗口'));
  await click('summary-source-b-old');assert.equal(state.node,'old');await click('back');assert.equal(state.inlineReport,'b');
  await click('raw');assert.ok(texts.includes('正文'));await click('detail-back');assert.equal(state.events,scroll);
  await click('period15');assert.equal(state.anchor,1350);
  feed.reports.push({id:'c',minutes:15,start:1800,end:2700,text:'新报告'});render();
  await click('period60');await click('period15');assert.equal(state.journal.index,1);
  await click('period240');assert.ok(texts.includes('当前粒度暂无报告'));
  await click('settings');await click('reduce');await click('settings');assert.equal(motions.length,0);
  await click('return-live');await click('fold');assert.equal(motions.length,0);
});
test('history stays put until return to current and worker updates do not steal focus',async()=>{
  const {feed,state,click,render,texts,motions}=fixture();
  feed.nodes.forEach((n,i)=>n.seq=i+1);feed.revision=3;render();state.events.y=22;
  feed.nodes.push({...feed.nodes.at(-1),seq:4,title:'新结果',kind:'result',id:'new'});feed.revision=4;render();
  assert.ok(!texts.includes('新结果')&&texts.includes('1 项更新 ↑'));
  assert.ok(!motions.some(([id])=>id==='arrival-new'));
  await click('updates');assert.ok(texts.includes('新结果'));
  assert.ok(motions.some(([id,k,d])=>id==='arrival-new'&&k==='opacity'&&d===180));
  await click('taska');assert.ok(!texts.includes('other'));
  await click('fold');assert.ok(!texts.includes('构建')&&texts.includes('新结果'));
});

test('current goal resumes after leaving history, preserving explicit browsing until then',async()=>{
  const {click,texts,render,state}=fixture();
  await click('goals');await click('goalold');render();assert.ok(texts.includes('返回当前 ↑'));
  state.away=true;render();assert.equal(state.activeGoal,'g');assert.ok(texts.includes('linked'));
});
test('separate result fields survive details and delegation IDs stay private',async()=>{
  const {feed,texts,render,click}=fixture();
  Object.assign(feed.nodes[2],{metric:'38 px → 10 px',verification:'缩放通过',evidence:'位置截图',detail:'长说明'.repeat(60)});
  Object.assign(feed.nodes[1],{kind:'delegation',detail:'session_hog_124_xyz'});render();
  assert.ok(texts.includes('hog')&&!texts.join('').includes('session_hog'));
  assert.ok(!texts.includes('位置截图'));await click('linked');assert.ok(texts.includes('位置截图'));
  for(const key of ['38 px → 10 px','缩放通过','长说明'.repeat(60)])assert.ok(texts.includes(key));
  await click('proof-linked');assert.ok(texts.includes('缩放通过')&&texts.includes('位置截图'));
});
test('legacy reports have no invented sources, footer returns to live',async()=>{
  const {click,texts}=fixture();await click('reports');await click('period60');
  await click('summary-legacy');assert.ok(texts.includes('小时报告')&&!texts.some(x=>x.startsWith('定位到 ')));
  await click('return-live');assert.ok(!texts.includes('linked'));await click('return-live');assert.ok(texts.includes('linked'));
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

test('finished goal keeps chronological order and opens later verification separately',async()=>{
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
  assert.deepEqual(texts.filter(t=>['初检','发布完成','回归通过'].includes(t)),['回归通过','发布完成','初检']);
  assert.ok(texts.includes('已完成')&&texts.includes('版本已上线'));
  for(const [id,evidence] of [['release','发布日志'],['check','回归截图'],['before','初检截图']]){
    assert.ok(!texts.includes(evidence));await click(id);assert.ok(texts.includes(evidence));
    await click('proof-'+id);assert.equal(state.node,id);assert.ok(texts.includes(evidence));
    await click('back');assert.ok(texts.includes('版本已上线'));
  }
  goal.status='needs_review';render();assert.ok(texts.includes('待确认'));
  goal.status='completed';render();assert.ok(texts.includes('已完成')&&!texts.includes('待确认'));
});

test('multi-phase focus survives folding and clearing restores all events',async()=>{
  const {feed,render,click,state,texts}=fixture();
  const goal=feed.objectives[0];
  goal.status='in_progress';
  goal.tasks[0].phase=1;
  goal.tasks.push({id:'b',phase:2,title:'验收',status:'in_progress'});
  feed.nodes[1].task_ids=['b'];
  render();
  const scroll=state.events;
  await click('linked');await click('tag-linked-a');assert.equal(state.task,'a');
  assert.ok(!texts.includes('other')&&texts.includes('验收'));
  await click('fold');assert.ok(!texts.includes('验收')&&texts.includes('仅任务 01 · 1 项'));
  await click('fold');await click('taskb');assert.ok(texts.includes('other')&&!texts.includes('linked'));
  await click('clear');assert.equal(state.events,scroll);assert.equal(state.expanded,'linked');
  assert.ok(texts.includes('other')&&texts.includes('linked')&&texts.includes('old'));
});

test('review keeps stale worker snapshots in raw history and shows the submitted evidence',async()=>{
  const {feed,render,click,texts,state}=fixture();
  feed.objectives[0].status='needs_review';
  Object.assign(feed.nodes[1],{kind:'delegation',title:'旧委派',status:'pending',task_ids:['retired']});
  Object.assign(feed.nodes[2],{kind:'result',title:'已提交',verification:'待手测',metric:'12 项通过'});
  feed.projection=[{id:'linked',level:'standard'},{id:'other',level:'detail'}];
  render();assert.ok(texts.includes('待确认')&&!texts.includes('旧委派'));await click('linked');
  assert.ok(texts.includes('待手测')&&texts.includes('12 项通过'));
  await click('level-detail');assert.ok(texts.includes('旧委派'));
  await click('proof-other');assert.equal(state.node,'other');
});

test('archived delivery has a compact count and preserves navigation and raw evidence',async()=>{
  const {feed,render,click,texts,state}=fixture();
  Object.assign(feed.objectives[1],{status:'completed',tasks:[{id:'b',title:'核查',status:'completed'}]});
  Object.assign(feed.nodes[0],{kind:'result',metric:'12 项通过',verification:'待手测'});
  render();await click('goals');await click('goalold');await click('old');
  assert.ok(texts.includes('1 / 1')&&texts.includes('12 项通过')&&texts.includes('待手测'));
  await click('level-detail');await click('proof-old');assert.equal(state.node,'old');
  await click('back');await click('now');assert.equal(state.activeGoal,'g');
});
test('review separates measured counts and explicit checks without inferring passes',async()=>{
  const {feed,render,texts,click}=fixture();feed.objectives[0].status='needs_review';
  Object.assign(feed.nodes[2],{kind:'result',title:'请试用拖动手感',detail:'位置恢复已通过，可选快 / 慢',metric:'92 项定向测试通过，16 个原生场景，11 个终端状态检查'});
  render();const result=feed.nodes[2];await click('linked');
  assert.ok([result.title,result.detail,result.metric].every(x=>texts.includes(x)));
  assert.ok(!texts.some(x=>/场景通过|状态检查通过/.test(x)));
});

test('folded history keeps the reading position and opens a past objective',async()=>{
  const {feed,click,render,state,texts}=fixture();
  feed.revision=3;feed.nodes.forEach((n,i)=>n.seq=i+1);
  feed.objectives[0].tasks.push({id:'b',phase:2,status:'in_progress',title:'测试'});
  render();const scroll=state.events;scroll.y=-42;render();
  await click('fold');await click('goals');assert.ok(texts.includes('历史目标 · 旧目标'));
  await click('goals-back');assert.equal(state.events,scroll);assert.equal(state.frozen,3);
  await click('goals');await click('goalold');assert.equal(state.activeGoal,'old');assert.ok(!texts.includes('linked'));
});

test('all tasks expand without hiding the selected task',async()=>{
  const {feed,click,render,state,texts}=fixture();
  feed.objectives[0].tasks=Array.from({length:6},(_,i)=>({id:String(i),phase:i<4?1:2,title:'任务'+i,status:'in_progress'}));
  render();assert.ok(texts.includes('并行中'));assert.ok(texts.includes('任务2')&&!texts.includes('任务5'));
  await click('all-tasks');await click('task5');await click('all-tasks');
  assert.equal(state.task,'5');assert.ok(texts.includes('任务5')&&texts.includes('暂无对应进展'));
  await click('task5');assert.equal(state.task,null);
});

test('compact history retains the task link and reveals evidence without moving the hover target',async()=>{
  const {feed,render,click,texts,hasButton,tooltips}=fixture();
  const past=feed.nodes.at(-1);
  Object.assign(past,{status:'completed',title:'在共享服务重载前保留阅读位置和草稿',detail:'原始核查记录'});
  feed.projection=[{id:'other',level:'overview'},{id:past.id,level:'overview'}];
  render();
  assert.ok(tooltips.includes(past.title)&&hasButton('tag-linked-a'));
  assert.ok(!texts.includes(past.detail));
  await click('linked');assert.ok(texts.includes(past.detail));
  await click('toggle-linked');assert.ok(!texts.includes(past.detail));
  await click('level-standard');assert.ok(texts.includes(past.detail));
  await click('level-overview');assert.ok(!texts.includes(past.detail));
  past.status='failed';render();assert.ok(texts.includes('⊗')&&texts.includes(past.detail));
  past.status='needs_review';render();assert.ok(texts.includes('◆')&&texts.includes('待确认'));
});

test('completed summary uses the header, preserving the full picker and empty progress guidance',async()=>{
  const {feed,render,texts,click}=fixture();
  feed.objectives[0].tasks.push({id:'b',title:'复验',status:'completed'});
  Object.assign(feed,{projection:[],todoSummary:['b','a']});
  render();assert.ok(!texts.includes('复验')&&!texts.includes('构建')&&texts.includes('任务  2/2  ›'));
  assert.ok(texts.includes('当前目标还没有公开进展'));
  await click('all-tasks');assert.ok(texts.includes('构建')&&texts.includes('复验'));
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
  feed.projection=feed.nodes.slice().reverse().map(({id,seq})=>({id,level:seq<3?'detail':'standard',labels:seq<=3?['01']:[]}));
  render();await click('level-standard');
  for(const text of [feed.nodes.at(-1).metric,verification,'构建完成','原生回放'])assert.ok(texts.includes(text),text);
  assert.ok(!texts.includes('旧快照')&&!texts.includes('旧委派')&&!texts.includes('22 张通过'));
  assert.ok(!texts.includes('构建'));
  assert.equal(texts.filter(t=>t==='01').length,1);
  await click('all-tasks');assert.ok(texts.includes('构建'));
  assert.equal(texts.filter(t=>t==='01').length,1);
  await click('cancel-filter');await click('proof-已上线');assert.ok(state.node==='已上线'&&texts.includes(verification));
  await click('back');await click('level-detail');assert.ok(texts.includes('旧快照')&&texts.includes('旧委派'));
});

test('task tags preserve real boundaries and handoff verification',async()=>{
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
  assert.equal(texts.filter(t=>t==='01').length,3);
  assert.deepEqual(texts.filter(x=>['发布','回放'].includes(x)),['发布','回放','发布']);
  assert.ok(texts.includes(feed.nodes[3].title)&&!texts.includes(verification));
  await click('published');await click('proof-published');assert.ok(texts.includes(verification));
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
  render();assert.ok(!texts.includes('Todo')&&!texts.includes(verification));
  await click('done');assert.ok(texts.includes('c119f97df'));
  assert.ok(texts.lastIndexOf('已更新')<texts.indexOf('压缩版本证据')&&texts.includes('已更新'));
  await click('proof-done');assert.ok(texts.includes(verification));await click('back');
  await click('level-detail');assert.ok(texts.includes('构建'));
  goal.tasks=[...goal.tasks,{id:'b',owner:'bee',status:'pending',title:'后续任务'}];
  feed.nodes.push({...event,id:'later',kind:'delegation',title:'后续任务',seq:4,at:3,source:'worker:b:bee',task_ids:['b']});
  render();assert.ok(!texts.includes('Todo')&&texts.includes('后续任务'));
  goal.tasks.push({id:'c',title:'候选版',phase:2,status:'completed'});
  feed.nodes.push({...event,id:'release',kind:'task',title:'候选版',status:'completed',seq:5,at:4,task_ids:['c']});
  render();assert.ok(!texts.includes('Todo')&&texts.includes('候选版'));
  feed.nodes[0].task_ids=['a'];render();assert.ok(texts.includes('Todo')&&texts.includes('1 / 1'));
});


test('delivery excludes a replayed prefix but keeps newly completed and added work',async()=>{
  const {feed,render,click,texts}=fixture();
  const tasks=['旧构建','旧检查','接续任务','新增任务'].map((title,i)=>({id:`t${i}`,title,status:'completed'}));
  Object.assign(feed.objectives[0],{tasks,status:'completed'});
  feed.objectives.unshift({id:'prior',status:'completed',tasks:[tasks[0],tasks[1],{...tasks[2],status:'pending'}]});
  feed.nodes=tasks.map((t,i)=>({...t,objective_id:'g',kind:'task',at:i<2?1:i,seq:i+1,task_ids:[t.id]}));
  feed.nodes.push({id:'done',objective_id:'g',kind:'result',title:'已更新',seq:5,at:5,task_ids:[]});
  render();
  for(const label of ['2 / 2','接续任务','新增任务','01','02'])assert.ok(texts.includes(label),label);
  const plan=texts.slice(0,texts.indexOf('时间线'));
  assert.ok(!plan.includes('旧构建')&&!plan.includes('旧检查')&&plan.includes('接续任务')&&plan.includes('新增任务'));
  await click('level-detail');assert.ok(texts.includes('旧构建')&&texts.includes('旧检查'));
  feed.nodes[4].task_ids=['t0'];render();assert.ok(texts.includes('3 / 3'));
  feed.nodes[1].at=2;render();assert.ok(texts.includes('4 / 4'));
});

test('13D preserves two original nodes without inferred tasks or extra checkpoints',async()=>{
  const {feed,render,click,texts,state}=fixture();
  Object.assign(feed.objectives[0],{tasks:[],status:'completed'});
  const common={objective_id:'g',task_ids:[],status:''};
  feed.nodes=[{...common,id:'a',at:1,seq:1,kind:'progress',title:'调整轨道并压缩证据，39 项交互回归通过',detail:'同宽回放继续核对节点。'},
    {...common,id:'b',at:2,seq:2,kind:'result',title:'面板已更新，恢复分组',verification:'39 项通过，原生复拍两个宽度，模块错误 0。'}];
  render();assert.ok(!texts.includes('Todo')&&!texts.includes('01')&&!texts.includes('按记录整理'));
  assert.equal(texts.filter(t=>/^\d\d:\d\d$/.test(t)).length,1);
  for(const {id,title} of feed.nodes){
    assert.equal(texts.filter(t=>t===title).length,1);
    await click(id);await click('proof-'+id);assert.equal(state.node,id);await click('back');
  }
  feed.nodes[1].at=61;render();
  assert.equal(texts.filter(t=>/^\d\d:\d\d$/.test(t)).length,2);
  feed.nodes[0].title='调整轨道，3 项未通过';render();assert.ok(texts.includes('调整轨道，3 项未通过')&&!texts.includes('3 项通过'));
});

test('expanded delivery connects completed work and excludes a later plan after closing verification',async()=>{
  const {feed,render,click,texts}=fixture();
  const goal=feed.objectives[0];goal.status='completed';
  goal.tasks.push({id:'b',title:'检查',status:'completed'},{id:'c',title:'后续实现',status:'in_progress'},{id:'d',title:'后续待办',status:'pending'});
  const event=(id,seq,status,title)=>({id:'event'+seq,seq,at:seq,objective_id:'g',task_ids:[id],kind:'task',title,status});
  feed.nodes=[event('a',1,'in_progress','构建'),event('a',2,'completed','构建'),event('b',3,'in_progress','检查'),event('b',4,'completed','检查'),
    {...event('b',5,'','通过'),at:4,kind:'verification',task_ids:[]},event('c',6,'in_progress','后续实现')];
  render();await click('fold');await click('all-tasks');
  const plan=texts.slice(0,texts.indexOf('时间线'));
  assert.ok(plan.includes('检查')&&plan.includes('2 / 2')&&!plan.includes('后续实现')&&!plan.includes('后续待办'));
  for(const id of ['01','02'])assert.equal(texts.filter(x=>x===id).length,3);
  await click('level-detail');assert.ok(texts.includes('后续实现'));
  feed.nodes.at(-1).at=4;render();assert.ok(texts.includes('2 / 4'));
});

test('current delivery opens Todo, remembers manual folding by goal and never promotes a discovery',async()=>{
  const {feed,texts,render,click}=fixture();
  feed.objectives[0].status='completed';
  Object.assign(feed.nodes[1],{kind:'discovery',title:'发现细节',task_ids:['a']});
  Object.assign(feed.nodes[2],{kind:'verification',title:'链接已验证'});
  render();assert.ok(texts.includes('构建')&&texts.includes('链接已验证'));
  assert.ok(texts.indexOf('发现细节')>texts.indexOf('时间线'));
  await click('fold');await click('goals');await click('goalold');await click('now');assert.ok(!texts.includes('构建'));
  await click('fold');await click('goals');await click('goalold');await click('now');assert.ok(texts.includes('构建'));
  feed.nodes[2].kind='discovery';render();assert.equal(texts.filter(t=>t==='发现细节').length,1);
});
test('return to live preserves filter and locate reveals the actual task row',async()=>{
  const {feed,click,state,texts,render}=fixture();
  feed.objectives[0].tasks.push({id:'b',title:'当前工作',phase:2,status:'in_progress'});
  feed.nodes[1].task_ids=['b'];feed.nodes.forEach((n,i)=>n.seq=i+1);feed.revision=3;render();
  await click('fold');assert.ok(!texts.includes('当前工作'));
  await click('tag-other-b');assert.equal(state.tasks.index,1);
  assert.equal(state.allTasks,true);assert.equal(state.folded,false);
  assert.ok(texts.includes('当前工作')&&texts.includes('构建')&&texts.includes('收起任务 ⌃'));
  for(const level of ['overview','detail','standard']){
    await click('level-'+level);assert.equal(state.level,level);assert.equal(state.task,'b');
    assert.ok(texts.includes('other')&&!texts.includes('linked')&&!texts.includes('old'));
  }
  state.events.y=-25;render();assert.equal(state.frozen,3);await click('now');
  assert.equal(state.task,'b');assert.equal(state.frozen,null);assert.ok(texts.includes('仅任务 02 · 1 项'));
});
test('reopening reports preserves the anchor and latest is explicit',async()=>{
  const {feed,click,state}=fixture();
  feed.reports=[{id:'one',start:0,end:900,minutes:15,text:'旧报告'}];
  await click('reports');await click('return-live');
  feed.reports.push({id:'two',start:900,end:1800,minutes:15,text:'新报告'});
  await click('reports');assert.equal(state.anchor,450);await click('jump-summary');assert.equal(state.journal.index,1);
  await click('latest');assert.equal(state.anchor,1350);
});
test('review elsewhere is visible, later tasks without nodes remain reachable',async()=>{
  const {feed,click,texts,state,render}=fixture();
  feed.objectives[0].status='completed';
  Object.assign(feed.objectives[1],{title:'另一项',status:'needs_review'});
  feed.objectives.push({id:'follow-up:g',title:'后续计划',tasks:[{id:'y',title:'已取消工作',status:'cancelled'},{id:'x',title:'待构建',status:'pending'}]});
  render();await click('goals');assert.ok(texts.includes('待确认 · 另一项'));
  await click('goalfollow-up:g');assert.ok(texts.includes('待构建'));assert.equal(texts[texts.indexOf('待构建')-1],'01');assert.ok(!texts.includes('已取消工作'));
  await click('goals');await click('goalold');assert.equal(state.activeGoal,'old');await click('now');assert.equal(state.activeGoal,'g');
});

test('compact Todo prioritizes active tasks and omits unlinked completions',async()=>{
  const {feed,texts,click,render}=fixture();
  const goal=feed.objectives[0];
  goal.tasks.push({id:'pending',title:'等待启动',status:'pending'},{id:'running',title:'正在执行',status:'in_progress'});
  feed.nodes[2].task_ids=[];
  render();
  assert.ok(!texts.includes('构建')&&!texts.includes('等待启动')&&texts.includes('正在执行'));
  await click('all-tasks');assert.ok(texts.includes('等待启动')&&texts.includes('正在执行'));
  await click('all-tasks');goal.tasks.pop();render();
  assert.ok(texts.includes('等待启动')&&!texts.includes('构建'));
  goal.tasks.length=1;goal.status='completed';
  feed.nodes[2].kind='verification';
  Object.assign(feed.nodes[1],{objective_id:'old',task_ids:['a']});
  render();assert.ok(texts.includes('1 / 1')&&!texts.includes('构建'));
  await click('all-tasks');assert.ok(texts.includes('构建'));
  await click('all-tasks');assert.ok(!texts.includes('构建'));
  feed.nodes[2].task_ids=['a'];render();assert.ok(texts.includes('构建'));
});

test('mixed rows scope identical task IDs and restore multi-task work once',async()=>{
  const {feed,render,click,texts}=fixture();
  feed.objectives[1].tasks=[{id:'a',title:'分屏'}];
  feed.objectives[0].tasks.push({id:'b',title:'复测',status:'pending'});
  Object.assign(feed.nodes[0],{task_ids:['a'],at:300});
  feed.nodes[2].task_ids=['a','b'];
  render();assert.ok(texts.some(x=>x==='分屏'));
  await click('taska');assert.ok(!texts.includes('old'));
  await click('clear');assert.ok(texts.includes('old'));
  assert.equal(texts.filter(x=>x==='linked').length,1);
  const i=texts.indexOf('linked');assert.deepEqual(texts.slice(i+1,i+3),['01','02']);
});

test('frozen rows and summaries retain exact source versions until now',async()=>{
  const {hasSource,feed,state,render,click,texts,calls}=fixture();
  feed.revision=3;
  feed.nodes.forEach((n,i)=>n.seq=i+1);
  feed.sources={'linked@2':{...feed.nodes[2],id:'linked@2',title:'旧版本'}};
  feed.reports=[{id:'r',minutes:15,start:0,end:900,text:'旧摘要',nodeIds:['linked@2','linked']}];
  render();state.events.y=20;
  feed.nodes[2]={...feed.nodes[2],seq:4,title:'新版本'};
  feed.reports[0]={...feed.reports[0],text:'新摘要'};feed.revision=4;render();
  assert.ok(texts.includes('linked')&&!texts.includes('旧摘要')&&!texts.includes('新摘要'));await click('reports');assert.ok(texts.includes('新摘要'));
  await click('summary-r');await click('all-sources');assert.ok(texts.includes('来源已移出历史')&&!hasSource('r','linked','linked'));
  await click('summary-source-r-linked@2');assert.ok(texts.includes('旧版本'));
  assert.equal(calls.at(-1).node,'linked@2');await click('back');

  await click('summary-quote-r-linked@2');
  assert.deepEqual(calls.at(-1),{session:'s',node:'linked@2',action:'quote',text:''});
  assert.equal(state.node,null);assert.equal(state.inlineReport,'r');
  for(let i=0;i<3;i++)await click('return-live');assert.ok(texts.includes('linked'));await click('now');assert.ok(texts.includes('新版本')&&!texts.includes('新摘要'));
});

test('a goal switch and a new summary wait for return to live',async()=>{
  const {feed,state,render,click,texts}=fixture();
  feed.revision=3;
  feed.nodes.forEach((n,i)=>n.seq=i+1);
  render();state.events.y=20;
  feed.current='old';feed.revision=4;
  feed.reports=[{id:'later',minutes:15,start:0,end:900,text:'新增摘要'}];
  render();
  assert.equal(state.activeGoal,'g');
  assert.ok(!texts.includes('新增摘要')&&!texts.some(t=>t.includes('1 项更新')));
  await click('now');
  assert.equal(state.activeGoal,'old');
  assert.ok(!texts.includes('新增摘要'));await click('reports');assert.ok(texts.includes('新增摘要'));
});

test('switching levels reveals selected work and returns to the previous reading position',async()=>{
  const {feed,state,render,click,hasButton}=fixture();
  feed.revision=7;
  feed.nodes=Array.from({length:80},(_,i)=>({...feed.nodes[2],id:'n'+i,at:100-i}));
  feed.projection=feed.nodes.map((n,i)=>({id:n.id,level:i%2?'detail':'overview'}));
  render();await click('more');await click('n66');
  const overview=state.events;overview.y=-2400;
  await click('level-overview');assert.equal(state.events,overview);
  await click('level-detail');assert.equal(state.events.index,66);assert.ok(hasButton('n66'));
  const detail=state.events;detail.y=-5100;
  await click('proof-n66');await click('back');assert.equal(state.events,detail);
  await click('level-overview');assert.equal(state.events,overview);assert.ok(hasButton('n66'));
  assert.equal(state.expanded,'n66');assert.equal(state.frozen,7);
  await click('filter');await click('taska');await click('apply-filter');
  await click('clear-footer');await click('level-detail');assert.equal(state.events,detail);
  await click('updates');await click('level-overview');assert.notEqual(state.events,overview);
});

test('scrolling without selecting keeps separate positions and never leaks them after a revision rollback',async()=>{
  const {feed,state,render,click}=fixture();
  feed.revision=2;
  feed.projection=feed.nodes.map(n=>({id:n.id,level:'overview'}));
  render();const overview=state.events;overview.y=120;render();
  await click('level-standard');const standard=state.events;assert.notEqual(standard,overview);assert.equal(standard.index,1);
  standard.y=260;await click('level-overview');assert.equal(state.events.y,120);
  await click('level-standard');assert.equal(state.events.y,260);
  feed.revision=1;render();await click('level-overview');assert.notEqual(state.events,overview);
});

test('Core order, cumulative levels, labels and version history in both layouts',async()=>{
  for(const tracks of [false,true]){
    const {feed,state,render,texts,click}=fixture();
    if(tracks)feed.objectives[0].tasks=[];
    feed.nodes[2].history=[{at:12,title:'先前标题',detail:'先前说明'}];
    feed.reports[0].id='r';
    const work=(id,level)=>({level,id,labels:['任务甲','任务乙']});
    feed.projection=[work('other','overview'),work('linked','standard'),work('old','detail')];
    render();assert.ok(!texts.includes('小时报告'));state.minutes=60;render();
    assert.equal(state.level,'overview');assert.ok(!texts.includes('linked'));await click('level-standard');
    assert.ok(texts.indexOf('other')>=0&&texts.indexOf('other')<texts.indexOf('linked')&&!texts.includes('小时报告'));
    assert.ok(texts.includes('时段摘要 ›')&&!texts.includes('old')&&texts.includes('任务甲 / 任务乙'));
    assert.ok(!texts.includes('先前标题'));await click('linked');assert.ok(texts.includes('先前说明'));await click('toggle-linked');
    await click('level-overview');assert.ok(texts.includes('other')&&!texts.includes('小时报告')&&!texts.includes('linked'));
    await click('level-detail');assert.ok(['other','linked','old'].every(x=>texts.includes(x)));
    assert.ok(texts.includes('先前标题')&&texts.includes('先前说明'));
    await click('linked');assert.ok(!texts.includes('先前说明'));await click('linked');await click('proof-linked');
    assert.ok(texts.includes('较早的记录')&&texts.includes('先前说明'));await click('back');
    feed.projection=[];render();assert.ok(!texts.includes('other')&&!texts.includes('小时报告'));
  }
});

test('period and source navigation retain task scope, level and expanded row',async()=>{
  const {hasSource,feed,state,click,texts,render}=fixture();
  feed.reports=[{id:'match',minutes:60,start:0,end:3600,text:'仅构建',nodeIds:['linked@3']},
    {id:'mixed',minutes:60,start:0,end:3600,text:'混合内容',nodeIds:['linked','other']}];
  feed.sources={'linked@3':{...feed.nodes[2],id:'linked@3'}};
  feed.projection=[{id:'linked',level:'standard',labels:[]}];
  render();await click('level-detail');await click('filter');await click('taska');await click('apply-filter');await click('linked');await click('linked');await click('reports');await click('period60');
  assert.ok(texts.includes('仅构建')&&texts.includes('混合内容'));
  await click('summary-match');await click('all-sources');const scroll=state.events;
  await click('summary-source-match-linked@3');await click('back');
  assert.equal(state.events,scroll);assert.equal(state.task,'a');assert.equal(state.level,'detail');
  assert.ok(hasSource('match','linked@3','linked'));await click('summary-match');assert.ok(!hasSource('match','linked@3','linked'));
  await click('return-live');assert.equal(state.expanded,'linked');assert.equal(state.events,scroll);
});

test('locating a saved interval leaves work pagination unchanged',async()=>{
  const {hasSource,feed,render,click,texts,state}=fixture();
  feed.reports=[{id:'past',minutes:15,start:0,end:900,text:'更早摘要',nodeIds:['linked']}];
  for(let i=0;i<35;i++)feed.nodes.push({...feed.nodes[2],at:1000+i,title:'更新'+i,id:'new'+i});
  render();assert.ok(!texts.includes('更早摘要'));
  await click('reports');await click('jump-summary');
  assert.equal(state.journal.index,0);assert.equal(state.limit,30);assert.ok(!texts.includes('更新34')&&texts.includes('更早摘要'));
  await click('summary-past');await click('all-sources');const scroll=state.events;
  await click('summary-source-past-linked');await click('back');
  assert.equal(state.events,scroll);assert.ok(hasSource('past','linked','linked'));
});

test('completed timeline locates a summary at the first row',async()=>{
  const {hasSource,feed,render,click,state,texts}=fixture();
  feed.objectives[0].status='completed';
  feed.reports=[{id:'saved',minutes:15,start:0,end:900,text:'交付摘要',nodeIds:['linked']}];
  render();await click('reports');await click('jump-summary');assert.equal(state.journal.index,0);
  await click('summary-saved');await click('all-sources');assert.ok(hasSource('saved','linked','linked'));
});

test('expanding an unstructured summary replaces the preview',async()=>{
  const {feed,render,texts,click,hasButton}=fixture();
  feed.reports=[{id:'plain',minutes:15,start:0,end:900,text:'首句。补充说明。'}];
  render();await click('reports');assert.ok(texts.includes('首句。'));
  await click('summary-plain');
  assert.deepEqual(texts.filter(t=>t.includes('首句')),['首句。补充说明。']);
  assert.ok(!hasButton('raw'));
  const report=feed.reports[0];
  report.progress=[report.text];render();assert.ok(!hasButton('raw'));
  report.progress=['简要结论'];render();assert.ok(hasButton('raw'));
  await click('raw');assert.ok(texts.includes(report.text)&&!texts.includes('简要结论'));
});

test('300 px keeps later failure and recovery conclusions on wrapping lines',async()=>{
  for(const status of ['completed','needs_review']){
    const {panel,feed,render,texts,truncated,click,state}=fixture();
    panel.timelineWidth=300;
    feed.objectives[0].status=status;
    const base=feed.nodes[2];
    const title='交付后重新运行终端窗口交互检查，最后一项未通过';
    const verification='重新加载后再次运行全部检查，已恢复';
    feed.nodes=[{...base,kind:'result',seq:1},{...base,id:'failure',kind:'verification',seq:2,title,status:'failed'},
      {...base,id:'retry',kind:'verification',seq:3,title:'复查',verification}];
    render();assert.ok(!texts.includes(verification));await click('retry');
    for(const text of [title,verification])assert.ok(texts.includes(text)&&!truncated.has(text),text);
    await click('proof-retry');assert.equal(state.node,'retry');
  }
});

test('adjacent repeated summaries still expand to original text and mixed rows identify their goal',async()=>{
  for(const tracks of [true,false]){
    const {feed,render,texts,click}=fixture();
    if(tracks)feed.objectives[0].tasks=[];
    feed.objectives[1].title='终端交互体验改进第二轮';
    feed.nodes[0].title='修复窗口位置';
    feed.reports=[{id:'r',minutes:15,start:0,end:900,progress:['修复窗口位置。'],text:'完整记录'}];
    feed.projection=[{id:'old',level:'standard',labels:[],origin:'终端交互…第二轮'}];
    render();
    assert.ok(texts.some(x=>x.endsWith('终端交互…第二轮')));
    assert.ok(texts.includes('修复窗口位置')&&!texts.includes('修复窗口位置。'));
    feed.reports[0].progress=['修复窗口位置 · 补充内容'];render();
    assert.ok(!texts.includes(feed.reports[0].progress[0]));
    feed.reports[0].progress=['修复窗口位置。'];
    feed.objectives[1].title='';render();
    assert.ok(!texts.some(x=>x.endsWith('其他目标')));
    await click('reports');await click('summary-r');assert.ok(texts.includes('修复窗口位置。'));
    await click('raw');assert.ok(texts.includes('完整记录'));
  }
});

test('mixed rows lead with the whole verdict and never call a previous goal current',()=>{
  const {feed,panel,render,texts}=fixture();
  panel.timelineWidth=300;
  feed.objectives[0].tasks=[];
  feed.objectives[1].title='当前目标';
  const key='layout::long_session_sidebar_minutes';
  feed.nodes=[{...feed.nodes[0],kind:'verification',task_ids:[],title:'`'+key+'` 复测未通过。'}];
  feed.projection=[{id:feed.nodes[0].id,level:'standard',labels:[]}];
  render();
  assert.ok(texts.includes('复测未通过 · '+key));
  assert.ok(!texts.some(x=>x.endsWith('其他目标')));
});
test('projected tasks preview the result before a newer delegation and keep hidden completion sources',async()=>{
  const {feed,state,render,click,texts,hasButton,hasSource}=fixture();
  const result=Object.assign(feed.nodes[2],{kind:'result',title:'构建成果'});
  const done={...result,id:'done',kind:'task',status:'completed',title:'构建已完成'};
  feed.nodes.push(done,{...result,id:'worker',kind:'delegation',at:124,title:'新委派'});
  feed.projection=['worker','linked','other'].map(id=>({id,level:'standard'}));
  feed.sources={done};feed.reports[0].nodeIds=['done'];
  render();await click('level-standard');const scroll=state.events;
  assert.ok(hasButton('worker')&&hasButton('other')&&!texts.includes(done.title));
  await click('filter');await click('taska');
  assert.ok(texts.some(t=>t.endsWith(result.title))&&!texts.some(t=>t.endsWith('新委派')));
  await click('apply-filter');assert.ok(hasButton('linked')&&!hasButton('other')&&!hasButton('done'));
  await click('reports');await click('period60');await click('summary-legacy');await click('all-sources');
  assert.ok(hasSource('legacy','done',done.title));await click('summary-source-legacy-done');
  assert.ok(texts.includes(done.title));await click('back');await click('summary-legacy');
  await click('return-live');assert.equal(state.task,'a');await click('clear-footer');
  assert.equal(state.events,scroll);assert.ok(hasButton('other')&&!hasButton('done'));
});

test('Pencil task picker previews a completed task before applying its filter',async()=>{
  const {feed,render,click,hasButton,texts}=fixture();
  feed.objectives[0].status='completed';
  feed.objectives[0].tasks=Array.from({length:22},(_,i)=>({id:String(i+1),title:'工作'+(i+1),status:'completed'}));
  feed.nodes=['19','21','22'].map(id=>({id:'n'+id,title:'成果'+id,task_ids:[id],objective_id:'g',kind:'progress',at:+id}));
  feed.projection=feed.nodes.map(n=>({id:n.id,level:'standard',labels:n.task_ids}));
  render();await click('level-standard');await click('all-tasks');await click('task19');
  for(const id of ['19','21','22'])assert.ok(hasButton('task'+id));
  assert.ok(texts.some(t=>t.endsWith('成果19'))&&!hasButton('n19'));await click('apply-filter');
  assert.ok(texts.includes('成果19')&&!texts.includes('成果21'));
  await click('clear');assert.ok(texts.includes('成果21'));
});

test('overview fallback follows the filtered objective, preserves independent IDs and hides missing summaries',async()=>{
  const {feed,state,render,click,texts,hasButton}=fixture();
  feed.nodes[0].task_ids=['a'];
  feed.nodes[2].title=feed.nodes[1].title='同一分钟的进展';
  feed.projection=[{id:'old',level:'overview',labels:[]},{id:'other',level:'standard',labels:[]},{id:'linked',level:'standard',labels:['01']}];
  delete state.events;delete state.activeGoal;render();
  assert.equal(state.level,'overview');assert.ok(!hasButton('taska'));
  await click('filter');await click('taska');await click('apply-filter');
  assert.ok(hasButton('linked')&&!hasButton('other')&&!hasButton('old'));
  assert.equal(texts.filter(t=>t==='同一分钟的进展').length,1);
  await click('clear');await click('level-standard');render();
  assert.ok(hasButton('linked')&&hasButton('other'));assert.equal(state.level,'standard');
});

test('delivery uses only the latest matching result and never fills an absent scope from another release',async()=>{
  const {feed,render,click,texts}=fixture();
  feed.nodes.forEach(n=>n.kind='result');
  const row=(id,delivery)=>({id,delivery,level:'overview',labels:[],attention:'result'});
  feed.projection=[row('old','其他目标已部署'),row('other'),row('linked','旧版已部署')];
  feed.objectives[0].status='completed';render();
  assert.ok(!texts.some(t=>t.includes('部署')));
  feed.projection[1].delivery='本地提交 · 验证通过';render();
  assert.ok(texts.includes('本地提交 · 验证通过')&&!texts.includes('旧版已部署'));
  await click('filter');await click('taska');await click('apply-filter');assert.ok(texts.includes('旧版已部署')&&!texts.includes('本地提交 · 验证通过'));
  feed.projection[2].delivery='部署已撤回';render();assert.ok(texts.includes('部署已撤回')&&!texts.includes('旧版已部署'));
  await click('clear');await click('goals');await click('goalold');assert.ok(!texts.includes('其他目标已部署'));
});

test('catch-up shows delivery once while the work keeps its own title and detail',async()=>{
  const {feed,render,state,texts,click}=fixture();
  feed.revision=3;feed.nodes.forEach((n,i)=>Object.assign(n,{at:100+i,seq:i+1}));
  feed.projection=feed.nodes.map(n=>({id:n.id,level:'overview',labels:[]}));render();
  state.away=true;state.leftAt=110;feed.revision=4;
  const delivery='客户端 · 已提交 · 尚未部署';
  feed.nodes.push({...feed.nodes[2],id:'latest',seq:4,at:111,kind:'result',title:'支持引用',detail:'保留原草稿'});
  feed.projection.unshift({id:'latest',level:'overview',attention:'result',labels:[],delivery});render();
  for(const line of ['支持引用','保留原草稿',delivery])assert.equal(texts.filter(t=>t===line).length,1);
  await click('catch-up');assert.ok(texts.includes(delivery)&&!texts.includes('尚未部署'));
});

test('one return highlights Core attention, ignores delayed work and evidence, and keeps a fixed cutoff',async()=>{
  const {feed,render,click,state,texts}=fixture();
  feed.revision=3;feed.nodes.forEach((n,i)=>Object.assign(n,{at:100+i,seq:i+1}));
  feed.projection=feed.nodes.map(n=>({id:n.id,level:'overview',labels:[]}));render();
  state.away=true;state.leftAt=110;feed.revision=4;feed.nodes[2].evidence='补充证据';render();assert.ok(!state.brief);
  state.away=true;state.leftAt=110;
  const add=(id,at,attention,level='overview')=>{
    feed.nodes.push({...feed.nodes[2],at,seq:++feed.revision,id,title:id,kind:id==='新版'?'result':'progress'});
    feed.projection.unshift({id,attention,level,labels:[],delivery:id==='新版'?'新版已验证':undefined});
  };
  add('迟到',90,'action');add('复测通过',111,'recovery');add('需处理',112,'action');add('决定',113,'decision');add('新版',114,'result');
  render();assert.equal(state.brief.count,4);assert.equal(state.brief.important[0].id,'需处理');
  assert.ok(!texts.includes('新版已验证'));const cutoff=state.brief.cutoff;
  add('后续',115,undefined,'detail');render();assert.equal(state.brief.cutoff,cutoff);assert.equal(state.brief.count,4);
  await click('changes');assert.equal(state.selected,'需处理');assert.ok(!state.brief&&texts.includes('新版已验证'));
  state.away=true;render();assert.ok(!state.brief);
  state.away=true;feed.revision=1;render();assert.equal(state.seen,1);assert.ok(!state.brief);
});

test('return while frozen defers the first snapshot until live and excludes later polling',async()=>{
  const {feed,state,render,click}=fixture();
  feed.revision=3;feed.nodes.forEach((n,i)=>n.seq=i+1);render();state.events.y=12;state.away=true;state.leftAt=110;
  feed.nodes.push({...feed.nodes[2],id:'first',seq:4,kind:'decision'});feed.revision=4;render();
  assert.equal(state.seen,3);assert.ok(!state.brief);
  feed.nodes.push({...feed.nodes[2],id:'later',seq:5,kind:'result'});feed.revision=5;render();
  await click('updates');assert.equal(state.brief.cutoff,4);assert.equal(state.brief.count,1);
  await click('catch-up');render();assert.ok(!state.brief);
});

test('journal restores a selected work, scroll, parent sources and child report in reverse order',async()=>{
  const {feed,state,click,render,hasButton,texts}=fixture();
  feed.revision=3;feed.sources={};feed.reports=[{id:'h',minutes:60,start:0,end:3600,text:'父',childReportIds:['c']},
    {id:'c',minutes:15,start:0,end:900,text:'子',nodeIds:['linked@2']}];render();
  await click('linked');const scroll=state.events;scroll.y=22;render();
  await click('reports');assert.equal(state.anchor,123);await click('period60');await click('summary-h');await click('all-sources');
  const parent=state.journal;await click('child-c');await click('all-sources');
  assert.ok(texts.includes('来源已移出历史')&&!hasButton('summary-quote-c-linked@2'));
  await click('return-live');assert.equal(state.inlineReport,'c');await click('return-live');assert.equal(state.journal,parent);
  assert.ok(hasButton('child-c'));await click('return-live');await click('return-live');await click('return-live');
  assert.equal(state.events,scroll);assert.equal(state.events.y,22);assert.equal(state.expanded,'linked');assert.equal(state.frozen,3);
});

test('a disappeared work falls back to the nearest visible time and missing sources cannot be quoted',async()=>{
  const {feed,render,click,state,texts,hasButton}=fixture();
  feed.nodes[0].at=10;feed.nodes[1].at=110;feed.nodes[2].at=120;
  feed.projection=feed.nodes.slice().reverse().map(({id})=>({id,level:'overview',labels:[]}));
  feed.reports=[{id:'s',minutes:15,start:0,end:900,text:'摘要正文',nodeIds:['linked@3','linked']}];
  feed.sources={'linked@3':{...feed.nodes[2],id:'linked@3'}};
  feed.revision=3;render();await click('linked');await click('reports');await click('summary-s');await click('all-sources');
  assert.ok(!hasButton('summary-quote-s-linked'));await click('summary-quote-s-linked@3');
  feed.sources={};feed.revision=4;render();assert.ok(!hasButton('summary-quote-s-linked@3')&&texts.includes('来源已移出历史'));
  feed.nodes.pop();feed.projection.shift();feed.revision=5;
  for(let i=0;i<3;i++)await click('return-live');
  assert.equal(state.selected,'other');assert.equal(state.expanded,null);assert.equal(state.events.index,0);
});

test('delivery separates only structured deployment',()=>{
  const {feed,render,texts}=fixture();
  feed.nodes[2].kind='result';feed.projection=[{id:'linked',level:'overview',labels:[],attention:'result'}];
  for(const [deployment,status] of Object.entries({deployed:'已部署',not_deployed:'尚未部署',rolled_back:'已回滚'})){
    feed.projection[0].delivery={scope:'本地',committed:true,verified:true,deployment};render();
    assert.ok(texts.includes('本地 · 已提交 · 验证通过')&&texts.includes(status));
  }
  delete feed.projection[0].delivery;render();assert.ok(!texts.includes('已回滚'));
});

test('collapsed Core text leaves original verification intact when opened',async()=>{
  const {feed,render,texts,click}=fixture();
  Object.assign(feed.nodes[0],{kind:'verification',title:'`raw` 测试通过',detail:'原始正文'});
  feed.projection=[{id:'old',level:'overview',headline:'通过 · 检查',summary:'正文',labels:['原任务']}];render();
  assert.ok(['通过 · 检查','正文','原任务'].every(x=>texts.includes(x))&&!texts.includes('原始正文'));
  await click('old');assert.ok(texts.includes('`raw` 测试通过')&&texts.includes('原始正文'));
});

function returnAfter(seconds,rows){
  const f=fixture(),{feed,state,render}=f;
  const now=10000;
  const {catchUp}=runInNewContext(source+'\n;({catchUp})',{Date:{now:()=>now*1000}});
  feed.nodes=rows.map(({id,kind='progress',at=now,seq},i)=>({...feed.nodes[2],id,kind,at,seq:seq??i+2}));
  feed.projection=rows.map(row=>({level:'overview',...row}));
  feed.revision=rows.length+1;Object.assign(state,{seen:1,away:true,leftAt:now-seconds});
  catchUp(state,feed);render();return f;
}

test('short returns require explicit deployment, recovery or rank zero',()=>{
  const result={id:'result',attention:'result',rank:1,kind:'result'};
  for(const delivery of [undefined,'本地 · 已部署',{scope:'本地',verified:true}]){
    assert.ok(!returnAfter(59,[{...result,delivery},{id:'decision',rank:2}]).state.brief);
  }
  for(const row of [{...result,delivery:{scope:'本地',deployment:'deployed'}},{id:'recovery',attention:'recovery',rank:1},{id:'urgent',rank:0}]){
    const {state,texts}=returnAfter(59,[row]);assert.equal(state.brief.important[0].id,row.id);assert.ok(!texts.includes('0 分钟'));
  }
  assert.equal(returnAfter(60,[result]).state.brief.important[0].id,'result');
});

test('return bounds, versions and ordinary work do not raise the featured level',async()=>{
  const {state,click}=returnAfter(60,[{id:'read',seq:1,rank:0},{id:'future',at:10001,rank:0},
    {id:'late',at:9939,rank:0},{id:'task',kind:'task',rank:3},{id:'worker',kind:'delegation',rank:3},
    {id:'ordinary',level:'detail',rank:3},{id:'selected',level:'standard',at:9940,rank:2}]);
  assert.equal(state.brief.count,2);await click('changes');
  assert.equal(state.level,'standard');assert.equal(state.selected,'selected');assert.equal(state.expanded,'selected');
});

test('catch-up keeps the original projected headline when a later revision arrives',()=>{
  const {feed,state,render,texts}=returnAfter(10,[{id:'urgent',rank:0,headline:'初次失败'}]);
  assert.equal(state.brief.headline,'初次失败');
  feed.projection[0].headline='后来通过';feed.revision++;render();
  assert.ok(texts.includes('初次失败')&&texts.includes('后来通过'));
});

test('a routine task alone does not become an overview outcome',()=>{
  const {state,render,hasButton}=returnAfter(120,[{id:'taskOnly',kind:'task',rank:3,level:'detail'}]);
  state.level='overview';render();assert.ok(!state.brief&&!hasButton('taskOnly'));
  state.level='detail';render();assert.ok(hasButton('taskOnly'));
});

test('projected reading bookmark survives preview, filter, refresh, source and quote',async()=>{
  const {feed,state,click,render,texts,hasButton,calls,motions}=fixture();
  feed.revision=3;feed.nodes.forEach((n,i)=>n.seq=i+1);
  feed.projection=feed.nodes.map(({id})=>({id,level:'overview'}));render();
  await click('old');await click('other');
  assert.ok(hasButton('proof-old')&&hasButton('proof-other'));
  assert.ok(motions.some(([id,,ms])=>id==='proof-body-other'&&ms===160));
  const scroll=state.events;scroll.y=26;render();
  await click('filter');await click('taska');assert.ok(!state.task);await click('apply-filter');
  assert.ok(hasButton('proof-linked')&&!hasButton('other'));
  feed.revision++;feed.nodes[2]={...feed.nodes[2],seq:4,title:'新标题'};render();
  assert.ok(!texts.includes('新标题'));await click('clear');
  assert.equal(state.events,scroll);assert.equal(scroll.y,26);assert.ok(hasButton('proof-old')&&hasButton('proof-other'));
  await click('proof-other');await click('back-work');assert.equal(state.events,scroll);
  await click('quote-other');assert.equal(calls.length,2);assert.equal(state.events,scroll);
  assert.deepEqual(calls.at(-1),{session:'s',node:'other',action:'quote',text:''});
  await click('updates');assert.ok(texts.includes('新标题'));
});

test('return compares only the same work before departure and locates it',async()=>{
  const {feed,state,click,render,texts}=fixture();
  feed.revision=3;feed.nodes.forEach((n,i)=>n.seq=i+1);
  feed.projection=[{id:'linked',rank:0,level:'overview',attention:'action'}];render();
  state.away=true;state.leftAt=130;feed.revision=5;
  feed.nodes[2]={...feed.nodes[2],seq:5,at:140,title:'现在版本',history:[{at:123,seq:3,title:'离开版本'},{at:135,seq:4,title:'中间版本'}]};render();
  assert.ok(texts.includes('离开版本')&&!texts.includes('中间版本')&&texts.includes('现在版本'));
  await click('changes');assert.equal(state.expanded,'linked');assert.ok(texts.includes('中间版本'));
});

test('projected rows highlight the full rail through press and expanded proof',async()=>{
  const {feed,state,styles,render,click,cx,motions,hasButton}=fixture({ansi4:'host-accent'});
  feed.revision=3;feed.nodes.forEach((n,i)=>n.seq=i+1);
  feed.projection=feed.nodes.map(({id})=>({id,level:'overview'}));render();
  const part=k=>styles.get('work-'+k+'-other');
  const body=()=>styles.get('timeline-other');
  assert.equal(hasButton('expand-linked'),false);
  assert.equal(styles.get('arrival-linked').bg,undefined);
  assert.equal(part('dot').opacity,0);
  assert.equal(styles.get('timeline-quote-other').opacity,0);
  styles.get('arrival-other').on_hover(true,cx);render();
  assert.equal(part('dot').opacity,1);
  assert.equal(part('dot').bg,'host-accent');
  assert.equal(part('halo').opacity,.18);
  assert.equal(part('line').opacity,.35);
  assert.ok(part('halo').size>part('dot').size);
  assert.equal(part('arrow').left,2);
  assert.equal(styles.get('timeline-quote-other').opacity,1);
  body().on_mouse_down(null,cx);render();
  assert.equal(body().opacity,.72);
  assert.equal(part('arrow').left,3);
  assert.equal(part('line').opacity,1);
  body().on_mouse_up(null,cx);await click('other');
  styles.get('arrival-other').on_hover(false,cx);render();
  assert.ok(styles.has('proof-body-other'));
  assert.equal(styles.get('arrival-other').bg,undefined);
  assert.equal(part('line').top,0);assert.equal(part('line').bottom,0);
  assert.equal(part('line').opacity,.65);
  assert.equal(part('dot').opacity,1);
  state.reduce=true;await click('toggle-other');
  assert.equal(part('line').opacity,0);assert.equal(motions.length,0);
});
test('hover leaves work text unadorned and quote opens independently',async()=>{
  const {feed,state,render,click,hovered,tooltips,motions,texts,styles,cx,hasButton}=fixture();
  feed.revision=3;feed.nodes.forEach((n,i)=>n.seq=i+1);
  feed.projection=feed.nodes.map(({id})=>({id,level:'overview'}));render();
  const normal=[...texts];state.hovered='other';render();
  assert.deepEqual(texts,normal);
  assert.ok(!hovered.has('timeline-other')&&!hovered.has('timeline-quote-other'));
  assert.ok(!tooltips.includes('other')&&tooltips.includes('引用到主输入栏'));
  assert.ok(!motions.some(([id])=>id==='work-wash-other'));
  assert.ok(motions.some(([id,k,d])=>id==='timeline-quote-other'&&k==='opacity'&&d===90));
  await click('quote-other');assert.ok(!hasButton('confirm-quote'));assert.notEqual(state.expanded,'other');
  styles.get('arrival-linked').on_hover(true,cx);render();
  assert.equal(styles.get('work-dot-linked').opacity,1);
  assert.equal(styles.get('timeline-quote-linked').opacity,1);
});

test('Todo and picker share one selected surface and preserve the full task hint',async()=>{
  for(const projected of [false,true]){
    const {feed,styles,tooltips,render,click}=fixture({selected:'selection',hover:'hover'});
    feed.objectives[0].tasks[0].reason='等待构建';
    feed.objectives[0].tasks.push({id:'b',title:'测试',status:'pending'});
    if(projected)feed.projection=feed.nodes.map(({id})=>({id,level:'overview'}));
    render();await click('all-tasks');await click('taska');
    assert.ok(tooltips.includes('构建\n等待构建'));
    const active=styles.get('timeline-taska'),other=styles.get('timeline-taskb');
    assert.equal(active.bg,'selection');assert.equal(active.hoverBg,undefined);
    assert.equal(other.bg,undefined);assert.equal(other.hoverBg,'hover');
  }
});

test('reselecting a segment preserves reading handles, open source list and drafts',async()=>{
  const {feed,state,styles,render,click,hasSource,tooltips}=fixture({selected:'selection',hover:'hover'});
  feed.reports[0].nodeIds=['linked'];render();await click('level-detail');
  const events=state.events;await click('level-detail');assert.equal(state.events,events);
  assert.equal(styles.get('timeline-level-detail').bg,'selection');
  await click('reports');await click('period60');await click('summary-legacy');await click('all-sources');
  const journal=state.journal;await click('period60');assert.equal(state.journal,journal);
  for(const key of ['period60','summary-legacy']){
    const el=styles.get('timeline-'+key);assert.equal(el.bg,'selection');assert.equal(el.hoverBg,undefined);
  }
  assert.ok(hasSource('legacy','linked','linked'));assert.ok(!tooltips.includes('引用摘要结论'));
  await click('summary-source-legacy-linked');const draft=state.drafts.get('linked');
  await click('back');assert.equal(state.journal,journal);assert.ok(hasSource('legacy','linked','linked'));
  await click('summary-source-legacy-linked');assert.ok(draft);assert.equal(state.drafts.get('linked'),draft);
});

test('report display removes paired bold before splitting and clipping without rewriting raw text or quotes',async()=>{
  const {feed,render,click,texts,calls}=fixture();
  const headline='**'+ '长'.repeat(50)+'**';
  const text='原文 **保留**';
  Object.assign(feed.reports[0],{text,progress:[headline,'**测试通过。**'],next:['**核对** `src/**/*.rs` 后发布 **未配对']});
  render();await click('reports');await click('period60');
  assert.ok(texts.includes('长'.repeat(48)+'…'));
  await click('summary-legacy');assert.ok(texts.includes('长'.repeat(50)));
  assert.ok(texts.includes('测试通过。')&&texts.includes('核对 src/**/*.rs 后发布 **未配对'));
  await click('raw');assert.ok(texts.includes(text));
  await click('quote-summary-legacy');assert.ok(texts.includes(text));
  assert.deepEqual(calls,[{session:'s',node:'legacy',action:'quote',text:''}]);
});

test('completed goal retains the picker and reveals reopened tasks',async()=>{
  const {feed,render,click,hasButton,state}=fixture();
  Object.assign(feed,{projection:[],todoSummary:['a']});
  feed.objectives[0].status='completed';render();
  assert.ok(!hasButton('fold')&&hasButton('all-tasks')&&!hasButton('taska'));
  feed.objectives[0].tasks[0].status='in_progress';render();assert.ok(hasButton('taska'));
  await click('all-tasks');assert.ok(hasButton('apply-filter'));
});
test('day headings preserve row indices and overview titles give way to full conclusions',async()=>{
  const {feed,render,click,texts,state,truncated}=fixture();
  feed.nodes.forEach((n,i)=>n.at=new Date(2026,1,7-i,12).getTime()/1000);
  feed.projection=feed.nodes.map(({id})=>({id,level:'overview'}));
  const headline='跨平台超长名称的集成检查已恢复';
  Object.assign(feed.projection[2],{headline,overview_title:'集成检查已恢复'});render();
  assert.ok(['2月6日','2月5日','集成检查已恢复'].every(t=>texts.includes(t)));
  await click('linked');assert.ok(texts.includes(headline)&&!truncated.has(headline));
  await click('level-standard');assert.equal(state.events.index,2);assert.ok(texts.includes(headline));
});
test('delivery deduplicates scope and summary, while hover retains host status colors',()=>{
  const {feed,render,texts,state,styles}=fixture({hover:'wash',ansi6:'done',ansi1:'error',ansi3:'warning'});
  const n=feed.nodes[2];n.kind='result';state.hovered=n.id;
  const entry={id:n.id,level:'overview',headline:'本地构建',summary:'本地构建',delivery:{scope:'本地构建',deployment:'deployed'}};
  feed.projection=[entry];render();
  const color=()=>styles.get('work-halo-linked').bg;
  assert.equal(styles.get('arrival-linked').bg,'wash');assert.equal(color(),'done');
  assert.equal(texts.filter(x=>x==='本地构建').length,1);
  entry.display_status='completed';n.status='blocked';render();assert.equal(color(),'warning');
  entry.attention='failure';render();assert.equal(color(),'error');assert.ok(texts.includes('失败'));
  delete n.status;delete entry.attention;entry.delivery={verified:true};entry.display_status='rolled_back';render();
  assert.ok(texts.includes('已回滚')&&!texts.includes('已部署'));
  delete entry.display_status;render();assert.ok(!texts.includes('已完成')&&!texts.includes('已部署'));
});
test('quote distinguishes request, rejected context and failed write without claiming insertion',async()=>{
  for(const mode of ['request','left','error']){
    const {feed,render,click,leave,texts,calls,state}=fixture({},Date,mode==='error');
    feed.projection=[{id:'linked',level:'overview'}];state.hovered='linked';render();
    if(mode==='left')leave();await click('quote-linked');
    assert.equal(calls.length,mode==='request'?1:0);
    assert.ok(texts.includes({request:'已请求追加到主输入栏',left:'引用请求未发送，请稍后重试',error:'引用请求未写入，请稍后重试'}[mode]));
  }
});
