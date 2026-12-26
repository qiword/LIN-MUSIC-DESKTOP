// lx-music 渲染层 `window.lx.worker.main` 的自渲染替换层。
//
// Electron 版里 `window.lx.worker.main` 是 webpack Worker + Comlink 包装
// （`src-ui/renderer/worker/main/*`）。自渲染没有 Worker 线程（`G.Worker` 是
// chain 桩），这些调用此前全部拿到链桩。这里把 `window.lx.worker.main`
// 替换成“每个方法转 `__zenithHostInvoke("worker_main", ...)`”的桥：
//
//   window.lx.worker.main.langS2t(b64)  →  Promise<base64 结果>
//
// 与 Comlink 的调用约定一致（都返回 Promise），调用处无需改动。
// 纯计算与文件 IO 在 Rust `worker_host.rs` 里实现。
(function () {
  "use strict";
  var G = globalThis;
  if (typeof G.__zenithHostInvoke !== "function") return;

  // 只桥接 worker.main 已实现的方法；其余名称仍返回 Promise（与 Comlink 一致），
  // 但会在宿主侧报“未知 worker.main 方法”，避免静默拿到链桩真值。
  var METHODS = [
    "langS2t",
    "filterMusicList",
    "sortListMusicInfo",
    "filterDuplicateMusic",
    "searchListMusic",
    "createSortedList",
    "createLocalMusicInfos",
    "exportPlayListToText",
    "exportPlayListToCSV",
    "getMusicFilePic",
    "getMusicFileLyric",
    "readLxConfigFile",
    "saveLxConfigFile",
    "saveStrToFile",
  ];

  // 异步回派：宿主对走 Node 子进程的方法（createLocalMusicInfos /
  // getMusicFilePic / getMusicFileLyric）立即返回 `{async: id}`，结果随后以
  // `worker_main` 事件（`__zenithDeliverEvent`）携带 `{id, ok, value|error}` 回来。
  var pendingAsync = Object.create(null);

  function installDeliverListener() {
    var prev = G.__zenithDeliverEvent;
    G.__zenithDeliverEvent = function (name, payload) {
      if (name === "worker_main") {
        if (typeof payload === "string") {
          try { payload = JSON.parse(payload); } catch (_) { payload = null; }
        }
        if (payload && typeof payload === "object") {
          var entry = pendingAsync[payload.id];
          if (entry) {
            delete pendingAsync[payload.id];
            if (payload.ok) {
              try { entry.resolve(payload.value); } catch (_) {}
            } else {
              try { entry.reject(new Error(String(payload.error || "worker_main 调用失败"))); } catch (_) {}
            }
            return;
          }
        }
      }
      if (typeof prev === "function") return prev.apply(this, arguments);
    };
  }
  installDeliverListener();

  function callHost(method, args) {
    return new Promise(function (resolve, reject) {
      var raw;
      try {
        raw = String(
          G.__zenithHostInvoke(
            "worker_main",
            JSON.stringify({ method: method, args: args })
          )
        );
      } catch (error) {
        reject(error);
        return;
      }
      var wrapped;
      try {
        wrapped = JSON.parse(raw);
      } catch (error) {
        reject(new Error("worker_main 宿主返回格式错误"));
        return;
      }
      if (!wrapped || !wrapped.ok) {
        reject(new Error(String((wrapped && wrapped.error) || "worker_main 调用失败")));
        return;
      }
      var value = wrapped.value;
      if (value && typeof value === "object" && typeof value.async === "number") {
        pendingAsync[value.async] = { resolve: resolve, reject: reject };
        return;
      }
      resolve(value);
    });
  }

  function makeMainProxy() {
    var proxy = {};
    for (var i = 0; i < METHODS.length; i++) {
      (function (method) {
        proxy[method] = function () {
          return callHost(method, Array.prototype.slice.call(arguments));
        };
      })(METHODS[i]);
    }
    return proxy;
  }

  // 替换 `window.lx.worker.main`：renderer 里 `window.lx = {...}` 在启动时执行，
  // 我们延迟到首次访问 `worker.main` 时替换（不依赖执行顺序）。
  function install() {
    var lx = G.lx;
    if (!lx) return false;
    if (!lx.worker || typeof lx.worker !== "object") lx.worker = {};
    var main = makeMainProxy();
    var worker = lx.worker;
    try {
      // 如果已有 worker.main（Comlink wrap 的远程代理），直接覆盖。
      worker.main = main;
    } catch (e) {
      return false;
    }
    return true;
  }

  // 立即尝试；失败则在 tick 里重试（renderer 的 `window.lx = {}` 可能晚于本脚本）。
  if (!install()) {
    var tries = 0;
    var timer = setInterval(function () {
      if (install() || ++tries > 100) clearInterval(timer);
    }, 50);
  }
})();
