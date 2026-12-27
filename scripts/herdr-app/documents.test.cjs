const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { test } = require('node:test');
const vm = require('node:vm');

const source = readFileSync(join(__dirname, 'documents.js'), 'utf8')
  .replace(/^import .*$/gm, '').replace('export default class', 'class');

function setup() {
  const state = { address: 'term' };
  const cx = { notify() {}, spawn(fn) { state.pending = fn(cx); } };
  function element() {
    const calls = {};
    state.nodes.push(calls);
    const node = new Proxy({}, { get: (_, key) => (...args) => {
      calls[key] = args[0];
      return node;
    }});
    return node;
  }
  const Documents = vm.runInNewContext(`${source}\nDocuments`, {
    View: class {}, checking: () => true, theme: () => ({}),
    ScrollHandle: { new: () => ({}) }, div: element, h_flex: element, v_flex: element,
    TextView: { markdown(id, text) {
      const node = element();
      state.markdown = { id, text, calls: state.nodes.at(-1) };
      return node;
    } },
    current: () => state.address && { address: state.address },
    snapshot: async key => { state.key = key; return { documents: state.docs }; },
    run: (command, options) => { state.closed = [command, options.id]; },
  });
  const view = new Documents();
  view.init(null, cx);
  state.render = () => {
    state.nodes = [];
    state.markdown = null;
    view.render(cx);
    return state.markdown?.text;
  };
  state.click = id => {
    state.render();
    state.nodes.find(n => n.id === id).on_click(null, cx);
    return state.render();
  };
  state.load = async (ids, options = {}) => {
    state.docs = { session: 's', focused_page_id: 'a', focus_revision: 1,
      pages: ids.map(id => ({ id, title: id, content: id })), ...options };
    view.refresh(cx);
    await state.pending;
    return state.render();
  };
  return state;
}

test('manual selection survives additions and refresh, deletion falls back to focus or first page', async () => {
  const s = setup();
  assert.equal(await s.load(['b', 'a']), 'a');
  assert.equal(s.key, 'term.documents');
  assert.equal(s.click('tab-b'), 'b');
  const scroll = s.nodes.find(n => n.track_scroll).track_scroll;
  assert.equal(await s.load(['c', 'a', 'b']), 'b');
  assert.equal(s.nodes.find(n => n.track_scroll).track_scroll, scroll);
  assert.equal(await s.load(['c', 'a']), 'a');
  assert.equal(await s.load(['c']), 'c');
  assert.equal(await s.load([]), undefined);
  assert.ok(s.nodes.some(n => n.child === '当前会话暂无文档'));
  s.click('close-documents');
  assert.deepEqual(s.closed, ['layout.hide', 'panel']);
});

test('revision and focused ID independently override manual selection', async () => {
  const s = setup(), pages = ['a', 'b', 'c'];
  await s.load(pages);
  s.click('tab-b');
  assert.equal(await s.load(pages, { focus_revision: 2 }), 'a');
  s.click('tab-b');
  assert.equal(await s.load(pages, { focus_revision: 2, focused_page_id: 'c' }), 'c');
});

test('sessions isolate selection and late terminal reads are discarded', async () => {
  const s = setup(), pages = ['a', 'b'];
  await s.load(pages);
  s.click('tab-b');
  assert.equal(await s.load(pages, { session: 'other' }), 'a');
  assert.equal(await s.load(pages), 'b');
  const pending = s.load(pages, { focus_revision: 2 });
  s.address = 'next';
  assert.equal(await pending, undefined);
  s.address = 'term';
  assert.equal(s.render(), 'b');
  s.address = null;
  await s.load([]);
  assert.ok(s.nodes.some(n => n.child === '请选择本地 Jcode 终端'));
});

test('selectable native Markdown disables HTML, image loading and link navigation', async () => {
  const s = setup();
  const text = await s.load(['# 中文\n![image](https://example.org) ![ref][id] <img src="x">']);
  assert.match(text, /^# 中文/);
  assert.doesNotMatch(text, /!\[/);
  const { calls } = s.markdown;
  assert.equal(calls.raw_html, false);
  assert.equal(calls.selectable, true);
  assert.equal(calls.on_link_click('https://example.org'), undefined);
});
