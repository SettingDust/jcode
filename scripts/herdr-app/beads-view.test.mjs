import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';

import {closed,taskTree,when,sectioned} from './beads-list.js';
import {taskMeta} from './beads-meta.js';
const source=readFileSync(new URL('./beads-view.js',import.meta.url),'utf8');
function element() {
  return new Proxy({children:[],state:null,key:null,click:null,
    h(value){this.height=value;return this;},
    w(value){this.width=value;return this;},
    child(node){this.children.push(node);return this;},
    id(key){this.key=key;return this;},
    when(on,fn){if(on) fn(this);return this;},
    on_click(fn){this.click=fn;return this;},
  },{get:(target,key,self)=>target[key]===undefined?()=>self:target[key]});
}
const InputState={new:({placeholder})=>({placeholder,text:'',events:{},
  focus(){},on(name,fn){this.events[name]=fn;},value(){return this.text;},set_value(text){this.text=text;}
})};
const BeadsView=Function('div','v_flex','h_flex','InputState','Input','ScrollHandle','svg','icons','closed','taskTree','when','sectioned','taskMeta',
  source.replace(/^import .*$/gm,'').replace('export class','return class'))(
  element,element,element,InputState,{new:state=>({state})},{new:()=>({scroll_to_item(){}})},element,{},closed,taskTree,when,sectioned,taskMeta);

function setup() {
  const view=new BeadsView(), cx={notify(){}}, actions=[];
  const model={root:'/repo',loading:false,error:null,missing:false,detail:null,items:[
    {id:'a',title:'Alpha',status:'open',labels:['CLI']},
    {id:'b',title:'Beta',status:'in_progress'},
    {id:'c',title:'Gamma',status:'closed',close_reason:'已发布'}]};
  function flatten(n){return [n,...(n.children||[]).flatMap(flatten)];}
  const nodes=()=>flatten(view.render({},cx,model,(name,args,ctx)=>{
    assert.equal(ctx,cx);actions.push([name,args]);
  }));
  const get=id=>nodes().find(n=>n.key==='beads-'+id);
  const click=id=>get(id).click({},cx);
  const input=name=>nodes().find(n=>n.state?.placeholder?.startsWith?.(name))?.state;
  const type=(name,text)=>{const s=input(name);s.set_value(text);s.events.change({},cx);};
  return {model,actions,nodes,get,click,input,type,cx};
}

test('filter by label, switch lists and inspect closed result',()=>{
  const {type,get,click,nodes,model}=setup();
  model.detail={...model.items[2],comments:[{text:'交接给下一位',author:'A'}]};
  assert.ok(get('item-b'));assert.ok(!get('item-c'));
  click('search');type('搜索',' cli ');assert.ok(get('item-a'));assert.ok(!get('item-b'));
  type('搜索','');click('done');assert.ok(nodes().includes('已发布'));click('item-c');click('discuss');assert.ok(nodes().includes('交接给下一位'));
  assert.ok(nodes().includes('已发布'));assert.ok(!get('close'));
  click('back');assert.ok(get('item-c'));
});

test('create preserves failed draft even with identical title and clears on new id',()=>{
  const {model,actions,input,type,cx,click,get}=setup();
  click('new');assert.equal(get('create').click,null);
  type('新任务',' Alpha ');input('新任务').events.submit({},cx);
  assert.deepEqual(actions,[['create',{title:'Alpha'}]]);
  model.error='失败';assert.equal(input('新任务').value(),' Alpha ');
  click('create');model.error=null;model.loading=true;assert.equal(get('create').click,null);
  model.loading=false;model.items.push({...model.items[0],id:'d'});
  assert.equal(input('新任务'),undefined);click('new');
  type('新任务','E');click('create');type('新任务','F');
  model.items.push({id:'e',title:'E',status:'open'});assert.equal(input('新任务').value(),'F');
});

test('show, start, close and restore result only for the original issue',()=>{
  const {click,input,type,model,get,nodes,actions}=setup();
  click('item-a');model.detail={id:'a',description:'详细说明'};
  assert.ok(nodes().includes('详细说明'));click('start');click('close');assert.ok(get('confirm').click);
  type('补充',' 通过 ');click('confirm');model.error='失败';
  assert.deepEqual(actions,[['start',{id:'a'}],['close',{id:'a',reason:'通过'}]]);
  click('back');click('item-b');assert.ok(!nodes().includes('详细说明'));
  click('close');assert.equal(input('补充').value(),'');assert.ok(!get('start'));
  click('back');click('item-a');click('close');assert.equal(input('补充').value(),' 通过 ');
  model.error=null;model.items[0].status='closed';model.items[0].close_reason='通过';
  assert.ok(!get('close'));assert.ok(nodes().includes('通过'));
});

