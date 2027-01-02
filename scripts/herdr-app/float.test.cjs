// Run with node --test scripts/herdr-app/float.test.cjs
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { test } = require('node:test');
const vm = require('node:vm');

const source = readFileSync(join(__dirname, 'float.js'), 'utf8')
  .replace(/^import .*$/gm, '')
  .replace('export default class Workers', 'class Workers');

// Capture motion and clipping styles. Other styling calls remain chainable no-ops.
function element() {
  const node = { children: [], events: {}, style: { transitions: [] } };
  const view = new Proxy(node, {
    get(target, method) {
      if (Object.hasOwn(target, method)) return target[method];
      return (...args) => {
        if (method === 'child') node.children.push(args[0]);
        if (method === 'transition') node.style.transitions.push(args);
        if (method === 'opacity') node.style.opacity = args[0];
        if (method === 'text_color') node.style.color = args[0];
        if (method === 'spin') node.style.spin = args[0];
        if (method === 'left' || method === 'top') node.style[method] = args[0];
        if (method === 'w') node.style.width = args[0];
        if (method === 'h') node.style.height = args[0];
        if (method === 'overflow_hidden') node.style.clipped = true;
        if (method === 'tooltip') node.style.tooltip = args[0];
        if (method === 'id') node.name = args[0];
        if (method === 'when' && args[0]) args[1](view);
        if (method.startsWith('on_')) node.events[method] = args.at(-1);
        return view;
      };
    },
  });
  return view;
}

function harness(zoom = 1, activePanel = null, tools = null) {
  const panel = { id: 'panel', hidden: !activePanel, size: { px: 368 }, children: [{id: 'panel-body', active: activePanel}] };
  const state = new Map();
  const windows = new Map();
  const calls = [];
  let agent = { address: 'test', space:'home' };
  const peers = [];
  let data = {
    used: 50, limit: 100, context: { cache: 0.42, sessionCache: 0.89 },
    overview: { files: [{ path: 'src/example.js', status: 'M', added: 2, removed: 1 }], usage: '10K in ↑ 4K out' },
    workerTasks: [{ task: 'task title', status: 'running' }],
    commits: Array.from({ length: 8 }, (_, i) => ({ hash: String(i), subject: `title${i}`, age: '1m' })),
  };

  async function mount(options) {
    const Workers = vm.runInNewContext(`${source}\nWorkers`, {
      View: class {}, div: element, h_flex: element, v_flex: element,
      svg(path) { const el = element(); el.style.svg = path; return el; },
      theme: () => ({ansi2:'green',ansi3:'amber',accent:'purple',muted:'gray'}), checking: () => false,
      settings: () => ({ zoom }),
      window: { viewport_size: () => ({ width: 1440, height: 900 }) },
      props: () => options ? { ...options.props, overlay: options.id } : {},
      layout: () => ({ children: tools ? [panel, tools] : [panel] }),
      current: () => agent, agents: () => peers,
      snapshot: async id => id === agent?.address ? data : peers.find(a => a.address === id)?.data,
      notify: ({title}) => calls.push(['notice',title]),
      shared: key => state.get(key), setShared: (key, value) => state.set(key, value),
      run: (action, args) => calls.push([action, { ...args }]),
      openOverlay(config) {
        assert.equal(config.kind, 'window');
        assert.equal(config.frame, 'none');
        const id = Symbol();
        windows.set(id, { ...config, id });
        return id;
      },
      closeOverlay: id => assert.ok(windows.delete(id), 'close a live overlay'),
    }, { filename: 'float.js' });
    const view = new Workers();
    const timers = [];
    let pending;
    const cx = {
      timer: { every: (_, fn) => timers.push(fn) },
      spawn(fn) { pending = fn(cx); },
      notify() {}, stop_propagation() {},
    };
    view.init(null, cx);
    await pending;
    const nodes = new Map();
    const strings = new Set();
    function visit(node) {
      if (typeof node === 'string') return strings.add(node);
      if (Object.hasOwn(node, 'name')) nodes.set(node.name, node);
      if (node.style.clipped && node.style.height === 0) return;
      node.children.forEach(visit);
    }
    function render() {
      nodes.clear();
      strings.clear();
      const root = view.render(cx);
      visit(root);
      if (nodes.has('motion-stack')) assert.equal(root, nodes.get('motion-stack'), 'no transparent outer frame');
      if (nodes.has('motion-stack')) assert.equal(nodes.get('motion-stack').style.width, 224);
    }
    render();
    return {
      render, has: text => strings.has(text), bound: id => nodes.has(id),
      style: id => nodes.get(id).style,
      iconColor: id => nodes.get(id).children[0].style.color,
      firstIcon: id => nodes.get(id).children[0].style.svg,
      pageIcon: () => nodes.get('workers-more').children.at(-1).children.at(-1).style.svg,
      spinner: id => nodes.get(id).children[0].style.spin,
      clickable: id => !!nodes.get(id)?.events.on_click,
      wheel(y) { nodes.get('list-agents').events.on_scroll_wheel({delta:{y}},cx); render(); },
      settled: () => pending,
      async tick() {
        for (const fn of timers) fn(cx);
        await pending;
        render();
      },
      click(id) {
        const events = nodes.get(id)?.events;
        assert.ok(events?.on_click, `click ${id}`);
        events.on_mouse_down?.(null, cx);
        events.on_click(null, cx);
        render();
      },
      drag(bounds) {
        const { events } = nodes.get('motion-stack');
        events.on_mouse_down({ position: { x: 80, y: 90 } }, cx);
        events.on_window_mouse_up({ position: { x: 50, y: 60 }, bounds }, cx);
        render();
      },
      hover(id, over) {
        nodes.get(id).events.on_hover(over, cx);
        render();
      },
    };
  }
  return {
    windows, calls, mount, panel, peers,
    select(address) { agent = { address }; },
    disconnect() { agent = null; },
    update(fields) { data = { ...data, ...fields }; },
    async start() {
      const host = await mount();
      await host.tick();
      assert.equal(windows.size, 1);
      const [stack] = windows.values();
      return { host, stack: await mount(stack) };
    },
  };
}

