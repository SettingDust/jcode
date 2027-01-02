"""Graphite refresh for an existing Jcode layout."""
import json
import shutil
import tempfile
from pathlib import Path

import graphite_header

# Graphite outer frame. Keep the tab container and frame in sync (see GRAPHITE.md).
CANVAS = 'canvas'
CONTENT_RADIUS = 6
HEADER_HEIGHT = 60


def content_corners():
    return {'radii': [CONTENT_RADIUS] * 4, 'outside': CANVAS}


ENTRY = "export { default } from './graphite.js';\n"
ASSETS = ('graphite.js', 'graphite-model.js', 'graphite-status.js')


def transform_layout(tree, node):
    def required(name):
        item = node(tree, name)
        if not item:
            raise ValueError(f'Missing Jcode layout node: {name}')
        return item

    tree['background'] = CANVAS
    sheet = required('sheet')
    # Separate the tool panel even when gaps between split terminals are disabled.
    panel = node(tree, 'panel')
    if panel:
        sheet.update(background=CANVAS, corners=None, gap=4, divider=None)
        required('main')['background'] = CANVAS
        # Migrate the stock panel only. Preserve user-resized layouts.
        if panel.get('size') in (None, {'px':368}):
            panel['size'] = {'px':356}
        panel.update(background='background', corners=content_corners(), padding=0)
    elif sheet.get('corners'):
        sheet['corners'].update(content_corners())
    pane = required('main')['content'].setdefault('pane', {})
    # The window's tab bar owns the title. Individual panes need headers only in splits.
    pane['lone'] = False
    if pane.get('header', {}).get('content', {}).get('mod') == 'jcode-pane':
        pane['header'] = {'height': 32, 'content': {'mod': 'sheet-pane'}, 'program_background': True}
    pane['corners'] = content_corners()
    pane['focus'] = {'width': 1, 'color': 'background'}
    for choice in tree.get('options', {}).get('pane_gaps', {}).get('set', {}).values():
        for name in ('sheet', 'main'):
            if name in choice and choice[name].get('background') == 'chrome':
                choice[name]['background'] = CANVAS
        override = choice.get('main', {}).get('content', {}).get('pane', {})
        for item in (override, choice.get('panel', {}), choice.get('sheet', {})):
            if item.get('corners'):
                item['corners'].update(content_corners())

    work = required('work-body')['children']
    if not node(tree, 'graphite-tools'):
        work.append({'id': 'graphite-tools', 'type': 'block', 'size': {'px': 50},
                     'content': {'mod': 'jcode-tabs', 'props': {'graphiteTools': True}}})
    required('sheet-right-margin')['size'] = {'px': 0}
    lists = required('sidebar-lists')
    agents = node(lists, 'agents')
    if not agents:
        raise ValueError('Missing agents in sidebar-lists')
    lists['children'] = [agents]
    lists.pop('divider', None)
    for name in ('sidebar-top', 'sidebar-footer', 'agents'):
        required(name)['content']['mod'] = 'jcode-side'
    # Machine controls now live below the Agent list, leaving Tabs full height.
    required('sidebar-footer')['hidden'] = True
    for name, px in [('sidebar', 344), ('sidebar-top', HEADER_HEIGHT), ('tabs', HEADER_HEIGHT)]:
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
