import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name('check-local-release.py')


class LocalReleaseTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
        self.env.update(GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull,
                        GIT_AUTHOR_NAME='Test', GIT_AUTHOR_EMAIL='test@example.org',
                        GIT_COMMITTER_NAME='Test', GIT_COMMITTER_EMAIL='test@example.org')
        self.git('init', '-b', 'live')
        (self.root / 'old file').write_text('old')
        self.commit('base')
        self.git('branch', 'candidate')
        (self.root / 'old file').unlink()
        (self.root / 'fix').write_text('fixed')
        self.commit('deployed')

    def git(self, *args):
        return subprocess.check_output(['git', *args], cwd=self.root, env=self.env,
                                       stderr=subprocess.PIPE, text=True).strip()

    def commit(self, message):
        self.git('add', '-A')
        self.git('commit', '-m', message)

    def check(self, code, running='live', candidate='candidate'):
        result = subprocess.run([sys.executable, '-B', SCRIPT, running, candidate],
                                cwd=self.root, env=self.env, capture_output=True, text=True)
        output = result.stdout + result.stderr
        self.assertEqual(result.returncode, code, output)
        self.assertIn(['PASS', 'RISK', 'REVIEW'][code], output)
        return output

    def diverge(self):
        self.git('checkout', 'candidate')
        (self.root / 'extra').write_text('new')
        self.commit('candidate only')

    def test_ancestor_banner(self):
        sha = self.git('rev-parse', '--short=9', 'candidate')
        self.check(0, f'0.0.1+jcode.1.2.3 ({sha})', 'live')

    def test_equivalent_then_reverted(self):
        self.diverge()
        self.git('cherry-pick', 'live')
        self.check(0)
        self.git('revert', '--no-edit', 'HEAD')
        self.check(1)

    def test_missing_paths_even_with_uncommitted_fix(self):
        self.diverge()
        (self.root / 'fix').write_text('fixed')
        before = self.git('status', '--porcelain')
        output = self.check(1)
        self.assertIn("'fix'", output)
        self.assertIn("'old file'", output)
        self.assertNotIn("'extra'", output)
        self.assertEqual(before, self.git('status', '--porcelain'))

    def test_unknown_and_ambiguous(self):
        self.check(2, 'unknown')
        self.check(2, candidate='unknown')
        self.git('tag', 'candidate', 'live')
        self.check(2)


if __name__ == '__main__':
    unittest.main()
