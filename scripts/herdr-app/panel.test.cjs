const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { test } = require('node:test');
const vm = require('node:vm');

const source = readFileSync(join(__dirname, 'panel.js'), 'utf8')
  .replace(/^import .*$/gm, '')
  .replace('export default class Panel', 'class Panel');

function fixture(kind = 'Timeline') {
  const text = [];
  let retry, address = 't1';
  function element() {
    let id;
    const view = new Proxy({}, { get: (_, key) => (value, fn) => {
      if (key === 'id') id = value;
      if (key === 'when' && value) fn(view);
      if (key === 'child' && typeof value === 'string') text.push(value);
      if (key === 'on_click' && id === 'retry-timeline') retry = value;
      return view;
    }});
    return view;
  }
  let task, seen, snapshot, part;
  const current = () => ({ address });
  const Panel = vm.runInNewContext(source + '\nPanel', {
    View: class {}, current, home: () => '', props: () => ({page: kind}), checking: () => false,
    layout: () => ({ id: 'panel', children: [{ id: 'panel-body', active: 'timeline' }] }),
    snapshot: async () => structuredClone(snapshot), readTextFile: async () => part,
    ScrollHandle: { new: () => ({}) }, theme: () => ({}), readable: () => '',
    div: element, h_flex: element, v_flex: element, prepareTimeline() {},
    context() {},
    timeline(target, data) {
      const session = data.context.session;
      // Match the address check performed by timeline.js when a quote is submitted.
      seen = { session, selection: target.selection, node: data.timeline.nodes[0].id,
        quote: () => target.id === current().address ? session : null };
    },
  });
  const panel = new Panel();
  panel.history = true;
  const cx = { spawn(fn) { task = fn(cx); }, timer: { every() {} }, notify() {} };
  function render() {
    seen = retry = null;
    text.length = 0;
    panel.render(cx);
    return seen;
  }
  const refresh = async (session, version, node, manual = false) => {
    snapshot = session && { context: { session }, timeline: { version, parts: 1 } };
    part = node instanceof Promise ? node : node && JSON.stringify({ nodes: [{ id: node }] });
    if (!task) panel.init(null, cx);
    else if (manual) retry(null, cx);
    else panel.refresh(cx);
    await task;
    return render();
  };
  return Object.assign(refresh, { render, text, panel, focus(id) { address = id; }, setSnapshot(value) { snapshot = value; } });
}

test('same address and version cannot expose A while B is incomplete or revive old quotes', async () => {
  const refresh = fixture();
  const a = await refresh('A', '1', 'a');
  a.selection.node = 'a';
  assert.equal(a.quote(), 'A');
  assert.equal(await refresh('B', '1', null), null);
  assert.equal(a.quote(), null);
  assert.equal(a.selection.away, true);
  const b = await refresh('B', '1', 'b');
  assert.equal(b.node, 'b');
  assert.equal(b.quote(), 'B');
  assert.equal(b.selection.node, undefined);
  assert.equal(a.quote(), null);
  const restored = await refresh('A', '1', 'a');
  assert.equal(restored.selection.node, 'a');
  assert.equal(restored.quote(), 'A');
  assert.equal(a.quote(), null);
  assert.equal(b.quote(), null);
});

test('missing update within a session keeps the last readable feed and retries', async () => {
  const refresh = fixture();
  const a = await refresh('A', '1', 'first');
  a.selection.node = 'first';
  const pending = await refresh('A', '2', null);
  assert.equal(pending.node, 'first');
  assert.ok(refresh.text.some(line=>/^读取中断，上次读取 [0-9]{2}:[0-9]{2}$/.test(line)));
  assert.equal(pending.selection, a.selection);
  assert.equal(pending.selection.away, undefined);
  const updated = await refresh('A', '2', 'second');
  assert.equal(updated.node, 'second');
  assert.equal(updated.selection.node, 'first');
  assert.ok(!refresh.text.some(line=>line.includes('读取中断')));
});

