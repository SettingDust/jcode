"""Adapt the installed jcode-tabs row to the wide Graphite sidebar."""

_HEADER = '''    const graphiteHeader = () => {
      const tab = shown[active];
      const lead = onSheet.find(p => p.program?.agent) ?? onSheet[0];
      const focus = onSheet.find(p => p.focused) ?? lead;
      const parent = tab && workerTitle(tab, allPanes);
      const title = parent ? `${parent} · Workers` : tab ? label(tab, lead) : space?.name ?? '';
      const cwd = focus?.cwd || space?.folder;
      const branch = focus?.branch || space?.branch;
      const available = room - (panelIcons ? iconWidths : 0);
      return h_flex().id('graphite-header').flex_1().min_w(0).h_full().items_center().gap(5)
        .when(available >= 140, el => el
          .child(button('graphite-prev', div().text_size(16).child('←'), '上一标签', () => run('tab.prev')))
          .child(button('graphite-next', div().text_size(16).child('→'), '下一标签', () => run('tab.next'))))
        .child(div().min_w(0).truncate().text_size(15).font_medium().text_color(t.foreground)
          .tooltip(title).child(title))
        .when(Boolean(cwd) && available >= 340, el => el.child(div().ml(10).min_w(0).truncate()
          .text_size(12).text_color(t.dim).tooltip(cwd).child(cwd)))
        .when(Boolean(branch) && available >= 430, el => el
          .child(svg('mods/workspace-chrome/git-branch.svg').ml(10).size(14).text_color(t.accent))
          .child(div().min_w(0).truncate().text_size(12).text_color(t.muted).tooltip(branch).child(branch)));
    };
'''


def transform(text: str) -> str:
    """Keep the original tab strip and shared controls intact for installed variants."""
    if "const graphiteHeader = () =>" in text:
        return text
    newline = '\r\n' if '\r\n' in text else '\n'
    text = text.replace('\r\n', '\n')

    def replace_once(anchor, replacement):
        nonlocal text
        if text.count(anchor) != 1:
            raise ValueError(f'Unexpected jcode-tabs template near {anchor!r}')
        text = text.replace(anchor, replacement)

    sync = '    this.syncSidebar(sidebar);'
    replace_once(sync, sync + '''
    const graphiteWide = Boolean(sidebar && !sidebar.hidden && sidebar.size?.px >= 300);''')
    replace_once('    this.shown = shown;', '    this.shown = graphiteWide ? [] : shown;')
    replace_once('    if (!shown.length) {', '    if (graphiteWide || !shown.length) {')
    row = '    return h_flex().id("sheet-tab-row")'
    replace_once(row, _HEADER + row)
    strip = '      .when(Boolean(sidebar?.hidden),'
    replace_once(strip, '''      .when(graphiteWide, el => el.child(graphiteHeader())
        .child(button('graphite-sidebar', svg('mods/workspace-chrome/sidebar.svg').size(15), '折叠侧栏', toggleSidebar)))
      .when(!graphiteWide, row => row
''' + strip)
    spacer = '      .child(div().flex_1())\n'
    replace_once(spacer, '      .child(div().flex_1()))\n')
    controls = '      .child(h_flex().h(TAB_HEIGHT).self_end().flex_none().items_center()\n        .when(panelIcons'
    replace_once(controls, controls.replace('.self_end()', '.when(!graphiteWide, el => el.self_end()).when(graphiteWide, el => el.h_full())'))
    return text.replace('\n', newline)
