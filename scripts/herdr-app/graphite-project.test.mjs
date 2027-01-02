import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {pathKey} from './graphite-model.js';

const source=readFileSync(new URL('./graphite.js',import.meta.url),'utf8');
const body=source.slice(source.indexOf('const topHeight')).replace('export default class','class');

function fixture(){
  const pane={focused:true,app:'jcode',terminal:'t1',cwd:'/shell'};
  const space={active:true};
  const calls=[], events=[], jobs=[];
  const api={SheetSide:class {},pathKey,panes:()=>[pane],spaces:()=>[space],
    exec:(...args)=>new Promise((resolve,reject)=>calls.push({args,resolve,reject})),
    setShared:(key,value)=>events.push([key,value])};
  const view=Function(...Object.keys(api),body+'\nreturn new Graphite()')(...Object.values(api));
  view.projects={t1:'/one',t2:'/two'};
  const cx={spawn:fn=>jobs.push(fn({notify:()=>events.push('notify')}))};
  return {pane,space,calls,events,jobs,refresh:()=>view.refreshProjectBranch(cx)};
}

test('late Git results cannot overwrite the newly focused project',async()=>{
  const {pane,calls,events,jobs,refresh}=fixture();
  refresh();
  pane.terminal='t2';
  refresh();
  assert.deepEqual(calls.map(c=>c.args),['/one','/two'].map(path=>
    ['git',['-C',path,'symbolic-ref','--quiet','--short','HEAD'],{timeout:3000}]));
  calls[1].resolve({code:0,stdout:'feature/two\r\n'});
  await jobs[1];
  const expected=[['jcode.projectBranch',{path:'/two',branch:'feature/two'}],'notify'];
  assert.deepEqual(events,expected);
  calls[0].resolve({code:0,stdout:'old'});
  await jobs[0];
  assert.deepEqual(events,expected);
});

for(const [name,leave] of [
  ['ordinary terminal',pane=>{pane.app='shell';}],
  ['remote space',(_,space)=>{space.machine='server';}],
  ['matching working directory',pane=>{pane.cwd='/one';}],
]){
  test(`${name} skips local Git and invalidates pending results`,async()=>{
    const {pane,space,calls,events,jobs,refresh}=fixture();
    refresh();
    leave(pane,space);
    refresh();
    assert.equal(calls.length,1);
    calls[0].resolve({code:0,stdout:'stale'});
    await Promise.all(jobs);
    assert.deepEqual(events,[]);
  });
}

for(const [name,fail] of [
  ['nonzero exit',call=>call.resolve({code:1,stdout:'ignore'})],
  ['exec rejection',call=>call.reject(new Error('timeout'))],
]){
  test(`${name} publishes an empty branch for the current project`,async()=>{
    const {calls,events,jobs,refresh}=fixture();
    refresh();
    fail(calls[0]);
    await Promise.all(jobs);
    assert.deepEqual(events,[['jcode.projectBranch',{path:'/one',branch:''}],'notify']);
  });
}
