// Runs in an extension's popup, and in its background worker while the popup
// is open. Ferrite's tabs are in no Chrome window, so Chromium cannot tell an
// extension which tab is the active one, nor open a tab for it. This answers
// the first and passes the second on to Ferrite (see extensions.rs).
((TAB, OPTIONS, SELF) => {
  const C = globalThis.chrome;
  if (!C || !C.runtime || !C.runtime.id) return;
  const KEY = Symbol.for("ferrite.extension");
  if (globalThis[KEY]) { Object.assign(globalThis[KEY], { tab: TAB, self: SELF, on: true }); return; }
  const S = { tab: TAB, self: SELF, on: true };
  Object.defineProperty(globalThis, KEY, { value: S });
  const T = C.tabs, W = C.windows, R = C.runtime;
  const tell = url => { const f = globalThis.__ferriteOpen; if (typeof f === "function") f(String(url)); };
  const full = url => new URL(url, R.getURL("/")).href;
  // Both ways of calling: a promise, or a callback as the last argument.
  const answer = (value, cb) => { const p = Promise.resolve(value); if (typeof cb === "function") { p.then(cb); return undefined; } return p; };
  const last = args => typeof args[args.length - 1] === "function" ? args[args.length - 1] : undefined;
  const swap = (object, name, make) => {
    const old = object && object[name];
    if (typeof old !== "function") return;
    const native = old.bind(object);
    const own = (...args) => S.on ? make(native, args, last(args)) : native(...args);
    try { object[name] = own; } catch (_) {}
  };
  const blank = { id: -1, index: 0, windowId: 1, active: true, highlighted: true, selected: true, pinned: false, incognito: false, audible: false, discarded: false, autoDiscardable: true, groupId: -1, frozen: false, status: "complete", url: "about:blank", title: "" };
  const get = T && typeof T.get === "function" ? T.get.bind(T) : null;
  const current = async () => {
    let t = null;
    if (get && S.tab !== null) { try { t = await get(S.tab); } catch (_) {} }
    return t ? { ...t, active: true, highlighted: true, selected: true, index: 0, windowId: 1 } : { ...blank };
  };
  const here = v => v === undefined || v === 1 || v === -2;
  const wanted = q => q.active !== false && q.highlighted !== false && q.currentWindow !== false && q.lastFocusedWindow !== false
    && here(q.windowId) && !q.pinned && (q.windowType === undefined || q.windowType === "normal");
  if (T) {
    swap(T, "query", (native, [q], cb) => {
      q = q && typeof q === "object" ? q : {};
      // Let Chromium judge the rest (address patterns and so on): not known here.
      const plain = q.title === undefined && (q.url === undefined || q.url === "<all_urls>");
      return answer(plain && wanted(q) ? current().then(t => [t]) : [], cb);
    });
    swap(T, "create", (native, [p], cb) => {
      const url = p && p.url ? full(p.url) : "";
      if (url) tell(url);
      return answer({ ...blank, url, pendingUrl: url }, cb);
    });
    swap(T, "reload", (native, args) => typeof args[0] === "number" || S.tab === null ? native(...args) : native(S.tab, ...args.filter(a => a !== undefined && a !== null)));
    swap(T, "update", (native, args) => typeof args[0] === "number" || S.tab === null ? native(...args) : native(S.tab, ...args.filter(a => a !== undefined && a !== null)));
  }
  if (W) {
    const window = { id: 1, focused: true, type: "normal", state: "normal", incognito: false, alwaysOnTop: false };
    const one = async args => args.some(a => a && a.populate) ? { ...window, tabs: [await current()] } : { ...window };
    swap(W, "getCurrent", (native, args, cb) => answer(one(args), cb));
    swap(W, "getLastFocused", (native, args, cb) => answer(one(args), cb));
    swap(W, "getAll", (native, args, cb) => answer(one(args).then(w => [w]), cb));
    swap(W, "create", (native, [p], cb) => {
      for (const url of [].concat(p && p.url || [])) tell(full(url));
      return answer({ ...window, tabs: [{ ...blank }] }, cb);
    });
  }
  // Chromium takes the popup for a tab; extensions lay it out by what it is.
  const page = typeof globalThis.window === "object" ? globalThis.window : null;
  if (page && T) swap(T, "getCurrent", (native, args, cb) => answer(undefined, cb));
  if (page && C.extension) swap(C.extension, "getViews", (native, [q]) => {
    if (q && q.tabId !== undefined || q && q.windowId !== undefined) return native(q);
    const others = native().filter(v => v !== page), type = q && q.type;
    return type === "popup" ? [page] : type ? native(q).filter(v => v !== page) : [page, ...others];
  });
  swap(R, "getContexts", (native, [q], cb) => {
    const { contextTypes: types, ...rest } = q || {};
    const fits = c => !types || types.includes(c.contextType);
    // `tabId` of a popup is -1, so what it is has to be told from its number.
    return answer(native(rest).then(list => list
      .map(c => S.self !== null && c.tabId === S.self ? { ...c, contextType: "POPUP", tabId: -1, windowId: -1 } : c)
      .filter(fits)), cb);
  });
  swap(R, "openOptionsPage", (native, args, cb) => { if (OPTIONS) tell(full(OPTIONS)); return answer(undefined, cb); });
  // Newer Chromium also has `browser`, which may be another object.
  const B = globalThis.browser;
  if (B && B !== C) {
    for (const [name, from] of [["tabs", T], ["windows", W], ["runtime", R]]) {
      if (!from || !B[name] || B[name] === from) continue;
      for (const f of name === "tabs" ? ["query", "create", "reload", "update", "getCurrent"] : name === "windows" ? ["getCurrent", "getLastFocused", "getAll", "create"] : ["openOptionsPage", "getContexts"]) {
        if (typeof from[f] === "function") try { B[name][f] = from[f]; } catch (_) {}
      }
    }
  }
})
