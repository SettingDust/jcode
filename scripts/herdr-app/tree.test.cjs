const { test } = require('node:test');
const assert = require('node:assert/strict');
const vm = require('node:vm');
const source = require('node:fs').readFileSync(__dirname+'/tree.js','utf8')
  .replace(/^import .*$/gm,'').replace('export default class','class');

async function harness(explicit=false, initial, extra={}) {
  const e = (number,role='read') => ({number,id:'e'+number,text:'note'+number,role,current:number===3});
  const tree = {session:'s',revision:'r',entries:[e(1),e(2,'user'),e(3,'assistant')],branches:[
    {id:'child',parent:'e4',entries:[e(5)]}, {id:'old',parent:'e2',entries:[e(4)]},
    {id:'sibling',parent:'e1',entries:[e(6)]}]};
  const data = {tree:initial || tree, panel:explicit?['tree',Date.now()]:null, treeNumber:5,...extra};
  let now=Date.now();
  const panel={id:'panel',children:[{id:'panel-body',active:'tree'}]};
  const watches=[], writes=[], clicks=new Map(), pending=[];
  let query='';
  const inputs=new Map(), rightClicks=new Map();
  const icons=[], texts=[], timers=[], rows=[], tips=[];
  let y=0, notified=false, wheel;
  const after=[], transitions=[];
  const attached = new WeakSet();
  const entries = new Map();
  function el() {
    let id;
    const props = new Map();
    const node = new Proxy({}, {get:(_,key)=>(...args)=>{
      assert.ok(!attached.has(node), 'cannot modify an attached element');
      if(key==='child' && args[0] && typeof args[0]==='object') {
        assert.ok(!attached.has(args[0]), 'elements are single-use');
        attached.add(args[0]);
      }
      props.set(key,args[0]);
      if(key==='when' && args[0]) args[1](node);
      if(key==='child' && typeof args[0]==='string') texts.push(args[0]);
      if(key==='id') {
        id=args[0];
        if(id.startsWith('tree-entry-')) {
          rows.push(id.slice('tree-entry-'.length));
          entries.set(id,props);
        }
      }
      if(key==='on_scroll_wheel') wheel=args[0];
      if(key==='transition') transitions.push(args[0]);
      if(key==='tooltip') tips.push(args[0]);
      if(key==='on_click') clicks.set(id,args[0]);
      if(key==='on_mouse_down' && args[0]==='right') rightClicks.set(id,args[1]);
      return node;
    }});
    return node;
  }
  const cx={notify(){notified=true;},stop_propagation(){},spawn:f=>pending.push(f(cx)),timer:{after(ms,fn){after.push(()=>fn(cx));},every(ms,fn){timers.push({ms,fn});}}};
  const Tree=vm.runInNewContext(source+'\nTree',{
    Date:{now:()=>now},run:()=>{panel.hidden=true;},View:class {},div:el,svg:path=>{icons.push(path.split('/').pop());return el();},v_flex:el,h_flex:el,theme:()=>({}),readable:()=>'',
    Input:{new:el},InputState:{new:()=>({value:()=>query,set_value:v=>query=v,on(event,fn){inputs.set(event,fn);},focus(){}})},
    ScrollHandle:{new:()=>({offset:()=>({y}),viewport_size:()=>({height:560}),
      content_size:()=>({height:((data.tree?.entries?.length||0)+(data.treeLive?.entries?.length||0))*28+12}),scroll_to_item(){}})},checking:()=>false,current:()=>({address:'tab'}),home:()=>'/home',
    layout:()=>panel,
    snapshot:async()=>structuredClone(data),writeTextFile:async(path,json,expected)=>{
      if(path==='/home/.jcode/herdr-panels/tab.tree-watch.json') return watches.push(JSON.parse(json));
      assert.equal(path,'/home/.jcode/herdr-panels/tab.tree-command.json');
      assert.equal(expected,null);
      if(data.failCommandWrite) throw new Error('write failed');
      writes.push(JSON.parse(json));
    }
  });
  const view=new Tree();
  view.init(null,cx);
  async function flush(){while(pending.length) await pending.shift();}
  await flush();
  function mouse(id,click_count=1,button='left'){
    render();
    const handler=(button==='right'?rightClicks:clicks).get('tree-'+id);
    assert.equal(typeof handler,'function',`${button} click on tree-${id}`);
    handler({button,click_count},cx);
  }
  function click(...ids){for(const id of ids) mouse(id);}
  function input(value){view.input.set_value(value); inputs.get('change')(null,cx);}
  function render(){
    clicks.clear(); rightClicks.clear(); entries.clear();
    icons.length=rows.length=texts.length=tips.length=0;
    view.render(cx);
    return [...rows];
  }
  function scrollTo(px){
    y=px; notified=false;
    for(const {ms,fn} of timers) if(ms<500) fn(cx);
    assert.ok(notified,'scroll should request a redraw');
  }
  return {mouse,input,clicks,entries,icons,wheel:y=>wheel({delta:{y}},cx),after,transitions,panel,watches,advance:ms=>now+=ms,view,tree,data,texts,tips,cx,writes,click,render,scrollTo,flush,refresh:async()=>{view.refresh(cx);await flush();}};
}

