#!/usr/bin/env python3
"""Check committed local revisions. Exit 0 for pass, 1 for risk, 2 for review.

For divergent histories require identical final entries on every path changed
by the running side since the common base. Further edits on those paths need
review even when a cherry-pick appears in the candidate history.
"""

import argparse
import os
import re
import subprocess
import sys


def git(*args):
    result = subprocess.run(
        ['git', '--no-replace-objects', *args], capture_output=True,
        env=dict(os.environ, GIT_NO_LAZY_FETCH='1', GIT_OPTIONAL_LOCKS='0'),
    )
    if result.returncode or result.stderr.strip():
        error = result.stderr.decode(errors='replace').strip()
        raise ValueError(error or f'{args[0]} failed')
    return result.stdout


def resolve(version):
    # Also accept the version banner printed by jcode.
    banner = re.fullmatch(r'[^()\n]+\s+\(([0-9a-fA-F]{7,64})\)', version)
    ref = banner[1] if banner else version
    if not ref or any(c in ref for c in ':^~@{}'):
        raise ValueError(f'unsupported version {version!r}')
    return git('-c', 'core.warnAmbiguousRefs=true', 'rev-parse', '--verify', '--end-of-options', ref + '^{commit}').strip().decode('ascii')


def changed(left, right):
    paths = git('diff', '--no-ext-diff', '--no-textconv', '--no-renames',
                '--ignore-submodules=none', '--name-only', '-z', left, right, '--')
    return set(paths.split(b'\0')) - {b''}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('running', help='running commit, ref or version banner')
    parser.add_argument('candidate', help='candidate commit, ref or version banner')
    args = parser.parse_args()
    try:
        running, candidate = resolve(args.running), resolve(args.candidate)
        print(f'running={running} candidate={candidate}')
        bases = git('merge-base', '--all', running, candidate).splitlines()
        if bases == [running.encode()]:
            print('PASS: candidate includes running history')
            return 0
        if len(bases) != 1 or git('rev-parse', '--is-shallow-repository').strip() != b'false':
            raise ValueError('need complete history and a unique merge base')
        missing = changed(bases[0].decode('ascii'), running) & changed(running, candidate)
        if missing:
            print('RISK: running changes missing or different in candidate')
            for path in sorted(missing):
                print(repr(path.decode('utf-8', 'surrogateescape')))
            return 1
        print('PASS: candidate preserves running changes')
        return 0
    except (OSError, ValueError) as exc:
        print(f'REVIEW: {exc}', file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
