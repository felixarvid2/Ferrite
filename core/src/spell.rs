//! Spell checking: the languages offered. Chromium does the checking with
//! Hunspell dictionaries that it downloads itself; Google's online spelling
//! service is never used.

/// Language codes with a Chromium dictionary, and their names.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("sv-SE", "Swedish"),
    ("en-US", "English (United States)"),
    ("en-GB", "English (United Kingdom)"),
    ("ca-ES", "Catalan"),
    ("cs-CZ", "Czech"),
    ("da-DK", "Danish"),
    ("de-DE", "German"),
    ("es-ES", "Spanish"),
    ("et-EE", "Estonian"),
    ("fr-FR", "French"),
    ("hu-HU", "Hungarian"),
    ("it-IT", "Italian"),
    ("nb-NO", "Norwegian (Bokmål)"),
    ("nl-NL", "Dutch"),
    ("pl-PL", "Polish"),
    ("pt-BR", "Portuguese (Brazil)"),
    ("pt-PT", "Portuguese (Portugal)"),
    ("ru-RU", "Russian"),
    ("uk-UA", "Ukrainian"),
];

/// Known codes only, without repeats, in the order given.
pub fn normalize(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for code in list {
        if LANGUAGES.iter().any(|(c, _)| c == code) && !out.contains(code) {
            out.push(code.clone());
        }
    }
    out
}

/// The languages of a new profile: the system's (`sv_SE.UTF-8`) and US English.
pub fn default_languages(locale: &str) -> Vec<String> {
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    let name = name.replace('_', "-");
    let language = name.split('-').next().unwrap_or_default();
    let own = LANGUAGES
        .iter()
        .find(|(c, _)| *c == name)
        .or_else(|| {
            // "sv_FI" still writes Swedish.
            LANGUAGES
                .iter()
                .find(|(c, _)| !language.is_empty() && c.split('-').next() == Some(language))
        })
        .map(|(c, _)| c.to_string());
    let mut out: Vec<String> = own.into_iter().collect();
    if !out.iter().any(|c| c.starts_with("en-")) {
        out.push("en-US".into());
    }
    out
}

/// The locale of the environment, as the C library picks it.
pub fn system_locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_the_locale() {
        assert_eq!(default_languages("sv_SE.UTF-8"), ["sv-SE", "en-US"]);
        assert_eq!(default_languages("sv_FI"), ["sv-SE", "en-US"]);
        assert_eq!(default_languages("en_GB.UTF-8"), ["en-GB"]);
        assert_eq!(default_languages("C"), ["en-US"]);
        assert_eq!(default_languages(""), ["en-US"]);
    }

    #[test]
    fn unknown_codes_are_dropped() {
        let list = ["sv-SE", "xx", "sv-SE", "en-US", "../.."].map(String::from);
        assert_eq!(normalize(&list), ["sv-SE", "en-US"]);
    }
}