test('the rounded hover target includes the rail, while tool counts toggle independently',async()=>{
  const {entries,click,render,view}=await harness(false,historyOf(3));
  assert.deepEqual(render(),['e1']);
  const row=entries.get('tree-entry-e1');
  assert.equal(row.get('pl'),20);
  assert.equal(row.get('rounded'),6);
  assert.equal(row.get('mt')+row.get('mb'),6);
  assert.equal(typeof row.get('hover'),'function');
  click('tools-e1');
  assert.deepEqual(render(),['e1','e2','e3']);
  assert.ok(!view.detailId);
  click('entry-e1');
  assert.equal(view.detailId,'e1');
  render();
  assert.ok(!entries.get('tree-entry-e1').has('pl'));
  click('entry-e1');
  assert.ok(!view.detailId);
});

function historyOf(size){
  const entries=Array.from({length:size},(_,i)=>({number:i+1,id:`e${i+1}`,text:`note${i+1}`,
    role:i===0?'user':'read',current:i===size-1}));
  return {session:'s',revision:'r',entries,branches:[]};
}

test('3000 entries render a bounded window, scroll and search outside it',async()=>{
  const {view,render,scrollTo}=await harness(true,historyOf(3000));
  function windowAt(id){
    const rows=render();
    assert.ok(rows.length<=80,`rendered ${rows.length} rows`);
    assert.ok(rows.includes(id),`missing ${id}`);
    return rows;
  }
  windowAt('e5');
  scrollTo(0); // settle the initial explicit selection
  assert.ok(!windowAt('e1').includes('e1501'));
  scrollTo(1500*28);
  const middle=windowAt('e1501');
  assert.ok(!middle.includes('e1') && !middle.includes('e2999'));
  view.input.set_value('note2999');
  view.locate(0);
  assert.equal(view.selected,'e2999');
  windowAt('e2999');
});

test('mixed message and tool heights keep the visible window on its scroll offset',async()=>{
  const tree=historyOf(3000);
  tree.entries.forEach((e,i)=>{ if (i%2===0) e.role='assistant'; });
  const {render,scrollTo,view}=await harness(true,tree);
  for (const e of tree.entries) if (e.role==='assistant') view.openGroups.add(e.id);
  render(); scrollTo(0); render();
  scrollTo(750*(36+28));
  const rows=render();
  assert.ok(rows.includes('e1501') && !rows.includes('e1715'));
  assert.ok(rows.length<=80);
});

test('manual list, nested search, branch switch and explicit number',async()=>{
  const {view,writes,click,render,texts,input,clicks}=await harness();
  assert.deepEqual(writes.shift(),{session:'s',revision:'r',op:'list',id:''});
  click('search'); input('note5');
  assert.deepEqual([...view.open],['old','child']);
  click('switch'); render();
  assert.ok(texts.some(t=>t.includes('当前路径')));
  assert.ok(clicks.has('tree-confirm-switch'));
  assert.deepEqual(writes,[]);
  click('cancel'); render();
  assert.ok(!clicks.has('tree-confirm-switch'));
  assert.deepEqual(writes,[]);
  click('switch','confirm-switch');
  assert.deepEqual(writes,[{session:'s',revision:'r',op:'switch',id:'child'}]);
  const other=await harness(true);
  assert.equal(other.view.selected,'e5'); assert.equal(other.writes.length,0);
});

test('delete requires confirmation, cancellation and revision change disarm it',async()=>{
  const {view,tree,click,writes,refresh}=await harness(true);
  click('delete','cancel','delete'); assert.equal(writes.length,0);
  tree.revision='r2'; await refresh(); assert.equal(view.stage,null);
  click('delete','confirm'); assert.deepEqual(writes,[{session:'s',revision:'r2',op:'delete',id:'child'}]);
});

test('drop includes user, excludes selected tool, cascades only through removed events',async()=>{
  const {view,tree,click,writes,refresh}=await harness(true);
  await refresh();
  const scope=vm.runInNewContext(source+'\nscope',{View:class {}});
  for(const [id,count] of [['e1',4],['e2',4],['e3',0],['e4',2]]){
    assert.equal(scope(tree,view.rows.find(r=>r.entry.id===id)).count,count);
  }
  click('entry-e2','rewind','drop','continue'); assert.equal(writes.length,0);
  click('confirm'); assert.deepEqual(writes,[{op:'drop',id:'e2',revision:'r',session:'s'}]);
});

for(const op of ['keep','summary']) test(op+' uses main entry',async()=>{
  const {click,writes}=await harness(true);
  click('entry-e1','rewind',op,'continue'); assert.equal(writes[0].op,op); assert.equal(writes[0].id,'e1');
});

