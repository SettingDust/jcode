const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const src = fs.readFileSync(`${__dirname}/worker-tree.js`, 'utf8');
const links = new Function('readable', src.replace(/^import .*$/gm, '').replaceAll('export ', '') + '\nreturn workerLinks;')(text => text);
const owner = {address:'t1', tab:'main', space:'s'};
const worker = {address:'t2', tab:'workers', space:'s', title:'编译'};
const tabs = [{id:'main', name:'project'}, {id:'workers', name:'Workers · fox · 1234567890'}];
const sessions = new Map([['t1','session_fox_1_abcd1234567890'], ['t3','session_fox_2_abcd0987654321']]);
test('two panes attach to the matching session even when names repeat', () => {
  const result = links([owner,{...owner,address:'t3'},worker,{...worker,address:'t4'}], tabs, sessions);
  assert.deepEqual([...result.keys()], ['t2','t4']);
  for (const item of result.values()) assert.deepEqual(item, {parent:'t1',name:'编译'});
});
test('orphaned, pinned and other-space workers remain top level', () => {
  for (const list of [[worker],[owner,{...worker,pinned:true}],[owner,{...worker,space:'other'}]])
    assert.equal(links(list,tabs,sessions).size,0);
});
test('ambiguous and missing session metadata never guess a parent', () => {
  assert.equal(links([owner,worker],tabs,new Map()).size,0);
  assert.equal(links([owner,{...owner,address:'t5'},worker],tabs,new Map([...sessions,['t5',sessions.get('t1')]])).size,0);
});
