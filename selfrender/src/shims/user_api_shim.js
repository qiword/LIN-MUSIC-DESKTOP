// lx-music 自定义源渲染侧桥（由 selfrender boot 在 REAL_SHIM/NODE_SHIM 后注入）。
//
// 等价 Electron 版的：
//   - `src-ui/main/modules/winMain/rendererEvent/userApi.ts`（IPC 请求/状态队列）；
//   - `src-ui/main/modules/userApi/*`（隐藏窗口生命周期与状态事件）；
//   - `src-ui/renderer/utils/ipc.ts` 里的 `ipcRenderer.on/once/off` 事件分发。
//
// 主渲染层（zenith QuickJS）已由 REAL_SHIM 维护 userApi 列表/脚本与
// `winMain_import_user_api`/`get_user_api_list`/`remove_user_api`；本文件把
// `ipcRenderer` 补齐事件系统，并通过 `__zenithHostInvoke("lx_user_api", ...)` 与
// Rust `UserApiHost`（Node 子进程沙箱）交换 `init/response/exit` 事件。
(function () {
  "use strict";
  var G = globalThis;
  if (typeof G.require !== "function") return;
  var electron;
  try {
    electron = G.require("electron");
  } catch (e) {
    return;
  }
  var ipc = electron && electron.ipcRenderer;
  if (!ipc) return;

  var origInvoke = ipc.invoke;
  var origSend = ipc.send;
  var listeners = Object.create(null);
  var pendingRequests = Object.create(null);
  var pendingCount = 0;
  var currentApiId = null;
  var currentInfo = null;
  var active = false;
  var pollTimer = null;
  var lastStatus = { status: true };

  // -------------------------------------------------------------------------
  // 事件系统（对齐 Electron ipcRenderer 的 EventEmitter 子集）
  // -------------------------------------------------------------------------
  function listenerList(name) {
    var key = String(name);
    var list = listeners[key];
    if (!list) {
      list = [];
      listeners[key] = list;
    }
    return list;
  }

  function addListener(name, fn, once) {
    if (typeof fn !== "function") return ipc;
    listenerList(name).push({ fn: fn, once: !!once });
    return ipc;
  }

  function removeListenerEntry(name, entry) {
    var list = listeners[String(name)];
    if (!list) return;
    var index = list.indexOf(entry);
    if (index >= 0) list.splice(index, 1);
  }

  function removeListener(name, fn) {
    var list = listeners[String(name)];
    if (!list) return ipc;
    for (var i = list.length - 1; i >= 0; i--) {
      if (list[i].fn === fn || list[i].fn.listener === fn) {
        list.splice(i, 1);
        break;
      }
    }
    return ipc;
  }

  function removeAllListeners(name) {
    if (arguments.length === 0 || name === undefined) {
      listeners = Object.create(null);
    } else {
      delete listeners[String(name)];
    }
    return ipc;
  }

  function makeIpcEvent(name) {
    return {
      type: String(name),
      sender: null,
      ports: [],
      preventDefault: function () {},
      stopPropagation: function () {},
    };
  }

  function emitIpc(name, params) {
    var key = String(name);
    if (key === "winMain_user_api_status") {
    }
    if (key === "winMain_user_api_status") {
    }
    var list = listeners[key];
    if (!list || list.length === 0) return false;
    var snapshot = list.slice();
    for (var i = 0; i < snapshot.length; i++) {
      var entry = snapshot[i];
      if (entry.once) removeListenerEntry(key, entry);
      var listNow = listeners[key];
      if (entry.once || (listNow && listNow.indexOf(entry) >= 0)) {
        try {
          entry.fn.call(ipc, makeIpcEvent(key), params);
        } catch (err) {
          try {
            console.error("ipcRenderer listener error", key, err);
          } catch (_) {}
        }
      }
    }
    return true;
  }
  // 让 REAL_SHIM 的 player_list_music_add 等宿主回放事件能到达这里的监听表。
  try { G.__zenithEmitIpc = emitIpc; } catch (_) {}

  ipc.on = function (name, fn) {
    return addListener(name, fn, false);
  };
  ipc.addListener = ipc.on;
  ipc.once = function (name, fn) {
    return addListener(name, fn, true);
  };
  ipc.off = removeListener;
  ipc.removeListener = removeListener;
  ipc.removeAllListeners = removeAllListeners;
  ipc.listeners = function (name) {
    var list = listeners[String(name)] || [];
    return list.map(function (entry) {
      return entry.fn;
    });
  };
  ipc.listenerCount = function (name) {
    var list = listeners[String(name)];
    return list ? list.length : 0;
  };

  // -------------------------------------------------------------------------
  // 宿主桥（Rust UserApiHost）
  // -------------------------------------------------------------------------
  function hostCall(payload) {
    if (typeof G.__zenithHostInvoke !== "function") {
      return { __error: "宿主用户源桥不可用" };
    }
    try {
      var raw = String(G.__zenithHostInvoke("lx_user_api", JSON.stringify(payload)));
      var out = JSON.parse(raw);
      if (!out || !out.ok) {
        return { __error: String((out && out.error) || "用户源宿主调用失败") };
      }
      return out.value || {};
    } catch (err) {
      return { __error: String((err && err.message) || err) };
    }
  }

  function copyInfo(info) {
    var out = {};
    if (!info || typeof info !== "object") return out;
    for (var key in info) {
      if (Object.prototype.hasOwnProperty.call(info, key)) out[key] = info[key];
    }
    return out;
  }

  function copyStatus(status) {
    if (!status || typeof status !== "object") return { status: false };
    var out = { status: !!status.status };
    if (status.message !== undefined) out.message = status.message;
    if (status.apiInfo && typeof status.apiInfo === "object") {
      var info = copyInfo(status.apiInfo);
      if (status.apiInfo.sources) info.sources = status.apiInfo.sources;
      out.apiInfo = info;
    }
    return out;
  }

  function hasPending() {
    for (var key in pendingRequests) {
      if (Object.prototype.hasOwnProperty.call(pendingRequests, key)) return true;
    }
    return false;
  }

  function ensurePoll() {
    if (pollTimer !== null) return;
    pollTimer = setInterval(pollHost, 50);
  }

  function maybeStopPoll() {
    if (active || hasPending()) return;
    if (pollTimer !== null) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  }

  function rejectPending(message) {
    var keys = Object.keys(pendingRequests);
    for (var i = 0; i < keys.length; i++) {
      var key = keys[i];
      var pending = pendingRequests[key];
      if (!pending) continue;
      delete pendingRequests[key];
      pendingCount = Math.max(0, pendingCount - 1);
      if (pending.timer) clearTimeout(pending.timer);
      try {
        pending.reject(new Error(String(message || "Request failed")));
      } catch (_) {}
    }
  }

  function resolvePending(key, status, result, message) {
    var pending = pendingRequests[key];
    if (!pending) return;
    delete pendingRequests[key];
    pendingCount = Math.max(0, pendingCount - 1);
    if (pending.timer) clearTimeout(pending.timer);
    if (status) {
      try {
        pending.resolve(result);
      } catch (_) {}
    } else {
      try {
        pending.reject(new Error(String(message || "Request failed")));
      } catch (_) {}
    }
  }

  function scheduleStatusEmits(status) {
    lastStatus = copyStatus(status);
    setTimeout(function () {
      emitIpc("winMain_user_api_status", copyStatus(status));
    }, 0);
  }

  function stopActive(silent) {
    rejectPending("source changed");
    if (active || currentApiId !== null) {
      hostCall({ cmd: "stop" });
    }
    active = false;
    currentApiId = null;
    currentInfo = null;
    if (!silent) maybeStopPoll();
    else maybeStopPoll();
  }

  function handleHostEvent(ev) {
    if (!ev || typeof ev !== "object") return;
    if (ev.type === "init") {
      if (ev.status) {
        active = true;
        var info = currentInfo ? copyInfo(currentInfo) : {};
        info.sources = ev.sources || {};
        lastStatus = { status: true, apiInfo: info };
        emitIpc("winMain_user_api_status", copyStatus(lastStatus));
      } else {
        active = false;
        hostCall({ cmd: "stop" });
        lastStatus = {
          status: false,
          message: String(ev.message || "自定义源初始化失败"),
          apiInfo: currentInfo ? copyInfo(currentInfo) : undefined,
        };
        emitIpc("winMain_user_api_status", copyStatus(lastStatus));
        rejectPending(lastStatus.message);
        maybeStopPoll();
      }
      return;
    }
    if (ev.type === "response") {
      resolvePending(ev.requestKey, !!ev.status, ev.result, ev.message);
      maybeStopPoll();
      return;
    }
    if (ev.type === "exit") {
      var message = String(ev.message || "自定义源进程已退出");
      active = false;
      lastStatus = {
        status: false,
        message: message,
        apiInfo: currentInfo ? copyInfo(currentInfo) : undefined,
      };
      emitIpc("winMain_user_api_status", copyStatus(lastStatus));
      rejectPending(message);
      maybeStopPoll();
      return;
    }
    if (ev.type === "updateAlert") {
      emitIpc("winMain_user_api_show_update_alert", {
        name: currentInfo ? currentInfo.name : "",
        description: currentInfo ? currentInfo.description : "",
        log: String(ev.log || ""),
        updateUrl: ev.updateUrl,
      });
    }
  }

  function pollHost() {
    if (!active && !hasPending()) {
      maybeStopPoll();
      return;
    }
    var result = hostCall({ cmd: "poll" });
    if (result.__error) return;
    var events = result.events;
    if (Array.isArray(events)) {
      for (var i = 0; i < events.length; i++) handleHostEvent(events[i]);
    }
    maybeStopPoll();
  }

  // -------------------------------------------------------------------------
  // IPC 方法包装
  // -------------------------------------------------------------------------
  function setUserApi(params) {
    var apiId = String(params === undefined || params === null ? "" : params);
    if (!/^user_api/.test(apiId)) {
      // 内置/空源：真实版本无内置源，停止运行中的自定义源即可。
      stopActive();
      return Promise.resolve();
    }
    var state = G.__zenithUserApiHost;
    var info = null;
    var script = null;
    try {
      if (state) {
        info = state.findInfo(apiId);
        script = state.getScript(apiId);
      }
    } catch (err) {}
    rejectPending("source changed");
    active = false;
    currentApiId = apiId;
    currentInfo = info ? copyInfo(info) : null;
    if (!info || !script) {
      active = false;
      hostCall({ cmd: "stop" });
      lastStatus = {
        status: false,
        message: "自定义源脚本不存在",
        apiInfo: currentInfo || { id: apiId },
      };
      scheduleStatusEmits(lastStatus);
      return Promise.resolve();
    }
    lastStatus = {
      status: false,
      message: "initing",
      apiInfo: copyInfo(currentInfo),
    };
    // 先通知宿主加载；事件经 pollHost 异步回传。
    var result = hostCall({
      cmd: "load",
      id: apiId,
      info: currentInfo,
      script: String(script),
    });
    if (result.__error) {
      lastStatus = {
        status: false,
        message: String(result.__error),
        apiInfo: copyInfo(currentInfo),
      };
      scheduleStatusEmits(lastStatus);
      return Promise.resolve();
    }
    active = true;
    ensurePoll();
    return Promise.resolve();
  }

  function requestUserApi(params) {
    var req = params || {};
    var key =
      req.requestKey !== undefined && req.requestKey !== null
        ? String(req.requestKey)
        : "request__" + Date.now() + "_" + Math.random().toString().substring(2);
    return new Promise(function (resolve, reject) {
      if (!active) {
        reject(new Error("user api is not load"));
        return;
      }
      if (pendingRequests[key]) {
        resolvePending(key, false, null, "request replaced");
      }
      var timer = setTimeout(function () {
        if (pendingRequests[key]) {
          resolvePending(key, false, null, "请求自定义源超时");
          maybeStopPoll();
        }
      }, 20000);
      pendingRequests[key] = {
        resolve: resolve,
        reject: reject,
        timer: timer,
      };
      pendingCount += 1;
      var result = hostCall({
        cmd: "request",
        requestKey: key,
        data: req.data,
      });
      if (result.__error) {
        resolvePending(key, false, null, result.__error);
        return;
      }
      ensurePoll();
    });
  }

  function cancelRequest(key) {
    resolvePending(String(key), false, null, "Cancel request");
    maybeStopPoll();
  }

  ipc.invoke = function (name, params) {
    var key = String(name);
    if (key === "winMain_set_user_api") return setUserApi(params);
    if (key === "winMain_request_user_api") return requestUserApi(params);
    if (key === "winMain_request_user_api_cancel") {
      cancelRequest(params);
      return Promise.resolve();
    }
    if (key === "winMain_get_user_api_status") {
      return Promise.resolve(copyStatus(lastStatus));
    }
    if (key === "winMain_remove_user_api") {
      var ids = Array.isArray(params) ? params.slice() : [];
      return Promise.resolve(origInvoke.call(ipc, name, params)).then(function (list) {
        if (currentApiId !== null && ids.indexOf(currentApiId) >= 0) stopActive();
        return list;
      });
    }
    return origInvoke.call(ipc, name, params);
  };

  ipc.send = function (name, params) {
    var key = String(name);
    if (key === "winMain_request_user_api_cancel") {
      cancelRequest(params);
      return;
    }
    return origSend.call(ipc, name, params);
  };

  try {
    Object.defineProperty(G, "__zenithUserApiShimReady", {
      value: true,
      configurable: true,
    });
  } catch (_) {}
})();
