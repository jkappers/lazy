//! The workspace settings dialog (D53): the name and rules, and the workspace's look. Only people
//! who can manage the workspace are offered it. The form is drawn once when the dialog opens (what
//! is typed stays); what changes while it is open goes in `#dlg-status` and `#brand-logos`.

use lazy_client_core::{ActionKind, ClientCore};
use lazy_domain::branding::{LogoKind, PRESETS, Palette, Radius, Rgb, Scheme, WorkspaceBranding};
use lazy_domain::workspace::{ChannelCreationPolicy, RegistrationPolicy};

use super::SettingsPage;
use super::dialogs::action_status;
use super::html::{esc, push};

/// The four colors a palette has, in the order the form shows them: `(field, label)`.
const COLORS: [(&str, &str); 4] = [
    ("accent", "Accent"),
    ("sidebar", "Side rail"),
    ("surface", "Page"),
    ("text", "Text"),
];

fn palette_field(palette: &Palette, name: &str) -> Rgb {
    match name {
        "accent" => palette.accent,
        "sidebar" => palette.sidebar,
        "surface" => palette.surface,
        _ => palette.text,
    }
}

fn select(name: &str, label: &str, options: &[(&str, &str)], current: &str) -> String {
    let mut out = format!("<label>{}<select name=\"{name}\">", esc(label));
    for (value, text) in options {
        push!(
            out,
            "<option value=\"{value}\"{}>{}</option>",
            if *value == current { " selected" } else { "" },
            esc(text)
        );
    }
    out.push_str("</select></label>");
    out
}

fn colors(scheme: &str, label: &str, palette: &Palette) -> String {
    let mut out = format!("<fieldset class=\"colors\"><legend>{}</legend>", esc(label));
    for (field, name) in COLORS {
        let value = palette_field(palette, field);
        push!(
            out,
            "<div class=\"color\"><label>{name}<input type=\"color\" name=\"{scheme}.{field}\" value=\"{value}\"></label><input type=\"text\" class=\"hex\" data-for=\"{scheme}.{field}\" value=\"{value}\" maxlength=\"7\" spellcheck=\"false\" autocomplete=\"off\" aria-label=\"{name}, {label}, hex\"></div>",
            name = esc(name),
            label = esc(&label.to_lowercase()),
        );
    }
    out.push_str("</fieldset>");
    out
}

fn tabs(page: SettingsPage) -> String {
    let tab = |this: SettingsPage, label: &str| {
        format!(
            "<button type=\"button\" role=\"tab\" aria-selected=\"{0}\" class=\"tab{1}\" data-action=\"settings\" data-page=\"{2}\">{3}</button>",
            this == page,
            if this == page { " on" } else { "" },
            this.id(),
            esc(label)
        )
    };
    format!(
        "<div class=\"tabs\" role=\"tablist\">{}{}</div>",
        tab(SettingsPage::General, "General"),
        tab(SettingsPage::Branding, "Branding")
    )
}

