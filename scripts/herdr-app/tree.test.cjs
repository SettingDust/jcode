const { test } = require('node:test');
const assert = require('node:assert/strict');
const vm = require('node:vm');
const source = require('node:fs').readFileSync(__dirname+'/tree.js','utf8')
  .replace(/^import .*$/gm,'').replace('export default class','class');

async function harness(explicit=false, initial) {
  const e = (number,role='read') => ({number,id:'e'+number,text:'note'+number,role,current:number===3});
  const tree = {session:'s',revision:'r',entries:[e(1),e(2,'user'),e(3,'assistant')],branches:[
    {id:'child',parent:'e4',entries:[e(5)]}, {id:'old',parent:'e2',entries:[e(4)]},
    {id:'sibling',parent:'e1',entries:[e(6)]}]};
  const data = {tree:initial || tree, panel:explicit?['tree',Date.now()]:null, treeNumber:5};
  const writes=[], clicks=new Map(), pending=[];
  let query='';
  const texts=[];
  function el() {
    let id;
    const node = new Proxy({}, {get:(_,key)=>(...args)=>{
      if(key==='when' && args[0]) args[1](node);
      if(key==='child' && typeof args[0]==='string') texts.push(args[0]);
      if(key==='id') id=args[0];
      if(key==='on_click') clicks.set(id,args[0]);
      return node;
    }});
    return node;
  }
  const cx={notify(){},stop_propagation(){},spawn:f=>pending.push(f(cx)),timer:{every(){}}};
  const Tree=vm.runInNewContext(source+'\nTree',{
    View:class {},div:el,svg:el,v_flex:el,h_flex:el,theme:()=>({}),readable:()=>'',
    Input:{new:el},InputState:{new:()=>({value:()=>query,set_value:v=>query=v,on(){}})},
    ScrollHandle:{new:el},checking:()=>false,current:()=>({address:'tab'}),home:()=>'/home',
    layout:()=>({id:'panel',children:[{id:'panel-body',active:'tree'}]}),
    snapshot:async()=>structuredClone(data),writeTextFile:async(path,json,expected)=>{
      assert.equal(path,'/home/.jcode/herdr-panels/tab.tree-command.json');
      assert.equal(expected,null); writes.push(JSON.parse(json));
    }
  });
  const view=new Tree();
  view.init(null,cx);
  async function flush(){while(pending.length) await pending.shift();}
  await flush();
  function click(...ids){for(const id of ids){ clicks.clear(); view.render(cx); clicks.get('tree-'+id)(null,cx); }}
  return {view,tree,data,texts,cx,writes,click,flush,refresh:async()=>{view.refresh(cx);await flush();}};
}

test('manual list, nested search, branch switch and explicit number',async()=>{
  const {view,writes,click}=await harness();
  assert.deepEqual(writes.shift(),{session:'s',revision:'r',op:'list',id:''});
  view.input.set_value('note5'); view.locate(0);
  assert.deepEqual([...view.open],['old','child']);
  click('switch'); assert.equal(writes[0].id,'child');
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
  view.tree=await view.unpack('tab',meta); view.id='tab'; view.session='s';
  assert.equal(await view.unpack('tab',meta),view.tree);
  view.tree = await view.unpack('tab',{...meta,error:'failed'});
  assert.equal(view.tree.error,'failed');
  assert.equal((await view.unpack('tab',{...meta,error:null})).error,null);
  assert.equal(paths.length,6);
  assert.equal(paths[1],'/home/.jcode/herdr-panels/tab.tree-r-1.json');
});

test('expanded first entry appears once and can manage its branch',async()=>{
  const {view,cx,texts,click,writes}=await harness();
  click('fold-old');
  texts.length=0;
  view.render(cx);
  assert.equal(texts.filter(t=>t.includes('note4')).length,1);
  click('entry-e4','switch');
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