test('worker rows animate only while busy and focus by session, not identical titles', async () => {
  const app = harness();
  const tasks = ['running','waiting','completed','failed'].map((status,i) =>
    ({task:'same',status,session:'session_child_'+i}));
  app.update({context:{session:'session_parent'},workerTasks:tasks});
  for (const i of [1,0]) app.peers.push({address:'t'+i,app:'jcode',space:'home',
    data:{context:{session:tasks[i].session}}});
  const {stack} = await app.start();
  assert.deepEqual(tasks.map((_,i)=>stack.spinner('worker-'+i)),[900,undefined,undefined,undefined]);
  stack.click('worker-0');
  await stack.settled();
  assert.deepEqual(app.calls,[['agent.focus',{terminal:'t0'}]]);
  stack.click('worker-2');
  await stack.settled();
  assert.deepEqual(JSON.parse(JSON.stringify(app.calls[1])),['tab.new',{
    space:'home',argv:['jcode','--fresh-spawn','--resume','session_child_2']}]);
  stack.click('worker-1');
  app.select('different');
  await stack.settled();
  assert.equal(app.calls.length,2);
});

test('unreadable live peers block resume but never hide an exact session match', async () => {
  const app = harness();
  app.update({context:{session:'session_parent'},workerTasks:[{task:'child',session:'session_child'}]});
  const peer = {address:'t1',app:'jcode',space:'home',data:null};
  app.peers.push(peer);
  const {stack} = await app.start();
  stack.click('worker-0');
  await stack.settled();
  assert.equal(app.calls[0][0],'notice');
  peer.data = Promise.reject(new Error('read failed'));
  app.peers.push({...peer,address:'t2',data:{context:{session:'session_child'}}});
  stack.click('worker-0');
  await stack.settled();
  assert.deepEqual(app.calls[1],['agent.focus',{terminal:'t2'}]);
  app.peers.length = 0;
  stack.click('worker-0');
  app.peers.push(peer);
  await stack.settled();
  assert.equal(app.calls[2][0],'notice');
  stack.click('worker-0');
  app.peers.pop();
  await stack.settled();
  assert.equal(app.calls[3][0],'tab.new');
  app.peers.push(peer);
  stack.click('worker-0');
  app.disconnect();
  await stack.settled();
  assert.equal(app.calls.length,4);
});

