import { div, PathBuilder, Background } from 'gpui-kit';
import { h_flex, v_flex } from 'gpui-base';
import { exec, home } from 'herdr';

const palette = {
  results: ['工具结果', '#EBB975'], chat: ['对话', '#83B0FF'], summary: ['历史摘要', '#C3A6FF'],
  tools: ['工具定义', '#60CCDB'], files: ['文件', '#6DD1A9'], system: ['系统提示词', '#EA9EAB'],
  other: ['其他', '#A4A8B5'],
};
const labels = {Other:'其他', User:'用户', Assistant:'助手', 'Tool definitions':'工具定义', 'Tool calls':'工具调用',
  'Tool results':'工具结果', 'System prompt':'系统提示词', Session:'会话', Overlays:'附加提示',
  'Preferred tools':'工具偏好', Skills:'技能', Memory:'记忆'};
const pct = (v, digits=1) => `${(100 * v).toFixed(digits)}%`;
const amount = n => n >= 1000 ? `${+(n / 1000).toFixed(1)}K` : String(n);
const sum = rows => rows.reduce((n, r) => n + r.tokens, 0);
const text = (s, color, size=12) => div().text_size(size).text_color(color).child(s);
const pair = (a,b) => h_flex().items_center().gap(5).child(a.min_w(0).flex_1().truncate()).child(b.flex_none());
const rule = t => div().w_full().h(1).flex_none().bg(t.border);
const button = (el, id, fn) => el.id(`ctx-${id}`).cursor_pointer().on_mouse_down('left', (_,cx) => cx.stop_propagation())
  .on_click((_,cx) => { fn(cx); cx.notify(); });
const key = item => item.ref || item.label;
const barRadius = 2;
const whole = PathBuilder.fill().move_to(0,0).line_to('100%',0).line_to('100%','100%').line_to(0,'100%').close().build();
const paint = (path, color) => globalThis.window.paint_path(path,color).absolute().top(0).left(0).size_full();

// Keep strip widths and the fan's endpoints in the same fractional coordinates when resized.
function fan(start, end, color, height, left=0, right=1) {
  const x = i => pct(start + (end-start)*i, 4);
  const y = i => pct(left + (right-left)*i, 4);
  const shape = PathBuilder.fill().move_to(x(0),0).line_to(x(1),0)
    .cubic_bezier_to(y(1),'100%',x(1),'48%',y(1),'52%').line_to(y(0),'100%')
    .cubic_bezier_to(x(0),0,y(0),'52%',x(0),'48%').close().build();
  const lines = PathBuilder.stroke(0.8);
  for (let j=0; j<=16; j++) {
    const a=x(j/16), b=y(j/16);
    lines.move_to(a,0).cubic_bezier_to(b,'100%',a,'48%',b,'52%');
  }
  return div().relative().w_full().h(height).flex_none().overflow_hidden()
    .child(paint(shape, `${color}20`)).child(paint(lines.build(),`${color}72`));
}

function capacity(t, data) {
  const cache=data.context?.cache;
  const ratio=data.limit>0 && data.used!=null?data.used/data.limit:null;
  const box=v_flex().flex_none().pt(6)
    .child(pair(text('窗口占用',t.muted),text('缓存命中率',t.muted)).h(19))
    .child(pair(text(ratio==null?'—':pct(ratio),t.foreground,30).font_semibold(),
      text(cache==null?'—':pct(cache,2),green,20).font_semibold()).h(40));
  if(ratio==null)return box.child(text('等待模型上报窗口用量',t.muted).h(59));
  // 68 marks at 272K. Scale the unit for larger windows to keep gaps legible.
  const unit=Math.max(1,Math.ceil(data.limit/80000))*1000;
  const count=Math.ceil(data.limit/unit);
  const ruler=h_flex().h(13).mt(5).flex_none().id('ctx-ruler')
    .tooltip(`${data.used} / ${data.limit} token · 每格约 ${amount(unit)}`);
  for(let i=0;i<count;i++)ruler.child(div().flex_1().h_full().mr(1.3).rounded(0.8)
    .bg(i<Math.round(ratio*count)?'#E2E6EF':'#383C45'));
  return box.child(ruler).child(pair(text(`${amount(data.used)} / ${amount(data.limit)}`,t.foreground),
    text(`剩余 ${amount(Math.max(0,data.limit-data.used))}`,t.muted)).h(34)).child(div().h(10));
}

