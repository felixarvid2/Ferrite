//! What would be lost if a tab's page went away: a look at the page over
//! DevTools, from an isolated world, so that the page sees nothing of it.
//! Used before a tab is put to sleep and before a window is closed.
//!
//! Looked at: the main frame and its iframes, also those of other sites
//! (not iframes nested inside another site's iframe). Text typed into
//! fields, changed boxes and lists, editable areas, sound being played by
//! `<audio>`/`<video>` elements, and `beforeunload` handlers. Not seen:
//! closed shadow roots, pages that draw their own editor, sound made with
//! Web Audio.

use super::cdp;
use crate::engine::task::{post_local, post_local_delayed};
use cef::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, Default)]
pub struct Report {
    /// Some frame has a `beforeunload` handler.
    pub handler: bool,
    /// Such a handler asks for the user to be asked (only with [`Want::Close`]).
    pub asks: bool,
    pub dirty: bool,
    /// The user has written something longer, or filled in several fields.
    pub typed: bool,
    pub audible: bool,
    /// The page did not answer in time: its script is stuck.
    pub hung: bool,
    /// Every frame answered. Without this, nothing said above is a "no".
    pub complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// May the tab be unloaded? Runs no code of the page.
    Sleep,
    /// Run the `beforeunload` handlers, as closing the page would.
    Close,
}

const WORLD: &str = "ferrite-forms";
const GROUP: &str = "ferrite-forms";
/// Longest a page gets to answer; a hung one does not hold anything up.
const TIMEOUT_MS: i64 = 2500;

/// Edited fields count only if the user has done something on the page:
/// what its scripts fill in by themselves is not the user's text.
/// `typed` is stricter, since it has the user asked before a window closes: a
/// long text or at least two fields, but no search box and no login. Editable
/// areas do not count there: whether they were changed cannot be told.
const SCAN: &str = r#"(() => {
  let dirty = false, audible = false, fields = 0, long = false;
  const plain = new Set(['text', 'email', 'tel', 'url', 'number', 'date', 'time', 'datetime-local', 'month', 'week']);
  const skip = new Set(['hidden', 'submit', 'button', 'reset', 'image']);
  const walk = root => {
    for (const e of root.querySelectorAll('*')) {
      if (e.shadowRoot) walk(e.shadowRoot);
      const tag = e.localName;
      if (tag === 'textarea') {
        if (e.value !== e.defaultValue) {
          dirty = true;
          if (e.value.trim().length >= 20 && e.checkVisibility()) long = true;
        }
      }
      else if (tag === 'input') {
        const t = e.type;
        if (t === 'checkbox' || t === 'radio') dirty ||= e.checked !== e.defaultChecked;
        else if (t === 'file') dirty ||= e.files.length > 0;
        else if ((t === 'range' || t === 'color') && !e.hasAttribute('value')) {}
        else if (!skip.has(t) && e.value !== e.defaultValue) {
          dirty = true;
          if (plain.has(t) && e.value.trim() && e.checkVisibility()) fields++;
        }
      } else if (tag === 'select') {
        const o = [...e.options];
        if (o.some(x => x.defaultSelected)) dirty ||= o.some(x => x.selected !== x.defaultSelected);
        else dirty ||= e.multiple ? o.some(x => x.selected) : e.selectedIndex > 0;
      } else if (tag === 'audio' || tag === 'video') {
        audible ||= !e.paused && !e.muted && e.volume > 0;
      }
      if (e.isContentEditable && !(e.parentElement && e.parentElement.isContentEditable))
        dirty ||= e.textContent.trim() !== '';
    }
  };
  walk(document);
  if (document.designMode === 'on') dirty ||= !!(document.body && document.body.textContent.trim());
  const used = navigator.userActivation.hasBeenActive;
  return { dirty: dirty && used, typed: (long || fields > 1) && used, audible };
})()"#;

/// As Chromium does when a page goes away: the handlers run, and only a page
/// that the user has used may ask.
const ASK: &str = r#"(() => {
  const e = document.createEvent('BeforeUnloadEvent');
  e.initEvent('beforeunload', false, true);
  window.dispatchEvent(e);
  return navigator.userActivation.hasBeenActive && (e.defaultPrevented || e.returnValue !== '');
})()"#;

struct Inspection {
    want: Want,
    report: Report,
    waiting: usize,
    failed: bool,
    done: Option<Box<dyn FnOnce(Report)>>,
}

type Shared = Rc<RefCell<Inspection>>;

thread_local! {
    /// Iframes of other sites that DevTools attached us to, by browser id.
    static FRAMES: RefCell<HashMap<i32, Vec<String>>> = RefCell::new(HashMap::new());
}