test('chunk reader rejects missing and stale files, caches only matching session and revision',async()=>{
  const meta={session:'s',revision:'r',parts:2};
  const paths=[];
  const chunks=[JSON.stringify('{"session":"s",'),null];
  const Tree=vm.runInNewContext(source+'\nTree',{View:class {},home:()=>'/home',readTextFile:async path=>{
    paths.push(path); return chunks[Number(path.at(-6))];
  }});
  const view=new Tree();
  await assert.rejects(view.unpack('tab',meta),/missing part/);
  chunks[1]=JSON.stringify('"revision":"old"}');
  await assert.rejects(view.unpack('tab',meta),/stale parts/);
  chunks[1]=JSON.stringify('"revision":"r"}');
  view.base=await view.unpack('tab',meta); view.id='tab'; view.session='s';
  assert.equal(await view.unpack('tab',meta),view.base);
  view.base = await view.unpack('tab',{...meta,error:'failed'});
  assert.equal(view.base.error,'failed');
  assert.equal((await view.unpack('tab',{...meta,error:null})).error,null);
  assert.equal(paths.length,6);
  assert.equal(paths[1],'/home/.jcode/herdr-panels/tab.tree-r-1.json');
});

test('collapsed siblings retain distinct endings, full prompts and independent toggles',async()=>{
  const prompt='绘制熊猫骑独轮车的动画，单 HTML 文件，版本 ';
  const branches=['甲','乙','乙'].map((suffix,i)=>({id:'b'+i,parent:'main',entries:[
    {id:'user'+i,role:'user',text:prompt+suffix}]}));
  const {click,render,texts,tips,icons,view,writes}=await harness(false,{
    session:'s',revision:'r',entries:[{id:'main',role:'user',text:'开始',current:true}],branches
  },{treeWatch:true});
  render();
  assert.ok(!icons.includes('bend.svg'));
  for(const name of ['分支 1','分支 2','分支 3'])assert.ok(texts.includes(name));
  assert.ok(texts.includes('绘制熊猫…版本 甲'));
  assert.ok(tips.some(t=>t.includes(prompt+'乙')));
  click('open-b1');assert.deepEqual(render(),['main','user1']);
  assert.equal(view.selected,'main');
  click('fold-b1');assert.deepEqual(render(),['main']);
  assert.equal(writes.length,0);
});

test('expanded first entry appears once and can manage its branch',async()=>{
  const {view,cx,texts,click,writes}=await harness();
  click('fold-old');
  texts.length=0;
  view.render(cx);
  assert.equal(texts.filter(t=>t.includes('note4')).length,1);
  click('entry-e4','switch','confirm-switch');
  assert.equal(writes.at(-1).id,'old');
});

test('failed first load retries once per opening and preserves explicit number',async()=>{
  const {view,data,tree,writes,refresh}=await harness(true,{session:'s',revision:'r',parts:1});
  assert.equal(view.id,'tab');
  assert.ok(view.message);
  await refresh();
  assert.equal(writes.length,1);
  assert.equal(writes[0].op,'list');
  data.panel=null;
  data.tree=tree;
  await refresh();
  assert.equal(view.selected,'e5');
  assert.equal(view.message,null);
});

test('rewind deletion pages through main and branch events in groups of 20',async()=>{
  const tree=historyOf(47);
  const all=tree.entries.map(e=>e.text);
  tree.branches.push({id:'old',parent:'e25',entries:tree.entries.splice(33)});
  tree.entries.at(-1).current=true;
  tree.branches[0].entries.at(-1).current=false;
  const {render,click,texts,tips,writes}=await harness(true,tree);
  click('entry-e1','rewind','drop','continue');
  function page(n){
    render();
    assert.ok(texts.includes('永久删除 47 个事件？'));
    assert.ok(texts.includes(`${n} / 3`));
    assert.deepEqual(tips.filter(t=>/^note/.test(t)),all.slice((n-1)*20,n*20));
  }
  page(1);
  click('range-next'); page(2);
  click('range-next'); page(3);
  click('range-next'); page(3);
  click('range-prev'); page(2);
  assert.deepEqual(writes,[]);
});

test('closing search restores selection, filter, expanded branches and scroll handle',async()=>{
  const {view,click,input,render,texts}=await harness();
  click('fold-old','entry-e2','filter','filter-1');
  const before=render(), scroll=view.scroll, selected=view.selected, open=[...view.open];
  assert.equal(view.filter,1);
  assert.equal(view.searching,false);
  click('search');
  assert.equal(view.searching,true);
  input('note5');
  assert.equal(view.selected,'e5');
  assert.equal(view.filter,0);
  assert.ok(view.open.has('child'));
  assert.notEqual(view.scroll,scroll);
  assert.deepEqual(render(),['e5']);
  assert.ok(texts.includes('主线 › old › child'));
  assert.ok(texts.some(s=>s.startsWith('分叉自 #4')));
  input('note');
  assert.equal(view.selected,'e5');
  assert.equal(view.detailId,'e5');
  input('missing event'); render();
  assert.ok(texts.some(t=>t.includes('没有匹配')));
  input('note5'); click('search');
  assert.equal(view.searching,false);
  assert.equal(view.input.value(),'');
  assert.deepEqual(render(),before);
  assert.equal(view.selected,selected);
  assert.equal(view.filter,1);
  assert.deepEqual([...view.open],open);
  assert.equal(view.scroll,scroll);
});

