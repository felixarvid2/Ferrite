//! The address bar's suggestions, in a view of their own over the page.
//!
//! The UI strip owns the address field, the list and the selection; this view
//! only draws what the strip sends and reports clicks back. It cannot be
//! activated, so the field keeps the keyboard.

use super::{window, BrowserRef, State, WinId};
use crate::engine::cef_str;
use cef::*;
use serde_json::{json, Value};

pub const URL: &str = "ferrite://app/suggest.html";
/// Tells its view apart (see the focus handler).
pub const VIEW_ID: i32 = 0x5347;
/// Height of a row and of the space around them, as in suggest.css.
const ROW: i32 = 34;
const PADDING: i32 = 10;
/// The list is at least this wide, if the window is.
const MIN_WIDTH: i32 = 520;
const MARGIN: i32 = 6;
const MAX_ITEMS: usize = 12;

#[derive(Default)]
pub struct Suggest {
    overlay: Option<OverlayController>,
    pub browser: Option<Browser>,
    /// What the list shows now (`Null`: closed).
    data: Value,
}

/// Make the view ahead of the first suggestion, so that it is there.
pub fn prepare(s: &mut State, win: WinId) {
    let Some(w) = s.windows.get(&win) else { return };
    if w.suggest.overlay.is_some() {
        return;
    }
    let Some(native) = w.window.clone() else {
        return;
    };
    let private = w.private;
    let ai = w.ai;
    let mut context = s.context_for_kind(private, ai);
    let mut client = s.ui_client.clone();
    let mut delegate = window::UiViewDelegate::new(
        win,
        std::rc::Rc::new(std::cell::Cell::new(0)),
        window::Role::Suggest,
    );
    let Some(view) = browser_view_create(
        Some(&mut client),
        Some(&cef_str(URL)),
        Some(&window::browser_settings(s)),
        None,
        context.as_mut(),
        Some(&mut delegate),
    ) else {
        tracing::error!("could not create the suggestion list");
        return;
    };
    // Keeps the keyboard where it is.
    view.set_id(VIEW_ID);
    view.set_focusable(0);
    view.set_background_color(super::theme::window_background(&s.settings));
    let overlay = native.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM, 0);
    if let Some(w) = s.windows.get_mut(&win) {
        w.suggest.overlay = overlay;
    }
}

fn send(s: &State, win: WinId) {
    let Some(w) = s.windows.get(&win) else { return };
    let Some(frame) = w.suggest.browser.as_ref().and_then(|b| b.main_frame()) else {
        return;
    };
    // JSON is a valid JavaScript expression.
    let code = format!(
        "window.ferrite && window.ferrite.show({});",
        content(s, win)
    );
    frame.execute_java_script(Some(&cef_str(&code)), Some(&cef_str("")), 0);
}

/// What the page draws, and how it should look.
pub fn content(s: &State, win: WinId) -> Value {
    let Some(w) = s.windows.get(&win) else {
        return Value::Null;
    };
    json!({
        "list": w.suggest.data,
        "theme": s.settings.theme,
        "color_theme": s.settings.color_theme,
        "private": w.private,
        "ai_window": w.ai.is_some(),
    })
}

/// Show `items` under the address field; `x`, `y` and `width` are its place
/// in the UI strip.
pub fn show(s: &mut State, win: WinId, args: &Value) {
    let number = |k: &str| args.get(k).and_then(Value::as_i64).unwrap_or(0) as i32;
    let items: Vec<Value> = args
        .get("items")
        .and_then(Value::as_array)
        .map(|v| v.iter().take(MAX_ITEMS).cloned().collect())
        .unwrap_or_default();
    if items.is_empty() {
        return hide(s, win);
    }
    prepare(s, win);
    let Some(w) = s.windows.get(&win) else { return };
    if w.html_fullscreen {
        return hide(s, win);
    }
    let Some(native) = w.window.clone() else {
        return;
    };
    let mut corner = Point {
        x: number("x"),
        y: number("y"),
    };
    w.ui_view.convert_point_to_window(Some(&mut corner));
    let room = native.client_area_bounds_in_screen();
    let width = number("width")
        .max(MIN_WIDTH)
        .min(room.width - 2 * MARGIN)
        .max(100);
    let x = corner.x.min(room.width - MARGIN - width).max(MARGIN);
    let count = i32::try_from(items.len()).unwrap_or(0);
    let height = (count * ROW + PADDING)
        .min(room.height - corner.y - MARGIN)
        .max(ROW + PADDING);
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    w.suggest.data = json!({
        "items": items,
        "sel": args.get("sel"),
        "typed": args.get("typed"),
    });
    send(s, win);
    if let Some(overlay) = s.windows.get(&win).and_then(|w| w.suggest.overlay.as_ref()) {
        overlay.set_bounds(Some(&Rect {
            x,
            y: corner.y,
            width,
            height,
        }));
        overlay.set_visible(1);
    }
}

pub fn hide(s: &mut State, win: WinId) {
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    if w.suggest.data.is_null() {
        return;
    }
    w.suggest.data = Value::Null;
    if let Some(overlay) = &w.suggest.overlay {
        overlay.set_visible(0);
    }
    // Nothing old to flash by next time.
    send(s, win);
}

/// Close it from this side (the window changed): the strip must know too.
pub fn dismiss(s: &mut State, win: WinId) {
    if s.windows
        .get(&win)
        .is_some_and(|w| !w.suggest.data.is_null())
    {
        hide(s, win);
        s.ui_call(win, "hideSuggest", &Value::Null);
    }
}

pub fn created(s: &mut State, win: WinId, browser: Browser) {
    s.browsers
        .insert(browser.identifier(), BrowserRef::Suggest(win));
    if let Some(w) = s.windows.get_mut(&win) {
        w.suggest.browser = Some(browser);
    }
}

/// The commands of the list's page: all it may do.
pub fn handle(s: &mut State, win: WinId, command: &str, args: &Value) -> anyhow::Result<Value> {
    Ok(match command {
        "ready" => content(s, win),
        "pick" => {
            let picked = json!({
                "index": args.get("index").and_then(Value::as_u64),
                "new_tab": args.get("new_tab").and_then(Value::as_bool).unwrap_or(false),
            });
            s.ui_call(win, "pickSuggestion", &picked);
            Value::Null
        }
        _ => anyhow::bail!("unknown command"),
    })
}
