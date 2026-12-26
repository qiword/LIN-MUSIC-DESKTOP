// 设 640x400@2x 视口后查元素尺寸（clientWidth/offsetWidth/rect）。
// 用法：node tools/cdp_view.mjs [port] [menuSelector]
const port = process.argv[2] || '9223';
const selector = process.argv[3] || '.PPQYr';
const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const page = list.find(p => p.type === 'page' && /index\.html/.test(p.url || '')) || list.find(p => p.type === 'page');
const ws = new WebSocket(page.webSocketDebuggerUrl);
let id = 0; const pending = new Map();
ws.addEventListener('message', ev => {
  const m = JSON.parse(ev.data);
  if (m.id && pending.has(m.id)) { const {resolve,reject}=pending.get(m.id); pending.delete(m.id); m.error?reject(new Error(JSON.stringify(m.error))):resolve(m.result); }
});
const send = (method, params={}) => new Promise((resolve,reject)=>{ const mid=++id; pending.set(mid,{resolve,reject}); ws.send(JSON.stringify({id:mid,method,params})); });
await new Promise((res,rej)=>{ ws.addEventListener('open',res); ws.addEventListener('error',rej); });
await send('Runtime.enable');
await send('Emulation.setDeviceMetricsOverride', { width: 640, height: 400, deviceScaleFactor: 2, mobile: false });
const expr = `(function(){
  function info(sel){var e=document.querySelector(sel);if(!e)return null;var c=getComputedStyle(e),r=e.getBoundingClientRect();return {clientWidth:e.clientWidth,offsetWidth:e.offsetWidth,rect:[r.x,r.y,r.width,r.height].map(function(v){return Math.round(v*100)/100}),cssWidth:c.width}}
  return {vw:innerWidth, body:info('body'), root:info('#root'), container:info('#container'), left:info('#left'), menu:info('${selector}'), svg:info('a[href="#/search"] svg')};
})()`;
const r = await send('Runtime.evaluate', { expression: expr, returnByValue: true });
console.log(JSON.stringify(r.result.value, null, 1));
ws.close(); process.exit(0);