test('back and forward revisit selected entries locally',async()=>{
  const {view,click,writes}=await harness(true);
  click('entry-e2','entry-e1','back');
  assert.equal(view.selected,'e2');
  click('forward');
  assert.equal(view.selected,'e1');
  assert.deepEqual(writes,[]);
});

test('search and navigation history do not cross sessions or override return to current',async()=>{
  const {view,click,input,tree,refresh}=await harness();
  click('entry-e2','search'); input('note5'); click('current');
  assert.equal(view.selected,'e3'); assert.ok(view.follow && !view.searching);
  click('entry-e2','search'); input('note5');
  tree.session='another'; await refresh();
  assert.equal(view.selected,'e3'); assert.ok(!view.searching && !view.origin);
  assert.equal(view.past.length+view.future.length,0);
});

test('double click jumps only on the main path',async()=>{
  const {mouse,writes,flush}=await harness(true);
  mouse('entry-e5',2); await flush();
  assert.deepEqual(writes,[]);
  mouse('entry-e2',2); await flush();
  assert.deepEqual(writes,[{session:'s',revision:'r',op:'jump',id:'e2'}]);
});

test('right click exposes jump for the clicked main entry',async()=>{
  const {mouse,render,clicks,click,writes,flush}=await harness(true);
  mouse('entry-e2',1,'right'); render();
  assert.ok(clicks.has('tree-menu-jump'));
  assert.deepEqual(writes,[]);
  click('menu-jump'); await flush();
  assert.deepEqual(writes,[{session:'s',revision:'r',op:'jump',id:'e2'}]);
});

test('watch renews separately every three seconds only while tree is visible',async()=>{
  const {view,watches,writes,advance,refresh,click,panel}=await harness(false,null,{treeWatch:true});
  const at=advance(0);
  assert.deepEqual(watches,[{session:'s',at}]);
  advance(2999); await refresh(); assert.equal(watches.length,1);
  advance(1); await refresh(); assert.deepEqual(watches[1],{session:'s',at:at+3000});
  click('close'); advance(3000); await refresh(); assert.equal(watches.length,2);
  panel.hidden=false; await refresh(); assert.equal(watches.length,3);
  panel.children[0].active='other'; advance(3000); await refresh();
  assert.equal(watches.length,3); assert.equal(view.active,false); assert.deepEqual(writes,[]);
});

test('new revisions follow current until scroll, selection or search locks reading',async()=>{
  const {view,data,refresh,click,render,scrollTo}=await harness(false,historyOf(100));
  async function append(n){data.tree={...historyOf(n),revision:'r'+n}; await refresh();}
  await append(101); assert.equal(view.selected,'e101');
  click('tools-e1','current');
  render(); scrollTo(0); render(); scrollTo(2280); scrollTo(1000);
  await append(102); assert.equal(view.selected,'e101'); assert.equal(view.jump,null);
  scrollTo(2308); await append(103); assert.equal(view.selected,'e103');
  click('entry-e99'); await append(104); assert.equal(view.selected,'e99');
  click('current','search'); await append(105); assert.equal(view.selected,'e104');
  view.input.set_value('note5'); view.locate(0); await append(106); assert.equal(view.selected,'e5');
  click('search'); await append(107); assert.equal(view.selected,'e104');
  click('current'); await append(108); assert.equal(view.selected,'e108');
});

test('live revisions overlay immutable base, block mutations and restore history',async()=>{
  const live={session:'s',revision:'l1',entries:[{id:'live-1',role:'user',text:'hello',current:true}]};
  const {view,data,refresh,render,texts,writes,cx}=await harness(false,null,{treeWatch:true,treeLive:live});
  assert.equal(view.selected,'live-1'); render(); assert.ok(texts.includes('实时 · 只读'));
  assert.ok(!texts.includes('回填原文后编辑'));
  assert.equal(view.base.entries[2].current,true); assert.equal(view.tree.entries[2].current,false);
  view.send('keep',cx,view.rows[0]); assert.deepEqual(writes,[]);
  data.tree={session:'s',revision:'r',parts:1};
  live.revision='l2'; live.entries[0].text='updated'; await refresh();
  assert.equal(view.tree.entries.length,4); assert.equal(view.tree.entries.at(-1).text,'updated');
  live.baseRevision='r'; data.tree={...historyOf(4),revision:'committed'}; await refresh();
  assert.equal(view.tree.entries.length,4); assert.equal(view.live,null); assert.equal(view.selected,'e4');
  delete live.baseRevision; data.tree=historyOf(3);
  delete data.treeLive; await refresh(); assert.equal(view.tree.entries.length,3); assert.equal(view.selected,'e3');
  data.tree=null; data.treeLive=live; await refresh(); assert.equal(view.tree.entries.length,1);
  assert.equal(view.selected,'live-1');
});

