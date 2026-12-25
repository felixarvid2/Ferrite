// Browser UI strip: renders state pushed from Rust (ferrite.onState) and
// sends user actions through the ferrite:// API.
"use strict";
const $ = id => document.getElementById(id);
async function api(cmd, args) {
  const res = await fetch("/api/" + cmd + "?a=" + encodeURIComponent(JSON.stringify(args || {})), { method: "POST" });
  const data = await res.json().catch(() => null);
  if (!res.ok) throw new Error(data && data.error || res.statusText);
  return data;
}
const cmd = name => api("command", { name });
// The same page also runs as the vertical-tabs sidebar (chrome.html#side).
const SIDE = location.hash === "#side";
if (SIDE) document.documentElement.dataset.side = "";

let state = null;
let editing = false;        // user is typing in the address bar
let typed = "";             // what the user typed (without inline completion)
let suggestions = [];
let sel = -1;
let suggestSeq = 0;

const ICON = "ferrite://app/icon.svg";
const LOCK = '<svg viewBox="0 0 16 16"><rect x="3.5" y="7" width="9" height="6.5" rx="1.2"/><path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2"/></svg>';
const INFO = '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="none" stroke="currentColor"/><path d="M8 7.5v4M8 5v.1"/></svg>';
const ICON_SVG = '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6.2" fill="none" stroke="currentColor"/><path d="M6 11V5h4.2M6 8h3.2"/></svg>';
const WARN = '<svg viewBox="0 0 16 16"><path d="M8 2.5 14 13H2z"/><path d="M8 6.5v3M8 11.2v.1"/></svg>';

// As ferrite_core::reader::SIZES.
const READER_SIZES = [15, 16, 17, 19, 21, 23, 26, 29, 32];

// ---------------------------------------------------------------- height
let lastHeight = 0;
function reportHeight() {
  if (SIDE) return;
  const h = Math.ceil(document.body.getBoundingClientRect().height);
  if (h !== lastHeight && h > 0) { lastHeight = h; api("set_height", { height: h }).catch(() => {}); }
}
new ResizeObserver(reportHeight).observe(document.body);

// ---------------------------------------------------------------- render
const NEW_TAB = t("New Tab");
// A translated sentence with elements in the places of its {names}.
const rich = (text, parts) => text.split(/(\{\w+\})/).map(p => parts[/^\{(\w+)\}$/.exec(p)?.[1]] ?? p);
const COLOR_NAMES = { grey: t("Grey"), blue: t("Blue"), green: t("Green"), amber: t("Amber"), red: t("Red"), pink: t("Pink"), purple: t("Purple"), teal: t("Teal") };
// The first workspace's name is stored in English until the user changes it.
const wsName = w => w.id === 1 && w.name === "Default" ? t("Default") : w.name;
$("newtab").dataset.label = t("New tab");
function el(tag, cls, text) { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; }

// Sites without a favicon get a coloured letter, stable per host.
function letterFor(pageUrl) {
  let host = ""; try { host = new URL(pageUrl).hostname.replace(/^www\./, ""); } catch (_) {}
  const d = el("span", "letter", (host[0] || "•"));
  let h = 0; for (const c of host) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  d.style.background = `hsl(${h % 360} 45% 42%)`;
  return d;
}
function favicon(url, pageUrl) {
  if (pageUrl && pageUrl.startsWith("ferrite:")) url = ICON;
  // Unloaded (restored or sleeping) tabs have no reported favicon yet: try
  // the site's conventional /favicon.ico before falling back to a letter.
  if (!url && /^https?:/.test(pageUrl || "")) { try { url = new URL(pageUrl).origin + "/favicon.ico"; } catch (_) {} }
  if (!url) return letterFor(pageUrl);
  const img = document.createElement("img");
  img.alt = "";
  img.src = url;
  img.onerror = () => img.replaceWith(letterFor(pageUrl));
  return img;
}

// Group headers, by group id.
const headers = new Map();