/// The dialog's frame and the open page's form.
pub(crate) fn shell(core: &ClientCore, page: SettingsPage) -> String {
    let mut out = tabs(page);
    match page {
        SettingsPage::General => {
            let name = core
                .workspace_rail()
                .into_iter()
                .find(|item| item.active)
                .map(|item| item.name)
                .unwrap_or_default();
            let settings = core.workspace_settings();
            let registration = match settings.registration {
                RegistrationPolicy::Open => "open",
                RegistrationPolicy::InviteOnly => "invite_only",
            };
            let creation = match settings.channel_creation {
                ChannelCreationPolicy::Everyone => "everyone",
                ChannelCreationPolicy::AdminsOnly => "admins_only",
            };
            push!(
                out,
                "<form id=\"settings-form\" class=\"stack\"><label>Workspace name<input name=\"name\" value=\"{}\" required maxlength=\"64\" autocomplete=\"off\"></label>{}{}<div id=\"dlg-status\" class=\"form-status\" role=\"status\"></div><div class=\"dlg-buttons\"><button type=\"submit\" class=\"primary\">Save</button></div></form>",
                esc(&name),
                select(
                    "registration",
                    "Who can join by signing up",
                    &[
                        ("open", "Anyone who can reach this server"),
                        ("invite_only", "Only people with an invitation"),
                    ],
                    registration
                ),
                select(
                    "channel_creation",
                    "Who can create channels",
                    &[
                        ("everyone", "Everyone"),
                        ("admins_only", "Only admins and owners")
                    ],
                    creation
                ),
            );
        }
        SettingsPage::Branding => {
            let branding = core.workspace_branding().unwrap_or_default();
            push!(
                out,
                "<p class=\"field-hint\">Make Lazy look like your company's own app. People see this in the web client; changes show to everyone in the workspace as soon as you save.</p><div id=\"brand-logos\" class=\"brand-logos\">{}</div>",
                logos(core)
            );
            out.push_str(
                "<form id=\"branding-form\" class=\"stack\"><div class=\"field-label\">Start from</div><div class=\"presets\" role=\"group\" aria-label=\"Start from a preset\">",
            );
            for (index, preset) in PRESETS.iter().enumerate() {
                let light = preset.branding.light;
                let dark = preset.branding.dark;
                push!(
                    out,
                    "<button type=\"button\" class=\"preset\" data-action=\"brand-preset\" data-index=\"{index}\"><span class=\"swatch\" data-colors=\"{},{},{}\"></span><span>{}</span></button>",
                    light.sidebar,
                    light.accent,
                    dark.sidebar,
                    esc(preset.name)
                );
            }
            out.push_str("</div><div class=\"brand-colors\">");
            out.push_str(&colors("light", "Light", &branding.light));
            out.push_str(&colors("dark", "Dark", &branding.dark));
            out.push_str("</div><div class=\"row2\">");
            out.push_str(&select(
                "scheme",
                "Color scheme",
                &[
                    ("auto", "Follow the person's system"),
                    ("light", "Always light"),
                    ("dark", "Always dark"),
                ],
                match branding.scheme {
                    Scheme::Auto => "auto",
                    Scheme::Light => "light",
                    Scheme::Dark => "dark",
                },
            ));
            out.push_str(&select(
                "radius",
                "Corners",
                &[("sharp", "Sharp"), ("soft", "Soft"), ("round", "Round")],
                match branding.radius {
                    Radius::Sharp => "sharp",
                    Radius::Soft => "soft",
                    Radius::Round => "round",
                },
            ));
            push!(
                out,
                "</div><label class=\"check\"><input type=\"checkbox\" name=\"show_on_sign_in\"{}> Show this look on the sign-in screen, before anyone signs in</label><div id=\"dlg-status\" class=\"form-status\" role=\"status\"></div><div class=\"dlg-buttons\"><button type=\"button\" data-action=\"brand-reset\">Reset to default</button><button type=\"button\" data-action=\"brand-export\" title=\"Save this look as branding.json, to seed a server from\">Download</button><button type=\"button\" data-action=\"brand-import\">Load from file…</button><button type=\"submit\" class=\"primary\">Save look</button></div></form>",
                if branding.show_on_sign_in {
                    " checked"
                } else {
                    ""
                }
            );
        }
    }
    out
}

/// The two logo slots with what is set now; redrawn as uploads finish.
pub(crate) fn logos(core: &ClientCore) -> String {
    let Some(workspace) = core.primary_workspace_id() else {
        return String::new();
    };
    let branding = core.workspace_branding().unwrap_or_default();
    let mut out = String::new();
    for (kind, title, hint) in [
        (
            LogoKind::Mark,
            "Icon",
            "Square, at least 132 px. Shown for the workspace and in the browser tab.",
        ),
        (
            LogoKind::Wordmark,
            "Wordmark",
            "Wide logo, up to 512 × 64 px. Replaces the name at the top of the side rail.",
        ),
    ] {
        let version = branding.logo_version(kind);
        let preview = if version == 0 {
            "<span class=\"logo-empty\">None</span>".to_owned()
        } else {
            format!(
                "<img class=\"logo-preview {}\" src=\"{}\" alt=\"\">",
                kind.as_str(),
                lazy_protocol::paths::workspace_logo(workspace, kind, version)
            )
        };
        push!(
            out,
            "<div class=\"logo-slot\"><div class=\"logo-box {0}\">{preview}</div><div><div class=\"field-label\">{1}</div><div class=\"field-hint\">{2}</div><div class=\"logo-buttons\"><button type=\"button\" data-action=\"logo-pick\" data-kind=\"{0}\">{3}</button>{4}</div></div></div>",
            kind.as_str(),
            esc(title),
            esc(hint),
            if version == 0 {
                "Choose image…"
            } else {
                "Replace…"
            },
            if version == 0 {
                String::new()
            } else {
                format!(
                    "<button type=\"button\" data-action=\"logo-remove\" data-kind=\"{}\">Remove</button>",
                    kind.as_str()
                )
            }
        );
    }
    out
}

