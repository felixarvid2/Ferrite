// Runs in an extension's popup before its own code, and in its background worker
// right after the first of it. Ferrite's tabs and toolbar are in no Chrome
// window, so Chromium can neither tell an extension about them nor show what it
// wants shown. This answers for tabs and windows, passes on what the extension
// sets, and gives it the user's clicks (see extension_hub.rs).
//
// Everything that needs a permission is asked of Chromium first: addresses and
// titles come from its own `tabs.get`, never from Ferrite, except for a tab
// where the user has just chosen the extension (`activeTab`).
((INIT) => {
  const G = globalThis, KEY = Symbol.for("ferrite.extension");
  if (G[KEY]) return G[KEY].hear(INIT);

  let early = [];  // what Ferrite said before `chrome` was there
  const install = C => {
    if (!early || !C || !C.runtime || !C.runtime.id) return;
    const T = C.tabs, W = C.windows, R = C.runtime, A = C.action, M = C.contextMenus, X = C.scripting;
    const OPTIONS = INIT.options, POPUP = INIT.popup === true, SELF = INIT.self;
    let snap = INIT.now;

    // ------------------------------------------------ to and from Ferrite --
    let count = 0;
    const waiting = new Map();
    const say = m => { const f = G.__ferrite; if (typeof f !== "function") return false; f(JSON.stringify(m)); return true; };
    const ask = m => new Promise((ok, no) => {
      const q = ++count;
      waiting.set(q, [ok, no]);
      if (!say({ ...m, q })) { waiting.delete(q); no(new Error("Ferrite does not answer")); }
    });
    const fire = (event, ...args) => { try { if (event && typeof event.dispatch === "function") event.dispatch(...args); } catch (_) {} };

    // ----------------------------------------------------------- helpers ---
    const full = url => new URL(url, G.location && G.location.href || R.getURL("/")).href;
    const last = args => typeof args[args.length - 1] === "function" ? args[args.length - 1] : undefined;
    // Both ways of calling: a promise, or a callback as the last argument.
    const answer = (value, cb) => { const p = Promise.resolve(value); if (cb) { p.then(cb, () => cb()); return undefined; } return p; };
    const swapped = [];
    const swap = (object, name, make) => {
      const old = object && object[name];
      if (typeof old !== "function") return;
      const native = old.bind(object);
      const own = (...args) => make(native, args, last(args));
      try { object[name] = own; swapped.push([object, name, own]); } catch (_) {}
    };
    const blank = { id: -1, index: 0, windowId: -1, active: false, highlighted: false, selected: false, pinned: false, incognito: false, audible: false, discarded: false, autoDiscardable: true, groupId: -1, frozen: false, status: "complete", url: "about:blank", title: "" };
    const get = T && typeof T.get === "function" ? T.get.bind(T) : null;
    const row = id => snap.tabs.find(r => r.id === id);
    const tabOf = async r => {
      let t = null;
      if (get && !r.own) { try { t = await get(r.id); } catch (_) {} }
      t = t ? { ...t } : { ...blank };
      const seen = snap.open && snap.open[r.id];
      if (seen) { t.url = seen.url; t.title = seen.title; }
      return { ...t, id: r.id, index: r.index, windowId: r.win, active: r.active, highlighted: r.active, selected: r.active, pinned: r.pinned, status: r.loading ? "loading" : "complete" };
    };
    const activeRow = win => snap.tabs.find(r => r.active && r.win === (win === undefined ? snap.focus : win));
    const activeTab = async () => { const r = activeRow(); return r ? tabOf(r) : undefined; };
    const windowOf = async (id, q) => {
      const w = { id, focused: id === snap.focus, type: "normal", state: "normal", incognito: false, alwaysOnTop: false, top: 0, left: 0, width: 1200, height: 800 };
      if (q && q.populate) w.tabs = await Promise.all(snap.tabs.filter(r => r.win === id).map(tabOf));
      return w;
    };
    const glob = (pattern, text) => new RegExp("^" + pattern.split("*").map(s => s.replace(/[\\^$.|?+()[\]{}]/g, "\\$&")).join(".*") + "$", "is").test(text);
    const fits = (pattern, url) => {
      let u; try { u = new URL(url); } catch (_) { return false; }
      const scheme = u.protocol.slice(0, -1);
      if (pattern === "<all_urls>") return ["http", "https", "file", "ftp"].includes(scheme);
      const m = /^([^:]+):\/\/([^/]*)(\/.*)$/.exec(pattern);
      if (!m) return false;
      const host = m[2].replace(/:\*$/, ""), own = host.includes(":") ? u.host : u.hostname;
      return (m[1] === scheme || m[1] === "*" && /^https?$/.test(scheme))
        && (host === "*" || host === own || host.startsWith("*.") && (own === host.slice(2) || own.endsWith(host.slice(1))))
        && glob(m[3], u.pathname + u.search);
    };

    // --------------------------------------------------- tabs and windows --
    if (T) {
      swap(T, "query", (native, [q], cb) => {
        q = q && typeof q === "object" ? q : {};
        const win = q.windowId === -2 ? snap.focus : q.windowId;
        const rows = snap.tabs.filter(r =>
          (q.active === undefined || q.active === r.active) && (q.highlighted === undefined || q.highlighted === r.active)
          && (q.pinned === undefined || q.pinned === r.pinned) && (q.index === undefined || q.index === r.index)
          && (q.currentWindow === undefined || q.currentWindow === (r.win === snap.focus))
          && (q.lastFocusedWindow === undefined || q.lastFocusedWindow === (r.win === snap.focus))
          && (win === undefined || win === r.win)
          && (q.status === undefined || q.status === (r.loading ? "loading" : "complete"))
          && (q.windowType === undefined || q.windowType === "normal") && q.incognito !== true && q.discarded !== true && q.frozen !== true
          && (q.groupId === undefined || q.groupId === -1));
        const urls = q.url === undefined ? null : [].concat(q.url);
        const list = Promise.all(rows.map(tabOf)).then(all => all.filter(t =>
          (!urls || t.url !== undefined && urls.some(p => fits(p, t.url)))
          && (q.title === undefined || t.title !== undefined && glob(q.title, t.title))
          && (q.audible === undefined || q.audible === !!t.audible)
          && (q.muted === undefined || q.muted === !!(t.mutedInfo && t.mutedInfo.muted))));
        return answer(list, cb);
      });
      swap(T, "get", (native, [id], cb) => { const r = row(id); return r ? answer(tabOf(r), cb) : cb ? native(id, cb) : native(id); });
      swap(T, "getSelected", (native, args, cb) => answer(activeTab(), cb));
      swap(T, "create", (native, [p], cb) => {
        p = p || {};
        return answer(ask({ k: "open", url: p.url ? full(p.url) : "", active: p.active !== false && p.selected !== false, pinned: !!p.pinned, win: p.windowId })
          .then(id => { const r = row(id); return r ? tabOf(r) : { ...blank, id: id === null ? -1 : id, pendingUrl: p.url && full(p.url) }; }), cb);
      });
      swap(T, "update", (native, args, cb) => {
        const id = typeof args[0] === "number" ? args[0] : (activeRow() || {}).id;
        const p = args.find(a => a && typeof a === "object") || {};
        const { active, highlighted, selected, pinned, ...rest } = p;
        const go = async () => {
          if (id === undefined) throw new Error("No active tab");
          if (Object.keys(rest).length) await native(id, rest);
          if (active || highlighted || selected || pinned !== undefined) await ask({ k: "tab", id, active: !!(active || highlighted || selected), pinned });
          const r = row(id);
          return r ? tabOf(r) : undefined;
        };
        return answer(go(), cb);
      });
      swap(T, "remove", (native, [ids], cb) => answer(ask({ k: "close", ids: [].concat(ids) }).then(() => undefined), cb));
      for (const name of ["reload", "goBack", "goForward", "detectLanguage", "getZoom", "setZoom"]) swap(T, name, (native, args) => {
        const r = activeRow(), own = args.filter(a => a !== undefined && a !== null);
        const first = name === "setZoom" ? own.length > 1 && typeof own[1] === "number" : typeof own[0] === "number";
        return first || !r ? native(...own) : native(r.id, ...own);
      });
    }
    if (W) {
      const focus = q => snap.focus === null ? Promise.reject(new Error("No current window")) : windowOf(snap.focus, q);
      swap(W, "getCurrent", (native, args, cb) => answer(focus(args[0]), cb));
      swap(W, "getLastFocused", (native, args, cb) => answer(focus(args[0]), cb));
      swap(W, "getAll", (native, args, cb) => answer(Promise.all(snap.wins.map(id => windowOf(id, args[0]))), cb));
      swap(W, "get", (native, args, cb) => {
        const id = args[0] === -2 ? snap.focus : args[0];
        return answer(snap.wins.includes(id) ? windowOf(id, args[1]) : Promise.reject(new Error("No window with id: " + id + ".")), cb);
      });
      // Windows of an extension become tabs.
      swap(W, "create", (native, [p], cb) => answer((async () => {
        const urls = [].concat(p && p.url || []), ids = [];
        for (const url of urls) ids.push(await ask({ k: "open", url: full(url), active: true }));
        const tabs = await Promise.all(ids.map(row).filter(Boolean).map(tabOf));
        return { ...await windowOf(tabs[0] ? tabs[0].windowId : snap.focus), tabs };
      })(), cb));
      swap(W, "update", (native, [id, p], cb) => answer((async () => {
        if (id === -2) id = snap.focus;
        const r = activeRow(id);
        if (p && p.focused && r) await ask({ k: "tab", id: r.id, active: true });
        return windowOf(id);
      })(), cb));
    }

    // The changes since the last time, as Chrome's events.
    const known = new Map();
    const learn = async (r, before) => {
      const t = await tabOf(r), old = known.get(r.id) || {}, change = {};
      if (!before || before.loading !== r.loading) change.status = r.loading ? "loading" : "complete";
      if (before && before.pinned !== r.pinned) change.pinned = r.pinned;
      for (const k of ["url", "title", "favIconUrl"]) if (t[k] && t[k] !== old[k]) change[k] = t[k];
      known.set(r.id, { url: t.url, title: t.title, favIconUrl: t.favIconUrl });
      return [t, change];
    };
    const sync = async now => {
      const old = snap;
      snap = now;
      if (!T) return;
      const was = new Map(old.tabs.map(r => [r.id, r]));
      const ids = new Set(now.tabs.map(r => r.id));
      if (W) for (const w of now.wins) if (!old.wins.includes(w)) fire(W.onCreated, await windowOf(w));
      for (const r of now.tabs) if (!was.has(r.id)) { const [t] = await learn(r); fire(T.onCreated, t); }
      for (const r of old.tabs) if (!ids.has(r.id)) {
        known.delete(r.id);
        fire(T.onRemoved, r.id, { windowId: r.win, isWindowClosing: !now.wins.includes(r.win) });
      }
      for (const r of now.tabs) {
        const b = was.get(r.id);
        if (r.active && !(b && b.active && b.win === r.win)) {
          fire(T.onActivated, { tabId: r.id, windowId: r.win });
          fire(T.onHighlighted, { tabIds: [r.id], windowId: r.win });
        }
      }
      if (W) for (const w of old.wins) if (!now.wins.includes(w)) fire(W.onRemoved, w);
      if (W && now.focus !== old.focus) fire(W.onFocusChanged, now.focus === null ? -1 : now.focus);
      for (const r of now.tabs) {
        const b = was.get(r.id);
        if (b && b.loading === r.loading && b.pinned === r.pinned && b.mark === r.mark) continue;
        const [t, change] = await learn(r, b);
        if (Object.keys(change).length) fire(T.onUpdated, r.id, change, t);
      }
    };

    // -------------------------------------------------------- the button ---
    // Ferrite's toolbar shows a picture of 32 pixels.
    const picture = async source => {
      const pick = sizes => sizes[Object.keys(sizes).map(Number).sort((a, b) => a - b).reduce((best, n) => best >= 32 ? best : n, 0)];
      let image = source.imageData;
      if (image && !image.data) image = pick(image);
      if (!image) {
        const path = typeof source.path === "string" ? source.path : source.path && pick(source.path);
        if (!path) return null;
        image = await (await fetch(full(path))).blob();
      }
      const bitmap = await createImageBitmap(image), side = 32, canvas = new OffscreenCanvas(side, side), scale = side / Math.max(bitmap.width, bitmap.height);
      const w = bitmap.width * scale, h = bitmap.height * scale;
      canvas.getContext("2d").drawImage(bitmap, (side - w) / 2, (side - h) / 2, w, h);
      const bytes = new Uint8Array(await (await canvas.convertToBlob()).arrayBuffer());
      return "data:image/png;base64," + btoa(String.fromCharCode(...bytes));
    };
    if (A) {
      const color = A.getBadgeBackgroundColor && A.getBadgeBackgroundColor.bind(A);
      const report = (name, make) => swap(A, name, (native, args) => {
        const d = args[0] && typeof args[0] === "object" ? args[0] : { tabId: typeof args[0] === "number" ? args[0] : undefined };
        const result = native(...args);
        Promise.resolve(make(d)).then(set => set && say({ k: "button", tab: d.tabId === undefined || d.tabId === null ? null : d.tabId, set })).catch(() => {});
        return result;
      });
      const text = v => v === undefined || v === null ? null : String(v);
      report("setBadgeText", d => ({ badge: text(d.text) }));
      report("setBadgeBackgroundColor", d => color(d.tabId === undefined ? {} : { tabId: d.tabId }).then(c => ({ color: c.slice(0, 3) })));
      report("setTitle", d => ({ title: text(d.title) }));
      report("setPopup", d => ({ popup: d.popup ? full(d.popup) : text(d.popup) }));
      report("setIcon", d => picture(d).then(icon => ({ icon })));
      report("enable", () => ({ enabled: true }));
      report("disable", () => ({ enabled: false }));
      swap(A, "openPopup", (native, args, cb) => answer(ask({ k: "popup" }).then(() => undefined), cb));
      swap(A, "getUserSettings", (native, args, cb) => answer({ isOnToolbar: snap.shown !== false }, cb));
      if (!POPUP) {
        const all = ["getBadgeText", "getBadgeBackgroundColor", "getTitle", "getPopup"].map(n => A[n]({}));
        Promise.all(all).then(([badge, c, title, popup]) => say({ k: "button", tab: null, set: { badge, color: c.slice(0, 3), title, popup } })).catch(() => {});
      }
    }

    // ------------------------------------------------- the context menu ----
    if (M) {
      swap(M, "create", (native, [p, cb]) => {
        const id = native(p, () => {
          const e = R.lastError;
          // One that is there already may be new to Ferrite.
          if (!e || /duplicate/i.test(e.message)) say({ known: !!e, k: "menu", op: "create", props: { ...p, id, onclick: undefined } });
          if (typeof cb === "function") cb();
        });
        return id;
      });
      const after = (name, tell) => swap(M, name, (native, args, cb) => {
        const own = args.filter(a => typeof a !== "function");
        return answer(native(...own).then(v => { say({ k: "menu", op: name, ...tell(...own) }); return v; }), cb);
      });
      after("update", (id, props) => ({ id, props: { ...props, onclick: undefined } }));
      after("remove", id => ({ id }));
      after("removeAll", () => ({}));
    }

    // ---------------------------------- code in a page, with `activeTab` ---
    if (X) {
      const text = async files => (await Promise.all([].concat(files || []).map(f => fetch(R.getURL(f)).then(r => r.text())))).join("\n;\n");
      const instead = (name, run) => swap(X, name, (native, [d], cb) => answer(native(d).catch(e => {
        const tab = d && d.target && d.target.tabId;
        if (!snap.open || !snap.open[tab]) throw e;
        return run(d, tab);
      }), cb));
      instead("executeScript", async (d, tab) => {
        const code = d.func ? `(${d.func})(...${JSON.stringify(d.args || [])})` : await text(d.files);
        return [{ frameId: 0, result: await ask({ k: "inject", op: "run", tab, code, main: d.world === "MAIN" }) }];
      });
      const css = async d => d.css !== undefined ? d.css : (await text(d.files)).replace(/\n;\n/g, "\n");
      instead("insertCSS", async (d, tab) => { await ask({ k: "inject", op: "css", tab, code: await css(d) }); });
      instead("removeCSS", async (d, tab) => { await ask({ k: "inject", op: "uncss", tab, code: await css(d) }); });
    }

    // ------------------------------------------------------- the runtime ---
    // Chromium takes the popup for a tab; extensions lay it out by what it is.
    const page = typeof G.window === "object" ? G.window : null;
    if (POPUP && T) swap(T, "getCurrent", (native, args, cb) => answer(undefined, cb));
    if (POPUP && page && C.extension) swap(C.extension, "getViews", (native, [q]) => {
      if (q && q.tabId !== undefined || q && q.windowId !== undefined) return native(q);
      const others = native().filter(v => v !== page), type = q && q.type;
      return type === "popup" ? [page] : type ? native(q).filter(v => v !== page) : [page, ...others];
    });
    swap(R, "getContexts", (native, [q], cb) => {
      const { contextTypes: types, ...rest } = q || {};
      const popup = POPUP ? SELF : snap.popup;
      // `tabId` of a popup is -1, so what it is has to be told from its number.
      return answer(native(rest).then(list => list
        .map(c => popup && c.tabId === popup ? { ...c, contextType: "POPUP", tabId: -1, windowId: -1 } : c)
        .filter(c => !types || types.includes(c.contextType))), cb);
    });
    swap(R, "openOptionsPage", (native, args, cb) => answer(OPTIONS ? ask({ k: "open", url: R.getURL(OPTIONS), active: true }).then(() => undefined) : undefined, cb));

    // ------------------------------------------------- what Ferrite says ---
    const heard = new Set();
    const hear = m => {
      // The same one may come twice around the start of a worker.
      if (m && m.n) { if (heard.has(m.n)) return; heard.add(m.n); say({ k: "got", n: m.n }); }
      switch (m && m.k) {
        case "init":
        case "sync": sync(m.now); break;
        case "reply": {
          const w = waiting.get(m.q);
          waiting.delete(m.q);
          if (w) m.error === undefined ? w[0](m.value) : w[1](new Error(m.error));
          break;
        }
        case "click": activeTab().then(t => t && fire(A && A.onClicked, t, { modifiers: [], button: 0 })); break;
        // It was installed before Ferrite listened: once more, for its menus.
        case "again": fire(R.onInstalled, { reason: "update", previousVersion: R.getManifest().version }); break;
        case "command": activeTab().then(t => fire(C.commands && C.commands.onCommand, m.name, t)); break;
        case "chosen": {
          // Chromium keeps the marks too.
          if (m.info.checked !== undefined && M) M.update(m.info.menuItemId, { checked: m.info.checked }).catch(() => {});
          const r = row(m.tab);
          (r ? tabOf(r) : Promise.resolve(undefined)).then(t => fire(M && M.onClicked, m.info, t));
          break;
        }
      }
    };
    const missed = early;
    early = null;
    Object.defineProperty(G, KEY, { value: { hear }, configurable: true });
    say({ k: "ready", menus: !!M });
    // After the extension's own code, which adds its listeners.
    if (missed.length) setTimeout(() => missed.forEach(hear), 0);

    // Newer Chromium also has `browser`, which may be another object.
    const B = G.browser;
    if (B && B !== C) for (const [object, name, own] of swapped) {
      const space = Object.keys(C).find(k => C[k] === object);
      try { if (space && B[space] && B[space] !== object) B[space][name] = own; } catch (_) {}
    }
  };

  // A worker that has not begun has no `chrome` yet, and Chromium lets no code
  // in between that and the extension's own. So this comes right after it: the
  // listeners are there (see `fire`), and events come later still.
  const made = () => G.chrome && Object.getOwnPropertyDescriptor(G.chrome, "runtime");
  if (made()) return install(G.chrome);
  if (typeof G.document === "object") return;
  Object.defineProperty(G, KEY, { configurable: true, value: { hear: m => {
    if (m.k === "init" || m.k === "sync") INIT.now = m.now; else early.push(m);
  } } });
  const wait = () => { if (made()) install(G.chrome); else setTimeout(wait, 1); };
  setTimeout(wait, 0);
})
