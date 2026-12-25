//! Spell checking is Chromium's own (Hunspell); this passes the settings on.
//! Dictionaries are downloaded by Chromium from Google's servers when a
//! language is first used. The online spelling service stays off.

use super::{prefs, State};
use cef::*;
use serde_json::json;

/// Apply the settings to a context (`None`: the profile's).
pub fn apply(s: &State, ctx: Option<&RequestContext>) {
    let on = s.settings.spellcheck;
    let languages: &[String] = if on {
        &s.settings.spellcheck_languages
    } else {
        &[]
    };
    prefs::set(ctx, "spellcheck.use_spelling_service", &json!(false));
    prefs::set(ctx, "spellcheck.dictionaries", &json!(languages));
    prefs::set(
        ctx,
        "browser.enable_spellchecking",
        &json!(on && !languages.is_empty()),
    );
}

/// The settings changed: every context there is.
pub fn apply_all(s: &State) {
    apply(s, None);
    let own = s.ws_contexts.values();
    let others = s.private_context.iter().chain(s.ai_contexts.values());
    for ctx in others.chain(own) {
        apply(s, Some(ctx));
    }
}
