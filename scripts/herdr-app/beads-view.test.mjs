import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';

const source=readFileSync(new URL('./beads-view.js',import.meta.url),'utf8');
function element() {
  return new Proxy({children:[],state:null,key:null,click:null,
    child(node){this.children.push(node);return this;},
    id(key){this.key=key;return this;},
    when(on,fn){if(on) fn(this);return this;},
    on_click(fn){this.click=fn;return this;},
  },{get:(target,key,self)=>target[key]===undefined?()=>self:target[key]});
}
const InputState={new:({placeholder})=>({placeholder,text:'',events:{},
  on(name,fn){this.events[name]=fn;},value(){return this.text;},set_value(text){this.text=text;}
})};
const BeadsView=Function('div','v_flex','h_flex','InputState','Input','ScrollHandle',
  source.replace(/^import .*$/gm,'').replace('export class','return class'))(
  element,element,element,InputState,{new:state=>({state})},{new:()=>({scroll_to_item(){}})});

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
  type('搜索',' cli ');assert.ok(get('item-a'));assert.ok(!get('item-b'));
  type('搜索','');click('done');assert.ok(nodes().includes('已发布'));click('item-c');assert.ok(nodes().includes('交接给下一位'));
  assert.ok(nodes().includes('已发布'));assert.ok(!get('close'));
  click('back');assert.ok(get('item-c'));
});

test('create preserves failed draft even with identical title and clears on new id',()=>{
  const {model,actions,input,type,cx,click,get}=setup();
  assert.equal(get('create').click,null);
  type('新任务',' Alpha ');input('新任务').events.submit({},cx);
  assert.deepEqual(actions,[['create',{title:'Alpha'}]]);
  model.error='失败';assert.equal(input('新任务').value(),' Alpha ');
  click('create');model.error=null;model.loading=true;assert.equal(get('create').click,null);
  model.loading=false;model.items.push({...model.items[0],id:'d'});
  assert.equal(input('新任务').value(),'');
  type('新任务','E');click('create');type('新任务','F');
  model.items.push({id:'e',title:'E',status:'open'});assert.equal(input('新任务').value(),'F');
});

test('show, start, close and restore result only for the original issue',()=>{
  const {click,input,type,model,get,nodes,actions}=setup();
  click('item-a');model.detail={id:'a',description:'详细说明'};
  assert.ok(nodes().includes('详细说明'));click('start');assert.equal(get('close').click,null);
  type('填写',' 通过 ');click('close');model.error='失败';
  assert.deepEqual(actions,[['show',{id:'a'}],['start',{id:'a'}],['close',{id:'a',reason:'通过'}]]);
  click('back');click('item-b');assert.ok(!nodes().includes('详细说明'));
  assert.equal(input('填写').value(),'');assert.ok(!get('start'));
  click('back');click('item-a');assert.equal(input('填写').value(),' 通过 ');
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