test('legacy worker label must be unique within this parent tab', async () => {
  const app = harness();
  app.update({context:{session:'session_fox_0123456789'},agents:[['bee · Working']]});
  const peer = {address:'t1',app:'jcode',space:'home',tab_name:'Workers · fox · 0123456789',data:{timelineLabel:'bee'}};
  app.peers.push(peer,{...peer,address:'t2',space:'other'});
  const {stack} = await app.start();
  stack.click('worker-0');
  await stack.settled();
  assert.deepEqual(app.calls,[['agent.focus',{terminal:'t1'}]]);
  peer.data = {timeline:{label:'bee'}};
  stack.click('worker-0');
  await stack.settled();
  assert.deepEqual(app.calls.pop(),['agent.focus',{terminal:'t1'}]);
  app.peers.push({...peer,address:'t3'});
  stack.click('worker-0');
  await stack.settled();
  assert.equal(app.calls[1][0],'notice');
});

test('only explicit success uses a check, only running rows spin', () => {
  const state = vm.runInNewContext(source+'\nworkerState',{View:class {}});
  for (const status of ['queued','starting','waiting','pending','blocked','waiting_network','stalled',
    'stopped','cancelled','failed','crashed','disconnected','ready','unknown','not_completed','']) {
    const item = state({status});
    assert.notEqual(item.symbol,'circle-check',status);
    assert.notEqual(item.symbol,'spinner',status);
    assert.ok(item.caption,status);
  }
  assert.equal(state({status:'completed'}).symbol,'circle-check');
  assert.equal(state({status:'working'}).symbol,'spinner');
});

test('worker SVGs distinguish ready, waiting and stopped with theme colors', async () => {
  const app=harness();
  app.update({workerTasks:['ready','waiting','ready','stopped'].map(status=>({status,task:status}))});
  const {stack}=await app.start();
  assert.deepEqual([0,1,2,3].map(i=>stack.iconColor('worker-'+i)),['green','amber','green','purple']);
});

test('worker rows always mount SVG assets, including idle and unrecognized states', async () => {
  const icons = Object.entries({ready:'circle-dot',idle:'circle-dot',stopped:'circle-stop',starting:'loader',
    cancelled:'circle-minus',stalled:'circle-alert',disconnected:'circle-slash',unknown:'circle-help',
    blocked:'circle-pause',failed:'circle-x',waiting_network:'circle-pause',queued:'clock',
    running:'spinner',completed:'circle-check',waiting:'clock'});
  for (let i=0;i<icons.length;i+=4) {
    const app=harness(), page=icons.slice(i,i+4);
    app.update({workerTasks:page.map(([status])=>({status,task:status}))});
    const {stack}=await app.start();
    page.forEach(([status,name],index)=>{
      const native=['clock','spinner','circle-check'].includes(name);
      assert.equal(stack.firstIcon('worker-'+index),`mods/${native?'workspace-chrome':'jcode-float'}/${name}.svg`,status);
      if (!native) assert.match(readFileSync(join(__dirname,'float-icons',name+'.svg'),'utf8'), /<svg /);
    });
  }
});

