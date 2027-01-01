import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const src=readFileSync(new URL('./graphite-model.js',import.meta.url),'utf8');
const {navigation,priority,moveTarget,matches,pathKey,projectTint,projectLabel}=await import('data:text/javascript,'+encodeURIComponent(src));
const tabs=['one','shell','two','workers'].map(id=>({id,title:'Same',active:id==='one'}));
const space={id:'here',tabs};
const agents=['one','two','workers'].map(tab=>({tab,address:tab,space:'here',pane:'p-'+tab}));
const panes=agents.map(a=>({pane:a.pane,cwd:'/repo'}));
const view=(id,prev,all=false,parents={workers:'one'})=>navigation({...space,tabs:tabs.map(t=>({...t,active:t.id===id}))},agents,panes,parents,prev,all);
const ids=v=>v.visible.map(t=>t.id);
test('same name and cwd never give another agent ownership',()=>{
  assert.deepEqual(ids(view('one')),['one','shell','workers']);
  assert.deepEqual(ids(view('two','one')),['shell','two']);
  assert.deepEqual(ids(view('two','one',true)),tabs.map(t=>t.id));
});
test('switching to shell or linked worker keeps a valid owner',()=>{
  assert.equal(view('shell','one').selected.address,'one');
  assert.equal(view('workers','one').selected.address,'one');
  assert.equal(view('workers','two').selected.address,'workers');
  assert.deepEqual(ids(view('one',null,false,{workers:'other-space'})),['one','shell']);
});
test('empty and unrelated spaces still show ordinary tabs',()=>{
  assert.deepEqual(ids(navigation(null,[],[],{},null,false)),[]);
  assert.deepEqual(ids(navigation({...space,id:'away'},agents,panes,{},'one',false)),tabs.map(t=>t.id));
});
test('filtered drag uses host indices and ignores stale tabs',()=>{
  assert.deepEqual(moveTarget(tabs,'one','workers'),{id:'one',index:4});
  for(const [a,b] of [['one','one'],['gone','one'],['one','gone']]) assert.equal(moveTarget(tabs,a,b),null);
});
test('path colors use the full normalized project directory',()=>{
  const base='#11111b';
  const dir='E:\\Projects\\Jcode\\';
  assert.equal(projectLabel(dir),'Jcode');
  assert.equal(projectLabel('', 'Docs'),'Docs');
  assert.equal(projectTint(dir,base),projectTint('e:/projects/jcode',base));
  assert.notEqual(projectTint(dir,base),projectTint('D:/worktrees/Jcode',base));
  assert.notEqual(pathKey('/repo/A'),pathKey('/repo/a'));
  assert.notEqual(projectTint(dir,base,true),projectTint(dir,base));
  const stripe = path => projectTint(path,'#cdd6f4',true,true);
  assert.equal(stripe(dir),stripe('e:/projects/jcode'));
  assert.notEqual(stripe(dir),stripe('d:/worktrees/jcode'));
  assert.notEqual(stripe(dir),projectTint(dir,base,true));
  for(const color of ['#11111b','#eff1f5']) assert.match(projectTint(dir,color),/^#[a-f0-9]{6}$/);
});
test('priority and title matching',()=>{
  const rows=['idle','working','blocked','done'].map(status=>({status}));
  assert.deepEqual(rows.sort(priority).map(r=>r.status),['blocked','working','done','idle']);
  assert.equal(matches(tabs,' SaMe ').length,4);
  assert.equal(matches(tabs,'nope').length,0);
});

test('live rows share project selection, hover colors and native fades',()=>{
  const source=readFileSync(new URL('./graphite.js',import.meta.url),'utf8');
  const js=source
    .slice(source.indexOf('const activeSpace =')).replace('export default class','class');
  const nodes=new Map();
  function element() {
    const node=new Proxy({}, {get(o,k){
      if(k in o) return o[k];
      return (...args)=>{
        if(k==='id') nodes.set(args[0],o);
        if(k==='when' && args[0]) args[1](node);
        o['$'+k]=args;
        return node;
      };
    }});
    return node;
  }
  const factory=new Function('SheetSide','div','v_flex','h_flex','svg','icon','projectTint','projectLabel','icons',js+'\nreturn {Graphite,projectColors}');
  const {Graphite,projectColors}=factory(class {},element,element,element,element,element,projectTint,projectLabel,{});
  const view=new Graphite();
  const theme={canvas:'#11111b',foreground:'#cdd6f4',raised:'#313244'};
  const a={cwd:'E:/Projects/jcode',title:'Tiger',label:'test',address:'t1',since:1,status:'working'};
  const tab={id:'tab1',active:true,title:'test'};
  const render=()=>{view.agentRow(theme,a,true);view.tabRow(theme,tab,projectColors(theme,a.cwd));};
  render();
  assert.deepEqual(nodes.get('picked-t1').$bg,nodes.get('picked-tab1').$bg);
  assert.deepEqual(nodes.get('hover-t1').$bg,nodes.get('close-bg-tab1').$bg);
  assert.deepEqual(nodes.get('stripe-t1').$bg,[projectTint(a.cwd,theme.foreground,true,true)]);
  assert.deepEqual(nodes.get('close-bg-tab1').$opacity,[0]);
  nodes.get('close-tab1').$on_hover[0](true,{notify(){}});
  render();
  assert.deepEqual(nodes.get('close-bg-tab1').$opacity,[1]);
  assert.equal(nodes.get('close-bg-tab1').$transition[0],'opacity');
  assert.deepEqual(nodes.get('graphite-tab-tab1').$h,[30]);
});
