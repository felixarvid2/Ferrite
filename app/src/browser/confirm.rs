//! "Are you sure?" bar in the window's UI, and the closings that wait for it:
//! a window, the whole browser, a workspace, a tab moved to other logins.
//! Nothing is closed before the answer.

use super::forms::{self, Want};
use super::{later, next_id, window, workspaces, State, TabId, WinId};
use crate::engine;
use cef::*;
use ferrite_core::i18n::{tf, tr};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    CloseWindow,
    Quit,
    DeleteWorkspace(u32),
    MoveTab(TabId, u32),
}

fn loss() -> &'static str {
    tr("What you wrote or did on these pages may not be saved.")
}

pub struct Confirm {
    pub id: u64,
    action: Action,
    title: String,
    message: String,
    /// Titles of the pages that asked.
    pages: Vec<String>,
    accept: &'static str,
}

impl Confirm {
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "message": self.message,
            "pages": self.pages,
            "accept": self.accept,
        })
    }
}

fn page_title(s: &State, tab: TabId) -> String {
    s.tabs.get(&tab).map_or_else(String::new, |t| {
        if t.title.is_empty() {
            t.url.clone()
        } else {
            t.title.clone()
        }
    })
}

/// A page whose script is stuck never lets go of its browser, not even when
/// its window is closed: end its process, when the closing is decided.
pub fn end_hung(s: &mut State, win: WinId) {
    let tabs = s
        .windows
        .get(&win)
        .map(|w| w.all_tabs())
        .unwrap_or_default();
    for tab in tabs {
        if !s.hung_tabs.remove(&tab) {
            continue;
        }
        if let Some(mut browser) = s.tabs.get(&tab).and_then(|t| t.browser.clone()) {
            tracing::warn!("ending the process of a page that does not answer");
            engine::post_local(move || {
                super::cdp::send(&mut browser, "Page.crash", serde_json::json!({}));
            });
        }
    }
}

/// Run the `beforeunload` handlers of the loaded pages among `tabs` and hand
/// `done` the ones that want the user asked, and those with text of the user's.
/// Hung pages are passed over.
pub fn check(s: &mut State, tabs: Vec<TabId>, done: impl FnOnce(&mut State, Vec<TabId>) + 'static) {
    let pages: Vec<(TabId, Browser)> = tabs
        .into_iter()
        .filter_map(|id| {
            let t = s.tabs.get(&id)?;
            let web = !t.url.starts_with("ferrite:") && !t.url.is_empty();
            let live = web && !t.closing && !t.discarding && !t.crashed;
            Some((id, t.browser.clone().filter(|_| live)?))
        })
        .collect();
    if pages.is_empty() {
        later(move |s| done(s, Vec::new()));
        return;
    }
    type Done = Box<dyn FnOnce(&mut State, Vec<TabId>)>;
    struct Waiting {
        left: usize,
        asked: Vec<TabId>,
        done: Option<Done>,
    }
    let waiting = Rc::new(RefCell::new(Waiting {
        left: pages.len(),
        asked: Vec::new(),
        done: Some(Box::new(done)),
    }));
    // Outside the state borrow: DevTools calls may call back synchronously.
    engine::post_local(move || {
        for (tab, browser) in pages {
            let waiting = waiting.clone();
            forms::inspect(browser, Want::Close, move |report| {
                later(move |s| {
                    if report.hung {
                        s.hung_tabs.insert(tab);
                    } else {
                        s.hung_tabs.remove(&tab);
                    }
                });
                let mut w = waiting.borrow_mut();
                if report.asks || report.typed {
                    w.asked.push(tab);
                }
                w.left = w.left.saturating_sub(1);
                if w.left > 0 {
                    return;
                }
                let asked = std::mem::take(&mut w.asked);
                if let Some(done) = w.done.take() {
                    later(move |s| done(s, asked));
                }
            });
        }
    });
}

fn show(
    s: &mut State,
    win: WinId,
    action: Action,
    title: String,
    message: String,
    pages: Vec<TabId>,
    accept: &'static str,
) {
    let pages = pages.iter().map(|t| page_title(s, *t)).collect();
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    w.confirm = Some(Confirm {
        id: u64::from(next_id()),
        action,
        title,
        message,
        pages,
        accept,
    });
    // The bar is in the toolbar area, which full screen hides.
    if w.html_fullscreen {
        if let Some(host) = w.active.and_then(|t| s.tabs.get(&t)).and_then(|t| t.host()) {
            later(move |_| host.exit_fullscreen(1));
        }
    }
    if let Some(w) = s.windows.get(&win) {
        w.ui_view.request_focus();
    }
    window::raise(s, win);
    s.mark_dirty(win);
}

/// The window can answer: it is a normal one and its UI is there.
fn can_ask(s: &State, win: WinId) -> bool {
    s.windows
        .get(&win)
        .is_some_and(|w| workspaces::offered(w.private, w.ai.is_some()) && w.ui_ready && !w.closing)
}

/// Is a question already open or being prepared in this window?
fn busy(s: &State, win: WinId) -> bool {
    s.windows
        .get(&win)
        .is_some_and(|w| w.checking || w.confirm.is_some())
}

