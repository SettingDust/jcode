const test = require('node:test');
const assert = require('node:assert/strict');
const vm = require('node:vm');
const fs = require('node:fs');
const path = require('node:path');

const source = fs.readFileSync(path.join(__dirname, 'context.js'), 'utf8');
function render(data, folded) {
  const labels = [];
  const element = new Proxy({}, { get: () => () => element });
  const stub = () => element;
  const context = vm.runInNewContext(source.slice(source.indexOf('function compactionLabel('))
    .replace('export function context', 'function context') + '\ncontext', {
    h_flex: stub, v_flex: stub, div: stub, pair: stub, button: stub, usage: stub, pct: stub,
    text(label) { labels.push(label); return element; },
  });
  context({}, data, { folded });
  return labels.filter(s => s.startsWith('压缩'));
}

for (const folded of [false, true]) {
  test('Context displays only valid counts and fixed retry labels, folded=' + folded, () => {
    const active = { compacting: true, compactionFailedTimeout: true, error: 'private' };
    assert.deepEqual(render({ ...active, compactionProgress: [0, 3] }, folded), ['压缩中 0/3']);
    for (const counts of [undefined, [1, 0], [-1, 2], [3, 2], ['private', 2], [1, 2, 'private']]) {
      assert.deepEqual(render({ ...active, compactionProgress: counts }, folded), []);
    }
    const idle = { compacting: false, compactionProgress: [1, 2] };
    for (const [flag, expected] of [[true, ['压缩超时，待重试']], [false, ['压缩失败，待重试']],
      [null, []], ['private', []], [undefined, []]]) {
      assert.deepEqual(render({ ...idle, compactionFailedTimeout: flag }, folded), expected);
    }
  });
}
