"""Install Jcode's personal layout on Herdr App 0.1.21. Run with the app open."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

src = Path(__file__).resolve().parent
home = Path(os.getenv('HERDR_APP_HOME', Path.home() / '.config/herdr-app'))
mods = home / 'mods'
layout = home / 'layouts/jcode.json'


def call(*args):
    return subprocess.check_output(['herdr-app', *args], encoding='utf8')


def action(command, **args):
    call('do', command, json.dumps(args))


def write(path, text):
    tmp = path.with_suffix(path.suffix + '.tmp')
    tmp.write_text(text, encoding='utf8')
    tmp.replace(path)


def save(path, value):
    write(path, json.dumps(value, ensure_ascii=False, indent=2) + '\n')


def patch(text, old, new):
    if text.count(old) != 1:
        raise RuntimeError('Unsupported Herdr App version, missing unique marker: ' + old)
    return text.replace(old, new)


def customize_tabs(text):
    text = "import { current, readable } from './data.js';\n" + text
    text = patch(text, '.max_w(170).truncate().child(name)',
                 '.max_w(lead?.app === "jcode" ? 280 : 170).truncate().child(name)')
    text = patch(text, 'const live = clean(lead.title);',
                 'const live = lead.app === "jcode" ? readable(lead.title) : clean(lead.title);')
    text = patch(text, 'mod: "new-menu"', 'mod: "jcode-menu"')
    text = patch(text, 'const windows = w?.platform', '''const showWorkers = Boolean(current());
    const workersOn = shared("jcode.workers") !== false;
    const windows = w?.platform''')
    start = text.index('    const panelWidths = ')
    end = text.index('    const narrowTab', start)
    text = text[:start] + """    const iconWidths = (2 + enabled.filter(id => id === 'files' || id === 'changes').length) * 32;
    const room = tabRoom - (showWorkers ? 28 : 0);
    const panelIcons = room >= 110 + iconWidths;
    const tabWidth = room - (panelIcons ? iconWidths : 0);
""" + text[end:]
    text = patch(text, '.when(!panelLabels, el => el.tooltip(label))', '.tooltip(label)')
    text = patch(text, '.when(panelLabels, el => el.child(label))', '')
    text = patch(text, 'this.syncPanel(space, panel, body, enabled, cx);',
                 'this.syncPanel(space, panel, body, [...enabled, "timeline", "context"], cx);')
    text = patch(text, '.when(w?.buttons, el => el.child(h_flex()', '''.when(panelIcons, el => el.child(panelButton("timeline", "Timeline", "mods/workspace-chrome/clock.svg"))
          .child(panelButton("context", "Context", "mods/workspace-chrome/layers.svg")))
        .when(showWorkers, el => el.child(button("jcode-workers", svg("mods/jcode-tabs/workers.svg").size(16),
          workersOn ? "隐藏会话卡片" : "显示会话卡片", () => setShared("jcode.workers", !workersOn))
          .when(workersOn, btn => btn.bg(t.selected).text_color(t.foreground))))
        .when(w?.buttons, el => el.child(h_flex()''')
    return worker_titles(text.replace('Boolean(program?.icon)', 'Boolean(program?.icon) && lead?.app !== "jcode"'))


def worker_titles(text):
    if 'function workerTitle(' in text:
        return text
    text = patch(text, 'function label(tab, lead) {', """function workerTitle(tab, panes) {
  if (!tab.name?.startsWith('Workers · ')) return null;
  const address = shared('jcode.workerParents')?.[tab.id];
  const owner = address && panes.find(p => p.terminal === address && p.app === 'jcode');
  const parent = owner && spaces().find(s => s.active)?.tabs.find(t => t.id === owner.tab);
  return parent ? label(parent, owner) : null;
}

