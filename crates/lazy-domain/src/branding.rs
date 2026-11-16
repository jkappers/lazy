//! Workspace branding (D53): the colors, corner radius, color scheme, and logos a workspace sets
//! so the client looks like the company's own. Pure data, validation, and the CSS that applies it,
//! so the server checks what clients render and a desktop theme can adopt it later.
//!
//! A company sets four colors per scheme; every other shade is derived from them in the CSS.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The largest logo file accepted for upload.
pub const MAX_LOGO_UPLOAD_BYTES: usize = 2 * 1024 * 1024;
/// A mark is cut to a square this many pixels on a side.
pub const MARK_SIZE_PX: u32 = 256;
/// A wordmark is scaled down to at most this height, and at most [`WORDMARK_MAX_WIDTH_PX`] wide.
pub const WORDMARK_MAX_HEIGHT_PX: u32 = 64;
pub const WORDMARK_MAX_WIDTH_PX: u32 = 512;
/// Text must reach this contrast against its background (WCAG AA for body text).
pub const MIN_TEXT_CONTRAST: f64 = 4.5;
/// The accent is used for buttons and links on the surface; WCAG asks 3 for such components.
pub const MIN_ACCENT_CONTRAST: f64 = 3.0;

/// Why a branding value was refused.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BrandingError {
    #[error("\"{0}\" is not a color; use the form #rrggbb")]
    BadColor(String),
    #[error("{scheme} {pair} contrast is {ratio:.1}:1; it needs at least {needed:.1}:1")]
    LowContrast {
        scheme: &'static str,
        pair: &'static str,
        ratio: f64,
        needed: f64,
    },
}

/// An opaque color, written `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const BLACK: Rgb = Rgb(0, 0, 0);
    pub const WHITE: Rgb = Rgb(255, 255, 255);

    /// Parses `#rrggbb` (case-insensitive). Nothing else is accepted, so a stored color can be
    /// written into CSS without escaping.
    pub fn parse(text: &str) -> Result<Rgb, BrandingError> {
        let bad = || BrandingError::BadColor(text.chars().take(16).collect());
        let digits = text.strip_prefix('#').ok_or_else(bad)?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let part = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).map_err(|_| bad());
        Ok(Rgb(part(0)?, part(2)?, part(4)?))
    }

    /// WCAG relative luminance.
    pub fn luminance(self) -> f64 {
        fn channel(value: u8) -> f64 {
            let c = f64::from(value) / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(self.0) + 0.7152 * channel(self.1) + 0.0722 * channel(self.2)
    }

    /// WCAG contrast ratio between two colors, from 1 to 21.
    pub fn contrast(self, other: Rgb) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        let (light, dark) = if a > b { (a, b) } else { (b, a) };
        (light + 0.05) / (dark + 0.05)
    }

    /// Black or white, whichever reads better on this color.
    pub fn readable_on(self) -> Rgb {
        if self.contrast(Rgb::WHITE) >= self.contrast(Rgb::BLACK) {
            Rgb::WHITE
        } else {
            Rgb::BLACK
        }
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Rgb::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// The four colors a company chooses for one color scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Palette {
    /// Buttons, links, the selected state, and the focus ring.
    pub accent: Rgb,
    /// The side rail.
    pub sidebar: Rgb,
    /// The page behind messages and dialogs.
    pub surface: Rgb,
    /// Body text on the surface.
    pub text: Rgb,
}

impl Palette {
    /// The Soft Signal brand (D26), light.
    pub const SOFT_SIGNAL_LIGHT: Palette = Palette {
        accent: Rgb(0x18, 0x3f, 0x35),
        sidebar: Rgb(0xf5, 0xf1, 0xe7),
        surface: Rgb(0xff, 0xfd, 0xfa),
        text: Rgb(0x18, 0x3f, 0x35),
    };
    /// The Soft Signal brand (D26), dark.
    pub const SOFT_SIGNAL_DARK: Palette = Palette {
        accent: Rgb(0xa9, 0xc3, 0xa0),
        sidebar: Rgb(0x14, 0x2b, 0x24),
        surface: Rgb(0x1f, 0x3a, 0x31),
        text: Rgb(0xf5, 0xf1, 0xe7),
    };

