import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const source=readFileSync(new URL('./graphite.js',import.meta.url),'utf8');
const body=source.slice(source.indexOf('const topHeight')).replace('export default class','class');
function fixture(machine){
  const ids=new Map(), labels=[], calls=[], events={};
  const cx={notify(){},stop_propagation(){}};
  function element(){
    const handlers={};
    const node=new Proxy({}, {get:(_,key)=>(a,b)=>{
      if(key==='id') ids.set(a,handlers);
      if(key==='when' && a) b(node);
      if(key==='child' && typeof a==='string') labels.push(a);
      if(key.startsWith('on_')) handlers[key]=b??a;
      if(key==='on_key_down') events.key=a;
      return node;
    }});
    return node;
  }
  let value='';
  const input={value:()=>value,focus(){},on:(name,f)=>events[name]=f,set_value(v){value=v;events.change(null,cx);}};
  const api={theme:()=>({}),layout:()=>({}),findNode:()=>({size:{px:44}}),updates:()=>({app:{ready:true}}),SheetSide:class {},props:()=>({graphite:'spaces',overlay:1}),
    spaces:()=>[{id:'b',name:'Beta',folder:'/repo/tools'},{id:'a',name:'Alpha',machine,folder:'/root/project',active:true}],
    div:element,h_flex:element,v_flex:element,icon:element,svg:element,keys:()=>[],window:()=>({}),formatShortcut:()=>'',
    InputState:{new:()=>input},Input:{new:element},ScrollHandle:{new:()=>({scroll_to_item(){}})},
    run:(...args)=>calls.push(args),openOverlay:o=>calls.push(o),closeOverlay:id=>calls.push(id),toggleSidebar:()=>calls.push('toggle')};
  const view=Function(...Object.keys(api),body+'\nreturn new Graphite()')(...Object.values(api));
  view.init({},cx);
  const render=()=>{labels.length=0;ids.clear();view.spacePicker({});};
  return {view,render,ids,labels,calls,events,input,cx};
}
test('project shows full root and sizes the popup to the sidebar',()=>{
  for(const width of [300,344,510]){
    const {view,ids,labels,calls}=fixture();
    view.project({},width);
    assert.ok(labels.includes('/root/project'));
    for(const id of ['collapse','palette','space-new','project']) ids.get('graphite-'+id).on_click();
    assert.deepEqual(calls.slice(0,3),['toggle',['app.palette'],['space.new']]);
    assert.equal(calls[3].width,width-12);
    assert.deepEqual(calls[3].at,{x:6,y:60});
  }
  assert.match(source,/x:left,y:topHeight\+40/);
});
test('active first, arrow selection and submit',()=>{
  const {render,labels,events,cx,calls}=fixture();
  render();
  assert.ok(labels.includes('当前工作区') && labels.includes('最近使用'));
  assert.ok(labels.indexOf('Alpha')<labels.indexOf('Beta'));
  events.key({key:'down'},cx);render();events.submit();
  assert.deepEqual(calls,[1,['space.select',{id:'b'}]]);
});
test('name and path search, empty state, clear and context menu',()=>{
  const {render,input,labels,ids,calls,events}=fixture();
  for(const term of [' BETA ','TOOLS']){
    input.set_value(term);render();
    assert.ok(ids.has('space-b') && !ids.has('space-a'));
  }
  input.set_value('absent');render();events.submit();
  assert.ok(labels.includes('没有匹配的工作区'));
  assert.equal(calls.length,0);
  ids.get('reset-space').on_click();render();
  ids.get('space-a').on_mouse_down();
  assert.deepEqual(calls[1].props,{menu:'space',space:'a'});
  ids.get('add-workspace').on_click();
  assert.deepEqual(calls.at(-1),['space.new']);
});

test('Agent column keeps machine switcher and settings for local and remote spaces',()=>{
  for (const machine of [null,'build-machine-very-long-hostname']) {
    const {view,ids,labels,calls}=fixture(machine);
    view.machineBar({});
    assert.ok(labels.includes(machine || '本机'));
    ids.get('sheet-machines').on_click();
    ids.get('sheet-settings').on_click();
    assert.equal(calls[0].props.menu,'machines');
    assert.deepEqual(calls[1],['app.settings']);
  }
});

test('collapsed sidebar retains native device and settings controls under the list',()=>{
  const {view,cx}=fixture();
  const base=Object.getPrototypeOf(Object.getPrototypeOf(view));
  const actions=[];
  base.render=()=>{actions.push('agents');return {};};
  base.footer=(_,narrow)=>{actions.push(narrow?'compact-controls':'wide-controls');return {};};
  view.popup=null; view.part='agents';
  view.render(cx);
  assert.deepEqual(actions,['agents','compact-controls']);
});
