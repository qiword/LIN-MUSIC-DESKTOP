//! lx-music Electron 渲染层的 Node 兼容层（只补自渲染前端真实用到的子集）。
//!
//! `dist/renderer.js` 打包的 `needle`（在线导入自定义源 / 网络请求）会
//! `require("http"|"https"|"stream"|"events"|"url"|"util"|"querystring"|...)`。
//! 宿主没有 Node，这里提供最小实现：`http.request()` 把请求汇总成 JSON，
//! 交给宿主 `__zenithHostInvoke("lx_http", ...)`（Rust 侧用 reqwest 执行），
//! 再把响应封装成带 `readable`/`end`/`pipe` 的流交给 `needle`。
(function () {
  "use strict";
  var G = globalThis;

  // -------------------------------------------------------------------------
  // EventEmitter
  // -------------------------------------------------------------------------
  function EventEmitter() {}
  function eventsOf(emitter) {
    if (!emitter._events) emitter._events = Object.create(null);
    return emitter._events;
  }
  EventEmitter.prototype.on = function (type, listener) {
    if (typeof listener !== "function") return this;
    var events = eventsOf(this);
    (events[type] || (events[type] = [])).push(listener);
    return this;
  };
  EventEmitter.prototype.addListener = EventEmitter.prototype.on;
  EventEmitter.prototype.prependListener = function (type, listener) {
    if (typeof listener !== "function") return this;
    var events = eventsOf(this);
    (events[type] || (events[type] = [])).unshift(listener);
    return this;
  };
  EventEmitter.prototype.once = function (type, listener) {
    if (typeof listener !== "function") return this;
    var self = this;
    function wrapped() {
      self.removeListener(type, wrapped);
      return listener.apply(this, arguments);
    }
    wrapped.listener = listener;
    return this.on(type, wrapped);
  };
  EventEmitter.prototype.prependOnceListener = function (type, listener) {
    if (typeof listener !== "function") return this;
    var self = this;
    function wrapped() {
      self.removeListener(type, wrapped);
      return listener.apply(this, arguments);
    }
    wrapped.listener = listener;
    return this.prependListener(type, wrapped);
  };
  EventEmitter.prototype.removeListener = function (type, listener) {
    var events = eventsOf(this);
    var list = events[type];
    if (!list) return this;
    for (var i = list.length - 1; i >= 0; i--) {
      if (list[i] === listener || list[i].listener === listener) {
        list.splice(i, 1);
        break;
      }
    }
    return this;
  };
  EventEmitter.prototype.off = EventEmitter.prototype.removeListener;
  EventEmitter.prototype.removeAllListeners = function (type) {
    if (type === undefined) {
      this._events = Object.create(null);
      return this;
    }
    var events = eventsOf(this);
    delete events[type];
    return this;
  };
  EventEmitter.prototype.listenerCount = function (type) {
    var list = eventsOf(this)[type];
    return list ? list.length : 0;
  };
  EventEmitter.prototype.listeners = function (type) {
    var list = eventsOf(this)[type];
    return list ? list.slice() : [];
  };
  EventEmitter.prototype.emit = function (type) {
    var list = eventsOf(this)[type];
    var args = Array.prototype.slice.call(arguments, 1);
    if (!list || list.length === 0) {
      if (type === "error") {
        var error = args[0] instanceof Error ? args[0] : new Error(String(args[0]));
        throw error;
      }
      return false;
    }
    list = list.slice();
    for (var i = 0; i < list.length; i++) list[i].apply(this, args);
    return true;
  };
  EventEmitter.EventEmitter = EventEmitter;

  // -------------------------------------------------------------------------
  // util
  // -------------------------------------------------------------------------
  function utilInherits(ctor, superCtor) {
    if (typeof superCtor !== "function") return;
    ctor.super_ = superCtor;
    ctor.prototype = Object.create(superCtor.prototype, {
      constructor: {
        value: ctor,
        enumerable: false,
        writable: true,
        configurable: true,
      },
    });
  }
  function utilExtend(target) {
    for (var i = 1; i < arguments.length; i++) {
      var source = arguments[i];
      if (!source) continue;
      for (var key in source) target[key] = source[key];
    }
    return target;
  }
  var utilMod = {
    inherits: utilInherits,
    _extend: utilExtend,
    extend: utilExtend,
    isBuffer: function (value) {
      return !!(value && value.__isBuffer === true);
    },
    isArray: Array.isArray,
    isDate: function (value) {
      return value instanceof Date;
    },
    isRegExp: function (value) {
      return value instanceof RegExp;
    },
    isError: function (value) {
      return value instanceof Error;
    },
    isFunction: function (value) {
      return typeof value === "function";
    },
    isString: function (value) {
      return typeof value === "string";
    },
    isNumber: function (value) {
      return typeof value === "number";
    },
    isObject: function (value) {
      return value !== null && typeof value === "object";
    },
    isNullOrUndefined: function (value) {
      return value === null || value === undefined;
    },
    deprecate: function (fn) {
      return fn;
    },
    debuglog: function () {
      return function () {};
    },
    format: function () {
      return Array.prototype.slice.call(arguments).join(" ");
    },
    inspect: function (value) {
      try {
        return JSON.stringify(value);
      } catch (_) {
        return String(value);
      }
    },
    promisify: function (fn) {
      return function () {
        var args = Array.prototype.slice.call(arguments);
        var self = this;
        return new Promise(function (resolve, reject) {
          args.push(function (error, value) {
            if (error) reject(error);
            else resolve(value);
          });
          fn.apply(self, args);
        });
      };
    },
    types: {},
  };

  // -------------------------------------------------------------------------
  // Buffer（以 Uint8Array 为底层，QuickJS 支持 Object.setPrototypeOf）
  // -------------------------------------------------------------------------
  var BASE64_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

  function utf8Encode(text) {
    text = String(text);
    var bytes = [];
    for (var i = 0; i < text.length; i++) {
      var code = text.charCodeAt(i);
      if (code < 0x80) {
        bytes.push(code);
      } else if (code < 0x800) {
        bytes.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
      } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
        var next = text.charCodeAt(i + 1);
        var cp = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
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

  function utf8Decode(bytes) {
    var out = "";
    var i = 0;
    while (i < bytes.length) {
      var first = bytes[i++];
      if (first < 0x80) {
        out += String.fromCharCode(first);
      } else if ((first & 0xe0) === 0xc0 && i < bytes.length) {
        out += String.fromCharCode(((first & 0x1f) << 6) | (bytes[i++] & 0x3f));
      } else if ((first & 0xf0) === 0xe0 && i + 1 < bytes.length) {
        out += String.fromCharCode(
          ((first & 0x0f) << 12) | ((bytes[i] & 0x3f) << 6) | (bytes[i + 1] & 0x3f)
        );
        i += 2;
      } else if ((first & 0xf8) === 0xf0 && i + 2 < bytes.length) {
        var cp =
          ((first & 0x07) << 18) |
          ((bytes[i] & 0x3f) << 12) |
          ((bytes[i + 1] & 0x3f) << 6) |
          (bytes[i + 2] & 0x3f);
        i += 3;
        out += String.fromCodePoint(cp);
      } else {
        out += "\ufffd";
      }
    }
    return out;
  }

  function bytesToBase64(bytes) {
    var out = "";
    for (var i = 0; i < bytes.length; i += 3) {
      var c1 = bytes[i];
      var c2 = i + 1 < bytes.length ? bytes[i + 1] : -1;
      var c3 = i + 2 < bytes.length ? bytes[i + 2] : -1;
      var triplet = (c1 << 16) | ((c2 < 0 ? 0 : c2) << 8) | (c3 < 0 ? 0 : c3);
      out += BASE64_CHARS[(triplet >> 18) & 63];
      out += BASE64_CHARS[(triplet >> 12) & 63];
      out += c2 < 0 ? "=" : BASE64_CHARS[(triplet >> 6) & 63];
      out += c3 < 0 ? "=" : BASE64_CHARS[triplet & 63];
    }
    return out;
  }

  function base64ToBytes(text) {
    text = String(text).replace(/[^A-Za-z0-9+/=]/g, "");
    var out = [];
    var buffer = 0;
    var bits = 0;
    for (var i = 0; i < text.length; i++) {
      var ch = text.charAt(i);
      if (ch === "=") break;
      var index = BASE64_CHARS.indexOf(ch);
      if (index < 0) continue;
      buffer = (buffer << 6) | index;
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        out.push((buffer >> bits) & 0xff);
      }
    }
    return new Uint8Array(out);
  }

  function hexToBytes(text) {
    text = String(text).replace(/[^0-9a-fA-F]/g, "");
    var out = [];
    for (var i = 0; i + 1 < text.length; i += 2) {
      out.push(parseInt(text.substr(i, 2), 16));
    }
    return new Uint8Array(out);
  }

  var BufferProto = Object.create(Uint8Array.prototype);
  BufferProto.__isBuffer = true;

  function wrapBuffer(bytes) {
    if (!(bytes instanceof Uint8Array)) bytes = new Uint8Array(bytes || 0);
    try {
      Object.setPrototypeOf(bytes, BufferProto);
    } catch (_) {
      bytes.__isBuffer = true;
      bytes.toString = BufferProto.toString;
      bytes.slice = BufferProto.slice;
      bytes.equals = BufferProto.equals;
      bytes.copy = BufferProto.copy;
      bytes.write = BufferProto.write;
    }
    return bytes;
  }
  function isBuffer(value) {
    return !!(value && value.__isBuffer === true);
  }

  BufferProto.toString = function (encoding, start, end) {
    var enc = String(encoding || "utf8").toLowerCase().replace("-", "");
    var s = start === undefined ? 0 : Math.max(0, Math.min(this.length, Number(start) || 0));
    var e = end === undefined ? this.length : Math.max(s, Math.min(this.length, Number(end) || 0));
    var view = new Uint8Array(this.buffer, this.byteOffset + s, e - s);
    if (enc === "hex") {
      var hex = "";
      for (var i = 0; i < view.length; i++) {
        hex += (view[i] < 16 ? "0" : "") + view[i].toString(16);
      }
      return hex;
    }
    if (enc === "base64") return bytesToBase64(view);
    if (enc === "base64url") {
      return bytesToBase64(view).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
    }
    if (enc === "binary" || enc === "latin1" || enc === "ascii") {
      var text = "";
      for (var j = 0; j < view.length; j++) text += String.fromCharCode(view[j]);
      return text;
    }
    return utf8Decode(view);
  };
  BufferProto.slice = function (start, end) {
    var s = start === undefined ? 0 : start < 0 ? Math.max(this.length + start, 0) : Math.min(start, this.length);
    var e = end === undefined ? this.length : end < 0 ? Math.max(this.length + end, 0) : Math.min(end, this.length);
    if (e < s) e = s;
    var length = e - s;
    return wrapBuffer(new Uint8Array(this.buffer, this.byteOffset + s, length));
  };
  BufferProto.subarray = function (start, end) {
    var s = start === undefined ? 0 : start < 0 ? Math.max(this.length + start, 0) : Math.min(start, this.length);
    var e = end === undefined ? this.length : end < 0 ? Math.max(this.length + end, 0) : Math.min(end, this.length);
    if (e < s) e = s;
    return wrapBuffer(new Uint8Array(this.buffer, this.byteOffset + s, e - s));
  };
  BufferProto.equals = function (other) {
    if (!other || typeof other.length !== "number") return false;
    if (this.length !== other.length) return false;
    for (var i = 0; i < this.length; i++) if (this[i] !== other[i]) return false;
    return true;
  };
  BufferProto.copy = function (target, targetStart, start, end) {
    targetStart = targetStart === undefined ? 0 : targetStart;
    start = start === undefined ? 0 : start;
    end = end === undefined ? this.length : Math.min(end, this.length);
    for (var i = start; i < end; i++) {
      if (targetStart + (i - start) >= target.length) break;
      target[targetStart + (i - start)] = this[i];
    }
    return Math.max(0, end - start);
  };
  BufferProto.write = function (text, offset, length, encoding) {
    if (typeof offset === "string") {
      encoding = offset;
      offset = 0;
      length = this.length;
    } else if (typeof length === "string") {
      encoding = length;
      length = this.length - (offset || 0);
    }
    offset = offset || 0;
    length = length === undefined ? this.length - offset : length;
    var bytes = bufferFrom(String(text), encoding || "utf8");
    var count = Math.min(bytes.length, length, this.length - offset);
    for (var i = 0; i < count; i++) this[offset + i] = bytes[i];
    return count;
  };
  BufferProto.toJSON = function () {
    var data = [];
    for (var i = 0; i < this.length; i++) data.push(this[i]);
    return { type: "Buffer", data: data };
  };

  function bufferFrom(value, encoding) {
    if (value === undefined || value === null) return wrapBuffer(new Uint8Array(0));
    if (isBuffer(value)) return wrapBuffer(new Uint8Array(value));
    if (typeof value === "string") {
      var enc = String(encoding || "utf8").toLowerCase().replace("-", "");
      if (enc === "hex") return wrapBuffer(hexToBytes(value));
      if (enc === "base64") return wrapBuffer(base64ToBytes(value));
      if (enc === "base64url") {
        return wrapBuffer(base64ToBytes(value.replace(/-/g, "+").replace(/_/g, "/")));
      }
      if (enc === "binary" || enc === "latin1" || enc === "ascii") {
        var bytes = new Uint8Array(value.length);
        for (var i = 0; i < value.length; i++) bytes[i] = value.charCodeAt(i) & 0xff;
        return wrapBuffer(bytes);
      }
      return wrapBuffer(utf8Encode(value));
    }
    if (value instanceof ArrayBuffer) return wrapBuffer(new Uint8Array(value).slice());
    if (value instanceof Uint8Array) return wrapBuffer(new Uint8Array(value));
    if (Array.isArray(value)) return wrapBuffer(new Uint8Array(value));
    if (typeof value === "object" && value.type === "Buffer" && Array.isArray(value.data)) {
      return wrapBuffer(new Uint8Array(value.data));
    }
    if (typeof value === "number") return wrapBuffer(new Uint8Array(value));
    return wrapBuffer(utf8Encode(String(value)));
  }

  function BufferImpl(value, encoding) {
    if (typeof value === "number") return wrapBuffer(new Uint8Array(value));
    return bufferFrom(value, encoding);
  }
  BufferImpl.from = bufferFrom;
  BufferImpl.isBuffer = isBuffer;
  BufferImpl.of = function () {
    return wrapBuffer(new Uint8Array(Array.prototype.slice.call(arguments)));
  };
  BufferImpl.alloc = function (size, fill) {
    var bytes = new Uint8Array(size || 0);
    if (fill !== undefined) {
      if (typeof fill === "string") {
        var pattern = bufferFrom(fill, "utf8");
        for (var i = 0; i < bytes.length; i++) bytes[i] = pattern[i % pattern.length] || 0;
      } else if (typeof fill === "number") {
        bytes.fill(fill & 0xff);
      }
    }
    return wrapBuffer(bytes);
  };
  BufferImpl.allocUnsafe = BufferImpl.alloc;
  BufferImpl.concat = function (list, totalLength) {
    var arrays = [];
    var length = 0;
    if (Array.isArray(list)) {
      for (var i = 0; i < list.length; i++) {
        var item = list[i];
        if (typeof item === "string") item = bufferFrom(item, "utf8");
        else if (!(item instanceof Uint8Array)) item = bufferFrom(item);
        arrays.push(item);
        length += item.length;
      }
    }
    var result = new Uint8Array(totalLength !== undefined ? totalLength : length);
    var offset = 0;
    for (var j = 0; j < arrays.length; j++) {
      var source = arrays[j];
      var count = Math.min(source.length, result.length - offset);
      for (var k = 0; k < count; k++) result[offset + k] = source[k];
      offset += count;
      if (offset >= result.length) break;
    }
    return wrapBuffer(result);
  };
  BufferImpl.byteLength = function (value, encoding) {
    if (isBuffer(value) || value instanceof Uint8Array) return value.length;
    if (value instanceof ArrayBuffer) return value.byteLength;
    return bufferFrom(String(value), encoding).length;
  };
  BufferImpl.isEncoding = function (encoding) {
    var enc = String(encoding || "").toLowerCase().replace("-", "");
    return ["utf8", "hex", "base64", "base64url", "binary", "latin1", "ascii"].indexOf(enc) >= 0;
  };
  BufferImpl.poolSize = 8192;

  // -------------------------------------------------------------------------
  // stream（够 needle / 打包解析器使用的被动流）
  // -------------------------------------------------------------------------
  function Stream(options) {
    EventEmitter.call(this);
    this._buffer = [];
    this._pipes = [];
    this._readEnded = false;
    this._writeEnded = false;
    this._destroyed = false;
    this._encoding = null;
    this._readableState = {
      objectMode: !!(options && options.objectMode),
      flowing: null,
      endEmitted: false,
    };
    this._writableState = {
      objectMode: !!(options && options.objectMode),
      ended: false,
      finished: false,
    };
  }
  utilInherits(Stream, EventEmitter);

  Stream.prototype.push = function (chunk) {
    if (this._readEnded) return false;
    if (chunk === null) {
      this._readEnded = true;
      this._finishReadable();
      return false;
    }
    if (typeof chunk === "string" && !this._readableState.objectMode) {
      chunk = bufferFrom(chunk, "utf8");
    }
    this._emitChunk(chunk);
    return true;
  };
  Stream.prototype._emitChunk = function (chunk) {
    if (this._encoding && !this._readableState.objectMode && typeof chunk !== "string") {
      chunk = bufferFrom(chunk).toString(this._encoding);
    }
    var hasPipes = this._pipes.length > 0;
    if (hasPipes) {
      var pipes = this._pipes.slice();
      for (var i = 0; i < pipes.length; i++) {
        try {
          pipes[i].write(chunk);
        } catch (error) {
          this.emit("error", error);
        }
      }
    }
    if (this.listenerCount("data") > 0) this.emit("data", chunk);
    if (!hasPipes && this.listenerCount("data") === 0) {
      this._buffer.push(chunk);
      this.emit("readable");
    }
  };
  Stream.prototype._finishReadable = function () {
    if (this._readableState.endEmitted) return;
    if (!this._pipes.length && this.listenerCount("data") === 0 && this._buffer.length > 0) {
      this.emit("readable");
    }
    var pipes = this._pipes.slice();
    for (var i = 0; i < pipes.length; i++) {
      try {
        pipes[i].end();
      } catch (error) {
        this.emit("error", error);
      }
    }
    this._readableState.endEmitted = true;
    this.emit("end");
  };
  Stream.prototype.read = function () {
    if (this._buffer.length > 0) return this._buffer.shift();
    return null;
  };
  Stream.prototype.pipe = function (dest, options) {
    if (!dest) return dest;
    this._pipes.push(dest);
    if (this._buffer.length > 0) {
      var pending = this._buffer.slice();
      this._buffer.length = 0;
      for (var i = 0; i < pending.length; i++) dest.write(pending[i]);
    }
    if (this._readEnded && !(options && options.end === false)) dest.end();
    return dest;
  };
  Stream.prototype.unpipe = function (dest) {
    var index = this._pipes.indexOf(dest);
    if (index >= 0) this._pipes.splice(index, 1);
    return this;
  };
  Stream.prototype.resume = function () {
    this._readableState.flowing = true;
    var pending = this._buffer.slice();
    this._buffer.length = 0;
    for (var i = 0; i < pending.length; i++) this.emit("data", pending[i]);
    if (this._readEnded && !this._readableState.endEmitted) this.emit("end");
    return this;
  };
  Stream.prototype.pause = function () {
    this._readableState.flowing = false;
    return this;
  };
  Stream.prototype.setEncoding = function (encoding) {
    this._encoding = String(encoding || "utf8").toLowerCase().replace("-", "");
    return this;
  };
  Stream.prototype.write = function (chunk, encoding, callback) {
    if (typeof encoding === "function") {
      callback = encoding;
      encoding = undefined;
    }
    if (this._writeEnded) {
      var error = new Error("write after end");
      if (typeof callback === "function") callback(error);
      this.emit("error", error);
      return false;
    }
    this.push(chunk);
    if (typeof callback === "function") callback();
    return true;
  };
  Stream.prototype.end = function (chunk, encoding, callback) {
    if (typeof chunk === "function") {
      callback = chunk;
      chunk = undefined;
      encoding = undefined;
    } else if (typeof encoding === "function") {
      callback = encoding;
      encoding = undefined;
    }
    if (chunk !== undefined && chunk !== null) this.write(chunk, encoding);
    if (this._writeEnded) return this;
    this._writeEnded = true;
    this._writableState.ended = true;
    this._finishReadable();
    if (typeof callback === "function") callback();
    return this;
  };
  Stream.prototype.destroy = function (error) {
    if (this._destroyed) return this;
    this._destroyed = true;
    if (error) this.emit("error", error);
    this.emit("close");
    return this;
  };
  Stream.prototype.emitClose = function () {
    this.emit("close");
  };

  function Transform(options) {
    Stream.call(this, options);
  }
  utilInherits(Transform, Stream);
  Transform.prototype._transform = function (chunk, encoding, callback) {
    this.push(chunk);
    callback();
  };
  Transform.prototype._flush = function (callback) {
    callback();
  };
  Transform.prototype.write = function (chunk, encoding, callback) {
    if (typeof encoding === "function") {
      callback = encoding;
      encoding = undefined;
    }
    if (this._writeEnded) {
      var error = new Error("write after end");
      if (typeof callback === "function") callback(error);
      else this.emit("error", error);
      return false;
    }
    if (this._destroyed) return false;
    var self = this;
    var enc = typeof encoding === "string" ? encoding : "utf8";
    var completed = false;
    function done(error) {
      if (completed) return;
      completed = true;
      if (error) {
        if (typeof callback === "function") callback(error);
        self.emit("error", error);
      } else if (typeof callback === "function") {
        callback();
      }
    }
    try {
      this._transform(chunk, enc, done);
    } catch (error) {
      done(error);
    }
    return true;
  };
  Transform.prototype.end = function (chunk, encoding, callback) {
    if (typeof chunk === "function") {
      callback = chunk;
      chunk = undefined;
      encoding = undefined;
    } else if (typeof encoding === "function") {
      callback = encoding;
      encoding = undefined;
    }
    if (chunk !== undefined && chunk !== null) this.write(chunk, encoding);
    if (this._writeEnded) {
      if (typeof callback === "function") callback();
      return this;
    }
    this._writeEnded = true;
    this._writableState.ended = true;
    var self = this;
    var finished = false;
    function done(error) {
      if (finished) return;
      finished = true;
      if (error) self.emit("error", error);
      if (typeof callback === "function") callback(error);
      self.push(null);
    }
    try {
      this._flush(done);
    } catch (error) {
      done(error);
    }
    return this;
  };

  function PassThrough(options) {
    Transform.call(this, options);
  }
  utilInherits(PassThrough, Transform);

  function Readable(options) {
    Stream.call(this, options);
  }
  utilInherits(Readable, Stream);

  function Writable(options) {
    Stream.call(this, options);
  }
  utilInherits(Writable, Stream);

  function Duplex(options) {
    Transform.call(this, options);
  }
  utilInherits(Duplex, Transform);

  var streamMod = {
    Stream: Stream,
    Readable: Readable,
    Writable: Writable,
    Duplex: Duplex,
    Transform: Transform,
    PassThrough: PassThrough,
  };

  // -------------------------------------------------------------------------
  // url / querystring / string_decoder
  // -------------------------------------------------------------------------
  function urlParse(value) {
    var text = String(value === undefined || value === null ? "" : value);
    var out = {
      protocol: null,
      slashes: null,
      auth: null,
      host: null,
      port: null,
      hostname: null,
      hash: null,
      search: null,
      query: null,
      pathname: null,
      path: null,
      href: text,
    };
    var match = /^([a-zA-Z][a-zA-Z0-9+.-]*:)?(\/\/)?([^/?#]*)([^?#]*)(\?[^#]*)?(#[^#]*)?$/.exec(text);
    if (!match) {
      out.pathname = text;
      return out;
    }
    if (match[1]) out.protocol = match[1].toLowerCase();
    out.slashes = !!match[2];
    var authority = match[3] || "";
    var at = authority.lastIndexOf("@");
    if (at >= 0) {
      out.auth = authority.slice(0, at);
      authority = authority.slice(at + 1);
    }
    out.host = authority || null;
    var host = authority;
    var portIndex = -1;
    if (host.charAt(0) === "[") {
      var closing = host.indexOf("]");
      portIndex = host.indexOf(":", closing >= 0 ? closing : 0);
    } else {
      portIndex = host.indexOf(":");
    }
    if (portIndex >= 0) {
      out.hostname = host.slice(0, portIndex);
      out.port = host.slice(portIndex + 1);
    } else {
      out.hostname = host;
    }
    out.pathname = match[4] || (out.host || out.slashes ? "/" : "");
    out.search = match[5] || null;
    out.query = out.search ? out.search.slice(1) : null;
    out.hash = match[6] || null;
    out.path = (out.pathname || "") + (out.search || "");
    return out;
  }

  function normalizePath(path) {
    var parts = String(path).split("/");
    var out = [];
    for (var i = 0; i < parts.length; i++) {
      var part = parts[i];
      if (part === ".") continue;
      if (part === "..") {
        if (out.length > 0 && out[out.length - 1] !== "") out.pop();
        continue;
      }
      out.push(part);
    }
    return out.join("/") || "/";
  }

  function urlResolve(from, to) {
    to = String(to === undefined ? "" : to);
    if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(to)) return to;
    var base = urlParse(String(from || ""));
    var origin =
      (base.protocol || "") + (base.slashes ? "//" + (base.host || "") : "");
    if (to.slice(0, 2) === "//") return (base.protocol || "http:") + to;
    if (to.charAt(0) === "/") return origin + normalizePath(to);
    if (to.charAt(0) === "?") return origin + (base.pathname || "/") + to;
    if (to.charAt(0) === "#") {
      return origin + (base.pathname || "/") + (base.search || "") + to;
    }
    var directory = (base.pathname || "/").slice(0, (base.pathname || "/").lastIndexOf("/") + 1);
    return origin + normalizePath(directory + to);
  }

  function urlFormat(obj) {
    if (typeof obj === "string") return obj;
    obj = obj || {};
    if (obj.href) return obj.href;
    var protocol = obj.protocol || "";
    if (protocol && protocol.charAt(protocol.length - 1) !== ":") protocol += ":";
    var authority = obj.host || (obj.hostname ? obj.hostname + (obj.port ? ":" + obj.port : "") : "");
    if (obj.auth) authority = obj.auth + "@" + authority;
    var pathname = obj.pathname || "";
    var search = obj.search || "";
    return protocol + (authority ? "//" + authority : "") + pathname + search + (obj.hash || "");
  }

  var urlMod = {
    parse: urlParse,
    format: urlFormat,
    resolve: urlResolve,
  };

  function querystringUnescape(text) {
    text = String(text);
    var out = "";
    for (var i = 0; i < text.length; i++) {
      var ch = text.charAt(i);
      if (ch === "%" && i + 2 < text.length) {
        var hex = text.substr(i + 1, 2);
        if (/^[0-9a-fA-F]{2}$/.test(hex)) {
          out += String.fromCharCode(parseInt(hex, 16));
          i += 2;
          continue;
        }
      }
      out += ch;
    }
    return out;
  }
  function querystringEscape(text) {
    try {
      return encodeURIComponent(String(text));
    } catch (_) {
      return String(text);
    }
  }
  var querystringMod = {
    escape: querystringEscape,
    unescape: querystringUnescape,
    parse: function (text) {
      var out = {};
      var source = String(text || "").replace(/^\?/, "");
      if (!source) return out;
      var pairs = source.split("&");
      for (var i = 0; i < pairs.length; i++) {
        if (!pairs[i]) continue;
        var index = pairs[i].indexOf("=");
        var key = querystringUnescape(index >= 0 ? pairs[i].slice(0, index) : pairs[i]);
        var value = querystringUnescape(index >= 0 ? pairs[i].slice(index + 1) : "");
        if (out[key] === undefined) out[key] = value;
        else if (Array.isArray(out[key])) out[key].push(value);
        else out[key] = [out[key], value];
      }
      return out;
    },
    stringify: function (obj) {
      if (!obj || typeof obj !== "object") return "";
      var pairs = [];
      for (var key in obj) {
        if (!Object.prototype.hasOwnProperty.call(obj, key)) continue;
        var value = obj[key];
        if (Array.isArray(value)) {
          for (var i = 0; i < value.length; i++) {
            pairs.push(querystringEscape(key) + "=" + querystringEscape(value[i]));
          }
        } else if (value !== undefined) {
          pairs.push(querystringEscape(key) + "=" + querystringEscape(value));
        }
      }
      return pairs.join("&");
    },
  };

  function StringDecoder(encoding) {
    this.encoding = String(encoding || "utf8").toLowerCase().replace("-", "");
  }
  StringDecoder.prototype.write = function (chunk) {
    if (typeof chunk === "string") return chunk;
    return bufferFrom(chunk).toString(this.encoding);
  };
  StringDecoder.prototype.end = function (chunk) {
    return chunk === undefined || chunk === null ? "" : this.write(chunk);
  };
  var stringDecoderMod = { StringDecoder: StringDecoder };

  // -------------------------------------------------------------------------
  // http / https（交给宿主线程池异步执行，结果以 `fetch_host` 事件回派）
  // -------------------------------------------------------------------------
  // 异步 fetch 回调表：宿主 `fetch_host` 事件携带 `{id, ok, value|error}`。
  // 在 Electron 下 needle（http.request）本来就在主进程线程池里跑，回调
  // 在下一拍事件循环里到达；这里保持同一语义，QuickJS 主线程不被网络请求阻塞。
  var fetchPending = Object.create(null);
  // `lx_http` 异步回派回调表（渲染层回退分支，新宿主返回 `{async:id}`）。
  var lxHttpPending = Object.create(null);
  var fetchListenerInstalled = false;
  function installFetchListener() {
    if (fetchListenerInstalled) return;
    fetchListenerInstalled = true;
    var prev = G.__zenithDeliverEvent;
    G.__zenithDeliverEvent = function (name, payload) {
      if (name === "fetch_host") {
        // 运行时 deliver 把 payload 当字符串传（JSON 文本），这里兼容对象/字符串两种。
        if (typeof payload === "string") {
          try { payload = JSON.parse(payload); } catch (_) { payload = null; }
        }
        if (payload && typeof payload === "object") {
          var id = payload.id;
          var entry = fetchPending[id];
          if (entry) {
            delete fetchPending[id];
            try { entry(payload); } catch (e) { console.log('fetch callback error', String(e && e.stack || e)); }
          }
          return;
        }
      }
      if (name === "lx_http") {
        if (typeof payload === "string") {
          try { payload = JSON.parse(payload); } catch (_) { payload = null; }
        }
        if (payload && typeof payload === "object") {
          var httpId = payload.id;
          var httpEntry = lxHttpPending[httpId];
          if (httpEntry) {
            delete lxHttpPending[httpId];
            try { httpEntry(payload); } catch (e) { console.log('lx_http callback error', String(e && e.stack || e)); }
          }
          return;
        }
      }
      if (typeof prev === "function") return prev.apply(this, arguments);
    };
  }
  installFetchListener();
  function IncomingMessage(statusCode, headers, rawHeaders) {
    Stream.call(this);
    this.statusCode = statusCode;
    this.statusMessage = "";
    this.headers = headers || {};
    this.rawHeaders = rawHeaders || [];
    this.httpVersion = "1.1";
    this.url = "";
    this.method = null;
    this.complete = false;
    this.req = null;
    this.socket = null;
    this.connection = null;
  }
  utilInherits(IncomingMessage, Stream);
  IncomingMessage.prototype._deliver = function (body) {
    if (this._destroyed) return;
    if (typeof body === "string" && body.length > 0) {
      this.push(bufferFrom(body, "utf8"));
    }
    this.complete = true;
    this.push(null);
  };

  function ClientRequest(options, defaultProtocol, callback) {
    EventEmitter.call(this);
    this._options = options || {};
    this._defaultProtocol = defaultProtocol || "http:";
    this._bodyChunks = [];
    this._ended = false;
    this._aborted = false;
    this._destroyed = false;
    this._timeoutMs = 15000;
    this._headers = {};
    if (this._options.headers && typeof this._options.headers === "object") {
      for (var key in this._options.headers) {
        if (Object.prototype.hasOwnProperty.call(this._options.headers, key)) {
          this._headers[String(key).toLowerCase()] = this._options.headers[key];
        }
      }
    }
    this.method = String(this._options.method || "GET").toUpperCase();
    this.path = this._options.path || "/";
    this.host = this._options.hostname || this._options.host || "";
    this.protocol = this._options.protocol || this._defaultProtocol;
    if (this._options.timeout !== undefined && isFinite(Number(this._options.timeout))) {
      this._timeoutMs = Number(this._options.timeout);
    }
    if (typeof callback === "function") this.once("response", callback);
  }
  utilInherits(ClientRequest, EventEmitter);

  ClientRequest.prototype.setHeader = function (name, value) {
    this._headers[String(name).toLowerCase()] = value;
    return this;
  };
  ClientRequest.prototype.getHeader = function (name) {
    return this._headers[String(name).toLowerCase()];
  };
  ClientRequest.prototype.removeHeader = function (name) {
    delete this._headers[String(name).toLowerCase()];
    return this;
  };
  ClientRequest.prototype.getHeaders = function () {
    var out = {};
    for (var key in this._headers) out[key] = this._headers[key];
    return out;
  };
  ClientRequest.prototype.flushHeaders = function () {};
  ClientRequest.prototype.setNoDelay = function () {};
  ClientRequest.prototype.setSocketKeepAlive = function () {};
  ClientRequest.prototype.cork = function () {};
  ClientRequest.prototype.uncork = function () {};
  ClientRequest.prototype.setTimeout = function (ms, callback) {
    if (isFinite(Number(ms))) this._timeoutMs = Number(ms);
    if (typeof callback === "function") this.once("timeout", callback);
    return this;
  };
  ClientRequest.prototype.write = function (chunk, encoding, callback) {
    if (typeof encoding === "function") {
      callback = encoding;
      encoding = undefined;
    }
    if (chunk !== undefined && chunk !== null) {
      var bytes;
      if (typeof chunk === "string") bytes = bufferFrom(chunk, typeof encoding === "string" ? encoding : "utf8");
      else if (chunk instanceof Uint8Array) bytes = bufferFrom(chunk);
      else bytes = bufferFrom(String(chunk), "utf8");
      this._bodyChunks.push(bytes);
    }
    if (typeof callback === "function") callback();
    return true;
  };
  ClientRequest.prototype.end = function (chunk, encoding, callback) {
    if (typeof chunk === "function") {
      callback = chunk;
      chunk = undefined;
      encoding = undefined;
    } else if (typeof encoding === "function") {
      callback = encoding;
      encoding = undefined;
    }
    if (chunk !== undefined && chunk !== null) this.write(chunk, encoding);
    if (this._ended) {
      if (typeof callback === "function") callback();
      return this;
    }
    this._ended = true;
    if (typeof callback === "function") this.once("finish", callback);
    var self = this;
    setTimeout(function () {
      self._send();
    }, 0);
    return this;
  };
  ClientRequest.prototype._url = function () {
    var options = this._options;
    if (typeof options.url === "string") return options.url;
    var protocol = options.protocol || this._defaultProtocol || "http:";
    if (protocol.charAt(protocol.length - 1) !== ":") protocol += ":";
    var hostname = options.hostname || options.host || "localhost";
    var port = options.port;
    if (port !== undefined && port !== null && String(port) !== "") {
      if (String(hostname).indexOf(":") < 0 || /^\[[^\]]+\]$/.test(String(hostname))) {
        hostname = String(hostname) + ":" + String(port);
      }
    }
    var path = options.path || "/";
    if (String(path).charAt(0) !== "/") path = "/" + path;
    return protocol + "//" + hostname + path;
  };
  // 把一次已完成/失败的请求回放给等着的 ClientRequest（异步结果或同步兑底共用）。
  // 返回 true 表示还有后续（异步），false 表示已同步完成。
  function deliverRequestResult(self, result, failure) {
    if (self._aborted || self._destroyed) return;
    self.emit("finish");
    if (failure) {
      if (!failure.code && String(failure.message || "").indexOf("超时") >= 0) {
        failure.code = "ETIMEDOUT";
      }
      self.emit("error", failure);
      return;
    }
    var responseHeaders = {};
    if (result.headers && typeof result.headers === "object") {
      for (var name in result.headers) {
        if (!Object.prototype.hasOwnProperty.call(result.headers, name)) continue;
        var headerValue = result.headers[name];
        if (headerValue === undefined || headerValue === null) continue;
        responseHeaders[String(name).toLowerCase()] = String(headerValue);
      }
    }
    var response = new IncomingMessage(Number(result.status) || 0, responseHeaders, []);
    response.url = String(result.url || "");
    response.req = self;
    try {
      self.emit("response", response);
    } finally {
      response._deliver(typeof result.body === "string" ? result.body : "");
    }
  }
  ClientRequest.prototype._send = function () {
    if (this._aborted || this._destroyed) return;
    var body = this._bodyChunks.length
      ? BufferImpl.concat(this._bodyChunks).toString("utf8")
      : "";
    var headers = {};
    for (var key in this._headers) {
      if (!Object.prototype.hasOwnProperty.call(this._headers, key)) continue;
      var value = this._headers[key];
      if (value === undefined || value === null) continue;
      if (Array.isArray(value)) value = value.join(", ");
      var lower = String(key).toLowerCase();
      if (lower === "content-length" && body.length === 0) continue;
      headers[lower] = String(value);
    }
    var payload = {
      method: this.method,
      url: this._url(),
      headers: headers,
      body: body,
      timeoutMs: this._timeoutMs,
    };
    var self = this;
    // 优先走后台线程池：submit 立即返回，结果由宿主事件 `fetch_host` 回派。
    // 宿主不支持 fetch_host（旧版/单测）时回退同步 lx_http。
    if (typeof G.__zenithHostInvoke === "function" && !G.__NO_ASYNC_FETCH) {
      try {
        var raw = String(G.__zenithHostInvoke("fetch_host", JSON.stringify(payload)));
        var wrapped = JSON.parse(raw);
        if (wrapped && wrapped.ok && wrapped.value && wrapped.value.id !== undefined) {
          var id = wrapped.value.id;
          fetchPending[id] = function (result) {
            if (result.ok) deliverRequestResult(self, result.value, null);
            else {
              var err = new Error(String(result.error || "HTTP 请求失败"));
              if (String(result.error || "").indexOf("超时") >= 0) err.code = "ETIMEDOUT";
              deliverRequestResult(self, null, err);
            }
          };
          return;
        }
        if (wrapped && !wrapped.ok) {
          var msg = String((wrapped && wrapped.error) || "HTTP 请求失败");
          // 宿主没有 fetch_host（旧版 / 单测桩）：回退同步 lx_http。
          if (msg.indexOf("未知宿主调用") < 0 && msg.indexOf("无宿主处理器") < 0) {
            deliverRequestResult(self, null, new Error(msg));
            return;
          }
        }
      } catch (error) {
        // 落到同步分支。
      }
    }
    var result = null;
    var failure = null;
    try {
      if (typeof G.__zenithHostInvoke !== "function") {
        throw new Error("宿主 HTTP 桥不可用");
      }
      var wrappedSync = JSON.parse(String(G.__zenithHostInvoke("lx_http", JSON.stringify(payload))));
      if (!wrappedSync || !wrappedSync.ok) throw new Error((wrappedSync && wrappedSync.error) || "HTTP 请求失败");
      result = wrappedSync.value;
      if (!result || typeof result !== "object") throw new Error("HTTP 宿主返回格式错误");
      // 新宿主：lx_http 也走 task::shared() 异步回派（返回 {async: id}）。
      if (typeof result.async === "number") {
        var lxId = result.async;
        lxHttpPending[lxId] = function (evt) {
          if (evt.ok) {
            deliverRequestResult(self, evt.value, null);
          } else {
            var err = new Error(String(evt.error || "HTTP 请求失败"));
            if (String(evt.error || "").indexOf("超时") >= 0) err.code = "ETIMEDOUT";
            deliverRequestResult(self, null, err);
          }
        };
        return;
      }
    } catch (error) {
      failure = error;
    }
    deliverRequestResult(self, result, failure);
  };
  ClientRequest.prototype.abort = function () {
    if (this._aborted) return;
    this._aborted = true;
    this.emit("abort");
    this.destroy();
  };
  ClientRequest.prototype.destroy = function (error) {
    if (this._destroyed) return this;
    this._destroyed = true;
    if (error) this.emit("error", error);
    this.emit("close");
    return this;
  };

  function Agent(options) {
    this.options = options || {};
    this.maxSockets = Infinity;
    this.sockets = [];
    this.requests = [];
  }
  Agent.defaultMaxSockets = Infinity;

  function normalizeRequestArgs(defaultProtocol, args) {
    var first = args[0];
    var options = {};
    var callback;
    if (typeof first === "string") {
      var parsed = urlParse(first);
      options = {
        protocol: parsed.protocol || defaultProtocol,
        hostname: parsed.hostname,
        host: parsed.host,
        port: parsed.port,
        path: parsed.path || "/",
      };
      if (typeof args[1] === "function") callback = args[1];
      else {
        if (args[1] && typeof args[1] === "object") {
          for (var key in args[1]) {
            if (Object.prototype.hasOwnProperty.call(args[1], key)) options[key] = args[1][key];
          }
        }
        if (typeof args[2] === "function") callback = args[2];
      }
    } else if (first && typeof first === "object") {
      options = first;
      if (typeof args[1] === "function") callback = args[1];
      else if (args[1] && typeof args[1] === "object") {
        for (var key2 in args[1]) {
          if (Object.prototype.hasOwnProperty.call(args[1], key2)) options[key2] = args[1][key2];
        }
        if (typeof args[2] === "function") callback = args[2];
      }
    } else if (typeof first === "function") {
      callback = first;
    }
    return { options: options, callback: callback };
  }

  function makeRequestModule(defaultProtocol) {
    var mod = {
      Agent: Agent,
      globalAgent: new Agent(),
      STATUS_CODES: {},
      METHODS: ["GET", "HEAD", "POST", "PUT", "DELETE", "OPTIONS", "PATCH"],
    };
    mod.request = function () {
      var normalized = normalizeRequestArgs(defaultProtocol, arguments);
      return new ClientRequest(normalized.options, defaultProtocol, normalized.callback);
    };
    mod.get = function () {
      var request = mod.request.apply(null, arguments);
      request.end();
      return request;
    };
    mod.createServer = function () {
      return {
        listen: function () {
          return this;
        },
        close: function () {},
        on: function () {
          return this;
        },
      };
    };
    return mod;
  }

  var httpMod = makeRequestModule("http:");
  var httpsMod = makeRequestModule("https:");

  // -------------------------------------------------------------------------
  // crypto（AES / md5 / randomBytes / hash）——纯计算交宿主 Rust（lx_crypto）
  // -------------------------------------------------------------------------
  //
  // Electron 渲染层（webpack external）`require("crypto")` 用到：
  // - `createCipheriv(mode, key, iv)` / `createDecipheriv(...)`：`aes-*-cbc` / `aes-*-ecb`
  // - `createHash("md5")`（链式 `.update(...).digest(enc)`）
  // - `randomBytes(n)`、`constants`（RSA 等，目前未实现）
  // 原先这些落到链桩（`chain()`），`wbdCrypto.buildParam` 的 AES 输出为空串，
  // 酷我排行榜接口 `data=`、`sign=` 为空 → 服务端 PARAM_ERROR → `JSON.parse` 空 body。
  function hostCrypto(payload) {
    if (typeof G.__zenithHostInvoke !== "function") {
      throw new Error("crypto 宿主不可用");
    }
    var raw = String(G.__zenithHostInvoke("lx_crypto", JSON.stringify(payload)));
    var wrapped;
    try {
      wrapped = JSON.parse(raw);
    } catch (error) {
      throw new Error("lx_crypto 返回格式错误");
    }
    if (!wrapped || !wrapped.ok) {
      throw new Error(String((wrapped && wrapped.error) || "crypto 调用失败"));
    }
    return wrapped.value;
  }

  function makeCipher(encrypt, mode, key, iv) {
    var chunks = [];
    var api = {
      update: function (chunk, encoding) {
        if (typeof chunk === "string") chunks.push(bufferFrom(chunk, encoding || "utf8"));
        else chunks.push(bufferFrom(chunk));
        // 与 Node 的 update 返回加密片段不同，这里把实际计算推迟到 final：
        // update 返回空 Buffer，final 返回完整结果（`Buffer.concat([update, final])`
        // 的调用方式结果一致）。
        return wrapBuffer(new Uint8Array(0));
      },
      final: function () {
        var input = BufferImpl.concat(chunks);
        var result = hostCrypto({
          op: encrypt ? "aes-encrypt" : "aes-decrypt",
          mode: String(mode || "aes-128-cbc").toLowerCase(),
          enc: "base64",
          data: bytesToBase64(new Uint8Array(input)),
          key: bytesToHex(new Uint8Array(key instanceof Uint8Array ? key : bufferFrom(key || []))),
          iv: bytesToHex(new Uint8Array(iv instanceof Uint8Array ? iv : bufferFrom(iv || []))),
        });
        var encoded = result && result.value != null ? result.value : "";
        if (typeof encoded !== "string") encoded = String(encoded && encoded.value || "");
        return wrapBuffer(base64ToBytes(String(encoded)));
      },
      // 旧式 API 兼容（部分库会调用 setAutoPadding）
      setAutoPadding: function () { return api; },
    };
    return api;
  }

  function bytesToHex(bytes) {
    var hex = "";
    for (var i = 0; i < bytes.length; i++) {
      hex += (bytes[i] < 16 ? "0" : "") + bytes[i].toString(16);
    }
    return hex;
  }

  function makeHash(algo) {
    var name = String(algo || "md5").toLowerCase();
    if (name !== "md5") throw new Error("不支持的 hash 算法：" + name);
    var chunks = [];
    var hash = {
      update: function (data, encoding) {
        if (typeof data === "string") chunks.push(bufferFrom(data, encoding || "utf8"));
        else chunks.push(bufferFrom(data));
        return hash;
      },
      digest: function (encoding) {
        var input = BufferImpl.concat(chunks);
        var md5Result = hostCrypto({ op: "md5", enc: "base64", data: bytesToBase64(input) });
        var hex = String((md5Result && md5Result.value) || "");
        var bytes = wrapBuffer(hexToBytes(hex));
        if (!encoding) return bytes;
        return bytes.toString(String(encoding));
      },
    };
    return hash;
  }

  var cryptoMod = {
    constants: {
      RSA_NO_PADDING: 3,
      RSA_PKCS1_PADDING: 1,
      ENGINE_METHOD_ALL: 0,
    },
    createCipheriv: function (mode, key, iv) {
      return makeCipher(true, mode, key, iv);
    },
    createDecipheriv: function (mode, key, iv) {
      return makeCipher(false, mode, key, iv);
    },
    createHash: makeHash,
    randomBytes: function (size, callback) {
      var randomResult = hostCrypto({ op: "random-bytes", size: Number(size) || 0 });
      var hex = String((randomResult && randomResult.value) || "");
      var bytes = wrapBuffer(hexToBytes(hex));
      if (typeof callback === "function") { callback(null, bytes); return; }
      return bytes;
    },
    publicEncrypt: function () {
      throw new Error("crypto.publicEncrypt 尚未实现");
    },
  };

  // -------------------------------------------------------------------------
  // zlib（inflate / deflate / deflateRaw）——纯计算交宿主 Rust（lx_zlib）
  // -------------------------------------------------------------------------
  function hostZlib(payload) {
    if (typeof G.__zenithHostInvoke !== "function") {
      throw new Error("zlib 宿主不可用");
    }
    var raw = String(G.__zenithHostInvoke("lx_zlib", JSON.stringify(payload)));
    var wrapped = JSON.parse(raw);
    if (!wrapped || !wrapped.ok) {
      throw new Error(String((wrapped && wrapped.error) || "zlib 调用失败"));
    }
    return wrapped.value;
  }

  function zlibOp(op, data, callback) {
    try {
      var input = typeof data === "string" ? bufferFrom(data) : data;
      var result = hostZlib({ op: op, data: bytesToBase64(new Uint8Array(input)) });
      var encoded = result && result.value != null ? result.value : "";
      if (typeof encoded !== "string") encoded = String(encoded && encoded.value || "");
      var out = wrapBuffer(base64ToBytes(String(encoded)));
      if (typeof callback === "function") {
        callback(null, out);
        return;
      }
      return out;
    } catch (error) {
      if (typeof callback === "function") { callback(error); return; }
      throw error;
    }
  }

  var zlibMod = {
    constants: { Z_SYNC_FLUSH: 2, Z_BEST_COMPRESSION: 9 },
    inflate: function (data, options, callback) {
      if (typeof options === "function") { callback = options; }
      return zlibOp("inflate", data, callback);
    },
    deflate: function (data, options, callback) {
      if (typeof options === "function") { callback = options; }
      return zlibOp("deflate", data, callback);
    },
    deflateRaw: function (data, options, callback) {
      if (typeof options === "function") { callback = options; }
      return zlibOp("deflate-raw", data, callback);
    },
  };

  // -------------------------------------------------------------------------
  // 导出到全局 require
  // -------------------------------------------------------------------------
  var bufferMod = { Buffer: BufferImpl };
  var eventsMod = EventEmitter;
  var realMods = {
    buffer: bufferMod,
    events: eventsMod,
    http: httpMod,
    https: httpsMod,
    querystring: querystringMod,
    stream: streamMod,
    string_decoder: stringDecoderMod,
    url: urlMod,
    util: utilMod,
    zlib: zlibMod,
    crypto: cryptoMod,
  };
  var oldRequire = typeof G.require === "function" ? G.require : null;
  G.Buffer = BufferImpl;
  G.require = function (name) {
    var key = String(name).replace(/^node:/, "");
    if (Object.prototype.hasOwnProperty.call(realMods, key)) return realMods[key];
    if (oldRequire) return oldRequire(name);
    throw new Error("Cannot find module '" + String(name) + "'");
  };
  try {
    Object.defineProperty(G, "__nodeShimReady", { value: true, configurable: true });
  } catch (_) {}
})();