test('session changes renew immediately and ignore live events from other sessions',async()=>{
  const {view,watches,writes,data,refresh}=await harness(false,null,{treeWatch:true});
  data.treeLive={session:'s',revision:'l',entries:[{id:'live-1',role:'user',text:'old',current:true}]};
  data.tree={session:'new',revision:'r',parts:1}; await refresh();
  assert.equal(watches.at(-1).session,'new'); assert.equal(watches.length,2);
  assert.equal(view.tree,null); assert.deepEqual(writes,[]);
  data.tree={...historyOf(2),session:'new'}; await refresh();
  assert.equal(view.selected,'e2'); assert.equal(view.live,null);
  data.treeLive={...data.treeLive,session:'new'};
  data.tree={session:'new',revision:'missing',parts:1}; await refresh();
  assert.equal(view.selected,'live-1'); assert.equal(view.base.entries.length,2);
});

test('busy tree follows streamed events with interruptible easing',async()=>{
  const {view,render,data,refresh,scrollTo,transitions,after,wheel,click}=await harness(false,historyOf(100),{treeWatch:true});
  render(); scrollTo(0); render(); scrollTo(2252);
  data.tree.error='会话正忙，请稍后重试';
  const append=async n=>{
    data.treeLive={session:'s',revision:'live'+n,entries:[{role:'read',text:'progress',id:'l'+n,current:true}]};
    await refresh(); render();
  };
  await append(1); scrollTo(2252); render();
  assert.equal(view.selected,'l1');
  assert.ok(transitions.includes('opacity') && transitions.includes('top'));
  after.shift()(); assert.equal(view.motion.start,false);
  render(); scrollTo(2258);
  await append(2); scrollTo(2258); wheel(12); after.shift()();
  assert.equal(view.motion,null); assert.equal(view.follow,false);
  await append(3); assert.notEqual(view.selected,'l3');
  click('current'); assert.equal(view.selected,'l3'); assert.equal(view.follow,true);
});

test('layout clamping on a shorter live card keeps following at bottom',async()=>{
  const {view,data,refresh}=await harness(false,historyOf(2),{treeWatch:true});
  view.jump=null; view.readY=140;
  data.treeLive={session:'s',revision:'in-progress',entries:[{id:'live',role:'assistant',text:'update',current:true}]};
  await refresh(); assert.equal(view.selected,'live');
  view.jump=null; view.readY=50;
  delete data.treeLive; data.tree={...historyOf(3),revision:'completed'};
  await refresh(); assert.equal(view.selected,'e3');
});

test('chat jumps use the selected main event id and revision for each role',async()=>{
  const {click,flush,writes,view}=await harness(true);
  for(const id of ['e2','e3','e1']) {
    click('entry-'+id,'jump'); await flush();
    assert.deepEqual(writes.shift(),{op:'jump',session:'s',revision:'r',id});
    assert.equal(view.selected,id);
  }
});

test('nested history previews stay local and stale rows cannot jump',async()=>{
  const {view,cx,render,texts,writes,tree,refresh,flush}=await harness(true);
  render();
  assert.ok(texts.includes('历史分支 · 只读预览'));
  assert.ok(!texts.includes('跳到聊天'));
  view.send('jump',cx,view.rows.find(r=>r.entry.id==='e5'));
  const stale=view.rows.find(r=>r.entry.id==='e2');
  tree.revision='r2'; await refresh();
  view.send('jump',cx,stale); await flush();
  assert.deepEqual(writes,[]);
});

test('long output expands in place and resets on selection',async()=>{
  const tree=historyOf(6), output='tool output\n'+'一'.repeat(160);
  tree.entries[4].text=output;
  const {click,render,texts,writes}=await harness(true,tree);
  render(); assert.ok(texts.includes('查看原始输出') && !texts.includes(output));
  click('full'); render(); assert.ok(texts.includes(output));
  click('entry-e2','entry-e5'); render(); assert.ok(!texts.includes(output));
  assert.deepEqual(writes,[]);
});

test('tool intent and nullable status preserve output search and expansion',async()=>{
  const tree=historyOf(6);
  Object.assign(tree.entries[1],{intent:null,isError:null});
  Object.assign(tree.entries[2],{intent:'读取配置',isError:false});
  Object.assign(tree.entries[4],{intent:'检查日志',isError:true,text:'Missing\nFile'});
  const {view,render,texts,icons,click}=await harness(true,tree);
  render();
  for(const icon of ['check.svg','error.svg']) assert.equal(icons.filter(x=>x===icon).length,1);
  for(const value of ['读取配置','检查日志','note2'])
    assert.equal(texts.filter(t=>t===value).length,1,value);
  assert.ok(!texts.includes('Missing\nFile'));
  for(const q of ['检查日志','missing file']) {
    view.input.set_value(q);
    assert.equal(view.matches().map(r=>r.entry.id).join(),'e5');
  }
  click('full'); render(); assert.ok(texts.includes('Missing\nFile'));
});