test('224px card retains different suffixes, reasons, progress and full task in tooltip', async () => {
  const app = harness();
  const prefix='验证 Worker 启动失联及回执';
  const workerTasks=['恢复','隔离','超时','重试'].map((suffix,i)=>({task:prefix+suffix,
    status:['running','blocked','stopped','failed'][i],label:'Dog'+i,session:'session_test_'+i}));
  Object.assign(workerTasks[0],{progress:'2/3',activity:'面板回归',lastActivity:123456});
  workerTasks[1].reason='请登录';
  workerTasks[3].reason='入口不一致';
  app.update({workerTasks});
  const {stack}=await app.start();
  assert.ok(stack.has('1 运行 · 2 待办') && stack.has('2/3'));
  assert.ok(stack.has('请登录') && stack.has('入口不一致') && stack.has('停止'));
  assert.equal(stack.style('fold-agents').height,26+44+26+44+2);
  const tip=stack.style('worker-0').tooltip;
  for (const part of [prefix+'恢复','Dog0','面板回归','最近活动']) assert.ok(tip.includes(part));
  for (const {task} of workerTasks) assert.ok(stack.has(task.slice(0,4)+'…'+task.slice(-6)));
});

test('overflow navigates to next group, bottom returns and pending count opens folded list', async () => {
  const app=harness();
  const workerTasks=Array.from({length:7},(_,i)=>({task:'任务',status:i===6?'blocked':'running',label:'Dog'+i}));
  app.update({workerTasks});
  const {stack}=await app.start();
  assert.ok(stack.has('Dog1 · 任务') && stack.has('下方还有 3 项'));
  assert.equal(stack.pageIcon(),'mods/jcode-float/arrow-down.svg');
  stack.wheel(-1);
  assert.ok(!stack.bound('worker-0') && stack.bound('worker-4') && stack.has('2–5 / 7'));
  stack.click('workers-more');
  assert.ok(stack.bound('worker-6') && !stack.bound('worker-2') && stack.has('4–7 / 7'));
  assert.ok(stack.has('回到顶部'));
  assert.equal(stack.pageIcon(),'mods/jcode-float/arrow-up.svg');
  stack.click('workers-more');
  assert.ok(stack.bound('worker-0') && !stack.bound('worker-6'));
  stack.click('toggle-agents');
  stack.click('summary-agents');
  assert.ok(stack.has('4–7 / 7'));
  assert.ok(stack.bound('worker-6'));
});

test('removing a previous worker keeps the visible session, switching parent returns to first row', async () => {
  const app=harness();
  const workerTasks=Array.from({length:10},(_,i)=>({session:'session_child_'+i,task:'Task '+i,status:'running'}));
  app.update({context:{session:'session_parent'},workerTasks});
  const {stack}=await app.start();
  stack.click('workers-more');
  assert.ok(stack.has('Task 4') && stack.has('5–8 / 10'));
  app.update({workerTasks:workerTasks.slice(1)});
  await stack.tick();
  assert.ok(stack.has('Task 4') && stack.has('4–7 / 9'));
  app.update({context:{session:'session_other'},workerTasks});
  await stack.tick();
  assert.ok(stack.has('Task 0') && stack.has('1–4 / 10'));
});

test('resume is single-shot during registration and refuses parent or malformed session IDs', async () => {
  const app=harness();
  app.update({context:{session:'session_parent'},workerTasks:['session_child','session_parent','bad id'].map(session=>({session,status:'failed',task:'重试'}))});
  const {stack}=await app.start();
  for(const i of [0,0,1,2]) { stack.click('worker-'+i); await stack.settled(); }
  assert.deepEqual(app.calls.map(c=>c[0]),['tab.new','notice','notice','notice']);
  assert.equal(app.calls[0][1].argv.at(-1),'session_child');
});

test('startup, queue and unassigned cancellations never create tabs', async () => {
  const app=harness();
  app.update({context:{session:'session_parent'},workerTasks:[
    {task:'等待启动',status:'starting',session:'session_a'},
    {task:'排队',status:'queued',session:'session_b'},
    {task:'取消',status:'cancelled'},
  ]});
  const {stack}=await app.start();
  for (const id of ['worker-0','worker-1','worker-2']) {
    assert.ok(!stack.clickable(id));
    assert.doesNotMatch(stack.style(id).tooltip,/点击/);
  }
});

