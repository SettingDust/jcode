import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const source=readFileSync(new URL('./graphite.js',import.meta.url),'utf8');
const body=source.slice(source.indexOf('const topHeight')).replace('export default class','class');
function fixture(machine){
  const ids=new Map(), labels=[], calls=[], events={};
  const cx={notify(){},stop_propagation(){}};
  function element(){
    const handlers={children:[]};
    const node=new Proxy({}, {get:(_,key)=>(a,b)=>{
      if(key==='id') ids.set(a,handlers);
      if(key==='child' && typeof a==='object' && a) handlers.children.push(a.styles());
      if(['h','p','px','py','pr','border','border_t','bg','hover'].includes(key)) handlers[key]=a;
      if(key==='w_full') handlers.fullWidth=true;
      if(key==='styles') return handlers;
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
  const render=()=>{labels.length=0;ids.clear();return view.spacePicker({raised:'raised',selected:'selected',hover:'hover'}).styles();};
  return {view,render,ids,labels,calls,events,input,cx};
}
test('project shows full root and sizes the popup to the sidebar',()=>{
  for(const width of [300,344,510]){
    const {view,ids,labels,calls}=fixture();
    assert.equal(view.project({},width).styles().fullWidth,true);
    assert.ok(labels.includes('/root/project'));
    for(const id of ['collapse','palette','space-new','project']) ids.get('graphite-'+id).on_click();
    assert.deepEqual(calls.slice(0,3),['toggle',['app.palette'],['space.new']]);
    assert.equal(calls[3].kind,'window');
    assert.equal(calls[3].width,width-12);
    assert.deepEqual(calls[3].at,{x:6,y:6});
  }
  assert.match(source,/x:left,y:topHeight\+40/);
});
test('picker uses one frame and pads each interactive surface',()=>{
  const {render,ids,events,cx}=fixture();
  const root=render();
  const [top,body]=root.children;
  const [search,list,footer]=body.children;
  assert.equal(typeof root.on_mouse_down_out,'function');
  assert.equal(6+top.h/2,30);
  assert.equal(6+top.px,10);
  assert.equal(ids.get('graphite-project').h,48);
  assert.equal(top.fullWidth,true);
  assert.equal(top.bg,undefined);
  assert.ok(top.children.includes(ids.get('graphite-project')));
  assert.equal(root.border,undefined);
  assert.equal(ids.get('graphite-collapse').bg,undefined);
  assert.equal(ids.get('graphite-project').px+1,12);
  assert.deepEqual([body.border,body.px,search.h,search.px,footer.h,footer.pr],[1,8,42,12,44,12]);
  assert.deepEqual([search.border,search.bg,list.px,footer.border_t],[undefined,undefined,undefined,undefined]);
  assert.ok(!ids.has('space-a'));
  for(const id of ['space-b','add-workspace']){
    const row=ids.get(id);
    assert.deepEqual([row.h,row.px,row.py],[36,12,8]);
    assert.equal(typeof row.on_click,'function');
    assert.equal(row.hover({bg:c=>c}),'hover');
    assert.ok(row.children.every(child=>!child.hover));
  }
  assert.equal(ids.get('space-b').bg,undefined);
  events.key({key:'down'},cx);render();
  assert.equal(ids.get('space-b').bg,'selected');
  assert.ok(!ids.has('space-a'));
});
test('active space stays in the fixed header, arrows and submit select alternatives',()=>{
  const {render,labels,events,cx,calls}=fixture();
  render();
  assert.ok(labels.filter(s=>s==='Alpha').length===1 && labels.includes('最近使用'));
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
  ids.get('graphite-project').on_mouse_down();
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

test('compact rail shows the Agent avatar, retains device controls and expands',()=>{
  const {view,cx,ids,labels,calls}=fixture();
  const agent={address:'tiger',label:'🐯 Example',status:'working'};
  view.compactRail({},[agent],agent);
  assert.ok(labels.includes('🐯'));
  let selected;
  view.focusAgent=(a,on)=>{selected=[a.address,on];};
  ids.get('agent-tiger').on_click(null,cx);
  assert.deepEqual(selected,['tiger',true]);
  ids.get('sheet-machines').on_click();
  ids.get('sheet-settings').on_click();
  view.popup=null; view.part='top';
  view.render(cx);
  ids.get('graphite-expand').on_click();
  assert.equal(calls[0].props.menu,'machines');
  assert.deepEqual(calls.slice(1),[['app.settings'],'toggle']);
});
test('Space trigger pads both lines and the picker accepts Windows path separators',()=>{
  const {view,ids,input,render}=fixture();
  view.project({},344);
  const trigger=ids.get('graphite-project');
  assert.deepEqual([trigger.h,trigger.px,trigger.py],[52,12,7]);
  assert.ok(trigger.children.every(child=>!child.hover));
  input.set_value('ROOT\\pro');render();
  assert.ok(ids.has('space-a'));assert.ok(!ids.has('space-b'));
});

test('expanded header can dismiss the popup or launch existing controls',()=>{
  const {render,ids,calls}=fixture();
  render();
  for(const id of ['project','collapse','palette','space-new'])ids.get('graphite-'+id).on_click();
  assert.deepEqual(calls,[1,1,'toggle',1,['app.palette'],1,['space.new']]);
});
