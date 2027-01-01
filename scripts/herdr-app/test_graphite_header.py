"""Run against a private copy of the installed jcode-tabs mod."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from graphite_header import transform


@unittest.skipUnless(os.getenv('HERDR_APP_HOME'), 'requires installed Herdr mods')
class HeaderTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.mod = Path(os.environ['HERDR_APP_HOME']) / 'mods/jcode-tabs'
        cls.source = (cls.mod / 'main.js').read_text(encoding='utf8')

    def test_transform(self):
        result = transform(self.source)
        self.assertEqual(transform(result), result)
        self.assertEqual(transform(self.source.replace('\n', '\r\n')), result.replace('\n', '\r\n'))
        with self.assertRaises(ValueError):
            transform('unrecognized template')

    def test_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = shutil.copytree(self.mod, Path(tmp) / 'jcode-tabs')
            (folder / 'main.js').write_text(transform(self.source), encoding='utf8')
            subprocess.run(['herdr-app', 'check', str(folder)], cwd=tmp, check=True)

    def test_render(self):
        source = transform(self.source).replace('export default class', 'class')
        body = '\n'.join(line for line in source.splitlines() if not line.startswith('import '))
        subprocess.run(['node', '--input-type=commonjs'], input=('class View {}\n' + body + HARNESS).encode(), check=True)


HARNESS = r'''
const assert = require('node:assert/strict');
function element() {
  const values = [];
  const el = new Proxy({values}, {get(obj, key) {
    if (key === 'values') return values;
    return (arg, fn) => {
      if (key === 'when' && arg) fn(el);
      if (key === 'id') values.push(arg);
      if (key === 'child') values.push(...(arg?.values ?? [arg]));
      return el;
    };
  }});
  return el;
}
const div = element, h_flex = div, svg = div, Button = {new: div}, PathBuilder = {fill: div};
const ScrollHandle = {new: div}, props = () => null, theme = div, shared = () => null;
const spaces = () => [{active:true, tabs:[{active:true,id:1,named:true,name:'Title'}]}];
const panes = () => [{tab:1,cwd:'/project',branch:'feature'}], current = () => true;
const layout = () => ({}), settings = () => ({zoom:1}), window = () => ({buttons:true});
const SIDEBAR = {id:'sidebar'}, rememberWidth = div, toggleSidebar = div, run = div;
let sidebar;
const findNode = (_,id) => id === 'sidebar' ? sidebar : null;
const view = new Tabs();
view.syncSidebar = view.syncPanel = view.measure = () => {};
view.init();
for (const [px, hidden, wide] of [[299,false,false],[300,false,true],[344,true,false],[344,false,true],[44,false,false]]) {
  sidebar = {size:{px}, hidden};
  const ids = view.render({}).values;
  for (const id of ['graphite-header','graphite-sidebar','graphite-prev','graphite-next','/project','feature'])
    assert.equal(ids.includes(id), wide, id);
  for (const id of ['tab-scroll','tab-new']) assert.equal(ids.includes(id), !wide, id);
  for (const id of ['panel-tree','panel-files','jcode-workers','minimize','maximize','close-window'])
    assert.ok(ids.includes(id), id);
}
'''

if __name__ == '__main__':
    unittest.main()