function label(tab, lead) {""")
    text = patch(text, 'const name = label(c, lead);', """const parentTitle = workerTitle(c, allPanes);
      const name = parentTitle ? `${parentTitle} · Workers` : label(c, lead);""")
    text = patch(text, '.child(div().min_w(0).max_w(lead?.app === "jcode" ? 280 : 170).truncate().child(name))',
                 """.child(parentTitle ? h_flex().min_w(0).items_center().tooltip(name)
          .child(div().min_w(0).max_w(214).truncate().child(parentTitle))
          .child(div().flex_none().child(" · Workers"))
          : div().min_w(0).max_w(lead?.app === "jcode" ? 280 : 170).truncate().child(name))""")
    return patch(text, '.child(label(tab, lead))',
                 '.child(workerTitle(tab, allPanes) ? `${workerTitle(tab, allPanes)} · Workers` : label(tab, lead))')


def update_worker_titles():
    path = mods / 'jcode-tabs/main.js'
    write(path, worker_titles(path.read_text(encoding='utf8')))
    call('check', str(path.parent))


def document_tab(text):
    if 'panelButton("documents"' in text:
        return text
    text = patch(text, 'const iconWidths = (2 +', 'const iconWidths = (3 +')
    text = patch(text, '[...enabled, "timeline", "context"]',
                 '[...enabled, "timeline", "context", "documents"]')
    return patch(text, '.child(panelButton("context",',
                 '.child(panelButton("documents", "文档", "mods/workspace-chrome/file-text.svg"))\n          .child(panelButton("context",')


def customize_side(text):
    text = "import { readable } from './data.js';\n" + text
    text = patch(text, '.max_w(full && detail ? 112 : 200)',
                 '.when(a.app !== "jcode", el => el.max_w(full && detail ? 112 : 200))')
    text = patch(text, 'const live = clean(lead?.title);',
                 'const live = a.app === "jcode" ? readable(lead?.title ?? a.title ?? "") : clean(lead?.title);')
    text = patch(text, 'const pic = appIcon(a.program, 15, t);', 'const pic = a.app === "jcode" ? null : appIcon(a.program, 15, t);')
    text = patch(text, 'const full = byPriority || a.pinned;',
                 'const full = a.app !== "jcode" && (byPriority || a.pinned);')


    return worker_tree(text)


def worker_spacing(text):
    if '.h(k.jcodeWorker ? 24 : 26)' in text:
        return text
    # Normalize the previous equal-height layout before applying the compact rows.
    text = text.replace('    const rowHeight = k.jcodeWorker ? 30 : 26;\n', '')
    text = text.replace('.h(rowHeight).pl(28)', '.h(26).pl(28)').replace('.h(rowHeight / 2 + 4)', '.h(17)')
    text = patch(text, '.h(26).pl(28).pr(8)',
                 '.h(k.jcodeWorker ? 24 : 26).pl(k.jcodeWorker ? 8 + 20 * lines.length : 28).pr(8)')
    return patch(text, '.children(lines.map(line =>', '.children(k.jcodeWorker ? [] : lines.map(line =>')


def worker_spaces(text):
    return text.replace('this.workers.refresh(cx, agents(), spaces().flatMap(s => s.tabs))',
                        'this.workers.refresh(cx, agents(), spaces().flatMap(s => s.tabs.map(t => ({...t, space:s.id}))))')


def worker_tree(text):
    row = ('const k = worker && (!terminal.parent || terminal.parent === worker.parent)'
           ' ? { ...terminal, ...worker, jcodeWorker: true } : terminal;')
    if "from './worker-tree.js'" in text:
        text = text.replace('const k = worker && !terminal.parent ? { ...terminal, ...worker, jcodeWorker: true } : terminal;', row)
        return worker_spacing(worker_spaces(text))
    text = "import { WorkerTree, workerLinks } from './worker-tree.js';\n" + text
    text = patch(text, 'this.persist = persist;', """this.persist = persist;
    this.workers = new WorkerTree();
    const refresh = cx => this.workers.refresh(cx, agents(), spaces().flatMap(s => s.tabs));
    refresh(cx);
    cx.timer.every(2000, cx => { if (window()?.visible) refresh(cx); });""")
    text = patch(text, 'const families = new Map();\n    for (const k of all) {', """const families = new Map();
    const links = workerLinks(list.filter(a => a.app === 'jcode' && /^[\\w-]+$/.test(a.address)),
      spaces().flatMap(s => s.tabs), this.workers.sessions);
    for (const terminal of all) {
      const worker = links.get(terminal.address);
      """ + row)
    text = patch(text, 'const pic = appIcon(k.program, 14, t);',
                 'const pic = k.jcodeWorker ? null : appIcon(k.program, 14, t);')
    return worker_spacing(worker_spaces(text))


def update_toast():
    tree = json.loads(layout.read_text(encoding='utf8'))
    if tree.get('toast', 'toast') not in ('toast', 'jcode-toast'):
        raise RuntimeError('The Jcode layout already uses a custom notification mod')
    folder = mods / 'jcode-toast'
    folder.mkdir(exist_ok=True)
    source = (mods / 'toast' / 'main.js').read_text(encoding='utf8')
    source = patch(source, 'const p = props() ?? {};', r'''const p = props() ?? {};
    if (p.action?.name === 'agent.focus') {
      const target = agents().find(a => a.address === p.action.args?.terminal);
      if (target?.app === 'jcode' && /^Workers · .+ · [\w-]{10}$/.test(target.tab_name)) {
        // The overlay is registered only after its first render.
        if (!this.closing) this.closing = cx.timer.after(1, () => closeOverlay(p.overlay));
        return div();
      }
    }''')
    shutil.copyfile(mods / 'toast' / 'mod.json', folder / 'mod.json')
    write(folder / 'main.js', 'import { agents } from "herdr";\n' + source)
    call('check', str(folder))
    tree['toast'] = 'jcode-toast'
    save(layout, tree)


def update_agents():
    folder = mods / 'jcode-side'
    path = folder / 'agents.js'
    previous = path.read_text(encoding='utf8')
    text = worker_tree(previous)
    shutil.copyfile(src / 'worker-tree.js', folder / 'worker-tree.js')
    write(path, text)
    try:
        print('jcode-side', call('check', str(folder)).strip()[:180])
    except Exception:
        write(path, previous)
        raise
    update_worker_titles()
    update_toast()


def customize_menu(text):
    # Retain the machine-specific list, including keyboard shortcuts. Only pin locally.
    text = patch(text, 'const installed = this.agents.filter(a => a.installed);', '''const choicesHere = space?.machine ? this.agents : [
      { key: "jcode", name: "Jcode", installed: true, tint: true,
        icon: "mods/jcode-menu/jcode-mark.svg", run: ["jcode"] },
      ...this.agents.filter(a => a.key !== "jcode")
    ];
    const installed = choicesHere.filter(a => a.installed);''')
    return patch(text, '...this.agents.filter(a => !a.installed)', '...choicesHere.filter(a => !a.installed)')


def node(tree, name):
    if tree.get('id') == name:
        return tree
    for child in tree.get('children', []):
        found = node(child, name)
        if found:
            return found


def install_data(folder):
    # Reuse Jcode's own glyphs to render legacy Windows process titles.
    source = (src.parents[1] / 'crates/jcode-core/src/id.rs').read_text(encoding='utf8')
    names = source.split('const SESSION_NAMES:', 1)[1].split('];', 1)[0]
    icons = dict(re.findall(r'\("(\w+)", "([^"]+)"\)', names))
    write(folder / 'icons.js', 'export const icons = ' + json.dumps(icons, ensure_ascii=False) + ';\n')
    shutil.copyfile(src / 'data.js', folder / 'data.js')


def update_panel():
    folder = mods / 'jcode-panel'
    if not (folder / 'mod.json').is_file():
        raise SystemExit('Install the Jcode layout first.')
    install_data(folder)
    shutil.copyfile(src / 'context.js', folder / 'context.js')
    for name in ('beads.js', 'beads-view.js', 'beads-list.js', 'beads-meta.js', 'timeline.js'):
        shutil.copyfile(src / name, folder / name)
    for icon in (src / 'timeline-icons').glob('*.svg'):
        shutil.copyfile(icon, folder / icon.name)
    for asset in (src / 'beads-icons').iterdir():
        if asset.name == 'LICENSE' or asset.suffix == '.svg':
            shutil.copyfile(asset, folder / ('beads-' + asset.name))
    shutil.copyfile(src / 'panel.js', folder / 'main.js')
    print('jcode-panel', call('check', str(folder)).strip()[:180])


def update_float():
    folder = mods / 'jcode-float'
    if not (folder / 'mod.json').is_file():
        raise SystemExit('Install the Jcode layout first.')
    for icon in (src / 'float-icons').glob('*.svg'):
        shutil.copyfile(icon, folder / icon.name)
    install_data(folder)
    shutil.copyfile(src / 'float.js', folder / 'main.js')
    print('jcode-float', call('check', str(folder)).strip()[:180])


def update_documents(*, refresh_float=True):
    # Upgrade only Jcode-owned views and keep the current layout and tab customizations.
    tabs = mods / 'jcode-tabs/main.js'
    if not layout.is_file() or not tabs.is_file():
        raise SystemExit('Install the Jcode layout first.')
    tree = json.loads(layout.read_text(encoding='utf8'))
    body = node(tree, 'panel-body')
    if not body:
        raise SystemExit('Missing panel-body in the Jcode layout.')
    entry = {'id':'documents', 'type':'block', 'content':{'mod':'jcode-documents'}}
    existing = node(tree, 'documents')
    if existing and existing.get('content', {}).get('mod') != 'jcode-documents':
        raise SystemExit('The documents ID is already in use.')
    text = document_tab(tabs.read_text(encoding='utf8'))
    folder = mods / 'jcode-documents'
    folder.mkdir(exist_ok=True)
    save(folder / 'mod.json', {'place':'none'})
    install_data(folder)
    shutil.copyfile(src / 'documents.js', folder / 'main.js')
    print('jcode-documents', call('check', str(folder)).strip()[:180])
    if refresh_float:
        update_float()
    write(tabs, text)
    print('jcode-tabs', call('check', str(tabs.parent)).strip()[:180])
    if not existing:
        body['children'].append(entry)
        save(layout, tree)
    directory = Path.home() / '.jcode/herdr-panels'
    directory.mkdir(parents=True, exist_ok=True)
    (directory / 'documents').touch()


def tree_tab(text):
    if 'panelButton("tree"' in text:
        return text
    width = re.search(r'const iconWidths = \((\d+) \+', text)
    if not width:
        raise SystemExit('Missing panel icon widths.')
    text = patch(text, width.group(), f'const iconWidths = ({int(width[1])+1} +')
    text = patch(text, '[...enabled, "timeline", "context"', '[...enabled, "tree", "timeline", "context"')
    return patch(text, '.child(panelButton("timeline",',
                 '.child(panelButton("tree", "会话树", "mods/workspace-chrome/git-branch.svg"))\n          .child(panelButton("timeline",')


def update_tree(*, refresh_float=True):
    tabs = mods / 'jcode-tabs/main.js'
    if not layout.is_file() or not tabs.is_file():
        raise SystemExit('Install the Jcode layout first.')
    tree = json.loads(layout.read_text(encoding='utf8'))
    body = node(tree, 'panel-body')
    if not body:
        raise SystemExit('Missing panel-body in the Jcode layout.')
    existing = node(tree, 'tree')
    if existing and existing.get('content', {}).get('mod') != 'jcode-tree':
        raise SystemExit('The tree ID is already in use.')
    text = tree_tab(tabs.read_text(encoding='utf8'))
    folder = mods / 'jcode-tree'
    folder.mkdir(exist_ok=True)
    save(folder / 'mod.json', {'place':'none'})
    install_data(folder)
    shutil.copyfile(src / 'tree.js', folder / 'main.js')
    for icon in (src / 'tree-icons').glob('*.svg'):
        shutil.copyfile(icon, folder / icon.name)
    print('jcode-tree', call('check', str(folder)).strip()[:180])
    if refresh_float:
        update_float()
    write(tabs, text)
    print('jcode-tabs', call('check', str(tabs.parent)).strip()[:180])
    if not existing:
        body['children'].append({'id':'tree', 'type':'block', 'content':{'mod':'jcode-tree'}})
        save(layout, tree)


def update_graphite():
    import graphite_install
    return graphite_install.refresh(src, mods, layout, node, write, save, call)


def install():
    original = json.loads(call('status'))['layout']
    if original != 'main' or layout.exists():
        raise SystemExit('Start from main with an unused jcode layout name.')
    if not shutil.which('jcode'):
        raise SystemExit('Install the jcode command first.')
    sources = [('sheet-tabs', 'jcode-tabs', 'main.js', customize_tabs),
               ('sheet-side', 'jcode-side', 'agents.js', customize_side),
               ('new-menu', 'jcode-menu', 'main.js', customize_menu)]
    names = [entry[1] for entry in sources] + ['jcode-panel', 'jcode-float']
    for name in names + ['jcode-documents', 'jcode-tree']:
        if (mods / name).exists():
            raise SystemExit('Refusing to replace an existing mod: ' + name)
    for base, _, file, customize in sources:
        customize((mods / base / file).read_text(encoding='utf8'))
    for base, name, file, customize in sources:
        action('mod.clone', name=base, **{'as': name})
        js = mods / name / file
        if name == 'jcode-side':
            shutil.copyfile(src / 'worker-tree.js', js.parent / 'worker-tree.js')
        write(js, customize(js.read_text(encoding='utf8')))
    shutil.copyfile(src.parents[1] / 'assets/brand/jcode-mark.svg', mods / 'jcode-menu/jcode-mark.svg')
    write(mods / 'jcode-tabs/workers.svg', '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill="none" stroke="black" stroke-linecap="round" stroke-width="1.5" d="M3 4h10M6 8h7M3 12h10"/></svg>')
    for name in ('jcode-panel', 'jcode-float'):
        folder = mods / name
        folder.mkdir()
        save(folder / 'mod.json', {'place': 'none'})
        if name == 'jcode-panel':
            update_panel()
        else:
            update_float()
    for name in names:
        if name in ('jcode-panel', 'jcode-float'):
            continue
        if name != 'jcode-menu':
            install_data(mods / name)
        print(name, call('check', str(mods / name)).strip()[:180])
    action('layout.clone', name='main', **{'as':'jcode'})
    try:
        tree = json.loads(layout.read_text(encoding='utf8'))
        node(tree, 'tabs')['content']['mod'] = 'jcode-tabs'
        node(tree, 'agents')['content']['mod'] = 'jcode-side'
        node(tree, 'main').setdefault('floating', []).append({
            'id':'jcode-workers', 'edge':'right', 'align':'start', 'content':{'mod':'jcode-float'}})
        body = node(tree, 'panel-body')
        for page in ('Timeline', 'Context'):
            body['children'].append({'id':page.lower(), 'type':'block',
                'content':{'mod':'jcode-panel','props':{'page':page}}})
        save(layout, tree)
        update_toast()
        directory = Path.home() / '.jcode/herdr-panels'
        directory.mkdir(parents=True, exist_ok=True)
        update_documents(refresh_float=False)
        update_tree(refresh_float=False)
        update_graphite()
        (directory / 'enabled').touch()
    except (Exception, SystemExit):
        action('layout.switch', name=original)
        raise


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--update-tree', action='store_true', help='Install or refresh the native session tree and its routing')
    parser.add_argument('--update-documents', action='store_true', help='Install or refresh the native Documents tab in an existing Jcode layout')
    parser.add_argument('--update-panel', action='store_true', help='Refresh only the existing Timeline and Context views')
    parser.add_argument('--update-float', action='store_true', help='Refresh only the existing session cards')
    parser.add_argument('--update-agents', action='store_true', help='Group visible workers in the Agents list')
    graphite = parser.add_mutually_exclusive_group()
    graphite.add_argument('--update-graphite', action='store_true', help='Refresh the Graphite sidebar, tab bar and terminal frame')
    graphite.add_argument('--restore-graphite', type=Path, metavar='BACKUP', help='Restore a Graphite backup directory')
    args = parser.parse_args()
    if args.restore_graphite:
        import graphite_install
        graphite_install.restore(args.restore_graphite)
    elif args.update_graphite:
        update_graphite()
    elif args.update_tree:
        update_tree()
    elif args.update_agents:
        update_agents()
    elif args.update_documents:
        update_documents()
    elif args.update_float:
        update_float()
    elif args.update_panel:
        update_panel()
    else:
        install()