function renderTabs() {
  const box = $("tabs");
  const existing = new Map([...box.querySelectorAll(".tab")].map(c => [Number(c.dataset.id), c]));
  const groups = new Map((state.groups || []).map(g => [g.id, g]));
  const order = [];
  let previous = null;
  for (const t of state.tabs) {
    const group = groups.get(t.group);
    if (group && group.id !== previous) {
      let head = headers.get(group.id);
      if (!head) headers.set(group.id, head = makeHeader(group.id));
      paintHeader(head, group);
      order.push(head);
    }
    previous = group ? group.id : null;
    let node = existing.get(t.id);
    if (!node) node = makeTab(t.id);
    existing.delete(t.id);
    node.classList.toggle("active", t.id === state.active);
    node.classList.toggle("pinned", t.pinned);
    node.classList.toggle("closing", t.closing);
    node.classList.toggle("sleeping", !!t.sleeping);
    node.classList.toggle("grouped", !!group);
    if (group) node.dataset.c = group.color; else delete node.dataset.c;
    node.hidden = !!(group && group.collapsed);
    let host = ""; try { host = new URL(t.url).hostname.replace(/^www\./, ""); } catch (_) {}
    const title = t.title || (t.url === "ferrite://newtab/" ? NEW_TAB : host || t.url) || NEW_TAB;
    node.title = title;
    node.querySelector(".tab-title").textContent = title;
    const icon = node.querySelector(".tab-icon");
    const want = t.loading ? "loading" : (t.crashed ? "crashed" : (t.favicon || "letter:" + t.url));
    if (icon.dataset.want !== want) {
      icon.dataset.want = want;
      icon.replaceChildren(t.loading ? el("div", "spinner") : t.crashed ? Object.assign(el("span"), { innerHTML: WARN }) : favicon(t.favicon, t.url));
    }
    node.querySelector(".tab-media").hidden = !t.media;
    node.querySelector(".tab-ai").hidden = !t.ai;
    node.classList.toggle("ai", !!t.ai);
    order.push(node);
  }
  for (const n of [...box.children]) if (!order.includes(n)) n.remove();
  for (const id of headers.keys()) if (!groups.has(id)) headers.delete(id);
  order.forEach((n, i) => { if (box.children[i] !== n) box.insertBefore(n, box.children[i] || null); });
}

function makeHeader(id) {
  const n = el("button", "group-head");
  n.dataset.group = id;
  n.draggable = true;
  n.append(el("span", "group-name"), el("span", "group-count"));
  n.addEventListener("click", () => api("group_toggle", { group: id }));
  n.addEventListener("contextmenu", e => { e.preventDefault(); api("group_menu", { group: id, x: Math.round(e.clientX), y: Math.round(e.clientY) }); });
  n.addEventListener("dblclick", e => { e.preventDefault(); e.stopPropagation(); });
  n.addEventListener("dragstart", e => { dragGroup = id; startDrag(e, "g" + id); });
  n.addEventListener("dragend", endDrag);
  n.addEventListener("dragover", e => {
    if (dragId == null) return;
    e.preventDefault();
    mark(n, before(e, n));
  });
  n.addEventListener("drop", e => {
    e.preventDefault();
    if (dragId == null) return;
    // The first half is in front of the group, the second its first place.
    const rest = state.tabs.filter(t => t.id !== dragId);
    const first = rest.findIndex(t => t.group === id);
    if (first >= 0) api("move_tab", { tab: dragId, index: first, group: before(e, n) ? null : id });
    clearDrop();
  });
  return n;
}
function paintHeader(n, g) {
  const count = state.tabs.filter(t => t.group === g.id).length;
  n.dataset.c = g.color;
  n.classList.toggle("collapsed", g.collapsed);
  n.classList.toggle("unnamed", !g.name);
  n.setAttribute("aria-expanded", String(!g.collapsed));
  const v = { name: g.name || t("Unnamed group"), n: count };
  n.title = g.collapsed
    ? (count === 1 ? t("{name}: {n} tab. Click to expand, right-click for more.", v) : t("{name}: {n} tabs. Click to expand, right-click for more.", v))
    : (count === 1 ? t("{name}: {n} tab. Click to collapse, right-click for more.", v) : t("{name}: {n} tabs. Click to collapse, right-click for more.", v));
  n.querySelector(".group-name").textContent = g.name;
  n.querySelector(".group-count").textContent = g.collapsed ? count : "";
}

