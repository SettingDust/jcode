// Inserted into jcode-tabs. Use its existing panel store and menu commands.
function graphiteRail(t, root, space, cx) {
  const panel = findNode(root, 'panel'), body = findNode(root, 'panel-body');
  const active = shownPanel(panel, body);
  const tools = [
    ['timeline','任务','workspace-chrome/circle-check'],
    ['files','文件','files/file'],
    ['changes','Git 变更','changes/changes'],
    ['tree','会话树','workspace-chrome/git-branch'],
    ['documents','文档','workspace-chrome/file-text'],
    ['context','上下文','workspace-chrome/layers'],
  ];
  const rail = v_flex().id('graphite-tools').size_full().items_center().bg(t.canvas)
    .pt(8).gap(8).overflow_y_scrollbar().mode('hover');
  const add = (id, label, icon, on, click) => rail.child(h_flex().id(id).size(36).rounded(6).flex_none()
    .items_center().justify_center().cursor_pointer().tooltip(label).accessibility_label(label)
    .text_color(on ? t.accent : t.muted).when(on, el => el.bg(t.selected))
    .hover(s => s.bg(t.hover).text_color(t.foreground)).on_click(click)
    .child(svg('mods/'+icon+'.svg').size(18)));
  for (const [id, name, icon] of tools) {
    if (body?.children?.some(child => child.id === id))
      add('panel-'+id, name, icon, active === id, (_, ctx) => this.choosePanel(space, active === id ? null : id, ctx));
  }
  if (current()) {
    const on = shared('jcode.workers') !== false;
    rail.child(div().w(22).h(1).flex_none().bg(t.border));
    add('jcode-workers', on ? '隐藏会话卡片' : '显示会话卡片', 'jcode-tabs/workers', on, () => setShared('jcode.workers', !on));
  }
  return rail;
}

function graphiteTitle(t, tab, all, space, button, available) {
  const here = all.filter(p => p.tab === tab?.id);
  const p = here.find(p => p.focused) ?? here.find(p => p.zoomed) ?? here[0];
  const owner = tab && workerTitle(tab, all);
  const title = p?.name || (owner ? owner+' · Workers' : tab ? label(tab, p) : space?.name) || '终端';
  // A Worker owns its directory even when the title names its parent.
  const project = p?.app === 'jcode' && p.terminal ? shared('jcode.projectPaths')?.[p.terminal] : null;
  const path = value => typeof value === 'string' && value.trim() ? value.replaceAll('\\', '/') : '';
  const shell = path(p?.cwd), folder = path(space?.folder);
  const cwd = path(project) || shell || folder;
  const key = dir => (/^[a-z]:\//i.test(dir) ? dir.toLowerCase() : dir).replace(/([^/])\/+$/, '$1');
  const git = project && !space?.machine && shared('jcode.projectBranch');
  const branch = cwd && ((key(cwd) === key(shell) && p?.branch) ||
    (git?.path === project && git?.branch) || (key(cwd) === key(folder) && space?.branch));
  const state = p?.status;
  const status = {working:'运行中',blocked:'待确认',done:'已完成',idle:'空闲'}[state];
  const heading = h_flex().min_w(0).items_center().gap(7);
  if (status) {
    heading.child(h_flex().id('graphite-status-'+state).w(14).h(18).flex_none().items_center().justify_center()
      .accessibility_label(status).tooltip(status).child(graphiteStatusGlyph(t,state)));
  }
  heading.child(div().min_w(0).truncate().text_size(16).font_semibold().text_color(t.foreground).tooltip(title).child(title));
  const dots = h_flex().gap(3).items_center();
  for (let i=0; i<3; i++) dots.child(div().size(3).rounded(2).bg(t.muted));
  const menu = () => openOverlay({mod:'menu',kind:'popup',at:'pointer',width:260,height:246,
    props:{tab:'pane',target:{pane:p.pane,terminal:p.terminal}}});
  const info = h_flex().h(19).min_w(0).gap(6).items_center().text_size(12).text_color(t.muted);
  if (cwd) info.child(svg('mods/workspace-chrome/folder.svg').size(14).flex_none())
    .child(div().min_w(0).truncate().text_ellipsis_middle().tooltip(cwd).child(cwd));
  if (branch && (!cwd || available >= 405)) info.child(h_flex().ml(10).gap(6).items_center().flex_none()
    .child(svg('mods/workspace-chrome/git-branch.svg').size(13))
    .child(div().max_w(135).truncate().tooltip(branch).child(branch)));
  return h_flex().id('graphite-header').flex_1().min_w(0).h_full().items_center().gap(6)
    .child(v_flex().flex_1().min_w(0).justify_center().gap(2)
      .child(heading)
      .when(Boolean(cwd || branch), el => el.child(info)))
    .when(Boolean(p) && available >= 200, el => el
      .child(button('graphite-split',svg('mods/pane/split-right.svg').size(16),'向右分屏', () => run('pane.split',{pane:p.pane,direction:'right'})))
      .child(button('graphite-zoom',svg('mods/pane/'+(p.zoomed?'unzoom':'zoom')+'.svg').size(16),p.zoomed?'还原窗格':'最大化窗格', () => run('pane.zoom',{pane:p.pane}))))
    .when(Boolean(p), el => el.child(button('graphite-more',dots,'更多窗格操作',menu)));
}
