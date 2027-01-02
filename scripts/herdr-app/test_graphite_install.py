import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import graphite_install
from test_documents_install import install


class GraphiteTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        mods = root / 'mods'
        self.side = mods / 'jcode-side'
        self.panel = mods / 'jcode-panel'
        self.tabs = mods / 'jcode-tabs/main.js'
        for folder in (self.side, self.panel, self.tabs.parent):
            folder.mkdir(parents=True)
        for name in graphite_install.ASSETS:
            (root / name).write_text(name)
        (self.side / 'main.js').write_bytes(b'original')
        (self.panel / 'mod.json').write_text('{}')
        self.tabs.write_text('tabs')
        self.layout = root / 'layout.json'
        children = [{'id': name, 'content': {'props': {'part': name}}}
                    for name in ('sidebar', 'sidebar-top', 'sidebar-footer', 'tabs', 'main', 'sheet')]
        children.append({'id': 'work-body', 'children': [{'id':'sheet-right-margin'}]})
        children.append({'id': 'sidebar-lists', 'divider': {}, 'children': [
            {'id': 'spaces'}, {'id': 'agents', 'content': {}, 'min': 90}]})
        self.original = json.dumps({'children': children, 'custom': 42})
        self.layout.write_text(self.original)
        self.enterContext(patch.multiple(install, mods=mods, layout=self.layout, src=root))
        self.enterContext(patch.object(install, 'call', return_value='ok'))
        self.enterContext(patch.object(graphite_install.graphite_header, 'transform', return_value='header'))
        self.update = self.enterContext(patch.object(install, 'update_panel'))

    def test_repeat_restore(self):
        backup = install.update_graphite()
        first = self.layout.read_bytes()
        self.assertNotEqual(backup, install.update_graphite())
        self.assertEqual(first, self.layout.read_bytes())
        self.update.assert_not_called()
        self.assertFalse(any('jcode-panel' in file for file in json.loads((backup / 'files.json').read_text())))
        self.assertEqual(self.tabs.read_text(), 'header')
        self.assertEqual((self.side / 'main.js').read_text(), graphite_install.ENTRY)
        self.assertEqual((self.side / 'base-side.js').read_bytes(), b'original')
        for name in graphite_install.ASSETS:
            self.assertEqual((self.side / name).read_text(), name)
        tree = json.loads(first)
        self.assertEqual(tree['custom'], 42)
        for name in ('sidebar-top', 'sidebar-footer'):
            content = install.node(tree, name)['content']
            self.assertEqual(content, {'mod': 'jcode-side', 'props': {'part': name}})
        lists = install.node(tree, 'sidebar-lists')
        self.assertNotIn('divider', lists)
        self.assertEqual([c['id'] for c in lists['children']], ['agents'])
        self.assertEqual(lists['children'][0]['min'], 90)
        for name, px in [('sidebar', 344), ('sidebar-top', 60), ('tabs', 60), ('graphite-tools', 50)]:
            self.assertEqual(install.node(tree, name)['size'], {'px': px})
        self.assertEqual(install.node(tree, 'sheet'), install.node(json.loads(self.original), 'sheet'))
        pane = install.node(tree, 'main')['content']['pane']
        self.assertFalse(pane['lone'])
        self.assertEqual(pane['corners'], {'radii':[6]*4, 'outside':'canvas'})
        graphite_install.restore(backup)
        self.check_original()

    def check_original(self):
        self.assertEqual(self.layout.read_text(), self.original)
        self.assertEqual(self.tabs.read_text(), 'tabs')
        self.assertEqual(list(self.side.iterdir()), [self.side / 'main.js'])
        self.assertEqual((self.side / 'main.js').read_bytes(), b'original')

    def test_tool_panel_is_separate_from_terminal(self):
        tree = json.loads(self.original)
        sheet = install.node(tree,'sheet')
        panel = {'id':'panel','hidden':False,'size':{'px':375}}
        sheet.update(children=[panel], divider={'width':1})
        graphite_install.transform_layout(tree,install.node)
        self.assertEqual(sheet['gap'],4)
        self.assertIsNone(sheet['divider'])
        self.assertEqual(panel['corners'],{'radii':[6]*4,'outside':'canvas'})
        self.assertEqual(panel['size'],{'px':375})
        self.assertFalse(panel['hidden'])

    def test_default_panel_matches_task_board(self):
        tree = json.loads(self.original)
        panel = {'id':'panel','size':{'px':368}}
        install.node(tree,'sheet')['children'] = [panel]
        graphite_install.transform_layout(tree,install.node)
        self.assertEqual(panel['size'],{'px':356})

    def test_graphite_frame(self):
        tree = json.loads(self.original)
        corners = {'radii':[11]*4, 'outside':'chrome'}
        install.node(tree, 'sheet')['corners'] = corners.copy()
        gap = {'sheet':{'corners':None, 'background':'chrome'},
               'main':{'content':{'pane':{'corners':corners.copy()}}},
               'panel':{'corners':corners.copy()}}
        tree['options'] = {'pane_gaps':{'set':{'8':gap}}}
        graphite_install.transform_layout(tree, install.node)
        self.assertTrue(install.node(tree, 'sidebar-footer')['hidden'])
        self.assertEqual(tree['background'], 'canvas')
        self.assertEqual(gap['sheet'], {'corners':None, 'background':'canvas'})
        for item in (install.node(tree, 'sheet'), gap['panel'], gap['main']['content']['pane']):
            self.assertEqual(item['corners'], {'radii':[6]*4, 'outside':'canvas'})
        side = Path(__file__).with_name('graphite.js').read_text(encoding='utf8')
        self.assertIn(f'.rounded({graphite_install.CONTENT_RADIUS}).bg(t.background)', side)

    def test_tab_check_failure(self):
        install.call.side_effect = ['ok', RuntimeError('check failed')]
        with self.assertRaises(RuntimeError):
            install.update_graphite()
        self.check_original()
        self.update.assert_not_called()
        self.assertFalse((self.panel / 'timeline.js').exists())
