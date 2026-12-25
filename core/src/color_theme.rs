//! Accent colour choice of standard Ferrite (Settings > Appearance > Colour).

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ColorTheme {
    Default,
    Blue,
    Green,
    Purple,
    Pink,
    Red,
    Orange,
    Yellow,
    Graphite,
}

type Rgb = (u8, u8, u8);

impl ColorTheme {
    pub fn all() -> &'static [ColorTheme] {
        use ColorTheme::*;
        &[
            Default, Blue, Green, Purple, Pink, Red, Orange, Yellow, Graphite,
        ]
    }

    /// The serde name: the value stored in settings and used in `data-color`.
    pub fn id(self) -> &'static str {
        match self {
            ColorTheme::Default => "default",
            ColorTheme::Blue => "blue",
            ColorTheme::Green => "green",
            ColorTheme::Purple => "purple",
            ColorTheme::Pink => "pink",
            ColorTheme::Red => "red",
            ColorTheme::Orange => "orange",
            ColorTheme::Yellow => "yellow",
            ColorTheme::Graphite => "graphite",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ColorTheme::Default => tr("Default"),
            ColorTheme::Blue => tr("Blue"),
            ColorTheme::Green => tr("Green"),
            ColorTheme::Purple => tr("Purple"),
            ColorTheme::Pink => tr("Pink"),
            ColorTheme::Red => tr("Red"),
            ColorTheme::Orange => tr("Orange"),
            ColorTheme::Yellow => tr("Yellow"),
            ColorTheme::Graphite => tr("Graphite"),
        }
    }

    /// Accent colour in the (dark, light) theme.
    fn accents(self) -> (Rgb, Rgb) {
        match self {
            ColorTheme::Default => ((0, 221, 255), (0, 97, 224)),
            ColorTheme::Blue => ((122, 162, 255), (47, 91, 211)),
            ColorTheme::Green => ((94, 224, 138), (16, 131, 63)),
            ColorTheme::Purple => ((183, 153, 255), (107, 63, 212)),
            ColorTheme::Pink => ((255, 143, 200), (194, 24, 91)),
            ColorTheme::Red => ((255, 122, 122), (198, 40, 40)),
            ColorTheme::Orange => ((255, 164, 92), (194, 84, 0)),
            ColorTheme::Yellow => ((245, 208, 76), (138, 106, 0)),
            ColorTheme::Graphite => ((200, 200, 208), (74, 74, 85)),
        }
    }

    /// `--tc-d` / `--tc-l` ("r,g,b" triples) for every variant, keyed by
    /// `data-color`, so both `<html>` and a single swatch can pick them up.
    pub fn css_vars() -> String {
        Self::all()
            .iter()
            .map(|c| {
                let ((dr, dg, db), (lr, lg, lb)) = c.accents();
                format!(
                    "[data-color=\"{}\"]{{--tc-d:{dr},{dg},{db};--tc-l:{lr},{lg},{lb}}}\n",
                    c.id()
                )
            })
            .collect()
    }

    /// ARGB seed for Chromium's own menus and dialogs; 0 = Chromium's default.
    pub fn seed_argb(self, dark: bool) -> u32 {
        if self == ColorTheme::Default {
            return 0;
        }
        let (d, l) = self.accents();
        let (r, g, b) = if dark { d } else { l };
        u32::from_be_bytes([0xFF, r, g, b])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_through_serde() {
        for &c in ColorTheme::all() {
            let v = serde_json::to_value(c).unwrap();
            assert_eq!(v, c.id());
            assert_eq!(serde_json::from_value::<ColorTheme>(v).unwrap(), c);
        }
    }

    #[test]
    fn css_vars_cover_every_variant() {
        let css = ColorTheme::css_vars();
        for &c in ColorTheme::all() {
            assert!(css.contains(&format!("[data-color=\"{}\"]", c.id())));
        }
        assert!(css.contains("[data-color=\"blue\"]{--tc-d:122,162,255;--tc-l:47,91,211}"));
    }

    #[test]
    fn seed_colours() {
        assert_eq!(ColorTheme::Default.seed_argb(true), 0);
        assert_eq!(ColorTheme::Default.seed_argb(false), 0);
        assert_eq!(ColorTheme::Blue.seed_argb(true), 0xFF7A_A2FF);
        assert_eq!(ColorTheme::Blue.seed_argb(false), 0xFF2F_5BD3);
    }
}
