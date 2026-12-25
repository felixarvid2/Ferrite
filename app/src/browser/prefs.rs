//! Chromium preferences of a request context, as JSON.

use crate::engine::{cef_str, from_userfree};
use cef::*;
use serde_json::Value;

/// `ctx`, or the profile's own context.
fn context(ctx: Option<&RequestContext>) -> Option<RequestContext> {
    ctx.cloned().or_else(request_context_get_global_context)
}

pub fn get(ctx: Option<&RequestContext>, name: &str) -> Option<Value> {
    let mut value = context(ctx)?.preference(Some(&cef_str(name)))?;
    let text = from_userfree(&write_json(Some(&mut value), JsonWriterOptions::default()));
    serde_json::from_str(&text).ok()
}

pub fn set(ctx: Option<&RequestContext>, name: &str, value: &Value) -> bool {
    let Some(ctx) = context(ctx) else {
        return false;
    };
    let text = value.to_string();
    let mut value = parse_json(Some(&cef_str(&text)), JsonParserOptions::default());
    // CEF refuses the whole call without somewhere to write an error.
    let mut error = CefString::from("");
    let ok = ctx.set_preference(Some(&cef_str(name)), value.as_mut(), Some(&mut error)) != 0;
    if !ok {
        tracing::warn!("could not set the preference {name}");
    }
    ok
}
