"use strict";
async function load() {
  const visits = await api("history_search", { q: q.value, limit: 500 });
  list.replaceChildren();
  const n = visits.length;
  count.textContent = !n ? t("Pages you have visited") : n >= 500 ? t("{n}+ visits", { n }) : n === 1 ? t("{n} visit", { n }) : t("{n} visits", { n });
  if (!visits.length) { list.append(el("div", { class: "card" }, q.value ? emptyState("search", t("No matching pages"), t("Try a different search term.")) : emptyState("history", t("No history yet"), t("Pages you visit appear here.")))); return; }
  let day = null, card = null;
  for (const v of visits) {
    const d = fmtDay(v.visited_at);
    if (d !== day) { day = d; list.append(el("div", { class: "date-head", text: d })); card = el("div", { class: "card" }); list.append(card); }
    const open = e => { e.preventDefault(); api("open_url", { url: v.url, background: e.ctrlKey || e.metaKey }); };
    card.append(el("div", { class: "row hoverable" },
      el("span", { class: "time", text: fmtTime(v.visited_at) }), favImg(v.url),
      el("div", { class: "grow" }, el("a", { href: v.url, class: "title", text: v.title || v.url, onclick: open }), el("div", { class: "sub", text: v.url })),
      el("div", { class: "actions" },
        el("button", { class: "icon-btn danger", title: t("Remove from history"), "aria-label": t("Remove from history"), onclick: async () => { await api("history_delete", { id: v.id }); load(); } }, icon("close")))));
  }
}
let timer; q.addEventListener("input", () => { clearTimeout(timer); timer = setTimeout(load, 150); });
clear.onclick = async () => {
  const questions = {
    hour: t("Clear browsing history from the last hour?"), day: t("Clear browsing history from the last 24 hours?"),
    week: t("Clear browsing history from the last 7 days?"), month: t("Clear browsing history from the last 4 weeks?"),
    all: t("Clear browsing history from the all time?"),
  };
  if (!confirm(questions[range.value])) return;
  await api("history_clear", { range: range.value }); load();
};
load();