test('compact rows, raw search and event filters keep the original tree',async()=>{
  const tree=historyOf(6);
  Object.assign(tree.entries[1],{role:'assistant',text:'**完成** `检查`'});
  Object.assign(tree.entries[2],{role:'terminal',text:'[terminal] result: {"raw":"detail"}',intent:'检查版本',isError:true});
  const {click,render,texts,icons,writes,view}=await harness(false,tree);
  assert.equal(writes.shift()?.op,'list');
  assert.deepEqual(render(),['e1','e2']);
  assert.ok(texts.includes('4 项工具') && !texts.includes('当前'));
  click('tools-e2'); render();
  assert.ok(texts.includes('完成 检查') && texts.includes('终端') && texts.includes('6 个事件'));
  assert.ok(icons.includes('ring.svg') && icons.includes('terminal.svg'));
  click('filter','filter-1'); assert.deepEqual(render(),['e1','e2']);
  click('filter','filter-3'); assert.deepEqual(render(),['e3']);
  click('search'); view.input.set_value('raw'); view.locate(0);
  assert.equal(view.selected,'e3'); assert.equal(view.filter,0);
  click('full'); render(); assert.ok(texts.includes(tree.entries[2].text));
  assert.deepEqual(writes,[]);
});

test('summaries share the preceding message group without interrupting tool order',async()=>{
  const tree=historyOf(7);
  ['summary','user','read','summary','terminal','assistant','summary'].forEach((role,i)=>tree.entries[i].role=role);
  const {render,click,texts,view,icons}=await harness(false,tree,{treeWatch:true});
  assert.deepEqual(render(),['e1','e2','e6']);
  assert.ok(texts.includes('2 项工具 · 1 条摘要') && texts.includes('1 条摘要'));
  assert.equal(icons.filter(i=>i==='current.svg').length,1); // footer only
  assert.ok(!texts.includes('当前'));
  click('current'); assert.deepEqual(render(),['e1','e2','e6','e7']);
  assert.ok(icons.includes('current.svg') && texts.includes('当前'));
  click('tools-e6','tools-e2');assert.deepEqual(render(),['e1','e2','e3','e4','e5','e6']);
  click('tools-e2','tools-e6');assert.deepEqual(render(),['e1','e2','e6','e7']);
  click('tools-e6','search');view.input.set_value('note4');view.locate(0);
  assert.equal(view.selected,'e4');assert.ok(render().includes('e4'));
  click('search');assert.deepEqual(render(),['e1','e2','e6']);
});

test('current button reveals the actual event without redirecting the owner action',async()=>{
  const {render,click,view,tips,texts,icons,writes,flush}=await harness(false,historyOf(3),{treeWatch:true});
  assert.deepEqual(render(),['e1']);
  assert.ok(tips.some(t=>t.includes('包含当前事件')) && icons.filter(i=>i==='current.svg').length===1);
  click('entry-e1','jump');assert.equal(writes[0].id,'e1');
  click('current');assert.deepEqual(render(),['e1','e2','e3']);
  assert.equal(view.selected,'e3');assert.equal(view.reveal,2);
  assert.equal(texts.filter(t=>t==='当前').length,1);
  await flush();
  click('entry-e3','jump');assert.equal(writes[1].id,'e3');
});

test('failed command write releases the pending jump for retry',async()=>{
  const {click,view,writes,data,flush}=await harness(false,historyOf(3),{treeWatch:true,treeReceipts:true});
  data.failCommandWrite=true;
  click('entry-e1','jump');await flush();
  assert.equal(writes.length,0);
  assert.equal(view.pending,null);assert.equal(view.busy,null);
  assert.match(view.message,/无法写入/);
  data.failCommandWrite=false;
  click('jump');await flush();
  assert.equal(writes.length,1);assert.equal(writes[0].id,'e1');
  assert.equal(view.pending.id,writes[0].requestId);assert.equal(view.message,null);
});

test('commands wait for matching execution receipts even without a new revision',async()=>{
  const {click,view,writes,data,refresh,advance}=await harness(false,historyOf(3),{treeWatch:true,treeReceipts:true});
  click('entry-e1','jump','jump');assert.equal(writes.length,1);
  const {session,requestId}=writes[0];assert.ok(requestId);
  data.treeAck={session:'other',requestId,state:'done'};await refresh();assert.ok(view.pending);
  data.treeAck={session,requestId,state:'accepted'};await refresh();assert.ok(view.pending.accepted);
  data.treeAck.state='done';await refresh();assert.equal(view.pending,null);
  click('jump');await refresh();assert.ok(view.pending);
  data.treeRejected={session,requestId:writes[1].requestId,state:'error',message:'busy'};
  await refresh();assert.equal(view.receiptError,'busy');assert.equal(view.pending,null);
  click('jump');advance(31000);await refresh();assert.match(view.receiptError,/未收到/);
  assert.equal(writes.length,3);
  click('jump');data.tree={...historyOf(2),session:'other'};await refresh();
  assert.equal(view.pending,null);assert.equal(view.receiptError,null);
});

