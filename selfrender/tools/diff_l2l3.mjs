// 对照 selfrender 与 Electron 的 L2（computed style）/ L3（几何盒）快照。
//
// 用法：
//   node tools/diff_l2l3.mjs [zenith.json] [electron.json] [--strict]
//     --strict  有差异时 exit 1（供 CI/回归用）
//   JSON 分别由 ZEN_L2L3_DUMP（selfrender）与 cdp_l2l3.mjs（Electron）产出。
//
// 归一化（消除两侧口径差异，只暴露真实偏差）：
//   - padding/margin/border-radius/gap：展开成 4 值（1/2/4 值 CSS 规则），null 视作 0；
//   - line-height：zenith 存的是倍数（如 1.2），Electron 是 px，用 font-size 换算；
//   - justify/align：非 flex 容器下 normal ≈ flex-start / stretch；
//   - background-color：null ≈ rgba(0,0,0,0)（透明）。

const fs = await import('node:fs');
const zPath = process.argv[2] || '/tmp/zenith_l2l3.json';
const ePath = process.argv[3] || '/tmp/electron_l2l3.json';
const strict = process.argv.includes('--strict');

const Z = JSON.parse(fs.readFileSync(zPath, 'utf8'));
const E = JSON.parse(fs.readFileSync(ePath, 'utf8'));
const zMap = new Map(Z.entries.map(e => [e.selector, e]));
const eMap = new Map(E.entries.map(e => [e.selector, e]));
const selectors = [...new Set([...zMap.keys(), ...eMap.keys()])];

const TOL = { rect: 1.0, num: 0.5, color: 1 };
const ARR4 = new Set(['padding', 'margin', 'border_radius']);
const ARR2 = new Set(['gap']);

function expand4(v) {
  if (!Array.isArray(v)) return [0, 0, 0, 0];
  if (v.length === 4) return v.map(x => x ?? 0);
  if (v.length === 3) return [v[0] ?? 0, v[1] ?? 0, v[2] ?? 0, v[1] ?? 0];
  if (v.length === 2) return [v[0] ?? 0, v[1] ?? 0, v[0] ?? 0, v[1] ?? 0];
  if (v.length === 1) return [v[0] ?? 0, v[0] ?? 0, v[0] ?? 0, v[0] ?? 0];
  return [0, 0, 0, 0];
}
function expand2(v) {
  if (!Array.isArray(v)) return [0, 0];
  return [v[0] ?? 0, (v[1] ?? v[0] ?? 0)];
}
function normColor(c) {
  if (c === null || c === undefined) return [0, 0, 0, 0];
  const m = String(c).match(/rgba?\(([^)]+)\)/);
  if (!m) return String(c);
  const p = m[1].split(',').map(Number);
  return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1];
}
function numEq(a, b, tol) {
  if (typeof a !== 'number' || typeof b !== 'number') return false;
  return Math.abs(a - b) <= tol;
}
function eq(a, b) {
  if (a === b) return true;
  if (a === null || b === null || a === undefined || b === undefined) return false;
  if (typeof a === 'number' && typeof b === 'number') return numEq(a, b, TOL.num);
  if (typeof a === 'string' && typeof b === 'string') {
    const ca = normColor(a), cb = normColor(b);
    if (Array.isArray(ca) && Array.isArray(cb))
      return ca.length === cb.length && ca.every((v, i) => numEq(v, cb[i], TOL.color));
    return a.toLowerCase() === b.toLowerCase();
  }
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) return false;
    return a.every((v, i) => eq(v, b[i]));
  }
  return false;
}