/// What the dialog says under its form.
pub(crate) fn status(core: &ClientCore) -> String {
    action_status(core, ActionKind::UpdateWorkspace)
}

/// The look a form describes, on top of `base` (which keeps the logos). `get` reads a field by
/// name: `light.accent` and the other seven colors, `scheme`, `radius`, and `show_on_sign_in`
/// (`"true"` or `"false"`). A field that is missing keeps `base`'s value; one that is not valid is
/// an error the person can read.
pub(crate) fn branding_from_form(
    base: WorkspaceBranding,
    get: &dyn Fn(&str) -> Option<String>,
) -> Result<WorkspaceBranding, String> {
    let mut branding = base;
    for (scheme, palette) in [("light", &mut branding.light), ("dark", &mut branding.dark)] {
        for (field, label) in COLORS {
            let Some(text) = get(&format!("{scheme}.{field}")) else {
                continue;
            };
            let color = Rgb::parse(text.trim())
                .map_err(|_| format!("{label} ({scheme}) is not a color. Use the form #rrggbb."))?;
            match field {
                "accent" => palette.accent = color,
                "sidebar" => palette.sidebar = color,
                "surface" => palette.surface = color,
                _ => palette.text = color,
            }
        }
    }
    if let Some(text) = get("scheme") {
        branding.scheme = match text.as_str() {
            "light" => Scheme::Light,
            "dark" => Scheme::Dark,
            _ => Scheme::Auto,
        };
    }
    if let Some(text) = get("radius") {
        branding.radius = match text.as_str() {
            "sharp" => Radius::Sharp,
            "round" => Radius::Round,
            _ => Radius::Soft,
        };
    }
    if let Some(text) = get("show_on_sign_in") {
        branding.show_on_sign_in = text == "true";
    }
    branding.validate().map_err(|why| why.to_string())?;
    Ok(branding)
}

/// The workspace rules a settings form describes.
pub(crate) fn settings_from_form(
    get: &dyn Fn(&str) -> Option<String>,
) -> lazy_domain::workspace::WorkspaceSettings {
    lazy_domain::workspace::WorkspaceSettings {
        registration: match get("registration").as_deref() {
            Some("invite_only") => RegistrationPolicy::InviteOnly,
            _ => RegistrationPolicy::Open,
        },
        channel_creation: match get("channel_creation").as_deref() {
            Some("admins_only") => ChannelCreationPolicy::AdminsOnly,
            _ => ChannelCreationPolicy::Everyone,
        },
    }
}

/// The text of a branding file (D54): the look as a `branding.json` a deployment can seed from
/// (`LAZY_BRAND_DIR`). The logos are separate images, so their versions are left out.
pub fn branding_file(branding: WorkspaceBranding) -> String {
    let portable = WorkspaceBranding {
        mark_version: 0,
        wordmark_version: 0,
        ..branding
    };
    let mut text = serde_json::to_string_pretty(&portable).unwrap_or_default();
    text.push('\n');
    text
}

