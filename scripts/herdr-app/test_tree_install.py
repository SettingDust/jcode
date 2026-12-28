import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from test_documents_install import install


class TreeInstallTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.layout = root / 'jcode.json'
        self.tabs = root / 'jcode-tabs/main.js'
        self.tabs.parent.mkdir()
        self.tabs.write_text('const iconWidths = (3 + enabled.length) * 32;\n'
                             'const ids = [...enabled, "timeline", "context", "documents"];\n'
                             'bar.child(panelButton("timeline", "Timeline", "custom.svg"));', encoding='utf8')
        self.body = {'id':'panel-body', 'active':'notes', 'children':[{'id':'notes'}]}
        self.layout.write_text(json.dumps(self.body), encoding='utf8')
        for mock in (patch.multiple(install, mods=root, layout=self.layout),
                     patch.object(install, 'call', return_value='ok'),
                     patch.object(install, 'update_float')):
            mock.start()
            self.addCleanup(mock.stop)

    def test_repeat(self):
        install.update_tree()
        install.update_tree()
        tabs = self.tabs.read_text(encoding='utf8')
        self.assertEqual(tabs.count('panelButton("tree"'), 1)
        self.assertIn('custom.svg', tabs)
        self.assertIn('iconWidths = (4 +', tabs)
        self.assertIn('"tree", "timeline", "context", "documents"', tabs)
        self.body['children'].append({'id':'tree','type':'block','content':{'mod':'jcode-tree'}})
        self.assertEqual(json.loads(self.layout.read_text(encoding='utf8')), self.body)
        self.assertTrue((self.layout.parent/'jcode-tree/main.js').is_file())
        icons = list((install.src / 'tree-icons').glob('*.svg'))
        self.assertTrue(icons)
        for icon in icons:
            self.assertEqual((self.layout.parent/'jcode-tree'/icon.name).read_bytes(), icon.read_bytes())
        self.assertEqual(install.update_float.call_count, 2)

    def test_conflict(self):
        self.body['children'].append({'id':'tree','content':{'mod':'custom'}})
        self.layout.write_text(json.dumps(self.body), encoding='utf8')
        with self.assertRaisesRegex(SystemExit, 'already in use'):
            install.update_tree()
        install.call.assert_not_called()
        install.update_float.assert_not_called()
