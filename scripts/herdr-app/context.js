import { div, PathBuilder, Background } from 'gpui-kit';
import { h_flex, v_flex } from 'gpui-base';
import { exec, home } from 'herdr';

const palette = {
  results: ['工具结果', '#ECB86D'], chat: ['对话', '#83B0FF'], summary: ['历史摘要', '#C6A3FF'],
  tools: ['工具定义与调用', '#60CCDB'], files: ['文件', '#6DD1A9'], system: ['系统提示词', '#EA9EAB'],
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
const barRadius = 3;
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
  const cache = data.context?.cache;
  const ratio = data.limit > 0 && data.used != null ? data.used / data.limit : null;
  const used = Math.min(1, ratio ?? 0);
  const box = v_flex().flex_none().pt(6)
    .child(pair(text('窗口占用率',t.muted), text('缓存命中率',t.muted)))
    .child(pair(text(ratio == null ? '—' : pct(ratio),t.foreground,30).font_semibold(),
      text(cache == null ? '—' : pct(cache,2),'#6DDBB8',20).font_semibold().id('ctx-cache').tooltip('最近一次请求的缓存读取占比')).h(48));
  if (ratio == null) return box.child(text('等待模型上报窗口用量', t.muted).py(10));
  const desc = `${amount(data.used)} / ${amount(data.limit)}`;
  const remaining = `可用 ${pct(1-used)}`;
  const bar = h_flex().h(28).mt(8).flex_none().overflow_hidden()
    .id('ctx-capacity').tooltip(`${data.used} / ${data.limit} tokens · 剩余 ${Math.max(0,data.limit-data.used)}`)
    .child(h_flex().h_full().w(pct(used,4)).rounded(barRadius).bg('#D7DAE1').items_center().overflow_hidden()
      .when(used >= .4, e=>e.child(text(desc,'#18191D').pl(8).font_semibold().truncate())))
    .child(h_flex().relative().h_full().flex_1().items_center().justify_center().overflow_hidden()
      .rounded(barRadius).bg(t.raised)
      .child(div().absolute().top(1).bottom(1).left(1).right(1)
        .child(paint(whole,Background.pattern_slash('#9399AB33',1,7))))
      .when(used <= .67, e=>e.child(text(used < .4 ? `${desc}  ·  ${remaining}` : remaining,t.foreground,11).truncate())));
  box.child(bar);
  if (used && data.context?.sources?.length) box.child(fan(0,used,'#A0AABD',58));
  return box;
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

function compare(t, source, selected, sources, total) {
  const [label,color]=palette[source.id];
  const value=sum(selected), compareChat=source.id!=='chat';
  const other=sources.find(s=>s.id===(compareChat?'chat':'results'));
  const name=selected.map(i=>labels[i.label]||i.label).join(' + ');
  const box=v_flex().pt(12).gap(11).flex_none().child(pair(text(name,t.foreground,14).font_semibold().id('ctx-selected').tooltip(name),
    text(`占${label} ${pct(value/source.tokens)}`,color,11.5)));
  const max=Math.max(value,other?.tokens || 0);
  const bar=(title,n,c)=>h_flex().items_center().gap(5).h(18).child(text(title,t.muted,11.5).w(61).truncate())
    .child(div().flex_1().child(div().h(7).rounded(2).w(pct(n/max,4)).bg(c)))
    .child(text(amount(n),t.foreground,12).w(39).text_right());
  box.child(bar(source.id==='results'?'所选工具':'所选项',value,color));
  const subject=['','所选项','两项合计','三项合计'][selected.length];
  let note=`${subject}占来源总量的 ${pct(value/total)}`;
  if (other) {
    const ref=compareChat?'全部对话':'工具结果';
    box.child(bar(ref,other.tokens,palette[other.id][1]));
    const diff=value-other.tokens;
    note+=diff===0 ? `，\n与${ref}相同` : `，\n比${ref}${diff>0?'多':'少'} ${amount(Math.abs(diff))} token`;
  }
  return box.child(text(`${note}。`,t.foreground,12).pt(1));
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
  const title=text(item.title || item.label,t.foreground,14).font_semibold();
  box.child(pair(title,ref ? link(page?'返回摘要':'查看原文  ↗','read',cx=>{if(page)state.page=null;else read(cx);}) : div()));
  if(page) {
    box.child(text(page.loading?'正在读取…':page.text,t.foreground));
    if(page.next)box.child(link('下一页 →','next-text',cx=>read(cx,page.next)));
    return box;
  }
  const body=item.body || '没有可显示的摘要正文';
  const preview=Array.from(body);
  box.child(text(!state.full && preview.length>98 ? preview.slice(0,98).join('')+'…' : body,t.foreground));
  if(preview.length>98)box.child(link(state.full?'收起':'展开摘要','full',()=>{state.full=!state.full;}));
  if(item.originalTokens>0){
    const ratio=item.tokens/item.originalTokens;
    box.child(pair(text(`原文 ${amount(item.originalTokens)}  →  摘要 ${amount(item.tokens)}`,t.foreground),
      text(ratio<=1 ? `节省 ${pct(1-ratio)}` : `增加 ${pct(ratio-1)}`,color)))
      .child(div().h(3).bg(t.border).child(div().h_full().w(pct(Math.min(1,ratio))).bg(color)));
  }
  return box;
}

function detail(t, ctx, state, source, sources, total) {
  const [label,color]=palette[source.id], history=source.id==='summary';
  const items=source.items.filter(i=>i.tokens>0);
  if (!history) items.sort((a,b)=>b.tokens-a.tokens);
  const box=v_flex().flex_none().child(div().h(2).bg(color))
    .child(pair(text(label,color,16).font_semibold(),text(`${amount(source.tokens)} · 来源占比 ${pct(source.tokens/total)}`,t.muted,12)).h(50));
  if(!items.length)return box.child(text('暂无可展开的明细',t.muted));
  const pages=Math.ceil(items.length/3);
  const page=Math.min(state.index ?? (history?pages-1:0),pages-1);
  const group=portions(items.slice(page*3,page*3+3),.22);
  const chosen=group.filter(i=>state.selected?.includes(key(i)));
  const selected=chosen.length?chosen:history?group.slice(-1):group.slice(0,source.id==='results'?2:1);
  if(pages>1){
    const nav=step=>button(text(step<0?'‹':'›',t.foreground,16).px(9),`step-${step}`,()=>{
      state.index=(page+step+pages)%pages;state.selected=null;state.page=null;state.full=false;
    });
    box.child(h_flex().h(25).mb(5).items_center().child(text(history?'按消息范围':'按用量排序',t.muted,11).flex_1()).child(nav(-1))
      .child(text(`${page+1} / ${pages}`,t.muted,11)).child(nav(1)));
  }
  const strip=h_flex().w_full().h(48).flex_none();
  for (const [i,item] of group.entries()) {
    const on=selected.includes(item), name=labels[item.label]||item.label;
    const cell=v_flex().h_full().mx(1).flex_1().min_w(0).rounded(4).px(6).gap(3).justify_center().border_1()
      .border_color(on?color:t.border).bg(on?`${color}30`:t.raised).hover(e=>e.border_color(color))
      .id(`ctx-tip-${i}`).tooltip(`${name} · ${item.tokens} tokens`).child(text(name,on?color:t.muted,11).truncate())
      .child(text(amount(item.tokens),on?t.foreground:t.muted,12).when(on,e=>e.font_semibold()));
    strip.child(button(h_flex().w(pct(item.width,4)).h_full().child(cell),`item-${i}`,()=>{
      state.page=null;state.full=false;
      state.selected=(history?[item]:on && selected.length>1?selected.filter(a=>a!==item):on?selected:[...selected,item]).map(key);
    }));
  }
  for (const item of selected) {
    strip.child(div().absolute().bottom(0).left(pct(item.start,4)).w(pct(item.width,4)).h(2).bg(color));
  }
  box.child(strip.relative());
  const zoom=div().h(40).w_full().relative().flex_none().overflow_hidden();
  const [first,last]=[selected[0],selected[selected.length-1]];
  if (selected.length===2 && first.end!==last.start) {
    const split=first.tokens/sum(selected);
    zoom.child(fan(first.start,first.end,color,40,0,split).absolute().top(0).left(0))
      .child(fan(last.start,last.end,color,40,split,1).absolute().top(0).left(0));
  } else zoom.child(fan(first.start,last.end,color,40));
  return box.child(zoom).child(div().h(2).bg(color)).child(history?summary(t,selected[0],ctx,state):compare(t,source,selected,sources,total));
}

export function context(t,data,state) {
  const ctx=data.context;
  const sources=portions((ctx?.sources||[]).filter(s=>s.tokens>0 && Object.hasOwn(palette,s.id))
    .sort((a,b)=>Object.keys(palette).indexOf(a.id)-Object.keys(palette).indexOf(b.id)));
  const box=v_flex().flex_none().w_full().child(capacity(t,data));
  if(!sources.length)return box.child(text(ctx?'等待上下文统计…':'等待新版 Jcode 上报上下文组成',t.muted).py(16));
  const source=sources.find(s=>s.id===state.source)||sources[0], total=sum(sources);
  const select=(el,s,id)=>button(el,id,()=>{if(s!==source)Object.assign(state,{source:s.id,index:null,page:null,full:false,selected:null});});
  const strip=h_flex().h(32).flex_none().w_full().overflow_hidden();
  const list=v_flex().gap(3).flex_none().pt(12).child(rule(t))
    .child(h_flex().items_center().h(42).child(text('切换来源',t.foreground,13).font_semibold().flex_1())
      .child(text(ctx.estimated?'Token ≈':'Token',t.muted,11).w(52).text_right()).child(text('来源占比',t.muted,11).w(89).text_center()));
  for(const s of sources){
    const [label,color]=palette[s.id],on=source===s;
    const short=s.id==='summary'?'摘要':s.id==='tools'?'工具':s.id==='system'?'系统':label;
    const value=amount(s.tokens);
    const fullWidth=(short.length*12 + value.length*7 + 18)/255;
    const title=s.width>=fullWidth ? `${short}  ${value}` : s.width>(short.length*12+8)/255 ? short : '';
    const segment=h_flex().h_full().w(pct(s.width,4)).rounded(barRadius).overflow_hidden().items_center().justify_center()
      .when(s.start>0,e=>e.border_l_1().border_color(t.surface)).bg(on?color:`${color}BF`)
      .hover(e=>e.bg(color)).tooltip(`${label} · ${s.tokens} tokens · ${pct(s.width)}`);
    if(title)segment.child(text(title,'#141519',11).font_medium().truncate());
    strip.child(select(segment,s,`source-${s.id}`));
    const row=h_flex().h(31).rounded(5).px(4).gap(8).items_center().hover(e=>e.bg(t.hover))
      .when(on,e=>e.bg(`${color}1A`)).child(div().size(9).rounded(2).bg(color))
      .child(text(label,on?color:t.foreground).when(on,e=>e.font_semibold()).flex_1().min_w(0).truncate())
      .child(text(amount(s.tokens),t.foreground).w(44).text_right().when(on,e=>e.font_semibold())).child(text(pct(s.width),on?t.foreground:t.muted).w(46).text_right())
      .child(text(on?'✓':'›',on?color:t.muted,14).w(14).text_right());
    list.child(select(row,s,`row-${s.id}`));
  }
  return box.child(strip).child(fan(source.start,source.end,palette[source.id][1],76))
    .child(detail(t,ctx,state,source,sources,total)).child(list).child(div().h(11)).child(rule(t))
    .child(pair(text('自动压缩',t.muted),text(data.compacting?'压缩中':'待命',data.compacting?t.working:'#6DDBB8')).h(44))
    .when(ctx.estimated,e=>e.child(text('来源按内容估算，占比按各来源合计计算。',t.muted,11)));
}
