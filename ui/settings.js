"use strict";
let settings;
async function load() {
  const r = await api("settings_get");
  settings = r.settings;
  const sel = document.getElementById("engines");
  sel.replaceChildren(...r.engines.map(e => el("option", { value: e.id, text: e.name })), el("option", { value: "custom", text: t("Custom…") }));
  document.getElementById("language").replaceChildren(el("option", { value: "system", text: t("System default") }), ...r.languages.map(l => el("option", { value: l.id, text: l.name })));
  showValues();
  document.getElementById("sync-section").hidden = r.edition === "mcp";
  if (r.edition !== "mcp") startSync();
  document.getElementById("agent-section").hidden = !r.agent;
  renderColors(r);
  renderExceptions();
  renderNeverSave();
  renderLanguages(r.spell_languages);
  loadZoom();
  loadPerms();
  loadPass();
  loadMcp();
  loadImport();
  const a = await api("about");
  document.getElementById("about").textContent = `Ferrite ${a.ferrite} · Chromium ${a.chromium} · CEF ${a.cef}` + (a.sandbox ? "" : " · " + t("sandbox disabled"));
}
function showValues() {
  for (const input of document.querySelectorAll("[data-key]")) {
    const v = settings[input.dataset.key];
    if (input.type === "checkbox") input.checked = !!v; else input.value = String(v);
  }
}
function renderColors(r) {
  document.getElementById("color-row").hidden = r.edition === "mcp";
  const box = document.getElementById("colors");
  box.replaceChildren(...r.color_themes.map(c => el("button", { type: "button", class: "swatch", role: "radio", "data-color": c.id, title: c.name, "aria-label": c.name, "aria-checked": String(c.id === settings.color_theme), onclick: async () => {
    try { settings = await api("settings_set", { patch: { color_theme: c.id } }); }
    catch (e) { alert(e.message); return; }
    for (const b of box.children) b.setAttribute("aria-checked", String(b.dataset.color === c.id));
    applyColor(c.id);
    try { localStorage.setItem("ferrite-color", c.id); } catch (_) {}
  } })));
}
function renderLanguages(languages) {
  const box = document.getElementById("spell-languages");
  box.replaceChildren(...languages.map(l => {
    const check = el("input", { type: "checkbox", value: l.code });
    check.checked = settings.spellcheck_languages.includes(l.code);
    check.disabled = !settings.spellcheck;
    check.onchange = async () => {
      const chosen = settings.spellcheck_languages.filter(c => c !== l.code);
      if (check.checked) chosen.push(l.code);
      settings = await api("settings_set", { patch: { spellcheck_languages: chosen } });
    };
    return el("label", {}, check, l.name);
  }));
}
async function loadZoom() {
  const sites = await api("zoom_sites");
  const box = document.getElementById("zoom-sites");
  box.replaceChildren(...(sites.length ? [el("div", { class: "row" }, el("div", { class: "grow" }, el("div", { text: t("Sites with their own zoom") }), el("div", { class: "desc", text: t("Cleared together with history.") })))] : []),
    ...sites.map(s => el("div", { class: "row hoverable" },
      el("div", { class: "grow" }, el("div", { class: "title", text: s.host })),
      el("span", { class: "muted", text: s.percent + "%" }),
      el("button", { class: "icon-btn danger", title: t("Use the default zoom"), "aria-label": t("Remove {name}", { name: s.host }), onclick: async () => {
        await api("zoom_site_remove", { host: s.host });
        loadZoom();
      } }, icon("close")))));
}
function renderExceptions() {
  const box = document.getElementById("adblock-sites");
  const sites = settings.adblock_exceptions || [];
  box.replaceChildren(...(sites.length ? [el("div", { class: "row" }, el("div", { class: "grow" }, el("div", { text: t("Sites where blocking is off") }), el("div", { class: "desc", text: t("Ads and trackers are allowed on these sites and their subdomains.") })))] : []),
    ...sites.map(site => el("div", { class: "row hoverable" },
      el("div", { class: "grow" }, el("div", { class: "title", text: site })),
      el("button", { class: "icon-btn danger", title: t("Turn blocking back on"), "aria-label": t("Remove {name}", { name: site }), onclick: async () => {
        settings = await api("settings_set", { patch: { adblock_exceptions: sites.filter(x => x !== site) } });
        renderExceptions();
      } }, icon("close")))));
}
function renderNeverSave() {
  const box = document.getElementById("pass-never");
  const sites = settings.proton_pass_never_save || [];
  box.replaceChildren(...(sites.length ? [el("div", { class: "row" }, el("div", { class: "grow" }, el("div", { text: t("Never offer to save passwords for") }), el("div", { class: "desc", text: t("These sites and their subdomains.") })))] : []),
    ...sites.map(site => el("div", { class: "row hoverable" },
      el("div", { class: "grow" }, el("div", { class: "title", text: site })),
      el("button", { class: "icon-btn danger", title: t("Offer to save again"), "aria-label": t("Remove {name}", { name: site }), onclick: async () => {
        settings = await api("settings_set", { patch: { proton_pass_never_save: sites.filter(x => x !== site) } });
        renderNeverSave();
      } }, icon("close")))));
}
async function loadVaults() {
  const sel = document.getElementById("pass-vault");
  let list = [];
  try { list = await api("pass_vaults"); } catch (_) {}
  const current = settings ? settings.proton_pass_vault : "";
  sel.replaceChildren(el("option", { value: "", text: t("First vault") }), ...list.map(v => el("option", { value: v.share_id, text: v.name || v.share_id })));
  if (current && !list.some(v => v.share_id === current)) sel.append(el("option", { value: current, text: current }));
  sel.value = current;
}
function permissionName(id) {
  const names = {
    camera: t("camera"), camera_pan_tilt_zoom: t("camera pan tilt zoom"), microphone: t("microphone"), screen: t("screen"),
    geolocation: t("geolocation"), notifications: t("notifications"), clipboard: t("clipboard"), midi_sysex: t("midi sysex"),
    protected_media: t("protected media"), protocol_handler: t("protocol handler"), storage_access: t("storage access"),
    window_management: t("window management"), local_fonts: t("local fonts"), multiple_downloads: t("multiple downloads"),
    keyboard_lock: t("keyboard lock"), pointer_lock: t("pointer lock"), sensors: t("sensors"), file_system: t("file system"),
    identity_provider: t("identity provider"), idle_detection: t("idle detection"), local_network: t("local network"),
    loopback_network: t("loopback network"),
  };
  return names[id] || id.replace(/_/g, " ");
}
async function loadPerms() {
  const perms = await api("permissions_list");
  const box = document.getElementById("perms");
  box.replaceChildren();
  if (!perms.length) { box.append(el("div", { class: "empty compact" }, el("b", { text: t("No site permissions") }), el("div", { text: t("No site has been given or refused permissions yet.") }))); return; }
  for (const p of perms) box.append(el("div", { class: "row hoverable" },
    el("div", { class: "grow" }, el("div", { class: "title", text: p.origin }), el("div", { class: "sub", text: permissionName(p.permission) })),
    el("span", { class: "chip " + (p.decision === "allow" ? "ok" : "bad"), text: p.decision === "allow" ? t("Allowed") : t("Blocked") }),
    el("button", { class: "icon-btn danger", title: t("Reset"), "aria-label": t("Reset"), onclick: () => api("permission_remove", { origin: p.origin, permission: p.permission }).then(loadPerms) }, icon("close"))));
}
let passTimer = 0;
async function loadPass(refresh) {
  clearTimeout(passTimer);
  let r;
  try { r = await api(refresh ? "pass_refresh" : "pass_status"); } catch (e) { return; }
  const n = r.count;
  const text = { disabled: t("Disabled"), not_installed: t("pass-cli not found"), loading: t("Loading logins…"),
    error: t("Error: {message}", { message: r.message }), ready: n === 1 ? t("Ready: {n} login", { n }) : t("Ready: {n} logins", { n }) }[r.status] || r.status;
  const box = document.getElementById("pass-status");
  box.textContent = text;
  box.style.color = r.status === "error" || r.status === "not_installed" ? "var(--danger)" : "";
  document.getElementById("pass-refresh").disabled = !r.enabled;
  if (r.status === "loading") passTimer = setTimeout(loadPass, 800);
  loadVaults();
}
async function loadMcp() {
  let r;
  try { r = await api("mcp_status"); } catch (e) { return; }
  const st = document.getElementById("mcp-status");
  const n = r.controlled_tabs;
  st.textContent = !r.enabled ? t("Off") : r.listening ? (n === 1 ? t("On: waiting for an AI client ({n} controlled tab)", { n }) : t("On: waiting for an AI client ({n} controlled tabs)", { n }))
    : t("Error: {message}", { message: r.error || t("not listening") });
  st.style.color = r.enabled && !r.listening ? "var(--danger)" : "";
  const args = r.profile && r.profile !== "default" ? ["--profile=" + r.profile] : [];
  document.getElementById("mcp-config").textContent = JSON.stringify({ mcpServers: { ferrite: { command: r.command, args } } }, null, 2);
  document.getElementById("mcp-socket").textContent = t("Socket: {path}", { path: r.socket });
}
const fmtNum = n => String(n).replace(/\B(?=(\d{3})+(?!\d))/g, " ");
async function loadImport() {
  const box = document.getElementById("import-sources");
  let list;
  try { list = await api("import_sources"); } catch (e) { list = []; }
  if (!list.length) {
    box.replaceChildren(el("div", { class: "empty compact" }, el("div", { text: t("No Chrome, Chromium, Brave, Edge, Vivaldi or Firefox profiles found.") })));
    return;
  }
  box.replaceChildren(...list.map(src => {
    const bm = el("input", { type: "checkbox" });
    const hi = el("input", { type: "checkbox" });
    bm.checked = src.has_bookmarks; bm.disabled = !src.has_bookmarks;
    hi.checked = src.has_history; hi.disabled = !src.has_history;
    const result = el("div", { class: "desc", role: "status" });
    const btn = el("button", { class: "btn sm", text: t("Import") });
    btn.onclick = async () => {
      if (!bm.checked && !hi.checked) { result.textContent = t("Choose bookmarks or history."); return; }
      const all = document.querySelectorAll("#import-sources .btn");
      all.forEach(b => b.disabled = true); result.textContent = t("Importing…");
      try {
        await api("import_run", { source: src.id, bookmarks: bm.checked, history: hi.checked });
        result.textContent = await pollImport();
      } catch (e) { result.textContent = t("Import failed: {message}", { message: e.message }); }
      all.forEach(b => b.disabled = false);
    };
    return el("div", { class: "row", "data-source": src.id },
      el("div", { class: "grow" }, el("div", { text: `${src.browser} · ${src.profile_name}` }), result),
      el("label", {}, bm, t("Bookmarks")), el("label", {}, hi, t("History")), btn);
  }));
}
function importedText(c) {
  const v = { bookmarks: fmtNum(c.bookmarks), history: fmtNum(c.history), skipped: fmtNum(c.skipped) };
  if (!c.history) return c.skipped ? t("Imported {bookmarks} bookmarks ({skipped} already present, skipped).", v) : t("Imported {bookmarks} bookmarks.", v);
  if (!c.bookmarks) return c.skipped ? t("Imported {history} history entries ({skipped} already present, skipped).", v) : t("Imported {history} history entries.", v);
  return c.skipped ? t("Imported {bookmarks} bookmarks and {history} history entries ({skipped} already present, skipped).", v)
    : t("Imported {bookmarks} bookmarks and {history} history entries.", v);
}
async function pollImport() {
  for (;;) {
    const st = await api("import_status");
    if (st.state === "done") {
      return importedText(st.counts);
    }
    if (st.state === "error") return t("Import failed: {message}", { message: st.message });
    await new Promise(r => setTimeout(r, 400));
  }
}
// ---------------------------------------------------------------- sync
let syncTimer = 0, syncShown = "", pairingDialog = null, syncNotice = "";
const syncDialog = document.getElementById("sync-dialog");
function startSync() {
  if (syncTimer) return;
  syncTimer = setInterval(() => { if (!document.hidden) loadSync(); }, 1000);
  loadSync();
}
function syncWhen(d) {
  if (d.connected) return t("Connected");
  if (!d.last_sync) return t("Not synced yet");
  return t("Last synced {day} at {time}", { day: fmtDay(d.last_sync).toLowerCase(), time: fmtTime(d.last_sync) });
}
function renderDevices(list) {
  const rows = list.map(d => el("div", { class: "row hoverable", "data-device": d.name },
    el("div", { class: "grow" }, el("div", { class: "title", text: d.name }),
      el("div", { class: "sub", text: `${d.kind === "phone" ? t("Phone") : t("Computer")} · ${syncWhen(d)}` })),
    el("button", { class: "btn sm danger", text: t("Remove"), onclick: async () => {
      if (!confirm(t("Remove “{name}”? It stops syncing with this computer. Nothing is deleted.", { name: d.name }))) return;
      await api("sync_forget", { id: d.id });
      loadSync();
    } })));
  document.getElementById("sync-devices").replaceChildren(...rows);
}
function syncMessage(text) {
  const row = document.getElementById("sync-message");
  row.hidden = !text;
  row.textContent = text;
}
function closePairing() {
  pairingDialog = null;
  if (syncDialog.open) syncDialog.close();
}
// The dialog follows the state: the code arrives a moment after it is asked
// for, and goes away when a device has used it or it is too old.
function renderPairing(r) {
  if (!pairingDialog) return;
  const qr = document.getElementById("sync-qr"), text = document.getElementById("sync-code"), left = document.getElementById("sync-left");
  if (r.code && r.code.text !== pairingDialog.stale) {
    if (pairingDialog.code !== r.code.text) {
      pairingDialog.code = r.code.text;
      qr.src = "data:image/svg+xml," + encodeURIComponent(r.code.svg);
      qr.hidden = false;
      text.value = r.code.text;
    }
    const s = Math.max(0, Math.round((r.code.expires - Date.now()) / 1000));
    left.textContent = t("Valid for {time}, for one device.", { time: `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}` });
    return;
  }
  const added = r.devices.some(d => !pairingDialog.before.includes(d.id));
  if (pairingDialog.code || r.error) {
    syncNotice = added ? t("Device added.") : (r.error || t("The code is no longer valid."));
    closePairing();
  }
}
async function loadSync() {
  let r;
  try { r = await api("sync_state"); } catch (_) { return; }
  const list = JSON.stringify(r.devices.map(d => [d.id, d.name, d.kind, syncWhen(d)]));
  if (list !== syncShown) { syncShown = list; renderDevices(r.devices); }
  document.getElementById("sync-options").hidden = !r.devices.length;
  for (const input of document.querySelectorAll("[data-sync]")) if (input !== document.activeElement) input.checked = r.collections[input.dataset.sync];
  renderPairing(r);
  document.getElementById("sync-pair").disabled = r.pairing;
  syncMessage(r.pairing ? t("Pairing…") : (r.error || syncNotice));
}
document.getElementById("sync-add").onclick = async () => {
  syncNotice = "";
  let r;
  try { r = await api("sync_state"); await api("sync_pair_start"); }
  catch (e) { syncMessage(e.message); return; }
  pairingDialog = { code: "", stale: r.code && r.code.text, before: r.devices.map(d => d.id) };
  document.getElementById("sync-qr").hidden = true;
  document.getElementById("sync-code").value = "";
  document.getElementById("sync-left").textContent = t("Preparing…");
  syncDialog.showModal();
};
async function cancelPairing() {
  closePairing();
  await api("sync_pair_cancel");
}
document.getElementById("sync-cancel").onclick = cancelPairing;
syncDialog.addEventListener("cancel", e => { e.preventDefault(); cancelPairing(); });
document.getElementById("sync-copy").onclick = () => {
  const text = document.getElementById("sync-code");
  text.select();
  document.execCommand("copy");
  document.getElementById("sync-copy").textContent = t("Copied");
  setTimeout(() => { document.getElementById("sync-copy").textContent = t("Copy"); }, 1500);
};
async function pairWithCode() {
  const input = document.getElementById("sync-code-in");
  if (!input.value.trim()) return;
  syncNotice = "";
  try { await api("sync_pair_with", { code: input.value }); input.value = ""; }
  catch (e) { syncNotice = e.message; }
  loadSync();
}
document.getElementById("sync-pair").onclick = pairWithCode;
document.getElementById("sync-code-in").addEventListener("keydown", e => { if (e.key === "Enter") pairWithCode(); });
for (const input of document.querySelectorAll("[data-sync]")) {
  input.addEventListener("change", async () => {
    const chosen = {};
    for (const i of document.querySelectorAll("[data-sync]")) chosen[i.dataset.sync] = i.checked;
    try { await api("sync_collections", chosen); } catch (e) { syncNotice = e.message; }
    input.blur();
  });
}
document.getElementById("sync-now").onclick = () => api("sync_now").catch(e => syncMessage(e.message));
// Another device changed a setting shown here.
window.ferriteSync = async what => {
  if (!what.settings) return;
  loadLook();
  settings = (await api("settings_get")).settings;
  showValues();
  for (const b of document.getElementById("colors").children) b.setAttribute("aria-checked", String(b.dataset.color === settings.color_theme));
  renderExceptions();
};
document.getElementById("pass-refresh").onclick = () => loadPass(true);
for (const input of document.querySelectorAll("[data-key]")) {
  input.addEventListener("change", async () => {
    const value = input.type === "checkbox" ? input.checked : ("number" in input.dataset ? Number(input.value) : input.value);
    try { settings = await api("settings_set", { patch: { [input.dataset.key]: value } }); }
    catch (e) { alert(e.message); load(); }
    if (input.dataset.key.startsWith("proton_pass")) loadPass();
    if (input.dataset.key.startsWith("mcp_")) loadMcp();
    if (input.dataset.key === "spellcheck") for (const c of document.querySelectorAll("#spell-languages input")) c.disabled = !input.checked;
    if (input.dataset.key === "theme") { try { localStorage.setItem("ferrite-theme", value); } catch (_) {} location.reload(); }
  });
}
document.getElementById("clearbtn").onclick = async () => {
  const g = id => document.getElementById(id).checked;
  const r = await api("clear_browsing_data", { history: g("c-history"), cookies: g("c-cookies"), cache: g("c-cache"), site_data: g("c-site"), downloads: g("c-downloads") });
  loadZoom();
  // What was cleared, as the API names it.
  const names = {
    history: t("history"), cookies: t("cookies"), cache: t("cache"), downloads: t("downloads"), permissions: t("permissions"),
    "site_data (on next start)": t("site_data (on next start)"), "site_data (private: discarded on close)": t("site_data (private: discarded on close)"),
  };
  alert(t("Cleared: {list}", { list: r.cleared.map(c => names[c] || c).join(", ") || t("nothing") }));
};
load();
