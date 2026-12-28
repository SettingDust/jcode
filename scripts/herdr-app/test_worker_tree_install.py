from pathlib import Path
import runpy
import subprocess
import unittest

worker_tree = runpy.run_path(str(Path(__file__).with_name('install.py')))['worker_tree']


class WorkerTreeInstallTests(unittest.TestCase):
    def test_native_parent_and_upgrade(self):
        generated = worker_tree('''this.persist = persist;
    const families = new Map();
    for (const k of all) {
      const pic = appIcon(k.program, 14, t);
      div().h(26).pl(28).pr(8).children(lines.map(line => line));
    }''')
        row = next(line for line in generated.splitlines() if 'const k =' in line)
        old = generated.replace(row, '      const k = worker && !terminal.parent ? { ...terminal, ...worker, jcodeWorker: true } : terminal;')
        self.assertNotEqual(old, generated)
        self.assertEqual(worker_tree(old), generated)
        self.assertEqual(worker_tree(generated), generated)
        self.assertIn('.h(k.jcodeWorker ? 24 : 26)', generated)
        subprocess.run(['node', '-e', '''
const assert = require('node:assert/strict');
function render(terminal, worker) {
''' + row + '''
  return k;
}
const link = {parent: 'lead', name: 'Worker'};
for (const parent of [undefined, 'lead']) {
  assert.deepEqual(render({parent, name: 'original'}, link), {...link, jcodeWorker: true});
}
const other = {parent: 'other', name: 'original'};
assert.equal(render(other, link), other);
assert.equal(render(other, undefined), other);
'''], check=True)


if __name__ == '__main__':
    unittest.main()