/// The user (or the last tab) wants the window closed.
pub fn close_window(s: &mut State, win: WinId) {
    let Some(w) = s.windows.get(&win) else { return };
    if w.closing || w.close_approved || !can_ask(s, win) {
        window::approve_close(s, win);
        return;
    }
    if busy(s, win) {
        return;
    }
    let tabs = w.all_tabs();
    if let Some(w) = s.windows.get_mut(&win) {
        w.checking = true;
    }
    check(s, tabs, move |s, asked| {
        let Some(w) = s.windows.get_mut(&win) else {
            return;
        };
        w.checking = false;
        if asked.is_empty() {
            window::approve_close(s, win);
        } else {
            show(
                s,
                win,
                Action::CloseWindow,
                tr("Close this window?").into(),
                loss().into(),
                asked,
                tr("Close window"),
            );
        }
    });
}

/// Quit, asked from `win`.
pub fn quit(s: &mut State, win: WinId) {
    let ask_in = [win]
        .into_iter()
        .chain(s.windows.keys().copied())
        .find(|w| can_ask(s, *w));
    let Some(ask_in) = ask_in else {
        window::quit(s);
        return;
    };
    if s.windows
        .values()
        .any(|w| w.checking || w.confirm.is_some())
    {
        return;
    }
    let tabs: Vec<TabId> = s
        .windows
        .values()
        .filter(|w| can_ask(s, w.id))
        .flat_map(|w| w.all_tabs())
        .collect();
    if let Some(w) = s.windows.get_mut(&ask_in) {
        w.checking = true;
    }
    check(s, tabs, move |s, asked| {
        if let Some(w) = s.windows.get_mut(&ask_in) {
            w.checking = false;
        }
        if asked.is_empty() || !s.windows.contains_key(&ask_in) {
            window::quit(s);
        } else {
            show(
                s,
                ask_in,
                Action::Quit,
                tr("Quit Ferrite?").into(),
                loss().into(),
                asked,
                tr("Quit"),
            );
        }
    });
}

/// Deleting a workspace always asks.
pub fn delete_workspace(s: &mut State, win: WinId, id: u32) {
    if id == ferrite_core::workspaces::DEFAULT_ID || !can_ask(s, win) || busy(s, win) {
        return;
    }
    let tabs = workspaces::tabs_of(s, id);
    let count = tabs.len();
    if let Some(w) = s.windows.get_mut(&win) {
        w.checking = true;
    }
    check(s, tabs, move |s, asked| {
        if let Some(w) = s.windows.get_mut(&win) {
            w.checking = false;
        }
        let Some(workspace) = s.workspaces.get(id) else {
            return;
        };
        let mut message = match count {
            0 => tr("It has no open tabs.").to_string(),
            1 => tr("Its tab is closed.").to_string(),
            n => tf("Its {n} tabs are closed.", &[("n", &n)]),
        };
        if workspace.own_logins {
            message.push(' ');
            message.push_str(tr("Its cookies, logins and site data are removed."));
        }
        if !asked.is_empty() {
            message.push(' ');
            message.push_str(loss());
        }
        let title = tf(
            "Delete the workspace “{name}”?",
            &[("name", &workspace.display_name())],
        );
        show(
            s,
            win,
            Action::DeleteWorkspace(id),
            title,
            message,
            asked,
            tr("Delete"),
        );
    });
}

/// Moving a tab to a workspace with other logins loads its address again.
pub fn move_tab(s: &mut State, tab: TabId, to: u32) {
    let Some(win) = s.tabs.get(&tab).map(|t| t.win) else {
        return;
    };
    if !can_ask(s, win) || busy(s, win) {
        return;
    }
    if !workspaces::reloads(s, tab, to) {
        workspaces::move_tab(s, tab, to);
        return;
    }
    if let Some(w) = s.windows.get_mut(&win) {
        w.checking = true;
    }
    check(s, vec![tab], move |s, asked| {
        if let Some(w) = s.windows.get_mut(&win) {
            w.checking = false;
        }
        if asked.is_empty() {
            workspaces::move_tab(s, tab, to);
        } else {
            show(
                s,
                win,
                Action::MoveTab(tab, to),
                tr("Move and reload the page?").into(),
                tr("The page is loaded again there. What you did on it may be lost.").into(),
                asked,
                tr("Move"),
            );
        }
    });
}

/// The answer from the bar.
pub fn answer(s: &mut State, win: WinId, id: u64, accept: bool) {
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    let Some(confirm) = w.confirm.take_if(|c| c.id == id) else {
        return;
    };
    s.mark_dirty(win);
    if let Some(view) = s
        .active_tab(win)
        .and_then(|t| s.tabs.get(&t))
        .and_then(|t| t.view.clone())
    {
        view.request_focus();
    }
    if !accept {
        return;
    }
    match confirm.action {
        Action::CloseWindow => window::approve_close(s, win),
        Action::Quit => window::quit(s),
        Action::DeleteWorkspace(ws) => workspaces::delete(s, ws),
        Action::MoveTab(tab, to) => workspaces::move_tab(s, tab, to),
    }
}