    fn check(&self, scheme: &'static str) -> Result<(), BrandingError> {
        let pairs = [
            (
                "text on surface",
                self.text,
                self.surface,
                MIN_TEXT_CONTRAST,
            ),
            (
                "accent on surface",
                self.accent,
                self.surface,
                MIN_ACCENT_CONTRAST,
            ),
        ];
        for (pair, a, b, needed) in pairs {
            let ratio = a.contrast(b);
            if ratio < needed {
                return Err(BrandingError::LowContrast {
                    scheme,
                    pair,
                    ratio,
                    needed,
                });
            }
        }
        Ok(())
    }

    /// The CSS custom properties for this palette. Derived shades mix the four colors, so the
    /// brand stays coherent whatever is chosen.
    fn declarations(&self, scheme: &str) -> String {
        let Palette {
            accent,
            sidebar,
            surface,
            text,
        } = *self;
        let side_text = sidebar.readable_on();
        let mix = |a: Rgb, pct: u8, b: Rgb| format!("color-mix(in srgb, {a} {pct}%, {b})");
        let vars = [
            ("sidebar", sidebar.to_string()),
            ("sidebar-text", side_text.to_string()),
            ("sidebar-muted", mix(side_text, 72, sidebar)),
            ("sidebar-hover", mix(side_text, 9, sidebar)),
            ("sidebar-selected", mix(side_text, 16, sidebar)),
            ("surface", surface.to_string()),
            ("raised", mix(text, 3, surface)),
            ("hover", mix(text, 8, surface)),
            ("border", mix(text, 16, surface)),
            ("border-strong", mix(text, 48, surface)),
            ("text", text.to_string()),
            ("muted", mix(text, 70, surface)),
            ("code", mix(text, 8, surface)),
            ("quote", mix(text, 48, surface)),
            ("accent", accent.to_string()),
            ("accent-surface", mix(accent, 14, surface)),
            ("accent-hover", mix(accent, 86, text)),
            ("on-accent", accent.readable_on().to_string()),
            ("mention", mix(accent, 14, surface)),
            ("mention-me", mix(accent, 32, surface)),
            ("focus", accent.to_string()),
        ];
        let mut out = String::new();
        for (name, value) in vars {
            out.push_str(&format!("--{name}:{value};"));
        }
        out.push_str(&format!("color-scheme:{scheme};"));
        out
    }
}

/// Which color scheme the workspace shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    /// Follow the person's system setting.
    #[default]
    Auto,
    Light,
    Dark,
}

impl Scheme {
    /// The value for `data-scheme` on the page root, or `None` to follow the system.
    pub fn forced(self) -> Option<&'static str> {
        match self {
            Scheme::Auto => None,
            Scheme::Light => Some("light"),
            Scheme::Dark => Some("dark"),
        }
    }
}

/// Corner roundness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Radius {
    Sharp,
    #[default]
    Soft,
    Round,
}

impl Radius {
    /// `(radius, radius-small)` in pixels.
    pub fn pixels(self) -> (u8, u8) {
        match self {
            Radius::Sharp => (2, 2),
            Radius::Soft => (8, 5),
            Radius::Round => (14, 9),
        }
    }
}

/// The two images a workspace can set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogoKind {
    /// A square icon: the workspace tile and the browser tab icon.
    Mark,
    /// A wide logo that replaces the workspace name in the side rail.
    Wordmark,
}

impl LogoKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LogoKind::Mark => "mark",
            LogoKind::Wordmark => "wordmark",
        }
    }

    pub fn parse(text: &str) -> Option<LogoKind> {
        match text {
            "mark" => Some(LogoKind::Mark),
            "wordmark" => Some(LogoKind::Wordmark),
            _ => None,
        }
    }
}

/// A workspace's branding. The default is the Soft Signal look, and a default value changes
/// nothing about how the client renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceBranding {
    #[serde(default = "light_default")]
    pub light: Palette,
    #[serde(default = "dark_default")]
    pub dark: Palette,
    #[serde(default)]
    pub scheme: Scheme,
    #[serde(default)]
    pub radius: Radius,
    /// Show the branding on the sign-in screen, before anyone has signed in. Off by default: a
    /// stranger learns nothing about the workspace (D29).
    #[serde(default)]
    pub show_on_sign_in: bool,
    /// 0 for no mark, otherwise a number that changes whenever the image does. Set by the server
    /// when a logo is uploaded; a client's value is ignored.
    #[serde(default)]
    pub mark_version: u32,
    /// As `mark_version`, for the wordmark.
    #[serde(default)]
    pub wordmark_version: u32,
}

