"""Graphite refresh for an existing Jcode layout."""
import json
import shutil
import tempfile
from pathlib import Path

import graphite_header

ENTRY = "export { default } from './graphite.js';\n"
ASSETS = ('graphite.js', 'graphite-model.js')


def transform_layout(tree, node):
    def required(name):
        item = node(tree, name)
        if not item:
            raise ValueError(f'Missing Jcode layout node: {name}')
        return item

    lists = required('sidebar-lists')
    agents = node(lists, 'agents')
    if not agents:
        raise ValueError('Missing agents in sidebar-lists')
    lists['children'] = [agents]
    lists.pop('divider', None)
    for name in ('sidebar-top', 'sidebar-footer', 'agents'):
        required(name)['content']['mod'] = 'jcode-side'
    for name, px in [('sidebar', 344), ('sidebar-top', 54), ('tabs', 54)]:
        required(name)['size'] = {'px': px}


def restore(backup):
    backup = Path(backup).resolve()
    home = backup.parent.parent
    for relative in json.loads((backup / 'files.json').read_text(encoding='utf8')):
        target = (home / relative).resolve()
        target.relative_to(home)
        original = backup / 'original' / relative
        if original.is_file():
            shutil.copy2(original, target)
        else:
            target.unlink(missing_ok=True)


def refresh(src, mods, layout, node, write, save, call):
    side = mods / 'jcode-side'
    tabs = mods / 'jcode-tabs/main.js'
    main = side / 'main.js'
    base = side / 'base-side.js'
    for path in (layout, tabs, main, *(src / name for name in ASSETS)):
        if not path.is_file():
            raise SystemExit(f'Missing Graphite prerequisite: {path}')
    if not base.exists() and main.read_text(encoding='utf8').strip() == ENTRY.strip():
        raise ValueError('Restore the original base-side.js before refreshing Graphite')
    tree = json.loads(layout.read_text(encoding='utf8'))
    transform_layout(tree, node)
    header = graphite_header.transform(tabs.read_text(encoding='utf8'))

    home = mods.parent.resolve()
    root = home / 'graphite-backups'
    root.mkdir(exist_ok=True)
    backup = Path(tempfile.mkdtemp(dir=root, prefix='jcode-'))
    files = [layout, tabs, main, base, *(side / name for name in ASSETS)]
    manifest = []
    for path in files:
        relative = path.resolve().relative_to(home)
        manifest.append(str(relative))
        if path.exists():
            dest = backup / 'original' / relative
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(path, dest)
    save(backup / 'files.json', manifest)
    print(f'Graphite backup: {backup}')
    try:
        if not base.exists():
            shutil.copyfile(main, base)
        for name in ASSETS:
            shutil.copyfile(src / name, side / name)
        write(main, ENTRY)
        write(tabs, header)
        for folder in (side, tabs.parent):
            print(folder.name, call('check', str(folder)).strip()[:180])
        save(layout, tree)
    except BaseException:
        restore(backup)
        raise
    return backup