test('fold choices survive terminal switches and new window instances', async () => {
  const app = harness();
  app.update({ workers: 'first' });
  const { stack } = await app.start();
  const [options] = app.windows.values();
  for (const key of ['agents','commits','changes']) stack.click('toggle-'+key);
  app.select('other');
  app.update({ workers: '' });
  await stack.tick();
  for (const key of ['agents','commits','changes']) assert.equal(stack.style('fold-'+key).height, 0);
  app.select('test');
  app.update({ workers: 'first' });
  const restored = await app.mount(options);
  for (const key of ['agents','commits','changes']) assert.equal(restored.style('fold-'+key).height, 0);
  restored.click('toggle-changes');
  const next = await app.mount(options);
  assert.ok(next.style('fold-changes').height > 0);
  app.update({ workers: 'second' });
  await next.tick();
  assert.ok(next.has('task title'));
  assert.equal(next.style('fold-commits').height, 0);
});

function checkTransition(style, property, duration, easing = 'ease-out') {
  const match = style.transitions.find(([key]) => key === property);
  assert.ok(match, 'missing transition for ' + property);
  assert.deepEqual({ ...match[1] }, { duration, easing }, property);
}

test('grip fades and clipped body height follow hover and fold direction', async () => {
  const { stack } = await harness().start();
  for (const over of [true, false]) {
    stack.hover('header-agents', over);
    const grip = stack.style('fade-grip-agents');
    assert.equal(grip.opacity, Number(over));
    checkTransition(grip, 'opacity', over ? 120 : 100, over ? 'ease-out' : 'ease-in-out');
  }
  const height = stack.style('fold-agents').height;
  assert.ok(height > 0);
  stack.click('toggle-agents');
  const folded = stack.style('fold-agents');
  assert.equal(folded.height, 0);
  assert.ok(folded.clipped && !stack.has('task title'));
  checkTransition(folded, 'height', 140, 'ease-in-out');
  stack.click('toggle-agents');
  const expanded = stack.style('fold-agents');
  assert.equal(expanded.height, height);
  assert.ok(stack.has('task title'));
  checkTransition(expanded, 'height', 180);
});

test('snap moves the native frame without transparent margins', async () => {
  for (const zoom of [1, 2]) {
    const app = harness(zoom);
    const { host, stack } = await app.start();
    stack.drag({ x: 24 * zoom, y: 6 * zoom, width: 224 * zoom, height: 200 * zoom });
    await host.tick();
    const [frame] = app.windows.values();
    assert.equal(frame.at.x, 10 * zoom);
    assert.equal(frame.at.y, 10 * zoom);
    await host.tick();
    assert.ok(app.windows.has(frame.id));
  }
});

for (const zoom of [1, 2]) {
  const right = 1440 / zoom - 10 - 224;
  for (const [location, x, y, dx, dy] of [
    ['middle', 220, 120, 0, 0],
    ['right edge', right - 16, 120, 16, 0],
    ['top left', 24, 6, -14, 4],
  ]) {
    test(`reopen stack at visible drag position (${location}, ${zoom}x)`, async () => {
      const app = harness(zoom);
      const { host, stack } = await app.start();
      stack.drag({ x: x * zoom, y: y * zoom, width: 224 * zoom, height: 200 * zoom });
      app.disconnect();
      await host.tick();
      assert.equal(app.windows.size, 0);
      app.select('test');
      await host.tick();
      assert.equal(app.windows.size, 1);
      const [options] = app.windows.values();
      await app.mount(options);
      assert.equal(options.at.x, (x + dx) * zoom);
      assert.equal(options.at.y, (y + dy) * zoom);
    });
  }
}