fn light_default() -> Palette {
    Palette::SOFT_SIGNAL_LIGHT
}

fn dark_default() -> Palette {
    Palette::SOFT_SIGNAL_DARK
}

impl Default for WorkspaceBranding {
    fn default() -> Self {
        WorkspaceBranding {
            light: Palette::SOFT_SIGNAL_LIGHT,
            dark: Palette::SOFT_SIGNAL_DARK,
            scheme: Scheme::Auto,
            radius: Radius::Soft,
            show_on_sign_in: false,
            mark_version: 0,
            wordmark_version: 0,
        }
    }
}

impl WorkspaceBranding {
    /// Whether the look is the built-in one. Logos and the sign-in toggle are not part of the look.
    pub fn is_default_look(&self) -> bool {
        let base = WorkspaceBranding::default();
        self.light == base.light
            && self.dark == base.dark
            && self.scheme == base.scheme
            && self.radius == base.radius
    }

    /// Checks both palettes, so switching scheme later cannot produce unreadable text.
    pub fn validate(&self) -> Result<(), BrandingError> {
        self.light.check("light")?;
        self.dark.check("dark")
    }

    /// The logo version for `kind`.
    pub fn logo_version(&self, kind: LogoKind) -> u32 {
        match kind {
            LogoKind::Mark => self.mark_version,
            LogoKind::Wordmark => self.wordmark_version,
        }
    }

    /// The stylesheet that applies this branding on top of the built-in one, or an empty string
    /// for the built-in look. Every value comes from a validated color or a fixed set, so it needs
    /// no escaping. The page root's `data-scheme` ([`Scheme::forced`]) picks a forced scheme.
    pub fn css(&self) -> String {
        if self.is_default_look() {
            return String::new();
        }
        let (radius, small) = self.radius.pixels();
        let dark = self.dark.declarations("dark");
        format!(
            ":root{{{light}--radius:{radius}px;--radius-small:{small}px}}\
             :root[data-scheme=\"dark\"]{{{dark}}}\
             @media (prefers-color-scheme:dark){{:root:not([data-scheme=\"light\"]){{{dark}}}}}",
            light = self.light.declarations("light"),
        )
    }
}

/// A named starting point in the settings screen.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub name: &'static str,
    pub branding: WorkspaceBranding,
}

