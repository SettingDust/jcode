// Herdr owns the tab order. Only explicit parent links establish ownership;
// a matching path or title is never evidence that a terminal belongs to an agent.
const rank = {blocked: 4, working: 3, done: 2, idle: 1};
export function priority(a, b) {
  return Number(!!b.pinned) - Number(!!a.pinned) || (rank[b.status] || 0) - (rank[a.status] || 0) || b.seq - a.seq;
}

export function navigation(space, list, panes, parents, previous, showAll) {
  const tabs = space?.tabs ?? [];
  const active = tabs.find(t => t.active);
  const here = list.filter(a => a.space === space?.id);
  const owners = new Map(here.map(a => [a.address, a]));
  const members = new Map();
  for (const a of here) {
    if (!members.has(a.tab)) members.set(a.tab, new Set());
    members.get(a.tab).add(a.address);
  }
  for (const tab of tabs) {
    const parent = parents[tab.id];
    if (owners.has(parent) && owners.get(parent).tab !== tab.id) {
      if (!members.has(tab.id)) members.set(tab.id, new Set());
      members.get(tab.id).add(parent);
    }
  }
  const focused = here.find(a => a.focused);
  const group = members.get(active?.id);
  const last = owners.get(previous);
  const selected = (group?.has(previous) && parents[active.id] === previous ? last : focused)
    ?? (last && (!group || group.has(previous)) ? last : owners.get(group?.values().next().value));
  const visible = tabs.filter(t => showAll || !selected || t.active || !members.has(t.id) || members.get(t.id).has(selected.address));
  const pane = panes.find(p => p.pane === selected?.pane) ?? panes.find(p => p.focused);
  return {selected, active, visible, path:pane?.cwd || space?.folder || '~'};
}

export function matches(rows, query) {
  const needle = query.trim().toLowerCase();
  return needle ? rows.filter(row => row.title.toLowerCase().includes(needle)) : rows;
}

// Native tab.move uses the position in the whole space, not in filtered rows.
export function moveTarget(tabs, from, to) {
  const index = tabs.findIndex(t => t.id === to);
  if (index < 0 || from === to || !tabs.some(t => t.id === from)) return null;
  return {id:from, index:index + 1};
}

export function pathKey(path) {
  const normalized = (path || '').replace(/\\/g,'/').replace(/\/+$/, '') || '/';
  return /^(?:[a-z]:|\/\/)/i.test(normalized) ? normalized.toLowerCase() : normalized;
}

// Derive a stable hue from the whole path, independent of list order or theme.
export function projectTint(path, base, selected=false, stripe=false) {
  let hash=2166136261;
  for (const cp of pathKey(path)) hash=Math.imul(hash ^ cp.codePointAt(0),16777619);
  const hue=((hash ^ (hash >>> 16)) >>> 0) % 360;
  const mix=stripe ? .78 : selected ? .20 : .10;
  const color=[0,8,4].map((shift,i)=>{
    const k=(shift+hue/30)%12;
    const pigment=136-72*Math.max(-1,Math.min(k-3,9-k,1));
    const channel=parseInt(base.slice(1+i*2,3+i*2),16);
    return Math.round(channel*(1-mix)+pigment*mix).toString(16).padStart(2,'0');
  });
  return '#'+color.join('');
}

export function projectLabel(path, fallback) {
  const parts=(path || '').split(/[\\/]/).filter(Boolean);
  return parts.at(-1) || fallback || '~';
}