test('hover, detach, reattach and close frameless windows', async () => {
  const app = harness();
  const { host, stack } = await app.start();
  const [original] = app.windows.keys();
  await host.tick();
  assert.deepEqual([...app.windows.keys()], [original]);
  assert.ok(!stack.bound('pin-agents'));
  stack.hover('header-agents', true);
  assert.ok(stack.bound('pin-agents'));
  stack.hover('header-agents', false);
  assert.ok(!stack.bound('pin-agents'));
  stack.hover('header-agents', true);
  stack.click('pin-agents');
  await host.tick();
  assert.equal(app.windows.size, 2);
  assert.ok(!stack.has('task title') && stack.has('89.00%'));
  const detached = [...app.windows.values()].find(config => config.props.card);
  assert.ok(detached);
  const single = await app.mount(detached);
  assert.ok(single.has('task title') && !single.has('89.00%') && !single.has('title0'));
  single.click('toggle-agents');
  single.click('pin-agents');
  await host.tick();
  stack.render();
  assert.equal(stack.style('fold-agents').height, 0);
  stack.click('toggle-agents');
  assert.ok(stack.has('task title'));
  assert.equal(app.windows.size, 1);
  app.disconnect();
  await host.tick();
  assert.equal(app.windows.size, 0);
  assert.deepEqual(app.calls, []);
});

test('folding and commit expansion stay local, session cache changes refresh', async () => {
  const app = harness();
  const { stack } = await app.start();
  for (const label of ['task title', 'example.js', 'title0', '89.00%', '50.0%']) assert.ok(stack.has(label), label);
  assert.ok(!stack.has('title7'));
  stack.click('more-commits');
  assert.ok(stack.has('title7'));
  stack.click('more-commits');
  assert.ok(!stack.has('title7'));
  stack.click('toggle-changes');
  stack.click('toggle-agents');
  stack.click('toggle-commits');
  for (const label of ['task title', 'example.js', 'title0']) assert.ok(!stack.has(label), label);
  assert.ok(stack.has('89.00%') && !stack.bound('toggle-context'));
  stack.click('head-agents');
  stack.click('summary-commits');
  stack.click('toggle-changes');
  assert.ok(stack.has('task title') && stack.has('title0') && stack.has('example.js'));
  assert.deepEqual(app.calls, []);
  assert.equal(stack.style('cache-hit').tooltip, '会话累计缓存读取量占累计提示词量的比例');
  app.update({ context: { cache: 0.42, sessionCache: 0 } });
  await stack.tick();
  assert.ok(stack.has('0.00%') && !stack.has('89.00%'));
  app.update({ context: { cache: 0.42 } });
  await stack.tick();
  assert.ok(stack.has('—') && !stack.has('0.00%') && !stack.has('42.00%'));
});

test('title, summary and body open the corresponding panel tab once', async () => {
  const app = harness();
  const { stack } = await app.start();
  for (const child of ['changes', 'context']) {
    for (const target of ['head', 'summary', 'open']) {
      stack.click(`${target}-${child}`);
      assert.deepEqual(app.calls.splice(0), [
        ['layout.select', { stack: 'panel-body', child }],
        ['layout.show', { id: 'panel' }],
      ]);
    }
  }
});


test('tree action opens once even when already active and keeps its position', async () => {
  const h = harness(1, 'tree');
  const {stack} = await h.start();
  h.update({panel:['tree',Date.now()],treeNumber:5});
  await stack.tick();
  await stack.tick();
  assert.deepEqual(h.calls, [['layout.select',{stack:'panel-body',child:'tree'}],['layout.show',{id:'panel'}]]);
});

