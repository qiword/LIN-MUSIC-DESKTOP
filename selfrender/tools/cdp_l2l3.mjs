// 在 Electron renderer 里导出指定元素的 L2 计算样式 + L3 几何盒（JSON）。
// 与 selfrender 的 ZEN_L2L3_DUMP 输出同构，供 diff_l2l3.mjs 对照。
//
// 用法：
//   node tools/cdp_l2l3.mjs [port] [selectors] [out]
//     port      CDP 端口，默认 9223
//     selectors 逗号分隔的 CSS 选择器，默认 #root,.header,.btn
//     out       输出 JSON 路径，默认 /tmp/electron_l2l3.json
//
// 前提：Electron 已带 --remote-debugging-port=9223 启动（见 DOC/001）。
// CDP 会设置 640x400 @2x 视口，与 selfrender ZEN_WINDOW_SIZE=1280x800 对齐。

const port = process.argv[2] || '9223';
const selArg = process.argv[3] || '#root,.header,.btn';
const out = process.argv[4] || '/tmp/electron_l2l3.json';
const selectors = selArg.split(',').map(s => s.trim()).filter(Boolean);
const WIDTH = 640, HEIGHT = 400, DPR = 2;

const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const pages = list.filter(p => p.type === 'page');
const page = pages.find(p => /index\.html/.test(p.url || '')) || pages[0];
if (!page) { console.error('no page'); process.exit(1); }

const ws = new WebSocket(page.webSocketDebuggerUrl);
let id = 0; const pending = new Map();
ws.addEventListener('message', ev => {
  const m = JSON.parse(ev.data);
  if (m.id && pending.has(m.id)) {
    const { resolve, reject } = pending.get(m.id); pending.delete(m.id);
    m.error ? reject(new Error(JSON.stringify(m.error))) : resolve(m.result);
  }
});
const send = (method, params = {}) => new Promise((resolve, reject) => {
  const mid = ++id; pending.set(mid, { resolve, reject });
  ws.send(JSON.stringify({ id: mid, method, params }));
});
await new Promise((res, rej) => { ws.addEventListener('open', res); ws.addEventListener('error', rej); });

await send('Runtime.enable');
await send('Emulation.setDeviceMetricsOverride', { width: WIDTH, height: HEIGHT, deviceScaleFactor: DPR, mobile: false });

// 在 renderer 里执行的导出函数：字符串字面量注入，避免 Node/Rust 两侧格式漂移。
const expression = `(function(){
  const SELS = ${JSON.stringify(selectors)};
  function r2(v){ return Math.round(v*100)/100; }
  function normColor(c){
    if(!c || c === 'transparent') return null;
    const m = String(c).match(/rgba?\\(([^)]+)\\)/);
    if(!m) return String(c);
    const p = m[1].split(',').map(s => parseFloat(s));
    return 'rgba(' + p[0] + ',' + p[1] + ',' + p[2] + ',' + (p.length>3?p[3]:1) + ')';
  }
  function px(v){ // getComputedStyle 已把计算值解析为 px 字符串
    if(v==='' || v==='auto' || v==='normal' || v==='none') return null;
    const f = parseFloat(v); return isNaN(f) ? String(v) : r2(f);
  }
  function sides(v){ return String(v).split(/\\s+/).map(px); }
  function low(v){ return String(v).toLowerCase(); }
  function find(sel){
    try { return document.querySelector(sel); } catch(e) { return null; }
  }
  const entries = SELS.map(sel => {
    const el = find(sel);
    const e = { selector: sel, found: !!el };
    if(!el) return e;
    const cs = getComputedStyle(el);
    const r = el.getBoundingClientRect();
    e.tag = el.tagName.toLowerCase();
    e.id = el.id || '';
    e.class = (typeof el.className === 'string') ? el.className : (el.getAttribute('class')||'');
    e.attrs = {};
    [].slice.call(el.attributes).forEach(function(a){ e.attrs[a.name] = a.value; });
    e.l2 = {
      display: low(cs.display),
      position: low(cs.position),
      color: normColor(cs.color),
      background_color: normColor(cs.backgroundColor),
      font_size: px(cs.fontSize),
      font_weight: px(cs.fontWeight),
      line_height: cs.lineHeight === 'normal' ? 'normal' : px(cs.lineHeight),
      padding: sides(cs.padding),
      margin: sides(cs.margin),
      width: px(cs.width),
      height: px(cs.height),
      opacity: r2(parseFloat(cs.opacity)),
      visibility: low(cs.visibility),
      border_radius: sides(cs.borderTopLeftRadius).concat(
        sides(cs.borderTopRightRadius), sides(cs.borderBottomRightRadius), sides(cs.borderBottomLeftRadius)),
      overflow_x: low(cs.overflowX),
      overflow_y: low(cs.overflowY),
      text_align: low(cs.textAlign),
      justify_content: low(cs.justifyContent),
      align_items: low(cs.alignItems),
      flex_direction: low(cs.flexDirection),
      gap: [px(cs.rowGap), px(cs.columnGap)],
    };
    e.l3 = { rect: [r2(r.x), r2(r.y), r2(r.width), r2(r.height)] };
    return e;
  });
  return { viewport: [innerWidth, innerHeight], entries };
})()`;

const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
if (r.exceptionDetails) {
  console.error('eval exception:', JSON.stringify(r.exceptionDetails).slice(0, 1000));
  process.exit(1);
}
const fs = await import('node:fs');
fs.writeFileSync(out, JSON.stringify(r.result.value, null, 2));
console.log('saved', out, 'entries=', r.result.value.entries.length);
ws.close();
process.exit(0);
