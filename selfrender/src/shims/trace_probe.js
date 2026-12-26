(function(){
  var startedAt = Date.now();
  function wrap(obj, name, label){
    try {
      var orig = obj && obj[name];
      if (typeof orig !== 'function') { console.log('TRACE probe skip', label); return; }
      var count = 0, ms = 0;
      obj[name] = function(){
        var s = Date.now();
        var r = orig.apply(this, arguments);
        ms += Date.now() - s;
        count++;
        if (count <= 3 || count % 200 === 0) console.log('TRACE dom#', label, count, 'ms', ms, 'total', Date.now() - startedAt);
        return r;
      };
    } catch(e) { console.log('TRACE probe fail', label, String(e)); }
  }
  wrap(Document.prototype, 'createElement', 'createElement');
  wrap(Node.prototype, 'appendChild', 'appendChild');
  wrap(Node.prototype, 'insertBefore', 'insertBefore');
  wrap(Element.prototype, 'setAttribute', 'setAttribute');
  wrap(Node.prototype, 'removeChild', 'removeChild');
  // 给 __zenithDom 原语整体加计数（dom_shim 持有同一对象引用，改属性即可生效）。
  try {
    var zn = globalThis.__zenithDom;
    if (zn) {
      var keys = Object.keys(zn);
      console.log('TRACE zn keys', keys.length, keys.slice(0, 12).join(','));
      keys.forEach(function(k){
        var f = zn[k];
        if (typeof f !== 'function') return;
        var count = 0;
        zn[k] = function(){
          count++;
          if (count <= 2 || count % 1000 === 0) {
            var extra = '';
            if (k === 'children' && count % 100000 === 0) {
              try {
                var info = '';
                try { info = ' id=' + arguments[0] + ' tag=' + (zn.tagName ? zn.tagName(arguments[0]) : '?'); } catch(e2) {}
                extra = info + ' STACK ' + (new Error().stack || '').split('\n').slice(1, 13).join(' | ');
              } catch(e) {}
            }
            console.log('TRACE zn#', k, count, 'total', Date.now() - startedAt, extra);
          }
          return f.apply(this, arguments);
        };
      });
    }
  } catch(e) { console.log('TRACE zn wrap fail', String(e)); }
  // 字符串 replace 探针（采样显示 js_string_replace 热点）。
  try {
    var probes = [['replace', String.prototype.replace], ['replaceAll', String.prototype.replaceAll]];
    probes.forEach(function(pair){
      var label = pair[0], orig = pair[1];
      if (typeof orig !== 'function') return;
      var rc = 0;
      String.prototype[label] = function(){
        rc++;
        if (rc <= 3 || rc % 100000 === 0) {
          var stk = '';
          try { stk = ' STACK ' + (new Error().stack || '').split('\n').slice(1, 10).join(' | '); } catch(e) {}
          console.log('TRACE str#', label, rc, 'total', Date.now() - startedAt, stk);
        }
        return orig.apply(this, arguments);
      };
    });
  } catch(e) { console.log('TRACE str wrap fail', String(e)); }
  // history 探针：记录 pushState/replaceState 的 URL，看路由是否在重复导航。
  try {
    var hs = globalThis.history;
    if (hs) {
      ['pushState', 'replaceState'].forEach(function(nm){
        var orig = hs[nm];
        if (typeof orig !== 'function') return;
        var hc = 0;
        hs[nm] = function(state, unused, url){
          hc++;
          if (hc <= 12 || hc % 100000 === 0) console.log('TRACE history#' + nm, hc, 'url=' + String(url), 'state=' + (function(){ try { return JSON.stringify(state); } catch(e) { return String(state); } })().slice(0, 140));
          return orig.apply(this, arguments);
        };
      });
    }
  } catch(e) { console.log('TRACE history wrap fail', String(e)); }
})();