test('document focus opens the native tab once, updates do not steal focus', async () => {
  const h = harness();
  const {stack} = await h.start();
  h.update({documentFocus: ['session', 1, 'notes']});
  await stack.tick();
  assert.deepEqual(h.calls, [['layout.select', {stack:'panel-body', child:'documents'}], ['layout.show', {id:'panel'}]]);
  h.update({documentFocus: ['session', 1, 'notes'], used: 51});
  await stack.tick();
  assert.equal(h.calls.length, 2);
  h.update({documentFocus: ['session', 2, 'notes']});
  await stack.tick();
  assert.equal(h.calls.length, 4);
  h.update({documentFocus: null});
  await stack.tick();
  assert.equal(h.calls.length, 4, 'leave other active tabs alone');
});

test('closing the last document or using Alt+M hides only the active Documents tab', async () => {
  const h = harness(1, 'documents');
  h.update({documentFocus: ['session', 3, 'plan']});
  const {stack} = await h.start();
  h.calls.length = 0;
  h.update({panel: ['documents', Date.now()]});
  await stack.tick();
  assert.deepEqual(h.calls, [['layout.hide', {id:'panel'}]]);
  h.update({documentFocus:null});
  await stack.tick();
  assert.equal(h.calls.at(-1)[0], 'layout.hide');
  assert.equal(h.calls.length, 2);
});

for (const zoom of [1, 2]) {
  test(`sidebar resize preserves dragged stack and pinned positions at ${zoom}x`, async () => {
    const app = harness(zoom);
    const { host, stack } = await app.start();
    const right = 1440 / zoom - 234;
    stack.drag({ x: right * zoom, y: 120 * zoom, width: 224 * zoom, height: 200 * zoom });
    stack.hover('header-agents', true);
    stack.click('pin-agents');
    await host.tick();
    const [original, pinned] = app.windows.values();
    const single = await app.mount(pinned);
    single.drag({ x: 70 * zoom, y: 100 * zoom, width: 224 * zoom, height: 100 * zoom });
    await host.tick();
    assert.ok(app.windows.has(original.id));
    for (const width of [250, 368, 200, 0]) {
      app.panel.hidden = !width;
      app.panel.size.px = width;
      await host.tick();
      assert.equal(app.windows.size, 2);
      assert.ok(app.windows.has(pinned.id));
      const current = [...app.windows.values()].find(w => !w.props.card);
      assert.equal(current.at.x / zoom, right - width);
      assert.equal(current.at.y / zoom, 120);
      await host.tick();
      assert.ok(app.windows.has(current.id));
    }
  });
}

test('default stack follows sidebar without replaying a recent toggle', async () => {
  const app = harness();
  app.update({ panel: ['panel', Date.now()] });
  const { host } = await app.start();
  const [original] = app.windows.values();
  app.panel.hidden = false;
  await host.tick();
  const [moved] = app.windows.values();
  assert.equal(moved.at.x, original.at.x - 368);
  await app.mount(moved);
  assert.equal(app.calls.length, 1);
  app.panel.hidden = true;
  await host.tick();
  assert.equal([...app.windows.values()][0].at.x, original.at.x);
});

for (const zoom of [1, 2]) {
  test(`Graphite reserves the rail and restores dragged positions at ${zoom}x`, async () => {
    const tools = { id: 'graphite-tools', size: { px: 50 } };
    const app = harness(zoom, 'timeline', tools);
    app.panel.size.px = 356;
    const { host } = await app.start();
    const frame = () => [...app.windows.values()][0].at;
    const right = () => frame().x / zoom + 224;
    const width = 1440 / zoom;
    assert.equal(right(), width - 356 - 50 - 23);
    app.panel.hidden = true;
    await host.tick();
    assert.equal(right(), width - 50 - 23);
    const moved = await app.mount([...app.windows.values()][0]);
    moved.drag({ x: (width - 224 - 76) * zoom, y: 120 * zoom, width: 224 * zoom, height: 200 * zoom });
    for (const size of [0, 356, 420, 356, 0]) {
      app.panel.hidden = !size;
      app.panel.size.px = size;
      await host.tick();
      assert.equal(right(), width - (size ? size + 50 + 10 : 70));
      assert.equal(frame().y / zoom, 120);
    }
  });
}
