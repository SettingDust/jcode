export const closed = item => item.status === 'closed';
export const categories = ['需要处理','进行中','待开始','等待依赖','受阻','已推迟'];
const dates = ['今天','昨天','近 7 天的其他任务','更早','时间未知'];
const timestamp = item => Date.parse(item.closed_at || item.updated_at) || 0;
const day = d => Date.UTC(d.getFullYear(),d.getMonth(),d.getDate());
const pad = n => String(n).padStart(2,'0');

export function when(item,now=new Date()) {
  const ms=timestamp(item);
  if(!ms) return {group:'时间未知',text:''};
  const date=new Date(ms), age=(day(now)-day(date))/86400000;
  const time=`${pad(date.getHours())}:${pad(date.getMinutes())}`;
  const group=dates[age<=0?0:age===1?1:age<7?2:3];
  const text=age<=1?time:`${date.getFullYear()===now.getFullYear()?'':date.getFullYear()+'/'}${date.getMonth()+1}/${date.getDate()}`;
  return {group,text,full:`${date.getFullYear()}/${date.getMonth()+1}/${date.getDate()} ${time}`};
}

function parentId(item) {
  const edge=item.dependencies?.find(d=>d.type==='parent-child' && (!d.issue_id || d.issue_id===item.id));
  return item.parent?.id || item.parent || edge?.depends_on_id || edge?.id;
}
function category(item,meta,byId) {
  if(meta.needsUser) return '需要处理';
  if(item.status==='deferred') return '已推迟';
  if(item.blocked_by?.length || item.dependencies?.some(d=>d.type==='blocks' &&
    (d.status || byId.get(d.depends_on_id || d.id)?.status || 'closed')!=='closed')) return '等待依赖';
  return ({blocked:'受阻',in_progress:'进行中'})[item.status] || '待开始';
}

// Keep malformed links and reopened children reachable even when the parent is closed.
export function taskTree(items,metadata) {
  const byId=new Map(items.map(i=>[i.id,i])), children=new Map(), parent=new Map();
  for(const item of items) {
    const id=parentId(item);
    if(!byId.has(id)) continue;
    let cursor=id;
    while(cursor && cursor!==item.id) cursor=parent.get(cursor);
    if(cursor===item.id) continue;
    parent.set(item.id,id);
    if(!children.has(id)) children.set(id,[]);
    children.get(id).push(item);
  }
  const roots=items.filter(i=>!parent.has(i.id) || (!closed(i) && closed(byId.get(parent.get(i.id)))));
  const groups=new Map();
  for(const item of items) groups.set(item.id,category(item,metadata.get(item.id),byId));
  for(const item of items) if(!closed(item) && groups.get(item.id)==='需要处理') {
    let id=parent.get(item.id);
    while(id && !closed(byId.get(id))) {groups.set(id,'需要处理');id=parent.get(id);}
  }
  return {byId,children,parent,roots,groups};
}

export function sectioned(tree,done,q,priorityOnly,metadata,now=new Date()) {
  const groups=new Map((done?dates:categories).map(name=>[name,[]]));
  // Search returns the matching tasks directly, including folded and completed children.
  const source=q || priorityOnly ? [...tree.byId.values()] : tree.roots;
  for(const i of source) {
    if(closed(i)!==done || (priorityOnly && !(i.priority!=null && i.priority<=1))) continue;
    if(q && ![i.id,i.title,i.description,i.labels,i.close_reason,i.notes,i.assignee,metadata.get(i.id).name].join(' ').toLowerCase().includes(q)) continue;
    groups.get(done?when(i,now).group:tree.groups.get(i.id)).push(i);
  }
  for(const rows of groups.values()) rows.sort(done?(a,b)=>timestamp(b)-timestamp(a):
    (a,b)=>(a.priority??2)-(b.priority??2) || timestamp(b)-timestamp(a));
  return [...groups].filter(([,rows])=>rows.length);
}