// Dragging a tab, or a group by its header.
let dragId = null;
let dragGroup = null;
function startDrag(e, data) { e.dataTransfer.effectAllowed = "move"; e.dataTransfer.setData("text/plain", data); }
function endDrag() { dragId = null; dragGroup = null; clearDrop(); }
function before(e, n) {
  const r = n.getBoundingClientRect();
  return SIDE ? e.clientY < r.top + r.height / 2 : e.clientX < r.left + r.width / 2;
}
function mark(n, first) { clearDrop(); n.classList.add(first ? "drag-over-left" : "drag-over-right"); }
function makeTab(id) {
  const n = el("div", "tab");
  n.dataset.id = id;
  n.setAttribute("role", "tab");
  n.draggable = true;
  n.append(el("span", "tab-icon"), el("span", "tab-title"), Object.assign(el("span", "tab-media", "●"), { title: t("Using camera or microphone") }),
    Object.assign(el("span", "tab-ai", t("AI")), { title: t("Controlled by an AI client"), hidden: true }));
  const close = el("button", "tab-close");
  close.title = t("Close tab (Ctrl+W)");
  close.innerHTML = '<svg viewBox="0 0 16 16"><path d="m3 3 10 10M13 3 3 13"/></svg>';
  close.addEventListener("click", e => { e.stopPropagation(); api("close_tab", { tab: id }); });
  n.append(close, el("span", "tab-group"));
  n.addEventListener("mousedown", e => { if (e.button === 0) api("activate_tab", { tab: id }); });
  n.addEventListener("auxclick", e => { if (e.button === 1) { e.preventDefault(); api("close_tab", { tab: id }); } });
  n.addEventListener("contextmenu", e => { e.preventDefault(); api("tab_menu", { tab: id, x: Math.round(e.clientX), y: Math.round(e.clientY) }); });
  n.addEventListener("dblclick", e => e.preventDefault());
  n.addEventListener("dragstart", e => { dragId = id; startDrag(e, String(id)); });
  n.addEventListener("dragend", endDrag);
  n.addEventListener("dragover", e => {
    if ((dragId == null && dragGroup == null) || dragId === id) return;
    e.preventDefault();
    mark(n, before(e, n));
  });
  n.addEventListener("drop", e => {
    e.preventDefault();
    const after = before(e, n) ? 0 : 1;
    const target = state.tabs.find(t => t.id === id);
    if (dragGroup != null && target) {
      const rest = state.tabs.filter(t => t.group !== dragGroup).map(t => t.id);
      if (rest.includes(id)) api("group_move", { group: dragGroup, index: rest.indexOf(id) + after });
    } else if (dragId != null && dragId !== id && target) {
      const ids = state.tabs.map(t => t.id).filter(t => t !== dragId);
      // Dropped on a tab: in that tab's group, or in none.
      api("move_tab", { tab: dragId, index: ids.indexOf(id) + after, group: target.group ?? null });
    }
    clearDrop();
  });
  return n;
}
function clearDrop() { document.querySelectorAll(".drag-over-left,.drag-over-right").forEach(n => n.classList.remove("drag-over-left", "drag-over-right")); }

// ---------------------------------------------------------------- workspaces
function renderWorkspace() {
  const ws = state.workspaces;
  const current = ws && ws.list.find(w => w.id === ws.current);
  const shown = !!current && ws.list.length > 1;
  const button = $("workspace");
  button.hidden = !shown;
  if (!shown) { delete document.documentElement.dataset.ws; return; }
  document.documentElement.dataset.ws = current.color;
  button.dataset.c = current.color;
  button.querySelector(".dot").textContent = Array.from(wsName(current))[0] || "";
  button.querySelector(".name").textContent = wsName(current);
  button.title = current.own_logins ? t("Workspace: {name} (own logins)", { name: wsName(current) }) : t("Workspace: {name}", { name: wsName(current) });
}

let confirmShown = null;
function renderConfirm() {
  const c = SIDE ? null : state.confirm;
  $("confirm").hidden = !c;
  if (!c) { confirmShown = null; return; }
  if (confirmShown === c.id) return;
  confirmShown = c.id;
  $("confirm-title").textContent = c.title;
  $("confirm-message").textContent = c.message;
  const pages = c.pages.slice(0, 4).map(p => el("li", null, p));
  if (c.pages.length > 4) pages.push(el("li", null, t("and {n} more", { n: c.pages.length - 4 })));
  $("confirm-pages").replaceChildren(...pages);
  $("confirm-ok").textContent = c.accept;
  // Cancel has the keys: Enter or Escape lose nothing.
  setTimeout(() => $("confirm-cancel").focus(), 0);
}
function answerConfirm(accept) { if (confirmShown != null) api("confirm", { id: confirmShown, accept }); }
$("confirm-cancel").onclick = () => answerConfirm(false);
$("confirm-ok").onclick = () => answerConfirm(true);
$("confirm").addEventListener("keydown", e => { if (e.key === "Escape") { e.preventDefault(); answerConfirm(false); } });