test('missing project still offers history, refresh and panel dismissal',()=>{
  const {click,model,actions,get,nodes}=setup();model.missing=true;
  assert.ok(!nodes().some(n=>String(typeof n==='string'?n:'').includes('自动启用')));
  model.waiting=true;
  const text=nodes().filter(n=>typeof n==='string').join('');
  assert.match(text,/第一条实质性目标.*自动启用/);
  assert.doesNotMatch(text,/bd init/);
  assert.ok(!get('item-a'));click('history');click('refresh');click('exit');
  assert.deepEqual(actions,[['history',{}],['refresh',{}],['closePanel',{}]]);
});

test('expanded parent contains one completed fold and drill-down returns to the list',()=>{
  const {model,click,get,nodes}=setup();
  model.items=[{id:'p',title:'Parent',status:'in_progress'},...model.items.map(i=>({...i,parent:'p'}))];
  assert.ok(get('item-p'));assert.ok(!get('item-a'));click('expand-p');
  assert.equal(get('item-p').height,61);
  assert.equal(get('completed-p').height,27);
  assert.equal(get('child-p-a').height,27);
  assert.ok(nodes().includes('1 / 3'));assert.ok(get('child-p-a'));assert.ok(!get('child-p-c'));
  click('completed-p');click('child-p-c');assert.ok(nodes().includes('工作成果'));
  click('back');assert.ok(get('child-p-c'));click('expand-p');assert.ok(!get('child-p-a'));
});
test('list sizes follow real metadata and group folding keeps counts',()=>{
  const {model,get,click,nodes}=setup();
  model.items[1].assignee='Team';
  assert.equal(get('active').width,68);
  assert.equal(get('done').height,48);
  assert.equal(get('item-a').height,38);
  assert.equal(get('item-b').height,54);
  assert.ok(nodes().includes('Team'));
  click('group-进行中');assert.ok(!get('item-b'));
  assert.ok(nodes().includes('2'));
  click('group-进行中');assert.ok(get('item-b'));
  click('done');assert.equal(get('item-c').height,54);
});
test('manual completion accepts an empty note, supports cancel and reopen',()=>{
  const {click,get,model,actions}=setup();click('item-b');click('close');click('cancel');
  assert.equal(get('confirm'),undefined);click('close');click('confirm');
  assert.deepEqual(actions.at(-1),['close',{id:'b',reason:''}]);
  model.items[1].status='closed';click('reopen');assert.deepEqual(actions.at(-1),['reopen',{id:'b'}]);
  model.items[1].status='open';assert.ok(!get('confirm'));
});
test('delivery facts, comments and session selection use the selected task',()=>{
  const {click,type,input,model,nodes,actions}=setup();
  const session='session_tiger_example';
  Object.assign(model.items[2],{notes:`Jcode · ${session} · main · completed\nresult · 修复 · 验证通过`,close_reason:'修复 · 验证通过'});
  click('done');click('item-c');const fields=nodes();
  assert.ok(fields.includes('验证通过'));assert.ok(fields.includes('Agent 自动记录'));
  assert.equal(fields.filter(s=>s==='未记录').length,2);
  click('session');assert.deepEqual(actions.at(-1),['session',{session}]);click('discuss');
  type('添加交接','备注');click('send');assert.deepEqual(actions.at(-1),['comment',{id:'c',text:'备注'}]);
  assert.equal(input('添加交接').value(),'备注');model.detail={id:'c',comments:[{text:'备注'}]};assert.equal(input('添加交接').value(),'');
});

test('history keeps a separate expansion control beside the date',()=>{
  const {model,click,get,actions}=setup();
  model.items.push({id:'d',status:'closed',parent:'c',title:'Child'});
  click('done');click('expand-c');click('completed-c');
  assert.ok(get('child-c-d'));assert.equal(actions.length,0);
  click('expand-c');click('item-c');assert.equal(actions.length,0);click('discuss');assert.deepEqual(actions.at(-1),['show',{id:'c'}]);
});

test('cold load keeps the full task chrome without exposing stale tasks',()=>{
  const {model,get,nodes}=setup();model.missing=true;model.loading=true;
  for(const name of ['search','new','more','exit','active','done','filter','history'])assert.ok(get(name),name);
  assert.ok(!get('refresh'));assert.ok(!get('item-a'));assert.ok(nodes().includes('正在加载…'));
});
test('details use list data, opening comments once through the menu fetches missing data',()=>{
  const {model,click,nodes,actions}=setup();model.items[0].description='已有说明';model.items[0].comment_count=1;
  click('item-a');assert.ok(nodes().includes('已有说明'));assert.deepEqual(actions,[]);
  click('more');click('discussion');assert.deepEqual(actions,[['show',{id:'a'}]]);
  model.detail={id:'a',comments:[{text:'已读取'}]};click('discuss');click('discuss');assert.ok(nodes().includes('已读取'));assert.equal(actions.length,1);
});

test('attention rows use relative update times and keep the reason',()=>{
  const {model,nodes}=setup();
  Object.assign(model.items[0],{notes:'Jcode · session_tiger_example · main · needs_user\n确认路径',updated_at:new Date(Date.now()-12*60000).toISOString()});
  assert.ok(nodes().includes('12 分钟前'));assert.ok(nodes().includes('确认路径'));
});
