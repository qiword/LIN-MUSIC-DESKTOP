//! 浏览器环境 shim：`window`/`console`/定时器（虚拟时钟）/`localStorage`/
//! `navigator`/`location`/`history`/`performance`/`matchMedia`/`fetch` 占位等。
(function () {
  "use strict";
  const zn = globalThis.__zenithDom;
  const domRuntime = globalThis.__zenithDomRuntime;
  const reportError = domRuntime.reportError;

  const windowObject = globalThis;
  windowObject.window = windowObject;
  windowObject.self = windowObject;
  windowObject.top = windowObject;
  windowObject.parent = windowObject;
  windowObject.frames = windowObject;

  // ---------------------------------------------------------------------------
  // console
  // ---------------------------------------------------------------------------
  function formatArg(value) {
    if (typeof value === "string") return value;
    if (value === null) return "null";
    if (value === undefined) return "undefined";
    if (typeof value === "function") return "[Function " + (value.name || "anonymous") + "]";
    if (value instanceof Error) {
      const message = typeof value.message === "string" ? value.message : "";
      const stack = typeof value.stack === "string" ? value.stack : "";
      return (message ? String(value.name || "Error") + ": " + message : String(value)) + (stack ? "\n" + stack : "");
    }
    if (typeof value === "object") {
      try {
        const json = JSON.stringify(value);
        if (json !== undefined) return json;
      } catch (_) {}
      return Object.prototype.toString.call(value);
    }
    return String(value);
  }
  function emitLog(level, args) {
    let text = "";
    try {
      text = Array.prototype.map.call(args, formatArg).join(" ");
    } catch (_) {
      text = "[unprintable]";
    }
    if (text.length > 8000) text = text.slice(0, 8000) + "…";
    try {
      zn.log("[" + level + "] " + text);
    } catch (_) {}
  }
  const consoleObject = {
    log: function () {
      emitLog("log", arguments);
    },
    info: function () {
      emitLog("info", arguments);
    },
    warn: function () {
      emitLog("warn", arguments);
    },
    error: function () {
      emitLog("error", arguments);
    },
    debug: function () {
      emitLog("debug", arguments);
    },
    trace: function () {
      emitLog("trace", arguments);
    },
    dir: function (value) {
      emitLog("dir", [value]);
    },
    table: function (value) {
      emitLog("table", [value]);
    },
    group: function () {
      emitLog("group", arguments);
    },
    groupCollapsed: function () {
      emitLog("group", arguments);
    },
    groupEnd: function () {},
    time: function () {},
    timeEnd: function () {},
    timeLog: function () {},
    count: function () {},
    countReset: function () {},
    assert: function (condition) {
      if (!condition) emitLog("assert", Array.prototype.slice.call(arguments, 1));
    },
    clear: function () {},
  };
  windowObject.console = consoleObject;

  // ---------------------------------------------------------------------------
  // timers（虚拟时钟）
  // ---------------------------------------------------------------------------
  let clock = 0;
  // Web Animations：所有活动 Animation 的注册表（见下方 Web Animations 段）。
  const activeAnimations = new Set();
  let animationTick = null;
  let hasRunningAnimation = false;
  let nextAnimationDue = Infinity;
  let nextTimerId = 1;
  let nextRafId = 1;
  const timers = new Map();
  const rafs = new Map();

  function scheduleTimer(fn, delay, args, repeat) {
    if (typeof fn === "string") {
      const source = fn;
      fn = function () {
        try {
          (0, eval)(source);
        } catch (error) {
          reportError(error, "timer eval");
        }
      };
    }
    if (typeof fn !== "function") return 0;
    const id = nextTimerId++;
    let ms = Number(delay);
    if (!isFinite(ms) || ms < 0) ms = 0;
    const interval = repeat ? Math.max(1, ms) : 0;
    timers.set(id, {
      fn,
      args: args || [],
      due: clock + ms,
      interval,
    });
    return id;
  }

  function setTimeoutImpl(fn, delay) {
    const args = Array.prototype.slice.call(arguments, 2);
    return scheduleTimer(fn, delay, args, false);
  }
  function setIntervalImpl(fn, delay) {
    const args = Array.prototype.slice.call(arguments, 2);
    return scheduleTimer(fn, delay, args, true);
  }
  function clearTimer(id) {
    timers.delete(Number(id));
  }
  function requestAnimationFrameImpl(fn) {
    if (typeof fn !== "function") return 0;
    const id = nextRafId++;
    const due = Math.ceil((clock + 0.001) / 16) * 16;
    rafs.set(id, { fn, due });
    return id;
  }
  function cancelAnimationFrameImpl(id) {
    rafs.delete(Number(id));
  }
  function requestIdleCallbackImpl(callback) {
    return scheduleTimer(
      function () {
        callback({
          didTimeout: false,
          timeRemaining: function () {
            return 50;
          },
        });
      },
      1,
      [],
      false
    );
  }
  function cancelIdleCallbackImpl(id) {
    timers.delete(Number(id));
  }
  function queueMicrotaskImpl(callback) {
    Promise.resolve().then(function () {
      try {
        callback();
      } catch (error) {
        reportError(error, "queueMicrotask");
      }
    });
  }

  windowObject.setTimeout = setTimeoutImpl;
  windowObject.clearTimeout = clearTimer;
  windowObject.setInterval = setIntervalImpl;
  windowObject.clearInterval = clearTimer;
  windowObject.requestAnimationFrame = requestAnimationFrameImpl;
  windowObject.cancelAnimationFrame = cancelAnimationFrameImpl;
  windowObject.requestIdleCallback = requestIdleCallbackImpl;
  windowObject.cancelIdleCallback = cancelIdleCallbackImpl;
  windowObject.queueMicrotask = queueMicrotaskImpl;

  function advanceStep(target) {
    let bestKind = null;
    let bestId = 0;
    let bestDue = Infinity;
    if (nextAnimationDue <= target && nextAnimationDue < bestDue) {
      bestDue = nextAnimationDue;
      bestKind = "animation";
      bestId = 0;
    }
    for (const entry of timers) {
      const id = entry[0];
      const task = entry[1];
      if (task.due <= target && task.due < bestDue) {
        bestDue = task.due;
        bestKind = "timer";
        bestId = id;
      }
    }
    for (const entry of rafs) {
      const id = entry[0];
      const task = entry[1];
      if (task.due <= target && task.due < bestDue) {
        bestDue = task.due;
        bestKind = "raf";
        bestId = id;
      }
    }
    if (!bestKind) {
      if (target > clock) clock = target;
      return false;
    }
    if (bestDue > clock) clock = bestDue;
    if (bestKind === "animation") {
      if (typeof animationTick === "function") animationTick(clock);
      return true;
    }
    if (bestKind === "timer") {
      const task = timers.get(bestId);
      if (!task) return true;
      if (task.interval > 0) task.due = clock + task.interval;
      else timers.delete(bestId);
      try {
        task.fn.apply(null, task.args);
      } catch (error) {
        reportError(error, "timer");
      }
    } else {
      const task = rafs.get(bestId);
      rafs.delete(bestId);
      try {
        task.fn(clock);
      } catch (error) {
        reportError(error, "requestAnimationFrame");
      }
    }
    return true;
  }

  windowObject.__zenithNow = function () {
    return clock;
  };
  windowObject.__zenithAdvanceStep = advanceStep;
  windowObject.__zenithPendingTasks = function () {
    return timers.size + rafs.size + (hasRunningAnimation ? 1 : 0);
  };
  // 最早到期任务还需多少毫秒（虚拟时间）；无任务返回 -1。
  // 宿主据此精确唤醒（WaitUntil），而不是空闲时满帧自旋。
  windowObject.__zenithNextTaskDue = function () {
    let due = Infinity;
    for (const entry of timers) {
      const task = entry[1];
      if (task.due < due) due = task.due;
    }
    for (const entry of rafs) {
      const task = entry[1];
      if (task.due < due) due = task.due;
    }
    if (nextAnimationDue < due) due = nextAnimationDue;
    if (due === Infinity) return -1;
    return Math.max(0, due - clock);
  };
  // 兼容旧接口：一次推进 `delta` 毫秒（不 drain jobs）。
  windowObject.__zenithAdvanceTime = function (delta) {
    const target = clock + (Number(delta) || 0);
    let guard = 0;
    while (guard++ < 100000 && advanceStep(target)) {}
    if (target > clock) clock = target;
    return clock;
  };

  // ---------------------------------------------------------------------------
  // EventTarget on window
  // ---------------------------------------------------------------------------
  windowObject.__listeners = null;
  Object.defineProperty(windowObject, "addEventListener", {
    configurable: true,
    writable: true,
    value: function (type, listener, options) {
      return EventTarget.prototype.addEventListener.call(windowObject, type, listener, options);
    },
  });
  Object.defineProperty(windowObject, "removeEventListener", {
    configurable: true,
    writable: true,
    value: function (type, listener, options) {
      return EventTarget.prototype.removeEventListener.call(windowObject, type, listener, options);
    },
  });
  Object.defineProperty(windowObject, "dispatchEvent", {
    configurable: true,
    writable: true,
    value: function (event) {
      return domRuntime.dispatchEventOn(windowObject, event);
    },
  });

  // ---------------------------------------------------------------------------
  // localStorage / sessionStorage
  // ---------------------------------------------------------------------------
  function makeStorage(name) {
    const map = new Map();
    const storage = {
      get length() {
        return map.size;
      },
      key(index) {
        const keys = Array.from(map.keys());
        return index >= 0 && index < keys.length ? keys[index] : null;
      },
      getItem(key) {
        const value = map.get(String(key));
        return value === undefined ? null : value;
      },
      setItem(key, value) {
        map.set(String(key), String(value));
      },
      removeItem(key) {
        map.delete(String(key));
      },
      clear() {
        map.clear();
      },
    };
    return new Proxy(storage, {
      get(target, prop) {
        if (typeof prop === "symbol") return target[prop];
        if (prop in target) {
          const value = target[prop];
          return typeof value === "function" ? value.bind(target) : value;
        }
        const value = map.get(String(prop));
        return value === undefined ? undefined : value;
      },
      set(target, prop, value) {
        if (typeof prop === "string") map.set(prop, String(value));
        return true;
      },
      deleteProperty(target, prop) {
        if (typeof prop === "string") map.delete(prop);
        return true;
      },
      has(target, prop) {
        if (prop in target) return true;
        return typeof prop === "string" && map.has(prop);
      },
      ownKeys() {
        return Array.from(map.keys());
      },
      getOwnPropertyDescriptor(target, prop) {
        if (typeof prop === "string" && map.has(prop)) {
          return { enumerable: true, configurable: true, writable: true, value: map.get(prop) };
        }
        return undefined;
      },
    });
  }
  windowObject.localStorage = makeStorage("localStorage");
  windowObject.sessionStorage = makeStorage("sessionStorage");
  // DOM 的 `Storage` 接口构造函数（壳会作为值引用，例如 `FluentOS.Storage`）。
  windowObject.Storage = function Storage() {
    throw new TypeError("Illegal constructor");
  };

  // ---------------------------------------------------------------------------
  // location / history / navigator / screen
  // ---------------------------------------------------------------------------
  const locationObject = {
    href: "app://localhost/index.html",
    protocol: "app:",
    host: "localhost",
    hostname: "localhost",
    port: "",
    origin: "app://localhost",
    pathname: "/index.html",
    search: "",
    hash: "",
    reload: function () {},
    replace: function (url) {
      if (url) this.href = String(url);
    },
    assign: function (url) {
      if (url) this.href = String(url);
    },
    toString: function () {
      return this.href;
    },
  };
  windowObject.location = locationObject;

  // 历史栈：供 vue-router 的 back()/forward() 使用。
  const historyStack = [{ state: null, url: locationObject.href }];
  let historyIndex = 0;
  function syncLocationFromUrl(url) {
    const text = String(url == null ? "" : url);
    locationObject.href = text;
    const hashAt = text.indexOf("#");
    locationObject.hash = hashAt >= 0 ? text.slice(hashAt) : "";
    const queryAt = text.indexOf("?");
    locationObject.search =
      queryAt >= 0 ? text.slice(queryAt, hashAt >= 0 ? hashAt : undefined) : "";
    const pathAt = text.indexOf("//");
    const slashAfter = pathAt >= 0 ? text.indexOf("/", pathAt + 2) : -1;
    locationObject.pathname = slashAfter >= 0 ? text.slice(slashAfter, queryAt >= 0 ? queryAt : hashAt >= 0 ? hashAt : undefined) : text;
  }
  function normalizeHistoryUrl(url) {
    const text = String(url == null ? "" : url);
    // vue-router 的 hash history 可能只传 "#/path" 片段；补上当前 base。
    if (text.charAt(0) === "#") {
      const base = historyStack[historyIndex].url.split("#")[0];
      return base + text;
    }
    return text;
  }
  const historyObject = {
    state: null,
    scrollRestoration: "auto",
    get length() { return historyStack.length; },
    pushState: function (state, _title, url) {
      const next = normalizeHistoryUrl(url);
      // 在历史中段 push 时，丢弃当前位置之后的前进条目（浏览器语义）。
      historyStack.length = historyIndex + 1;
      historyStack.push({ state: state === undefined ? null : state, url: next });
      historyIndex = historyStack.length - 1;
      this.state = historyStack[historyIndex].state;
      syncLocationFromUrl(next);
    },
    replaceState: function (state, _title, url) {
      const next = normalizeHistoryUrl(url);
      const entry = historyStack[historyIndex];
      entry.state = state === undefined ? null : state;
      if (url !== undefined && url !== null && String(url) !== "") entry.url = next;
      this.state = entry.state;
      syncLocationFromUrl(entry.url);
    },
    back: function () { historyObject.go(-1); },
    forward: function () { historyObject.go(1); },
    go: function (delta) {
      const step = typeof delta === "number" ? delta : 0;
      const target = historyIndex + step;
      if (target < 0 || target >= historyStack.length) return;
      historyIndex = target;
      const entry = historyStack[historyIndex];
      historyObject.state = entry.state;
      syncLocationFromUrl(entry.url);
      // 浏览器 back/forward 是异步的：用虚拟时钟下一拍派发 popstate，
      // vue-router 在监听里读 location.hash 并切换视图。
      setTimeout(function () {
        const event = new Event("popstate");
        event.state = entry.state;
        windowObject.dispatchEvent(event);
      }, 0);
    },
  };
  windowObject.history = historyObject;

  const clipboardStub = {
    writeText: function () {
      return Promise.resolve();
    },
    readText: function () {
      return Promise.resolve("");
    },
    write: function () {
      return Promise.resolve();
    },
    read: function () {
      return Promise.resolve([]);
    },
  };
  const navigatorObject = {
    userAgent: "Mozilla/5.0 (X11; Linux x86_64) ZenithRuntime/1.0",
    appName: "ZenithRuntime",
    appVersion: "1.0",
    platform: "Linux x86_64",
    vendor: "",
    language: "zh-CN",
    languages: ["zh-CN", "en"],
    onLine: true,
    hardwareConcurrency: 4,
    deviceMemory: 4,
    maxTouchPoints: 0,
    cookieEnabled: true,
    clipboard: clipboardStub,
    vibrate: function () {
      return true;
    },
    sendBeacon: function () {
      return false;
    },
    registerProtocolHandler: function () {},
    storage: {
      estimate: function () {
        return Promise.resolve({ quota: 1024 * 1024 * 1024, usage: 0 });
      },
      persist: function () {
        return Promise.resolve(false);
      },
      persisted: function () {
        return Promise.resolve(false);
      },
    },
    mediaCapabilities: {
      decodingInfo: function () {
        return Promise.resolve({ supported: false });
      },
    },
  };
  windowObject.navigator = navigatorObject;

  windowObject.innerWidth = 1280;
  windowObject.innerHeight = 720;
  windowObject.outerWidth = 1280;
  windowObject.outerHeight = 720;
  windowObject.devicePixelRatio = 1;
  windowObject.screenWidth = 1280;
  windowObject.screenHeight = 720;
  windowObject.screenX = 0;
  windowObject.screenY = 0;
  windowObject.scrollX = 0;
  windowObject.scrollY = 0;
  windowObject.pageXOffset = 0;
  windowObject.pageYOffset = 0;
  windowObject.screen = {
    width: 1280,
    height: 720,
    availWidth: 1280,
    availHeight: 720,
    availLeft: 0,
    availTop: 0,
    colorDepth: 24,
    pixelDepth: 24,
    orientation: { type: "landscape-primary", angle: 0 },
  };

  // ---------------------------------------------------------------------------
  // Intl shim
  //
  // rquickjs 的 QuickJS 构建不带 ICU/Intl，但页面库会在模块顶层用
  // `new Intl.NumberFormat()` / `new Intl.DateTimeFormat().resolvedOptions()`。
  // 这里提供最小实现：数字格式化带千分位，日期格式化用 resolvedOptions + toLocaleString。
  // ---------------------------------------------------------------------------
  if (typeof globalThis.Intl === "undefined") {
    function groupNumber(text) {
      const parts = String(text).split(".");
      const int = parts[0];
      const fraction = parts.length > 1 ? "." + parts[1] : "";
      const sign = int.startsWith("-") ? "-" : "";
      const digits = sign ? int.slice(1) : int;
      let out = "";
      for (let i = 0; i < digits.length; i++) {
        if (i > 0 && (digits.length - i) % 3 === 0) out += ",";
        out += digits[i];
      }
      return sign + out + fraction;
    }
    function NumberFormatImpl(locale, options) {
      this.resolvedOptions = function () {
        return {
          locale: locale || "en-US",
          numberingSystem: "latn",
          style: (options && options.style) || "decimal",
          minimumIntegerDigits: 1,
          minimumFractionDigits: (options && options.minimumFractionDigits) || 0,
          maximumFractionDigits: (options && options.maximumFractionDigits) || 3,
        };
      };
      this.format = function (value) {
        const n = Number(value);
        if (!Number.isFinite(n)) return n === Infinity ? "∞" : "-∞";
        const opts = options || {};
        if (opts.style === "percent") {
          return groupNumber((n * 100).toFixed(opts.maximumFractionDigits ?? 0)) + "%";
        }
        let text = String(n);
        if (opts.minimumFractionDigits !== undefined || opts.maximumFractionDigits !== undefined) {
          const maxDigits = opts.maximumFractionDigits ?? opts.minimumFractionDigits ?? 0;
          const minDigits = opts.minimumFractionDigits ?? 0;
          text = n.toFixed(Math.min(20, Math.max(minDigits, Math.min(maxDigits, 20))));
        }
        return groupNumber(text);
      };
      this.formatToParts = function (value) {
        return [{ type: "literal", value: this.format(value) }];
      };
    }
    function DateTimeFormatImpl(locale, options) {
      this.resolvedOptions = function () {
        return {
          locale: locale || "en-US",
          calendar: "gregory",
          numberingSystem: "latn",
          timeZone: "UTC",
        };
      };
      this.format = function (date) {
        const d = date instanceof Date ? date : new Date(date === undefined ? Date.now() : date);
        return isNaN(d.getTime()) ? "Invalid Date" : d.toLocaleString();
      };
      this.formatToParts = function (date) {
        return [{ type: "literal", value: this.format(date) }];
      };
    }
    globalThis.Intl = {
      NumberFormat: NumberFormatImpl,
      DateTimeFormat: DateTimeFormatImpl,
      Collator: function CollatorImpl() {
        this.compare = function (a, b) {
          const x = String(a);
          const y = String(b);
          return x < y ? -1 : x > y ? 1 : 0;
        };
        this.resolvedOptions = function () {
          return { locale: "en-US" };
        };
      },
      getCanonicalLocales: function (locales) {
        if (locales === undefined) return [];
        return (Array.isArray(locales) ? locales : [locales]).map(String);
      },
      ListFormat: function ListFormatImpl() {
        this.format = function (items) {
          return Array.from(items || []).map(String).join(", ");
        };
      },
    };
  }

  // ---------------------------------------------------------------------------
  // performance / crypto
  // ---------------------------------------------------------------------------
  windowObject.performance = {
    now: function () {
      return clock;
    },
    timeOrigin: 0,
    timing: {
      navigationStart: 0,
      domLoading: 0,
      domInteractive: 0,
      domContentLoadedEventStart: 0,
      domContentLoadedEventEnd: 0,
      loadEventStart: 0,
      loadEventEnd: 0,
    },
    mark: function () {},
    measure: function () {},
    clearMarks: function () {},
    clearMeasures: function () {},
    getEntries: function () {
      return [];
    },
    getEntriesByName: function () {
      return [];
    },
    getEntriesByType: function () {
      return [];
    },
  };

  let randomState = 0x12345678;
  function nextRandom() {
    randomState = (randomState * 1664525 + 1013904223) >>> 0;
    return (randomState >>> 8) / 0x1000000;
  }
  const cryptoObject = {
    getRandomValues: function (array) {
      if (!array) return array;
      // 常见 Uint8Array 直接逐字节填，避免每次构造视图；其它类型数组按字节视图填满。
      if (array instanceof Uint8Array) {
        for (let i = 0; i < array.length; i++) {
          array[i] = Math.floor(nextRandom() * 256);
        }
        return array;
      }
      if (array.buffer) {
        const bytes = new Uint8Array(array.buffer, array.byteOffset, array.byteLength);
        for (let i = 0; i < bytes.length; i++) {
          bytes[i] = Math.floor(nextRandom() * 256);
        }
        return array;
      }
      for (let i = 0; i < array.length; i++) {
        array[i] = Math.floor(nextRandom() * 256);
      }
      return array;
    },
    randomUUID: function () {
      const hex = [];
      for (let i = 0; i < 36; i++) hex.push("0123456789abcdef"[Math.floor(nextRandom() * 16)]);
      hex[8] = hex[13] = hex[18] = hex[23] = "-";
      hex[14] = "4";
      hex[19] = "89ab"[Math.floor(nextRandom() * 4)];
      return hex.join("");
    },
    subtle: {
      digest: function () {
        const buffer = new ArrayBuffer(32);
        const view = new Uint8Array(buffer);
        for (let i = 0; i < view.length; i++) view[i] = Math.floor(nextRandom() * 256);
        return Promise.resolve(buffer);
      },
      encrypt: function () {
        return Promise.resolve(new ArrayBuffer(0));
      },
      decrypt: function () {
        return Promise.resolve(new ArrayBuffer(0));
      },
      importKey: function () {
        return Promise.resolve({});
      },
    },
  };
  windowObject.crypto = cryptoObject;

  // ---------------------------------------------------------------------------
  // matchMedia / getComputedStyle
  // ---------------------------------------------------------------------------
  windowObject.matchMedia = function (query) {
    const text = String(query || "");
    let matches = false;
    if (/prefers-color-scheme\s*:\s*dark/i.test(text)) matches = true;
    if (/prefers-reduced-motion\s*:\s*reduce/i.test(text)) matches = false;
    return {
      media: text,
      matches,
      onchange: null,
      addEventListener: function () {},
      removeEventListener: function () {},
      addListener: function () {},
      removeListener: function () {},
      dispatchEvent: function () {
        return true;
      },
    };
  };

  function computedStyleFor(el) {
    const target = {
      getPropertyValue: function (name) {
        if (!el || !el.style) return "";
        const key = String(name).toLowerCase();
        const inline = el.style.getPropertyValue(key);
        if (inline) return inline;
        if (key === "display") {
          if (zn && el.__id !== undefined && el.__id >= 0) {
            if (zn.getAttribute(el.__id, "hidden") !== null) return "none";
            if (el.style && el.style.getPropertyValue("display") === "none") return "none";
            return "block";
          }
          return "block";
        }
        if (key === "visibility") return "visible";
        if (key === "opacity") return "1";
        if (key === "transform") return "none";
        if (key === "pointer-events") return "auto";
        if (key === "position") return "static";
        if (key === "z-index") return "auto";
        return "";
      },
      getPropertyPriority: function () {
        return "";
      },
      item: function () {
        return "";
      },
      get length() {
        return 0;
      },
      get cssText() {
        return el && el.style ? el.style.cssText : "";
      },
    };
    return new Proxy(target, {
      get(obj, prop) {
        if (typeof prop === "symbol") return obj[prop];
        if (prop in obj) {
          const value = obj[prop];
          return typeof value === "function" ? value.bind(obj) : value;
        }
        if (typeof prop === "string") {
          const kebab = prop.replace(/[A-Z]/g, function (letter) {
            return "-" + letter.toLowerCase();
          });
          return obj.getPropertyValue(kebab);
        }
        return undefined;
      },
      has(obj, prop) {
        return prop in obj;
      },
    });
  }
  windowObject.getComputedStyle = function (el) {
    return computedStyleFor(el);
  };

  // ---------------------------------------------------------------------------
  // atob / btoa / TextEncoder / TextDecoder / structuredClone
  // ---------------------------------------------------------------------------
  const BASE64_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  function btoaImpl(input) {
    const text = String(input);
    let output = "";
    for (let i = 0; i < text.length; i += 3) {
      const c1 = text.charCodeAt(i) & 0xff;
      const c2 = i + 1 < text.length ? text.charCodeAt(i + 1) & 0xff : NaN;
      const c3 = i + 2 < text.length ? text.charCodeAt(i + 2) & 0xff : NaN;
      const triplet = (c1 << 16) | ((isNaN(c2) ? 0 : c2) << 8) | (isNaN(c3) ? 0 : c3);
      output += BASE64_CHARS[(triplet >> 18) & 63];
      output += BASE64_CHARS[(triplet >> 12) & 63];
      output += isNaN(c2) ? "=" : BASE64_CHARS[(triplet >> 6) & 63];
      output += isNaN(c3) ? "=" : BASE64_CHARS[triplet & 63];
    }
    return output;
  }
  function atobImpl(input) {
    const text = String(input).replace(/[\s=]+/g, "");
    let bytes = "";
    let buffer = 0;
    let bits = 0;
    for (let i = 0; i < text.length; i++) {
      const index = BASE64_CHARS.indexOf(text[i]);
      if (index < 0) continue;
      buffer = (buffer << 6) | index;
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        bytes += String.fromCharCode((buffer >> bits) & 0xff);
      }
    }
    return bytes;
  }
  windowObject.btoa = btoaImpl;
  windowObject.atob = atobImpl;

  class TextEncoder {
    get encoding() {
      return "utf-8";
    }
    encode(text) {
      const value = String(text === undefined ? "" : text);
      const bytes = [];
      for (let i = 0; i < value.length; i++) {
        let code = value.charCodeAt(i);
        if (code < 0x80) {
          bytes.push(code);
        } else if (code < 0x800) {
          bytes.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
        } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < value.length) {
          const next = value.charCodeAt(i + 1);
          const cp = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
          i++;
          bytes.push(
            0xf0 | (cp >> 18),
            0x80 | ((cp >> 12) & 0x3f),
            0x80 | ((cp >> 6) & 0x3f),
            0x80 | (cp & 0x3f)
          );
        } else {
          bytes.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
        }
      }
      return new Uint8Array(bytes);
    }
    encodeInto(text, destination) {
      const bytes = this.encode(text);
      const count = Math.min(bytes.length, destination.length);
      destination.set(bytes.subarray(0, count));
      return { read: String(text).length, written: count };
    }
  }
  class TextDecoder {
    constructor(label, options) {
      this.encoding = (label || "utf-8").toLowerCase();
      this.fatal = !!(options && options.fatal);
    }
    decode(input) {
      if (!input) return "";
      const bytes = input instanceof ArrayBuffer ? new Uint8Array(input) : input;
      let output = "";
      let i = 0;
      while (i < bytes.length) {
        const first = bytes[i];
        if (first < 0x80) {
          output += String.fromCharCode(first);
          i += 1;
        } else if ((first & 0xe0) === 0xc0 && i + 1 < bytes.length) {
          output += String.fromCharCode(((first & 0x1f) << 6) | (bytes[i + 1] & 0x3f));
          i += 2;
        } else if ((first & 0xf0) === 0xe0 && i + 2 < bytes.length) {
          output += String.fromCharCode(
            ((first & 0x0f) << 12) | ((bytes[i + 1] & 0x3f) << 6) | (bytes[i + 2] & 0x3f)
          );
          i += 3;
        } else if ((first & 0xf8) === 0xf0 && i + 3 < bytes.length) {
          const cp =
            ((first & 0x07) << 18) |
            ((bytes[i + 1] & 0x3f) << 12) |
            ((bytes[i + 2] & 0x3f) << 6) |
            (bytes[i + 3] & 0x3f);
          output += String.fromCodePoint(cp);
          i += 4;
        } else {
          output += "\ufffd";
          i += 1;
        }
      }
      return output;
    }
  }
  windowObject.TextEncoder = TextEncoder;
  windowObject.TextDecoder = TextDecoder;

  windowObject.structuredClone = function (value) {
    try {
      return JSON.parse(JSON.stringify(value));
    } catch (_) {
      return value;
    }
  };

  // ---------------------------------------------------------------------------
  // Blob / File / FileReader / URL / URLSearchParams
  // ---------------------------------------------------------------------------
  class Blob {
    constructor(parts, options) {
      this.__parts = parts ? Array.from(parts) : [];
      let size = 0;
      for (const part of this.__parts) {
        if (typeof part === "string") size += part.length;
        else if (part && typeof part.size === "number") size += part.size;
        else if (part && part.byteLength !== undefined) size += part.byteLength;
      }
      this.size = size;
      this.type = (options && options.type) || "";
    }
    slice(start, end, type) {
      return new Blob(this.__parts, { type: type || this.type });
    }
    text() {
      return Promise.resolve(
        this.__parts
          .map(function (part) {
            return typeof part === "string"
              ? part
              : part && typeof part.text === "function"
              ? part.__text || ""
              : "";
          })
          .join("")
      );
    }
    arrayBuffer() {
      const buffer = new ArrayBuffer(this.size);
      return Promise.resolve(buffer);
    }
    stream() {
      return Promise.resolve({
        [Symbol.asyncIterator]() {
          return { next: () => Promise.resolve({ done: true }) };
        },
      });
    }
  }
  class File extends Blob {
    constructor(parts, name, options) {
      super(parts, options);
      this.name = String(name || "");
      this.lastModified = (options && options.lastModified) || Date.now();
    }
  }
  class FileReader extends EventTarget {
    constructor() {
      super();
      this.readyState = 0;
      this.result = null;
      this.error = null;
      this.onload = null;
      this.onerror = null;
      this.onloadend = null;
      this.onprogress = null;
      this.onabort = null;
      this._listeners = null;
    }
    _finish(result) {
      this.result = result;
      this.readyState = 2;
      const event = new Event("load");
      this.dispatchEvent(event);
      if (typeof this.onload === "function") this.onload(event);
      const endEvent = new Event("loadend");
      this.dispatchEvent(endEvent);
      if (typeof this.onloadend === "function") this.onloadend(endEvent);
    }
    readAsText(blob) {
      this.readyState = 1;
      setTimeout(
        () => {
          const text = blob && typeof blob.__text === "string" ? blob.__text : "";
          this._finish(text);
        },
        0
      );
    }
    readAsDataURL(blob) {
      this.readyState = 1;
      setTimeout(
        () => {
          const type = (blob && blob.type) || "application/octet-stream";
          this._finish("data:" + type + ";base64,AA==");
        },
        0
      );
    }
    readAsArrayBuffer(blob) {
      this.readyState = 1;
      setTimeout(
        () => {
          this._finish(new ArrayBuffer(blob && blob.size ? blob.size : 0));
        },
        0
      );
    }
    abort() {
      this.readyState = 2;
      const event = new Event("abort");
      this.dispatchEvent(event);
      if (typeof this.onabort === "function") this.onabort(event);
    }
  }
  windowObject.Blob = Blob;
  windowObject.File = File;
  windowObject.FileReader = FileReader;

  let objectUrlCounter = 1;
  function URLImpl(url, base) {
    if (!(this instanceof URLImpl)) throw new TypeError("URL constructor requires new");
    let text = String(url);
    if (base && !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(text)) {
      const baseText = String(base);
      const slash = baseText.lastIndexOf("/");
      text = (slash >= 0 ? baseText.slice(0, slash + 1) : baseText + "/") + text;
    }
    const match = /^([a-zA-Z][a-zA-Z0-9+.-]*):(\/\/)?([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/.exec(text);
    if (!match) {
      this.href = text;
      this.protocol = "";
      this.host = "";
      this.hostname = "";
      this.port = "";
      this.pathname = text;
      this.search = "";
      this.hash = "";
      this.origin = "";
      return;
    }
    this.protocol = match[1].toLowerCase() + ":";
    const authority = match[3] || "";
    const hostname = authority.replace(/:\d+$/, "");
    const port = authority.includes(":") ? authority.slice(authority.lastIndexOf(":") + 1) : "";
    this.host = authority;
    this.hostname = hostname;
    this.port = port;
    this.pathname = match[4] || "/";
    this.search = match[5] || "";
    this.hash = match[6] || "";
    // 有 authority 的协议（http/https/app/…）origin 就是 scheme + host；
    // 不能只认 http(s)——否则 app://localhost 页面的 `new URL(...).origin`
    // 变成 "null"，和 `location.origin` 对不上（SvelteKit 的 base 检查会失败）。
    this.origin = authority
      ? this.protocol + "//" + authority
      : "null";
    this.href = this.protocol + "//" + authority + this.pathname + this.search + this.hash;
    this.searchParams = new URLSearchParamsImpl(this.search);
  }
  URLImpl.prototype.toString = function () {
    return this.href;
  };
  URLImpl.prototype.toJSON = function () {
    return this.href;
  };
  URLImpl.createObjectURL = function () {
    return "blob:app://localhost/" + objectUrlCounter++;
  };
  URLImpl.revokeObjectURL = function () {};
  URLImpl.canParse = function (url, base) {
    try {
      new URLImpl(url, base);
      return true;
    } catch (_) {
      return false;
    }
  };
  function URLSearchParamsImpl(init) {
    this.__entries = [];
    if (typeof init === "string") {
      const text = init.startsWith("?") ? init.slice(1) : init;
      if (text) {
        for (const part of text.split("&")) {
          if (!part) continue;
          const eq = part.indexOf("=");
          const key = decodeURIComponent(eq >= 0 ? part.slice(0, eq) : part);
          const value = decodeURIComponent(eq >= 0 ? part.slice(eq + 1) : "");
          this.__entries.push([key, value]);
        }
      }
    } else if (init && typeof init === "object") {
      if (Array.isArray(init)) {
        for (const pair of init) this.__entries.push([String(pair[0]), String(pair[1])]);
      } else {
        for (const key of Object.keys(init)) this.__entries.push([key, String(init[key])]);
      }
    }
  }
  URLSearchParamsImpl.prototype.get = function (key) {
    const found = this.__entries.find((entry) => entry[0] === String(key));
    return found ? found[1] : null;
  };
  URLSearchParamsImpl.prototype.getAll = function (key) {
    return this.__entries.filter((entry) => entry[0] === String(key)).map((entry) => entry[1]);
  };
  URLSearchParamsImpl.prototype.has = function (key) {
    return this.__entries.some((entry) => entry[0] === String(key));
  };
  URLSearchParamsImpl.prototype.set = function (key, value) {
    this.delete(key);
    this.__entries.push([String(key), String(value)]);
  };
  URLSearchParamsImpl.prototype.append = function (key, value) {
    this.__entries.push([String(key), String(value)]);
  };
  URLSearchParamsImpl.prototype.delete = function (key) {
    this.__entries = this.__entries.filter((entry) => entry[0] !== String(key));
  };
  URLSearchParamsImpl.prototype.toString = function () {
    return this.__entries
      .map((entry) => encodeURIComponent(entry[0]) + "=" + encodeURIComponent(entry[1]))
      .join("&");
  };
  URLSearchParamsImpl.prototype.forEach = function (callback, thisArg) {
    for (const entry of this.__entries) callback.call(thisArg, entry[1], entry[0], this);
  };
  URLSearchParamsImpl.prototype.entries = function () {
    return this.__entries[Symbol.iterator]();
  };
  URLSearchParamsImpl.prototype.keys = function () {
    return this.__entries.map((entry) => entry[0])[Symbol.iterator]();
  };
  URLSearchParamsImpl.prototype.values = function () {
    return this.__entries.map((entry) => entry[1])[Symbol.iterator]();
  };
  URLSearchParamsImpl.prototype[Symbol.iterator] = URLSearchParamsImpl.prototype.entries;
  windowObject.URL = URLImpl;
  windowObject.webkitURL = URLImpl;
  windowObject.URLSearchParams = URLSearchParamsImpl;

  // ---------------------------------------------------------------------------
  // Image / Audio
  // ---------------------------------------------------------------------------
  class HTMLImageElementShim extends EventTarget {
    constructor(width, height) {
      super();
      this.width = width || 0;
      this.height = height || 0;
      this.naturalWidth = 0;
      this.naturalHeight = 0;
      this.complete = true;
      this.alt = "";
      this.crossOrigin = null;
      this.decoding = "auto";
      this.loading = "eager";
      this.onload = null;
      this.onerror = null;
      this.__src = "";
    }
    get src() {
      return this.__src;
    }
    set src(value) {
      this.__src = String(value);
      this.naturalWidth = this.width || 0;
      this.naturalHeight = this.height || 0;
      setTimeout(
        () => {
          const event = new Event("load");
          try {
            this.dispatchEvent(event);
          } catch (error) {
            reportError(error, "image load");
          }
          if (typeof this.onload === "function") {
            try {
              this.onload(event);
            } catch (error) {
              reportError(error, "image onload");
            }
          }
        },
        0
      );
    }
    decode() {
      return Promise.resolve();
    }
  }
  windowObject.Image = HTMLImageElementShim;

  // HTMLMediaElement / HTMLAudioElement 状态机：
  // DOM 侧维护 networkState/readyState/paused/seeking/currentTime 与事件，
  // 解码/输出由宿主 `lx_audio` 完成，这里通过 100ms 轮询后端快照转换为
  // StateChanged/PositionChanged/DurationChanged/EndOfStream/Error 等转移。
  const MEDIA_NETWORK_EMPTY = 0;
  const MEDIA_NETWORK_IDLE = 1;
  const MEDIA_NETWORK_LOADING = 2;
  const MEDIA_NETWORK_NO_SOURCE = 3;
  const MEDIA_HAVE_NOTHING = 0;
  const MEDIA_HAVE_METADATA = 1;
  const MEDIA_HAVE_CURRENT_DATA = 2;
  const MEDIA_HAVE_FUTURE_DATA = 3;
  const MEDIA_HAVE_ENOUGH_DATA = 4;
  const MEDIA_TIMEUPDATE_MS = 250;
  let audioInstanceSeq = 0;

  // 音频时间基准统一走虚拟时钟（与动画/定时器同步；无虚拟时钟时退回墙钟）。
  function audioNow() {
    return typeof globalThis.__zenithNow === "function" ? globalThis.__zenithNow() : Date.now();
  }

  function audioHostCall(payload) {
    if (typeof globalThis.__zenithHostInvoke !== "function") return null;
    try {
      const raw = String(globalThis.__zenithHostInvoke("lx_audio", JSON.stringify(payload)));
      const out = JSON.parse(raw);
      if (!out || !out.ok) {
        const message = String((out && out.error) || "lx_audio failed");
        if (message.indexOf("未知宿主调用") >= 0) return null;
        return { __error: message };
      }
      return out.value || {};
    } catch (error) {
      return { __error: String((error && error.message) || error) };
    }
  }

  class AudioShim extends EventTarget {
    constructor(src) {
      super();
      this.__id = ++audioInstanceSeq;
      this.__src = src === undefined || src === null ? "" : String(src);
      this.__currentSrc = "";
      this.__networkState = MEDIA_NETWORK_EMPTY;
      this.__readyState = MEDIA_HAVE_NOTHING;
      this.__paused = true;
      this.__seeking = false;
      this.__seekTarget = null;
      this.__ended = false;
      this.__currentTime = 0;
      this.__duration = NaN;
      this.__defaultPlaybackRate = 1;
      this.__playbackRate = 1;
      this.__volume = 1;
      this.__muted = false;
      this.__autoplay = false;
      this.__loop = false;
      this.__preload = "auto";
      this.__controls = false;
      this.__crossOrigin = null;
      this.__preservesPitch = true;
      this.__error = null;
      this.__loadeddataFired = false;
      this.__playingActive = false;
      this.__pendingPlays = [];
      this.__pollTimer = null;
      this.__loadGeneration = 0;
      this.__hadSource = false;
      this.__lastTimeupdate = -Infinity;
      this.__fallbackMode = false;
      this.__fallbackBase = 0;
      this.__fallbackStart = 0;
      if (this.__src) this.__beginLoad();
    }

    // ----- DOM 属性（与 HTMLMediaElement IDL 同名） -----
    get src() {
      return this.__src;
    }
    set src(value) {
      this.__src = value === undefined || value === null ? "" : String(value);
      this.__beginLoad();
    }
    get currentSrc() {
      return this.__currentSrc;
    }
    get networkState() {
      return this.__networkState;
    }
    get readyState() {
      return this.__readyState;
    }
    get paused() {
      return this.__paused;
    }
    get seeking() {
      return this.__seeking;
    }
    get ended() {
      return this.__ended;
    }
    get currentTime() {
      return this.__currentTime;
    }
    set currentTime(value) {
      this.__seekTo(Number(value));
    }
    get duration() {
      return this.__duration;
    }
    get error() {
      return this.__error;
    }
    get defaultPlaybackRate() {
      return this.__defaultPlaybackRate;
    }
    set defaultPlaybackRate(value) {
      const rate = Number(value);
      if (isFinite(rate) && rate > 0) this.__defaultPlaybackRate = rate;
    }
    get playbackRate() {
      return this.__playbackRate;
    }
    set playbackRate(value) {
      let rate = Number(value);
      if (!isFinite(rate) || rate <= 0) return;
      rate = Math.max(0.5, Math.min(4.0, rate));
      if (Math.abs(rate - this.__playbackRate) < 1e-4) return;
      this.__playbackRate = rate;
      const res = audioHostCall({ cmd: "setRate", id: this.__id, rate });
      if (this.__fallbackMode && res === null) {
        // fallback 无真实解码，仅记录属性
      }
      this.__fire("ratechange");
    }
    get volume() {
      return this.__volume;
    }
    set volume(value) {
      let volume = Number(value);
      if (!isFinite(volume)) return;
      volume = Math.max(0, Math.min(1, volume));
      if (Math.abs(volume - this.__volume) < 1e-6) return;
      this.__volume = volume;
      audioHostCall({ cmd: "setVolume", id: this.__id, volume });
      this.__fire("volumechange");
    }
    get muted() {
      return this.__muted;
    }
    set muted(value) {
      const muted = !!value;
      if (muted === this.__muted) return;
      this.__muted = muted;
      audioHostCall({ cmd: "setMuted", id: this.__id, muted });
      this.__fire("volumechange");
    }
    get autoplay() {
      return this.__autoplay;
    }
    set autoplay(value) {
      this.__autoplay = !!value;
    }
    get loop() {
      return this.__loop;
    }
    set loop(value) {
      const loop = !!value;
      if (loop === this.__loop) return;
      this.__loop = loop;
      audioHostCall({ cmd: "setLoop", id: this.__id, loop });
    }
    get preload() {
      return this.__preload;
    }
    set preload(value) {
      this.__preload = String(value);
    }
    get controls() {
      return this.__controls;
    }
    set controls(value) {
      this.__controls = !!value;
    }
    get crossOrigin() {
      return this.__crossOrigin;
    }
    set crossOrigin(value) {
      this.__crossOrigin = value === undefined || value === null ? null : String(value);
    }
    get preservesPitch() {
      return this.__preservesPitch;
    }
    set preservesPitch(value) {
      this.__preservesPitch = !!value;
    }

    // ----- 属性 attr / 设备 -----
    setAttribute(name, value) {
      const key = String(name).toLowerCase();
      if (key === "src") this.src = value;
      else if (key === "autoplay") this.autoplay = true;
      else if (key === "loop") this.loop = true;
      else if (key === "muted") this.muted = true;
      else if (key === "controls") this.controls = true;
      else if (key === "preload") this.preload = value;
    }
    getAttribute(name) {
      const key = String(name).toLowerCase();
      if (key === "src") return this.__src || null;
      if (key === "preload") return this.__preload;
      return null;
    }
    removeAttribute(name) {
      const key = String(name).toLowerCase();
      if (key === "src") {
        if (this.__src !== "") {
          this.__src = "";
          this.__beginLoad();
        } else if (this.__currentSrc !== "") {
          this.__currentSrc = "";
        }
      }
    }
    setSinkId(_id) {
      return Promise.resolve();
    }

    // ----- 控制方法 -----
    load() {
      this.__beginLoad();
    }
    play() {
      if (this.__error) {
        const error = new Error("Media element source not supported");
        error.name = "NotSupportedError";
        return Promise.reject(error);
      }
      if (!this.__src) {
        const error = new Error("No media source");
        error.name = "NotSupportedError";
        return Promise.reject(error);
      }
      const promise = new Promise((resolve, reject) => {
        this.__pendingPlays.push({ resolve, reject });
      });
      if (this.__ended) {
        this.__ended = false;
        this.__currentTime = 0;
      }
      if (this.__paused) {
        this.__paused = false;
        this.__playingActive = false;
        this.__fire("play");
      }
      if (this.__fallbackMode) {
        this.__fallbackBase = this.__currentTime;
        this.__fallbackStart = audioNow();
        this.__ensurePoll();
      } else {
        const res = audioHostCall({ cmd: "play", id: this.__id });
        if (res === null) {
          this.__fallbackMode = true;
          this.__fallbackBase = this.__currentTime;
          this.__fallbackStart = audioNow();
        } else if (res.__error) {
          this.__fail(res.__error, 4);
        }
        this.__ensurePoll();
      }
      if (this.__readyState >= MEDIA_HAVE_FUTURE_DATA) {
        this.__notifyAboutPlaying();
      }
      return promise;
    }
    pause() {
      // 即使 paused 仍为 true（autoplay 尚未进入 playing），也要取消后端播放。
      if (this.__src && !this.__ended && !this.__error) {
        if (this.__fallbackMode) {
          this.__fallbackBase = this.__currentTime;
        } else {
          audioHostCall({ cmd: "pause", id: this.__id });
        }
      }
      if (this.__paused) return;
      this.__paused = true;
      this.__playingActive = false;
      this.__abortPlays("Media element was paused");
      this.__fire("timeupdate");
      this.__fire("pause");
    }
    fastSeek(time) {
      this.__seekTo(Number(time));
    }

    // 内部状态机
    __fire(type) {
      try {
        this.dispatchEvent(new Event(type));
      } catch (error) {
        try {
          if (typeof reportError === "function") reportError(error, "audio " + type);
          else if (typeof console !== "undefined") console.error("audio event error:", error);
        } catch (_) {}
      }
    }
    __abortPlays(message) {
      const pending = this.__pendingPlays;
      this.__pendingPlays = [];
      for (const item of pending) {
        try {
          const error = new Error(message || "AbortError");
          error.name = "AbortError";
          item.reject(error);
        } catch (_) {}
      }
    }
    __ensurePoll() {
      if (this.__pollTimer !== null) return;
      this.__pollTimer = setInterval(() => this.__pollStatus(), 100);
    }
    __stopPoll() {
      if (this.__pollTimer === null) return;
      clearInterval(this.__pollTimer);
      this.__pollTimer = null;
    }
    __beginLoad() {
      const generation = ++this.__loadGeneration;
      const hadSource = this.__hadSource;
      this.__abortPlays("Playback interrupted by new resource load");
      if (hadSource || this.__currentSrc) {
        audioHostCall({ cmd: "destroy", id: this.__id });
      }
      this.__currentSrc = "";
      this.__paused = true;
      this.__ended = false;
      this.__seeking = false;
      this.__seekTarget = null;
      this.__playingActive = false;
      this.__error = null;
      this.__readyState = MEDIA_HAVE_NOTHING;
      this.__duration = NaN;
      this.__currentTime = 0;
      this.__loadeddataFired = false;
      this.__lastTimeupdate = -Infinity;
      this.__fallbackMode = false;
      this.__fallbackBase = 0;
      this.__fallbackStart = 0;
      const hasSource = this.__src !== "";
      this.__networkState = hasSource ? MEDIA_NETWORK_LOADING : MEDIA_NETWORK_EMPTY;
      if (hadSource) this.__fire("emptied");
      this.__hadSource = hasSource;
      if (!hasSource) {
        this.__stopPoll();
        return;
      }
      this.__currentSrc = this.__src;
      this.__fire("loadstart");
      const result = audioHostCall({
        cmd: "load",
        id: this.__id,
        url: this.__src,
        autoplay: this.__autoplay,
        volume: this.__volume,
        muted: this.__muted,
        rate: this.__playbackRate,
        loop: this.__loop,
      });
      if (result === null) {
        this.__startFallbackLoad(generation);
        return;
      }
      if (result.__error) {
        this.__fail(result.__error, 4);
        return;
      }
      this.__ensurePoll();
    }
    __startFallbackLoad(generation) {
      this.__fallbackMode = true;
      setTimeout(() => {
        if (generation !== this.__loadGeneration || !this.__src) return;
        this.__networkState = MEDIA_NETWORK_IDLE;
        if (this.__autoplay) {
          this.__paused = false;
          this.__playingActive = false;
          this.__fire("play");
        }
        this.__changeReadyState(MEDIA_HAVE_ENOUGH_DATA);
        if (!this.__paused) this.__ensurePoll();
      }, 0);
    }
    __fail(message, code) {
      if (this.__error) return;
      this.__error = {
        code: typeof code === "number" && code > 0 ? code : 4,
        message: String(message || "媒体加载失败"),
      };
      this.__networkState = MEDIA_NETWORK_NO_SOURCE;
      this.__paused = true;
      this.__playingActive = false;
      this.__abortPlays(String(this.__error.message));
      this.__stopPoll();
      this.__fire("error");
    }
    __maybeTimeupdate(force) {
      const now = typeof globalThis.__zenithNow === "function" ? globalThis.__zenithNow() : Date.now();
      if (!force && this.__lastTimeupdate !== -Infinity && now - this.__lastTimeupdate < MEDIA_TIMEUPDATE_MS) {
        return;
      }
      this.__lastTimeupdate = now;
      this.__fire("timeupdate");
    }
    __changeReadyState(next) {
      const old = this.__readyState;
      if (old === next || this.__networkState === MEDIA_NETWORK_EMPTY) return;
      this.__readyState = next;
      if (next <= old) return;
      if (old < MEDIA_HAVE_METADATA && next >= MEDIA_HAVE_METADATA) {
        this.__fire("loadedmetadata");
      }
      if (
        old < MEDIA_HAVE_CURRENT_DATA &&
        next >= MEDIA_HAVE_CURRENT_DATA &&
        !this.__loadeddataFired
      ) {
        this.__loadeddataFired = true;
        this.__fire("loadeddata");
      }
      if (old < MEDIA_HAVE_FUTURE_DATA && next >= MEDIA_HAVE_FUTURE_DATA) {
        this.__fire("canplay");
        if (!this.__paused && !this.__error && !this.__ended) this.__notifyAboutPlaying();
      }
      if (old < MEDIA_HAVE_ENOUGH_DATA && next >= MEDIA_HAVE_ENOUGH_DATA) {
        this.__fire("canplaythrough");
        if (
          old >= MEDIA_HAVE_FUTURE_DATA &&
          !this.__paused &&
          !this.__error &&
          !this.__ended
        ) {
          this.__notifyAboutPlaying();
        }
      }
    }
    __notifyAboutPlaying() {
      if (
        this.__readyState < MEDIA_HAVE_FUTURE_DATA ||
        this.__paused ||
        this.__error ||
        this.__ended
      ) {
        return;
      }
      if (!this.__playingActive) {
        this.__playingActive = true;
        this.__fire("playing");
      }
      const pending = this.__pendingPlays;
      this.__pendingPlays = [];
      for (const item of pending) {
        try {
          item.resolve();
        } catch (_) {}
      }
    }
    __seekTo(time) {
      let target = Number(time);
      if (!isFinite(target)) return;
      if (target < 0) target = 0;
      if (isFinite(this.__duration) && target > this.__duration) target = this.__duration;
      this.__ended = false;
      this.__seeking = true;
      this.__seekTarget = target;
      this.__currentTime = target;
      if (this.__readyState >= MEDIA_HAVE_METADATA) {
        this.__fire("timeupdate");
        this.__fire("seeking");
      }
      if (this.__fallbackMode) {
        this.__fallbackBase = target;
        this.__fallbackStart = audioNow();
      } else {
        const res = audioHostCall({ cmd: "seek", id: this.__id, time: target });
        if (res !== null && res.__error) {
          this.__fail(res.__error, 4);
          return;
        }
      }
      this.__ensurePoll();
    }
    __applyStatus(status) {
      const state = String(status.state || "idle");
      if (state === "error") {
        this.__fail(status.error || "媒体加载失败", Number(status.errorCode) || 4);
        return;
      }
      if (!this.__src) return;
      const duration = Number(status.duration) || 0;
      if (
        duration > 0 &&
        (!isFinite(this.__duration) || Math.abs(this.__duration - duration) > 0.001)
      ) {
        this.__duration = duration;
        this.__fire("durationchange");
      }
      const hostTime = Number(status.time) || 0;
      if (state === "playing" || state === "paused" || state === "ended") {
        if (this.__seeking) {
          this.__currentTime = hostTime;
          const target = this.__seekTarget === null ? hostTime : this.__seekTarget;
          if (Math.abs(hostTime - target) <= 0.25 || state === "ended") {
            this.__seeking = false;
            this.__seekTarget = null;
            this.__fire("timeupdate");
            this.__fire("seeked");
          }
        } else if (Math.abs(hostTime - this.__currentTime) > 0.0005) {
          const previous = this.__currentTime;
          this.__currentTime = hostTime;
          if (state === "playing" && hostTime > previous) this.__maybeTimeupdate(false);
        }
      }
      if (state === "ended") {
        if (!this.__ended) {
          this.__ended = true;
          const wasPaused = this.__paused;
          this.__paused = true;
          this.__playingActive = false;
          if (isFinite(this.__duration)) this.__currentTime = this.__duration;
          this.__fire("timeupdate");
          if (!wasPaused) this.__fire("pause");
          this.__abortPlays("Media playback finished");
          this.__fire("ended");
          this.__stopPoll();
        }
        return;
      }
      if (state === "playing") {
        if (this.__paused) {
          this.__paused = false;
          this.__playingActive = false;
          this.__fire("play");
        }
      }
      if (status.ready) {
        if (this.__readyState < MEDIA_HAVE_ENOUGH_DATA) {
          this.__changeReadyState(MEDIA_HAVE_ENOUGH_DATA);
        } else if (state === "playing" && !this.__paused && !this.__ended) {
          this.__notifyAboutPlaying();
        }
      }
      if (state === "paused" && !this.__paused) {
        this.__paused = true;
        this.__playingActive = false;
        this.__fire("pause");
      }
    }
    __pollStatus() {
      if (!this.__src || this.__error || this.__ended) return;
      // 暂停、未 seek 且时长已知时无需再向宿主查状态（首次加载仍靠轮询拿 duration）。
      if (this.__paused && !this.__seeking && isFinite(this.__duration)) return;
      if (this.__fallbackMode) {
        if (!this.__paused) {
          const now = audioNow();
          this.__currentTime = this.__fallbackBase + (now - this.__fallbackStart) / 1000;
          this.__maybeTimeupdate(false);
        }
        if (this.__seeking) {
          this.__seeking = false;
          this.__seekTarget = null;
          this.__fire("timeupdate");
          this.__fire("seeked");
        }
        return;
      }
      const status = audioHostCall({ cmd: "status", id: this.__id });
      if (status === null) return;
      if (status.__error) {
        this.__fail(status.__error, 4);
        return;
      }
      this.__applyStatus(status);
    }
  }
  windowObject.Audio = AudioShim;

  // ---------------------------------------------------------------------------
  // HTMLVideoElement（自渲染视频）：
  //   - 帧由宿主解码并注入（`lx_video` → ffmpeg → register_video_frame），
  //     元素 `src` 是 `video://<key>`（布局/字形把它当图片层画）；
  //   - 声音走内部 AudioShim（`data-audio-src` 指向分离音频流，按需创建）；
  //   - play/pause/seek 转发给宿主 `lx_video`，播放中 250ms 轮询同步进度；
  //     暂停/结束/换源时立即停掉轮询，避免空闲唤醒与对象滞留。
  // ---------------------------------------------------------------------------
  const VideoBaseElement = globalThis.HTMLVideoElement;
  const VIDEO_EMPTY = Object.freeze({});
  class VideoShim extends VideoBaseElement {
    constructor(id) {
      super(id);
      this.__vPaused = true;
      this.__vCurrentTime = 0;
      this.__vDuration = NaN;
      this.__vVolume = 1;
      this.__vMuted = false;
      this.__vPollTimer = null;
      this.__vEnded = false;
      this.__vAudio = null;
      this.__vOpened = false;
      this.__vHostPlaying = false;
      this.__vPlayKey = "";
      this.__vPlayUrl = "";
      this.__vPollKey = "";
      this.__vStatusPayload = "";
    }

    // 音频后端按需创建：没有音轨的视频不分配 AudioShim。
    __vGetAudio() {
      let audio = this.__vAudio;
      if (audio === null) {
        audio = new AudioShim();
        audio.muted = this.__vMuted;
        audio.volume = this.__vVolume;
        this.__vAudio = audio;
      }
      return audio;
    }

    __vCallText(text) {
      if (typeof globalThis.__zenithHostInvoke !== "function") return null;
      try {
        const raw = globalThis.__zenithHostInvoke("lx_video", text);
        const out = JSON.parse(typeof raw === "string" ? raw : String(raw));
        if (out && out.ok) return out.value || VIDEO_EMPTY;
        return null;
      } catch (e) {
        return null;
      }
    }

    __vCall(payload) {
      if (typeof globalThis.__zenithHostInvoke !== "function") return null;
      try {
        return this.__vCallText(JSON.stringify(payload));
      } catch (e) {
        return null;
      }
    }

    __vFire(type) {
      try {
        this.dispatchEvent(new Event(type));
      } catch (e) {}
    }

    __vKey() {
      return this.getAttribute("src") || "";
    }

    // ----- DOM 属性 -----
    get paused() { return this.__vPaused; }
    get ended() { return this.__vEnded; }
    get readyState() { return this.__vOpened ? 4 : 0; }
    get networkState() { return this.__vOpened ? 2 : 0; }
    get currentTime() { return this.__vCurrentTime; }
    set currentTime(value) { this.__vSeekTo(Number(value)); }
    get duration() {
      const cached = this.__vDuration;
      if (isFinite(cached)) return cached;
      const attr = Number(this.getAttribute("data-duration"));
      return isFinite(attr) && attr > 0 ? attr : NaN;
    }
    get muted() { return this.__vMuted; }
    set muted(value) {
      const muted = !!value;
      if (muted === this.__vMuted) return;
      this.__vMuted = muted;
      if (this.__vAudio !== null) this.__vAudio.muted = muted;
      this.__vFire("volumechange");
    }
    get volume() { return this.__vVolume; }
    set volume(value) {
      let v = Number(value);
      if (!isFinite(v)) return;
      v = Math.max(0, Math.min(1, v));
      if (v === this.__vVolume) return;
      this.__vVolume = v;
      if (this.__vAudio !== null) this.__vAudio.volume = v;
      this.__vFire("volumechange");
    }
    get playbackRate() { return 1; }
    set playbackRate(_v) {}

    // ----- 控制 -----
    load() {}
    play() {
      const key = this.__vKey();
      const stream = this.getAttribute("data-stream") || "";
      if (key && stream) {
        // 同一流已通知过宿主就不重复发送 play（暂停后会重置标志，需要再发）。
        if (!this.__vHostPlaying || this.__vPlayKey !== key || this.__vPlayUrl !== stream) {
          const width = Number(this.getAttribute("data-width")) || 0;
          const height = Number(this.getAttribute("data-height")) || 0;
          this.__vCall({ cmd: "play", key: key, url: stream, width: width, height: height });
          this.__vHostPlaying = true;
          this.__vPlayKey = key;
          this.__vPlayUrl = stream;
        }
        this.__vOpened = true;
      }
      if (this.__vPaused) {
        this.__vPaused = false;
        this.__vEnded = false;
        this.__vFire("play");
      }
      const audioSrc = this.getAttribute("data-audio-src") || "";
      if (audioSrc) {
        try {
          const audio = this.__vGetAudio();
          if (audio.src !== audioSrc) audio.src = audioSrc;
          if (audio.muted !== this.__vMuted) audio.muted = this.__vMuted;
          if (audio.volume !== this.__vVolume) audio.volume = this.__vVolume;
          audio.currentTime = this.__vCurrentTime;
          const p = audio.play();
          if (p && typeof p.catch === "function") p.catch(function () {});
        } catch (e) {}
      }
      if (key && stream) this.__vEnsurePoll();
      return Promise.resolve();
    }
    pause() {
      if (this.__vPaused) return;
      const key = this.__vKey();
      if (key && this.__vHostPlaying) {
        this.__vCall({ cmd: "pause", key: key });
        this.__vHostPlaying = false;
      }
      if (this.__vAudio !== null) {
        try { this.__vAudio.pause(); } catch (e) {}
      }
      this.__vPaused = true;
      this.__vStopPoll();
      this.__vFire("timeupdate");
      this.__vFire("pause");
    }
    fastSeek(time) { this.__vSeekTo(Number(time)); }

    __vSeekTo(time) {
      if (!isFinite(time) || time < 0) return;
      this.__vCurrentTime = time;
      const key = this.__vKey();
      if (key) this.__vCall({ cmd: "seek", key: key, time: time });
      if (this.__vAudio !== null) {
        try { this.__vAudio.currentTime = time; } catch (e) {}
      }
      this.__vFire("seeked");
    }

    __vEnsurePoll() {
      if (this.__vPollTimer !== null) return;
      this.__vPollTimer = setInterval(() => this.__vPollStatus(), 250);
    }

    __vStopPoll() {
      if (this.__vPollTimer === null) return;
      clearInterval(this.__vPollTimer);
      this.__vPollTimer = null;
    }

    __vPollStatus() {
      if (this.__vPaused) {
        this.__vStopPoll();
        return;
      }
      const key = this.__vKey();
      if (!key) {
        this.__vStopPoll();
        return;
      }
      if (key !== this.__vPollKey) {
        this.__vPollKey = key;
        this.__vStatusPayload = '{"cmd":"status","key":' + JSON.stringify(key) + '}';
      }
      const status = this.__vCallText(this.__vStatusPayload);
      if (!status) return;
      if (typeof status.time === "number" && isFinite(status.time)) {
        if (Math.abs(status.time - this.__vCurrentTime) >= 0.05) {
          this.__vCurrentTime = status.time;
          this.__vFire("timeupdate");
        }
      }
      if (status.ended && !this.__vEnded) {
        this.__vEnded = true;
        this.__vPaused = true;
        this.__vHostPlaying = false;
        this.__vStopPoll();
        this.__vFire("ended");
        this.__vFire("pause");
        return;
      }
      if (status.error) {
        this.__vStopPoll();
        this.__vFire("error");
      }
    }

    setAttribute(name, value) {
      const key = String(name).toLowerCase();
      const next = value === undefined || value === null ? "" : String(value);
      if (key === "src") {
        const prev = this.getAttribute("src") || "";
        if (prev !== next) {
          // 换源/停止：停旧宿主解码流、销毁旧音频后端、停轮询并重置播放状态。
          if (prev) this.__vCall({ cmd: "stop", key: prev });
          if (this.__vAudio !== null) {
            try {
              this.__vAudio.pause();
              this.__vAudio.src = "";
            } catch (e) {}
          }
          this.__vStopPoll();
          this.__vHostPlaying = false;
          this.__vPlayKey = "";
          this.__vPlayUrl = "";
          this.__vPollKey = "";
          this.__vStatusPayload = "";
          this.__vCurrentTime = 0;
          this.__vEnded = false;
          this.__vPaused = true;
          this.__vOpened = false;
        }
      } else if (key === "data-duration") {
        const parsed = Number(next);
        this.__vDuration = isFinite(parsed) && parsed > 0 ? parsed : NaN;
      }
      super.setAttribute(name, next);
    }

    get src() {
      return this.getAttribute("src") || "";
    }

    set src(value) {
      this.setAttribute("src", value === undefined || value === null ? "" : String(value));
    }
  }
  if (typeof VideoBaseElement === "function" && VideoBaseElement !== HTMLElement) {
    windowObject.HTMLVideoElement = VideoShim;
    if (globalThis.__zenithTagClasses) globalThis.__zenithTagClasses.video = VideoShim;
  }

  // ---------------------------------------------------------------------------
  // WebAudio 最小兼容层：
  // 播放解码/输出由宿主 `lx_audio` 负责；这里为高级音效/分析器提供接口。
  // 变调工作线程代码提供 no-op 节点图，避免 window.AudioContext 未定义直接抛错。
  // ---------------------------------------------------------------------------
  function makeAudioParam(value) {
    return {
      value: value === undefined ? 0 : value,
      defaultValue: value === undefined ? 0 : value,
      minValue: -3.4028235e38,
      maxValue: 3.4028235e38,
      setValueAtTime: function (v) {
        this.value = Number(v) || 0;
        return this;
      },
      linearRampToValueAtTime: function (v) {
        this.value = Number(v) || 0;
        return this;
      },
      exponentialRampToValueAtTime: function (v) {
        this.value = Number(v) || 0;
        return this;
      },
      setTargetAtTime: function (v) {
        this.value = Number(v) || 0;
        return this;
      },
      setValueCurveAtTime: function () {
        return this;
      },
      cancelScheduledValues: function () {
        return this;
      },
      cancelAndHoldAtTime: function () {
        return this;
      },
    };
  }

  function makeAudioNode(context, kind) {
    return {
      context: context,
      kind: kind,
      numberOfInputs: 1,
      numberOfOutputs: 1,
      channelCount: 2,
      channelCountMode: "max",
      channelInterpretation: "speakers",
      connect: function (destination) {
        return destination || this;
      },
      disconnect: function () {},
      addEventListener: function () {},
      removeEventListener: function () {},
    };
  }

  class AudioContextShim {
    constructor(_options) {
      this.state = "running";
      this.sampleRate = 44100;
      this.baseLatency = 0;
      this.outputLatency = 0;
      this.currentTime = 0;
      this.destination = makeAudioNode(this, "destination");
      this.destination.maxChannelCount = 2;
      this.destination.channelCount = 2;
      this.destination.channelCountMode = "explicit";
      this.destination.channelInterpretation = "speakers";
      this.audioWorklet = {
        addModule: function () {
          return Promise.resolve();
        },
      };
      this.onstatechange = null;
    }
    createAnalyser() {
      const node = makeAudioNode(this, "analyser");
      node.fftSize = 2048;
      node.minDecibels = -100;
      node.maxDecibels = -30;
      node.smoothingTimeConstant = 0.8;
      Object.defineProperty(node, "frequencyBinCount", {
        get: function () {
          return Math.max(1, Math.floor(this.fftSize / 2));
        },
      });
      node.getByteFrequencyData = function (array) {
        if (!array) return;
        for (let i = 0; i < array.length; i++) array[i] = 0;
      };
      node.getByteTimeDomainData = function (array) {
        if (!array) return;
        for (let i = 0; i < array.length; i++) array[i] = 128;
      };
      node.getFloatFrequencyData = function (array) {
        if (!array) return;
        for (let i = 0; i < array.length; i++) array[i] = -Infinity;
      };
      node.getFloatTimeDomainData = function (array) {
        if (!array) return;
        for (let i = 0; i < array.length; i++) array[i] = 0;
      };
      return node;
    }
    createBiquadFilter() {
      const node = makeAudioNode(this, "biquad-filter");
      node.type = "lowpass";
      node.frequency = makeAudioParam(350);
      node.Q = makeAudioParam(1);
      node.gain = makeAudioParam(0);
      node.detune = makeAudioParam(0);
      node.getFrequencyResponse = function (_f, mag, phase) {
        if (mag) for (let i = 0; i < mag.length; i++) mag[i] = 1;
        if (phase) for (let i = 0; i < phase.length; i++) phase[i] = 0;
      };
      return node;
    }
    createGain() {
      const node = makeAudioNode(this, "gain");
      node.gain = makeAudioParam(1);
      return node;
    }
    createConvolver() {
      const node = makeAudioNode(this, "convolver");
      node.buffer = null;
      node.normalize = true;
      return node;
    }
    createDynamicsCompressor() {
      const node = makeAudioNode(this, "dynamics-compressor");
      node.threshold = makeAudioParam(-24);
      node.knee = makeAudioParam(30);
      node.ratio = makeAudioParam(12);
      node.attack = makeAudioParam(0.003);
      node.release = makeAudioParam(0.25);
      node.reduction = 0;
      return node;
    }
    createPanner() {
      const node = makeAudioNode(this, "panner");
      node.panningModel = "equalpower";
      node.distanceModel = "inverse";
      node.refDistance = 1;
      node.maxDistance = 10000;
      node.rolloffFactor = 1;
      node.coneInnerAngle = 360;
      node.coneOuterAngle = 360;
      node.coneOuterGain = 0;
      node.positionX = makeAudioParam(0);
      node.positionY = makeAudioParam(0);
      node.positionZ = makeAudioParam(0);
      node.orientationX = makeAudioParam(1);
      node.orientationY = makeAudioParam(0);
      node.orientationZ = makeAudioParam(0);
      node.setPosition = function (x, y, z) {
        this.positionX.value = Number(x) || 0;
        this.positionY.value = Number(y) || 0;
        this.positionZ.value = Number(z) || 0;
      };
      node.setOrientation = function (x, y, z) {
        this.orientationX.value = Number(x) || 0;
        this.orientationY.value = Number(y) || 0;
        this.orientationZ.value = Number(z) || 0;
      };
      return node;
    }
    createMediaElementSource(mediaElement) {
      const node = makeAudioNode(this, "media-element-source");
      node.mediaElement = mediaElement;
      return node;
    }
    createBufferSource() {
      const node = makeAudioNode(this, "buffer-source");
      node.buffer = null;
      node.loop = false;
      node.playbackRate = makeAudioParam(1);
      node.start = function () {};
      node.stop = function () {};
      return node;
    }
    createDelay(maxDelayTime) {
      const node = makeAudioNode(this, "delay");
      node.delayTime = makeAudioParam(0);
      node.maxDelayTime = maxDelayTime || 1;
      return node;
    }
    decodeAudioData(data, successCallback, errorCallback) {
      const buffer = {
        duration: 0,
        length: 0,
        sampleRate: this.sampleRate,
        numberOfChannels: 2,
        getChannelData: function () {
          return new Float32Array(0);
        },
        copyFromChannel: function () {},
        copyToChannel: function () {},
      };
      if (typeof successCallback === "function") {
        setTimeout(function () {
          try {
            successCallback(buffer);
          } catch (error) {
            if (typeof errorCallback === "function") errorCallback(error);
          }
        }, 0);
      }
      return Promise.resolve(buffer);
    }
    resume() {
      this.state = "running";
      return Promise.resolve();
    }
    suspend() {
      this.state = "suspended";
      return Promise.resolve();
    }
    close() {
      this.state = "closed";
      return Promise.resolve();
    }
    getOutputTimestamp() {
      return { contextTime: this.currentTime, performanceTime: Date.now() };
    }
  }

  class AudioWorkletNodeShim extends EventTarget {
    constructor(context, name, _options) {
      super();
      this.context = context;
      this.name = String(name);
      this.numberOfInputs = 1;
      this.numberOfOutputs = 1;
      this.channelCount = 2;
      this.channelCountMode = "max";
      this.channelInterpretation = "speakers";
      this.parameters = new Map([["pitchFactor", makeAudioParam(1)]]);
      this.port = {
        onmessage: null,
        postMessage: function () {},
        start: function () {},
        close: function () {},
      };
      this.onprocessorerror = null;
    }
    connect(destination) {
      return destination || this;
    }
    disconnect() {}
  }

  windowObject.AudioContext = AudioContextShim;
  windowObject.webkitAudioContext = AudioContextShim;
  windowObject.OfflineAudioContext = AudioContextShim;
  windowObject.AudioWorkletNode = AudioWorkletNodeShim;

  // ---------------------------------------------------------------------------
  // DOMParser / MutationObserver / ResizeObserver / IntersectionObserver
  // ---------------------------------------------------------------------------
  class DOMParser {
    parseFromString(text, _type) {
      const container = document.createElement("div");
      container.innerHTML = String(text || "");
      return {
        documentElement: container,
        body: container,
        head: container,
        querySelector: function (selector) {
          return container.querySelector(selector);
        },
        querySelectorAll: function (selector) {
          return container.querySelectorAll(selector);
        },
        getElementById: function (id) {
          return container.querySelector("#" + String(id));
        },
        getElementsByTagName: function (tag) {
          return container.getElementsByTagName(tag);
        },
        createElement: function (tag) {
          return document.createElement(tag);
        },
        createTextNode: function (value) {
          return document.createTextNode(value);
        },
        title: "",
      };
    }
  }
  windowObject.DOMParser = DOMParser;

  class NoopObserver {
    constructor(callback) {
      this.callback = callback;
      this.__targets = [];
    }
    observe(target) {
      this.__targets.push(target);
    }
    unobserve(target) {
      this.__targets = this.__targets.filter((item) => item !== target);
    }
    disconnect() {
      this.__targets = [];
    }
    takeRecords() {
      return [];
    }
  }
  windowObject.MutationObserver = class MutationObserver extends NoopObserver {};

  // ResizeObserver：布局矩形每帧由 __zenithSetRects 注入，
  // __zenithNotifyResize 比较 observe 的元素尺寸并在变化时回调。
  const resizeObservers = [];
  // 诊断：全局 ResizeObserver 注册表条目数（disconnect 后应归零）。
  globalThis.__zenithResizeObserverCount = function () {
    return resizeObservers.length;
  };
  const rectSize = (el) => {
    const r = (typeof globalThis.__zenithRectOf === "function") && globalThis.__zenithRectOf(el.__id);
    return r ? [r.w, r.h] : [0, 0];
  };
  windowObject.ResizeObserver = class ResizeObserver {
    constructor(callback) {
      this.callback = callback;
      this.__targets = [];
      resizeObservers.push(this);
    }
    observe(target) {
      if (resizeObservers.indexOf(this) < 0) resizeObservers.push(this);
      if (this.__targets.some((t) => t.el === target)) return;
      const [w, h] = rectSize(target);
      this.__targets.push({ el: target, w, h });
    }
    unobserve(target) {
      this.__targets = this.__targets.filter((t) => t.el !== target);
    }
    disconnect() {
      this.__targets = [];
      const index = resizeObservers.indexOf(this);
      if (index >= 0) resizeObservers.splice(index, 1);
    }
    takeRecords() {
      return [];
    }
  };
  globalThis.__zenithNotifyResize = function () {
    for (let i = 0; i < resizeObservers.length; i++) {
      const ro = resizeObservers[i];
      const entries = [];
      for (let j = 0; j < ro.__targets.length; j++) {
        const t = ro.__targets[j];
        const [w, h] = rectSize(t.el);
        if (w !== t.w || h !== t.h) {
          t.w = w;
          t.h = h;
          entries.push({
            target: t.el,
            contentRect: { width: w, height: h, top: 0, left: 0, bottom: h, right: w },
          });
        }
      }
      if (entries.length && typeof ro.callback === "function") {
        try { ro.callback(entries, ro); } catch (e) {}
      }
    }
  };
  windowObject.IntersectionObserver = class IntersectionObserver extends NoopObserver {
    constructor(callback, options) {
      super(callback);
      this.root = null;
      this.rootMargin = "0px";
      this.thresholds = [0];
    }
  };
  windowObject.PerformanceObserver = class PerformanceObserver extends NoopObserver {
    static supportedEntryTypes = [];
  };

  // ---------------------------------------------------------------------------
  // fetch / indexedDB / caches 占位
  // ---------------------------------------------------------------------------
  class ResponseShim {
    constructor(body, init) {
      init = init || {};
      this.ok = init.status === undefined || init.status < 400;
      this.status = init.status || 200;
      this.statusText = init.statusText || "OK";
      this.headers = {
        get: function (name) {
          const key = String(name).toLowerCase();
          const headers = init.headers || {};
          for (const entry of Object.keys(headers)) {
            if (entry.toLowerCase() === key) return String(headers[entry]);
          }
          return null;
        },
        has: function (name) {
          return this.get(name) !== null;
        },
      };
      this.__body = body;
      this.url = init.url || "";
      this.type = "basic";
      this.redirected = false;
    }
    text() {
      return Promise.resolve(typeof this.__body === "string" ? this.__body : "");
    }
    json() {
      return this.text().then(function (text) {
        return JSON.parse(text);
      });
    }
    arrayBuffer() {
      return Promise.resolve(new ArrayBuffer(0));
    }
    blob() {
      return Promise.resolve(new Blob([], { type: "application/octet-stream" }));
    }
    clone() {
      return new ResponseShim(this.__body, { status: this.status, statusText: this.statusText });
    }
  }
  windowObject.Response = ResponseShim;
  windowObject.Request = class Request {
    constructor(url, init) {
      init = init || {};
      this.url = String(url);
      this.method = init.method || "GET";
      this.headers = init.headers || {};
      this.body = init.body || null;
      this.signal = init.signal || null;
    }
  };
  windowObject.Headers = class Headers {
    constructor(init) {
      this.__map = {};
      if (init) {
        for (const key of Object.keys(init)) this.__map[key.toLowerCase()] = String(init[key]);
      }
    }
    get(name) {
      return this.__map[String(name).toLowerCase()] || null;
    }
    set(name, value) {
      this.__map[String(name).toLowerCase()] = String(value);
    }
    has(name) {
      return Object.prototype.hasOwnProperty.call(this.__map, String(name).toLowerCase());
    }
    delete(name) {
      delete this.__map[String(name).toLowerCase()];
    }
  };
  windowObject.fetch = function (input) {
    const url = typeof input === "string" ? input : input && input.url ? input.url : String(input);
    if (url.startsWith("data:")) {
      const comma = url.indexOf(",");
      const header = url.slice(5, comma);
      let body = url.slice(comma + 1);
      if (/;base64/i.test(header)) {
        try {
          body = atobImpl(body);
        } catch (_) {
          body = "";
        }
      }
      return Promise.resolve(new ResponseShim(body, { status: 200, url }));
    }
    return Promise.resolve(new ResponseShim("", { status: 404, statusText: "Not Found", url }));
  };

  function makeIndexedDBStub() {
    return {
      open: function () {
        const request = {
          onupgradeneeded: null,
          onsuccess: null,
          onerror: null,
          onblocked: null,
          result: null,
          error: new Error("indexedDB unavailable in zenith-runtime"),
        };
        setTimeout(function () {
          if (typeof request.onerror === "function") request.onerror({ target: request });
        }, 0);
        return request;
      },
      deleteDatabase: function () {
        const request = { onsuccess: null, onerror: null };
        setTimeout(function () {
          if (typeof request.onsuccess === "function") request.onsuccess({ target: request });
        }, 0);
        return request;
      },
    };
  }
  windowObject.indexedDB = makeIndexedDBStub();
  windowObject.caches = {
    open: function () {
      return Promise.resolve({
        match: function () {
          return Promise.resolve(undefined);
        },
        put: function () {
          return Promise.resolve();
        },
        delete: function () {
          return Promise.resolve(false);
        },
        keys: function () {
          return Promise.resolve([]);
        },
      });
    },
    match: function () {
      return Promise.resolve(undefined);
    },
    has: function () {
      return Promise.resolve(false);
    },
    delete: function () {
      return Promise.resolve(false);
    },
    keys: function () {
      return Promise.resolve([]);
    },
  };

  // ---------------------------------------------------------------------------
  // 对话框 / 选择 / 全屏
  // ---------------------------------------------------------------------------
  windowObject.confirm = function () {
    return false;
  };
  windowObject.alert = function () {};
  windowObject.prompt = function () {
    return null;
  };
  windowObject.open = function () {
    return null;
  };
  windowObject.close = function () {};
  windowObject.focus = function () {};
  windowObject.blur = function () {};
  windowObject.scrollTo = function () {};
  windowObject.scrollBy = function () {};
  windowObject.getSelection = function () {
    return {
      rangeCount: 0,
      removeAllRanges: function () {},
      addRange: function () {},
      toString: function () {
        return "";
      },
      getRangeAt: function () {
        return {
          startContainer: null,
          endContainer: null,
          startOffset: 0,
          endOffset: 0,
          collapsed: true,
          commonAncestorContainer: null,
          getBoundingClientRect: function () {
            return domRuntime.rectOf(0, 0, 0, 0);
          },
        };
      },
    };
  };
  windowObject.matchMedia = windowObject.matchMedia;

  // 全屏 API 占位
  Object.defineProperty(globalThis.HTMLElement && globalThis.HTMLElement.prototype ? globalThis.HTMLElement.prototype : {}, "requestFullscreen", {
    configurable: true,
    value: function () {
      return Promise.resolve();
    },
  });
  Object.defineProperty(globalThis.Document.prototype, "fullscreenElement", {
    configurable: true,
    get: function () {
      return null;
    },
  });
  Object.defineProperty(globalThis.Document.prototype, "webkitFullscreenElement", {
    configurable: true,
    get: function () {
      return null;
    },
  });
  Object.defineProperty(globalThis.Document.prototype, "fullscreenEnabled", {
    configurable: true,
    get: function () {
      return true;
    },
  });
  Object.defineProperty(globalThis.Document.prototype, "webkitFullscreenEnabled", {
    configurable: true,
    get: function () {
      return true;
    },
  });
  globalThis.Document.prototype.exitFullscreen = function () {
    return Promise.resolve();
  };
  globalThis.Document.prototype.webkitExitFullscreen = function () {
    return Promise.resolve();
  };

  // 媒体元素 play/pause 返回 Promise
  if (globalThis.HTMLMediaElement === undefined) {
    globalThis.HTMLMediaElement = globalThis.HTMLVideoElement || globalThis.HTMLElement;
  }
  // ---------------------------------------------------------------------------
  // Web Animations API（KeyframeEffect / Animation / document.timeline）
  // ---------------------------------------------------------------------------
  //
  // 最小但"真"的 WAAPI：用虚拟时钟（`clock`）推进，按 keyframes + easing 插值后
  // 写目标元素的行内 style（走既有 `style.setProperty` → DOM style 属性 → 样式
  // 重算 → Scene 的链路），所以卡拉OK歌词（FontPlayer 的 backgroundSize 动画）
  // 能真正动起来。
  //
  // 支持：
  // - `new KeyframeEffect(target, keyframes, options)`：keyframes 可以是数组
  //   `[{backgroundSize:'0 100%'}, {backgroundSize:'100% 100%'}]` 或属性索引形式
  //   `{backgroundSize:['0 100%','100% 100%']}`；offset 缺省按顺序均分。
  // - `new Animation(effect, timeline)`：play/pause/cancel/finish、currentTime、
  //   playState、`addEventListener('finish'/'cancel'/'play'/'pause')`、onfinish。
  // - `document.timeline`：`currentTime` 取自虚拟时钟。
  //
  // 插值只覆盖「数值 + 单位（% / px / deg / 无单位）」与颜色（#rgb / rgb()）。

  function parseNumeric(value) {
    const text = String(value == null ? "" : value).trim();
    const match = /^(-?[\d.]+)\s*([a-z%]*)$/i.exec(text);
    if (!match) return null;
    const number = Number(match[1]);
    if (!isFinite(number)) return null;
    return { number, unit: (match[2] || "").toLowerCase() };
  }

  function parseColor(value) {
    const text = String(value == null ? "" : value).trim().toLowerCase();
    if (text === "transparent") return [0, 0, 0, 0];
    let m = /^#([0-9a-f]{3,8})$/.exec(text);
    if (m) {
      const hex = m[1];
      if (hex.length === 3 || hex.length === 4) {
        const parts = hex.split("").map((c) => parseInt(c + c, 16));
        return [parts[0], parts[1], parts[2], parts.length === 4 ? parts[3] : 255];
      }
      if (hex.length === 6 || hex.length === 8) {
        const parts = [];
        for (let i = 0; i < hex.length; i += 2) parts.push(parseInt(hex.slice(i, i + 2), 16));
        return [parts[0], parts[1], parts[2], parts.length === 4 ? parts[3] : 255];
      }
      return null;
    }
    m = /^rgba?\(([^)]+)\)$/.exec(text);
    if (m) {
      const parts = m[1].split(",").map((p) => Number(p.trim()));
      if (parts.length >= 3 && parts.every((n) => isFinite(n))) {
        return [parts[0], parts[1], parts[2], parts.length >= 4 ? Math.round(parts[3] * 255) : 255];
      }
    }
    return null;
  }

  function interpolateValue(from, to, progress) {
    if (from == null) return to;
    if (to == null) return from;
    const n0 = parseNumeric(from);
    const n1 = parseNumeric(to);
    if (n0 && n1 && n0.unit === n1.unit) {
      const value = n0.number + (n1.number - n0.number) * progress;
      const rounded = Math.round(value * 1000) / 1000;
      return String(rounded) + n0.unit;
    }
    const c0 = parseColor(from);
    const c1 = parseColor(to);
    if (c0 && c1) {
      const mix = (a, b) => Math.round(a + (b - a) * progress);
      return `rgba(${mix(c0[0], c1[0])}, ${mix(c0[1], c1[1])}, ${mix(c0[2], c1[2])}, ${(
        mix(c0[3], c1[3]) / 255
      ).toFixed(3)})`;
    }
    // 其他（列表、关键字、transform 等）：离散切换。
    return progress < 0.5 ? from : to;
  }

  const EASINGS = {
    linear: (t) => t,
    ease: (t) => (t < 0.5 ? 2 * t * t : -1 + (4 - 2 * t) * t),
    "ease-in": (t) => t * t,
    "ease-out": (t) => t * (2 - t),
    "ease-in-out": (t) => (t < 0.5 ? 2 * t * t : -1 + (4 - 2 * t) * t),
  };
  function ease(name, t) {
    const fn = EASINGS[String(name || "linear").trim()] || EASINGS.linear;
    return fn(Math.max(0, Math.min(1, t)));
  }

  function kebab(name) {
    if (name.startsWith("--")) return name;
    return name.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
  }

  function normalizeKeyframes(keyframes) {
    const frames = [];
    if (Array.isArray(keyframes)) {
      for (let i = 0; i < keyframes.length; i++) {
        const raw = keyframes[i] || {};
        const props = {};
        for (const key of Object.keys(raw)) {
          if (key === "offset" || key === "easing" || key === "composite") continue;
          props[kebab(key)] = raw[key];
        }
        frames.push({
          offset: typeof raw.offset === "number" ? raw.offset : null,
          easing: raw.easing || null,
          props,
        });
      }
    } else if (keyframes && typeof keyframes === "object") {
      const names = Object.keys(keyframes).filter(
        (k) => k !== "offset" && k !== "easing" && k !== "composite"
      );
      let maxLen = 0;
      for (const name of names) {
        const list = Array.isArray(keyframes[name]) ? keyframes[name] : [keyframes[name]];
        if (list.length > maxLen) maxLen = list.length;
      }
      for (let i = 0; i < maxLen; i++) {
        const props = {};
        for (const name of names) {
          const list = Array.isArray(keyframes[name]) ? keyframes[name] : [keyframes[name]];
          props[kebab(name)] = list[Math.min(i, list.length - 1)];
        }
        frames.push({ offset: null, easing: null, props });
      }
    }
    // 补 offset：未显式给的交错均分。
    const count = frames.length;
    for (let i = 0; i < count; i++) {
      if (frames[i].offset == null) {
        frames[i].offset = count === 1 ? 0 : i / (count - 1);
      }
    }
    return frames;
  }

  class KeyframeEffect {
    constructor(target, keyframes, options) {
      this.target = target || null;
      this.keyframes = normalizeKeyframes(keyframes);
      this.timing = options || {};
    }
    getTiming() {
      return Object.assign(
        { duration: 0, delay: 0, easing: "linear", fill: "auto", iterations: 1 },
        this.timing
      );
    }
  }

  class Animation {
    constructor(effect, timeline) {
      this.effect = effect || null;
      this.timeline = timeline || null;
      this._playState = "idle";
      this._currentTime = 0;
      this._startTime = null;
      this._listeners = Object.create(null);
      this.onfinish = null;
      this.oncancel = null;
      this.onplay = null;
      this.onpause = null;
    }
    get playState() {
      return this._playState;
    }
    get currentTime() {
      return this._currentTime;
    }
    set currentTime(value) {
      const time = Number(value);
      if (!isFinite(time)) return;
      this._currentTime = time;
      if (this._playState === "running" || this._playState === "paused") {
        applyAnimationFrame(this);
      }
    }
    get startTime() {
      return this._startTime;
    }
    get finished() {
      const self = this;
      return new Promise(function (resolve) {
        if (self._playState === "finished") resolve(self);
        else self.addEventListener("finish", function () { resolve(self); });
      });
    }
    play() {
      if (this._playState === "running" || this._playState === "finished") return;
      this._playState = "running";
      if (this._startTime == null) this._startTime = clock - this._currentTime;
      activeAnimations.add(this);
      refreshAnimationSchedule();
      dispatchAnimationEvent(this, "play");
      applyAnimationFrame(this);
    }
    pause() {
      if (this._playState !== "running") return;
      this._playState = "paused";
      activeAnimations.delete(this);
      refreshAnimationSchedule();
      dispatchAnimationEvent(this, "pause");
    }
    cancel() {
      if (this._playState === "idle") return;
      this._playState = "idle";
      this._currentTime = 0;
      this._startTime = null;
      activeAnimations.delete(this);
      refreshAnimationSchedule();
      dispatchAnimationEvent(this, "cancel");
    }
    finish() {
      if (!this.effect) return;
      const timing = this.effect.getTiming();
      this._currentTime = timing.delay + timing.duration * timing.iterations;
      this._playState = "finished";
      activeAnimations.delete(this);
      refreshAnimationSchedule();
      applyAnimationFrame(this, true);
      dispatchAnimationEvent(this, "finish");
    }
    addEventListener(type, listener) {
      if (typeof listener !== "function") return;
      const list = this._listeners[type] || (this._listeners[type] = []);
      if (list.indexOf(listener) < 0) list.push(listener);
    }
    removeEventListener(type, listener) {
      const list = this._listeners[type];
      if (!list) return;
      const index = list.indexOf(listener);
      if (index >= 0) list.splice(index, 1);
    }
    dispatchEvent(event) {
      const list = this._listeners[event && event.type];
      if (list) for (const listener of list.slice()) listener.call(this, event);
      return true;
    }
  }

  function dispatchAnimationEvent(animation, type) {
    const event = { type: type, target: animation, currentTarget: animation };
    const onHandler = animation["on" + type];
    if (typeof onHandler === "function") {
      try { onHandler.call(animation, event); } catch (error) { reportError(error, "animation"); }
    }
    const list = animation._listeners[type];
    if (list) {
      for (const listener of list.slice()) {
        try { listener.call(animation, event); } catch (error) { reportError(error, "animation"); }
      }
    }
  }

  // 按 effect 的 keyframes/timing 计算当前帧并写入目标元素行内 style。
  function applyAnimationFrame(animation, forceEnd) {
    const effect = animation.effect;
    if (!effect || !effect.target || typeof effect.target.style === "undefined") return;
    const timing = effect.getTiming();
    const duration = Number(timing.duration) || 0;
    const delay = Number(timing.delay) || 0;
    const iterations = Math.max(1, Number(timing.iterations) || 1);
    const total = delay + duration * iterations;
    let local = animation._currentTime;
    if (forceEnd) local = total;
    let progress = total > 0 ? (local - delay) / (duration * iterations) : 1;
    progress = Math.max(0, Math.min(1, progress));
    const eased = ease(timing.easing || "linear", progress);
    const frames = effect.keyframes;
    if (!frames.length) return;
    // 找当前进度所在的 keyframe 区间。
    let start = frames[0];
    let end = frames[frames.length - 1];
    for (let i = 0; i < frames.length - 1; i++) {
      if (eased >= frames[i].offset && eased <= frames[i + 1].offset) {
        start = frames[i];
        end = frames[i + 1];
        break;
      }
    }
    const span = end.offset - start.offset;
    const localProgress = span > 0 ? (eased - start.offset) / span : 1;
    const props = new Set([...Object.keys(start.props), ...Object.keys(end.props)]);
    for (const name of props) {
      const from = start.props[name] != null ? start.props[name] : end.props[name];
      const to = end.props[name] != null ? end.props[name] : start.props[name];
      const value = interpolateValue(from, to, localProgress);
      if (value != null) effect.target.style.setProperty(name, String(value));
    }
  }

  function animationTickImpl(now) {
    for (const animation of Array.from(activeAnimations)) {
      if (animation._playState !== "running") continue;
      if (animation._startTime == null) animation._startTime = now;
      animation._currentTime = now - animation._startTime;
      const timing = animation.effect ? animation.effect.getTiming() : { duration: 0, delay: 0, iterations: 1 };
      const total = (Number(timing.delay) || 0) +
        (Number(timing.duration) || 0) * Math.max(1, Number(timing.iterations) || 1);
      if (total > 0 && animation._currentTime >= total) {
        animation._currentTime = total;
        animation._playState = "finished";
        activeAnimations.delete(animation);
        applyAnimationFrame(animation, true);
        dispatchAnimationEvent(animation, "finish");
      } else {
        applyAnimationFrame(animation);
      }
    }
    refreshAnimationSchedule();
  }
  animationTick = animationTickImpl;

  function refreshAnimationSchedule() {
    hasRunningAnimation = activeAnimations.size > 0;
    nextAnimationDue = hasRunningAnimation ? Math.ceil((clock + 0.001) / 16) * 16 : Infinity;
  }
  // 诊断：正在调度的动画数（暂停/结束应不计数）。
  globalThis.__zenithActiveAnimationCount = function () {
    return activeAnimations.size;
  };

  // document.timeline
  const timeline = {
    get currentTime() {
      return clock;
    },
    addEventListener: function () {},
    removeEventListener: function () {},
  };

  windowObject.KeyframeEffect = KeyframeEffect;
  windowObject.Animation = Animation;
  if (globalThis.document) {
    try {
      Object.defineProperty(globalThis.document, "timeline", {
        configurable: true,
        get: function () { return timeline; },
      });
    } catch (_) {}
  } else {
    try {
      Object.defineProperty(windowObject, "document", {
        configurable: true,
        get: function () { return globalThis.document; },
      });
    } catch (_) {}
  }
  windowObject.__zenithKeyframeEffect = KeyframeEffect;
  windowObject.__zenithAnimation = Animation;
  windowObject.__zenithTimeline = timeline;

})();
