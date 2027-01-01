"""Adapt the installed jcode-tabs row to the wide Graphite sidebar."""

from pathlib import Path


_HEADER = """    const graphiteHeader = () => {
      const width = Math.max(0, rowWidth - left - right - captionWidth);
      const panelWidth = !panel || panel.hidden ? 0 : panel.size?.px ?? 368;
      const toolsWidth = Math.min(Math.max(0, width - 280), Math.max(110, panelWidth + 50 - captionWidth));
      const toggle = (_, ctx) => this.choosePanel(space, shownPanel(panel, body) ? null : body?.active || 'timeline', ctx);
      return h_flex().flex_1().min_w(0).h_full().items_center()
        .child(graphiteTitle(t, shown[active], allPanes, space, button, width - toolsWidth))
        .when(toolsWidth > 0, el => el.child(h_flex().w(toolsWidth).flex_none().items_center().pl(8)
          .child(button('graphite-panel-toggle', svg('mods/workspace-chrome/panel-right.svg').size(16),
            panel?.hidden ? '展开工具面板' : '收起工具面板', toggle))
          .when(toolsWidth >= 100, box => box.child(div().text_color(t.muted).text_size(13).child('工具面板')))));
    };
"""


def transform(text: str) -> str:
    """Keep the original tab strip and shared controls intact for installed variants."""
    newline = '\r\n' if '\r\n' in text else '\n'
    text = text.replace('\r\n', '\n')

    def replace_once(anchor, replacement):
        nonlocal text
        if text.count(anchor) != 1:
            raise ValueError(f'Unexpected jcode-tabs template near {anchor!r}')
        text = text.replace(anchor, replacement)

    start_bar = '// Graphite bar start'
    end_bar = '// Graphite bar end'
    bar = Path(__file__).with_name('graphite-bar.js').read_text(encoding='utf8')
    # jcode-tabs is a separate Mod. Inline the same renderer using its existing GPUI imports.
    status = Path(__file__).with_name('graphite-status.js').read_text(encoding='utf8')
    renderer = '\n'.join(line for line in status.splitlines() if not line.startswith('import '))
    block = start_bar + '\n' + renderer.replace('export function ', 'function ') + '\n' + bar + end_bar
    if start_bar in text:
        first = text.index(start_bar)
        text = text[:first] + block + text[text.index(end_bar, first) + len(end_bar):]
    else:
        marker = 'export default class Tabs extends View {'
        replace_once(marker, block + '\n' + marker)
        marker = '    if (this.menu) return this.renderMenu(t);'
        replace_once(marker, marker + "\n    if (props()?.graphiteTools) return graphiteRail.call(this, t, layout(), spaces().find(s => s.active), cx);")
        replace_once('    const panelIcons = room >= 110 + iconWidths;',
                     '    const panelIcons = !findNode(root, "graphite-tools") && room >= 110 + iconWidths;')
        replace_once('    const showWorkers = Boolean(current());',
                     '    const showWorkers = !findNode(root, "graphite-tools") && Boolean(current());')

    row = '    return h_flex().id("sheet-tab-row")'
    start = '    const graphiteHeader = () => {'
    if start in text:
        # Upgrade an existing Graphite install without nesting the tab-strip wrapper.
        first = text.index(start)
        text = text[:first] + text[text.index(row, first):]
    if 'const TAB_HEIGHT = 35;' in text:
        replace_once('const TAB_HEIGHT = 35;', 'const TAB_HEIGHT = 32;')
    if 'const graphiteWide =' not in text:
        sync = '    this.syncSidebar(sidebar);'
        replace_once(sync, sync + '''
    const graphiteWide = Boolean(sidebar && !sidebar.hidden && sidebar.size?.px >= 300);''')
        replace_once('    this.shown = shown;', '    this.shown = graphiteWide ? [] : shown;')
        replace_once('    if (!shown.length) {', '    if (graphiteWide || !shown.length) {')
        strip = '      .when(Boolean(sidebar?.hidden),'
        replace_once(strip, "      .when(graphiteWide, el => el.child(graphiteHeader()))\n      .when(!graphiteWide, row => row\n" + strip)
        spacer = '      .child(div().flex_1())\n'
        replace_once(spacer, '      .child(div().flex_1()))\n')
        controls = '      .child(h_flex().h(TAB_HEIGHT).self_end().flex_none().items_center()\n        .when(panelIcons'
        replace_once(controls, controls.replace('.self_end()', '.self_center()'))
    first = text.index(row)
    end = text.index('.relative()', first)
    text = text[:first] + _HEADER + row + '.bg(t.canvas).py(8)' + text[end:]
    start = text.index('      .when(graphiteWide, el => el.child(graphiteHeader())')
    end = text.index('      .when(!graphiteWide, row => row', start)
    text = text[:start] + '      .when(graphiteWide, el => el.child(graphiteHeader()))\n' + text[end:]
    text = text.replace('.when(!graphiteWide, el => el.self_end()).when(graphiteWide, el => el.h_full())', '.self_center()')
    return text.replace('\n', newline)