function portions(items, floor=0) {
  const total=sum(items);
  // Keep relative widths unless a small card needs room for its label.
  let free=1, weight=total;
  for (const item of [...items].sort((a,b)=>a.tokens-b.tokens)) {
    if (item.tokens*free/weight >= floor) break;
    free-=floor;
    weight-=item.tokens;
  }
  let end=0;
  return items.map(item=>{
    const start=end;
    end+=Math.max(floor,free*item.tokens/weight);
    return {...item,start,end,width:end-start};
  });
}

function compare(t, source, selected, sources) {
  const color=palette[source.id][1];
  const value=sum(selected), compareChat=source.id!=='chat';
  const other=sources.find(s=>s.id===(compareChat?'chat':'results'));
  const box=v_flex().pt(12).gap(11).flex_none();
  const max=Math.max(value,other?.tokens || 0);
  const bar=(title,n,c)=>h_flex().items_center().gap(5).h(18).child(text(title,t.muted,11.5).w(61).truncate())
    .child(div().flex_1().child(div().h(7).rounded(2).w(pct(n/max,4)).bg(c)))
    .child(text(amount(n),t.foreground,12).w(39).text_right());
  box.child(bar(source.id==='results'?'所选工具':'所选项',value,color));
  if(other)box.child(bar(compareChat?'全部对话':'工具结果',other.tokens,palette[other.id][1]));
  return box.pb(27);
}

function summary(t, item, ctx, state) {
  const color=palette.summary[1];
  const box=v_flex().flex_none().gap(9).pt(12);
  const link=(label,id,fn)=>button(text(label,color).hover(e=>e.text_color(t.foreground)),id,fn);
  function read(cx,offset=0) {
    const page={loading:true,ref:item.ref};
    state.page=page;
    cx.spawn(async cx=>{
      try {
        const args=['session','excerpt',ctx.session,...item.ref.split(':'),'--offset',String(offset)];
        const result=await exec(`${home()}/.local/bin/jcode.exe`,args,{timeout:15000});
        if (result.code!==0) throw Error();
        const data=JSON.parse(result.stdout);
        page.text=data.text || '此范围内没有可显示的对话正文。';
        page.next=data.next;
      } catch { page.text='无法读取本地原文，请确认会话仍在本机。'; }
      page.loading=false;
      cx.notify();
    });
  }
  const page=state.page?.ref===item.ref ? state.page : null;
  const ref=/^\d+:\d+$/.test(item.ref) && /^session_[\w-]+$/.test(ctx.session);
  const title=h_flex().items_center().gap(8).h(22)
    .child(div().h(16).w(3).rounded(1).bg(color))
    .child(text(itemName(item),t.foreground,14).font_semibold().flex_1().min_w(0).truncate());
  const range=`消息 ${item.label}`;
  title.child(ref?link(page?'返回摘要':range,'read',cx=>{if(page)state.page=null;else read(cx);})
    .tooltip(page?'返回摘要':'查看原文'):text(range,t.muted,11));
  box.child(title);
  if(page) {
    box.child(text(page.loading?'正在读取…':page.text,t.foreground));
    if(page.next)box.child(link('下一页 →','next-text',cx=>read(cx,page.next)));
    return box;
  }
  const body=item.body || '没有可显示的摘要正文';
  const preview=Array.from(body);
  box.child(text(!state.full && preview.length>74 ? preview.slice(0,74).join('')+'…' : body,t.foreground));
  if(preview.length>74)box.child(link(state.full?'收起':'展开摘要','full',()=>{state.full=!state.full;}));
  if(item.originalTokens>0){
    const ratio=item.tokens/item.originalTokens;
    box.child(pair(text(`原文 ${amount(item.originalTokens)}  →  摘要 ${amount(item.tokens)}`,t.muted),
      text(ratio<=1 ? `节省 ${pct(1-ratio)}` : `增加 ${pct(ratio-1)}`,color)).mt(10))
      .child(div().h(3).bg(t.border).child(div().h_full().w(pct(Math.min(1,ratio))).bg(color)));
  }
  return box;
}

