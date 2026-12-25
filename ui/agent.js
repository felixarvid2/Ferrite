// The agent side panel: renders updates pushed from Rust (ferrite.onAgent) and
// sends user actions through the ferrite:// API. The agent's text is untrusted:
// it only ever reaches the DOM through textContent.
"use strict";
const $ = id => document.getElementById(id);
async function api(cmd, args) {
  const res = await fetch("/api/" + cmd + "?a=" + encodeURIComponent(JSON.stringify(args || {})), { method: "POST" });
  const data = await res.json().catch(() => null);
  if (!res.ok) throw new Error(data && data.error || res.statusText);
  return data;
}
function el(tag, cls, text) { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; }

const TOOL_ICON = '<svg class="ag-i" viewBox="0 0 16 16" aria-hidden="true"><path d="M10 2.5a3.5 3.5 0 0 0-3.3 4.6L2.800 11a1.500 1.500 0 0 0 2.1 2.1l3.900-3.9a3.500 3.500 0 0 0 4.500-4.400L11.200 7 9 4.800l2.200-2.100A3.500 3.500 0 0 0 10 2.500z"/></svg>';

// Characters that reorder or hide text, made visible where the user must judge it.
const visible = s => String(s).replace(/[\u200b-\u200f\u202a-\u202e\u2060-\u2069\ufeff]/g, c => "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"));

// ---------------------------------------------------------------- Markdown
// A small, linear-time subset. parseBlocks() splits the text into blocks, each
// with a key (its source) and a function that builds its node, so a streaming
// answer only rebuilds the blocks that changed.
const FENCE = /^([ \t]*)(`{3,}|~{3,})(.*)$/;
const HEADING = /^ {0,3}(#{1,6})(?=[ \t]|$)/;
const QUOTE = /^ {0,3}> ?/;
const ITEM = /^( *)([-*+]|\d{1,9}[.)])(?: +|$)(.*)$/;
const MAX_COLUMNS = 30;

function isRule(line) {
  const s = line.replace(/[ \t]+/g, "");
  return /^(?:-{3,}|\*{3,}|_{3,})$/.test(s);
}
function fenceOpen(line) {
  const m = FENCE.exec(line);
  return m && !(m[2][0] === "`" && m[3].includes("`")) ? m : null;
}
function fenceCloses(line, mark) {
  const s = line.trim();
  if (s.length < mark.length) return false;
  for (const c of s) if (c !== mark[0]) return false;
  return true;
}
function cells(line) {
  const out = []; let cur = "", code = false;
  const s = line.trim();
  for (let i = s[0] === "|" ? 1 : 0; i < s.length; i++) {
    const c = s[i];
    if (c === "\\" && s[i + 1] === "|") { cur += "|"; i++; continue; }
    if (c === "`") code = !code;
    if (c === "|" && !code) { out.push(cur.trim()); cur = ""; } else cur += c;
  }
  if (cur.trim()) out.push(cur.trim());
  return out;
}
function tableAt(lines, i) {
  if (!lines[i].includes("|") || i + 1 >= lines.length || !lines[i + 1].includes("-")) return null;
  const head = cells(lines[i]), sep = cells(lines[i + 1]);
  if (!head.length || head.length > MAX_COLUMNS || sep.length !== head.length || !sep.every(c => /^:?-+:?$/.test(c))) return null;
  return head;
}
function interrupts(lines, i) {
  const l = lines[i], m = ITEM.exec(l);
  return fenceOpen(l) || HEADING.test(l) || QUOTE.test(l) || isRule(l) || tableAt(lines, i) ||
    (m && m[3] && (!/\d/.test(m[2]) || parseInt(m[2], 10) === 1));
}