test('loading, unreadable session and manual retry never revive the old quote', async () => {
  const refresh = fixture();
  const pending = refresh('A', '1', 'first');
  assert.equal(refresh.render(), null);
  assert.ok(refresh.text.includes('正在加载时间线…'));
  const a = await pending;
  assert.equal(await refresh(null), null);
  assert.equal(refresh.panel.interrupted, true);
  assert.equal(a.quote(), null);
  const restored = await refresh('A', '1', null, true);
  assert.equal(restored.node, 'first');
  assert.equal(a.quote(), null);
  assert.equal(restored.quote(), 'A');
  assert.ok(!refresh.text.includes('重试'));
});

test('late part after switching away and back cannot overwrite a newer snapshot', async () => {
  const refresh = fixture();
  const a = await refresh('A', '1', 'first');
  let finish;
  const pending = refresh('A', '2', new Promise(resolve => { finish = resolve; }));
  await new Promise(resolve => setImmediate(resolve));
  refresh.focus('t2');
  await refresh('B', '1', 'other');
  refresh.focus('t1');
  await refresh('A', '3', 'latest');
  finish(JSON.stringify({nodes:[{id:'late'}]}));
  assert.equal((await pending).node, 'latest');
  assert.equal(a.quote(), null);
});

test('Context snapshot failure keeps the last readable data and exposes retry', async () => {
  const refresh = fixture('Context');
  assert.equal(await refresh('A', '1', 'first'), null);
  const previous = await refresh(null);
  assert.equal(previous, null);
  assert.equal(refresh.panel.interrupted, true);
});

test('task session requires one exact live snapshot and a stable project', async () => {
  const calls = [];
  const sessions = {a:'session_ant_1', b:'session_ant_12'};
  let root = '/repo', project = root, pending;
  const live = ['a','b'];
  const Panel = vm.runInNewContext(source + '\nPanel', {
    View: class {}, agents: () => [...live.map(address => ({address,app:'jcode'})), {address:'c',app:'other'}],
    snapshot: async address => ({context:{session:sessions[address]}}),
    shared: () => ({b:project}), run: (action,{terminal}) => calls.push([action,terminal]),
  });
  const panel = new Panel();
  panel.taskRoot = () => root;
  const board = panel.board = {model:{root}};
  const cx = {notify(){}, spawn(fn){pending = fn(cx);}};
  function jump(session = 'session_ant_12') {
    panel.taskAction(board,'session',{session},cx);
    return pending;
  }
  await jump('session_ant');
  assert.ok(board.model.sessionError);
  await jump();
  assert.equal(board.model.sessionError,null);
  sessions.a = sessions.b;
  await jump();
  assert.ok(board.model.sessionError);
  sessions.a = null;
  project = '/elsewhere';
  await jump();
  project = root;
  const changed = jump();
  root = '/other';
  await changed;
  root = project;
  const retired = jump();
  live.pop();
  await retired;
  assert.ok(board.model.sessionError);
  assert.deepEqual(calls,[['agent.focus','b']]);
});

test('visible task panel reads the keyed snapshot under the user home',async()=>{
  let pending, path;
  const Panel=vm.runInNewContext(source+'\nPanel',{
    View:class {}, BeadsView:class {}, exec(){}, current:()=>null,
    layout:()=>({id:'panel',children:[{id:'panel-body',active:'timeline'}]}),
    home:()=>'/home/user',readTextFile:async file=>{path=file;},
    Beads:class {
      constructor(root,exec,read){this.model={root,missing:true};this.next=0;this.read=read;}
      run(){return this.read('1234abcd');}
    }
  });
  const panel=new Panel();panel.kind='Timeline';panel.taskRoot=()=>'/repo';
  const cx={notify(){},spawn(fn){pending=fn(cx);}};
  panel.refresh(cx);await pending;
  assert.equal(path,'/home/user/.jcode/beads-live/1234abcd.json');
});