/// `Target.attachedToTarget` (from the DevTools observer).
pub fn attached(browser_id: i32, params: &[u8]) {
    FRAMES.with(|f| {
        let mut f = f.borrow_mut();
        let Some(list) = f.get_mut(&browser_id) else {
            return;
        };
        let Ok(v) = serde_json::from_slice::<Value>(params) else {
            return;
        };
        if v.pointer("/targetInfo/type").and_then(Value::as_str) == Some("iframe") {
            if let Some(session) = v.get("sessionId").and_then(Value::as_str) {
                list.push(session.to_string());
            }
        }
    });
}

/// Look at the page in `browser`; `done` runs once, on the UI thread, from
/// inside a DevTools callback (use `later` to touch the state).
pub fn inspect(mut browser: Browser, want: Want, done: impl FnOnce(Report) + 'static) {
    let inspection: Shared = Rc::new(RefCell::new(Inspection {
        want,
        report: Report::default(),
        waiting: 0,
        failed: false,
        done: Some(Box::new(done)),
    }));
    let id = browser.identifier();
    let late = inspection.clone();
    let held = browser.clone();
    post_local_delayed(TIMEOUT_MS, move || finish(&late, id, Some(held), false));

    FRAMES.with(|f| f.borrow_mut().insert(id, Vec::new()));
    let attach = json!({ "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true });
    // Frames attached before are only told of again after a detach.
    detach(&mut browser);
    let shared = inspection.clone();
    // Held until both the attaching and the main target have been started.
    step(
        &inspection,
        &mut browser,
        None,
        "Target.setAutoAttach",
        attach,
        move |browser, _| {
            let id = browser.identifier();
            let frames = FRAMES.with(|f| f.borrow().get(&id).cloned());
            for session in frames.unwrap_or_default() {
                target(&shared, browser, Some(session));
            }
            target(&shared, browser, None);
        },
    );
}

/// One DevTools call of an inspection.
fn step(
    inspection: &Shared,
    browser: &mut Browser,
    session: Option<&str>,
    method: &str,
    params: Value,
    then: impl FnOnce(&mut Browser, Value) + 'static,
) {
    inspection.borrow_mut().waiting += 1;
    let shared = inspection.clone();
    let id = browser.identifier();
    let reply: cdp::Reply = Box::new(move |browser, answer| {
        let browser = browser.map(|b| b.clone());
        if matches!(&answer, Err(e) if e.contains("timed out")) {
            shared.borrow_mut().report.hung = true;
        }
        match (answer, browser.clone()) {
            (Ok(value), Some(mut b)) if value.get("exceptionDetails").is_none() => {
                then(&mut b, value)
            }
            _ => shared.borrow_mut().failed = true,
        }
        {
            let mut i = shared.borrow_mut();
            i.waiting = i.waiting.saturating_sub(1);
        }
        finish(&shared, id, browser, true);
    });
    if cdp::request_to(browser, session, method, params, TIMEOUT_MS, reply).is_none() {
        let mut i = inspection.borrow_mut();
        i.failed = true;
        i.waiting = i.waiting.saturating_sub(1);
    }
}

/// Report once: when nothing is outstanding, or (`only_idle` false) because
/// time is up.
fn finish(inspection: &Shared, browser_id: i32, browser: Option<Browser>, only_idle: bool) {
    let (done, report) = {
        let mut i = inspection.borrow_mut();
        if only_idle && i.waiting > 0 {
            return;
        }
        let Some(done) = i.done.take() else { return };
        i.report.hung |= !only_idle && i.waiting > 0;
        i.report.complete = !i.failed && i.waiting == 0;
        (done, i.report)
    };
    FRAMES.with(|f| f.borrow_mut().remove(&browser_id));
    if let Some(mut b) = browser {
        // Not from inside a reply: Chromium answers `setAutoAttach` at once, and
        // may not be telling its observers of two answers at the same time.
        // Posted before whatever `done` posts, so it is over by then.
        post_local(move || {
            cdp::send(
                &mut b,
                "Runtime.releaseObjectGroup",
                json!({ "objectGroup": GROUP }),
            );
            detach(&mut b);
        });
    }
    done(report);
}

fn detach(browser: &mut Browser) {
    cdp::send(
        browser,
        "Target.setAutoAttach",
        json!({ "autoAttach": false, "waitForDebuggerOnStart": false, "flatten": true }),
    );
}

/// The frames of one DevTools target (the page, or another site's iframe).
fn target(inspection: &Shared, browser: &mut Browser, session: Option<String>) {
    let shared = inspection.clone();
    let of = session.clone();
    step(
        inspection,
        browser,
        of.as_deref(),
        "Page.getFrameTree",
        json!({}),
        move |browser, tree| {
            let mut frames = Vec::new();
            frame_ids(tree.get("frameTree"), &mut frames);
            for (i, frame) in frames.into_iter().enumerate() {
                frame_of(&shared, browser, session.clone(), frame, i == 0);
            }
        },
    );
}

fn frame_ids(tree: Option<&Value>, out: &mut Vec<String>) {
    let Some(tree) = tree else { return };
    if let Some(id) = tree.pointer("/frame/id").and_then(Value::as_str) {
        out.push(id.to_string());
    }
    let children = tree.get("childFrames").and_then(Value::as_array);
    for child in children.into_iter().flatten().take(64) {
        frame_ids(Some(child), out);
    }
}

fn frame_of(
    inspection: &Shared,
    browser: &mut Browser,
    session: Option<String>,
    frame: String,
    root: bool,
) {
    let shared = inspection.clone();
    let of = session.clone();
    let world = json!({ "frameId": frame.clone(), "worldName": WORLD });
    step(
        inspection,
        browser,
        of.as_deref(),
        "Page.createIsolatedWorld",
        world,
        move |browser, v| {
            let Some(context) = v.get("executionContextId").cloned() else {
                shared.borrow_mut().failed = true;
                return;
            };
            let scanned = shared.clone();
            let scan = json!({ "expression": SCAN, "contextId": context, "returnByValue": true });
            step(
                &shared,
                browser,
                session.as_deref(),
                "Runtime.evaluate",
                scan,
                move |_, v| {
                    let flag = |name: &str| {
                        v.pointer("/result/value")
                            .and_then(|v| v.get(name))
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                    };
                    let mut i = scanned.borrow_mut();
                    i.report.dirty |= flag("dirty");
                    i.report.typed |= flag("typed");
                    i.report.audible |= flag("audible");
                },
            );
            window_object(&shared, browser, session, frame, root, context);
        },
    );
}

/// The frame's `window` as its own scripts see it (listeners are told per
/// world), then its `beforeunload` listeners.
fn window_object(
    inspection: &Shared,
    browser: &mut Browser,
    session: Option<String>,
    frame: String,
    root: bool,
    context: Value,
) {
    let shared = inspection.clone();
    let of = session.clone();
    if root {
        let eval = json!({ "expression": "window", "objectGroup": GROUP });
        step(
            inspection,
            browser,
            of.as_deref(),
            "Runtime.evaluate",
            eval,
            move |browser, v| {
                listeners(
                    &shared,
                    browser,
                    session,
                    v.pointer("/result/objectId"),
                    context,
                )
            },
        );
        return;
    }
    // A child frame: from its <iframe> element to its document's window.
    step(
        inspection,
        browser,
        of.as_deref(),
        "DOM.getFrameOwner",
        json!({ "frameId": frame }),
        move |browser, v| {
            let inner = shared.clone();
            let of = session.clone();
            let describe =
                json!({ "backendNodeId": v.get("backendNodeId"), "depth": 0, "pierce": true });
            step(
                &shared,
                browser,
                of.as_deref(),
                "DOM.describeNode",
                describe,
                move |browser, v| {
                    let node = v.pointer("/node/contentDocument/backendNodeId").cloned();
                    let shared = inner.clone();
                    let of = session.clone();
                    let resolve = json!({ "backendNodeId": node, "objectGroup": GROUP });
                    step(
                        &inner,
                        browser,
                        of.as_deref(),
                        "DOM.resolveNode",
                        resolve,
                        move |browser, v| {
                            let inner = shared.clone();
                            let of = session.clone();
                            let call = json!({
                                "objectId": v.pointer("/object/objectId"),
                                "functionDeclaration": "function(){return this.defaultView}",
                                "objectGroup": GROUP,
                            });
                            step(
                                &shared,
                                browser,
                                of.as_deref(),
                                "Runtime.callFunctionOn",
                                call,
                                move |browser, v| {
                                    let id = v.pointer("/result/objectId");
                                    listeners(&inner, browser, session, id, context)
                                },
                            );
                        },
                    );
                },
            );
        },
    );
}

fn listeners(
    inspection: &Shared,
    browser: &mut Browser,
    session: Option<String>,
    object: Option<&Value>,
    context: Value,
) {
    let Some(object) = object else {
        inspection.borrow_mut().failed = true;
        return;
    };
    let shared = inspection.clone();
    let of = session.clone();
    step(
        inspection,
        browser,
        of.as_deref(),
        "DOMDebugger.getEventListeners",
        json!({ "objectId": object }),
        move |browser, v| {
            let has = v
                .get("listeners")
                .and_then(Value::as_array)
                .is_some_and(|l| l.iter().any(|x| x["type"] == "beforeunload"));
            if !has {
                return;
            }
            let want = {
                let mut i = shared.borrow_mut();
                i.report.handler = true;
                i.want
            };
            if want != Want::Close {
                return;
            }
            let asked = shared.clone();
            let ask = json!({ "expression": ASK, "contextId": context, "returnByValue": true });
            step(
                &shared,
                browser,
                session.as_deref(),
                "Runtime.evaluate",
                ask,
                move |_, v| {
                    asked.borrow_mut().report.asks |=
                        v.pointer("/result/value") == Some(&Value::Bool(true));
                },
            );
        },
    );
}