function parseBlocks(lines, depth) {
  const blocks = [];
  let i = 0;
  const push = (from, make) => blocks.push({ key: lines.slice(from, i).join("\n"), make });
  while (i < lines.length) {
    const line = lines[i], from = i;
    let m;
    if (!line.trim()) { i++; continue; }
    if ((m = fenceOpen(line))) {
      const indent = m[1].length, mark = m[2], lang = m[3].trim().split(/\s/)[0].slice(0, 30), body = [];
      for (i++; i < lines.length && !fenceCloses(lines[i], mark); i++) {
        let k = 0; while (k < indent && lines[i][k] === " ") k++;
        body.push(lines[i].slice(k));
      }
      if (i < lines.length) i++;
      push(from, () => codeBlock(body.join("\n"), lang));
    } else if ((m = HEADING.exec(line))) {
      i++;
      let text = line.slice(m[0].length).trim(), end = text.length;
      while (end && text[end - 1] === "#") end--;
      if (end < text.length && (!end || text[end - 1] === " ")) text = text.slice(0, end).trim();
      const tag = "h" + Math.min(2 + m[1].length, 5);
      push(from, () => inline(el(tag), text));
    } else if (isRule(line)) {
      i++; push(from, () => el("hr"));
    } else if (QUOTE.test(line) && depth < 4) {
      const inner = [];
      for (; i < lines.length && QUOTE.test(lines[i]); i++) inner.push(lines[i].replace(QUOTE, ""));
      push(from, () => {
        const q = el("blockquote");
        for (const b of parseBlocks(inner, depth + 1)) q.append(b.make());
        return q;
      });
    } else if (tableAt(lines, i)) {
      const head = tableAt(lines, i), rows = [];
      for (i += 2; i < lines.length && lines[i].trim() && lines[i].includes("|"); i++) rows.push(cells(lines[i]));
      push(from, () => table(head, rows));
    } else if (ITEM.test(line) && !isRule(line)) {
      const base = ITEM.exec(line)[1].length, ordered = /\d/.test(ITEM.exec(line)[2]), items = [];
      let last = null;
      while (i < lines.length) {
        const l = lines[i], it = ITEM.exec(l);
        if (it && !isRule(l)) {
          const item = { ordered: /\d/.test(it[2]), n: parseInt(it[2], 10), text: [it[3]], sub: [] };
          if (it[1].length >= base + 2 && items.length) items[items.length - 1].sub.push(item);
          else if (item.ordered === ordered) items.push(item);
          else break;
          last = item; i++;
        } else if (!l.trim()) {
          // A blank line ends the list unless more of it follows.
          let j = i + 1; while (j < lines.length && !lines[j].trim()) j++;
          const next = j < lines.length ? ITEM.exec(lines[j]) : null;
          const more = next ? next[1].length >= base + 2 || /\d/.test(next[2]) === ordered
            : j < lines.length && lines[j].startsWith("  ") && !fenceOpen(lines[j]);
          i = j;
          if (!more) break;
          if (!next) last.text.push("");
        } else if (!fenceOpen(l) && (l.startsWith("  ") || (lines[i - 1].trim() && !interrupts(lines, i)))) {
          last.text.push(l.trim()); i++;
        } else break;
      }
      push(from, () => list(items));
    } else {
      const text = [line.trim()];
      for (i++; i < lines.length && lines[i].trim() && !interrupts(lines, i); i++) text.push(lines[i].trim());
      push(from, () => inline(el("p"), text.join("\n")));
    }
  }
  return blocks;
}

function list(items) {
  const node = el(items[0].ordered ? "ol" : "ul");
  if (items[0].ordered && items[0].n !== 1) node.start = items[0].n;
  for (const it of items) {
    const li = inline(el("li"), it.text.join("\n"));
    if (it.sub.length) li.append(list(it.sub));
    node.append(li);
  }
  return node;
}
function table(head, rows) {
  const wrap = el("div", "table"), t = el("table"), body = el("tbody"), thead = el("thead");
  const row = (tag, values) => {
    const tr = el("tr");
    for (let c = 0; c < head.length; c++) tr.append(inline(el(tag), values[c] || ""));
    return tr;
  };
  thead.append(row("th", head));
  for (const r of rows) body.append(row("td", r));
  t.append(thead, body); wrap.append(t);
  return wrap;
}
function codeBlock(code, lang) {
  const box = el("div", "code"), head = el("div", "code-head"), pre = el("pre"), copy = el("button", "quiet copy", "Copy");
  copy.type = "button";
  copy.onclick = () => api("agent_copy", { text: code }).then(() => {
    copy.textContent = "Copied";
    setTimeout(() => { copy.textContent = "Copy"; }, 1500);
  }).catch(showError);
  head.append(el("span", "", lang), copy);
  pre.append(el("code", "", code));
  box.append(head, pre);
  return box;
}

