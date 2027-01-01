// Herdr owns the tab order. Only explicit parent links establish ownership;
// a matching path or title is never evidence that a terminal belongs to an agent.
const rank = {blocked: 4, working: 3, done: 2, idle: 1};
export function priority(a, b) {
  return Number(!!b.pinned) - Number(!!a.pinned) || (rank[b.status] || 0) - (rank[a.status] || 0) || b.seq - a.seq;
}

// Keep worker tabs reachable even while their parent snapshot is loading.
export function mainAgents(list, tabs, parents, nativeParents) {
  return list.filter(a => {
    const name=tabs.get(a.tab)?.name || '';
    return !/^Workers · .+ · [\w-]{10}$/.test(name) &&
      !(parents[a.tab] && parents[a.tab] !== a.address) && !nativeParents.has(a.address);
  });
}

export function navigation(space, list, panes, parents, previous) {
  const tabs = space?.tabs ?? [];
  const active = tabs.find(t => t.active);
  const here = list.filter(a => a.space === space?.id);
  const owner = here.find(a => a.address === parents[active?.id]);
  const current = here.filter(a => a.tab === active?.id);
  const selected = owner ?? current.find(a => a.focused) ?? current[0]
    ?? here.find(a => a.address === previous);
  // Parent links affect focus only. The space owns the tab list.
  const pane = panes.find(p => p.pane === selected?.pane) ?? panes.find(p => p.focused);
  return {selected, active, visible:tabs, path:pane?.cwd || space?.folder || '~'};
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

// OKLCH -> linear sRGB -> display sRGB. Clamp out-of-gamut channels.
function oklchHex(lightness, chroma, angle) {
  const a=chroma*Math.cos(angle), b=chroma*Math.sin(angle);
  const l=(lightness+0.39633778*a+0.21580376*b)**3;
  const m=(lightness-0.10556135*a-0.06385417*b)**3;
  const s=(lightness-0.08948418*a-1.29148555*b)**3;
  return '#'+[
    4.07674166*l-3.30771159*m+0.23096993*s,
    -1.26843800*l+2.60975740*m-0.34131940*s,
    -0.00419609*l-0.70341861*m+1.70761470*s,
  ].map(channel=>{
    const x=Math.max(0,Math.min(1,channel));
    const encoded=x<=0.0031308 ? 12.92*x : 1.055*x**(1/2.4)-0.055;
    return Math.round(encoded*255).toString(16).padStart(2,'0');
  }).join('');
}

export function projectTint(path, base, selected=false, stripe=false) {
  let hash=2166136261;
  for (const cp of pathKey(path)) hash=Math.imul(hash ^ cp.codePointAt(0),16777619);
  // Avalanche the path hash before splitting into hue, chroma and lightness.
  hash=Math.imul(hash ^ (hash>>>16),0x85ebca6b);
  hash=Math.imul(hash ^ (hash>>>13),0xc2b2ae35);
  hash^=hash>>>16;
  const angle=(hash>>>16)*Math.PI/32768;
  const saturation=(hash&255)/255;
  const variation=((hash>>>8)&255)/255-0.5;
  const rgb=parseInt(base.slice(1,7),16);
  const tone=(0.2126*(rgb>>>16)+0.7152*((rgb>>>8)&255)+0.0722*(rgb&255))/255;
  // The stripe uses the foreground as reference, backgrounds use canvas or raised.
  if(stripe) return oklchHex((tone>0.5 ? 0.76 : 0.51)+variation*0.06,0.12+saturation*0.04,angle);
  const light=tone>0.5;
  const surface=light ? Math.max(0.92,0.96+(tone-0.94)*0.35) : Math.min(0.24,0.18+(tone-0.07)*0.4);
  const offset=(selected ? 0.105 : 0.055)+variation*0.055;
  const chroma=(selected ? 0.045 : 0.018)+saturation*0.019;
  return oklchHex(surface+(light ? -offset : offset),chroma,angle);
}

export function projectLabel(path, fallback) {
  const parts=(path || '').split(/[\\/]/).filter(Boolean);
  return parts.at(-1) || fallback || '~';
}