// The form of a workspace or a tab group.
let editing_ = null; // { kind, id }
function openEditor(kind, id) {
  if (SIDE || !state) return;
  const ws = state.workspaces;
  const item = kind === "group" ? (state.groups || []).find(g => g.id === id) : ws && ws.list.find(w => w.id === id);
  if (!ws || (id != null && !item)) return;
  editing_ = { kind, id };
  $("edit-title").textContent = kind === "group" ? t("Tab group") : item ? t("Edit workspace") : t("New workspace");
  $("edit-name").value = item ? item.name : "";
  $("edit-name").placeholder = kind === "group" ? t("Name (optional)") : t("Name, such as Work");
  $("edit-own").hidden = kind === "group";
  $("edit-own-box").checked = !!(item && item.own_logins);
  $("edit-own-box").disabled = !!item;
  $("edit-error").textContent = "";
  $("edit-save").textContent = item ? t("Save") : t("Create");
  const color = item ? item.color : ws.colors[1 + ws.list.length % (ws.colors.length - 1)];
  $("edit-colors").replaceChildren(...ws.colors.map(c => {
    const b = el("button", "color-dot");
    b.type = "button";
    b.dataset.c = c;
    b.title = COLOR_NAMES[c] || c;
    b.setAttribute("role", "radio");
    b.setAttribute("aria-checked", String(c === color));
    b.onclick = () => {
      for (const o of $("edit-colors").children) o.setAttribute("aria-checked", String(o === b));
      // A group changes colour at once.
      if (editing_ && editing_.kind === "group") saveEditor(false);
    };
    return b;
  }));
  $("editbar").hidden = false;
  reportHeight();
  setTimeout(() => { $("edit-name").focus(); $("edit-name").select(); }, 0);
}
function closeEditor() {
  editing_ = null;
  $("editbar").hidden = true;
  reportHeight();
  api("focus_content");
}
function saveEditor(close = true) {
  if (!editing_) return;
  const color = $("edit-colors").querySelector('[aria-checked="true"]').dataset.c;
  const name = $("edit-name").value;
  const call = editing_.kind === "group"
    ? api("group_save", { group: editing_.id, name, color })
    : api("workspace_save", { id: editing_.id, name, color, own_logins: $("edit-own-box").checked });
  call.then(() => { if (close) closeEditor(); }, e => { $("edit-error").textContent = e.message; });
}
$("editbar").addEventListener("submit", e => { e.preventDefault(); saveEditor(); });
$("edit-cancel").onclick = closeEditor;
$("editbar").addEventListener("keydown", e => { if (e.key === "Escape") { e.preventDefault(); closeEditor(); } });
$("workspace").onclick = () => { const r = $("workspace").getBoundingClientRect(); api("workspace_menu", { x: Math.round(r.left), y: Math.round(r.bottom) }); };

function renderNav() {
  let nav = state.nav || {};
  $("back").disabled = !nav.can_back;
  $("forward").disabled = !nav.can_forward;
  $("reload").classList.toggle("loading", !!nav.loading);
  $("reload").title = nav.loading ? t("Stop (Esc)") : t("Reload (Ctrl+R)");
  if (!editing) { $("address").value = nav.display_url || ""; paintAddressView(nav.display_url || ""); }
  const sec = $("security");
  if (!nav.display_url) nav = Object.assign({}, nav, { security: "" }); // New Tab page: no chip
  sec.className = nav.security || "";
  sec.innerHTML = { secure: LOCK, insecure: WARN + t("Not secure"), error: WARN + t("Not private"), internal: "", local: INFO + t("File"), reader: INFO + t("Reader") }[nav.security] || "";
  sec.title = { secure: t("Connection is secure (HTTPS)"), insecure: t("This connection is not encrypted"), error: t("The certificate of this site is not valid"), local: t("Local file"), reader: t("A simplified copy of the page, made by Ferrite") }[nav.security] || "";
  const zoom = $("zoom");
  zoom.hidden = !nav.zoom || nav.zoom === nav.zoom_default;
  zoom.textContent = (nav.zoom || 100) + "%";
  const reader = $("reader");
  reader.hidden = !(nav.readerable || nav.reader);
  reader.classList.toggle("on", !!nav.reader);
  reader.title = nav.reader ? t("Close reader view (Esc)") : t("Reader view (F9)");
  reader.setAttribute("aria-pressed", String(!!nav.reader));
  const prefs = state.reader_prefs;
  $("readerbar").hidden = !prefs;
  if (prefs) {
    for (const group of document.querySelectorAll("#readerbar [data-pref]"))
      for (const b of group.children) b.setAttribute("aria-pressed", String(b.dataset.value === prefs[group.dataset.pref]));
    $("rb-smaller").disabled = prefs.size <= READER_SIZES[0];
    $("rb-larger").disabled = prefs.size >= READER_SIZES[READER_SIZES.length - 1];
  }
  $("star").classList.toggle("on", !!nav.bookmarked);
  const bl = state.blocking || {};
  const shield = $("shield");
  shield.hidden = !(bl.global && bl.site);
  shield.classList.toggle("off", !bl.enabled);
  const badge = $("shield-badge");
  badge.hidden = !bl.enabled || !(bl.count > 0);
  badge.textContent = bl.count > 99 ? "99+" : String(bl.count || "");
  shield.title = !bl.enabled ? (bl.site ? t("Ad blocking is off on {site}", { site: bl.site }) : t("Ad blocking is off on this site"))
    : bl.count ? t("{n} blocked on {site}", { n: bl.count, site: bl.site }) : t("Ad blocking is on");
  $("pass").hidden = !state.passwords;
  $("star").hidden = state.private || !nav.url || nav.url.startsWith("ferrite:");
  const p = $("progress");
  p.classList.toggle("on", !!nav.loading);
  p.style.width = nav.loading ? Math.max(8, Math.round((nav.progress || 0) * 100)) + "%" : "100%";
  // Find bar
  const find = nav.find || {};
  $("findbar").hidden = !find.open;
  if (find.open) {
    if (document.activeElement !== $("find-input") && $("find-input").value !== find.text) $("find-input").value = find.text || "";
    $("find-count").textContent = find.text ? (find.count ? t("{active} of {count}", { active: find.active, count: find.count }) : t("No results")) : "";
    $("find-count").classList.toggle("none", !!find.text && !find.count);
  }
  $("crashbar").hidden = !nav.crashed;
  $("extensions").hidden = !state.extensions;
  if (!state.extensions) $("exts").replaceChildren();
  $("agent").hidden = state.agent == null;
  $("agent").classList.toggle("open", !!state.agent);
  $("agent").setAttribute("aria-pressed", String(!!state.agent));
}

