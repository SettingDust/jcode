import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location('herdr_install', Path(__file__).with_name('install.py'))
install = importlib.util.module_from_spec(spec)
spec.loader.exec_module(install)


class DocumentsInstallTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        home = self.root / 'app'
        self.layout = home / 'layouts/jcode.json'
        mods = home / 'mods'
        self.tabs = mods / 'jcode-tabs/main.js'
        self.documents = mods / 'jcode-documents'
        self.tabs.parent.mkdir(parents=True)
        self.layout.parent.mkdir(parents=True)
        self.children = [{'id': 'notes', 'type': 'block', 'content': {'mod': 'my-notes'}}]
        self.tree = {'id': 'root', 'children': [
            {'id': 'sidebar', 'width': 287},
            {'id': 'panel-body', 'active': 'notes', 'children': self.children},
        ]}
        self.layout.write_text(json.dumps(self.tree), encoding='utf8')
        self.custom = '.child(panelButton("notes", "我的笔记", "notes.svg"))'
        self.tabs.write_text(
            'const iconWidths = (2 + enabled.length) * 32;\n'
            'const panels = [...enabled, "timeline", "context"];\n'
            f'bar{self.custom}.child(panelButton("context", "My Context", "custom.svg"));\n',
            encoding='utf8',
        )
        (self.root / 'documents.js').write_text('// documents', encoding='utf8')
        for mock in (
            patch.multiple(install, home=home, mods=mods, layout=self.layout, src=self.root),
            patch.object(Path, 'home', return_value=self.root),
            patch.object(install, 'call', return_value='ok'),
            patch.object(install, 'install_data'),
            patch.object(install, 'update_float'),
        ):
            mock.start()
            self.addCleanup(mock.stop)

    def test_conflicting_documents_id_refuses_overwrite(self):
        self.children.append({'id': 'documents', 'type': 'block', 'content': {'mod': 'my-docs'}})
        self.layout.write_text(json.dumps(self.tree), encoding='utf8')
        layout = self.layout.read_bytes()
        tabs = self.tabs.read_bytes()
        with self.assertRaisesRegex(SystemExit, 'documents ID is already in use'):
            install.update_documents()
        self.assertEqual(self.layout.read_bytes(), layout)
        self.assertEqual(self.tabs.read_bytes(), tabs)
        self.assertFalse(self.documents.exists())
        install.call.assert_not_called()
        install.update_float.assert_not_called()

    def test_repeat_upgrade_preserves_layout_and_custom_tabs(self):
        install.update_documents()
        self.children.append({'id': 'documents', 'type': 'block', 'content': {'mod': 'jcode-documents'}})
        self.assertEqual(json.loads(self.layout.read_text(encoding='utf8')), self.tree)
        tabs = self.tabs.read_text(encoding='utf8')
        self.assertEqual(tabs.count('panelButton("documents"'), 1)
        self.assertIn('[...enabled, "timeline", "context", "documents"]', tabs)
        self.assertIn(self.custom, tabs)
        self.assertIn('.child(panelButton("context", "My Context", "custom.svg"))', tabs)
        self.assertTrue((self.root / '.jcode/herdr-panels/documents').is_file())

        install.update_documents()
        self.assertEqual(self.tabs.read_text(encoding='utf8'), tabs)
        self.assertEqual(json.loads(self.layout.read_text(encoding='utf8')), self.tree)


if __name__ == '__main__':
    unittest.main()
