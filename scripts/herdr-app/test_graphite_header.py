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
const div = element, h_flex = div, v_flex = div, svg = div, Button = {new: div}, PathBuilder = {fill: div};
const projects = {t1:'/parent', t2:'D:\\Worker'};
const ScrollHandle = {new: div}, props = () => ({graphiteTools:rail}), theme = div;
const git = {path:'/different',branch:'agent-git'};
const shared = key => key === 'jcode.projectPaths' ? projects : key === 'jcode.projectBranch' ? git : null;
const spaces = () => [{active:true, tabs:[{active:true,id:1,named:true,name:'Title'}]}];
const panes = () => [{tab:1,pane:'a',cwd:'/other'}, {tab:1,pane:'b',focused:true,program:{name:'Jcode'},status:state,cwd:'/project',branch:'feature'}], current = () => true;
const layout = () => ({}), settings = () => ({zoom:1}), window = () => ({buttons:true});
const SIDEBAR = {id:'sidebar'}, rememberWidth = div, toggleSidebar = div, run = div;
let sidebar, rail = false, state='working';
const tools = ['files','tree','changes','timeline','documents','context'];
const findNode = (_,id) => id === 'sidebar' ? sidebar : id==='graphite-tools' ? {} : id==='panel-body' ? {children:tools.map(id=>({id}))} : null;
const view = new Tabs();
view.syncSidebar = view.syncPanel = view.measure = () => {};
view.init();
for (const [px, hidden, wide] of [[299,false,false],[300,false,true],[344,true,false],[344,false,true],[44,false,false]]) {
  sidebar = {size:{px}, hidden};
  const ids = view.render({}).values;
  for (const id of ['graphite-header','Title','/project','feature','graphite-status-working','graphite-split','graphite-zoom','graphite-more'])
    assert.equal(ids.includes(id), wide, id);
  assert.ok(!ids.includes('工具面板'));
  for (const id of ['graphite-prev','graphite-next']) assert.ok(!ids.includes(id), id);
  for (const id of ['panel-tree','panel-files','jcode-workers','/other','graphite-sidebar']) assert.ok(!ids.includes(id),id);
  for (const id of ['tab-scroll','tab-new']) assert.equal(ids.includes(id), !wide, id);
  for (const id of ['minimize','maximize','close-window'])
    assert.ok(ids.includes(id), id);
}
sidebar = {size:{px:344}, hidden:false};
for (state of ['working','idle','blocked','done',null]) {
  const ids = view.render({}).values;
  const marks = ids.filter(id=>typeof id==='string' && id.startsWith('graphite-status-'));
  assert.deepEqual(marks,state ? ['graphite-status-'+state] : []);
  if(state) assert.ok(ids.indexOf(marks[0]) < ids.indexOf('Title'));
  assert.equal(ids.includes('!'),state==='blocked');
  assert.ok(!ids.some(id=>['运行中','待确认','空闲','已完成'].includes(id)));
}
const parent = {app:'jcode',terminal:'t1',tab:1,focused:true};
const worker = {app:'jcode',terminal:'t2',tab:1,cwd:'/shell',branch:'shell-git'};
const space = {folder:'d:/worker/',branch:'space-git'};
function checkPath(...expected) {
  const values = graphiteTitle({}, {id:1,name:'Workers · Test'}, [parent,worker], space, div, 600).values;
  assert.deepEqual(values.filter(v => typeof v === 'string' && (/^(?:\/|[a-z]:)/i.test(v) || v.endsWith('-git'))), expected);
}
checkPath('/parent');
parent.focused=false;
worker.focused=true;
checkPath('D:/Worker','space-git');
projects.t2='/new';
checkPath('/new');
git.path='/new';
checkPath('/new','agent-git');
delete projects.t2;
checkPath('/shell','shell-git');
projects.t2='/stale';
delete worker.app;
checkPath('/shell','shell-git');
delete worker.cwd;
checkPath('d:/worker/','space-git');
delete space.folder;
checkPath();
rail=true;
const icons = view.render({}).values;
for(const id of tools) assert.ok(icons.includes('panel-'+id),id);
assert.ok(icons.includes('jcode-workers'));
assert.ok(!icons.includes('graphite-header'));
'''

if __name__ == '__main__':
    unittest.main()