function itemName(item) {
  if (!item.body) return labels[item.label] || item.label;
  if (item.title && !/^n\d+ · P\d+$/.test(item.title) && item.title!=='Summary') return item.title;
  const line=item.body.replace(/^[\s#*\-]+/,'').split(/[。；\n]/)[0];
  return line || item.title || item.label;
}

// Split near half the weight on the longer axis. Shared edges stay aligned on resize.
function tiles(items, x=0, y=0, w=1, h=1) {
  if (items.length===1) return [{item:items[0],x,y,w,h}];
  const total=sum(items);
  let cut=1, left=items[0].tokens;
  while (cut<items.length-1 && left+items[cut].tokens/2<total/2) left+=items[cut++].tokens;
  const part=left/total, a=items.slice(0,cut), b=items.slice(cut);
  return w*260>h*296
    ? tiles(a,x,y,w*part,h).concat(tiles(b,x+w*part,y,w*(1-part),h))
    : tiles(a,x,y,w,h*part).concat(tiles(b,x,y+h*part,w,h*(1-part)));
}

// For the six-item design use rows of two. Use balanced splits for dense histories.
function layout(items) {
  if(items.length>6 || items.length<3 || items.at(-1).tokens*20<sum(items))return tiles(items);
  const rows=[];
  for(let i=0;i<items.length;i+=2) {
    const group=items.slice(i,i+2);
    rows.push({group,tokens:sum(group)});
  }
  return portions(rows).flatMap(row=>portions(row.group).map((item,i)=>({
    item:row.group[i],x:item.start,y:row.start,w:item.width,h:row.width
  })));
}

function tile(t,rect,color,on,history,height) {
  const {item,x,y,w,h}=rect, width=w*260, size=h*height;
  const title=itemName(item), value=amount(item.tokens);
  const note=history?item.label:item.count?`${item.count} 次`:'';
  const big=size>=96 && width>82;
  const ink=history?'#21182F':'#271C11';
  const fg=on?ink:t.foreground, number=on?ink:'#D5DAE3';
  const cell=v_flex().size_full().relative().overflow_hidden().rounded(5)
    .bg(on?color:`${color}${big?'48':size>=60?'38':'22'}`).hover(e=>e.border_1().border_color(color));
  if(on && history && big)cell.child(div().absolute().right(3).bottom(3).w('30%').h('24%')
    .child(paint(whole,Background.pattern_slash('#FFFFFF26',1,6))));
  if(width>=56 && size>=58){
    cell.px(width<80?5:9).py(size<68?4:7)
      .child(pair(text(title,fg,12).font_semibold(),on?text('✓',ink):div()))
      .child(text(value,number,big?(history?24:26):16).font_semibold().truncate());
    if(history && big)cell.child(div().flex_1()).child(text(note,on?'#443558':t.muted,11).truncate());
  }else if(width>=88 && size>=28){
    cell.justify_center().px(8).child(pair(text(title,fg,12).font_medium(),text(value,number).font_semibold()));
  }else if(size>=19 && width>=value.length*6+6){
    cell.items_center().justify_center().child(text(value,number,10));
  }
  return div().absolute().left(pct(x,5)).top(pct(y,5)).w(pct(w,5)).h(pct(h,5))
    .p(width<32||size<32?1:2).child(cell)
    .tooltip(`${title.slice(0,80)} · ${item.tokens} token${note?' · '+note:''}`);
}

function detail(t,ctx,state,source,sources,total) {
  const [label,color]=palette[source.id], history=source.id==='summary';
  const items=source.items.filter(i=>i.tokens>0);
  const unit=history?'块':source.id==='results'?'种':'项';
  const box=v_flex().flex_none().child(div().h(1).bg(color));
  const heading=pair(text(`${label} · ${items.length} ${unit}`,t.foreground,15).font_semibold(),
    text(`${amount(source.tokens)}  /  ${pct(source.tokens/total)}`,t.muted)).h(49);
  box.child(history?button(heading,'time-order',()=>{state.chronological=!state.chronological;})
    .tooltip('点击切换按时间查看 · 面积按最近可见摘要计算'):heading);
  if(!items.length)return box.child(text('暂无可展开的明细',t.muted));
  const ordered=[...items].sort((a,b)=>b.tokens-a.tokens);
  const chosen=state.selected==null ? (history?ordered.slice(0,1):ordered.slice(0,source.id==='results'?2:1))
    : ordered.filter(i=>state.selected.includes(key(i)));
  function toggle(item) {
    state.page=null; state.full=false;
    state.selected=(history?[item]:chosen.includes(item)?chosen.filter(i=>i!==item):[...chosen,item]).map(key);
    state.expanded=true;
  }
  if(history && state.chronological) {
    box.child(button(pair(text('最近消息在前',t.muted),text('返回树图',color)).h(30),'back-map',()=>{state.chronological=false;}));
    for(const [i,item] of items.reverse().entries()) {
      const on=chosen.includes(item);
      const row=v_flex().p(7).rounded(5).gap(4).hover(e=>e.bg(t.hover)).when(on,e=>e.bg(`${color}18`))
        .child(text(itemName(item),on?color:t.foreground).truncate())
        .child(pair(text(`消息 ${item.label}`,t.muted,11),text(`${item.tokens} token`,t.muted,11)));
      box.child(button(row,`history-${i}`,()=>{if(on)state.expanded=!state.expanded;else toggle(item);}));
      if (on && state.expanded) box.child(summary(t,item,ctx,state).pb(12));
      box.child(rule(t));
    }
    return box;
  }
  const height=history?224:274;
  const map=div().relative().w_full().h(height).flex_none();
  for(const [i,rect] of layout(ordered).entries()) {
    map.child(button(tile(t,rect,color,chosen.includes(rect.item),history,height),`tile-${i}`,()=>toggle(rect.item)));
  }
  box.child(map);
  if(history) {
    box.child(div().h(16)).child(rule(t));
    if(chosen.length)box.child(summary(t,chosen[0],ctx,state).pb(18));
    return box;
  }
  box.child(pair(text(`已选 ${chosen.length} 项`,t.muted,11),button(text(chosen.length?'清除选择':'选择全部',color,11).py(6),
    'selection',()=>{state.selected=chosen.length?[]:ordered.map(key);})).h(36)).child(rule(t));
  if(!chosen.length)return box.child(text('点击色块查看详情',t.muted).py(12));
  return box.child(compare(t,source,chosen,sources));
}

function usage(t,data,state) {
  const ctx=data.context;
  const sources=portions((ctx?.sources||[]).filter(s=>s.tokens>0 && Object.hasOwn(palette,s.id))
    .sort((a,b)=>Object.keys(palette).indexOf(a.id)-Object.keys(palette).indexOf(b.id)),.025);
  const box=v_flex().flex_none().w_full().child(capacity(t,data));
  if(!sources.length)return box.child(text(ctx?'等待上下文统计…':'等待新版 Jcode 上报上下文组成',t.muted).py(16));
  const source=sources.find(s=>s.id===state.source)||sources[0], total=sum(sources);
  function select(s) {
    if(s!==source)Object.assign(state,{source:s.id,selected:null,page:null,full:false,expanded:false,chronological:false});
  }
  const strip=h_flex().h(9).flex_none().w_full().overflow_hidden();
  let row;
  for(const [i,s] of sources.entries()) {
    const [label,color]=palette[s.id],on=source===s;
    if(i%2===0){
      if(row)box.child(row);
      row=h_flex().gap(10).h(26).items_center();
    }
    const hint=`${label} · 约 ${s.tokens} token · 来源占比 ${pct(s.tokens/total)}`;
    const entry=h_flex().items_center().h(23).flex_1().min_w(0).px(4).gap(6).rounded(4)
      .hover(e=>e.bg(t.hover)).when(on,e=>e.bg(`${color}18`))
      .child(div().size(7).rounded(2).bg(color))
      .child(text(label,on?color:t.foreground,12).when(on,e=>e.font_semibold()).min_w(0).flex_1().truncate())
      .child(text(amount(s.tokens),on?color:t.foreground,12).font_medium());
    row.child(button(entry,`legend-${s.id}`,()=>select(s)).tooltip(hint));
    const segment=div().h_full().w(pct(s.width,4)).rounded(barRadius).bg(on?color:`${color}AC`)
      .when(i>0,e=>e.border_l_1().border_color(t.surface)).hover(e=>e.bg(color));
    strip.child(button(segment,`source-${s.id}`,()=>select(s)).tooltip(hint));
  }
  if(sources.length%2)row.child(div().flex_1());
  return box.child(row).child(div().h(10)).child(strip)
    .child(fan(source.start,source.end,palette[source.id][1],49))
    .child(detail(t,ctx,state,source,sources,total));
}

const green='#6DD9B4';
const metric=n=>n==null?'—':amount(n);
const two=n=>String(n).padStart(2,'0');
function dateLabel(d) {
  return `${d.getFullYear()}-${two(d.getMonth()+1)}-${two(d.getDate())}`;
}
function eventRow(t,event,index,last,state) {
  const {at,trigger,pre,post,saved,durationMs,compacted,active,dropped}=event;
  const id=`${at}/${trigger}/${pre}/${post}`;
  const open=state.event===id;
  const reclaim=trigger==='adaptive-reclaim';
  const color=reclaim?palette.results[1]:palette.summary[1];
  const label=({'adaptive-reclaim':'工具结果回收',hard_compact:'紧急压缩',
    'auto-recovery':'自动恢复',threshold:'阈值压缩',reactive:'响应式压缩',proactive:'主动压缩',semantic:'语义压缩'})[trigger] || '自适应压缩';
  const d=new Date(at);
  const clock=at?`${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}`:'—';
  const top=h_flex().items_center().gap(12).child(text(clock,t.muted))
    .child(text(label,t.foreground).flex_1()).child(text(open?'⌄':'›',t.muted,15));
  const header=v_flex().gap(6).rounded(4).hover(e=>e.bg(t.hover)).child(top)
    .child(pair(text(`${metric(pre)}  →  ${metric(post)}`,t.foreground,14),text(`释放 ${metric(saved)}`,green)));
  if(pre>0 && post!=null) header.child(div().h(4).rounded(2).bg(t.border)
    .child(div().h_full().rounded(2).bg(color).w(pct(Math.min(1,post/pre)))));
  const body=v_flex().flex_1().min_w(0).pb(21).child(button(header,`event-${index}`,()=>{
    state.event=open?null:id;
    state.folded=true;
  }));
  if(open) {
    const details=v_flex().gap(9).pt(14);
    const add=(name,value)=>details.child(pair(text(name,t.muted),text(value,t.foreground)));
    if(pre>0 && saved!=null)add('释放比例',pct(saved/pre));
    if(durationMs!=null)add('耗时',durationMs<1000?`${durationMs} 毫秒`:`${+(durationMs/1000).toFixed(1)} 秒`);
    if(compacted>0)add('已压缩消息',`${compacted} 条`);
    if(dropped>0)add('已移除消息',`${dropped} 条`);
    if(active!=null)add('保留活跃消息',`${active} 条`);
    body.child(details.child(rule(t)).child(text('压缩前后按估算 Token 统计',t.muted,11)));
  }
  return h_flex().items_stretch().gap(11).flex_none()
    .child(div().relative().w(8).mt(6).flex_none().child(div().size(7).rounded(4).bg(color))
      .when(!last,e=>e.child(div().absolute().left(3).top(7).w(1).h_full().bg(t.border))))
    .child(body);
}

function logView(t,data,state) {
  const events=data.context?.events;
  const box=v_flex().w_full().flex_none().child(rule(t));
  const title=h_flex().h(46).gap(8).items_center().child(text(state.hideLog?'›':'⌄',t.muted,15))
    .child(text('自动压缩日志',t.foreground,14).font_semibold())
    .child(text(events?String(events.length):'',t.muted,11).flex_1())
    .child(text(data.compacting?'●  压缩中':'●  待命',data.compacting?t.working:green,11));
  box.child(button(title,'log',()=>{state.hideLog=!state.hideLog;}));
  if(state.hideLog)return box;
  if(!events?.length)return box.child(text(events?'本次会话暂无自动压缩记录':'等待客户端上报压缩日志',t.muted).pb(16));
  const rows=state.folded?[...events].sort((a,b)=>b.at-a.at):[events.reduce((a,b)=>a.at>b.at?a:b)];
  const today=dateLabel(new Date());
  let day;
  for(const [index,event] of rows.entries()) {
    const date=event.at?dateLabel(new Date(event.at)):'时间未知';
    if(state.folded && date!==day) {
      day=date;
      box.child(pair(text(date===today?'今天':date,t.muted,11),text(index?'':'最新在前',t.muted,11)).h(35));
    }
    box.child(eventRow(t,event,index,index===rows.length-1,state));
  }
  if(!state.folded)return box.child(button(text('查看全部日志  ›',palette.summary[1]).pl(19).pb(14),'all-events',()=>{state.folded=true;}));
  const complete=events.every(e=>e.saved!=null);
  const saved=events.reduce((n,e)=>n+(e.saved??0),0);
  return box.child(rule(t)).child(pair(text(`已记录 ${events.length} 次自动压缩`,t.muted,11),
    text(complete?`累计释放 ${amount(saved)}`:'',t.foreground,11)).h(40));
}

export function context(t,data,state) {
  const header=h_flex().items_center().gap(9).h(31).flex_none()
    .child(text(state.folded?'›':'⌄',t.muted,15)).child(text('上下文占用',t.foreground,13).font_semibold());
  const ratio=data.used!=null && data.limit>0?data.used/data.limit:null;
  if(state.folded) {
    header.child(text(`${metric(data.used)} / ${metric(data.limit)}`,t.muted).flex_1().text_right())
      .child(text(ratio==null?'—':pct(ratio),t.foreground,13).font_semibold());
  }
  const box=v_flex().w_full().flex_none();
  if(state.folded) {
    const cache=data.context?.cache;
    box.child(button(header,'usage',()=>{state.folded=false;state.event=null;}));
    box.child(div().h(4).rounded(2).bg(t.border).mt(6)
      .child(div().h_full().rounded(2).bg('#D7DAE1').w(pct(Math.min(1,ratio??0)))))
      .child(pair(text('提示缓存命中率',t.muted,11),text(cache==null?'—':pct(cache,2),green)).h(45));
  } else box.child(usage(t,data,state));
  return box.child(logView(t,data,state));
}