test('tool groups stay independent across messages, live updates and search',async()=>{
  const tree=historyOf(6);
  tree.entries[3].role='assistant';
  const {view,click,render,data,texts,refresh,writes}=await harness(false,tree,{treeWatch:true});
  assert.deepEqual(render(),['e1','e4']);
  assert.equal(texts.filter(s=>s==='2 项工具').length,2);
  data.treeLive={session:'s',revision:'live',entries:[{role:'read',text:'needle',id:'l',current:true}]};
  await refresh();
  assert.deepEqual(render(),['e1','e4']);
  assert.ok(texts.includes('3 项工具') && !texts.includes('当前'));
  assert.equal(view.reveal,1);
  click('tools-e1'); assert.deepEqual(render(),['e1','e2','e3','e4']);
  click('tools-e4'); assert.equal(render().length,7);
  click('entry-e5','tools-e4'); assert.deepEqual(render(),['e1','e2','e3','e4']);
  assert.equal(view.selected,'e5');
  click('search'); view.input.set_value('needle'); view.locate(0);
  assert.ok(render().includes('l'));
  click('search'); assert.deepEqual(render(),['e1','e2','e3','e4']);
  view.active=false;await refresh();assert.deepEqual(render(),['e1','e4']);
  assert.deepEqual(writes,[]);
});

test('current user and assistant stay compact until explicitly clicked',async()=>{
  for (const role of ['user','assistant']) {
    const tree=historyOf(2);
    Object.assign(tree.entries[1],{role,text:'第一行\n第二行'});
    const {click,render,view,texts,icons,data,refresh}=await harness(false,tree,{treeWatch:true});
    function compact(){
      render();
      assert.ok(icons.includes('current.svg') && texts.includes('当前'));
      assert.ok(texts.includes('第一行 第二行') && !texts.includes('跳到聊天'));
      assert.equal(view.detailId,null);
    }
    compact();
    click('entry-e2'); render();
    assert.ok(texts.includes('跳到聊天') && texts.includes('第二行'));
    click('entry-e2'); compact();
    click('entry-e1','current'); compact();
    data.treeLive={session:'s',revision:'stream',entries:[{id:'live',current:true,role,text:'第一行\n第二行'}]};
    await refresh();compact();assert.equal(view.selected,'live');
    delete data.treeLive;await refresh();compact();
    click('entry-e2');view.active=false;await refresh();compact();
  }
});

test('explicit kinds and owners preserve tool names and extend only the base group across live',async()=>{
  const tree=historyOf(3);
  Object.assign(tree.entries[0],{kind:'assistant',role:'bot',group:{tools:1,summaries:0,failed:false,containsCurrent:true}});
  Object.assign(tree.entries[1],{kind:'user',group:{tools:0,summaries:0,failed:false,containsCurrent:false}});
  Object.assign(tree.entries[2],{kind:'tool',role:'summary',ownerId:'e1'});
  const {view,render,data,refresh,click,texts}=await harness(false,tree,{treeWatch:true});
  assert.deepEqual(render(),['e1','e2']);
  assert.equal(view.rows[0].toolCount,1);
  click('tools-e1'); render(); assert.ok(texts.includes('summary'));
  data.treeLive={session:'s',revision:'l',entries:[{id:'a',kind:'summary',role:'digest',text:'short'},
    {id:'b',kind:'tool',role:'read',isError:true,current:true,text:'oops'}]};
  await refresh();
  const [first,last]=view.rows;
  assert.equal(first.groupCurrent,false);
  assert.equal(last.summaryCount,1); assert.equal(last.toolCount,1);
  assert.ok(last.groupCurrent && last.toolFailed);
  assert.equal(tree.entries[1].group.tools,0);
});

test('explicit history detail reads use event IDs and server character offsets, independent of receipts',async()=>{
  const tree=historyOf(1);
  tree.branches=[{id:'branch',parent:'e1',entries:[{id:'old',role:'read',truncated:true,text:'short'}]}];
  const {view,data,refresh,click,flush,writes,render,texts}=await harness(false,tree,{treeWatch:true,treeDetails:true,treeReceipts:true});
  click('open-branch','entry-old'); render(); assert.equal(writes.length,0);
  click('full'); await flush();
  const cmd=writes[0];
  assert.deepEqual([cmd.op,cmd.id,cmd.offset,cmd.session,cmd.revision],['detail','old',0,'s','r']);
  assert.ok(cmd.requestId);
  data.treeDetail={...cmd,text:'文😀',next:2}; await refresh(); render();
  assert.ok(texts.includes('文😀') && texts.includes('切换到末尾…'));
  click('detail-next'); await flush(); assert.equal(writes[1].offset,2);
  data.treeDetail={...writes[1],text:'end',next:null}; await refresh(); render();
  assert.ok(texts.includes('end') && !texts.includes('下一页'));
  click('detail-prev'); await flush(); assert.equal(writes[2].offset,0);
  click('entry-e1'); data.treeDetail={...writes[2],text:'stale',next:null}; await refresh(); render();
  assert.equal(view.page,null); assert.ok(!texts.includes('stale'));
});