const fn palette(accent: u32, sidebar: u32, surface: u32, text: u32) -> Palette {
    const fn rgb(v: u32) -> Rgb {
        Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
    Palette {
        accent: rgb(accent),
        sidebar: rgb(sidebar),
        surface: rgb(surface),
        text: rgb(text),
    }
}

const fn preset(name: &'static str, light: Palette, dark: Palette, scheme: Scheme) -> Preset {
    Preset {
        name,
        branding: WorkspaceBranding {
            light,
            dark,
            scheme,
            radius: Radius::Soft,
            show_on_sign_in: false,
            mark_version: 0,
            wordmark_version: 0,
        },
    }
}

/// The presets offered. Applying one replaces the look and keeps the logos.
pub const PRESETS: [Preset; 4] = [
    preset(
        "Soft Signal",
        Palette::SOFT_SIGNAL_LIGHT,
        Palette::SOFT_SIGNAL_DARK,
        Scheme::Auto,
    ),
    preset(
        "Slate",
        palette(0x2f5fd0, 0x1f2937, 0xffffff, 0x1f2937),
        palette(0x7aa2f7, 0x111827, 0x1a2231, 0xe5e9f0),
        Scheme::Auto,
    ),
    preset(
        "Midnight",
        palette(0x0e7c6b, 0x0b1218, 0xf7fafa, 0x0b1218),
        palette(0x3fd0b4, 0x0a1118, 0x0c141c, 0xe6edf3),
        Scheme::Dark,
    ),
    preset(
        "Ink",
        palette(0x111111, 0xf2f2f0, 0xffffff, 0x111111),
        palette(0xf2f2f0, 0x0d0d0d, 0x161616, 0xf2f2f0),
        Scheme::Light,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_six_digit_hex() {
        assert_eq!(Rgb::parse("#183F35"), Ok(Rgb(0x18, 0x3f, 0x35)));
        for bad in [
            "",
            "#fff",
            "183f35",
            "#12345g",
            "#1234567",
            "red",
            "#12 456",
            "#\u{e9}12345",
        ] {
            assert!(Rgb::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn colors_round_trip_through_json() {
        let json = serde_json::to_string(&Palette::SOFT_SIGNAL_LIGHT).unwrap();
        assert!(json.contains("\"#183f35\""), "{json}");
        assert_eq!(
            serde_json::from_str::<Palette>(&json).unwrap(),
            Palette::SOFT_SIGNAL_LIGHT
        );
        assert!(
            serde_json::from_str::<Palette>(
                r##"{"accent":"x","sidebar":"#000000","surface":"#ffffff","text":"#000000"}"##
            )
            .is_err()
        );
    }

    #[test]
    fn contrast_matches_known_values() {
        assert!((Rgb::BLACK.contrast(Rgb::WHITE) - 21.0).abs() < 1e-9);
        assert!((Rgb::WHITE.contrast(Rgb::WHITE) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn readable_on_picks_the_better_of_black_and_white() {
        assert_eq!(Rgb(0x10, 0x20, 0x30).readable_on(), Rgb::WHITE);
        assert_eq!(Rgb(0xf0, 0xf0, 0xe0).readable_on(), Rgb::BLACK);
        // Worst case, a mid gray, still reaches AA.
        for v in 0..=255u8 {
            let c = Rgb(v, v, v);
            assert!(c.contrast(c.readable_on()) >= 4.5, "{v}");
        }
    }

    #[test]
    fn default_branding_is_valid_and_renders_nothing() {
        let branding = WorkspaceBranding::default();
        assert_eq!(branding.validate(), Ok(()));
        assert!(branding.is_default_look());
        assert_eq!(branding.css(), "");
        // Logos and the sign-in toggle are not part of the look.
        let with_logo = WorkspaceBranding {
            mark_version: 3,
            show_on_sign_in: true,
            ..branding
        };
        assert_eq!(with_logo.css(), "");
    }

    #[test]
    fn every_preset_passes_validation() {
        for preset in PRESETS {
            assert_eq!(preset.branding.validate(), Ok(()), "{}", preset.name);
        }
    }

    #[test]
    fn low_contrast_names_the_pair() {
        let mut branding = WorkspaceBranding::default();
        branding.light.text = Rgb(0xee, 0xee, 0xee);
        let message = branding.validate().unwrap_err().to_string();
        assert!(message.contains("light text on surface"), "{message}");
        let mut branding = WorkspaceBranding::default();
        branding.dark.accent = branding.dark.surface;
        let message = branding.validate().unwrap_err().to_string();
        assert!(message.contains("dark accent on surface"), "{message}");
    }

    #[test]
    fn css_has_both_schemes_and_the_radius() {
        let branding = PRESETS[2].branding;
        let css = branding.css();
        assert!(css.starts_with(":root{--sidebar:#0b1218;"), "{css}");
        assert!(css.contains("--accent:#0e7c6b;"));
        assert!(css.contains(":root[data-scheme=\"dark\"]{--sidebar:#0a1118;"));
        assert!(
            css.contains("@media (prefers-color-scheme:dark){:root:not([data-scheme=\"light\"]){")
        );
        assert!(css.contains("--radius:8px;--radius-small:5px"));
        assert!(!css.contains('<') && !css.contains("url("));
    }

    #[test]
    fn missing_fields_take_the_default() {
        let branding: WorkspaceBranding = serde_json::from_str("{}").unwrap();
        assert_eq!(branding, WorkspaceBranding::default());
        let branding: WorkspaceBranding = serde_json::from_str(r#"{"scheme":"dark"}"#).unwrap();
        assert_eq!(branding.scheme, Scheme::Dark);
        assert_eq!(branding.scheme.forced(), Some("dark"));
    }

    #[test]
    fn logo_kinds_parse() {
        for kind in [LogoKind::Mark, LogoKind::Wordmark] {
            assert_eq!(LogoKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(LogoKind::parse("icon"), None);
    }
}