// Unfocused address bar: dim the scheme/path, show the host in full ink.
function paintAddressView(url) {
  const view = $("address-view");
  view.replaceChildren();
  $("address").classList.toggle("has-view", !!url);
  if (!url) return;
  let u; try { u = new URL(url); } catch (_) { view.textContent = url; return; }
  if (!/^https?:$/.test(u.protocol)) { view.append(el("b", null, url)); return; }
  const host = u.host;
  const i = url.indexOf(host);
  const pre = url.slice(0, i).replace(/^https:\/\//, ""), rest = url.slice(i + host.length);
  view.append(pre, el("b", null, host), rest === "/" ? "" : rest);
}

function renderBookmarks() {
  const bar = $("bookmarks");
  const items = state.bookmarks_bar;
  // An empty bar is noise: it appears with the first bookmark.
  bar.hidden = items == null || state.private || !items.length;
  if (bar.hidden) return;
  bar.replaceChildren();
  for (const b of items) {
    const n = el("div", "bm");
    n.title = b.url ? `${b.title}\n${b.url}` : b.title;
    if (b.kind === "folder") {
      n.append(Object.assign(el("span"), { innerHTML: '<svg viewBox="0 0 16 16"><path d="M2 4.5h4l1.5 1.5H14V12H2z"/></svg>' }), el("span", null, b.title));
      n.addEventListener("click", () => cmd("bookmarks"));
    } else {
      let fav; try { fav = new URL(b.url).origin + "/favicon.ico"; } catch (_) {}
      n.append(favicon(fav, b.url), el("span", null, b.title || b.url));
      n.addEventListener("click", e => api("open_url", { url: b.url, background: e.ctrlKey || e.metaKey }));
      n.addEventListener("auxclick", e => { if (e.button === 1) api("open_url", { url: b.url, background: true }); });
    }
    bar.append(n);
  }
}

function renderPrompts() {
  const box = $("prompts");
  box.replaceChildren();
  const names = { camera: t("use your camera"), microphone: t("use your microphone"), screen: t("share your screen"), geolocation: t("know your location"),
    notifications: t("show notifications"), clipboard: t("read the clipboard"), midi_sysex: t("control MIDI devices"), protected_media: t("play protected content (DRM)"),
    storage_access: t("use cookies across sites"), window_management: t("manage windows on your screens"), local_fonts: t("use your local fonts"),
    multiple_downloads: t("download multiple files"), keyboard_lock: t("capture your keyboard"), pointer_lock: t("lock your mouse pointer"), sensors: t("use motion sensors") };
  for (const p of state.prompts || []) {
    const row = el("div", "prompt");
    let host = p.origin; try { host = new URL(p.origin).host; } catch (_) {}
    const what = p.permissions.map(x => names[x] || x.replace(/_/g, " ")).join(", ");
    const text = el("div", "grow what");
    const icon = el("span"); icon.innerHTML = '<svg viewBox="0 0 16 16"><path d="M8 1.8 13 4v4c0 3-2.2 5.3-5 6.2C5.2 13.3 3 11 3 8V4z"/></svg>';
    const words = el("span"); words.append(...rich(t("{host} wants to {what}"), { host: el("b", null, host), what }));
    text.append(icon, words);
    const remember = Object.assign(document.createElement("input"), { type: "checkbox", checked: true });
    const label = el("label"); label.append(remember, t("Remember"));
    const allow = el("button", "pbtn primary", t("Allow"));
    const block = el("button", "pbtn", t("Block"));
    allow.onclick = () => api("permission", { id: p.id, allow: true, remember: remember.checked });
    block.onclick = () => api("permission", { id: p.id, allow: false, remember: remember.checked });
    row.append(text, label, block, allow);
    box.append(row);
  }
  // "Save password to Proton Pass?" (the password itself never reaches this page).
  const ps = state.pass_save;
  if (ps) {
    const row = el("div", "prompt");
    row.id = "pass-save";
    const text = el("div", "grow what");
    const icon = el("span"); icon.innerHTML = '<svg viewBox="0 0 16 16"><circle cx="5.5" cy="8" r="2.6" fill="none" stroke="currentColor"/><path d="M8.1 8H14M12 8v2.5M14 8v1.5"/></svg>';
    const words = el("span");
    const answer = action => () => api("pass_save_answer", { id: ps.id, action });
    const btn = (label, action, primary) => {
      const b = el("button", primary ? "pbtn primary" : "pbtn", label);
      b.onclick = answer(action);
      return b;
    };
    let buttons;
    if (ps.kind === "update") {
      words.append(...rich(t("Update password for {username} on {site} in Proton Pass?"), { username: el("b", null, ps.username), site: el("b", null, ps.site) }));
      buttons = [btn(t("Not now"), "dismiss"), btn(t("Update"), "update", true)];
    } else if (ps.kind === "blocked") {
      words.append(t("This login has data Ferrite can't copy (a note, attachments or passkeys). Update it in the Proton Pass app."));
      buttons = [btn(t("OK"), "dismiss", true)];
    } else {
      words.append(...rich(t("Save password for {site} to Proton Pass?"), { site: el("b", null, ps.site) }));
      if (ps.username) words.append(" ", el("span", "muted", "(" + ps.username + ")"));
      buttons = [btn(t("Never for this site"), "never"), btn(t("Not now"), "dismiss"), btn(t("Save"), "save", true)];
    }
    text.append(icon, words);
    row.append(text, ...buttons);
    box.append(row);
  }
}

function renderDownloads() {
  const d = state.downloads || {};
  const badge = $("dl-badge");
  badge.hidden = !d.active;
  badge.textContent = d.active ? (d.progress != null ? d.progress + "%" : d.active) : "";
}

window.ferrite = {
  onExtensions: renderExtensions,
  onState(s) {
    state = s;
    document.documentElement.dataset.theme = s.theme === "light" ? "light"
      : s.theme === "system" && !matchMedia("(prefers-color-scheme: dark)").matches ? "light" : "dark";
    document.documentElement.dataset.color = s.color_theme;
    $("private-badge").hidden = !s.private;
    $("ai-badge").hidden = !s.ai_window;
    if (s.ai_window) document.documentElement.dataset.ai = ""; else delete document.documentElement.dataset.ai;
    const aiTab = s.tabs.find(t => t.id === s.active && t.ai);
    $("aibar").hidden = !aiTab;
    $("aibar").dataset.tab = aiTab ? aiTab.id : "";
    $("wordmark").firstChild.nodeValue = s.edition === "mcp" ? "Ferrite-mcp" : "Ferrite";
    $("ai-text").textContent = aiTab && aiTab.ai === "own" ? t("AI is controlling this tab (opened by the AI in this isolated window)") : s.edition === "mcp" ? t("Ferrite-mcp: AI-controlled tab") : t("AI is controlling this tab");
    $("winctl").hidden = !s.frameless;
    if (s.frameless && !SIDE) document.documentElement.dataset.frameless = ""; else delete document.documentElement.dataset.frameless;
    if (s.vertical_tabs && !SIDE) document.documentElement.dataset.vtabs = ""; else delete document.documentElement.dataset.vtabs;
    $("win-max").title = s.maximized ? t("Restore") : t("Maximize");
    if (s.private) document.documentElement.dataset.private = ""; else delete document.documentElement.dataset.private;
    // A form of another workspace or a group that is gone has nothing to save.
    if (editing_ && editing_.id != null && editing_.kind === "group" && !(s.groups || []).some(g => g.id === editing_.id)) closeEditor();
    renderTabs(); renderWorkspace(); renderNav(); renderBookmarks(); renderConfirm(); renderPrompts(); renderDownloads();
    reportHeight();
  },
  pickSuggestion(p) {
    const item = !SIDE && p && suggestions[p.index];
    if (item) openSuggestion(item, p.new_tab);
  },
  hideSuggest() { if (!SIDE) hideSuggest(); },
  focusOmnibox() {
    if (SIDE) return;
    const a = $("address");
    a.focus(); a.select();
  },
  editWorkspace(id) { openEditor("workspace", id); },
  editGroup(id) { openEditor("group", id); },
  focusFind() {
    if (SIDE) return;
    $("findbar").hidden = false;
    const f = $("find-input"); f.focus(); f.select();
    reportHeight();
  },
  toast(msg) {
    if (SIDE) return;
    const t = $("toast"); t.textContent = msg; t.hidden = false;
    clearTimeout(t._h); t._h = setTimeout(() => t.hidden = true, 2200);
  },
};

// ---------------------------------------------------------------- toolbar
$("newtab").onclick = () => cmd("new_tab");
$("back").onclick = () => cmd("back");
$("forward").onclick = () => cmd("forward");
$("reload").onclick = e => cmd(state && state.nav && state.nav.loading ? "stop" : (e.shiftKey ? "hard_reload" : "reload"));
$("home").onclick = () => cmd("home");
$("star").onclick = () => api("toggle_bookmark").then(added => added != null && ferrite.toast(added ? t("Bookmark added") : t("Bookmark removed")));
$("shield").onclick = () => { const r = $("shield").getBoundingClientRect(); api("blocking_menu", { x: Math.round(r.right), y: Math.round(r.bottom) }); };
$("pass").onclick = () => { const r = $("pass").getBoundingClientRect(); api("password_menu", { x: Math.round(r.right), y: Math.round(r.bottom) }); };
// The buttons of Chrome extensions. Everything in them comes from extensions.
function renderExtensions(list) {
  const known = new Map([...$("exts").children].map(b => [b.dataset.id, b]));
  $("exts").replaceChildren(...list.map(e => {
    const b = known.get(e.id) || el("button", "tb ext");
    const at = () => { const r = b.getBoundingClientRect(); return { id: e.id, x: Math.round(r.right), y: Math.round(r.bottom) }; };
    b.dataset.id = e.id;
    b.title = e.title;
    b.setAttribute("aria-label", e.badge ? `${e.title} (${e.badge})` : e.title);
    b.classList.toggle("off", e.off);
    b.onclick = () => api("extension_click", at());
    b.oncontextmenu = ev => { ev.preventDefault(); api("extension_menu", at()); };
    const icon = e.icon ? el("img") : el("span", "letter", (e.name[0] || "•").toUpperCase());
    if (e.icon) { icon.alt = ""; icon.src = e.icon; icon.draggable = false; }
    const parts = [icon];
    if (e.badge) {
      const badge = el("span", "badge", e.badge), c = e.color || [90, 90, 90];
      badge.style.background = `rgb(${c.map(Number).join(" ")})`;
      badge.style.color = c[0] * .3 + c[1] * .59 + c[2] * .11 > 150 ? "#000" : "#fff";
      parts.push(badge);
    }
    b.replaceChildren(...parts);
    return b;
  }));
}
$("extensions").onclick = () => { const r = $("extensions").getBoundingClientRect(); api("extensions_menu", { x: Math.round(r.right), y: Math.round(r.bottom) }); };
$("agent").onclick = () => cmd("ask_agent");
$("downloads").onclick = () => cmd("downloads");
$("zoom").onclick = () => cmd("zoom_reset");
$("reader").onclick = () => cmd("reader_mode");
$("rb-close").onclick = () => cmd("reader_mode");
const readerPref = patch => api("reader_prefs", { patch });
const readerSize = step => {
  if (!state || !state.reader_prefs) return;
  const i = READER_SIZES.indexOf(state.reader_prefs.size);
  const size = READER_SIZES[Math.max(0, Math.min(READER_SIZES.length - 1, i + step))];
  if (size) readerPref({ size });
};
$("rb-smaller").onclick = () => readerSize(-1);
$("rb-larger").onclick = () => readerSize(1);
for (const group of document.querySelectorAll("#readerbar [data-pref]"))
  for (const b of group.children) b.onclick = () => readerPref({ [group.dataset.pref]: b.dataset.value });
// Esc in the toolbar leaves reader view too (in a field it has its own meaning).
document.addEventListener("keydown", e => {
  if (e.key === "Escape" && !e.defaultPrevented && !e.target.closest("input") && state && state.nav && state.nav.reader) cmd("reader_mode");
});
// Ctrl+wheel would zoom Ferrite's own toolbar, and Chromium would remember it.
document.addEventListener("wheel", e => { if (e.ctrlKey) e.preventDefault(); }, { passive: false });
$("menu").onclick = () => { const r = $("menu").getBoundingClientRect(); api("menu", { x: Math.round(r.right), y: Math.round(r.bottom) }); };
$("crash-reload").onclick = () => cmd("reload");
$("ai-stop").onclick = () => { const t = Number($("aibar").dataset.tab); if (t) api("ai_stop", { tab: t }); };
// Double-click on empty strip: maximize like a title bar (frameless) or new tab.
$("tabstrip").addEventListener("dblclick", e => {
  if (!["tabstrip", "tabs", "drag-space"].includes(e.target.id)) return;
  if (state && state.frameless) api("window", { action: "maximize" }); else cmd("new_tab");
});
$("win-min").onclick = () => api("window", { action: "minimize" });
$("win-max").onclick = () => api("window", { action: "maximize" });
$("win-close").onclick = () => api("window", { action: "close" });

// ---------------------------------------------------------------- omnibox
const address = $("address");
let blurTimer = 0;
address.addEventListener("focus", () => { clearTimeout(blurTimer); setTimeout(() => address.select(), 0); if (!SIDE) api("suggest_prepare").catch(() => {}); });
// A moment's grace: a click on the list must arrive before it is closed.
address.addEventListener("blur", () => { blurTimer = setTimeout(() => { editing = false; hideSuggest(); if (state) renderNav(); }, 150); });
address.addEventListener("input", e => {
  editing = true;
  const deleting = e.inputType && e.inputType.startsWith("delete");
  typed = address.value;
  fetchSuggest(deleting);
});
address.addEventListener("keydown", e => {
  if (e.key === "Enter") {
    e.preventDefault();
    const item = sel >= 0 ? suggestions[sel] : null;
    const input = item ? item.url : address.value.trim();
    if (!input) return;
    editing = false; hideSuggest(); address.blur();
    api("navigate", { input, new_tab: e.altKey });
    api("focus_content");
  } else if (e.key === "Escape") {
    e.preventDefault();
    if (suggestions.length) { hideSuggest(); address.value = typed; return; }
    editing = false; renderNav(); address.select();
    api("focus_content");
  } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    if (!suggestions.length) return;
    e.preventDefault();
    sel = (sel + (e.key === "ArrowDown" ? 1 : -1) + suggestions.length + 1) % (suggestions.length + 1) - (0);
    if (sel >= suggestions.length) sel = -1;
    paintSuggest();
    address.value = sel >= 0 ? suggestions[sel].url : typed;
  }
});