test('detail ignores stale replies and expires across revisions or sessions',async()=>{
  const tree=historyOf(1); tree.entries[0].truncated=true;
  const {view,data,refresh,click,flush,writes,render,texts,advance}=await harness(false,tree,{treeWatch:true});
  click('entry-e1'); render(); assert.ok(!texts.includes('查看全文'));
  data.treeDetails=true; await refresh(); click('full'); await flush();
  for(const wrong of [{requestId:'old'},{offset:1},{revision:'wrong'},{id:'wrong'},{next:0}]) {
    data.treeDetail={...writes[0],text:'stale',next:null,...wrong}; await refresh(); assert.ok(view.page.loading);
  }
  advance(31000); await refresh(); click('retry'); await flush();
  assert.equal(writes.length,2);
  tree.revision='new'; await refresh(); assert.equal(view.page,null);
  click('full'); await flush(); tree.session='other'; data.treeDetail={...writes[2],text:'stale',next:null};
  await refresh(); assert.equal(view.page,null);
});

test('live overlay allows reading truncated base events only and keeps actions disabled',async()=>{
  const tree=historyOf(1); tree.entries[0].truncated=true;
  const treeLive={session:'s',revision:'live',entries:[{id:'live',role:'assistant',current:true,text:'partial',truncated:true}]};
  const {click,render,writes,texts,flush,refresh,data}=await harness(false,tree,{treeWatch:true,treeDetails:true,treeLive});
  click('entry-live'); render(); assert.ok(!texts.includes('查看全文'));
  click('entry-e1','full'); await flush(); assert.equal(writes[0].revision,'r');
  data.treeDetail={...writes[0],text:'history',next:null}; treeLive.revision='live2';
  await refresh(); render(); assert.ok(texts.includes('history') && !texts.includes('回溯并编辑'));
  click('full'); render(); assert.ok(!texts.includes('history'));
});

async function uncertainSwitch() {
  const h=await harness(true,undefined,{treeReceipts:true,treeWatch:true});
  h.click('switch','confirm-switch'); await h.flush();
  h.data.treeAck={session:'s',requestId:h.writes[0].requestId,state:'accepted'};
  await h.refresh(); h.advance(31001); await h.refresh(); h.render();
  assert.match(h.view.receiptError,/未收到/);
  assert.ok(h.texts.some(t=>t.includes('child') && t.includes('结果待核对')));
  assert.ok(h.texts.some(t=>t.includes('请刷新并核对')));
  for (const id of ['switch','confirm-switch','delete','reselect']) assert.ok(!h.clicks.has('tree-'+id));
  return h;
}

test('unknown switch blocks conflicting writes across reads until late success',async()=>{
  const h=await uncertainSwitch();
  const original=h.data.treeAck;
  h.mouse('entry-e5',1,'right'); h.render();
  assert.ok(!h.clicks.has('tree-menu-switch') && !h.clicks.has('tree-menu-delete'));
  h.click('entry-e2'); h.render(); assert.ok(!h.clicks.has('tree-rewind'));
  for (const op of ['keep','summary','drop','switch','delete']) {
    h.view.stage=op==='switch'?'switch':'confirm';
    h.view.send(op,h.cx,h.view.rows.find(r=>r.entry.id===(['switch','delete'].includes(op)?'e5':'e2')));
  }
  h.view.stage=null;
  assert.equal(h.writes.length,1);
  for (const id of ['jump','reload']) {
    h.click(id); await h.flush();
    h.data.treeAck={session:'s',requestId:h.writes.at(-1).requestId,state:'done'};
    await h.refresh();
  }
  assert.deepEqual(h.writes.map(w=>w.op),['switch','jump','list']);
  h.render(); assert.ok(h.clicks.has('tree-reselect'));
  assert.ok(!h.texts.some(t=>t.includes('请刷新并核对')));
  h.click('entry-e5'); h.render(); assert.ok(!h.clicks.has('tree-switch'));
  h.data.treeAck={...original,state:'done'}; await h.refresh();
  h.click('switch','confirm-switch'); assert.equal(h.writes.length,4);
});

test('unknown write survives session changes and a matching rejection releases it',async()=>{
  const h=await uncertainSwitch();
  h.data.tree={...h.tree,session:'other'}; await h.refresh();
  h.click('entry-e2'); h.render(); assert.ok(h.clicks.has('tree-rewind'));
  h.data.tree=h.tree;
  h.data.treeRejected={...h.data.treeAck,session:'other',state:'error',message:'busy'};
  await h.refresh(); h.render(); assert.ok(!h.clicks.has('tree-reselect'));
  assert.ok(h.texts.some(t=>t.includes('结果待核对')));
  h.data.treeRejected.session='s'; await h.refresh();
  assert.equal(h.view.receiptError,'busy');
  h.click('entry-e2'); h.render(); assert.ok(h.clicks.has('tree-rewind'));
});

test('revision changes do not settle unknown writes and review requires a fresh selection',async()=>{
  const h=await uncertainSwitch();
  h.data.tree={...h.tree,revision:'r2'}; await h.refresh(); h.render();
  assert.ok(h.texts.some(t=>t.includes('e3') && t.includes('r2')));
  h.click('reselect'); h.render();
  assert.equal(h.writes.length,1); assert.equal(h.view.detailId,null);
  assert.ok(!h.clicks.has('tree-confirm-switch'));
  h.click('entry-e5','switch','confirm-switch');
  assert.equal(h.writes[1].revision,'r2');
  assert.notEqual(h.writes[1].requestId,h.writes[0].requestId);
});
