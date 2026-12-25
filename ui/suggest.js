// Draws the list that the UI strip sends; the strip keeps the keyboard and the
// selection. Titles and addresses come from history: text only.
"use strict";
const $ = id => document.getElementById(id);
async function api(cmd, args) {
  const res = await fetch("/api/" + cmd + "?a=" + encodeURIComponent(JSON.stringify(args || {})), { method: "POST" });
  const data = await res.json().catch(() => null);
  if (!res.ok) throw new Error(data && data.error || res.statusText);
  return data;
}
function el(tag, cls, text) { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; }
function highlight(node, text, q) {
  const i = q ? text.toLowerCase().indexOf(q.toLowerCase()) : -1;
  if (i < 0) { node.textContent = text; return node; }
  node.append(text.slice(0, i), el("mark", null, text.slice(i, i + q.length)), text.slice(i + q.length));
  return node;
}
const KIND = {
  search: '<svg viewBox="0 0 16 16"><circle cx="7" cy="7" r="4.5" fill="none" stroke="currentColor"/><path d="m10.5 10.5 3 3"/></svg>',
  bookmark: '<svg viewBox="0 0 16 16"><path d="m8 2 1.8 3.8 4.2.5-3.1 2.9.8 4.1L8 11.3l-3.7 2 .8-4.1L2 6.3l4.2-.5z"/></svg>',
  history: '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="none" stroke="currentColor"/><path d="M8 4.5V8l2.5 1.5"/></svg>',
};

window.ferrite = {
  show(s) {
    const root = document.documentElement;
    root.dataset.theme = s.theme === "light" ? "light"
      : s.theme === "system" && !matchMedia("(prefers-color-scheme: dark)").matches ? "light" : "dark";
    root.dataset.color = s.color_theme;
    if (s.private) root.dataset.private = ""; else delete root.dataset.private;
    if (s.ai_window) root.dataset.ai = ""; else delete root.dataset.ai;
    const list = s.list || { items: [] };
    $("list").replaceChildren(...list.items.map((item, i) => {
      const row = el("div", "sg" + (i === list.sel ? " sel" : ""));
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", String(i === list.sel));
      const k = el("span", "k");
      k.innerHTML = KIND[item.kind] || KIND.history;
      row.append(k, highlight(el("span", "t"), item.title || item.url, list.typed));
      if (item.kind !== "search") row.append(el("span", "u", item.url));
      row.addEventListener("mousedown", e => {
        e.preventDefault();
        if (e.button <= 1) api("suggest_pick", { index: i, new_tab: e.button === 1 });
      });
      return row;
    }));
    const sel = $("list").querySelector(".sel");
    if (sel) sel.scrollIntoView({ block: "nearest" });
  },
};
document.addEventListener("contextmenu", e => e.preventDefault());
// Ctrl+wheel would zoom Ferrite's own list.
document.addEventListener("wheel", e => { if (e.ctrlKey) e.preventDefault(); }, { passive: false });
api("suggest_ready").then(s => ferrite.show(s)).catch(e => console.error("ready failed", e));
