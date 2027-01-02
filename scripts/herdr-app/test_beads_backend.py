import json
import os
from pathlib import Path
import socket
import tempfile
import unittest
from unittest.mock import patch

import beads_backend as backend


class BackendTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.repo = Path(temp.name).resolve()
        self.root = self.repo / '.beads'
        self.db = self.root / 'embeddeddolt/demo/.dolt'
        (self.db / 'noms').mkdir(parents=True)
        (self.db / 'noms/manifest').touch()
        (self.db / 'repo_state.json').write_text('{}')
        self.meta = self.root / 'metadata.json'
        self.original = json.dumps(dict(database='dolt', backend='dolt', dolt_database='demo',
                                        project_id='test', dolt_mode='embedded')).encode()
        self.meta.write_bytes(self.original)
        self.marker = self.root / 'dolt-server.port'
        self.journal = self.root / 'herdr-recovery.lock'
        with socket.socket() as sock:
            sock.bind((backend.HOST, 0))
            self.port = sock.getsockname()[1]
        self.enterContext(patch.dict(os.environ, {'HOME': temp.name, 'USERPROFILE': temp.name}, clear=True))
        self.snapshot = self.enterContext(patch.object(backend, '_snapshot', return_value={}))
        self.enterContext(patch.object(backend, '_ready'))
        self.popen = self.enterContext(patch.object(backend.subprocess, 'Popen'))
        self.popen.return_value.poll.return_value = None

    def start(self):
        return backend.server(self.repo, Path(__file__), self.port)

    def check_restored(self):
        self.assertEqual(self.meta.read_bytes(), self.original)
        self.assertFalse(self.marker.exists())
        self.assertFalse(self.journal.exists())

    def test_repeat_and_recover(self):
        with self.start() as process:
            self.assertIs(process, self.popen.return_value)
            self.assertEqual(json.loads(self.meta.read_bytes())['dolt_mode'], 'server')
            self.assertEqual(int(self.marker.read_text()), self.port)
            crash = {p: p.read_bytes() for p in (self.meta, self.marker, self.journal)}
            config = json.loads(Path(self.popen.call_args.args[0][-1]).read_bytes())
            self.assertEqual(config['listener'], dict(host=backend.HOST, port=self.port))
            self.assertEqual(list(Path(config['system_variables']['secure_file_priv']).iterdir()), [])
            with self.assertRaises(OSError), self.start():
                self.fail()
        self.check_restored()
        for path, content in crash.items():
            path.write_bytes(content)
        with self.assertRaisesRegex(RuntimeError, 'caller'), self.start():
            raise RuntimeError('caller')
        self.check_restored()
        self.assertEqual(process.terminate.call_count, 2)

    def test_snapshot_mismatch_rolls_back(self):
        self.snapshot.side_effect = [{'demo-1': {}}, {}]
        with self.assertRaisesRegex(RuntimeError, 'verification'), self.start():
            self.fail()
        self.check_restored()
        self.popen.return_value.wait.assert_called_once()

    def test_external_change_survives(self):
        with self.assertRaisesRegex(RuntimeError, 'externally'), self.start():
            self.meta.write_bytes(b'{}')
        self.assertEqual(self.meta.read_bytes(), b'{}')
        self.assertTrue(self.journal.exists())

    def test_busy_port(self):
        with socket.socket() as sock:
            sock.bind((backend.HOST, self.port))
            sock.listen()
            with self.assertRaises(OSError), self.start():
                self.fail()
        self.popen.assert_not_called()
        self.check_restored()

    def test_invalid_store(self):
        for change in (dict(dolt_server_host='remote'), dict(dolt_mode='server'),
                       dict(dolt_database='../shared')):
            self.meta.write_text(json.dumps({**json.loads(self.original), **change}))
            with self.assertRaises(ValueError), self.start():
                self.fail()
        self.snapshot.assert_not_called()

    def test_busy_database(self):
        with backend._exclusive(self.db / 'noms/LOCK'), self.assertRaises(OSError), self.start():
            self.fail()
        self.snapshot.assert_not_called()
        self.check_restored()


if __name__ == '__main__':
    unittest.main()
