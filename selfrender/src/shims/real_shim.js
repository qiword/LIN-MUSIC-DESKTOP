(function(){
  var G = globalThis;
  // 状态快照：宿主 `lx_state load` 返回上次关闭保存的 JSON（无则空串）。
  var __persistedState = null;
  try {
    if (typeof G.__zenithHostInvoke === 'function') {
      var __stateWrapRaw = String(G.__zenithHostInvoke('lx_state', 'load'));
      var __stateWrap = JSON.parse(__stateWrapRaw);
      if (__stateWrap && __stateWrap.ok && typeof __stateWrap.value === 'string' && __stateWrap.value) {
        __persistedState = JSON.parse(__stateWrap.value);
      }
    }
  } catch (e) { __persistedState = null; }
  // 内置音源脚本与开关由宿主替换；未替换时保持关闭，避免测试被默认源干扰。
  var BUILTIN_SOURCE_SCRIPT = (typeof __ZEN_BUILTIN_SOURCE_JSON__ === "string") ? __ZEN_BUILTIN_SOURCE_JSON__ : "";
  var ENABLE_BUILTIN_SOURCE = (typeof __ZEN_ENABLE_BUILTIN_SOURCE__ === "boolean") ? __ZEN_ENABLE_BUILTIN_SOURCE__ : false;
  // 调试：ZEN_VIEW_PREV={'url':'/songList/list','query':{...}} 让启动路由跳到指定页面。
  var __ZEN_VIEW_PREV_RAW = __ZEN_VIEW_PREV_JSON__;
  var BUILTIN_THEMES = (typeof __ZEN_BUILTIN_THEMES_JSON__ === "string") ? __ZEN_BUILTIN_THEMES_JSON__ : "[]";
  // 模拟真实启动参数（index.html 内联脚本读 location.search / dark / dt）。
  // dt 由宿主按窗口是否透明注入：透明窗口 dt=false（页面 `.transparent` 的 8px
  // 阴影留白真实透明）；不透明窗口 dt=true（`disableTransparent` 铺满窗口）。
  try { G.location.search = '?os=linux&osver=&dark=true&dt=__ZEN_DT__'; } catch(e) {}
  try { Object.defineProperty(G, 'global', {value: G, writable: true, configurable: true}); } catch(e) {}
  try { Object.defineProperty(G, 'self', {value: G, writable: true, configurable: true}); } catch(e) {}
  try { Object.defineProperty(document, 'baseURI', {value: 'app://localhost/', writable: true, configurable: true}); } catch(e) {}
  // 万能链桩：任何属性访问/调用都返回链桩，避免深层调用立刻崩。
  // .then 返回 undefined，避免被当成 thenable 卡住 Promise 调度。
  function chain(){
    var cache = new Map();
    var f = function(){ return chain(); };
    try {
      return new Proxy(f, { get: function(t,p){
        // thenable 防同化：async 函数 return chain 时，Promise 会把 chain 当 thenable。
        // 若 .then 是函数就会无限同化（cb 再收到 chain → 再调 .then）。所以对
        // then/catch/finally 返回 undefined，让 Promise 直接 resolve 为 chain。
        if (p === 'then' || p === 'catch' || p === 'finally') return undefined;
        // Vue 内部标记：链桩若泄露进 reactive 状态，保持「非响应式对象」语义，
        // 否则 toRaw() 顺着 chain.__v_raw 得到链桩自身会无限递归（RangeError）。
        if (p === '__v_raw') return undefined;
        if (p === '__v_skip' || p === '__v_isReactive' || p === '__v_isReadonly' ||
            p === '__v_isShallow' || p === '__v_isRef') return false;
        if (p === Symbol.toPrimitive || p === 'toString' || p === 'valueOf') return function(){ return ''; };
        if (typeof p === 'symbol') return chain();
        // 缓存：同一个 chain 对象上 x.a === x.a 稳定（否则 Vue watch 永远判变 → 无限重渲染）。
        var k = String(p);
        var v = cache.get(k);
        if (v === undefined) { v = chain(); cache.set(k, v); }
        return v;
      }, set: function(t,p,v){ return true; }, apply: function(){ return chain(); }, construct: function(){ return chain(); } });
    } catch(e) { return f; }
  }
  // 带覆盖的链 Proxy：指定属性走真实实现，其余仍回链桩。
  function specialChain(overrides){
    var base = chain();
    return new Proxy(function(){ return chain(); }, {
      get: function(t,p){
        if (Object.prototype.hasOwnProperty.call(overrides, p)) return overrides[p];
        return base[p];
      },
      set: function(t,p,v){ if (typeof p === 'string') overrides[p] = v; return true; },
      apply: function(){ return chain(); },
      construct: function(){ return chain(); }
    });
  }
  // 自绘窗口控制：把 Electron ipcRenderer 的窗口命令桥到宿主窗口（winit）。
  // 通道名与 lx-music src-ui/common/ipcNames.ts 一致：构建时统一加 `winMain_` 前缀。
  var __windowOps = {
    winMain_close: 'close', winMain_quit: 'quit',
    winMain_min: 'minimize', winMain_min_toggle: 'min_toggle',
    winMain_max: 'maximize',
    winMain_focus: 'focus', winMain_hide_toggle: 'hide_toggle'
  };
  function __hostWindowOp(op){
    try {
      if (typeof globalThis.__zenithHostInvoke === 'function') {
        globalThis.__zenithHostInvoke('lx_window', String(op));
      }
    } catch(e) {}
  }
  // 自定义源列表（POC 内存态）：最小实现 lx-music 主进程 userApi 的导入/列举/删除。
  var __userApiList = [];
  var __userApiScripts = Object.create(null);
  function __copyUserApiInfo(info){
    var copy = {};
    for (var key in info) {
      if (Object.prototype.hasOwnProperty.call(info, key)) copy[key] = info[key];
    }
    return copy;
  }
  function __copyUserApiList(){
    var list = [];
    for (var i = 0; i < __userApiList.length; i++) list.push(__copyUserApiInfo(__userApiList[i]));
    return list;
  }
  function __truncateUserApiField(value, max){
    value = value == null ? '' : String(value);
    return value.length > max ? value.substring(0, max) + '...' : value;
  }
  function __parseUserApiScript(script){
    script = String(script == null ? '' : script);
    var result = /^\/\*[\S\s]+?\*\//.exec(script);
    if (!result) throw new Error('无效的自定义源文件');
    var infos = { name: '', description: '', author: '', homepage: '', version: '' };
    var lines = result[0].split(/\r?\n/);
    for (var i = 0; i < lines.length; i++) {
      var match = /^\s?\*\s?@(\w+)\s(.+)$/.exec(lines[i]);
      if (match && Object.prototype.hasOwnProperty.call(infos, match[1])) {
        infos[match[1]] = match[2].trim();
      }
    }
    infos.name = __truncateUserApiField(infos.name, 24);
    infos.description = __truncateUserApiField(infos.description, 36);
    infos.author = __truncateUserApiField(infos.author, 56);
    infos.homepage = __truncateUserApiField(infos.homepage, 1024);
    infos.version = __truncateUserApiField(infos.version, 36);
    if (!infos.name) infos.name = 'user_api_' + new Date().toLocaleString();
    return infos;
  }
  function __importUserApiScript(script){
    script = String(script == null ? '' : script);
    var info = __parseUserApiScript(script);
    for (var i = 0; i < __userApiList.length; i++) {
      if (__userApiScripts[__userApiList[i].id] === script) {
        throw new Error('导入失败，脚本内容与已有的源「' + __userApiList[i].name + '」相同');
      }
    }
    var apiInfo = {
      id: 'user_api_' + Math.random().toString().substring(2, 5) + '_' + Date.now(),
      name: info.name,
      description: info.description,
      author: info.author,
      homepage: info.homepage,
      version: info.version,
      allowShowUpdateAlert: true
    };
    __userApiList.push(apiInfo);
    __userApiScripts[apiInfo.id] = script;
    return { apiInfo: __copyUserApiInfo(apiInfo), apiList: __copyUserApiList() };
  }
  try {
    G.__zenithUserApiHost = {
      findInfo: function(id){
        for (var i = 0; i < __userApiList.length; i++) {
          if (__userApiList[i].id === id) return __copyUserApiInfo(__userApiList[i]);
        }
        return null;
      },
      getScript: function(id){ return __userApiScripts[id] || null; }
    };
  } catch(e) {}
  function __removeUserApiScripts(ids){
    if (!Array.isArray(ids)) ids = [];
    for (var i = __userApiList.length - 1; i >= 0; i--) {
      if (ids.indexOf(__userApiList[i].id) >= 0) {
        delete __userApiScripts[__userApiList[i].id];
        __userApiList.splice(i, 1);
      }
    }
    return __copyUserApiList();
  }
  // 本地 IPC 事件总线：Electron 主进程在 list_music_add 后会回发事件更新渲染层
  // 缓存；自渲染没有主进程，必须由宿主在 invoke 里同步回放，否则 usePlay.ts
  // 用添加前的旧列表算 targetIndex 得到 -1，选歌不会调用 playList()。
  var __ipcListeners = Object.create(null);
  function __ipcOn(name, fn, once) {
    if (typeof fn !== 'function') return ipcRendererShim;
    var key = String(name);
    var list = __ipcListeners[key] || (__ipcListeners[key] = []);
    list.push({ fn: fn, once: !!once });
    return ipcRendererShim;
  }
  function __ipcOff(name, fn) {
    var key = String(name);
    var list = __ipcListeners[key];
    if (!list) return ipcRendererShim;
    for (var i = list.length - 1; i >= 0; i--) {
      if (list[i].fn === fn || list[i].fn.listener === fn) { list.splice(i, 1); break; }
    }
    return ipcRendererShim;
  }
  function __ipcRemoveAll(name) {
    if (name === undefined) __ipcListeners = Object.create(null);
    else delete __ipcListeners[String(name)];
    return ipcRendererShim;
  }
  function __emitIpcBus(name, params) {
    var key = String(name);
    var list = __ipcListeners[key];
    if (!list || !list.length) return;
    var snapshot = list.slice();
    var event = { type: key, sender: null, ports: [], preventDefault: function(){}, stopPropagation: function(){} };
    for (var i = 0; i < snapshot.length; i++) {
      var entry = snapshot[i];
      if (entry.once) __ipcOff(key, entry.fn);
      try { entry.fn.call(ipcRendererShim, event, params); } catch (e) {}
    }
  }
  // 模拟主进程 set_app_setting → on_config_change 广播：真实前端把监听器挂在
  // `winMain_on_config_change`（user_api_shim 接管 ipc.on 后本地 __ipcListeners 为空），
  // 必须经全局 __zenithEmitIpc；同时兼容裸事件名（单元测试/无 user_api_shim 场景）。
  function __emitSettingChanged(setting) {
    var emit = (typeof G.__zenithEmitIpc === 'function') ? G.__zenithEmitIpc : __emitIpcBus;
    var eventNames = ['winMain_on_config_change', 'common_on_config_change', 'on_config_change'];
    for (var i = 0; i < eventNames.length; i++) {
      try { emit(eventNames[i], setting); } catch (e) {}
    }
  }
  // user_api_shim 加载后会替换这个钩子，让它把事件派发给真实 ipcRenderer.on 监听者。
  try { G.__zenithEmitIpc = __emitIpcBus; } catch (e) {}

  // 播放列表内存缓存：invoke 与 renderer 的 allMusicList 保持同步。
  var __playerLists = Object.create(null);
  // 用户列表元数据（仅 id/name 等，不含歌曲；歌曲在 __playerLists[id]）。
  var __playerUserLists = [];
  function __copyMusicList(list) {
    return Array.isArray(list) ? list.slice() : [];
  }
  function __musicContains(list, musicId) {
    var key = String(musicId == null ? '' : musicId);
    if (!key || !Array.isArray(list)) return false;
    for (var i = 0; i < list.length; i++) {
      if (list[i] && list[i].id != null && String(list[i].id) === key) return true;
    }
    return false;
  }
  function __copyUserLists() {
    var out = [];
    for (var i = 0; i < __playerUserLists.length; i++) {
      var item = {};
      for (var k in __playerUserLists[i]) {
        if (Object.prototype.hasOwnProperty.call(__playerUserLists[i], k)) item[k] = __playerUserLists[i][k];
      }
      out.push(item);
    }
    return out;
  }

  // 从状态快照恢复播放列表/用户列表（player_list_* / player_list_music_* 内存态）。
  if (__persistedState && __persistedState.playerLists && typeof __persistedState.playerLists === 'object') {
    for (var __plk in __persistedState.playerLists) {
      if (Object.prototype.hasOwnProperty.call(__persistedState.playerLists, __plk) &&
          Array.isArray(__persistedState.playerLists[__plk])) {
        __playerLists[__plk] = __persistedState.playerLists[__plk].slice();
      }
    }
  }
  if (__persistedState && Array.isArray(__persistedState.playerUserLists)) {
    for (var __pui = 0; __pui < __persistedState.playerUserLists.length; __pui++) {
      var __pul = __persistedState.playerUserLists[__pui];
      if (__pul && typeof __pul === 'object') __playerUserLists.push(__pul);
    }
  }

  // 自定义音源：优先恢复快照里的源与脚本，无快照时才导入内置默认源。
  var __builtinApiId = null;
  var __restoredApi = !!(__persistedState && Array.isArray(__persistedState.userApiList));
  try {
    if (__restoredApi) {
      var __savedScripts = (__persistedState.userApiScripts && typeof __persistedState.userApiScripts === 'object')
        ? __persistedState.userApiScripts : {};
      for (var __rui = 0; __rui < __persistedState.userApiList.length; __rui++) {
        var __ruiInfo = __persistedState.userApiList[__rui];
        if (!__ruiInfo || __ruiInfo.id == null) continue;
        __userApiList.push(__copyUserApiInfo(__ruiInfo));
        var __ruiId = String(__ruiInfo.id);
        if (typeof __savedScripts[__ruiId] === 'string') __userApiScripts[__ruiId] = __savedScripts[__ruiId];
      }
    } else if (ENABLE_BUILTIN_SOURCE && BUILTIN_SOURCE_SCRIPT) {
      var builtin = __importUserApiScript(BUILTIN_SOURCE_SCRIPT);
      __builtinApiId = builtin.apiInfo.id;
    }
  } catch (e) { console.error('音源初始化失败', e); }
  // 自渲染没有主进程配置存储：用内存表模拟 appSetting，启动时从快照恢复。
  var __localAppSetting = { 'common.langId': null, 'common.isAgreePact': true };
  if (__persistedState && __persistedState.appSetting && typeof __persistedState.appSetting === 'object') {
    for (var __ask in __persistedState.appSetting) {
      if (Object.prototype.hasOwnProperty.call(__persistedState.appSetting, __ask)) {
        __localAppSetting[__ask] = __persistedState.appSetting[__ask];
      }
    }
  }
  if (__builtinApiId) __localAppSetting['common.apiSource'] = __builtinApiId;
  if (__restoredApi) {
    // 旧快照的 apiSource 可能指向已删除的源：退回第一个可用源。
    var __srcId = __localAppSetting['common.apiSource'];
    var __srcFound = false;
    for (var __sfi = 0; __sfi < __userApiList.length; __sfi++) {
      if (String(__userApiList[__sfi].id) === String(__srcId)) { __srcFound = true; break; }
    }
    if (!__srcFound && __userApiList.length) __localAppSetting['common.apiSource'] = __userApiList[0].id;
  }
  // get_data/save_data 存储（Electron 主进程 store(DATA) 的等价物），启动时从快照恢复。
  var __dataStore = Object.create(null);
  if (__persistedState && __persistedState.data && typeof __persistedState.data === 'object') {
    for (var __dk in __persistedState.data) {
      if (Object.prototype.hasOwnProperty.call(__persistedState.data, __dk)) {
        __dataStore[__dk] = __persistedState.data[__dk];
      }
    }
  }
  // ipcRenderer：真实返回设置对象（否则 getSetting 拿到链桩，i18n setLanguage 收到函数）。
  var ipcRendererShim = specialChain({
    invoke: function(name, params){
      try {
        var k = String(name);
        var seen = G.__invokeSeen || (G.__invokeSeen = {});
        seen[k] = (seen[k] || 0) + 1;
        if (seen[k] <= 3) console.log('TRACE invoke', k, JSON.stringify(params === undefined ? null : params).slice(0, 120));
      } catch(e) {}
      if (name === 'winMain_fullscreen') {
        __hostWindowOp(params ? 'fullscreen:1' : 'fullscreen:0');
        return Promise.resolve(!!params);
      }
      // 主题：主进程 getAllThemes 返回 { themes, userThemes, dataPath }。
      // 缺这个 mock 时 applyTheme 会落到 chain 代理，切换主题无效果。
      if (name === 'winMain_get_themes' || name === 'get_themes') {
        var themes = [];
        try { themes = JSON.parse(BUILTIN_THEMES); } catch (e) {}
        return Promise.resolve({ themes: themes, userThemes: [], dataPath: '' });
      }
      if (name === 'winMain_save_theme' || name === 'save_theme' ||
          name === 'winMain_remove_theme' || name === 'remove_theme') return Promise.resolve();
      // 自定义源：在线/文件导入后写入内存列表；无 chain 代理避免用户列表/返回值异常。
      if (name === 'winMain_get_user_api_list') return Promise.resolve(__copyUserApiList());
      if (name === 'winMain_import_user_api') {
        try { return Promise.resolve(__importUserApiScript(params)); }
        catch (err) { return Promise.reject(err); }
      }
      if (name === 'winMain_remove_user_api') return Promise.resolve(__removeUserApiScripts(params));
      if (name === 'winMain_user_api_set_allow_update_alert') {
        var alertParams = params || {};
        for (var uai = 0; uai < __userApiList.length; uai++) {
          if (__userApiList[uai].id === alertParams.id) __userApiList[uai].allowShowUpdateAlert = !!alertParams.enable;
        }
        return Promise.resolve();
      }
      // 不喜欢列表：真实主进程返回 Sets。缺这个 mock 时落到 chain() 代理，
      // initDislikeInfo 会把它存进 dislikeInfo.names/musicNames/singerNames，
      // 之后 playNext/playPrev 里 toRaw(chain) 顺着 chain.__v_raw 无限递归
      // （RangeError: Maximum call stack size exceeded）→ 上一首/下一首无效。
      if (name === 'dislike_get_dislike_music_infos') {
        return Promise.resolve({
          musicNames: new Set(),
          singerNames: new Set(),
          names: new Set(),
          rules: ''
        });
      }
      if (name === 'dislike_add_dislike_music_infos' ||
          name === 'dislike_overwrite_dislike_music_infos' ||
          name === 'dislike_clear_dislike_music_infos') {
        return Promise.resolve();
      }
      if (name === 'player_list_music_get') {
        return Promise.resolve(__copyMusicList(__playerLists[String(params)]));
      }
      if (name === 'player_list_music_add') {
        var data = params || {};
        var id = String(data.id || '');
        var target = __playerLists[id] || (__playerLists[id] = []);
        var incoming = Array.isArray(data.musicInfos) ? data.musicInfos : [];
        var known = Object.create(null);
        for (var ki = 0; ki < target.length; ki++) {
          if (target[ki] && target[ki].id != null) known[String(target[ki].id)] = true;
        }
        for (var ai = 0; ai < incoming.length; ai++) {
          var song = incoming[ai];
          var key = song && song.id != null ? String(song.id) : '';
          if (key && known[key]) continue;
          if (key) known[key] = true;
          target.push(song);
        }
        G.__zenithEmitIpc('player_list_music_add', {
          id: id,
          musicInfos: __copyMusicList(incoming),
          addMusicLocationType: data.addMusicLocationType
        });
        return Promise.resolve();
      }
      // 查询歌曲所在列表（ListAddModal 的 checkMusicExist）与是否已存在。
      // 缺 mock 时会落到 chain() 代理：ids.includes(...) 返回链桩（truthy），
      // 导致对话框里所有列表都 isExist=true / disabled（包括「我的收藏」点不动）。
      if (name === 'player_list_music_get_list_ids') {
        var queryId = params != null ? String(params) : '';
        var foundListIds = [];
        for (var lid in __playerLists) {
          if (Object.prototype.hasOwnProperty.call(__playerLists, lid) &&
              __musicContains(__playerLists[lid] || [], queryId)) {
            foundListIds.push(lid);
          }
        }
        return Promise.resolve(foundListIds);
      }
      if (name === 'player_list_music_check_exist') {
        var existParams = params || {};
        var existList = __playerLists[String(existParams.listId || '')] || [];
        return Promise.resolve(__musicContains(existList, existParams.musicInfoId));
      }
      if (name === 'player_list_music_remove') {
        var removeParams = params || {};
        var removeListId = String(removeParams.listId || '');
        var removeIds = Array.isArray(removeParams.ids) ? removeParams.ids : [];
        var removeKeySet = Object.create(null);
        for (var ri = 0; ri < removeIds.length; ri++) removeKeySet[String(removeIds[ri])] = true;
        var removeList = __playerLists[removeListId] || (__playerLists[removeListId] = []);
        var kept = [];
        for (var rj = 0; rj < removeList.length; rj++) {
          var rkey = removeList[rj] && removeList[rj].id != null ? String(removeList[rj].id) : '';
          if (!removeKeySet[rkey]) kept.push(removeList[rj]);
        }
        __playerLists[removeListId] = kept;
        G.__zenithEmitIpc('player_list_music_remove', { listId: removeListId, ids: removeIds });
        return Promise.resolve();
      }
      if (name === 'player_list_music_update') {
        var updates = Array.isArray(params) ? params : [];
        for (var ui = 0; ui < updates.length; ui++) {
          var upd = updates[ui] || {};
          var updListId = String(upd.id || '');
          var updList = __playerLists[updListId] || [];
          var updInfo = upd.musicInfo || {};
          for (var uj = 0; uj < updList.length; uj++) {
            if (updList[uj] && updInfo.id != null && String(updList[uj].id) === String(updInfo.id)) {
              updList[uj] = Object.assign({}, updList[uj], updInfo);
              break;
            }
          }
        }
        G.__zenithEmitIpc('player_list_music_update', updates);
        return Promise.resolve();
      }
      if (name === 'player_list_music_update_position') {
        var posParams = params || {};
        var posListId = String(posParams.listId || '');
        var posIds = Array.isArray(posParams.ids) ? posParams.ids : [];
        var posOrder = Object.create(null);
        for (var pi = 0; pi < posIds.length; pi++) posOrder[String(posIds[pi])] = pi;
        var posList = __playerLists[posListId] || [];
        var posMoved = [];
        var posRest = [];
        for (var pj = 0; pj < posList.length; pj++) {
          var pkey2 = posList[pj] && posList[pj].id != null ? String(posList[pj].id) : '';
          if (Object.prototype.hasOwnProperty.call(posOrder, pkey2)) posMoved.push(posList[pj]);
          else posRest.push(posList[pj]);
        }
        posMoved.sort(function(a, b){
          var ka = a && a.id != null ? String(a.id) : '';
          var kb = b && b.id != null ? String(b.id) : '';
          return posOrder[ka] - posOrder[kb];
        });
        var posAt = typeof posParams.position === 'number'
          ? posParams.position
          : (parseInt(posParams.position, 10) || 0);
        if (posAt < 0) posAt = 0;
        if (posAt > posRest.length) posAt = posRest.length;
        __playerLists[posListId] = posRest.slice(0, posAt).concat(posMoved, posRest.slice(posAt));
        G.__zenithEmitIpc('player_list_music_update_position', {
          listId: posListId,
          position: posAt,
          ids: posIds
        });
        return Promise.resolve();
      }
      if (name === 'player_list_music_clear') {
        var clearIds = Array.isArray(params) ? params : [];
        for (var ci2 = 0; ci2 < clearIds.length; ci2++) {
          __playerLists[String(clearIds[ci2])] = [];
        }
        G.__zenithEmitIpc('player_list_music_clear', clearIds);
        return Promise.resolve();
      }
      if (name === 'player_list_music_move') {
        var moveParams = params || {};
        var fromId = String(moveParams.fromId || '');
        var toId = String(moveParams.toId || '');
        var moving = Array.isArray(moveParams.musicInfos) ? moveParams.musicInfos : [];
        var moveKeySet = Object.create(null);
        for (var mi = 0; mi < moving.length; mi++) {
          if (moving[mi] && moving[mi].id != null) moveKeySet[String(moving[mi].id)] = true;
        }
        var fromList = __playerLists[fromId] || [];
        var fromKept = [];
        for (var mj = 0; mj < fromList.length; mj++) {
          var mk = fromList[mj] && fromList[mj].id != null ? String(fromList[mj].id) : '';
          if (!moveKeySet[mk]) fromKept.push(fromList[mj]);
        }
        __playerLists[fromId] = fromKept;
        var toList = __playerLists[toId] || (__playerLists[toId] = []);
        if (moveParams.addMusicLocationType === 'top') {
          __playerLists[toId] = moving.slice().concat(toList);
        } else {
          var toKept = toList.slice();
          for (var ml = 0; ml < moving.length; ml++) {
            if (moving[ml] && !__musicContains(toKept, moving[ml].id)) toKept.push(moving[ml]);
          }
          __playerLists[toId] = toKept;
        }
        G.__zenithEmitIpc('player_list_music_move', moveParams);
        return Promise.resolve();
      }
      // 覆盖列表歌曲（点「播放」时 setTempList → overwriteListMusics 会调它）。
      // 之前没 mock，落到 chain() 代理：列表没写进去 → playList(TEMP,0) 拿到
      // undefined → handlePlay 里 musicInfo 为空直接 return，表现为「点播放没反应」。
      if (name === 'player_list_music_overwrite' || name === 'list_music_overwrite') {
        var data = params || {};
        var id = String(data.listId || data.id || '');
        var incoming = Array.isArray(data.musicInfos) ? data.musicInfos : [];
        __playerLists[id] = __copyMusicList(incoming);
        G.__zenithEmitIpc('player_list_music_overwrite', {
          listId: id,
          musicInfos: __copyMusicList(incoming)
        });
        return Promise.resolve();
      }
      // 用户列表元数据（我的列表侧栏 / 添加到列表对话框的新建列表）。
      if (name === 'player_list_get') {
        return Promise.resolve(__copyUserLists());
      }
      if (name === 'player_list_add') {
        var addParams = params || {};
        var addInfos = Array.isArray(addParams.listInfos) ? addParams.listInfos : [];
        var addPos = typeof addParams.position === 'number' ? addParams.position : -1;
        for (var ali = 0; ali < addInfos.length; ali++) {
          if (addPos < 0 || addPos >= __playerUserLists.length) __playerUserLists.push(addInfos[ali]);
          else __playerUserLists.splice(addPos + ali, 0, addInfos[ali]);
        }
        G.__zenithEmitIpc('player_list_add', addParams);
        return Promise.resolve();
      }
      if (name === 'player_list_remove') {
        var ulRemoveIds = Array.isArray(params) ? params : [];
        var ulRemoveSet = Object.create(null);
        for (var ulri = 0; ulri < ulRemoveIds.length; ulri++) ulRemoveSet[String(ulRemoveIds[ulri])] = true;
        var ulKept = [];
        for (var uli = 0; uli < __playerUserLists.length; uli++) {
          if (!ulRemoveSet[String(__playerUserLists[uli].id)]) ulKept.push(__playerUserLists[uli]);
        }
        __playerUserLists = ulKept;
        G.__zenithEmitIpc('player_list_remove', ulRemoveIds);
        return Promise.resolve();
      }
      if (name === 'player_list_update') {
        var ulUpdates = Array.isArray(params) ? params : [];
        for (var ului = 0; ului < ulUpdates.length; ului++) {
          var ulUpd = ulUpdates[ului] || {};
          for (var uluj = 0; uluj < __playerUserLists.length; uluj++) {
            if (String(__playerUserLists[uluj].id) === String(ulUpd.id)) {
              Object.assign(__playerUserLists[uluj], ulUpd);
              break;
            }
          }
        }
        G.__zenithEmitIpc('player_list_update', ulUpdates);
        return Promise.resolve();
      }
      if (name === 'player_list_update_position') {
        var ulPos = params || {};
        var ulPosIds = Array.isArray(ulPos.ids) ? ulPos.ids : [];
        var ulPosOrder = Object.create(null);
        for (var ulpi = 0; ulpi < ulPosIds.length; ulpi++) ulPosOrder[String(ulPosIds[ulpi])] = ulpi;
        var ulMoved = [];
        var ulRest = [];
        for (var ulpj = 0; ulpj < __playerUserLists.length; ulpj++) {
          var ulKey = String(__playerUserLists[ulpj].id);
          if (Object.prototype.hasOwnProperty.call(ulPosOrder, ulKey)) ulMoved.push(__playerUserLists[ulpj]);
          else ulRest.push(__playerUserLists[ulpj]);
        }
        ulMoved.sort(function(a, b){ return ulPosOrder[String(a.id)] - ulPosOrder[String(b.id)]; });
        var ulAt = typeof ulPos.position === 'number' ? ulPos.position : (parseInt(ulPos.position, 10) || 0);
        if (ulAt < 0) ulAt = 0;
        if (ulAt > ulRest.length) ulAt = ulRest.length;
        __playerUserLists = ulRest.slice(0, ulAt).concat(ulMoved, ulRest.slice(ulAt));
        G.__zenithEmitIpc('player_list_update_position', ulPos);
        return Promise.resolve();
      }
      if (name === 'winMain_set_user_api' || name === 'winMain_request_user_api_cancel') return Promise.resolve();
      if (name === 'winMain_get_user_api_status') return Promise.resolve({ status: false });
      // URL/歌词/图片缓存：未识别的调用不能返回 chain() 代理。chain 对象为真值，
      // 被 getMusicUrl 当成缓存命中后赋给 audio.src 会转成空串，导致既不去线
      // 上取 URL，也不会触发 lx_audio load（表现为“点播放没反应”）。
      if (name === 'get_music_url' || name === 'winMain_get_music_url') return Promise.resolve(undefined);
      if (name === 'save_music_url' || name === 'clear_music_url' ||
          name === 'winMain_save_music_url' || name === 'winMain_clear_music_url') return Promise.resolve();
      if (name === 'get_music_url_count' || name === 'winMain_get_music_url_count') return Promise.resolve(0);
      if (name === 'get_other_source' || name === 'winMain_get_other_source') return Promise.resolve([]);
      if (name === 'get_other_source_count' || name === 'winMain_get_other_source_count') return Promise.resolve(0);
      if (name === 'save_other_source' || name === 'clear_other_source' ||
          name === 'winMain_save_other_source' || name === 'winMain_clear_other_source') return Promise.resolve();
      if (typeof name === 'string' && /(^|_)get_app_setting$/.test(name)) {
        return Promise.resolve(Object.assign({}, __localAppSetting));
      }
      if (typeof name === 'string' && /(^|_)set_app_setting$/.test(name)) {
        var config = params && typeof params === 'object' ? params : {};
        for (var ci in config) {
          if (Object.prototype.hasOwnProperty.call(config, ci)) __localAppSetting[ci] = config[ci];
        }
        // 主进程 set_app_setting → on_config_change 广播：渲染层 updateSetting 只写
        // IPC 不本地改 appSetting；不回发则设置项（环境混响滑条/勾选等）不更新。
        __emitSettingChanged(Object.assign({}, __localAppSetting));
        return Promise.resolve();
      }
      // 环境参数：返回空 cmdParams（否则 r.cmdParams[...] 拿到链桩）。
      if (name === 'common_get_env_params' || name === 'winMain_get_env_params') return Promise.resolve({ cmdParams: {} });
      // get_data（viewPrevState/playInfo/searchSetting 等）：优先返回快照/已保存值；
      // 未命中返回 undefined，让应用自己走 `?? DEFAULT_SETTING.xxx` 回退
      //（返回带上 url/query 的对象会破坏回退，导致 Search 路由守卫 source/type
      // 为 undefined → 无限重定向）。
      if (typeof name === 'string' && /(^|_)get_data$/.test(name)) {
        try {
          if (String(params) === 'viewPrevState' && __ZEN_VIEW_PREV_RAW) {
            return Promise.resolve(JSON.parse(__ZEN_VIEW_PREV_RAW));
          }
          var dataKey = String(params);
          if (Object.prototype.hasOwnProperty.call(__dataStore, dataKey)) {
            try { return Promise.resolve(JSON.parse(JSON.stringify(__dataStore[dataKey]))); }
            catch (ce) { return Promise.resolve(__dataStore[dataKey]); }
          }
        } catch (e) {}
        return Promise.resolve(undefined);
      }
      return Promise.resolve(chain());
    },
    send: function(name, params){
      var k = String(name);
      if (Object.prototype.hasOwnProperty.call(__windowOps, k)) {
        __hostWindowOp(__windowOps[k]);
      } else if (k === 'winMain_fullscreen') {
        __hostWindowOp(params ? 'fullscreen:1' : 'fullscreen:0');
      } else if (k === 'winMain_set_window_size') {
        // 设置页「窗口尺寸」：逻辑尺寸（DIP/CSS px），同 Electron setBounds。
        var sw = params && Number(params.width);
        var sh = params && Number(params.height);
        if (sw > 0 && sh > 0) __hostWindowOp('set_window_size:' + Math.round(sw) + 'x' + Math.round(sh));
      } else if (k === 'winMain_save_data' || k === 'save_data') {
        // save_data（viewPrevState/playInfo/searchHistoryList/...）写入状态存储，
        // 关闭时随快照落盘，下次启动恢复。
        var __sd = params && typeof params === 'object' ? params : {};
        if (__sd.path != null) __dataStore[String(__sd.path)] = __sd.data;
      }
    }, sendSync: function(){ return undefined; },
    on: function(name, fn){ return __ipcOn(name, fn, false); },
    once: function(name, fn){ return __ipcOn(name, fn, true); },
    off: function(name, fn){ return __ipcOff(name, fn); },
    removeListener: function(name, fn){ return __ipcOff(name, fn); },
    removeAllListeners: function(name){ return __ipcRemoveAll(name); }
  });
  // electron.clipboard：通过宿主 `lx_clipboard` 桥（wl-paste / wl-copy）同步读写系统剪贴板。
  var clipboard = {
    writeText: function(text) {
      try {
        if (typeof globalThis.__zenithHostInvoke === 'function') {
          globalThis.__zenithHostInvoke(
            'lx_clipboard',
            'w' + String(text === undefined || text === null ? '' : text)
          );
        }
      } catch (e) {}
    },
    readText: function() {
      try {
        if (typeof globalThis.__zenithHostInvoke === 'function') {
          var raw = String(globalThis.__zenithHostInvoke('lx_clipboard', 'r'));
          var parsed = JSON.parse(raw);
          if (parsed && parsed.ok && typeof parsed.value === 'string') return parsed.value;
        }
      } catch (e) {}
      return '';
    },
    clear: function() { this.writeText(''); }
  };
  // electron.shell：只实现 openExternal；交给宿主 `lx_window` 的 `open_url:` 分支用 xdg-open 打开。
  var shell = {
    openExternal: function(url) {
      url = String(url === undefined || url === null ? '' : url);
      if (!/^https?:\/\//.test(url)) return Promise.reject(new Error('仅支持 http(s) 链接'));
      try {
        if (typeof globalThis.__zenithHostInvoke === 'function') {
          globalThis.__zenithHostInvoke('lx_window', 'open_url:' + url);
        }
      } catch (e) {}
      return Promise.resolve();
    }
  };
  // electron 也用链 Proxy：真实代码可能取任意 API（nativeTheme/session/powerSaveBlocker…）。
  var electron = specialChain({ ipcRenderer: ipcRendererShim, clipboard: clipboard, shell: shell });
  var mods = {
    electron: electron, crypto: chain(), fs: chain(), os: chain(), path: chain(),
    zlib: chain(), http: chain(), https: chain(), net: chain(), dns: chain(),
    assert: chain(), buffer: chain(), events: chain(), querystring: chain(),
    child_process: chain(), stream: chain(), string_decoder: chain(), tls: chain(),
    url: chain(), util: chain()
  };
  G.require = function(name){
    name = String(name).replace(/^node:/, '');
    return Object.prototype.hasOwnProperty.call(mods, name) ? mods[name] : chain();
  };
  G.process = {
    env: {}, platform: 'linux', arch: 'x64',
    versions: { node: '20.0.0', electron: '43.0.0' }, argv: [],
    on: function(){ return G.process; }, off: function(){ return G.process; },
    once: function(){ return G.process; }, emit: function(){ return false; },
    removeAllListeners: function(){ return G.process; }, cwd: function(){ return '/'; },
    nextTick: function(fn){ if (typeof fn === 'function') fn(); }
  };
  // Buffer 也要是 Proxy 链：真实代码大量用 Buffer.from/Buffer.isBuffer/Buffer.alloc。
  G.Buffer = chain();
  // Worker stub：lx-music 的 worker 是 DB 服务，对 UI 启动非必需。
  G.Worker = function(){ return chain(); };
  G.SharedWorker = function(){ return chain(); };
  G.__dirname = '/'; G.__filename = '/renderer.js';
  // webpack 产物末尾：module.exports = ...
  try { G.module = { exports: {} }; G.exports = G.module.exports; } catch(e) {}
  // 取证：容错 Object.assign——跳过只读属性赋值（electron-log 等库会给只读全局
  // 做 Object.assign，导致 'no setter for property'）。出错时逐属性赋值并跳过失败项。
  try {
    var _assign = Object.assign;
    Object.assign = function(target){
      try { return _assign.apply(this, arguments); }
      catch(e) {
        for (var i = 1; i < arguments.length; i++) {
          var src = arguments[i];
          if (!src) continue;
          for (var k in src) {
            try { target[k] = src[k]; } catch(_) {}
          }
        }
        return target;
      }
    };
  } catch(e) {}
  // navigator.mediaDevices：zenith shim 未提供，播放器设备监听会读。
  try {
    if (!navigator.mediaDevices) {
      var md = {
        addEventListener: function(){}, removeEventListener: function(){},
        enumerateDevices: function(){ return Promise.resolve([{kind:'audiooutput', deviceId:'default', label:'Default', groupId:'default'}]); },
        getUserMedia: function(){ return Promise.reject(new Error('getUserMedia not supported')); }
      };
      try { Object.defineProperty(navigator, 'mediaDevices', {value: md, writable: true, configurable: true}); }
      catch(e) { navigator.mediaDevices = md; }
    }
  } catch(e) {}
  // navigator.mediaSession + MediaMetadata：播放器媒体控制接口（shim 未提供）。
  try {
    if (!navigator.mediaSession) {
      var ms = {
        metadata: null, playbackState: 'none',
        setActionHandler: function(){}, setPositionState: function(){},
        setMicrophoneActive: function(){}
      };
      try { Object.defineProperty(navigator, 'mediaSession', {value: ms, writable: true, configurable: true}); }
      catch(e) { navigator.mediaSession = ms; }
    }
  } catch(e) {}
  if (!G.MediaMetadata) {
    G.MediaMetadata = function(init){ try { Object.assign(this, init || {}); } catch(e) {} };
  }
  // DOM shim 缺陷补丁：DocumentFragment.appendChild 未把节点从原 Rust 父节点摘除，
  // 导致 Vue insertStaticContent 的 svg 分支 `for (; e.firstChild;) frag.appendChild(e.firstChild)`
  // 死循环（svg 永远还有 firstChild）。
  (function(){
    try {
      if (typeof DocumentFragment !== 'function') return;
      var zn = globalThis.__zenithDom;
      var orig = DocumentFragment.prototype.appendChild;
      DocumentFragment.prototype.appendChild = function(child){
        if (!child) return orig.call(this, child);
        try {
          var fp = child.__fragmentParent;
          if (fp && fp !== this && fp.__children) {
            var idx = fp.__children.indexOf(child);
            if (idx >= 0) fp.__children.splice(idx, 1);
          }
          if (typeof child.__id === 'number' && child.__id >= 0 && zn) {
            var p = zn.parent(child.__id);
            if (p >= 0) zn.removeChild(p, child.__id);
          }
        } catch(e) {}
        return orig.call(this, child);
      };
    } catch(e) {}
  })();
  // 捕获启动错误，供诊断读取。
  G.__pocErrors = [];
  G.addEventListener('error', function(e){
    var msg = String(e.message || e.error) + ' @ ' + (e.filename||'') + ':' + (e.lineno||0);
    try { G.__pocErrors.push(msg); } catch(_) {}
    try { console.error('[poc-error]', msg); } catch(_) {}
  }, true);
  G.addEventListener('unhandledrejection', function(e){
    var msg = 'reject: ' + String(e.reason && (e.reason.stack || e.reason.message) || e.reason);
    try { G.__pocErrors.push(msg); } catch(_) {}
    try { console.error('[poc-reject]', msg.slice(0,300)); } catch(_) {}
  });
  // 状态快照生成：宿主关闭前调用，汇总持久化所需的前端状态为 JSON 可序列化对象。
  G.__zenithBuildStateSnapshot = function(){
    var clone = function(value){
      try { return value === undefined ? undefined : JSON.parse(JSON.stringify(value)); }
      catch (e) { return value; }
    };
    var data = {};
    for (var dk in __dataStore) {
      if (Object.prototype.hasOwnProperty.call(__dataStore, dk)) data[dk] = clone(__dataStore[dk]);
    }
    // 叠加实时播放信息：即使 2s 节流的 savePlayInfo 尚未触发也能恢复当前歌曲。
    try {
      var lx = G.lxData || {};
      var pmi = lx.playMusicInfo;
      var pi = lx.playInfo;
      if (pmi && pi && !pmi.isTempPlay && pmi.listId != null &&
          typeof pi.playIndex === 'number' && pi.playIndex >= 0) {
        var prev = data.playInfo && typeof data.playInfo === 'object' ? data.playInfo : {};
        var same = String(prev.listId) === String(pmi.listId) && prev.index === pi.playIndex;
        data.playInfo = {
          listId: pmi.listId,
          index: pi.playIndex,
          time: same && typeof prev.time === 'number' ? prev.time : 0,
          maxTime: same && typeof prev.maxTime === 'number' ? prev.maxTime : 0
        };
      }
    } catch (e) {}
    var appSetting = {};
    for (var ak in __localAppSetting) {
      if (Object.prototype.hasOwnProperty.call(__localAppSetting, ak)) appSetting[ak] = clone(__localAppSetting[ak]);
    }
    var playerLists = {};
    for (var pl in __playerLists) {
      if (Object.prototype.hasOwnProperty.call(__playerLists, pl)) playerLists[pl] = clone(__playerLists[pl]);
    }
    var userApiScripts = {};
    for (var usk in __userApiScripts) {
      if (Object.prototype.hasOwnProperty.call(__userApiScripts, usk)) {
        userApiScripts[usk] = String(__userApiScripts[usk]);
      }
    }
    return {
      version: 1,
      appSetting: appSetting,
      data: data,
      playerLists: playerLists,
      playerUserLists: clone(__playerUserLists) || [],
      userApiList: __copyUserApiList(),
      userApiScripts: userApiScripts
    };
  };
  // lx-music 的 `app_event`/`key_event` 共用同一个 Event 类（模块内），它的
  // `emit()` 没有 try/catch：任意一个 listener 抛错，后面所有 listener 全部被跳过。
  // 这会直接导致播放器状态与 UI 不同步（如 usePlayStatus 先发 host status、
  // usePlayer.setPlayStatus 后写 isPlay，前者抛错后 isPlay 永远不变）。
  // 这里在赋值时给原型上的 `emit` 包一层 per-listener try/catch。
  (function(){
    try {
      var EVENT_HUB_NAMES = ['app_event', 'key_event'];
      function patchEmit(hub){
        if (!hub) return;
        var proto = Object.getPrototypeOf(hub);
        if (!proto || typeof proto.emit !== 'function' || proto.__zenithEmitPatched) return;
        proto.__zenithEmitPatched = true;
        proto.emit = function(eventName){
          var args = Array.prototype.slice.call(arguments, 1);
          var map = this.listeners;
          var list = map && typeof map.get === 'function' ? map.get(eventName) : null;
          if (!list || !list.length) return;
          var snapshot = list.slice();
          for (var i = 0; i < snapshot.length; i++) {
            var fn = snapshot[i];
            if (list.indexOf(fn) < 0) continue;
            try {
              fn.apply(this, args);
            } catch (e) {
              try {
                console.error('[zenith-runtime] app_event ' + String(eventName) + ':',
                  String(e && (e.stack || e.message || e)));
              } catch (_) {}
            }
          }
        };
      }
      EVENT_HUB_NAMES.forEach(function(name){
        try {
          var value;
          Object.defineProperty(G, name, {
            configurable: true,
            enumerable: true,
            get: function(){ return value; },
            set: function(v){ patchEmit(v); value = v; }
          });
        } catch (e) {}
      });
    } catch (e) {}
  })();
})();
