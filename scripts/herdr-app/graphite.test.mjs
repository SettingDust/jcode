import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const src=readFileSync(new URL('./graphite-model.js',import.meta.url),'utf8');
const {mainAgents,navigation,priority,moveTarget,matches,pathKey,projectTint,projectLabel}=await import('data:text/javascript,'+encodeURIComponent(src));
const tabs=['one','shell','two','workers'].map(id=>({id,title:'Same',active:id==='one'}));
const space={id:'here',tabs};
const agents=['one','two','workers'].map(tab=>({tab,address:tab,space:'here',pane:'p-'+tab}));
const panes=agents.map(a=>({pane:a.pane,cwd:'/repo'}));
const view=(id,prev,parents={workers:'one'})=>navigation({...space,tabs:tabs.map(t=>({...t,active:t.id===id}))},agents,panes,parents,prev);
const ids=v=>v.visible.map(t=>t.id);
test('space order includes all agents, workers and shells regardless of focus',()=>{
  for(const {id} of tabs) assert.deepEqual(ids(view(id,'one')),tabs.map(t=>t.id));
  const other={id:'other',tabs:[{id:'other-tab',active:true}]};
  assert.deepEqual(ids(navigation(other,agents,panes,{},'one')),['other-tab']);
});
test('switching to shell or linked worker keeps a valid owner',()=>{
  assert.equal(view('shell','one').selected.address,'one');
  assert.equal(view('workers','one').selected.address,'one');
  assert.equal(view('workers','two').selected.address,'one');
  assert.deepEqual(ids(view('one',null,{workers:'other-space'})),tabs.map(t=>t.id));
});
test('empty and unrelated spaces still show ordinary tabs',()=>{
  assert.deepEqual(ids(navigation(null,[],[],{},null)),[]);
  assert.deepEqual(ids(navigation({...space,id:'away'},agents,panes,{},'one')),tabs.map(t=>t.id));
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
  const glyph=readFileSync(new URL('./graphite-status.js',import.meta.url),'utf8').replace(/^import .*$/gm,'').replace('export function','function');
  const js=glyph+'\n'+source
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
  const factory=new Function('SheetSide','div','v_flex','h_flex','svg','image','icon','projectTint','projectLabel','icons',js+'\nreturn {Graphite,projectColors}');
  const {Graphite,projectColors}=factory(class {},element,element,element,element,element,element,projectTint,projectLabel,{});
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
  assert.deepEqual(nodes.get('graphite-tab-tab1').$h,[38]);
  assert.deepEqual(nodes.get('title-tab1').$h,[36]);
  assert.equal(nodes.has('logo-tab1'),false);
  for(const tint of [true,false]) {
    tab.program={icon:'agent.svg',tint};
    tab.active=tint;
    render();
    const logo=nodes.get('logo-tab1');
    assert.deepEqual(logo.$opacity,[tint?1:0.6]);
    assert.deepEqual(logo.$child[0].$size,[14]);
  }
});

test('worker rows stay out of Agents even before metadata arrives',()=>{
  const map=new Map(tabs.map(t=>[t.id,t]));
  const roots=(parents={},native=new Map())=>mainAgents(agents,map,parents,native).map(a=>a.address);
  assert.deepEqual(roots({workers:'one'}),['one','two']);
  assert.deepEqual(roots({},new Map([['workers','one']])),['one','two']);
  map.set('workers',{name:'Workers · tiger · 0123456789'});
  assert.deepEqual(roots(),['one','two']);
});
test('Jcode emoji survives live titles and explicit tab renames exactly once',()=>{
  const source=readFileSync(new URL('./graphite.js',import.meta.url),'utf8');
  const title=new Function('readable',source.slice(source.indexOf('function titleFor'),source.indexOf('// GPUI animates'))+';return titleFor')(s=>s);
  const lead={app:'jcode',title:'🐯 layout'};
  assert.equal(title({},lead),'🐯 layout');
  assert.equal(title({named:true,name:'build'},lead),'🐯 build');
  assert.equal(title({named:true,name:'🐯 build'},lead),'🐯 build');
  assert.equal(title({named:true,name:'shell'},{app:null}),'shell');
});

test('right caption tracks the selected terminal snapshot without changing tab titles',async()=>{
  const source=readFileSync(new URL('./graphite.js',import.meta.url),'utf8');
  const js=source.slice(source.indexOf('const activeSpace =')).replace('export default class','class');
  const pending=new Map();
  const snapshot=id=>new Promise(resolve=>pending.set(id,resolve));
  const factory=new Function('SheetSide','snapshot','checking','icons','readable',js+'\nreturn {Graphite,titleFor}');
  const {Graphite,titleFor}=factory(class {},snapshot,()=>false,{tiger:'🐯',duck:'🦆'},s=>s);
  const view=new Graphite(), jobs=[];
  const cx={spawn(fn){jobs.push(fn(this));},notify(){}};
  const old={app:'jcode',address:'t1',title:'🦆 Duck · build'};
  const current={app:'jcode',address:'t2',title:'🐯 修复布局'};
  assert.equal(view.caption(old,cx),'🦆 Duck');
  assert.equal(view.caption(current,cx),'💫 Jcode');
  pending.get('t2')({timeline:{label:'🐯 tiger'}});
  await jobs[1];
  pending.get('t1')({timeline:{label:'🦆 Duck'}});
  await jobs[0];
  assert.equal(view.caption(current,cx),'🐯 Tiger');
  assert.equal(titleFor({},current),'🐯 修复布局');
  view.refreshCaption(cx);
  pending.get('t2')(null);
  await jobs[2];
  assert.equal(view.caption({...current,title:old.title},cx),'🦆 Duck');
});

test('project tints separate prior collisions across themes and preserve title contrast',()=>{
  const paths=['E:/Projects','E:/Projects/Minecraft/MoonriseBridges','E:/Projects/Minecraft/ModSets','E:/Projects/cloche'];
  const luminance=hex=>hex.slice(1).match(/../g).reduce((sum,byte,i)=>{
    const c=parseInt(byte,16)/255;
    return sum+[0.2126,0.7152,0.0722][i]*(c<=0.04045 ? c/12.92 : ((c+0.055)/1.055)**2.4);
  },0);
  for(const [canvas,raised,fg] of [['#11111b','#313244','#cdd6f4'],['#eff1f5','#e6e9ef','#4c4f69']]) {
    for(const [base,picked] of [[canvas,false],[canvas,true],[raised,true]]) {
      const colors=paths.map(path=>projectTint(path,base,picked));
      assert.equal(new Set(colors).size,paths.length);
      for(const color of colors) {
        const [lo,hi]=[luminance(fg),luminance(color)].sort((a,b)=>a-b);
        assert.ok((hi+0.05)/(lo+0.05)>=4.5,`${fg} on ${color}`);
      }
    }
  }
});