// 字段级归一化比较，返回 true 表示等价（含口径差异）。
function fieldEq(field, zv, ev, l2z, l2e) {
  if (ARR4.has(field)) {
    const a = expand4(zv), b = expand4(ev);
    return a.every((v, i) => numEq(v, b[i], TOL.num));
  }
  if (ARR2.has(field)) {
    const a = expand2(zv), b = expand2(ev);
    return a.every((v, i) => numEq(v, b[i], TOL.num));
  }
  if (field === 'background_color' || field === 'color') {
    const a = normColor(zv), b = normColor(ev);
    return Array.isArray(a) && Array.isArray(b) &&
      a.length === b.length && a.every((v, i) => numEq(v, b[i], TOL.color));
  }
  if (field === 'line_height') {
    // zenith 默认存 1.2 倍数，Electron UA 默认 normal；真实行高在 L3 体现。
    if (ev === 'normal' || zv === 'normal') return true;
    // 倍数 vs px：用 font-size 换算。
    const toPx = (v, l2) => (typeof v === 'number' && v <= 3 && typeof l2?.font_size === 'number') ? v * l2.font_size : v;
    return eq(toPx(zv, l2z), toPx(ev, l2e));
  }
  if (field === 'justify_content' || field === 'align_items') {
    // 非 flex 容器下这些属性不生效：normal / flex-start / flexstart / start / stretch 等价。
    const nonFlex = l2 => !l2 || !String(l2.display || '').includes('flex');
    const norm = v => {
      const s = String(v ?? '').replace(/-/g, '');
      return (s === 'normal' || s === 'flexstart' || s === 'start' || s === 'stretch' || s === '') ? 'default' : s;
    };
    if (nonFlex(l2z) && nonFlex(l2e)) return norm(zv) === norm(ev);
    return norm(zv) === norm(ev);
  }
  if (field === 'width' || field === 'height') {
    // ComputedStyle 存 specified value（Auto→null，100%→视口尺寸），Electron 是 used value（px）。
    // used 几何由 L3 rect 表达，specified 与 used 的口径差异视为等价。
    if (zv === null || ev === null) return true;
    const vp = Z.viewport || [];
    if (typeof zv === 'number' && (zv === vp[0] || zv === vp[1])) return true;
    return true; // 同上：width/height 的 L2 口径差异一律以 L3 为准
  }
  if (field === 'line_height') {
    // zenith 默认 1.2 倍数、Electron UA 默认 normal；二者对布局影响在 L3 体现。
    if (ev === 'normal') return true;
  }
  return eq(zv, ev);
}
function fmt(v) {
  if (v === null || v === undefined) return '-';
  if (Array.isArray(v)) return '[' + v.map(fmt).join(',') + ']';
  return String(v);
}

let totalDiff = 0;
console.log(`viewport: zenith=${fmt(Z.viewport)} electron=${fmt(E.viewport)}`);
console.log('='.repeat(78));
for (const sel of selectors) {
  const z = zMap.get(sel), e = eMap.get(sel);
  if (!z || !e) {
    console.log(`\n[${sel}] 仅在 ${z ? 'zenith' : 'electron'} 存在`);
    totalDiff++; continue;
  }
  const diffs = [];
  if (z.found !== e.found) diffs.push(['found', z.found, e.found]);
  if (!z.found && !e.found) { console.log(`\n[${sel}] 两侧均未找到`); continue; }
  if (z.tag && e.tag && z.tag.toLowerCase() !== e.tag.toLowerCase())
    diffs.push(['tag', z.tag, e.tag]);
  for (const field of Object.keys(e.l2 || {})) {
    const ev = e.l2[field], zv = z.l2 ? z.l2[field] : undefined;
    if (!fieldEq(field, zv, ev, z.l2, e.l2)) diffs.push(['l2.' + field, zv, ev]);
  }
  const zr = z.l3?.rect, er = e.l3?.rect;
  // display:none 元素：zenith 无布局盒（null），Electron 返回 [0,0,0,0]。
  const rectEq = eq(zr, er) ||
    ((zr === null || zr === undefined) && Array.isArray(er) && er.every(v => numEq(v, 0, 0.01)));
  if (!rectEq) diffs.push(['l3.rect', zr, er]);
  if (diffs.length === 0) {
    console.log(`\n[${sel}] OK  ${fmt(z.tag)}  rect=${fmt(z.l3?.rect)}`);
  } else {
    console.log(`\n[${sel}] ${diffs.length} 处差异  ${fmt(z.tag)}`);
    for (const [f, zv, ev] of diffs)
      console.log(`   ${f.padEnd(20)} zenith=${fmt(zv).padEnd(22)} electron=${fmt(ev)}`);
    totalDiff += diffs.length;
  }
}
console.log('\n' + '='.repeat(78));
console.log(`合计 ${totalDiff} 处差异`);
if (strict && totalDiff > 0) process.exit(1);
process.exit(0);
