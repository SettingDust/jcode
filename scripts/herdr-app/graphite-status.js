import {div, svg} from 'gpui-kit';
import {h_flex} from 'gpui-base';

// Shared by the Agents list and the focused terminal title.
export function graphiteStatusGlyph(t,status) {
  if(status==='blocked') return h_flex().h(18).px(4).flex_none().items_center().justify_center().rounded(5)
    .bg(t.blocked+'26').text_color(t.blocked).text_size(10.5).font_semibold().child('!');
  const slot=h_flex().w(14).flex_none().items_center().justify_center();
  if(status==='working') return slot.child(svg('mods/workspace-chrome/spinner.svg').size(12).flex_none().text_color(t.working).spin(900));
  const dot=div().size(7).rounded_full();
  if(status==='idle') return slot.child(dot.border(1.5).border_color(t.idle ?? t.dim));
  return status==='done' ? slot.child(dot.bg(t.done)) : slot;
}
