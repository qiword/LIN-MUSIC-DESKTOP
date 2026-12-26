//! 浏览器 DOM API 的 JS 侧实现（覆盖 `__zenithDom` 原语）。
//!
//! Rust 只暴露节点 id 级原语；这里补齐 `Node`/`Element`/`Document`/`EventTarget`、
//! `classList`/`style`/`dataset`、选择器匹配、`innerHTML`、事件派发等。
//! 所有节点状态都写回 Rust Arena，因此布局/渲染管线能直接读取。
(function () {
  "use strict";
  const zn = globalThis.__zenithDom;
  if (!zn) throw new Error("__zenithDom bridge missing");

  const ELEMENT_NODE = 1;
  const TEXT_NODE = 3;
  const COMMENT_NODE = 8;
  const DOCUMENT_NODE = 9;
  const DOCUMENT_FRAGMENT_NODE = 11;

  // ---------------------------------------------------------------------------
  // EventTarget / Event
  // ---------------------------------------------------------------------------
  class Event {
    constructor(type, init) {
      init = init || {};
      this.type = String(type);
      this.bubbles = !!init.bubbles;
      this.cancelable = !!init.cancelable;
      this.composed = !!init.composed;
      this.defaultPrevented = false;
      this.target = null;
      this.currentTarget = null;
      this.srcElement = null;
      this.eventPhase = 0;
      this.timeStamp = Date.now();
      this.isTrusted = false;
      this.composedPath = this.composedPath.bind(this);
      this._stop = false;
      this._stopImmediate = false;
      this._path = [];
    }
    composedPath() {
      return this._path ? this._path.slice() : [];
    }
    preventDefault() {
      if (this.cancelable) this.defaultPrevented = true;
    }
    stopPropagation() {
      this._stop = true;
    }
    stopImmediatePropagation() {
      this._stop = true;
      this._stopImmediate = true;
    }
    get returnValue() {
      return !this.defaultPrevented;
    }
    set returnValue(value) {
      if (value === false) this.preventDefault();
    }
    get cancelBubble() {
      return this._stop;
    }
    set cancelBubble(value) {
      if (value) this._stop = true;
    }
  }

  class CustomEvent extends Event {
    constructor(type, init) {
      super(type, init);
      this.detail = init && init.detail !== undefined ? init.detail : null;
    }
  }

  class UIEvent extends Event {
    constructor(type, init) {
      super(type, init);
      this.view = (init && init.view) || null;
      this.detail = (init && init.detail) || 0;
    }
  }

  class MouseEvent extends UIEvent {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.clientX = init.clientX || 0;
      this.clientY = init.clientY || 0;
      this.screenX = init.screenX || 0;
      this.screenY = init.screenY || 0;
      this.pageX = init.pageX !== undefined ? init.pageX : this.clientX;
      this.pageY = init.pageY !== undefined ? init.pageY : this.clientY;
      this.offsetX = init.offsetX || 0;
      this.offsetY = init.offsetY || 0;
      this.button = init.button || 0;
      this.buttons = init.buttons || 0;
      this.relatedTarget = init.relatedTarget || null;
      this.ctrlKey = !!init.ctrlKey;
      this.shiftKey = !!init.shiftKey;
      this.altKey = !!init.altKey;
      this.metaKey = !!init.metaKey;
      this.deltaX = init.deltaX || 0;
      this.deltaY = init.deltaY || 0;
      this.deltaZ = init.deltaZ || 0;
      this.deltaMode = init.deltaMode || 0;
      this.pointerId = init.pointerId !== undefined ? init.pointerId : 1;
      this.pointerType = init.pointerType || "mouse";
      this.isPrimary = init.isPrimary !== false;
      this.width = init.width || 1;
      this.height = init.height || 1;
      this.pressure = init.pressure || 0;
      this.tiltX = init.tiltX || 0;
      this.tiltY = init.tiltY || 0;
    }
  }

  class PointerEvent extends MouseEvent {}
  class WheelEvent extends MouseEvent {}

  class KeyboardEvent extends UIEvent {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.key = init.key || "";
      this.code = init.code || "";
      this.keyCode = init.keyCode || 0;
      this.charCode = init.charCode || 0;
      this.which = init.which || init.keyCode || 0;
      this.location = init.location || 0;
      this.ctrlKey = !!init.ctrlKey;
      this.shiftKey = !!init.shiftKey;
      this.altKey = !!init.altKey;
      this.metaKey = !!init.metaKey;
      this.repeat = !!init.repeat;
      this.isComposing = !!init.isComposing;
    }
    getModifierState(key) {
      if (key === "Control") return this.ctrlKey;
      if (key === "Shift") return this.shiftKey;
      if (key === "Alt") return this.altKey;
      if (key === "Meta") return this.metaKey;
      return false;
    }
  }

  class InputEvent extends UIEvent {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.data = init.data === undefined ? null : init.data;
      this.inputType = init.inputType || "";
      this.isComposing = !!init.isComposing;
      this.dataTransfer = init.dataTransfer || null;
    }
  }

  class FocusEvent extends UIEvent {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.relatedTarget = init.relatedTarget || null;
    }
  }

  class DragEvent extends MouseEvent {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.dataTransfer = init.dataTransfer || null;
    }
  }

  class ErrorEvent extends Event {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.message = init.message || "";
      this.error = init.error !== undefined ? init.error : null;
      this.filename = init.filename || "";
      this.lineno = init.lineno || 0;
      this.colno = init.colno || 0;
    }
  }

  class PromiseRejectionEvent extends Event {
    constructor(type, init) {
      super(type, init);
      init = init || {};
      this.promise = init.promise || null;
      this.reason = init.reason;
    }
  }

  class EventTarget {
    constructor() {
      this.__listeners = null;
    }
    addEventListener(type, listener, options) {
      if (listener === null || listener === undefined) return;
      let capture = false;
      let once = false;
      let passive = false;
      let signal = null;
      if (typeof options === "boolean") {
        capture = options;
      } else if (options && typeof options === "object") {
        capture = !!options.capture;
        once = !!options.once;
        passive = !!options.passive;
        signal = options.signal || null;
      }
      if (signal && signal.aborted) return;
      if (!this.__listeners) this.__listeners = new Map();
      const key = String(type);
      let list = this.__listeners.get(key);
      if (!list) {
        list = [];
        this.__listeners.set(key, list);
      }
      for (const entry of list) {
        if (entry.listener === listener && entry.capture === capture) return;
      }
      const entry = { listener, capture, once, passive };
      list.push(entry);
      if (signal && typeof signal.addEventListener === "function") {
        const self = this;
        signal.addEventListener(
          "abort",
          function () {
            self.removeEventListener(type, listener, capture);
          },
          { once: true }
        );
      }
    }
    removeEventListener(type, listener, options) {
      let capture = false;
      if (typeof options === "boolean") capture = options;
      else if (options && typeof options === "object") capture = !!options.capture;
      const list = this.__listeners && this.__listeners.get(String(type));
      if (!list) return;
      for (let i = 0; i < list.length; i++) {
        if (list[i].listener === listener && list[i].capture === capture) {
          list.splice(i, 1);
          return;
        }
      }
    }
    dispatchEvent(event) {
      return dispatchEventOn(this, event);
    }
  }

  class AbortSignal extends EventTarget {
    constructor() {
      super();
      this.aborted = false;
      this.reason = undefined;
      this.onabort = null;
    }
    throwIfAborted() {
      if (this.aborted) throw this.reason || new Error("Aborted");
    }
    static abort(reason) {
      const signal = new AbortSignal();
      signal.aborted = true;
      signal.reason = reason || new Error("Aborted");
      return signal;
    }
    static timeout(ms) {
      const signal = new AbortSignal();
      const timer = setTimeout(() => {
        signal.aborted = true;
        signal.reason = new Error("Timeout");
        try {
          signal.dispatchEvent(new Event("abort"));
        } catch (_) {}
      }, ms);
      if (timer && typeof timer.unref === "function") timer.unref();
      return signal;
    }
  }

  class AbortController {
    constructor() {
      this.signal = new AbortSignal();
    }
    abort(reason) {
      if (this.signal.aborted) return;
      this.signal.aborted = true;
      this.signal.reason = reason || new Error("Aborted");
      this.signal.dispatchEvent(new Event("abort"));
    }
  }

  function eventPathOf(target) {
    const path = [];
    let node = target;
    let guard = 0;
    while (node && guard < 10000) {
      path.push(node);
      let parent = null;
      if (node === globalThis) {
        parent = null;
      } else if (node instanceof Document) {
        parent = null;
      } else if (typeof node.parentNode !== "undefined") {
        parent = node.parentNode;
      }
      if (!parent) break;
      node = parent;
      guard++;
    }
    const top = path[path.length - 1];
    if (top instanceof Document && globalThis.window === globalThis) {
      path.push(globalThis);
    }
    return path;
  }

  function invokeListeners(node, event, capture) {
    const eventType = event.type;
    const map = node && node.__listeners;
    if (!map) return;
    const list = map.get(eventType);
    if (!list || list.length === 0) return;
    const snapshot = list.slice();
    for (const entry of snapshot) {
      if (entry.capture !== capture) continue;
      if (!entry.listener) continue;
      if (event._stopImmediate) break;
      try {
        if (typeof entry.listener === "function") {
          entry.listener.call(node, event);
        } else if (entry.listener && typeof entry.listener.handleEvent === "function") {
          entry.listener.handleEvent(event);
        }
      } catch (error) {
        reportError(error, "event listener " + eventType);
      }
      if (entry.once) {
        const index = list.indexOf(entry);
        if (index >= 0) list.splice(index, 1);
      }
    }
  }

  function invokeInlineHandler(node, event) {
    if (node === globalThis || !node) return;
    const key = "on" + event.type;
    let handler = null;
    try {
      handler = node[key];
    } catch (_) {
      handler = null;
    }
    if (typeof handler !== "function") return;
    try {
      handler.call(node, event);
    } catch (error) {
      reportError(error, "inline handler " + key);
    }
  }

  function reportError(error, context) {
    try {
      let text;
      if (error && typeof error === "object") {
        const message = typeof error.message === "string" ? error.message : "";
        const stack = typeof error.stack === "string" ? error.stack : "";
        text = (message ? String(error.name || "Error") + ": " + message : String(error)) + (stack ? "\n" + stack : "");
      } else {
        text = String(error);
      }
      if (globalThis.console && typeof console.error === "function") {
        console.error("[zenith-runtime] " + context + ":", text);
      } else {
        zn.log("[zenith-runtime] " + context + ": " + text);
      }
    } catch (_) {}
  }

  function dispatchEventOn(target, event) {
    if (!(event instanceof Event)) {
      const type = event && event.type ? event.type : "event";
      const wrapped = new Event(type, event);
      if (event && typeof event === "object") {
        for (const key of Object.keys(event)) {
          if (key !== "type") wrapped[key] = event[key];
        }
      }
      event = wrapped;
    }
    const path = eventPathOf(target);
    event._path = path.slice();
    event.target = target;
    event.srcElement = target;
    // capture phase: outermost → target
    event.eventPhase = 1;
    for (let i = path.length - 1; i >= 0 && !event._stop; i--) {
      event.currentTarget = path[i];
      invokeListeners(path[i], event, true);
      if (event._stopImmediate) break;
    }
    // bubble phase: target → outermost
    if (!event._stop) {
      event.eventPhase = 2;
      for (let i = 0; i < path.length && !event._stop; i++) {
        const node = path[i];
        const isTarget = i === 0;
        event.currentTarget = node;
        if (!isTarget && !event.bubbles) continue;
        invokeListeners(node, event, false);
        if (!event._stopImmediate) invokeInlineHandler(node, event);
        if (event._stopImmediate) break;
      }
    }
    event.eventPhase = 0;
    event.currentTarget = null;
    // label 默认行为：点击 label 或其内部节点激活关联控件（原生 input 可能为
    // display:none，靠 <label for> 触发 checked 变化与 input 事件）。
    if (!event.defaultPrevented && event.type === "click") {
      activateLabelControl(target);
    }
    return !event.defaultPrevented;
  }

  function activateLabelControl(target) {
    if (!target || target.nodeType !== 1) return;
    const targetTag = String(target.tagName || "").toLowerCase();
    if (
      targetTag === "input" || targetTag === "select" || targetTag === "textarea" ||
      targetTag === "button" || targetTag === "a"
    ) return;
    let cursor = target.__id;
    let labelId = -1;
    let guard = 0;
    while (cursor !== undefined && cursor !== null && cursor >= 0 && guard++ < 1000) {
      if (zn.nodeType(cursor) === ELEMENT_NODE && zn.tagName(cursor) === "label") {
        labelId = cursor;
        break;
      }
      cursor = zn.parent(cursor);
    }
    if (labelId < 0) return;
    let control = null;
    const forId = zn.getAttribute(labelId, "for");
    if (forId) {
      control = document.getElementById(forId);
    } else {
      for (const id of descendantsOf(labelId)) {
        if (zn.nodeType(id) !== ELEMENT_NODE) continue;
        const t = zn.tagName(id);
        if (t === "input" || t === "select" || t === "textarea" || t === "button") {
          control = wrap(id);
          break;
        }
      }
    }
    if (!control) return;
    if (zn.getAttribute(control.__id, "disabled") !== null) return;
    const controlTag = String(control.tagName || "").toLowerCase();
    if (controlTag === "input") {
      const type = String(control.getAttribute("type") || "text").toLowerCase();
      if (type === "checkbox") {
        control.checked = !control.checked;
        control.dispatchEvent(new Event("input", { bubbles: true }));
        control.dispatchEvent(new Event("change", { bubbles: true }));
        return;
      }
      if (type === "radio") {
        if (control.checked) return;
        const name = zn.getAttribute(control.__id, "name");
        if (name) {
          for (const group of document.getElementsByName(name)) {
            if (group !== control && group.__id !== undefined) group.checked = false;
          }
        }
        control.checked = true;
        control.dispatchEvent(new Event("input", { bubbles: true }));
        control.dispatchEvent(new Event("change", { bubbles: true }));
        return;
      }
    }
    if (typeof control.focus === "function") control.focus();
  }

  // ---------------------------------------------------------------------------
  // wrapping / wrappers cache
  // ---------------------------------------------------------------------------
  const wrappers = new Map();

  function elementChildrenOf(id) {
    const out = [];
    for (const childId of zn.children(id)) {
      if (zn.nodeType(childId) === ELEMENT_NODE) out.push(childId);
    }
    return out;
  }

  function siblingOf(id, direction) {
    const parent = zn.parent(id);
    if (parent < 0) return null;
    const siblings = zn.children(parent);
    const index = siblings.indexOf(id);
    if (index < 0) return null;
    const target = siblings[index + direction];
    return target === undefined ? null : target;
  }

  function wrap(id) {
    if (id === null || id === undefined || id < 0) return null;
    const cached = wrappers.get(id);
    if (cached) return cached;
    const nodeType = zn.nodeType(id);
    let instance;
    if (nodeType === ELEMENT_NODE) {
      const tag = zn.tagName(id);
      const Ctor = TAG_CLASSES[tag] || HTMLElement;
      instance = new Ctor(id);
    } else if (nodeType === TEXT_NODE) {
      instance = new Text(id);
    } else if (nodeType === COMMENT_NODE) {
      instance = new Comment(id);
    } else if (nodeType === DOCUMENT_NODE) {
      instance = new Document(id);
    } else {
      instance = new Node(id);
    }
    wrappers.set(id, instance);
    return instance;
  }

  // ---------------------------------------------------------------------------
  // Node / CharacterData / Element / Document
  // ---------------------------------------------------------------------------
  class Node extends EventTarget {
    constructor(id) {
      super();
      this.__id = id;
    }
    get nodeType() {
      return zn.nodeType(this.__id);
    }
    get nodeName() {
      const type = zn.nodeType(this.__id);
      if (type === ELEMENT_NODE) return zn.tagName(this.__id).toUpperCase();
      if (type === TEXT_NODE) return "#text";
      if (type === COMMENT_NODE) return "#comment";
      if (type === DOCUMENT_NODE) return "#document";
      return "";
    }
    get nodeValue() {
      const type = zn.nodeType(this.__id);
      if (type === TEXT_NODE || type === COMMENT_NODE) return zn.textData(this.__id);
      return null;
    }
    set nodeValue(value) {
      const type = zn.nodeType(this.__id);
      if (type === TEXT_NODE || type === COMMENT_NODE) {
        zn.setTextData(this.__id, value === null || value === undefined ? "" : String(value));
      }
    }
    get parentNode() {
      const parent = zn.parent(this.__id);
      if (parent >= 0) return wrap(parent);
      return this.__fragmentParent || null;
    }
    get parentElement() {
      const parent = this.parentNode;
      return parent && parent.nodeType === ELEMENT_NODE ? parent : null;
    }
    get childNodes() {
      if (this.__isFragment) return this.__children.slice();
      return zn.children(this.__id).map(wrap);
    }
    get firstChild() {
      if (this.__isFragment) return this.__children[0] || null;
      const children = zn.children(this.__id);
      return children.length ? wrap(children[0]) : null;
    }
    get lastChild() {
      if (this.__isFragment) return this.__children[this.__children.length - 1] || null;
      const children = zn.children(this.__id);
      return children.length ? wrap(children[children.length - 1]) : null;
    }
    get nextSibling() {
      if (this.__fragmentParent) {
        const list = this.__fragmentParent.__children;
        const index = list.indexOf(this);
        return index >= 0 && index + 1 < list.length ? list[index + 1] : null;
      }
      return wrap(siblingOf(this.__id, 1));
    }
    get previousSibling() {
      if (this.__fragmentParent) {
        const list = this.__fragmentParent.__children;
        const index = list.indexOf(this);
        return index > 0 ? list[index - 1] : null;
      }
      return wrap(siblingOf(this.__id, -1));
    }
    get ownerDocument() {
      if (zn.nodeType(this.__id) === DOCUMENT_NODE) return null;
      return document;
    }
    get isConnected() {
      let current = this.__id;
      let guard = 0;
      while (guard++ < 10000) {
        if (current === 0) return true;
        const parent = zn.parent(current);
        if (parent < 0) return false;
        current = parent;
      }
      return false;
    }
    get textContent() {
      return zn.textContent(this.__id);
    }
    set textContent(value) {
      const oldChildren = zn.children(this.__id);
      zn.setTextContent(this.__id, value === null || value === undefined ? "" : String(value));
      for (const child of oldChildren) wrappers.delete(child);
    }
    hasChildNodes() {
      return zn.children(this.__id).length > 0;
    }
    appendChild(child) {
      if (!child) throw new TypeError("appendChild: 参数不能为空");
      if (child instanceof DocumentFragment) {
        const nodes = child.childNodes.slice();
        for (const node of nodes) this.appendChild(node);
        return child;
      }
      zn.appendChild(this.__id, child.__id);
      child.__fragmentParent = null;
      return child;
    }
    insertBefore(child, reference) {
      if (!child) throw new TypeError("insertBefore: 参数不能为空");
      if (child instanceof DocumentFragment) {
        const nodes = child.childNodes.slice();
        for (const node of nodes) this.insertBefore(node, reference);
        return child;
      }
      if (reference === null || reference === undefined) return this.appendChild(child);
      zn.insertBefore(this.__id, child.__id, reference.__id);
      child.__fragmentParent = null;
      return child;
    }
    removeChild(child) {
      if (!child) throw new TypeError("removeChild: 参数不能为空");
      zn.removeChild(this.__id, child.__id);
      wrappers.delete(child.__id);
      return child;
    }
    replaceChild(newChild, oldChild) {
      this.insertBefore(newChild, oldChild);
      return this.removeChild(oldChild);
    }
    contains(other) {
      if (!other) return false;
      if (other === this) return true;
      if (typeof other.__id !== "number") return false;
      return zn.contains(this.__id, other.__id);
    }
    cloneNode(deep) {
      const cloned = zn.cloneNode(this.__id, !!deep);
      return cloned < 0 ? null : wrap(cloned);
    }
    getRootNode() {
      let node = this;
      while (node.parentNode) node = node.parentNode;
      return node;
    }
    remove() {
      const parent = this.parentNode;
      if (parent) parent.removeChild(this);
    }
    normalize() {
      const children = zn.children(this.__id).map(wrap);
      let previousText = null;
      for (const child of children) {
        if (child.nodeType === TEXT_NODE) {
          if (previousText) {
            previousText.nodeValue = previousText.nodeValue + child.nodeValue;
            child.remove();
          } else if (child.nodeValue === "") {
            child.remove();
          } else {
            previousText = child;
          }
        } else {
          previousText = null;
          if (child.nodeType === ELEMENT_NODE) child.normalize();
        }
      }
    }
    compareDocumentPosition(other) {
      if (this === other) return 0;
      let node = this;
      while (node) {
        if (node === other) return 20; // CONTAINED_BY | DOCUMENT_POSITION_CONTAINS
        node = node.parentNode;
      }
      return 4; // DISCONNECTED
    }
  }

  Node.prototype.ELEMENT_NODE = ELEMENT_NODE;
  Node.prototype.TEXT_NODE = TEXT_NODE;
  Node.prototype.COMMENT_NODE = COMMENT_NODE;
  Node.prototype.DOCUMENT_NODE = DOCUMENT_NODE;
  Node.prototype.DOCUMENT_FRAGMENT_NODE = DOCUMENT_FRAGMENT_NODE;

  class CharacterData extends Node {
    get data() {
      return zn.textData(this.__id);
    }
    set data(value) {
      zn.setTextData(this.__id, value === null || value === undefined ? "" : String(value));
    }
    get length() {
      return zn.textData(this.__id).length;
    }
    appendData(data) {
      this.data = this.data + String(data);
    }
    // Svelte 5 的锚点经常是 Text / Comment 节点，会在它们上调 before/after/replaceWith。
    before(...nodes) {
      const parent = this.parentNode;
      if (!parent) return;
      for (const node of nodes) {
        if (typeof node === "string") {
          parent.insertBefore(wrap(zn.createText(node)), this);
        } else if (node) {
          parent.insertBefore(node, this);
        }
      }
    }
    after(...nodes) {
      const parent = this.parentNode;
      if (!parent) return;
      const next = this.nextSibling;
      for (const node of nodes) {
        if (typeof node === "string") {
          parent.insertBefore(wrap(zn.createText(node)), next);
        } else if (node) {
          parent.insertBefore(node, next);
        }
      }
    }
    replaceWith(...nodes) {
      const parent = this.parentNode;
      if (!parent) return;
      const next = this.nextSibling;
      parent.removeChild(this);
      for (const node of nodes) {
        if (typeof node === "string") {
          parent.insertBefore(wrap(zn.createText(node)), next);
        } else if (node) {
          parent.insertBefore(node, next);
        }
      }
    }
  }
  class Text extends CharacterData {
    get wholeText() {
      return this.data;
    }
  }
  class Comment extends CharacterData {}

  class Element extends Node {
    get tagName() {
      return zn.tagName(this.__id).toUpperCase();
    }
    get nodeName() {
      return this.tagName;
    }
    get localName() {
      return zn.tagName(this.__id);
    }
    get id() {
      return zn.getAttribute(this.__id, "id") || "";
    }
    set id(value) {
      zn.setAttribute(this.__id, "id", String(value));
    }
    get className() {
      return zn.getAttribute(this.__id, "class") || "";
    }
    set className(value) {
      const text = String(value);
      if (text) zn.setAttribute(this.__id, "class", text);
      else zn.removeAttribute(this.__id, "class");
    }
    get classList() {
      if (!this.__classList) this.__classList = new DOMTokenList(this);
      return this.__classList;
    }
    get style() {
      if (!this.__style) this.__style = makeStyleProxy(this);
      return this.__style;
    }
    set style(value) {
      const style = this.style;
      if (typeof value === "string") style.cssText = value;
    }
    get dataset() {
      if (!this.__dataset) this.__dataset = makeDatasetProxy(this);
      return this.__dataset;
    }
    get attributes() {
      const list = [];
      for (const name of zn.attributeNames(this.__id)) {
        const value = zn.getAttribute(this.__id, name);
        list.push({ name, value: value === null ? "" : value });
      }
      list.item = function (index) {
        return this[index] || null;
      };
      list.getNamedItem = function (name) {
        for (const entry of this) if (entry.name === name) return entry;
        return null;
      };
      list.removeNamedItem = function (name) {
        zn.removeAttribute(this.__id, name);
      }.bind(this);
      return list;
    }
    get children() {
      return elementChildrenOf(this.__id).map(wrap);
    }
    get childElementCount() {
      return elementChildrenOf(this.__id).length;
    }
    get firstElementChild() {
      const children = elementChildrenOf(this.__id);
      return children.length ? wrap(children[0]) : null;
    }
    get lastElementChild() {
      const children = elementChildrenOf(this.__id);
      return children.length ? wrap(children[children.length - 1]) : null;
    }
    get nextElementSibling() {
      let id = siblingOf(this.__id, 1);
      while (id !== null && zn.nodeType(id) !== ELEMENT_NODE) id = siblingOf(id, 1);
      return wrap(id);
    }
    get previousElementSibling() {
      let id = siblingOf(this.__id, -1);
      while (id !== null && zn.nodeType(id) !== ELEMENT_NODE) id = siblingOf(id, -1);
      return wrap(id);
    }
    get innerHTML() {
      return serializeChildren(this.__id);
    }
    set innerHTML(html) {
      const oldChildren = zn.children(this.__id);
      for (const child of oldChildren) {
        zn.removeChild(this.__id, child);
        wrappers.delete(child);
      }
      const parsed = zn.parseFragment(
        html === null || html === undefined ? "" : String(html),
        this.__id
      );
      for (const nodeId of parsed) zn.appendChild(this.__id, nodeId);
    }
    get outerHTML() {
      return serializeNode(this.__id);
    }
    set outerHTML(html) {
      const parent = this.parentNode;
      if (!parent) return;
      const contextId = parent.nodeType === ELEMENT_NODE ? parent.__id : -1;
      const parsed = zn.parseFragment(String(html || ""), contextId);
      for (const nodeId of parsed) zn.insertBefore(parent.__id, nodeId, this.__id);
      parent.removeChild(this);
    }
    get innerText() {
      return zn.textContent(this.__id);
    }
    set innerText(value) {
      this.textContent = value;
    }
    get textContent() {
      return zn.textContent(this.__id);
    }
    set textContent(value) {
      const oldChildren = zn.children(this.__id);
      zn.setTextContent(this.__id, value === null || value === undefined ? "" : String(value));
      for (const child of oldChildren) wrappers.delete(child);
    }
    getAttribute(name) {
      const value = zn.getAttribute(this.__id, String(name).toLowerCase());
      return value === null ? null : value;
    }
    getAttributeNS(_ns, name) {
      return this.getAttribute(name);
    }
    setAttribute(name, value) {
      zn.setAttribute(this.__id, String(name).toLowerCase(), String(value));
    }
    setAttributeNS(_ns, name, value) {
      this.setAttribute(name, value);
    }
    removeAttribute(name) {
      zn.removeAttribute(this.__id, String(name).toLowerCase());
    }
    hasAttribute(name) {
      return zn.getAttribute(this.__id, String(name).toLowerCase()) !== null;
    }
    hasAttributes() {
      return zn.attributeNames(this.__id).length > 0;
    }
    getAttributeNames() {
      return zn.attributeNames(this.__id);
    }
    toggleAttribute(name, force) {
      const has = this.hasAttribute(name);
      const shouldHave = force === undefined ? !has : !!force;
      if (shouldHave) this.setAttribute(name, "");
      else this.removeAttribute(name);
      return shouldHave;
    }
    matches(selector) {
      return matchesSelector(this, selector);
    }
    webkitMatchesSelector(selector) {
      return matchesSelector(this, selector);
    }
    closest(selector) {
      let node = this;
      while (node && node.nodeType === ELEMENT_NODE) {
        if (matchesSelector(node, selector)) return node;
        node = node.parentElement;
      }
      return null;
    }
    querySelector(selector) {
      return querySelectorIn(this, selector, true);
    }
    querySelectorAll(selector) {
      return querySelectorIn(this, selector, false);
    }
    getElementsByClassName(names) {
      const wanted = String(names).split(/\s+/).filter(Boolean);
      const out = [];
      for (const descendant of descendantsOf(this.__id)) {
        if (zn.nodeType(descendant) !== ELEMENT_NODE) continue;
        if (wanted.every((name) => classListContains(descendant, name))) out.push(wrap(descendant));
      }
      return out;
    }
    getElementsByTagName(tag) {
      const wanted = String(tag).toLowerCase();
      const out = [];
      for (const descendant of descendantsOf(this.__id)) {
        if (zn.nodeType(descendant) !== ELEMENT_NODE) continue;
        if (wanted === "*" || zn.tagName(descendant) === wanted) out.push(wrap(descendant));
      }
      return out;
    }
    append(...nodes) {
      for (const node of nodes) {
        if (typeof node === "string") {
          const textId = zn.createText(node);
          zn.appendChild(this.__id, textId);
        } else if (node) {
          this.appendChild(node);
        }
      }
    }
    prepend(...nodes) {
      const first = this.firstChild;
      for (const node of nodes) {
        if (typeof node === "string") {
          const textId = zn.createText(node);
          if (first) zn.insertBefore(this.__id, textId, first.__id);
          else zn.appendChild(this.__id, textId);
        } else if (node) {
          if (first) this.insertBefore(node, first);
          else this.appendChild(node);
        }
      }
    }
    replaceChildren(...nodes) {
      for (const child of zn.children(this.__id)) {
        zn.removeChild(this.__id, child);
        wrappers.delete(child);
      }
      this.append(...nodes);
    }
    before(...nodes) {
      const parent = this.parentNode;
      if (!parent) return;
      for (const node of nodes) {
        if (typeof node === "string") {
          const textId = zn.createText(node);
          zn.insertBefore(parent.__id, textId, this.__id);
        } else if (node) {
          parent.insertBefore(node, this);
        }
      }
    }
    after(...nodes) {
      const parent = this.parentNode;
      if (!parent) return;
      const next = this.nextSibling;
      for (const node of nodes) {
        if (typeof node === "string") {
          const textId = zn.createText(node);
          if (next) zn.insertBefore(parent.__id, textId, next.__id);
          else zn.appendChild(parent.__id, textId);
        } else if (node) {
          if (next) parent.insertBefore(node, next);
          else parent.appendChild(node);
        }
      }
    }
    replaceWith(...nodes) {
      const parent = this.parentNode;
      if (!parent) return;
      this.before(...nodes);
      parent.removeChild(this);
    }
    insertAdjacentHTML(position, html) {
      const pos = String(position).toLowerCase();
      const contextNode = (pos === "beforebegin" || pos === "afterend") ? this.parentNode : this;
      const parsed = zn.parseFragment(
        String(html || ""),
        contextNode && contextNode.nodeType === ELEMENT_NODE ? contextNode.__id : -1
      );
      if (pos === "beforebegin") {
        const parent = this.parentNode;
        if (parent) for (const nodeId of parsed) zn.insertBefore(parent.__id, nodeId, this.__id);
      } else if (pos === "afterbegin") {
        const first = this.firstChild;
        if (first) {
          const ordered = parsed.slice().reverse();
          for (const nodeId of ordered) zn.insertBefore(this.__id, nodeId, first.__id);
        } else {
          for (const nodeId of parsed) zn.appendChild(this.__id, nodeId);
        }
      } else if (pos === "beforeend") {
        for (const nodeId of parsed) zn.appendChild(this.__id, nodeId);
      } else if (pos === "afterend") {
        const parent = this.parentNode;
        if (parent) {
          const next = this.nextSibling;
          for (const nodeId of parsed) {
            if (next) zn.insertBefore(parent.__id, nodeId, next.__id);
            else zn.appendChild(parent.__id, nodeId);
          }
        }
      }
    }
    insertAdjacentElement(position, element) {
      const pos = String(position).toLowerCase();
      if (pos === "beforebegin") {
        if (this.parentNode) this.parentNode.insertBefore(element, this);
      } else if (pos === "afterbegin") {
        this.insertBefore(element, this.firstChild);
      } else if (pos === "beforeend") {
        this.appendChild(element);
      } else if (pos === "afterend") {
        if (this.parentNode) this.parentNode.insertBefore(element, this.nextSibling);
      }
      return element;
    }
    insertAdjacentText(position, text) {
      const textId = zn.createText(String(text));
      const wrapper = wrap(textId);
      this.insertAdjacentElement(position, wrapper);
    }
    focus() {
      if (this.__id === undefined || this.__id < 0) return;
      if (typeof globalThis.__zenithSetActiveElement === "function") {
        globalThis.__zenithSetActiveElement(this.__id);
      } else if (globalThis.document) {
        globalThis.document.activeElement = this;
      }
      if (zn && typeof zn.setFocus === "function") zn.setFocus(this.__id);
    }
    blur() {
      if (globalThis.document && globalThis.document.activeElement === this) {
        if (typeof globalThis.__zenithSetActiveElement === "function") {
          globalThis.__zenithSetActiveElement(-1);
        } else {
          globalThis.document.activeElement = globalThis.document.body || null;
        }
        if (zn && typeof zn.setFocus === "function") zn.setFocus(-1);
      }
    }
    click() {
      this.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    }
    select() {}
    scrollIntoView() {}
    getBoundingClientRect() {
      ensureLayoutFresh();
      const r = layoutRects.get(this.__id);
      return r ? rectOf(r.x, r.y, r.w, r.h) : rectOf(0, 0, 0, 0);
    }
    getClientRects() {
      return [];
    }
    get offsetWidth() {
      ensureLayoutFresh();
      const r = layoutRects.get(this.__id);
      return r ? Math.max(0, Math.round(r.w)) : 0;
    }
    get offsetHeight() {
      ensureLayoutFresh();
      const r = layoutRects.get(this.__id);
      return r ? Math.max(0, Math.round(r.h)) : 0;
    }
    get clientWidth() {
      ensureLayoutFresh();
      const r = layoutRects.get(this.__id);
      return r ? Math.max(0, Math.round(r.w)) : 0;
    }
    get clientHeight() {
      ensureLayoutFresh();
      const r = layoutRects.get(this.__id);
      return r ? Math.max(0, Math.round(r.h)) : 0;
    }
    // 布局会把滚动容器的子盒按 -scrollLeft/-scrollTop 平移（同浏览器
    // getBoundingClientRect 随滚动移动）。因此相对当前内容偏移的极值要加回
    // 自身滚动量才是内容盒真实尺寸；否则滚动后 scrollHeight 会随 scrollTop
    // 递减、max 变小，导致永远滚不到底。
    get scrollWidth() {
      ensureLayoutFresh();
      const r = layoutRects.get(this.__id);
      if (!r) return 0;
      const entry = scrollMeasureCache.get(this.__id);
      if (entry && entry.w !== undefined) return entry.w;
      const pad = scrollPads.get(this.__id);
      let content = 0;
      const visit = (id) => {
        const c = layoutRects.get(id);
        if (c) content = Math.max(content, c.x + c.w - r.x);
        const kids = zn.children(id);
        for (let i = 0; i < kids.length; i++) visit(kids[i]);
      };
      visit(this.__id);
      // 可滚动宽度 = max(自身宽度, 子内容最右 + 自身右内边距)。
      const box = Math.max(r.w, content + (pad ? pad.r : 0));
      const result = Math.round(Math.max(0, box + (this.__scrollLeft || 0)));
      const next = entry || {};
      next.w = result;
      scrollMeasureCache.set(this.__id, next);
      return result;
    }
    get scrollHeight() {
      ensureLayoutFresh();
      const r = layoutRects.get(this.__id);
      if (!r) return 0;
      // 滚动快路径下 layout_revision 不变（仅坐标平移），结果跨帧缓存；
      // 布局/样式/内容变化时由 __zenithSetRects 传入新 revision 清空。
      const entry = scrollMeasureCache.get(this.__id);
      if (entry && entry.h !== undefined) return entry.h;
      const pad = scrollPads.get(this.__id);
      let content = 0;
      const visit = (id) => {
        const c = layoutRects.get(id);
        if (c) content = Math.max(content, c.y + c.h - r.y);
        const kids = zn.children(id);
        for (let i = 0; i < kids.length; i++) visit(kids[i]);
      };
      visit(this.__id);
      // 浏览器可滚动区域包含容器自身 padding-bottom：不补上它，scrollTop 上限
      // 会比滚动条轨道的 max_scroll 少一截（表现为“拖到底也滚不到底部”）。
      const box = Math.max(r.h, content + (pad ? pad.b : 0));
      const result = Math.round(Math.max(0, box + (this.__scrollTop || 0)));
      const next = entry || {};
      next.h = result;
      scrollMeasureCache.set(this.__id, next);
      return result;
    }
    get offsetLeft() {
      ensureLayoutFresh();
      const r = layoutRects.get(this.__id);
      if (!r) return 0;
      const parent = this.offsetParent;
      const pr = parent && parent.__id !== undefined ? layoutRects.get(parent.__id) : null;
      return Math.round(pr ? r.x - pr.x : r.x);
    }
    get offsetTop() {
      ensureLayoutFresh();
      const r = layoutRects.get(this.__id);
      if (!r) return 0;
      const parent = this.offsetParent;
      const pr = parent && parent.__id !== undefined ? layoutRects.get(parent.__id) : null;
      return Math.round(pr ? r.y - pr.y : r.y);
    }
    get offsetParent() {
      // 浏览器语义：最近「定位祖先」（CSS `position != static` 的元素）。
      // 祖先链上的定位节点由布局侧 `collect_positioned_nodes` 同步到 `positionedNodes`。
      if (this === document.body || this === document.documentElement) return null;
      let node = this.parentElement;
      while (node) {
        if (node.__id !== undefined && positionedNodes.has(node.__id)) return node;
        node = node.parentElement;
      }
      return document.body || document.documentElement || null;
    }
    get scrollTop() {
      return this.__scrollTop || 0;
    }
    set scrollTop(value) {
      const max = Math.max(0, this.scrollHeight - this.clientHeight);
      const next = Math.min(Math.max(Number(value) || 0, 0), max);
      if (next === (this.__scrollTop || 0)) return;
      this.__scrollTop = next;
      if (typeof zn.setScroll === "function") {
        zn.setScroll(this.__id, next, this.__scrollLeft || 0);
      }
      this.dispatchEvent(new Event("scroll"));
    }
    get scrollLeft() {
      return this.__scrollLeft || 0;
    }
    set scrollLeft(value) {
      const max = Math.max(0, this.scrollWidth - this.clientWidth);
      const next = Math.min(Math.max(Number(value) || 0, 0), max);
      if (next === (this.__scrollLeft || 0)) return;
      this.__scrollLeft = next;
      if (typeof zn.setScroll === "function") {
        zn.setScroll(this.__id, this.__scrollTop || 0, next);
      }
      this.dispatchEvent(new Event("scroll"));
    }
    scrollTo(x, y) {
      if (typeof x === "object" && x) {
        if (x.top !== undefined) this.scrollTop = x.top;
        if (x.left !== undefined) this.scrollLeft = x.left;
      } else {
        this.scrollLeft = x;
        this.scrollTop = y;
      }
      this.dispatchEvent(new Event("scroll"));
    }
    scrollBy(x, y) {
      if (typeof x === "object" && x) {
        this.scrollLeft += x.left || 0;
        this.scrollTop += x.top || 0;
      } else {
        this.scrollLeft += x || 0;
        this.scrollTop += y || 0;
      }
    }
  }

  // 布局坐标表：由原生侧在每次布局后注入（id -> [x, y, w, h]）。
  // getBoundingClientRect / elementFromPoint 以它为准，使脚本能命中真实布局。
  const layoutRects = new Map();
  // 定位节点集合（CSS `position != static`）：布局侧每帧同步，供 `offsetParent` 找最近定位祖先。
  let positionedNodes = new Set();
  globalThis.__zenithSetPositionedNodes = function (ids) {
    const next = new Set();
    if (Array.isArray(ids)) {
      for (let i = 0; i < ids.length; i++) next.add(ids[i]);
    }
    positionedNodes = next;
    return positionedNodes.size;
  };
  // 按需同步布局：几何读取（clientHeight/offsetHeight/getBoundingClientRect...）
  // 必须先看到当前 DOM 的布局。DOM 变更后 layoutRects 还是上一帧的快照，读之前
  // 先问宿主布局是否过期，过期则同步重排并写回最新 rects。
  // 用重入深度防止递归重入。
  let ensureLayoutDepth = 0;
  function ensureLayoutFresh() {
    if (ensureLayoutDepth > 0) return;
    if (typeof zn.syncLayout !== "function") return;
    ensureLayoutDepth++;
    try {
      const payload = zn.syncLayout();
      if (typeof payload === "string" && payload.length > 0) {
        const data = JSON.parse(payload);
        if (data && Array.isArray(data.rects)) {
          globalThis.__zenithSetRects(data.rects, data.layoutRevision, data.epoch);
          if (Array.isArray(data.positioned)) {
            globalThis.__zenithSetPositionedNodes(data.positioned);
          }
        }
      }
    } catch (_) {
      // 布局钩子失败不应影响几何读取（退化为使用上一帧快照）。
    } finally {
      ensureLayoutDepth--;
    }
  }
  // scrollHeight/scrollWidth 缓存：key = 节点 id；layout_revision 变化时清空。
  // 滚动快路径（仅平移坐标）下跨帧复用，避免每帧递归整棵 DOM + 逐节点桥接调用。
  const scrollMeasureCache = new Map();
  let scrollMeasureLayoutRevision = -1;
  let scrollMeasureEpoch = -1;
  // 滚动容器自身下/右内边距（id -> {b, r}）：由 __zenithSetScrollPads 在重排时同步。
  const scrollPads = new Map();
  globalThis.__zenithSetScrollPads = function (entries) {
    scrollPads.clear();
    for (let i = 0; i < entries.length; i++) {
      const e = entries[i];
      scrollPads.set(e[0], { b: e[1] || 0, r: e[2] || 0 });
    }
    return scrollPads.size;
  };
  globalThis.__zenithWrapNode = function (id) {
    if (id === null || id === undefined || id < 0) return null;
    try { return wrap(id); } catch (_) { return null; }
  };
  globalThis.__zenithRectOf = function (id) {
    return layoutRects.get(id);
  };
  globalThis.__zenithSetRects = function (rects, layoutRevision, epoch) {
    if (
      (layoutRevision !== undefined && layoutRevision !== scrollMeasureLayoutRevision) ||
      (epoch !== undefined && epoch !== scrollMeasureEpoch)
    ) {
      if (layoutRevision !== undefined) scrollMeasureLayoutRevision = layoutRevision;
      if (epoch !== undefined) scrollMeasureEpoch = epoch;
      scrollMeasureCache.clear();
    }
    layoutRects.clear();
    for (let i = 0; i < rects.length; i++) {
      const r = rects[i];
      // 删除后重新插入：同一节点多个布局盒时保持最后一次（最上层）绘制顺序。
      if (layoutRects.has(r[0])) layoutRects.delete(r[0]);
      // r[5] 为命中标记（0=不可命中：visibility:hidden / pointer-events:none）；
      // 这类盒仍保留几何供 getBoundingClientRect/scrollHeight 用，但 elementFromPoint 跳过。
      // r[6..9] 为祖先 overflow 裁剪区交集 [x,y,w,h]（可选）；命中测试还要落在其中。
      layoutRects.set(r[0], {
        x: r[1],
        y: r[2],
        w: r[3],
        h: r[4],
        hit: r[5] !== 0,
        clip: r.length >= 10 ? { x: r[6], y: r[7], w: r[8], h: r[9] } : null,
      });
    }
    // 布局尺寸已更新：通知 ResizeObserver（uPlot 据此修正 canvas 尺寸）。
    if (typeof globalThis.__zenithNotifyResize === "function") {
      globalThis.__zenithNotifyResize();
    }
    return layoutRects.size;
  };
  globalThis.__zenithRectCount = function () {
    return layoutRects.size;
  };
  // 诊断：包装缓存条目数（节点移除后应跟着减少，防泄漏）。
  globalThis.__zenithWrapperCount = function () {
    return wrappers.size;
  };
  // 滚动快路径增量更新：只平移受影响节点的 x/y，不重建整张表、
  // 不清 scrollHeight/scrollWidth 缓存（仅平移时尺寸不变）。
  globalThis.__zenithShiftRects = function (entries, layoutRevision, epoch) {
    if (
      (layoutRevision !== undefined && layoutRevision !== scrollMeasureLayoutRevision) ||
      (epoch !== undefined && epoch !== scrollMeasureEpoch)
    ) {
      if (layoutRevision !== undefined) scrollMeasureLayoutRevision = layoutRevision;
      if (epoch !== undefined) scrollMeasureEpoch = epoch;
      scrollMeasureCache.clear();
    }
    for (let i = 0; i < entries.length; i++) {
      const e = entries[i];
      const r = layoutRects.get(e[0]);
      if (r) {
        r.x += e[1];
        r.y += e[2];
        if (r.clip && e.length >= 5) {
          r.clip.x += e[3];
          r.clip.y += e[4];
        }
      }
    }
    return layoutRects.size;
  };

  // 输入控件光标位置表：原生侧每次布局注入（node id -> [[utf16Offset, cssX], ...]）。
  // 鼠标按下/拖动时用它把客户端 x 换算成 UTF-16 光标下标，实现原生般的拖选。
  const caretXTables = new Map();
  globalThis.__zenithSetCaretXTables = function (entries) {
    caretXTables.clear();
    for (let i = 0; i < entries.length; i++) {
      caretXTables.set(entries[i][0], entries[i][1]);
    }
    return caretXTables.size;
  };


  // 当前正在进行的文本拖选（按下时记录锚点，移动时按方向扩选）。
  let __zenithTextDrag = null;

  // 最近一次 pointer/mouse move 命中的元素，用于合成 hover 语义事件。
  // 前端自绘标题栏按钮用 mouseover/mouseout / mouseenter/mouseleave 切换 hover class，
  // 而引擎只投递 mousemove/pointermove，所以在此按 target 变化补发这几类事件。
  let __zenithLastHoverTarget = null;

  // 按命中元素变化合成 hover 语义事件（mouseout/leave + mouseover/enter）。
  // 普通 mousemove 与原生侧布局/滚动后的 hover 重算共用同一个当前目标，
  // 目标未变时不重复派发。
  function __zenithSetHoverTarget(el, x, y) {
    if (__zenithLastHoverTarget === el) return;
    const prev = __zenithLastHoverTarget;
    if (prev) {
      try {
        prev.dispatchEvent(new MouseEvent("mouseout", {
          bubbles: true, cancelable: true, composed: true,
          clientX: x, clientY: y, relatedTarget: el,
        }));
        prev.dispatchEvent(new MouseEvent("mouseleave", {
          bubbles: false, cancelable: false, composed: true,
          clientX: x, clientY: y, relatedTarget: el,
        }));
      } catch (_) {}
    }
    if (el) {
      try {
        el.dispatchEvent(new MouseEvent("mouseover", {
          bubbles: true, cancelable: true, composed: true,
          clientX: x, clientY: y, relatedTarget: prev,
        }));
        el.dispatchEvent(new MouseEvent("mouseenter", {
          bubbles: false, cancelable: false, composed: true,
          clientX: x, clientY: y, relatedTarget: prev,
        }));
      } catch (_) {}
    }
    __zenithLastHoverTarget = el;
  }
  // 原生侧在 layout/scroll 后按新 hit_rects 重算 hover 时调用：nodeId 为元素 id，
  // -1 表示指针下无元素（只派发 mouseout/mouseleave）。
  globalThis.__zenithUpdateHoverTarget = function (nodeId, x, y) {
    let el = null;
    if (nodeId !== null && nodeId !== undefined && nodeId >= 0) {
      try { el = wrap(nodeId); } catch (_) { el = null; }
    }
    __zenithSetHoverTarget(el, x, y);
  };

  // 客户端 x → 可编辑控件内最近的 UTF-16 光标下标。光标表 x 为绝对 CSS 像素。
  function caretIndexAtPoint(el, x) {
    const table = caretXTables.get(el.__id);
    if (!table || table.length === 0) return null;
    let best = table[0][0];
    let bestDist = Math.abs(table[0][1] - x);
    for (let i = 1; i < table.length; i++) {
      const d = Math.abs(table[i][1] - x);
      if (d < bestDist) {
        bestDist = d;
        best = table[i][0];
      }
    }
    return best;
  }

  // 原生侧已完成命中测试（按布局绘制顺序取最上层覆盖盒）后，直接按节点 id
  // 派发指针事件：省掉每次输入在 JS 里扫描 rects 表并重新拼事件构造脚本。
  // 行为与 `document.elementFromPoint(x,y)` + 派发一致：命中文本/注释节点时
  // 向上找最近元素；找不到时退回该节点本身。
  globalThis.__zenithDispatchPointerAt = function (nodeId, ctorName, kind, x, y) {
    if (nodeId === null || nodeId === undefined || nodeId < 0) return "no-target";
    let cursor = nodeId;
    let guard = 0;
    let target = -1;
    while (guard++ < 10000) {
      const type = zn.nodeType(cursor);
      if (type === ELEMENT_NODE) {
        target = cursor;
        break;
      }
      if (type === DOCUMENT_NODE) break;
      const parent = zn.parent(cursor);
      if (parent < 0) break;
      cursor = parent;
    }
    if (target < 0) target = nodeId;
    const el = wrap(target);
    if (!el) return "no-target";

    // 原生风格拖选：在可编辑文本控件上按下记录锚点，移动时扩选。
    // 从右到左拖动时 focus 落在 start（direction=backward），caret 画在左端、
    // 选区高亮覆盖两端——这正是浏览器原生文本选择的行为。
    if (kind === "pointerdown" || kind === "mousedown") {
      if (isEditableTextControl(el)) {
        const idx = caretIndexAtPoint(el, x);
        if (idx !== null) {
          el.__selectionStart = idx;
          el.__selectionEnd = idx;
          el.__selectionDirection = "none";
          __zenithTextDrag = { el, anchor: idx };
          syncCaretIfActive(el);
        } else {
          __zenithTextDrag = null;
        }
      } else {
        __zenithTextDrag = null;
      }
    } else if (kind === "pointermove" || kind === "mousemove") {
      if (__zenithTextDrag) {
        const dragEl = __zenithTextDrag.el;
        const anchor = __zenithTextDrag.anchor;
        const idx = caretIndexAtPoint(dragEl, x);
        if (idx !== null) {
          dragEl.__selectionStart = idx < anchor ? idx : anchor;
          dragEl.__selectionEnd = idx < anchor ? anchor : idx;
          dragEl.__selectionDirection = idx < anchor ? "backward" : idx > anchor ? "forward" : "none";
          syncCaretIfActive(dragEl);
        }
      }
    } else if (
      kind === "pointerup" || kind === "mouseup" || kind === "click" ||
      kind === "pointercancel"
    ) {
      __zenithTextDrag = null;
    }

    // 合成 hover 语义事件：自绘标题栏/控制按钮用 mouseover/mouseout 与
    // mouseenter/mouseleave 切换 hover class（不是 CSS :hover）。引擎只投递
    // mousemove/pointermove，所以按命中元素变化补发这几类事件，
    // mouseover/mouseout 冒泡到监听容器，e.target 为当前命中元素。
    if (kind === "mousemove" || kind === "pointermove") {
      __zenithSetHoverTarget(el, x, y);
    }

    const Ctor = ctorName === "PointerEvent" ? PointerEvent : MouseEvent;
    const rect = el.__id !== undefined ? layoutRects.get(el.__id) : null;
    const init = {
      bubbles: true,
      cancelable: true,
      composed: true,
      clientX: x,
      clientY: y,
      screenX: x,
      screenY: y,
      // offsetX/offsetY 相对命中元素边框盒：SliderBar / ProgressBar 用
      // `event.offsetX / clientWidth` 计算点击位置，缺省为 0 会让点击总落到最左端。
      offsetX: rect ? x - rect.x : x,
      offsetY: rect ? y - rect.y : y,
      button: 0,
      buttons: kind === "pointerup" || kind === "mouseup" || kind === "click" ? 0 : 1,
      pointerId: 1,
      isPrimary: true,
    };
    el.dispatchEvent(new Ctor(kind, init));
    // 浏览器对 PointerEvent 还会派发兼容的 MouseEvent（pointerdown→mousedown、
    // pointermove→mousemove、pointerup→mouseup，随后才是 click）。宿主只投递
    // pointer* + click，SliderBar / ProgressBar 监听 @mousedown + document 上的
    // mousemove/mouseup，不补兼容事件时滑块完全拖不动。
    if (ctorName === "PointerEvent") {
      const compat =
        kind === "pointerdown" ? "mousedown" :
        kind === "pointermove" ? "mousemove" :
        kind === "pointerup" ? "mouseup" : "";
      if (compat) el.dispatchEvent(new MouseEvent(compat, init));
    }
    return (el.tagName || "?") + "#" + (el.id || "");
  };

  // 可编辑文本控件判定与原生 caret 选区同步：
  // 仅当活动元素是可编辑 input/textarea 时把选区（UTF-16 下标）交给 Rust 布局/绘制。
  function isEditableTextControl(el) {
    if (!el || el.__id === undefined || el.__id < 0) return false;
    const tag = String(el.tagName || "").toLowerCase();
    if (el.disabled || (el.getAttribute && el.getAttribute("readonly") !== null)) return false;
    if (tag === "textarea") return true;
    if (tag !== "input") return false;
    const type = String(el.getAttribute ? el.getAttribute("type") || "text" : "text").toLowerCase();
    return !(
      type === "button" || type === "submit" || type === "reset" || type === "checkbox" ||
      type === "radio" || type === "file" || type === "image" || type === "range" ||
      type === "color" || type === "hidden"
    );
  }

  function syncNativeCaret() {
    let node = -1;
    let start = 0;
    let end = 0;
    let focus = 0;
    const doc = globalThis.document;
    if (doc) {
      const el = doc.activeElement;
      if (isEditableTextControl(el)) {
        node = el.__id;
        const len = String(el.value || "").length;
        const rawStart = Number(el.selectionStart);
        const rawEnd = Number(el.selectionEnd);
        start = Number.isFinite(rawStart) ? Math.max(0, Math.min(len, Math.trunc(rawStart))) : len;
        end = Number.isFinite(rawEnd) ? Math.max(start, Math.min(len, Math.trunc(rawEnd))) : start;
        const direction = String(el.__selectionDirection || "none");
        focus = direction === "backward" ? start : end;
      }
    }
    try {
      zn.setCaret(node, start, end, focus);
    } catch (_) {}
  }

  function syncCaretIfActive(el) {
    const doc = globalThis.document;
    if (doc && el && doc.activeElement === el) syncNativeCaret();
  }

  // 指针锁定焦点：由 Rust 侧 `dispatch_pointer` 在 PointerDown 后调用，
  // 同步 JS `document.activeElement` 并派发 focus/blur 系列事件。
  globalThis.__zenithSetActiveElement = function (nodeId) {
    const doc = globalThis.document;
    if (!doc) return 0;
    const prev = doc.activeElement;
    const next = nodeId === null || nodeId === undefined || nodeId < 0 ? null : wrap(nodeId);
    const body = doc.body || null;
    if (prev && prev !== next && prev !== body) {
      doc.activeElement = body;
      try {
        prev.dispatchEvent(new FocusEvent("blur", { bubbles: false }));
        prev.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
      } catch (_) {}
    }
    if (next) {
      doc.activeElement = next;
      if (next !== prev) {
        try {
          next.dispatchEvent(new FocusEvent("focus", { bubbles: false }));
          next.dispatchEvent(new FocusEvent("focusin", { bubbles: true }));
        } catch (_) {}
      }
    } else if (doc.activeElement) {
      doc.activeElement = body;
    }
    syncNativeCaret();
    return 0;
  };


  // 剪贴板：经宿主桥 `lx_clipboard`（selfrender 宿主走 wl-copy/wl-paste）。
  function readClipboardText() {
    try {
      if (typeof globalThis.__zenithHostInvoke === "function") {
        const raw = String(globalThis.__zenithHostInvoke("lx_clipboard", "r"));
        const parsed = JSON.parse(raw);
        if (parsed && parsed.ok && typeof parsed.value === "string") return parsed.value;
      }
    } catch (_) {}
    return "";
  }

  function writeClipboardText(text) {
    try {
      if (typeof globalThis.__zenithHostInvoke === "function") {
        globalThis.__zenithHostInvoke(
          "lx_clipboard",
          "w" + String(text === undefined || text === null ? "" : text)
        );
      }
    } catch (_) {}
  }

  function dispatchInputEvent(el, data, inputType) {
    let ev;
    try {
      ev = new InputEvent("input", {
        bubbles: true,
        cancelable: false,
        data: data === undefined ? null : data,
        inputType: inputType || "insertText",
      });
    } catch (_) {
      ev = new Event("input", { bubbles: true, cancelable: false });
    }
    el.dispatchEvent(ev);
  }

  function pushUndo(el, value, start, end, direction) {
    if (!el.__undoStack) el.__undoStack = [];
    if (!el.__redoStack) el.__redoStack = [];
    const last = el.__undoStack[el.__undoStack.length - 1];
    if (!last || last.value !== value || last.start !== start || last.end !== end) {
      el.__undoStack.push({ value: value, start: start, end: end, direction: direction || "none" });
      if (el.__undoStack.length > 200) el.__undoStack.shift();
    }
    el.__redoStack.length = 0;
  }

  function performUndo(el, redo) {
    const fromKey = redo ? "__redoStack" : "__undoStack";
    const toKey = redo ? "__undoStack" : "__redoStack";
    const stack = el[fromKey];
    if (!stack || !stack.length) return false;
    if (!el[toKey]) el[toKey] = [];
    const value = String(el.value === undefined || el.value === null ? "" : el.value);
    let start = Number(el.selectionStart);
    let end = Number(el.selectionEnd);
    if (!Number.isFinite(start)) start = value.length;
    if (!Number.isFinite(end)) end = start;
    const current = {
      value: value,
      start: start,
      end: end,
      direction: String(el.__selectionDirection || "none"),
    };
    const snapshot = stack.pop();
    el[toKey].push(current);
    el.__selectionStart = snapshot.start;
    el.__selectionEnd = snapshot.end;
    el.__selectionDirection = snapshot.direction || "none";
    el.value = snapshot.value;
    syncCaretIfActive(el);
    dispatchInputEvent(el, null, redo ? "historyRedo" : "historyUndo");
    return true;
  }

  // 键盘/输入法默认编辑：在可编辑的 input/textarea 上应用文本输入、删除、Enter 换行、
  // 方向键/Home/End 选区移动，并派发 `input` 事件（Vue v-model / BaseInput @input 依赖）。
  globalThis.__zenithApplyKeyEdit = function (
    key, code, text, target, ctrlKey, shiftKey, altKey, metaKey
  ) {
    const doc = globalThis.document;
    if (!doc) return 0;
    let el = target;
    if (!el || el === doc || el === doc.body) el = doc.activeElement;
    if (!el || el === doc || el === doc.body || el.__id === undefined || el.__id < 0) return 0;
    const tag = String(el.tagName || "").toLowerCase();
    const multiline = tag === "textarea";
    if (tag === "input") {
      const type = String(
        el.getAttribute ? el.getAttribute("type") || "text" : "text"
      ).toLowerCase();
      if (
        type === "button" || type === "submit" || type === "reset" || type === "checkbox" ||
        type === "radio" || type === "file" || type === "image" || type === "range" ||
        type === "color" || type === "hidden"
      ) {
        return 0;
      }
    } else if (!multiline) {
      return 0;
    }
    if (el.disabled || (el.getAttribute && el.getAttribute("readonly") !== null)) return 0;

    const value = String(el.value === undefined || el.value === null ? "" : el.value);
    let start = Number(el.selectionStart);
    let end = Number(el.selectionEnd);
    if (!Number.isFinite(start)) start = value.length;
    if (!Number.isFinite(end)) end = start;
    start = Math.max(0, Math.min(value.length, Math.trunc(start)));
    end = Math.max(start, Math.min(value.length, Math.trunc(end)));
    const direction = String(el.__selectionDirection || "none");
    const mod = !!ctrlKey || !!metaKey;
    const shift = !!shiftKey;
    const keyStr = String(key === undefined || key === null ? "" : key);
    const lowerKey = keyStr.toLowerCase();
    const setSelection = (s, e, dir) => {
      el.__selectionStart = s;
      el.__selectionEnd = e;
      el.__selectionDirection = dir || "none";
    };
    const anchorFocus = () => {
      if (start === end) return { anchor: start, focus: start };
      if (direction === "backward") return { anchor: end, focus: start };
      return { anchor: start, focus: end };
    };

    // 修饰键快捷键：全选 / 复制 / 剪切 / 粘贴 / 撤销 / 重做。
    if (mod) {
      if (lowerKey === "a") {
        setSelection(0, value.length, "forward");
        syncCaretIfActive(el);
        return 0;
      }
      if (lowerKey === "c") {
        const selected = value.slice(start, end);
        if (selected) writeClipboardText(selected);
        return 0;
      }
      if (lowerKey === "x") {
        const selected = value.slice(start, end);
        if (!selected) return 0;
        writeClipboardText(selected);
        pushUndo(el, value, start, end, direction);
        setSelection(start, start, "none");
        el.value = value.slice(0, start) + value.slice(end);
        syncCaretIfActive(el);
        dispatchInputEvent(el, null, "deleteByCut");
        return 0;
      }
      if (lowerKey === "v") {
        let insertion = readClipboardText();
        if (multiline) insertion = insertion.replace(/\r\n?/g, "\n");
        else insertion = insertion.replace(/[\r\n]+/g, "");
        if (!insertion) return 0;
        pushUndo(el, value, start, end, direction);
        const caretPos = start + insertion.length;
        setSelection(caretPos, caretPos, "none");
        el.value = value.slice(0, start) + insertion + value.slice(end);
        syncCaretIfActive(el);
        dispatchInputEvent(el, insertion, "insertFromPaste");
        return 0;
      }
      if (lowerKey === "z") {
        performUndo(el, shift);
        return 0;
      }
      if (lowerKey === "y") {
        performUndo(el, true);
        return 0;
      }
      return 0;
    }

    let nextValue = value;
    let nextStart = start;
    let nextEnd = end;
    let nextDirection = direction;
    let changed = false;
    let inputType = "insertText";
    let data = null;
    const collapse = (pos) => {
      nextStart = nextEnd = Math.max(0, Math.min(value.length, pos));
      nextDirection = "none";
    };
    const extend = (anchor, focus) => {
      focus = Math.max(0, Math.min(value.length, focus));
      nextStart = Math.min(anchor, focus);
      nextEnd = Math.max(anchor, focus);
      nextDirection = focus < anchor ? "backward" : focus > anchor ? "forward" : "none";
    };
    const insert = (rawText) => {
      let insertion = String(rawText);
      if (multiline) insertion = insertion.replace(/\r\n?/g, "\n");
      else insertion = insertion.replace(/[\r\n]+/g, "");
      if (!insertion) return false;
      nextValue = value.slice(0, start) + insertion + value.slice(end);
      nextStart = nextEnd = start + insertion.length;
      nextDirection = "none";
      data = insertion;
      return true;
    };

    if (typeof text === "string" && text.length > 0) {
      // Rust 侧已过滤控制字符；这里再剔除 DEL/BEL 等不可见控制码（保留空格）。
      const printable = text.replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, "");
      if (!printable) return 0;
      changed = insert(printable);
    } else if (lowerKey === "backspace") {
      inputType = "deleteContentBackward";
      if (start !== end) {
        nextValue = value.slice(0, start) + value.slice(end);
        nextStart = nextEnd = start;
        changed = true;
      } else if (start > 0) {
        nextValue = value.slice(0, start - 1) + value.slice(start);
        nextStart = nextEnd = start - 1;
        changed = true;
      }
      nextDirection = "none";
    } else if (lowerKey === "delete") {
      inputType = "deleteContentForward";
      if (start !== end) {
        nextValue = value.slice(0, start) + value.slice(end);
        nextStart = nextEnd = start;
        changed = true;
      } else if (start < value.length) {
        nextValue = value.slice(0, start) + value.slice(start + 1);
        nextStart = nextEnd = start;
        changed = true;
      }
      nextDirection = "none";
    } else if (lowerKey === "enter" && multiline) {
      inputType = "insertLineBreak";
      nextValue = value.slice(0, start) + "\n" + value.slice(end);
      nextStart = nextEnd = start + 1;
      nextDirection = "none";
      data = "\n";
      changed = true;
    } else if (lowerKey === "arrowleft") {
      if (shift) {
        const pair = anchorFocus();
        extend(pair.anchor, pair.focus - 1);
      } else if (start !== end) {
        collapse(start);
      } else {
        collapse(start - 1);
      }
    } else if (lowerKey === "arrowright") {
      if (shift) {
        const pair = anchorFocus();
        extend(pair.anchor, pair.focus + 1);
      } else if (start !== end) {
        collapse(end);
      } else {
        collapse(end + 1);
      }
    } else if (lowerKey === "home") {
      if (shift) {
        const pair = anchorFocus();
        extend(pair.anchor, 0);
      } else {
        collapse(0);
      }
    } else if (lowerKey === "end") {
      if (shift) {
        const pair = anchorFocus();
        extend(pair.anchor, value.length);
      } else {
        collapse(value.length);
      }
    }

    if (changed) {
      pushUndo(el, value, start, end, direction);
      // 先更新选区再写 value（value setter 会在活动时同步 caret），最后显式校准一次。
      el.__selectionStart = nextStart;
      el.__selectionEnd = nextEnd;
      el.__selectionDirection = nextDirection || "none";
      el.value = nextValue;
      syncCaretIfActive(el);
      dispatchInputEvent(el, data, inputType);
    } else if (
      nextStart !== start || nextEnd !== end || nextDirection !== direction
    ) {
      el.__selectionStart = nextStart;
      el.__selectionEnd = nextEnd;
      el.__selectionDirection = nextDirection || "none";
      syncCaretIfActive(el);
    }
    return 0;
  };
  function rectOf(x, y, width, height) {
    return {
      x,
      y,
      left: x,
      top: y,
      right: x + width,
      bottom: y + height,
      width,
      height,
      toJSON() {
        return { x, y, left: x, top: y, right: x + width, bottom: y + height, width, height };
      },
    };
  }

  class HTMLElement extends Element {
    get value() {
      if (this.__value !== undefined) return this.__value;
      const tag = zn.tagName(this.__id);
      if (tag === "textarea") return zn.textContent(this.__id);
      if (tag === "select") return "";
      return zn.getAttribute(this.__id, "value") || "";
    }
    set value(value) {
      this.__value = value === null || value === undefined ? "" : String(value);
    }
    get checked() {
      if (this.__checked !== undefined) return this.__checked;
      return zn.getAttribute(this.__id, "checked") !== null;
    }
    set checked(value) {
      this.__checked = !!value;
      // 同步到 Rust 动态状态，供 CSS `:checked` 选择器匹配（如设置页复选框的 ✓）。
      if (typeof zn.setChecked === "function" && this.__id >= 0) {
        zn.setChecked(this.__id, this.__checked);
      }
    }
    get disabled() {
      return zn.getAttribute(this.__id, "disabled") !== null;
    }
    set disabled(value) {
      if (value) zn.setAttribute(this.__id, "disabled", "");
      else zn.removeAttribute(this.__id, "disabled");
    }
    get hidden() {
      return zn.getAttribute(this.__id, "hidden") !== null;
    }
    set hidden(value) {
      if (value) zn.setAttribute(this.__id, "hidden", "");
      else zn.removeAttribute(this.__id, "hidden");
    }
    get title() {
      return zn.getAttribute(this.__id, "title") || "";
    }
    set title(value) {
      zn.setAttribute(this.__id, "title", String(value));
    }
    get type() {
      return zn.getAttribute(this.__id, "type") || "";
    }
    set type(value) {
      zn.setAttribute(this.__id, "type", String(value));
    }
    get name() {
      return zn.getAttribute(this.__id, "name") || "";
    }
    set name(value) {
      zn.setAttribute(this.__id, "name", String(value));
    }
    get placeholder() {
      return zn.getAttribute(this.__id, "placeholder") || "";
    }
    set placeholder(value) {
      zn.setAttribute(this.__id, "placeholder", String(value));
    }
    get href() {
      return zn.getAttribute(this.__id, "href") || "";
    }
    set href(value) {
      zn.setAttribute(this.__id, "href", String(value));
    }
    get src() {
      return zn.getAttribute(this.__id, "src") || "";
    }
    set src(value) {
      zn.setAttribute(this.__id, "src", String(value));
    }
    get alt() {
      return zn.getAttribute(this.__id, "alt") || "";
    }
    set alt(value) {
      zn.setAttribute(this.__id, "alt", String(value));
    }
    get selected() {
      if (this.__selected !== undefined) return this.__selected;
      return zn.getAttribute(this.__id, "selected") !== null;
    }
    set selected(value) {
      this.__selected = !!value;
    }
    get multiple() {
      return zn.getAttribute(this.__id, "multiple") !== null;
    }
    set multiple(value) {
      if (value) zn.setAttribute(this.__id, "multiple", "");
      else zn.removeAttribute(this.__id, "multiple");
    }
    get readOnly() {
      return zn.getAttribute(this.__id, "readonly") !== null;
    }
    set readOnly(value) {
      if (value) zn.setAttribute(this.__id, "readonly", "");
      else zn.removeAttribute(this.__id, "readonly");
    }
    get required() {
      return zn.getAttribute(this.__id, "required") !== null;
    }
    set required(value) {
      if (value) zn.setAttribute(this.__id, "required", "");
      else zn.removeAttribute(this.__id, "required");
    }
    get contentEditable() {
      return zn.getAttribute(this.__id, "contenteditable") || "inherit";
    }
    set contentEditable(value) {
      zn.setAttribute(this.__id, "contenteditable", String(value));
    }
    get draggable() {
      return zn.getAttribute(this.__id, "draggable") === "true";
    }
    set draggable(value) {
      zn.setAttribute(this.__id, "draggable", value ? "true" : "false");
    }
    get tabIndex() {
      const raw = zn.getAttribute(this.__id, "tabindex");
      return raw === null ? -1 : parseInt(raw, 10) || 0;
    }
    set tabIndex(value) {
      zn.setAttribute(this.__id, "tabindex", String(Number(value) || 0));
    }
    get role() {
      return zn.getAttribute(this.__id, "role") || "";
    }
    set role(value) {
      zn.setAttribute(this.__id, "role", String(value));
    }
    get htmlFor() {
      return zn.getAttribute(this.__id, "for") || "";
    }
    set htmlFor(value) {
      zn.setAttribute(this.__id, "for", String(value));
    }
    get spellcheck() {
      return zn.getAttribute(this.__id, "spellcheck") !== "false";
    }
    set spellcheck(value) {
      zn.setAttribute(this.__id, "spellcheck", value ? "true" : "false");
    }
    get dir() {
      return zn.getAttribute(this.__id, "dir") || "";
    }
    set dir(value) {
      zn.setAttribute(this.__id, "dir", String(value));
    }
    get lang() {
      return zn.getAttribute(this.__id, "lang") || "";
    }
    set lang(value) {
      zn.setAttribute(this.__id, "lang", String(value));
    }
    get files() {
      return this.__files || null;
    }
    set files(value) {
      this.__files = value;
    }
    get autofocus() {
      return zn.getAttribute(this.__id, "autofocus") !== null;
    }
    set autofocus(value) {
      if (value) zn.setAttribute(this.__id, "autofocus", "");
      else zn.removeAttribute(this.__id, "autofocus");
    }
    get min() { return zn.getAttribute(this.__id, "min") || ""; }
    set min(v) { zn.setAttribute(this.__id, "min", String(v)); }
    get max() { return zn.getAttribute(this.__id, "max") || ""; }
    set max(v) { zn.setAttribute(this.__id, "max", String(v)); }
    get step() { return zn.getAttribute(this.__id, "step") || ""; }
    set step(v) { zn.setAttribute(this.__id, "step", String(v)); }
    get rows() { return parseInt(zn.getAttribute(this.__id, "rows") || "0", 10); }
    set rows(v) { zn.setAttribute(this.__id, "rows", String(v)); }
    get cols() { return parseInt(zn.getAttribute(this.__id, "cols") || "0", 10); }
    set cols(v) { zn.setAttribute(this.__id, "cols", String(v)); }
    get download() { return zn.getAttribute(this.__id, "download") || ""; }
    set download(v) { zn.setAttribute(this.__id, "download", String(v)); }
    get target() { return zn.getAttribute(this.__id, "target") || ""; }
    set target(v) { zn.setAttribute(this.__id, "target", String(v)); }
    get rel() { return zn.getAttribute(this.__id, "rel") || ""; }
    set rel(v) { zn.setAttribute(this.__id, "rel", String(v)); }
    get defaultChecked() {
      return zn.getAttribute(this.__id, "checked") !== null;
    }
    get defaultSelected() {
      return zn.getAttribute(this.__id, "selected") !== null;
    }
  }

  // 标签专用类（instanceof 检查用）
  class HTMLInputElement extends HTMLElement {
    // `input.value` 以 DOM `value` 属性为真相源：Rust 布局/样式（:placeholder-shown、
    // 值文本渲染）都从 Document 属性读取；只写 JS `__value` 会让输入框视觉上永远空白。
    get value() {
      const current = zn.getAttribute(this.__id, "value");
      return current === null ? "" : current;
    }
    set value(value) {
      const text = value === null || value === undefined ? "" : String(value);
      const current = zn.getAttribute(this.__id, "value");
      if ((current === null ? "" : current) === text) return;
      zn.setAttribute(this.__id, "value", text);
      if (globalThis.document && globalThis.document.activeElement === this) syncNativeCaret();
    }
  }
  class HTMLButtonElement extends HTMLElement {}
  class HTMLSelectElement extends HTMLElement {
    /** 所有后代 `<option>`（Svelte 5 的 select 绑定会迭代 `select.options`）。 */
    get options() {
      const out = [];
      for (const id of descendantsOf(this.__id)) {
        if (zn.nodeType(id) === ELEMENT_NODE && zn.tagName(id) === "option") out.push(wrap(id));
      }
      return out;
    }
    get length() {
      return this.options.length;
    }
    get selectedIndex() {
      const list = this.options;
      for (let i = 0; i < list.length; i++) {
        if (list[i].selected) return i;
      }
      return list.length ? 0 : -1;
    }
    set selectedIndex(index) {
      const list = this.options;
      for (let i = 0; i < list.length; i++) list[i].selected = i === Number(index);
    }
    get value() {
      const list = this.options;
      const selected = list.find((option) => option.selected) || list[0];
      return selected ? selected.value : "";
    }
    set value(value) {
      const wanted = String(value);
      for (const option of this.options) option.selected = option.value === wanted;
    }
  }
  class HTMLOptionElement extends HTMLElement {
    get value() {
      const attr = zn.getAttribute(this.__id, "value");
      return attr === null ? String(this.textContent || "").trim() : attr;
    }
    set value(value) {
      zn.setAttribute(this.__id, "value", String(value));
    }
    get selected() {
      return this.__selected !== undefined
        ? this.__selected
        : zn.getAttribute(this.__id, "selected") !== null;
    }
    set selected(value) {
      this.__selected = !!value;
      // 同步到 `selected` 属性：原生布局（Rust 侧）靠属性判断哪个 option 被选中，
      // 下拉框只摆选中的那个。
      if (value) zn.setAttribute(this.__id, "selected", "");
      else zn.removeAttribute(this.__id, "selected");
    }
  }
  class HTMLTextAreaElement extends HTMLElement {
    get value() {
      return this.__value !== undefined ? this.__value : String(this.textContent || "");
    }
    set value(value) {
      this.__value = value === null || value === undefined ? "" : String(value);
      if (globalThis.document && globalThis.document.activeElement === this) syncNativeCaret();
    }
  }
  // 文本控件的选区（selectionStart/End/setSelectionRange）：供输入法默认编辑、
  // BaseInput 的右键粘贴/选择逻辑使用。
  function installTextSelectionProps(Ctor) {
    const clamp = (el, value) => {
      const len = String(el.value === undefined || el.value === null ? "" : el.value).length;
      const n = Number(value);
      return Number.isFinite(n) ? Math.max(0, Math.min(len, Math.trunc(n))) : len;
    };
    Object.defineProperties(Ctor.prototype, {
      selectionStart: {
        configurable: true,
        get: function () {
          if (this.__selectionStart === undefined) return String(this.value || "").length;
          return clamp(this, this.__selectionStart);
        },
        set: function (value) {
          this.__selectionStart = clamp(this, value);
          if (this.__selectionEnd === undefined || this.__selectionEnd < this.__selectionStart) {
            this.__selectionEnd = this.__selectionStart;
          }
          syncCaretIfActive(this);
        },
      },
      selectionEnd: {
        configurable: true,
        get: function () {
          if (this.__selectionEnd === undefined) return this.selectionStart;
          return Math.max(this.selectionStart, clamp(this, this.__selectionEnd));
        },
        set: function (value) {
          this.__selectionStart = this.selectionStart;
          this.__selectionEnd = Math.max(this.__selectionStart, clamp(this, value));
          syncCaretIfActive(this);
        },
      },
      selectionDirection: {
        configurable: true,
        get: function () {
          return this.__selectionDirection || "none";
        },
        set: function (value) {
          this.__selectionDirection = String(value || "none");
          syncCaretIfActive(this);
        },
      },
      setSelectionRange: {
        configurable: true,
        writable: true,
        value: function (start, end, direction) {
          const len = String(this.value || "").length;
          const s = Number.isFinite(Number(start)) ? Math.max(0, Math.min(len, Math.trunc(Number(start)))) : 0;
          const e = end === undefined || !Number.isFinite(Number(end))
            ? s
            : Math.max(s, Math.min(len, Math.trunc(Number(end))));
          this.__selectionStart = s;
          this.__selectionEnd = e;
          if (direction !== undefined) this.__selectionDirection = String(direction);
          syncCaretIfActive(this);
          return undefined;
        },
      },
      select: {
        configurable: true,
        writable: true,
        value: function () {
          this.__selectionStart = 0;
          this.__selectionEnd = String(this.value || "").length;
          this.__selectionDirection = "none";
          syncCaretIfActive(this);
        },
      },
    });
  }
  installTextSelectionProps(HTMLInputElement);
  installTextSelectionProps(HTMLTextAreaElement);
  class HTMLImageElement extends HTMLElement {}
  class HTMLCanvasElement extends HTMLElement {
    get width() {
      return this.__canvasWidth === undefined
        ? parseInt(zn.getAttribute(this.__id, "width") || "300", 10) || 300
        : this.__canvasWidth;
    }
    set width(value) {
      this.__canvasWidth = Number(value) || 0;
      zn.setAttribute(this.__id, "width", String(this.__canvasWidth));
    }
    get height() {
      return this.__canvasHeight === undefined
        ? parseInt(zn.getAttribute(this.__id, "height") || "150", 10) || 150
        : this.__canvasHeight;
    }
    set height(value) {
      this.__canvasHeight = Number(value) || 0;
      zn.setAttribute(this.__id, "height", String(this.__canvasHeight));
    }
    getContext(kind) {
      if (String(kind) !== "2d") return null;
      if (!this.__ctx2d) this.__ctx2d = makeCanvas2dContext(this);
      return this.__ctx2d;
    }
    toDataURL(type) {
      return "data:" + (type || "image/png") + ";base64,";
    }
    toBlob(callback) {
      setTimeout(() => callback(new Blob([], { type: "image/png" })), 0);
    }
  }
  // 解析相对 href 与 URL 组件（handleBodyClick 依赖 a.host 等判断站内链接）。
  function parseAnchorUrlParts(text) {
    const m = /^([a-zA-Z][a-zA-Z0-9+.-]*:)(\/\/)?([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/.exec(text);
    if (!m) return null;
    return {
      protocol: m[1].toLowerCase(),
      hasAuthority: !!m[2],
      authority: m[3] || "",
      path: m[4] || "",
      search: m[5] || "",
      hash: m[6] || "",
    };
  }
  function resolveAnchorHref(raw, base) {
    const value = raw === null || raw === undefined ? "" : String(raw);
    if (!value) return "";
    if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(value)) return value;
    const b = parseAnchorUrlParts(base) || {
      protocol: "app:",
      hasAuthority: true,
      authority: "localhost",
      path: "/index.html",
      search: "",
      hash: "",
    };
    const origin = b.protocol + (b.hasAuthority ? "//" + b.authority : "");
    if (value.startsWith("#")) return base.replace(/#.*$/, "") + value;
    if (value.startsWith("?")) return base.replace(/(?:\?|#).*$/, "") + value;
    if (value.startsWith("//")) return b.protocol + value;
    if (value.startsWith("/")) return origin + value;
    const directory = b.path.slice(0, b.path.lastIndexOf("/") + 1) || "/";
    return origin + directory + value;
  }
  class HTMLAnchorElement extends HTMLElement {
    __anchorUrl() {
      const raw = zn.getAttribute(this.__id, "href");
      if (raw === null) return null;
      const base =
        (globalThis.document && globalThis.document.baseURI) ||
        (globalThis.location && globalThis.location.href) ||
        "app://localhost/index.html";
      const href = resolveAnchorHref(raw, base);
      const parts = parseAnchorUrlParts(href) || {
        protocol: "",
        hasAuthority: false,
        authority: "",
        path: href,
        search: "",
        hash: "",
      };
      const authority = parts.authority;
      const colon = authority.lastIndexOf(":");
      const hasPort = colon > -1 && /^\d+$/.test(authority.slice(colon + 1));
      return {
        href,
        protocol: parts.protocol,
        host: authority,
        hostname: hasPort ? authority.slice(0, colon) : authority,
        port: hasPort ? authority.slice(colon + 1) : "",
        pathname: parts.path || "/",
        search: parts.search,
        hash: parts.hash,
        origin: authority ? parts.protocol + "//" + authority : "null",
      };
    }
    get href() {
      const u = this.__anchorUrl();
      return u ? u.href : "";
    }
    set href(value) {
      zn.setAttribute(this.__id, "href", String(value));
    }
    get protocol() {
      const u = this.__anchorUrl();
      return u ? u.protocol : "";
    }
    get host() {
      const u = this.__anchorUrl();
      return u ? u.host : "";
    }
    get hostname() {
      const u = this.__anchorUrl();
      return u ? u.hostname : "";
    }
    get port() {
      const u = this.__anchorUrl();
      return u ? u.port : "";
    }
    get pathname() {
      const u = this.__anchorUrl();
      return u ? u.pathname : "";
    }
    get search() {
      const u = this.__anchorUrl();
      return u ? u.search : "";
    }
    get hash() {
      const u = this.__anchorUrl();
      return u ? u.hash : "";
    }
    get origin() {
      const u = this.__anchorUrl();
      return u ? u.origin : "";
    }
  }
  class HTMLScriptElement extends HTMLElement {}
  class HTMLStyleElement extends HTMLElement {}
  class HTMLTemplateElement extends HTMLElement {
    // Svelte 5 用 `<template>` + `template.content`（DocumentFragment）做模板克隆。
    get content() {
      if (!this.__content) {
        this.__content = new DocumentFragment();
        // 把解析期落在模板元素上的子节点搬进 content（与浏览器语义一致）。
        for (const child of this.childNodes.slice()) {
          this.removeChild(child);
          this.__content.appendChild(child);
        }
      }
      return this.__content;
    }
    set innerHTML(html) {
      const content = this.content;
      content.__children = [];
      const parsed = zn.parseFragment(
        html === null || html === undefined ? "" : String(html),
        this.__id
      );
      for (const nodeId of parsed) content.appendChild(wrap(nodeId));
    }
    get innerHTML() {
      const content = this.content;
      return content.childNodes
        .map((child) => (typeof child.outerHTML === "string" ? child.outerHTML : String(child.textContent || "")))
        .join("");
    }
  }
  class HTMLFormElement extends HTMLElement {}
  class HTMLLabelElement extends HTMLElement {}
  class HTMLVideoElement extends HTMLElement {
    play() {
      return Promise.resolve();
    }
    pause() {}
    load() {}
  }
  class HTMLAudioElement extends HTMLElement {
    play() {
      return Promise.resolve();
    }
    pause() {}
    load() {}
  }
  class HTMLTableElement extends HTMLElement {}
  class HTMLIFrameElement extends HTMLElement {
    get contentWindow() {
      return null;
    }
    get contentDocument() {
      return null;
    }
  }
  class HTMLDetailsElement extends HTMLElement {}
  class HTMLDialogElement extends HTMLElement {
    show() {}
    showModal() {}
    close() {}
  }
  class SVGElement extends Element {}

  const TAG_CLASSES = {
    input: HTMLInputElement,
    button: HTMLButtonElement,
    select: HTMLSelectElement,
    option: HTMLOptionElement,
    textarea: HTMLTextAreaElement,
    img: HTMLImageElement,
    canvas: HTMLCanvasElement,
    a: HTMLAnchorElement,
    script: HTMLScriptElement,
    style: HTMLStyleElement,
    template: HTMLTemplateElement,
    form: HTMLFormElement,
    label: HTMLLabelElement,
    video: HTMLVideoElement,
    audio: HTMLAudioElement,
    table: HTMLTableElement,
    iframe: HTMLIFrameElement,
    details: HTMLDetailsElement,
    dialog: HTMLDialogElement,
    svg: SVGElement,
  };

  // ---------------------------------------------------------------------------
  // classList / style / dataset
  // ---------------------------------------------------------------------------
  function classListValues(id) {
    const raw = zn.getAttribute(id, "class");
    return raw ? raw.split(/\s+/).filter(Boolean) : [];
  }
  function classListContains(id, token) {
    return classListValues(id).includes(String(token));
  }
  function classListWrite(el, values) {
    const text = values.join(" ");
    if (text) zn.setAttribute(el.__id, "class", text);
    else zn.removeAttribute(el.__id, "class");
  }

  class DOMTokenList {
    constructor(el) {
      this.__el = el;
    }
    _read() {
      return classListValues(this.__el.__id);
    }
    _write(values) {
      classListWrite(this.__el, values);
    }
    get length() {
      return this._read().length;
    }
    get value() {
      return zn.getAttribute(this.__el.__id, "class") || "";
    }
    set value(text) {
      classListWrite(this.__el, String(text).split(/\s+/).filter(Boolean));
    }
    item(index) {
      const list = this._read();
      return index >= 0 && index < list.length ? list[index] : null;
    }
    contains(token) {
      return this._read().includes(String(token));
    }
    add(...tokens) {
      const list = this._read();
      for (const token of tokens) {
        const text = String(token);
        if (!text) continue;
        for (const part of text.split(/\s+/)) {
          if (part && !list.includes(part)) list.push(part);
        }
      }
      this._write(list);
    }
    remove(...tokens) {
      let list = this._read();
      for (const token of tokens) {
        const text = String(token);
        list = list.filter((value) => value !== text);
      }
      this._write(list);
    }
    toggle(token, force) {
      const text = String(token);
      const list = this._read();
      const has = list.includes(text);
      let shouldAdd;
      if (force === undefined) shouldAdd = !has;
      else shouldAdd = !!force;
      if (shouldAdd) {
        if (!has) list.push(text);
      } else if (has) {
        list.splice(list.indexOf(text), 1);
      }
      this._write(list);
      return shouldAdd;
    }
    replace(oldToken, newToken) {
      const list = this._read();
      const index = list.indexOf(String(oldToken));
      if (index < 0) return false;
      list[index] = String(newToken);
      this._write(list);
      return true;
    }
    forEach(callback, thisArg) {
      this._read().forEach((value, index) => callback.call(thisArg, value, index, this));
    }
    entries() {
      return this._read().entries();
    }
    keys() {
      return this._read().keys();
    }
    values() {
      return this._read().values();
    }
    [Symbol.iterator]() {
      return this._read()[Symbol.iterator]();
    }
    toString() {
      return this.value;
    }
  }

  const UNITLESS = new Set([
    "opacity",
    "z-index",
    "flex",
    "flex-grow",
    "flex-shrink",
    "font-weight",
    "line-height",
    "order",
    "zoom",
    "fill-opacity",
    "stroke-opacity",
    "stroke-width",
    "column-count",
    "scale",
    "aspect-ratio",
    "animation-iteration-count",
    "grid-column",
    "grid-row",
  ]);

  function camelToKebab(name) {
    if (name.startsWith("--")) return name;
    return name.replace(/[A-Z]/g, (letter) => "-" + letter.toLowerCase());
  }
  function kebabToCamel(name) {
    return name.replace(/-([a-z])/g, (_, letter) => letter.toUpperCase());
  }

  class CSSStyleDeclaration {
    constructor(el) {
      this.__el = el;
      this.__map = new Map();
      this.__raw = null;
    }
    __sync() {
      const raw = zn.getAttribute(this.__el.__id, "style");
      const text = raw === null || raw === undefined ? "" : String(raw);
      if (text === this.__raw) return;
      this.__raw = text;
      const map = new Map();
      for (const part of text.split(";")) {
        const colon = part.indexOf(":");
        if (colon < 0) continue;
        const name = part.slice(0, colon).trim().toLowerCase();
        if (!name) continue;
        let value = part.slice(colon + 1).trim();
        let important = false;
        if (/!important\s*$/i.test(value)) {
          important = true;
          value = value.replace(/!important\s*$/i, "").trim();
        }
        map.set(name, { value, important });
      }
      this.__map = map;
    }
    __flush() {
      const parts = [];
      for (const [name, entry] of this.__map) {
        parts.push(name + ": " + entry.value + (entry.important ? " !important" : ""));
      }
      const text = parts.join("; ");
      this.__raw = text;
      if (text) zn.setAttribute(this.__el.__id, "style", text);
      else zn.removeAttribute(this.__el.__id, "style");
    }
    getPropertyValue(name) {
      this.__sync();
      const entry = this.__map.get(String(name).toLowerCase());
      return entry ? entry.value : "";
    }
    getPropertyPriority(name) {
      this.__sync();
      const entry = this.__map.get(String(name).toLowerCase());
      return entry && entry.important ? "important" : "";
    }
    setProperty(name, value, priority) {
      this.__sync();
      const key = String(name).toLowerCase();
      if (value === null || value === undefined || value === "") {
        this.__map.delete(key);
      } else {
        this.__map.set(key, {
          value: String(value),
          important: String(priority || "").toLowerCase() === "important",
        });
      }
      this.__flush();
    }
    removeProperty(name) {
      this.__sync();
      const key = String(name).toLowerCase();
      const old = this.__map.get(key);
      this.__map.delete(key);
      this.__flush();
      return old ? old.value : "";
    }
    get cssText() {
      this.__sync();
      return this.__raw || "";
    }
    set cssText(value) {
      const text = value === null || value === undefined ? "" : String(value);
      if (text) zn.setAttribute(this.__el.__id, "style", text);
      else zn.removeAttribute(this.__el.__id, "style");
      this.__raw = null;
      this.__map = new Map();
    }
    get length() {
      this.__sync();
      return this.__map.size;
    }
    item(index) {
      this.__sync();
      return Array.from(this.__map.keys())[index] || "";
    }
  }

  function makeStyleProxy(el) {
    const target = new CSSStyleDeclaration(el);
    return new Proxy(target, {
      get(decl, prop) {
        if (typeof prop === "symbol") return decl[prop];
        if (prop in decl) {
          const value = decl[prop];
          return typeof value === "function" ? value.bind(decl) : value;
        }
        const name = camelToKebab(prop);
        return decl.getPropertyValue(name);
      },
      set(decl, prop, value) {
        if (prop === "cssText") {
          decl.cssText = value;
          return true;
        }
        if (typeof prop === "string") {
          const name = camelToKebab(prop);
          let text = value;
          if (typeof text === "number" && !UNITLESS.has(name) && !name.startsWith("--")) {
            text = text + "px";
          }
          decl.setProperty(name, text === null || text === undefined ? "" : String(text));
          return true;
        }
        return true;
      },
      has(decl, prop) {
        if (typeof prop !== "string") return false;
        if (prop in decl) return true;
        decl.__sync();
        return decl.__map.has(camelToKebab(prop));
      },
      deleteProperty(decl, prop) {
        if (typeof prop === "string") decl.removeProperty(camelToKebab(prop));
        return true;
      },
      ownKeys(decl) {
        decl.__sync();
        return Array.from(decl.__map.keys());
      },
      getOwnPropertyDescriptor(decl, prop) {
        if (typeof prop !== "string") return undefined;
        const name = camelToKebab(prop);
        const value = decl.getPropertyValue(name);
        if (!value) return undefined;
        return { enumerable: true, configurable: true, value };
      },
    });
  }

  function makeDatasetProxy(el) {
    return new Proxy(
      {},
      {
        get(_, prop) {
          if (typeof prop !== "string") return undefined;
          const value = zn.getAttribute(el.__id, "data-" + camelToKebab(prop));
          return value === null ? undefined : value;
        },
        set(_, prop, value) {
          if (typeof prop !== "string") return true;
          zn.setAttribute(el.__id, "data-" + camelToKebab(prop), String(value));
          return true;
        },
        deleteProperty(_, prop) {
          if (typeof prop === "string") zn.removeAttribute(el.__id, "data-" + camelToKebab(prop));
          return true;
        },
        has(_, prop) {
          return (
            typeof prop === "string" &&
            zn.getAttribute(el.__id, "data-" + camelToKebab(prop)) !== null
          );
        },
        ownKeys() {
          return zn
            .attributeNames(el.__id)
            .filter((name) => name.startsWith("data-"))
            .map((name) => kebabToCamel(name.slice(5)));
        },
        getOwnPropertyDescriptor(_, prop) {
          if (typeof prop !== "string") return undefined;
          const value = zn.getAttribute(el.__id, "data-" + camelToKebab(prop));
          if (value === null) return undefined;
          return { enumerable: true, configurable: true, writable: true, value };
        },
      }
    );
  }

  // ---------------------------------------------------------------------------
  // innerHTML serialization
  // ---------------------------------------------------------------------------
  const VOID_TAGS = new Set([
    "area",
    "base",
    "br",
    "col",
    "embed",
    "hr",
    "img",
    "input",
    "link",
    "meta",
    "param",
    "source",
    "track",
    "wbr",
  ]);

  function escapeText(text) {
    return String(text)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;");
  }
  function escapeAttr(text) {
    return String(text)
      .replace(/&/g, "&amp;")
      .replace(/"/g, "&quot;")
      .replace(/</g, "&lt;");
  }
  function serializeAttributes(id) {
    let out = "";
    for (const name of zn.attributeNames(id)) {
      const value = zn.getAttribute(id, name);
      out += " " + name + '="' + escapeAttr(value === null ? "" : value) + '"';
    }
    return out;
  }
  function serializeNode(id) {
    const type = zn.nodeType(id);
    if (type === TEXT_NODE) return escapeText(zn.textData(id));
    if (type === COMMENT_NODE) return "<!--" + zn.textData(id) + "-->";
    if (type !== ELEMENT_NODE) return "";
    const tag = zn.tagName(id);
    const attrs = serializeAttributes(id);
    if (VOID_TAGS.has(tag)) return "<" + tag + attrs + ">";
    let inner;
    if (tag === "style" || tag === "script") inner = zn.textContent(id);
    else inner = serializeChildren(id);
    return "<" + tag + attrs + ">" + inner + "</" + tag + ">";
  }
  function serializeChildren(id) {
    const parts = [];
    for (const child of zn.children(id)) parts.push(serializeNode(child));
    return parts.join("");
  }

  // ---------------------------------------------------------------------------
  // selector matching
  // ---------------------------------------------------------------------------
  const selectorCache = new Map();

  function splitTopLevel(text, separator) {
    const parts = [];
    let depth = 0;
    let quote = null;
    let start = 0;
    for (let i = 0; i < text.length; i++) {
      const ch = text[i];
      if (quote) {
        if (ch === quote) quote = null;
        continue;
      }
      if (ch === '"' || ch === "'") {
        quote = ch;
        continue;
      }
      if (ch === "(" || ch === "[") depth++;
      else if (ch === ")" || ch === "]") depth--;
      else if (depth === 0 && ch === separator) {
        parts.push(text.slice(start, i));
        start = i + 1;
      }
    }
    parts.push(text.slice(start));
    return parts;
  }

  function parseSelectorList(text) {
    const source = String(text);
    const cached = selectorCache.get(source);
    if (cached) return cached;
    const list = [];
    for (const part of splitTopLevel(source, ",")) {
      const trimmed = part.trim();
      if (!trimmed) continue;
      list.push(tokenizeComplex(trimmed));
    }
    if (selectorCache.size > 512) selectorCache.clear();
    selectorCache.set(source, list);
    return list;
  }

  function tokenizeComplex(selector) {
    const tokens = [];
    let i = 0;
    const n = selector.length;
    while (i < n) {
      let hadSpace = false;
      while (i < n && /\s/.test(selector[i])) {
        hadSpace = true;
        i++;
      }
      if (i >= n) break;
      const ch = selector[i];
      if (ch === ">" || ch === "+" || ch === "~") {
        tokens.push({ comb: ch });
        i++;
        continue;
      }
      const start = i;
      let depth = 0;
      let quote = null;
      while (i < n) {
        const c = selector[i];
        if (quote) {
          if (c === quote) quote = null;
          i++;
          continue;
        }
        if (c === '"' || c === "'") {
          quote = c;
          i++;
          continue;
        }
        if (c === "[" || c === "(") {
          depth++;
          i++;
          continue;
        }
        if (c === "]" || c === ")") {
          depth--;
          i++;
          continue;
        }
        if (depth === 0 && (/\s/.test(c) || c === ">" || c === "+" || c === "~")) break;
        i++;
      }
      const compoundText = selector.slice(start, i);
      if (
        hadSpace &&
        tokens.length > 0 &&
        !tokens[tokens.length - 1].comb
      ) {
        tokens.push({ comb: " " });
      }
      tokens.push({ compound: parseCompound(compoundText) });
    }
    return tokens;
  }

  function parseCompound(text) {
    const conditions = [];
    let i = 0;
    const n = text.length;
    while (i < n) {
      const ch = text[i];
      if (ch === "#" || ch === ".") {
        i++;
        const start = i;
        while (i < n && !/[.#[\]:]/.test(text[i])) i++;
        const value = text.slice(start, i);
        conditions.push({ type: ch === "#" ? "id" : "class", value });
      } else if (ch === "[") {
        i++;
        const start = i;
        let quote = null;
        while (i < n) {
          const c = text[i];
          if (quote) {
            if (c === quote) quote = null;
          } else if (c === '"' || c === "'") quote = c;
          else if (c === "]") break;
          i++;
        }
        const body = text.slice(start, i);
        if (i < n && text[i] === "]") i++;
        conditions.push(parseAttributeCondition(body));
      } else if (ch === ":") {
        i++;
        if (text[i] === ":") i++; // pseudo-element
        const start = i;
        while (i < n && /[a-zA-Z0-9_-]/.test(text[i])) i++;
        const name = text.slice(start, i).toLowerCase();
        let arg = null;
        if (i < n && text[i] === "(") {
          i++;
          const argStart = i;
          let depth = 1;
          let quote = null;
          while (i < n && depth > 0) {
            const c = text[i];
            if (quote) {
              if (c === quote) quote = null;
            } else if (c === '"' || c === "'") quote = c;
            else if (c === "(") depth++;
            else if (c === ")") depth--;
            i++;
          }
          arg = text.slice(argStart, i - 1).trim();
        }
        conditions.push({ type: "pseudo", name, arg });
      } else if (ch === "*") {
        i++;
      } else {
        const start = i;
        while (i < n && !/[.#[\]:]/.test(text[i])) i++;
        const tag = text.slice(start, i).trim().toLowerCase();
        if (tag && tag !== "*") conditions.push({ type: "tag", value: tag });
      }
    }
    return conditions;
  }

  function parseAttributeCondition(body) {
    const match = String(body).match(
      /^\s*([^\s~|^$*=]+)\s*(?:([~|^$*]?=)\s*(?:"([^"]*)"|'([^']*)'|([^\s]+)))?\s*([iIsS])?\s*$/
    );
    if (!match) return { type: "attr", name: String(body).trim(), op: null, value: null, insensitive: false };
    const name = match[1].toLowerCase();
    const op = match[2] || null;
    const value = match[3] !== undefined ? match[3] : match[4] !== undefined ? match[4] : match[5];
    return {
      type: "attr",
      name,
      op,
      value: value === undefined ? null : value,
      insensitive: (match[6] || "").toLowerCase() === "i",
    };
  }

  function elementChildrenIds(elId) {
    return elementChildrenOf(elId);
  }

  function matchAttribute(el, condition) {
    const raw = zn.getAttribute(el.__id, condition.name);
    if (raw === null) return false;
    if (!condition.op) return true;
    let expected = condition.value === null ? "" : condition.value;
    let actual = raw;
    if (condition.insensitive) {
      expected = expected.toLowerCase();
      actual = actual.toLowerCase();
    }
    if (condition.op === "=") return actual === expected;
    if (condition.op === "~=") return actual.split(/\s+/).includes(expected);
    if (condition.op === "|=") return actual === expected || actual.startsWith(expected + "-");
    if (condition.op === "^=") return expected !== "" && actual.startsWith(expected);
    if (condition.op === "$=") return expected !== "" && actual.endsWith(expected);
    if (condition.op === "*=") return expected !== "" && actual.includes(expected);
    return false;
  }

  function parseNth(arg) {
    const text = String(arg || "").trim().toLowerCase();
    if (text === "odd") return { a: 2, b: 1 };
    if (text === "even") return { a: 2, b: 0 };
    const cleaned = text.replace(/\s+/g, "");
    if (/^[+-]?\d+$/.test(cleaned)) return { a: 0, b: parseInt(cleaned, 10) };
    const match = cleaned.match(/^([+-]?\d*)n([+-]\d+)?$/);
    if (!match) return null;
    let a;
    if (match[1] === "" || match[1] === "+") a = 1;
    else if (match[1] === "-") a = -1;
    else a = parseInt(match[1], 10);
    const b = match[2] ? parseInt(match[2], 10) : 0;
    return { a, b };
  }

  function nthMatches(nth, index) {
    if (!nth) return false;
    if (nth.a === 0) return index === nth.b;
    const delta = index - nth.b;
    if (delta % nth.a !== 0) return false;
    return delta / nth.a >= 0;
  }

  function siblingElementIndex(el) {
    const parent = el.parentElement;
    if (!parent) return -1;
    const children = elementChildrenIds(parent.__id);
    const index = children.indexOf(el.__id);
    return index < 0 ? -1 : index + 1;
  }

  function matchPseudo(el, condition, scope) {
    const name = condition.name;
    const arg = condition.arg;
    switch (name) {
      case "not":
        return !matchesSelectorList(el, arg, scope);
      case "is":
      case "where":
      case "matches":
        return matchesSelectorList(el, arg, scope);
      case "has": {
        const selector = String(arg || "").trim();
        if (!selector) return false;
        for (const id of descendantsOf(el.__id)) {
          if (zn.nodeType(id) !== ELEMENT_NODE) continue;
          if (matchesSelectorList(wrap(id), selector, el)) return true;
        }
        return false;
      }
      case "first-child":
        return siblingElementIndex(el) === 1;
      case "last-child": {
        const parent = el.parentElement;
        if (!parent) return false;
        const children = elementChildrenIds(parent.__id);
        return children[children.length - 1] === el.__id;
      }
      case "only-child": {
        const parent = el.parentElement;
        if (!parent) return false;
        return elementChildrenIds(parent.__id).length === 1;
      }
      case "nth-child":
        return nthMatches(parseNth(arg), siblingElementIndex(el));
      case "nth-last-child": {
        const parent = el.parentElement;
        if (!parent) return false;
        const children = elementChildrenIds(parent.__id);
        const index = children.indexOf(el.__id);
        if (index < 0) return false;
        return nthMatches(parseNth(arg), children.length - index);
      }
      case "first-of-type":
      case "last-of-type":
      case "only-of-type": {
        const parent = el.parentElement;
        if (!parent) return false;
        const tag = zn.tagName(el.__id);
        const siblings = elementChildrenIds(parent.__id).filter((id) => zn.tagName(id) === tag);
        if (name === "first-of-type") return siblings[0] === el.__id;
        if (name === "last-of-type") return siblings[siblings.length - 1] === el.__id;
        return siblings.length === 1;
      }
      case "nth-of-type":
      case "nth-last-of-type": {
        const parent = el.parentElement;
        if (!parent) return false;
        const tag = zn.tagName(el.__id);
        const siblings = elementChildrenIds(parent.__id).filter((id) => zn.tagName(id) === tag);
        const index = siblings.indexOf(el.__id);
        if (index < 0) return false;
        const position = name === "nth-of-type" ? index + 1 : siblings.length - index;
        return nthMatches(parseNth(arg), position);
      }
      case "checked":
        return (
          zn.getAttribute(el.__id, "checked") !== null ||
          zn.getAttribute(el.__id, "selected") !== null ||
          el.__checked === true
        );
      case "disabled":
        return zn.getAttribute(el.__id, "disabled") !== null;
      case "enabled":
        return zn.getAttribute(el.__id, "disabled") === null;
      case "required":
        return zn.getAttribute(el.__id, "required") !== null;
      case "optional":
        return zn.getAttribute(el.__id, "required") === null;
      case "read-only":
        return zn.getAttribute(el.__id, "readonly") !== null;
      case "read-write":
        return zn.getAttribute(el.__id, "readonly") === null;
      case "root":
        return zn.nodeType(zn.parent(el.__id)) === DOCUMENT_NODE;
      case "empty":
        return zn.children(el.__id).length === 0;
      case "scope":
        return scope ? el === scope : false;
      case "focus":
      case "focus-visible":
      case "focus-within":
        return document.activeElement === el;
      case "hover":
      case "active":
      case "visited":
      case "link":
      case "placeholder-shown":
      case "invalid":
      case "valid":
      case "autofill":
      case "before":
      case "after":
        return false;
      default:
        return false;
    }
  }

  function matchCompound(el, conditions, scope) {
    for (const condition of conditions) {
      if (condition.type === "tag") {
        if (zn.tagName(el.__id) !== condition.value) return false;
      } else if (condition.type === "id") {
        if (zn.getAttribute(el.__id, "id") !== condition.value) return false;
      } else if (condition.type === "class") {
        if (!classListContains(el.__id, condition.value)) return false;
      } else if (condition.type === "attr") {
        if (!matchAttribute(el, condition)) return false;
      } else if (condition.type === "pseudo") {
        if (!matchPseudo(el, condition, scope)) return false;
      }
    }
    return true;
  }

  function matchComplex(el, tokens, scope) {
    let index = tokens.length - 1;
    const last = tokens[index];
    if (!last || !last.compound) return false;
    if (!matchCompound(el, last.compound, scope)) return false;
    index -= 1;
    let current = el;
    while (index >= 0) {
      const comb = tokens[index];
      const compound = tokens[index - 1];
      if (!comb || !comb.comb || !compound) return false;
      let matched = null;
      if (comb.comb === ">") {
        const parent = current.parentElement;
        if (parent && matchCompound(parent, compound.compound, scope)) matched = parent;
      } else if (comb.comb === " ") {
        let parent = current.parentElement;
        while (parent) {
          if (matchCompound(parent, compound.compound, scope)) {
            matched = parent;
            break;
          }
          parent = parent.parentElement;
        }
      } else if (comb.comb === "+") {
        const sibling = current.previousElementSibling;
        if (sibling && matchCompound(sibling, compound.compound, scope)) matched = sibling;
      } else if (comb.comb === "~") {
        let sibling = current.previousElementSibling;
        while (sibling) {
          if (matchCompound(sibling, compound.compound, scope)) {
            matched = sibling;
            break;
          }
          sibling = sibling.previousElementSibling;
        }
      }
      if (!matched) return false;
      current = matched;
      index -= 2;
    }
    return true;
  }

  function matchesSelectorList(el, selectorText, scope) {
    if (!selectorText) return false;
    const list = parseSelectorList(selectorText);
    for (const tokens of list) {
      if (matchComplex(el, tokens, scope)) return true;
    }
    return false;
  }

  function matchesSelector(el, selector) {
    return matchesSelectorList(el, selector, null);
  }

  function descendantsOf(id) {
    const out = [];
    const stack = zn.children(id).slice().reverse();
    while (stack.length) {
      const current = stack.pop();
      out.push(current);
      if (zn.nodeType(current) === ELEMENT_NODE || zn.nodeType(current) === DOCUMENT_NODE) {
        const children = zn.children(current);
        for (let i = children.length - 1; i >= 0; i--) stack.push(children[i]);
      }
    }
    return out;
  }

  function querySelectorIn(root, selector, firstOnly) {
    const nodes = descendantsOf(root.__id);
    const results = [];
    for (const id of nodes) {
      if (zn.nodeType(id) !== ELEMENT_NODE) continue;
      const el = wrap(id);
      if (matchesSelectorList(el, selector, root)) {
        if (firstOnly) return el;
        results.push(el);
      }
    }
    return firstOnly ? null : results;
  }

  // ---------------------------------------------------------------------------
  // Document / DocumentFragment
  // ---------------------------------------------------------------------------
  class Document extends Node {
    get documentElement() {
      const children = zn.children(this.__id);
      for (const child of children) {
        if (zn.nodeType(child) === ELEMENT_NODE) return wrap(child);
      }
      return null;
    }
    get head() {
      return this.querySelector("head");
    }
    get body() {
      return this.querySelector("body");
    }
    get title() {
      const titleElement = this.querySelector("title");
      return titleElement ? titleElement.textContent : "";
    }
    set title(value) {
      let titleElement = this.querySelector("title");
      if (!titleElement) {
        const head = this.head;
        if (!head) return;
        titleElement = this.createElement("title");
        head.appendChild(titleElement);
      }
      titleElement.textContent = String(value);
    }
    get readyState() {
      return "complete";
    }
    get visibilityState() {
      return "visible";
    }
    get hidden() {
      return false;
    }
    get defaultView() {
      return globalThis.window || globalThis;
    }
    get compatMode() {
      return "CSS1Compat";
    }
    get characterSet() {
      return "UTF-8";
    }
    get contentType() {
      return "text/html";
    }
    get documentURI() {
      return globalThis.location ? globalThis.location.href : "app://localhost/index.html";
    }
    get activeElement() {
      return this.__activeElement || this.body || null;
    }
    set activeElement(value) {
      this.__activeElement = value;
      if (typeof syncNativeCaret === "function") syncNativeCaret();
    }
    get fonts() {
      if (!this.__fonts) {
        this.__fonts = {
          ready: Promise.resolve(),
          add() {},
          remove() {},
          check() {
            return true;
          },
          load() {
            return Promise.resolve([]);
          },
          forEach() {},
          [Symbol.iterator]() {
            return [][Symbol.iterator]();
          },
        };
      }
      return this.__fonts;
    }
    createElement(tag) {
      return wrap(zn.createElement(String(tag)));
    }
    createElementNS(_ns, tag) {
      return this.createElement(tag);
    }
    createTextNode(text) {
      return wrap(zn.createText(text === null || text === undefined ? "" : String(text)));
    }
    createComment(text) {
      return wrap(zn.createComment(text === null || text === undefined ? "" : String(text)));
    }
    createDocumentFragment() {
      return new DocumentFragment();
    }
    importNode(node, deep) {
      // 无跨文档概念：直接深/浅克隆即可（Svelte 5 模板克隆会走这里）。
      return node && typeof node.cloneNode === "function"
        ? node.cloneNode(deep !== false)
        : null;
    }
    createEvent() {
      return new Event("");
    }
    getElementById(id) {
      const node = zn.getElementById(String(id));
      return node < 0 ? null : wrap(node);
    }
    querySelector(selector) {
      return querySelectorIn(this, selector, true);
    }
    querySelectorAll(selector) {
      return querySelectorIn(this, selector, false);
    }
    getElementsByClassName(names) {
      const wanted = String(names).split(/\s+/).filter(Boolean);
      const out = [];
      for (const id of descendantsOf(this.__id)) {
        if (zn.nodeType(id) !== ELEMENT_NODE) continue;
        if (wanted.every((name) => classListContains(id, name))) out.push(wrap(id));
      }
      return out;
    }
    getElementsByTagName(tag) {
      const wanted = String(tag).toLowerCase();
      const out = [];
      for (const id of descendantsOf(this.__id)) {
        if (zn.nodeType(id) !== ELEMENT_NODE) continue;
        if (wanted === "*" || zn.tagName(id) === wanted) out.push(wrap(id));
      }
      return out;
    }
    getElementsByName(name) {
      const wanted = String(name);
      const out = [];
      for (const id of descendantsOf(this.__id)) {
        if (zn.nodeType(id) !== ELEMENT_NODE) continue;
        if (zn.getAttribute(id, "name") === wanted) out.push(wrap(id));
      }
      return out;
    }
    elementFromPoint(x, y) {
      // 命中测试按绘制顺序（layoutRects 注入顺序 = 布局树绘制顺序）
      // 取最后一个包含点的盒：覆盖层/弹窗/菜单永远胜过下层深嵌套文本。
      let best = null;
      for (const [id, r] of layoutRects) {
        if (!r.hit) continue;
        if (r.w <= 0 || r.h <= 0) continue;
        if (x < r.x || x > r.x + r.w || y < r.y || y > r.y + r.h) continue;
        if (r.clip) {
          const c = r.clip;
          if (c.w <= 0 || c.h <= 0) continue;
          if (x < c.x || x > c.x + c.w || y < c.y || y > c.y + c.h) continue;
        }
        best = id;
      }
      if (best === null) return null;
      // 命中文本/注释节点时向上找最近的元素（浏览器 elementFromPoint 只返回 Element，
      // 而事件目标应是按钮/链接等元素；否则 handler 里 e.target.closest(...) 会挂）。
      let cursor = best;
      let guard = 0;
      while (guard++ < 10000) {
        const type = zn.nodeType(cursor);
        if (type === ELEMENT_NODE) return wrap(cursor);
        if (type === DOCUMENT_NODE) break;
        const parent = zn.parent(cursor);
        if (parent < 0) break;
        cursor = parent;
      }
      return wrap(best);
    }
  }

  class DocumentFragment extends Node {
    constructor() {
      super(-1);
      this.__isFragment = true;
      this.__children = [];
    }
    get nodeType() {
      return DOCUMENT_FRAGMENT_NODE;
    }
    get childNodes() {
      return this.__children.slice();
    }
    get children() {
      return this.__children.filter((node) => node.nodeType === ELEMENT_NODE);
    }
    get firstChild() {
      return this.__children[0] || null;
    }
    get lastChild() {
      return this.__children[this.__children.length - 1] || null;
    }
    get firstElementChild() {
      return this.children[0] || null;
    }
    get childElementCount() {
      return this.children.length;
    }
    appendChild(child) {
      if (child instanceof DocumentFragment) {
        for (const node of child.childNodes.slice()) this.appendChild(node);
        return child;
      }
      const existing = this.__children.indexOf(child);
      if (existing >= 0) this.__children.splice(existing, 1);
      this.__children.push(child);
      if (child) child.__fragmentParent = this;
      return child;
    }
    insertBefore(child, reference) {
      if (!reference) return this.appendChild(child);
      this.appendChild(child);
      const index = this.__children.indexOf(child);
      if (index >= 0) this.__children.splice(index, 1);
      const referenceIndex = this.__children.indexOf(reference);
      this.__children.splice(referenceIndex < 0 ? this.__children.length : referenceIndex, 0, child);
      if (child) child.__fragmentParent = this;
      return child;
    }
    removeChild(child) {
      const index = this.__children.indexOf(child);
      if (index >= 0) this.__children.splice(index, 1);
      if (child) child.__fragmentParent = null;
      return child;
    }
    append(...nodes) {
      for (const node of nodes) {
        if (typeof node === "string") {
          this.appendChild(wrap(zn.createText(node)));
        } else if (node) {
          this.appendChild(node);
        }
      }
    }
    querySelector(selector) {
      for (const child of this.__children) {
        if (child.nodeType === ELEMENT_NODE) {
          if (matchesSelector(child, selector)) return child;
          const found = child.querySelector(selector);
          if (found) return found;
        }
      }
      return null;
    }
    querySelectorAll(selector) {
      const out = [];
      const visit = (node) => {
        for (const child of node.__children || []) {
          if (child.nodeType === ELEMENT_NODE) {
            if (matchesSelector(child, selector)) out.push(child);
            visit(child);
          }
        }
      };
      visit(this);
      return out;
    }
    get textContent() {
      return this.__children.map((child) => child.textContent).join("");
    }
    set textContent(value) {
      this.__children = [];
      if (value) this.__children.push(wrap(zn.createText(String(value))));
    }
    cloneNode(deep) {
      const cloned = new DocumentFragment();
      if (deep) {
        for (const child of this.__children) {
          const copy = child.cloneNode(true);
          if (copy) cloned.appendChild(copy);
        }
      }
      return cloned;
    }
  }

  // ---------------------------------------------------------------------------
  // Canvas 2D：录制绘制命令，每帧由 __zenithCanvasFlushAll 一次交给 Rust 光栅化。
  // 命令线与 services/canvas/json.rs 对齐：首元素是操作码，末尾 6 个数字是变换矩阵。
  // ---------------------------------------------------------------------------
  // Path2D：解析 SVG path 字符串或复制另一个 Path2D，转成内部路径命令。
  class Path2D {
    constructor(source) {
      this.__path = [];
      if (typeof source === "string") {
        this.__parseSource(source);
      } else if (source && source.__path) {
        this.__path = source.__path.slice();
      }
    }
    addPath(other) {
      if (other && other.__path) this.__path = this.__path.concat(other.__path);
    }
    moveTo(x, y) { this.__path.push(["M", x, y]); }
    lineTo(x, y) { this.__path.push(["L", x, y]); }
    bezierCurveTo(a, b, c, d, e, f) { this.__path.push(["C", a, b, c, d, e, f]); }
    quadraticCurveTo(cx, cy, x, y) { this.__path.push(["Q", cx, cy, x, y]); }
    rect(x, y, w, h) {
      this.__path.push(["M", x, y], ["L", x + w, y], ["L", x + w, y + h], ["L", x, y + h], ["Z"]);
    }
    closePath() { this.__path.push(["Z"]); }
    arc(cx, cy, r, start, end, ccw) {
      const n = 24;
      let a0 = Number(start) || 0, a1 = Number(end) || 0;
      if (!ccw && a1 < a0) a1 += Math.PI * 2;
      if (ccw && a1 > a0) a1 -= Math.PI * 2;
      const pt = (a) => [cx + Math.cos(a) * r, cy + Math.sin(a) * r];
      const first = pt(a0);
      this.__path.push(["M", first[0], first[1]]);
      for (let i = 1; i <= n; i++) {
        const p = pt(a0 + (a1 - a0) * (i / n));
        this.__path.push(["L", p[0], p[1]]);
      }
    }
    __parseSource(s) {
      const tokens = String(s).match(/[MmLlHhVvCcSsQqTtAaZz]|-?(?:\d*\.\d+|\d+\.?)(?:[eE][+-]?\d+)?/g) || [];
      let i = 0;
      let cmd = null;
      let cx = 0, cy = 0, mx = 0, my = 0;
      let ctrlX = 0, ctrlY = 0;
      const N = () => parseFloat(tokens[i++]);
      const more = () => i < tokens.length && !/[MmLlHhVvCcSsQqTtAaZz]/.test(tokens[i]);
      while (i < tokens.length) {
        if (/[MmLlHhVvCcSsQqTtAaZz]/.test(tokens[i])) cmd = tokens[i++];
        if (!cmd) break;
        const up = cmd.toUpperCase();
        const rel = cmd !== up;
        if (up === "Z") {
          this.__path.push(["Z"]);
          cx = mx; cy = my;
          continue;
        }
        if (up === "M") {
          let x = N(), y = N();
          if (rel) { x += cx; y += cy; }
          this.__path.push(["M", x, y]);
          cx = mx = x; cy = my = y;
          while (more()) {
            let lx = N(), ly = N();
            if (rel) { lx += cx; ly += cy; }
            this.__path.push(["L", lx, ly]);
            cx = lx; cy = ly;
          }
        } else if (up === "L") {
          do {
            let x = N(), y = N();
            if (rel) { x += cx; y += cy; }
            this.__path.push(["L", x, y]);
            cx = x; cy = y;
          } while (more());
        } else if (up === "H") {
          do {
            let x = N();
            if (rel) x += cx;
            this.__path.push(["L", x, cy]);
            cx = x;
          } while (more());
        } else if (up === "V") {
          do {
            let y = N();
            if (rel) y += cy;
            this.__path.push(["L", cx, y]);
            cy = y;
          } while (more());
        } else if (up === "C") {
          do {
            let x1 = N(), y1 = N(), x2 = N(), y2 = N(), x = N(), y = N();
            if (rel) { x1 += cx; y1 += cy; x2 += cx; y2 += cy; x += cx; y += cy; }
            this.__path.push(["C", x1, y1, x2, y2, x, y]);
            ctrlX = x2; ctrlY = y2; cx = x; cy = y;
          } while (more());
        } else if (up === "S") {
          do {
            let x2 = N(), y2 = N(), x = N(), y = N();
            if (rel) { x2 += cx; y2 += cy; x += cx; y += cy; }
            const x1 = 2 * cx - ctrlX, y1 = 2 * cy - ctrlY;
            this.__path.push(["C", x1, y1, x2, y2, x, y]);
            ctrlX = x2; ctrlY = y2; cx = x; cy = y;
          } while (more());
        } else if (up === "Q") {
          do {
            let qx = N(), qy = N(), x = N(), y = N();
            if (rel) { qx += cx; qy += cy; x += cx; y += cy; }
            this.__path.push(["Q", qx, qy, x, y]);
            ctrlX = qx; ctrlY = qy; cx = x; cy = y;
          } while (more());
        } else if (up === "T") {
          do {
            let x = N(), y = N();
            if (rel) { x += cx; y += cy; }
            const qx = 2 * cx - ctrlX, qy = 2 * cy - ctrlY;
            this.__path.push(["Q", qx, qy, x, y]);
            ctrlX = qx; ctrlY = qy; cx = x; cy = y;
          } while (more());
        } else if (up === "A") {
          // 椭圆弧：取终点做直线近似（uPlot 主要用 M/L/C，弧线少见）。
          do {
            N(); N(); N(); N(); N();
            let x = N(), y = N();
            if (rel) { x += cx; y += cy; }
            this.__path.push(["L", x, y]);
            cx = x; cy = y;
          } while (more());
        } else {
          i++;
        }
      }
    }
  }
  globalThis.Path2D = Path2D;

  const canvasContexts = [];

  function matMul(a, b) {
    return [
      a[0] * b[0] + a[2] * b[1], a[1] * b[0] + a[3] * b[1],
      a[0] * b[2] + a[2] * b[3], a[1] * b[2] + a[3] * b[3],
      a[0] * b[4] + a[2] * b[5] + a[4], a[1] * b[4] + a[3] * b[5] + a[5],
    ];
  }

  function makeCanvas2dContext(canvas) {
    const cmds = [];
    let m = [1, 0, 0, 1, 0, 0];
    let path = [];
    let dash = [];
    const stack = [];
    let dirty = true;
    const snap = () => m.slice();
    const push = (cmd) => { cmds.push(cmd); dirty = true; };

    const ctx = {
      canvas,
      fillStyle: "#000000",
      strokeStyle: "#000000",
      font: "10px sans-serif",
      textAlign: "start",
      textBaseline: "alphabetic",
      lineWidth: 1,
      lineCap: "butt",
      lineJoin: "miter",
      globalAlpha: 1,
      globalCompositeOperation: "source-over",
      imageSmoothingEnabled: true,
      shadowBlur: 0,
      shadowColor: "transparent",
      filter: "none",
    };

    ctx.save = function () {
      stack.push({
        fillStyle: ctx.fillStyle, strokeStyle: ctx.strokeStyle,
        font: ctx.font, textAlign: ctx.textAlign, textBaseline: ctx.textBaseline,
        lineWidth: ctx.lineWidth, lineCap: ctx.lineCap, lineJoin: ctx.lineJoin,
        globalAlpha: ctx.globalAlpha, m: m.slice(),
      });
    };
    ctx.restore = function () {
      const s = stack.pop();
      if (!s) return;
      ctx.fillStyle = s.fillStyle;
      ctx.strokeStyle = s.strokeStyle;
      ctx.font = s.font;
      ctx.textAlign = s.textAlign;
      ctx.textBaseline = s.textBaseline;
      ctx.lineWidth = s.lineWidth;
      ctx.lineCap = s.lineCap;
      ctx.lineJoin = s.lineJoin;
      ctx.globalAlpha = s.globalAlpha;
      m = s.m;
    };

    ctx.beginPath = function () { path = []; };
    ctx.closePath = function () { path.push(["Z"]); };
    ctx.moveTo = function (x, y) { path.push(["M", x, y]); };
    ctx.lineTo = function (x, y) { path.push(["L", x, y]); };
    ctx.quadraticCurveTo = function (cx, cy, x, y) { path.push(["Q", cx, cy, x, y]); };
    ctx.bezierCurveTo = function (a, b, c, d, e, f) { path.push(["C", a, b, c, d, e, f]); };
    ctx.rect = function (x, y, w, h) {
      path.push(["M", x, y], ["L", x + w, y], ["L", x + w, y + h], ["L", x, y + h], ["Z"]);
    };
    ctx.arc = function (cx, cy, r, start, end, ccw) {
      const n = 24;
      let a0 = Number(start) || 0;
      let a1 = Number(end) || 0;
      if (!ccw && a1 < a0) a1 += Math.PI * 2;
      if (ccw && a1 > a0) a1 -= Math.PI * 2;
      const pt = (a) => [cx + Math.cos(a) * r, cy + Math.sin(a) * r];
      const first = pt(a0);
      path.push(["M", first[0], first[1]]);
      for (let i = 1; i <= n; i++) {
        const p = pt(a0 + (a1 - a0) * (i / n));
        path.push(["L", p[0], p[1]]);
      }
    };
    ctx.ellipse = function (cx, cy, rx, ry, rot, start, end, ccw) {
      const n = 24;
      let a0 = Number(start) || 0;
      let a1 = Number(end) || 0;
      if (!ccw && a1 < a0) a1 += Math.PI * 2;
      if (ccw && a1 > a0) a1 -= Math.PI * 2;
      const cosR = Math.cos(rot || 0), sinR = Math.sin(rot || 0);
      const pt = (a) => {
        const x = Math.cos(a) * rx, y = Math.sin(a) * ry;
        return [cx + x * cosR - y * sinR, cy + x * sinR + y * cosR];
      };
      const first = pt(a0);
      path.push(["M", first[0], first[1]]);
      for (let i = 1; i <= n; i++) {
        const p = pt(a0 + (a1 - a0) * (i / n));
        path.push(["L", p[0], p[1]]);
      }
    };
    ctx.arcTo = function (x1, y1) { path.push(["L", x1, y1]); };

    const pathOf = (arg) => (arg && arg.__path) ? arg.__path : path;
    ctx.fill = function (arg) {
      const p = pathOf(arg);
      if (!p.length) return;
      const rule = typeof arg === "string" ? arg : undefined;
      push(["fp", p.slice(), ctx.fillStyle, rule === "evenodd" ? "evenodd" : "nonzero", ctx.globalAlpha].concat(snap()));
    };
    ctx.stroke = function (arg) {
      const p = pathOf(arg);
      if (!p.length) return;
      push(["sp", p.slice(), ctx.strokeStyle, ctx.lineWidth, ctx.lineCap, ctx.lineJoin, ctx.globalAlpha].concat(snap()));
    };
    ctx.clip = function () {};

    ctx.fillRect = function (x, y, w, h) {
      push(["fr", x, y, w, h, ctx.fillStyle, ctx.globalAlpha].concat(snap()));
    };
    ctx.strokeRect = function (x, y, w, h) {
      push(["sr", x, y, w, h, ctx.strokeStyle, ctx.lineWidth, ctx.lineCap, ctx.lineJoin, ctx.globalAlpha].concat(snap()));
    };
    ctx.clearRect = function (x, y, w, h) { push(["cr", x, y, w, h]); };
    ctx.fillText = function (t, x, y) {
      push(["ft", String(t), x, y, ctx.font, ctx.textAlign, ctx.textBaseline, ctx.fillStyle, ctx.globalAlpha].concat(snap()));
    };
    ctx.strokeText = function (t, x, y) {
      push(["st", String(t), x, y, ctx.font, ctx.textAlign, ctx.textBaseline, ctx.strokeStyle, ctx.globalAlpha].concat(snap()));
    };

    ctx.translate = function (dx, dy) { m = matMul(m, [1, 0, 0, 1, dx, dy]); };
    ctx.scale = function (sx, sy) { m = matMul(m, [sx, 0, 0, sy, 0, 0]); };
    ctx.rotate = function (r) { const c = Math.cos(r), s = Math.sin(r); m = matMul(m, [c, s, -s, c, 0, 0]); };
    ctx.transform = function (a, b, c, d, e, f) { m = matMul(m, [a, b, c, d, e, f]); };
    ctx.setTransform = function (a, b, c, d, e, f) {
      m = (a === undefined) ? [1, 0, 0, 1, 0, 0] : [a, b, c, d, e, f];
    };
    ctx.resetTransform = function () { m = [1, 0, 0, 1, 0, 0]; };
    ctx.setLineDash = function (a) { dash = Array.prototype.slice.call(a || []); };
    ctx.getLineDash = function () { return dash.slice(); };

    ctx.createLinearGradient = function (x0, y0, x1, y1) {
      return { g: "linear", x0: x0, y0: y0, x1: x1, y1: y1, stops: [], addColorStop: function (o, c) { this.stops.push([o, c]); } };
    };
    ctx.createRadialGradient = function () {
      return { g: "radial", stops: [], addColorStop: function () {} };
    };
    ctx.createPattern = function () { return null; };
    ctx.drawImage = function () {};
    ctx.measureText = function (text) {
      const value = String(text);
      const size = parseFloat(ctx.font) || 10;
      return { width: value.length * size * 0.55, actualBoundingBoxAscent: size * 0.8, actualBoundingBoxDescent: size * 0.2 };
    };
    ctx.getImageData = function (x, y, width, height) {
      const w = Math.max(0, Math.floor(Number(width) || 0));
      const h = Math.max(0, Math.floor(Number(height) || 0));
      return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
    };
    ctx.putImageData = function () {};
    ctx.createImageData = function (width, height) {
      const w = Math.max(0, Math.floor(Number(width) || 0));
      const h = Math.max(0, Math.floor(Number(height) || 0));
      return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
    };
    ctx.getTransform = function () { return { a: m[0], b: m[1], c: m[2], d: m[3], e: m[4], f: m[5] }; };
    ctx.isPointInPath = function () { return false; };
    ctx.isPointInStroke = function () { return false; };

    ctx.__flush = function () {
      if (!dirty || cmds.length === 0 || !canvas.isConnected) return;
      if (typeof globalThis.__zenithCanvasFlush !== "function") return;
      const err = globalThis.__zenithCanvasFlush(canvas.__id, JSON.stringify(cmds), canvas.width, canvas.height);
      if (!err) { cmds.length = 0; dirty = false; }
    };
    canvasContexts.push(ctx);
    return ctx;
  }

  globalThis.__zenithCanvasFlushAll = function () {
    for (let i = canvasContexts.length - 1; i >= 0; i--) {
      const c = canvasContexts[i];
      if (!c.canvas.isConnected) { canvasContexts.splice(i, 1); continue; }
      try { c.__flush(); } catch (e) {}
    }
  };

  // ---------------------------------------------------------------------------
  // global exports
  // ---------------------------------------------------------------------------
  globalThis.Node = Node;
  globalThis.CharacterData = CharacterData;
  globalThis.Text = Text;
  globalThis.Comment = Comment;
  globalThis.Element = Element;
  globalThis.HTMLElement = HTMLElement;
  globalThis.SVGElement = SVGElement;
  globalThis.HTMLInputElement = HTMLInputElement;
  globalThis.HTMLButtonElement = HTMLButtonElement;
  globalThis.HTMLSelectElement = HTMLSelectElement;
  globalThis.HTMLOptionElement = HTMLOptionElement;
  globalThis.HTMLTextAreaElement = HTMLTextAreaElement;
  globalThis.HTMLImageElement = HTMLImageElement;
  globalThis.HTMLCanvasElement = HTMLCanvasElement;
  globalThis.HTMLAnchorElement = HTMLAnchorElement;
  globalThis.HTMLScriptElement = HTMLScriptElement;
  globalThis.HTMLStyleElement = HTMLStyleElement;
  globalThis.HTMLTemplateElement = HTMLTemplateElement;
  globalThis.HTMLFormElement = HTMLFormElement;
  globalThis.HTMLLabelElement = HTMLLabelElement;
  globalThis.HTMLVideoElement = HTMLVideoElement;
  globalThis.HTMLAudioElement = HTMLAudioElement;
  globalThis.HTMLTableElement = HTMLTableElement;
  globalThis.HTMLIFrameElement = HTMLIFrameElement;
  globalThis.HTMLDetailsElement = HTMLDetailsElement;
  globalThis.HTMLDialogElement = HTMLDialogElement;
  globalThis.Document = Document;
  globalThis.DocumentFragment = DocumentFragment;
  globalThis.NodeList = Array;
  globalThis.HTMLCollection = Array;
  globalThis.DOMTokenList = DOMTokenList;
  globalThis.CSSStyleDeclaration = CSSStyleDeclaration;

  globalThis.Event = Event;
  globalThis.CustomEvent = CustomEvent;
  globalThis.UIEvent = UIEvent;
  globalThis.MouseEvent = MouseEvent;
  globalThis.PointerEvent = PointerEvent;
  globalThis.WheelEvent = WheelEvent;
  globalThis.KeyboardEvent = KeyboardEvent;
  globalThis.InputEvent = InputEvent;
  globalThis.FocusEvent = FocusEvent;
  globalThis.DragEvent = DragEvent;
  globalThis.ErrorEvent = ErrorEvent;
  globalThis.PromiseRejectionEvent = PromiseRejectionEvent;
  globalThis.EventTarget = EventTarget;
  globalThis.AbortSignal = AbortSignal;
  globalThis.AbortController = AbortController;

  // 内部工具（browser_shim.js / 测试用）
  globalThis.__zenithDomRuntime = {
    wrap,
    dispatchEventOn,
    reportError,
    matchesSelector,
    querySelectorIn,
    rectOf,
  };

  globalThis.__zenithTagClasses = TAG_CLASSES;

  globalThis.document = wrap(0);
})();
