import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';

const source = await readFile(new URL('./beads-list.js', import.meta.url));
const { taskTree, sectioned, when } = await import(`data:text/javascript;base64,${source.toString('base64')}`);
const now = new Date(2026, 0, 10, 12);
const ids = rows => rows.map(row => row.id);

function fixture(items, overrides = {}) {
  const metadata = new Map(items.map(({ id }) => [id, overrides[id] ?? {}]));
  const tree = taskTree(items.map(item => ({ status: 'open', ...item })), metadata);
  function sections({ done = false, q = '', priorityOnly = false } = {}) {
    return sectioned(tree, done, q, priorityOnly, metadata, now)
      .map(([group, rows]) => [group, ids(rows)]);
  }
  return { tree, sections };
}

test('linked children appear once under their parent and remain searchable when folded', () => {
  const { tree, sections } = fixture([
    { id: 'a.1', title: 'Release notes', dependencies: [{ type: 'parent-child', issue_id: 'a.1', depends_on_id: 'a' }] },
    { id: 'a' },
    { id: 'a.2', parent: { id: 'a' }, status: 'closed', close_reason: 'Published' },
  ], { 'a.1': { name: 'Session Alpha' } });
  assert.deepEqual(ids(tree.children.get('a')), ['a.1', 'a.2']);
  assert.deepEqual(sections(), [['待开始', ['a']]]);
  assert.deepEqual(sections({ q: 'release' }), [['待开始', ['a.1']]]);
  assert.deepEqual(sections({ q: 'alpha' }), [['待开始', ['a.1']]]);
  assert.deepEqual(sections({ q: 'published' }), []);
  assert.deepEqual(sections({ done: true, q: 'published' }), [['时间未知', ['a.2']]]);
});

test('an open child of a closed parent becomes an active root', () => {
  const { sections } = fixture([
    { id: 'a', status: 'closed' }, { id: 'b', parent: 'a' }, { id: 'c', parent: 'b' },
  ]);
  assert.deepEqual(sections(), [['待开始', ['b']]]);
  assert.deepEqual(sections({ done: true }), [['时间未知', ['a']]]);
});

test('missing parents, self-links and cycles keep every task reachable exactly once', () => {
  const items = [
    { id: 'a', parent: 'b' }, { id: 'b', parent: 'c' }, { id: 'c', parent: 'a' },
    { id: 'orphan', parent: 'missing' }, { id: 'self', parent: 'self' },
  ];
  const { tree } = fixture(items);
  const seen = new Set();
  function visit({ id }) {
    assert.ok(!seen.has(id), `Repeated ${id}`);
    seen.add(id);
    tree.children.get(id)?.forEach(visit);
  }
  tree.roots.forEach(visit);
  assert.deepEqual(seen, new Set(ids(items)));
});

test('a pending confirmation promotes all active ancestors', () => {
  const { tree, sections } = fixture([
    { id: 'a', status: 'in_progress' }, { id: 'b', parent: 'a' },
    { id: 'c', parent: 'b', status: 'blocked' }, { id: 'd' },
  ], { c: { needsUser: true } });
  assert.equal(tree.groups.get('b'), '需要处理');
  assert.deepEqual(sections(), [['需要处理', ['a']], ['待开始', ['d']]]);
});

const stamp = (day, hour = 9) => new Date(2026, 0, day, hour, 5).toISOString();

test('history uses local calendar days and sorts by closure time before priority', () => {
  const { sections } = fixture([
    { id: 'early', closed_at: stamp(10), priority: 0 },
    { id: 'late', closed_at: stamp(10, 11), priority: 2 },
    { id: 'previous', updated_at: stamp(9, 23) },
    { id: 'six', closed_at: stamp(4), updated_at: stamp(10) },
    { id: 'seven', closed_at: stamp(3), priority: 1 },
    { id: 'unknown', updated_at: 'invalid' },
  ].map(item => ({ ...item, status: 'closed' })));
  assert.deepEqual(sections({ done: true }), [
    ['今天', ['late', 'early']], ['昨天', ['previous']], ['近 7 天的其他任务', ['six']],
    ['更早', ['seven']], ['时间未知', ['unknown']],
  ]);
  assert.deepEqual(sections({ done: true, priorityOnly: true }), [['今天', ['early']], ['更早', ['seven']]]);
  assert.equal(when({ closed_at: stamp(10) }, now).text, '09:05');
  assert.equal(when({ closed_at: stamp(0) }, now).text, '2025/12/31');
});

test('priority filter includes folded P0 and P1 tasks and combines with search', () => {
  const { sections } = fixture([
    { id: 'normal', priority: 2 }, { id: 'unset' },
    { id: 'older', priority: 1, updated_at: stamp(8) },
    { id: 'newer', priority: 1, updated_at: stamp(9) },
    { id: 'urgent', priority: 0, parent: 'normal', labels: ['Deploy'] },
  ]);
  assert.deepEqual(sections({ priorityOnly: true }), [['待开始', ['urgent', 'newer', 'older']]]);
  assert.deepEqual(sections({ priorityOnly: true, q: 'deploy' }), [['待开始', ['urgent']]]);
  assert.deepEqual(sections({ priorityOnly: true, q: 'normal' }), []);
});

test('unresolved dependencies are distinct from manual blocks and deferred tasks', () => {
  const blocks = id => [{ type: 'blocks', depends_on_id: id }];
  const { sections } = fixture([
    { id: 'active', status: 'in_progress' }, { id: 'done', status: 'closed' },
    { id: 'waiting', dependencies: blocks('active') }, { id: 'ready', dependencies: blocks('done') },
    { id: 'explicit', blocked_by: ['active'] }, { id: 'manual', status: 'blocked' },
    { id: 'later', status: 'deferred', dependencies: blocks('active') },
  ]);
  assert.deepEqual(sections(), [
    ['进行中', ['active']], ['待开始', ['ready']], ['等待依赖', ['waiting', 'explicit']],
    ['受阻', ['manual']], ['已推迟', ['later']],
  ]);
});