/// A look from the text of a branding file, or why it cannot be used.
pub fn branding_from_file(text: &str) -> Result<WorkspaceBranding, String> {
    let branding: WorkspaceBranding = serde_json::from_str(text)
        .map_err(|_| "That file is not a Lazy branding file.".to_owned())?;
    branding.validate().map_err(|why| why.to_string())?;
    Ok(branding)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::testing::world;

    fn fields(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn a_branding_file_round_trips_without_the_logo_versions() {
        let mut look = lazy_domain::branding::PRESETS[2].branding;
        look.mark_version = 3;
        look.show_on_sign_in = true;
        let text = branding_file(look);
        let back = branding_from_file(&text).expect("our own file");
        assert_eq!((back.mark_version, back.wordmark_version), (0, 0));
        assert_eq!(
            back,
            WorkspaceBranding {
                mark_version: 0,
                ..look
            }
        );
        // The text is what the server seeds from.
        assert!(serde_json::from_str::<WorkspaceBranding>(&text).is_ok());
    }

    #[test]
    fn a_file_that_is_not_a_look_or_not_readable_is_refused_with_a_reason() {
        assert!(branding_from_file("not json").is_err());
        assert!(branding_from_file(r#"{"scheme": 7}"#).is_err());
        let mut unreadable = WorkspaceBranding::default();
        unreadable.light.text = unreadable.light.surface;
        let why = branding_from_file(&branding_file(unreadable)).unwrap_err();
        assert!(!why.is_empty());
        // A file with only some fields is fine: the rest is the default look.
        assert_eq!(
            branding_from_file(r#"{"radius": "sharp"}"#).unwrap().radius,
            lazy_domain::branding::Radius::Sharp
        );
    }

    #[test]
    fn a_form_becomes_a_look_and_keeps_the_logos() {
        let base = WorkspaceBranding {
            mark_version: 4,
            ..Default::default()
        };
        let got = branding_from_form(
            base,
            &fields(&[
                ("light.accent", "#0E7C6B"),
                ("scheme", "dark"),
                ("radius", "round"),
                ("show_on_sign_in", "true"),
            ]),
        )
        .unwrap();
        assert_eq!(got.light.accent, Rgb(0x0e, 0x7c, 0x6b));
        assert_eq!(got.light.sidebar, base.light.sidebar);
        assert_eq!((got.scheme, got.radius), (Scheme::Dark, Radius::Round));
        assert!(got.show_on_sign_in);
        assert_eq!(got.mark_version, 4);
    }

    #[test]
    fn a_bad_color_or_unreadable_pair_says_what_is_wrong() {
        let base = WorkspaceBranding::default();
        let error = branding_from_form(base, &fields(&[("dark.sidebar", "teal")])).unwrap_err();
        assert!(error.contains("Side rail (dark)"), "{error}");
        let error = branding_from_form(base, &fields(&[("light.text", "#fdfdfd")])).unwrap_err();
        assert!(error.contains("light text on surface"), "{error}");
    }

    #[test]
    fn rules_are_read_from_their_selects() {
        let got = settings_from_form(&fields(&[
            ("registration", "invite_only"),
            ("channel_creation", "admins_only"),
        ]));
        assert_eq!(got.registration, RegistrationPolicy::InviteOnly);
        assert_eq!(got.channel_creation, ChannelCreationPolicy::AdminsOnly);
    }

    #[test]
    fn the_branding_page_has_every_color_and_the_logo_slots() {
        let w = world();
        let html = shell(&w.core, SettingsPage::Branding);
        for scheme in ["light", "dark"] {
            for (field, _) in COLORS {
                assert!(
                    html.contains(&format!("name=\"{scheme}.{field}\"")),
                    "{scheme}.{field}"
                );
            }
        }
        for preset in PRESETS {
            assert!(html.contains(preset.name));
        }
        assert!(html.contains("id=\"branding-form\""));
        assert!(html.contains("data-action=\"logo-pick\" data-kind=\"mark\""));
        assert!(html.contains("data-action=\"logo-pick\" data-kind=\"wordmark\""));
        assert!(!html.contains("logo-remove"), "nothing to remove yet");
    }

    #[test]
    fn no_page_carries_an_inline_style() {
        // The page's content security policy refuses `style` attributes and `<style>` elements.
        let w = world();
        for page in [SettingsPage::General, SettingsPage::Branding] {
            let html = shell(&w.core, page);
            assert!(
                !html.contains(" style=") && !html.contains("<style"),
                "{html}"
            );
        }
    }

    #[test]
    fn the_general_page_shows_the_current_rules() {
        let w = world();
        let html = shell(&w.core, SettingsPage::General);
        assert!(html.contains("id=\"settings-form\""));
        assert!(html.contains("<option value=\"open\" selected>"));
        assert!(html.contains("<option value=\"everyone\" selected>"));
    }
}