// ------------------------------------------------------------ inline text
function webUrl(dest) {
  if (dest.length > 4096 || !/^https?:\/\//i.test(dest)) return null;
  try { const u = new URL(dest); return u.protocol === "http:" || u.protocol === "https:" ? u : null; } catch (_) { return null; }
}
// Whether the link's own text already tells the user which host it leads to.
function namesHost(text, host) {
  const bare = h => h.replace(/^www\./, "");
  const want = bare(host.toLowerCase()), t = bare(text.trim().toLowerCase().replace(/^https?:\/\//, ""));
  if (t.startsWith(want) && (t.length === want.length || "/?#".includes(t[want.length]))) return true;
  const domains = text.toLowerCase().split(/[^a-z0-9.-]+/).map(w => {
    let a = 0, b = w.length;
    while (a < b && w[a] === ".") a++;
    while (b > a && w[b - 1] === ".") b--;
    return bare(w.slice(a, b));
  }).filter(w => w.includes("."));
  return domains.length > 0 && domains.every(d => d === want);
}
function link(u, label) {
  const a = el("a");
  a.href = u.href; a.title = u.href; a.draggable = false;
  a.append(label);
  const open = e => { e.preventDefault(); api("agent_open", { url: u.href }).catch(showError); };
  a.addEventListener("click", open);
  a.addEventListener("auxclick", e => { if (e.button === 1) open(e); });
  const out = document.createDocumentFragment();
  out.append(a);
  if (!namesHost(a.textContent, u.host)) out.append(el("span", "link-host", " (" + u.host + ")"));
  return out;
}

// One pass over the text makes tokens (strings, nodes and delimiter marks);
// every lookup for a closing mark is precomputed or a stack, so it stays linear.
function inline(parent, text, inLink) {
  const n = text.length;
  const ticks = new Map();            // run length -> { at: [start, ...], next }
  const brackets = new Map(), parens = new Map();
  const bs = [], ps = [];
  for (let i = 0; i < n; i++) {
    const c = text[i];
    if (c === "`") {
      let j = i; while (text[j] === "`") j++;
      if (!ticks.has(j - i)) ticks.set(j - i, { at: [], next: 0 });
      ticks.get(j - i).at.push(i); i = j - 1;
    } else if (c === "[") bs.push(i);
    else if (c === "]") { if (bs.length) brackets.set(bs.pop(), i); }
    else if (c === "(") ps.push(i);
    else if (c === ")") { if (ps.length) parens.set(ps.pop(), i); }
    else if (c === " " || c === "\n") ps.length = 0;
  }

  const tokens = [];
  let plain = "";
  const flush = () => { if (plain) { tokens.push(plain); plain = ""; } };
  const openers = [];                 // emphasis still open: { mark, token }
  const open = { "*": 0, "**": 0, "_": 0, "__": 0 };
  const emphasis = (mark, canOpen, canClose) => {
    flush();
    if (canClose && open[mark]) {
      for (;;) {
        const o = openers.pop();
        open[o.mark]--;
        if (o.mark !== mark) continue;    // unmatched inside: stays as text
        tokens[o.token] = { open: mark.length === 2 ? "strong" : "em" };
        tokens.push({ close: true });
        return;
      }
    }
    if (canOpen && openers.length < 16) { openers.push({ mark, token: tokens.length }); open[mark]++; }
    tokens.push(mark);
  };

  for (let i = 0; i < n;) {
    const c = text[i];
    if (c === "\\" && i + 1 < n && "\\`*_[]()#+-.!|<>~{}".includes(text[i + 1])) { plain += text[i + 1]; i += 2; continue; }
    if (c === "\n") { flush(); tokens.push(el("br")); i++; continue; }
    if (c === "`") {
      let j = i; while (text[j] === "`") j++;
      const run = ticks.get(j - i);
      if (run) {
        while (run.next < run.at.length && run.at[run.next] < j) run.next++;
        const end = run.at[run.next];
        if (end !== undefined) {
          let code = text.slice(j, end).replace(/\n/g, " ");
          if (code.length > 2 && code.startsWith(" ") && code.endsWith(" ")) code = code.slice(1, -1);
          flush(); tokens.push(el("code", "", code)); i = end + (j - i); continue;
        }
      }
      plain += text.slice(i, j); i = j; continue;
    }
    if (c === "[" || (c === "!" && text[i + 1] === "[")) {
      const image = c === "!", start = image ? i + 1 : i, close = brackets.get(start);
      const end = close !== undefined && text[close + 1] === "(" ? parens.get(close + 1) : undefined;
      if (end !== undefined) {
        const label = text.slice(start + 1, close), u = webUrl(text.slice(close + 2, end));
        // Images are never loaded: only the alt text is shown.
        if (image) { plain += label; i = end + 1; continue; }
        if (u && !inLink) {
          const holder = inline(el("span"), label.trim() ? label : u.href, true);
          const content = document.createDocumentFragment();
          content.append(...holder.childNodes);
          flush(); tokens.push(link(u, content)); i = end + 1; continue;
        }
        if (!inLink) { plain += text.slice(i, end + 1); i = end + 1; continue; }
      }
      plain += c; i++; continue;
    }
    if ((c === "h" || c === "H") && !inLink && !/[A-Za-z0-9]/.test(text[i - 1] || "") && /^https?:\/\//i.test(text.substr(i, 8))) {
      let j = i; while (j < n && !" \n\t<>\"`|".includes(text[j])) j++;
      let opens = 0, shuts = 0;
      for (let k = i; k < j; k++) { if (text[k] === "(") opens++; else if (text[k] === ")") shuts++; }
      let e = j;
      while (e > i) {
        const last = text[e - 1];
        if (last === ")" && shuts > opens) shuts--;
        else if (!".,;:!?'*_~]}".includes(last)) break;
        e--;
      }
      const raw = text.slice(i, e), u = webUrl(raw);
      if (u) { flush(); tokens.push(link(u, document.createTextNode(raw))); } else plain += raw;
      i = e; continue;
    }
    if (c === "*" || c === "_") {
      let j = i; while (text[j] === c) j++;
      const len = j - i, before = text[i - 1] || " ", after = text[j] || " ";
      let canOpen = !/\s/.test(after), canClose = !/\s/.test(before);
      if (c === "_") {
        canOpen = canOpen && !/[\p{L}\p{N}]/u.test(before);
        canClose = canClose && !/[\p{L}\p{N}]/u.test(after);
      }
      if (len > 3 || (!canOpen && !canClose)) plain += text.slice(i, j);
      else if (len < 3) emphasis(c.repeat(len), canOpen, canClose);
      else {
        // *** : the pair closes in the reverse order of opening.
        const closing = canClose && open[c] && open[c + c];
        emphasis(closing ? c : c + c, canOpen, canClose);
        emphasis(closing ? c + c : c, canOpen, canClose);
      }
      i = j; continue;
    }
    plain += c; i++;
  }
  flush();

  const stack = [parent];
  for (const t of tokens) {
    const top = stack[stack.length - 1];
    if (typeof t === "string") top.append(t);
    else if (t.nodeType) top.append(t);
    else if (t.open) { const e = el(t.open); top.append(e); stack.push(e); }
    else stack.pop();
  }
  return parent;
}

const lines = text => String(text).replace(/\r\n?/g, "\n").split("\n");
// Brings `container` up to date with `text`, keeping unchanged blocks.
function renderInto(container, text) {
  const blocks = parseBlocks(lines(text), 0);
  blocks.forEach((b, k) => {
    const old = container.children[k];
    if (old && old.mdKey === b.key) return;
    const node = b.make();
    node.mdKey = b.key;
    if (old) old.replaceWith(node); else container.append(node);
  });
  while (container.children.length > blocks.length) container.lastChild.remove();
}
function render(text) {
  const holder = el("div");
  renderInto(holder, text);
  const out = document.createDocumentFragment();
  out.append(...holder.childNodes);
  return out;
}
window.ferriteMarkdown = render;

// ---------------------------------------------------------------- state
const state = { entries: [], status: "off", permission: null, provider: null, page: null, control: null, theme: "dark", color: "default" };
let loaded = false;          // the first update has arrived
let share = true;            // the user's wish to send the page with questions
let asking = false;          // an agent_ask is on its way
let dirtyFrom = Infinity;
let frame = 0;
let stick = true;            // follow the end of the conversation
let shownPermission = null;  // key of the card on screen
let shownAt = 0;
const ALLOW_DELAY = 500;

const scroller = $("scroll"), input = $("input");
const busy = () => state.status === "working" || state.status === "connecting";
const canShare = () => !!(state.page && state.page.ok);

function onAgent(u) {
  if (!u) return;
  loaded = true;
  if (u.entries) {
    const from = Math.max(0, Math.min(u.from || 0, state.entries.length));
    state.entries.length = from;
    for (const e of u.entries) state.entries.push(e);
    dirtyFrom = Math.min(dirtyFrom, from);
  }
  for (const k of ["status", "permission", "provider", "page", "control", "approval"]) if (u[k] !== undefined) state[k] = u[k];
  if (u.theme !== undefined) { state.theme = u.theme; applyTheme(); }
  if (u.color_theme !== undefined) document.documentElement.dataset.color = u.color_theme;
  schedule();
}
function schedule() { if (!frame) frame = requestAnimationFrame(flush); }

const dark = matchMedia("(prefers-color-scheme: dark)");
function applyTheme() {
  document.documentElement.dataset.theme = state.theme === "light" || (state.theme === "system" && !dark.matches) ? "light" : "dark";
}
dark.addEventListener("change", applyTheme);

// ---------------------------------------------------------------- render
function makeEntry(entry, index) {
  const node = el("div", "entry " + entry.kind);
  if (entry.kind === "you") {
    node.append(el("div", "bubble", entry.text));
    if (entry.page != null) node.append(el("div", "with-page", t("with the page “{page}”", { page: entry.page })));
    const toggle = el("button", "quiet", t("Show what was sent"));
    toggle.type = "button";
    toggle.setAttribute("aria-expanded", "false");
    let pre = null, waiting = false;
    toggle.onclick = async () => {
      if (waiting) return;
      if (!pre) {
        waiting = true;
        try {
          const r = await api("agent_sent", { entry: index });
          pre = el("pre", "sent", r.text); pre.tabIndex = 0; pre.hidden = true;
          node.append(pre);
        } catch (e) { showError(e); return; } finally { waiting = false; }
      }
      pre.hidden = !pre.hidden;
      toggle.textContent = pre.hidden ? t("Show what was sent") : t("Hide what was sent");
      toggle.setAttribute("aria-expanded", String(!pre.hidden));
    };
    node.append(toggle);
  } else if (entry.kind === "agent") {
    node.classList.add("md");
    renderInto(node, entry.text);
  } else if (entry.kind === "tool") {
    node.innerHTML = TOOL_ICON;
    const text = el("span", "", entry.title);
    if (entry.failed) text.append(" · ", el("span", "failed", t("failed")));
    node.append(text);
  } else {
    node.textContent = entry.text;
  }
  node.entryKind = entry.kind;
  node.entryKey = JSON.stringify(entry);
  return node;
}

function renderEntries() {
  const log = $("log");
  for (let i = dirtyFrom; i < state.entries.length; i++) {
    const entry = state.entries[i], old = log.children[i];
    if (!old) { log.append(makeEntry(entry, i)); continue; }
    const key = JSON.stringify(entry);
    if (old.entryKey === key) continue;
    if (entry.kind === "agent" && old.entryKind === "agent") { renderInto(old, entry.text); old.entryKey = key; }
    else old.replaceWith(makeEntry(entry, i));
  }
  while (log.children.length > state.entries.length) log.lastChild.remove();
  dirtyFrom = Infinity;
}

function renderPermission() {
  const p = state.permission, card = $("permission");
  const key = p ? p.id : null;
  if (key === shownPermission) return;
  shownPermission = key;
  const hadFocus = card.contains(document.activeElement);
  card.hidden = !p;
  if (!p) { if (hadFocus) input.focus(); return; }
  // What the browser asks for itself can be allowed for the conversation.
  const more = p.remember != null, browser = !!p.browser;
  $("perm-head").textContent = browser ? t("The agent wants to use the browser") : t("The agent wants to use a tool");
  $("perm-title").textContent = visible(p.title);
  const args = visible(typeof p.arguments === "string" ? p.arguments : JSON.stringify(p.arguments, null, 2));
  $("perm-args").textContent = args;
  $("perm-args").hidden = !args;
  $("perm-remember").hidden = $("always").hidden = !more;
  $("perm-remember").textContent = more ? t("For this conversation: {what}.", { what: visible(p.remember) }) : "";
  $("perm-args").scrollTop = 0;
  shownAt = performance.now();
  const allow = [$("allow"), $("always")];
  for (const b of allow) b.setAttribute("aria-disabled", "true");
  setTimeout(() => { if (performance.now() - shownAt >= ALLOW_DELAY) for (const b of allow) b.removeAttribute("aria-disabled"); }, ALLOW_DELAY + 10);
  $("deny").focus();
}

function renderShare() {
  const button = $("share"), p = state.page, ok = canShare(), on = ok && share;
  button.disabled = !ok;
  button.setAttribute("aria-checked", String(on));
  $("share-page").textContent = p ? [p.title, p.host].filter(Boolean).join(" · ") : t("No page");
  button.title = p ? [p.title, p.host].filter(Boolean).join("\n") : "";
  $("share-state").textContent = p && !ok && p.why ? p.why : on ? t("This page is sent with your question") : t("The page is not sent");
}

function renderControl() {
  const c = state.control || {}, button = $("control"), on = !!c.on;
  button.disabled = !loaded || (!on && !!c.why);
  button.setAttribute("aria-checked", String(on));
  const free = !!state.approval && state.approval !== "ask", allowed = on && !free && c.allowed || [];
  $("unasked").hidden = state.approval !== "allow_all";
  $("control-state").textContent = on ? (free ? t("In its own window, without your logins. It does not ask first.")
      : allowed.length ? t("In its own window, without your logins. It asks, except about what you have allowed.")
      : t("In its own window, without your logins. It asks before it opens, clicks or types."))
    : c.why || t("Off: it cannot open, click or type anything");
  $("allowed").hidden = !allowed.length;
  $("allowed-text").textContent = t("Allowed: {what}", { what: visible(allowed.join("; ")) });
  $("hand").hidden = !on || c.handed == null;
  $("hand-text").textContent = c.handed ? t("It may also use this tab, as you") : t("It cannot use this tab");
  $("hand-over").textContent = c.handed ? t("Take back") : t("Hand over this tab");
}

function renderControls() {
  const send = $("send"), stop = busy();
  send.textContent = stop ? t("Stop") : t("Send");
  send.disabled = !stop && (asking || !input.value.trim());
  for (const b of $("ready").children) b.disabled = !canShare() || busy() || asking;
}

function flush() {
  frame = 0;
  renderEntries();
  const last = state.entries[state.entries.length - 1];
  const thinking = state.status === "working" && !state.permission && !(last && last.kind === "agent" && last.text);
  const connecting = state.status === "connecting";
  $("pending").hidden = !thinking && !connecting;
  const label = connecting ? t("Connecting to the agent…") : t("Thinking…");
  if ($("pending-text").textContent !== label) $("pending-text").textContent = label;
  $("empty").hidden = !loaded || state.entries.length > 0 || busy();
  renderShare();
  renderControl();
  renderControls();
  renderPermission();
  $("foot").textContent = !loaded ? "" : state.provider ? t("Sent to {provider}. Nothing is sent until you ask.", { provider: state.provider }) : t("Answered on this computer.");
  follow();
}

// ---------------------------------------------------------------- scrolling
function follow() { if (stick) scroller.scrollTop = scroller.scrollHeight; }
scroller.addEventListener("scroll", () => { stick = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 8; });
// The composer and the permission card change the room left for the conversation.
new ResizeObserver(() => { follow(); }).observe(scroller);

// ---------------------------------------------------------------- actions
let errorTimer = 0;
function showError(e) {
  const box = $("error");
  box.textContent = e && e.message || String(e);
  box.hidden = false;
  clearTimeout(errorTimer);
  errorTimer = setTimeout(() => { box.hidden = true; }, 5000);
}
const send = (cmd, args) => api(cmd, args).catch(showError);

async function ask(text, page, readyMade) {
  if (asking || busy() || !text.trim()) return false;
  asking = true; stick = true; $("error").hidden = true;
  renderControls();
  try {
    await api("agent_ask", { text, page, ready_made: readyMade });
    return true;
  } catch (e) {
    showError(e);
    return false;
  } finally {
    asking = false;
    renderControls();
  }
}
async function submit() {
  const text = input.value;
  if (await ask(text, canShare() && share, false) && input.value === text) { input.value = ""; grow(); renderControls(); }
}
function grow() {
  // 1 to 8 rows of 20px, plus padding and border.
  input.style.height = "auto";
  const h = input.scrollHeight + 2;
  input.style.height = Math.min(h, 176) + "px";
  input.style.overflowY = h > 176 ? "auto" : "hidden";
}
input.addEventListener("input", () => { grow(); renderControls(); });
input.addEventListener("keydown", e => {
  if (e.key !== "Enter" || e.shiftKey || e.isComposing || e.keyCode === 229) return;
  e.preventDefault();
  if (!e.repeat) submit();
});
addEventListener("resize", grow);
$("send").onclick = () => { if (busy()) send("agent_stop"); else submit(); };
for (const b of $("ready").children) b.onclick = () => ask(b.dataset.prompt, true, true);
$("share").onclick = () => { share = !share; renderShare(); };
$("control").onclick = () => send("agent_control", { on: !(state.control && state.control.on) });
$("ask-again").onclick = () => send("agent_ask_again");
$("hand-over").onclick = () => { const c = state.control; if (c) send("agent_hand_over", { tab: c.tab, on: !c.handed }); };
$("new").onclick = () => { stick = true; send("agent_new"); input.focus(); };
$("close").onclick = () => send("agent_close");

async function answer(allow, remember) {
  const p = state.permission;
  if (!p) return;
  state.permission = null;
  renderPermission();
  schedule();
  try { await api("agent_answer", { id: p.id, allow, remember: !!remember }); } catch (e) {
    showError(e);
    if (!state.permission) { state.permission = p; schedule(); }
  }
}
$("deny").onclick = () => answer(false);
// A click or Enter already on its way when the card appears must not allow.
$("allow").onclick = () => { if (performance.now() - shownAt >= ALLOW_DELAY) answer(true); };
$("always").onclick = () => { if (performance.now() - shownAt >= ALLOW_DELAY) answer(true, true); };

document.addEventListener("contextmenu", e => {
  if (e.target.closest("input, textarea")) return;
  const s = getSelection();
  if (!s.isCollapsed && s.containsNode(e.target, true)) return;
  e.preventDefault();
});

window.ferrite = {
  onAgent,
  focusInput() { input.focus(); },
};
// Right after the load the API may not know the page yet and refuse it.
(async () => {
  for (let i = 1; ; i++) {
    try { onAgent(await api("agent_ready")); return; } catch (e) {
      if (i === 20) { console.error("agent_ready failed", e); showError(e); return; }
    }
    await new Promise(r => setTimeout(r, 50 * i));
  }
})();