function fetchSuggest(deleting) {
  const text = typed;
  const seq = ++suggestSeq;
  if (!text.trim()) { hideSuggest(); return; }
  api("suggest", { text }).then(r => {
    if (seq !== suggestSeq || !editing) return;
    suggestions = r.items || [];
    sel = -1;
    paintSuggest();
    // Inline completion: only while typing forward with the caret at the end.
    if (r.inline && !deleting && address.value === text && address.selectionStart === text.length) {
      address.value = text + r.inline;
      address.setSelectionRange(text.length, address.value.length);
    }
  }).catch(() => {});
}
// The list is drawn by suggest.html in a view over the page, under the field.
let suggestShown = false;
function paintSuggest() {
  if (!suggestions.length) { closeList(); return; }
  const r = $("omnibox").getBoundingClientRect();
  suggestShown = true;
  api("suggest_show", {
    items: suggestions.map(s => ({ kind: s.kind, title: s.title, url: s.url })), sel, typed,
    x: Math.round(r.left), y: Math.round(r.bottom) + 3, width: Math.round(r.width),
  }).catch(() => {});
}
function closeList() {
  if (!suggestShown) return;
  suggestShown = false;
  api("suggest_hide").catch(() => {});
}
function openSuggestion(item, newTab) {
  editing = false; hideSuggest(); address.blur();
  api("navigate", { input: item.url, new_tab: newTab });
  api("focus_content");
}
function hideSuggest() { suggestions = []; sel = -1; suggestSeq++; closeList(); }

// ---------------------------------------------------------------- find bar
const findInput = $("find-input");
let findTimer = 0;
findInput.addEventListener("input", () => {
  clearTimeout(findTimer);
  findTimer = setTimeout(() => api("find", { text: findInput.value, next: false }), 120);
});
findInput.addEventListener("keydown", e => {
  if (e.key === "Enter") { e.preventDefault(); api("find", { text: findInput.value, next: true, backward: e.shiftKey }); }
  else if (e.key === "Escape") { e.preventDefault(); api("find_close"); }
});
$("find-next").onclick = () => api("find", { text: findInput.value, next: true });
$("find-prev").onclick = () => api("find", { text: findInput.value, next: true, backward: true });
$("find-close").onclick = () => api("find_close");

document.addEventListener("contextmenu", e => { if (!e.target.closest("input")) e.preventDefault(); });

api("ready").then(s => ferrite.onState(s)).catch(e => console.error("ready failed", e));
