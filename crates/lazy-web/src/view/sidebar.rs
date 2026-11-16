//! The sidebar: the workspace, its conversations with what is unread, and the person signed in.

use lazy_client_core::ClientCore;
use lazy_domain::{ChannelVisibility, ConversationId, ConversationKind};

use super::html::{count, esc, push};
use super::icons::icon;
use super::{Menu, Ui, avatar, direct_partner, presence_dot};

/// What names the workspace at the top of the side rail: its wordmark if it has one, otherwise
/// its name, with its icon in front if it has one (D53). The name stays as the image's text, so a
/// screen reader and a failed image both still say it.
fn workspace_title(
    core: &ClientCore,
    workspace: Option<lazy_domain::WorkspaceId>,
    name: &str,
) -> String {
    use lazy_domain::branding::LogoKind;
    let branding = core.workspace_branding().unwrap_or_default();
    let Some(workspace) = workspace else {
        return format!("<span class=\"ws-name\">{}</span>", esc(name));
    };
    let image = |kind: LogoKind, class: &str, alt: &str| {
        format!(
            "<img class=\"{class}\" src=\"{}\" alt=\"{}\">",
            lazy_protocol::paths::workspace_logo(workspace, kind, branding.logo_version(kind)),
            esc(alt)
        )
    };
    if branding.wordmark_version > 0 {
        return image(LogoKind::Wordmark, "ws-wordmark", name);
    }
    let mark = if branding.mark_version > 0 {
        image(LogoKind::Mark, "ws-mark", "")
    } else {
        String::new()
    };
    format!("{mark}<span class=\"ws-name\">{}</span>", esc(name))
}

pub(crate) fn sidebar(core: &ClientCore, ui: &Ui) -> String {
    let mut out = String::new();
    let rail = core.workspace_rail();
    let active = rail.iter().find(|item| item.active);
    let others_need_attention = rail
        .iter()
        .any(|item| !item.active && (item.attention > 0 || item.unread));
    let name = active.map(|item| item.name.as_str()).unwrap_or("Lazy");
    push!(
        out,
        "<div class=\"sb-head\"><button type=\"button\" class=\"ws\" data-action=\"workspace-menu\" aria-haspopup=\"menu\" aria-expanded=\"{}\">{}{}<span class=\"caret\">{}</span></button></div>",
        ui.menu == Some(Menu::Workspace),
        workspace_title(core, active.map(|item| item.id), name),
        if others_need_attention {
            "<span class=\"dot unread\" title=\"Another workspace has unread messages\"></span>"
        } else {
            ""
        },
        icon("caret")
    );
    push!(
        out,
        "<div class=\"sb-tools\"><button type=\"button\" class=\"tool\" data-action=\"open-switcher\" title=\"Jump to ({})\">{} <span class=\"tool-label\">Jump to…</span><kbd class=\"kbd\" aria-hidden=\"true\">{}</kbd></button><button type=\"button\" class=\"tool\" data-action=\"open-search\" title=\"Search messages\" aria-label=\"Search messages\">{}</button></div>",
        super::jump_key_plain(),
        icon("jump"),
        super::jump_key_kbd(),
        icon("search")
    );
    out.push_str("<div class=\"sb-scroll\">");
    out.push_str(&super::wiki::sidebar_section(core, ui));
    let sidebar = core.sidebar();
    // While the wiki is showing, no conversation is the open one.
    let selected = core.selected_conversation().filter(|_| ui.wiki.is_none());
    section(
        &mut out,
        core,
        "Starred",
        &sidebar.favorites,
        selected,
        None,
        "Star a conversation to keep it here.",
    );
    section(
        &mut out,
        core,
        "Channels",
        &sidebar.channels,
        selected,
        Some(("browse", "Browse or create channels")),
        "No channels yet. Browse to join one.",
    );
    section(
        &mut out,
        core,
        "Direct messages",
        &sidebar.direct_and_group,
        selected,
        Some(("new-message", "New message")),
        "No messages yet. Start one.",
    );
    out.push_str("</div>");
    if let Some(me) = core.me() {
        push!(
            out,
            "<div class=\"sb-me\"><button type=\"button\" class=\"me\" data-action=\"account-menu\" aria-haspopup=\"menu\" aria-expanded=\"{}\" title=\"Your profile, password, and signing out\">{}<span class=\"me-name\">{}</span><span class=\"caret\">{}</span></button></div>",
            ui.menu == Some(Menu::Account),
            avatar(core, me.id, "small"),
            esc(me.display_name.as_str()),
            icon("caret")
        );
    }
    out
}

fn section(
    out: &mut String,
    core: &ClientCore,
    title: &str,
    ids: &[ConversationId],
    selected: Option<ConversationId>,
    add: Option<(&str, &str)>,
    empty: &str,
) {
    push!(
        out,
        "<section class=\"sb-section\" aria-label=\"{0}\"><div class=\"sb-title\"><h2>{0}</h2>",
        esc(title)
    );
    if let Some((action, label)) = add {
        push!(
            out,
            "<button type=\"button\" class=\"icon add\" data-action=\"{action}\" title=\"{0}\" aria-label=\"{0}\">{1}</button>",
            esc(label),
            icon("plus")
        );
    }
    out.push_str("</div><ul>");
    for id in ids {
        item(out, core, *id, selected == Some(*id));
    }
    if ids.is_empty() {
        push!(out, "<li class=\"sb-empty\">{}</li>", esc(empty));
    }
    out.push_str("</ul></section>");
}

fn item(out: &mut String, core: &ClientCore, id: ConversationId, active: bool) {
    let Some(conversation) = core.conversation(id) else {
        return;
    };
    let state = core.user_state(id);
    let unread = state.is_some_and(|s| s.unread_count > 0);
    let mentions = state.map_or(0, |s| s.mention_count);
    let title = core.conversation_title(id);
    let mut classes = vec!["conv"];
    if active {
        classes.push("active");
    }
    if unread {
        classes.push("unread");
    }
    if conversation.archived {
        classes.push("archived");
    }
    let icon = match conversation.kind {
        ConversationKind::Channel => match conversation.visibility {
            ChannelVisibility::Private => format!("<span class=\"glyph\">{}</span>", icon("lock")),
            ChannelVisibility::Public => format!("<span class=\"glyph\">{}</span>", icon("hash")),
        },
        ConversationKind::Direct => {
            let partner = direct_partner(core, id);
            match partner {
                Some(partner) => format!(
                    "<span class=\"face\">{}{}</span>",
                    avatar(core, partner, "tiny"),
                    presence_dot(core, partner)
                ),
                None => "<span class=\"glyph\">@</span>".to_owned(),
            }
        }
        ConversationKind::Group => format!(
            "<span class=\"glyph group\" aria-hidden=\"true\">{}</span>",
            conversation.participants.len().saturating_sub(1)
        ),
    };
    let classes = classes.join(" ");
    let current = if active { " aria-current=\"page\"" } else { "" };
    let title = esc(&title);
    push!(
        out,
        "<li><button type=\"button\" class=\"{classes}\" data-action=\"select\" data-conv=\"{id}\" title=\"{title}\"{current}>{icon}<span class=\"conv-name\">{title}</span>"
    );
    if conversation.drop_in.is_some() {
        out.push_str("<span class=\"live-mark\" title=\"A drop-in is going on\">Live</span>");
    }
    if mentions > 0 {
        push!(
            out,
            "<span class=\"badge\" aria-label=\"{mentions} mentions\">{}</span>",
            count(mentions)
        );
    }
    if unread {
        out.push_str("<span class=\"sr-only\">, unread</span>");
    }
    out.push_str("</button></li>");
}

/// The workspace menu: the other workspaces.
pub(crate) fn workspace_menu(core: &ClientCore) -> String {
    let mut out = String::from("<div class=\"menu\" role=\"menu\">");
    for item in core.workspace_rail() {
        push!(
            out,
            "<button type=\"button\" role=\"menuitem\" class=\"{}\" data-action=\"switch-workspace\" data-id=\"{}\">{}{}</button>",
            if item.active { "active" } else { "" },
            item.id,
            format!("<span class=\"menu-text\">{}</span>", esc(&item.name)),
            if item.attention > 0 {
                format!("<span class=\"badge\">{}</span>", count(item.attention))
            } else if item.unread {
                "<span class=\"dot unread\"></span>".to_owned()
            } else {
                String::new()
            }
        );
    }
    if core.can_manage_workspace() {
        out.push_str("<hr><button type=\"button\" role=\"menuitem\" data-action=\"settings\" data-page=\"general\"><span>Workspace settings…</span><span class=\"muted\">Name, rules, and branding</span></button>");
    }
    out.push_str("</div>");
    out
}

/// The person's own menu: who they are (name and username), then their profile and password,
/// then signing out.
pub(crate) fn account_menu(core: &ClientCore) -> String {
    let mut out = String::from("<div class=\"menu\" role=\"menu\">");
    if let Some(me) = core.me() {
        push!(
            out,
            "<div class=\"menu-who\">{}<span><span class=\"menu-name\">{}</span><span class=\"muted\">@{}</span></span></div><hr>",
            avatar(core, me.id, "small"),
            esc(me.display_name.as_str()),
            esc(me.username.as_str())
        );
    }
    out.push_str("<button type=\"button\" role=\"menuitem\" data-action=\"account\" data-page=\"profile\"><span>Profile…</span><span class=\"muted\">Name and username</span></button>");
    out.push_str("<button type=\"button\" role=\"menuitem\" data-action=\"account\" data-page=\"security\"><span>Password &amp; security…</span><span class=\"muted\">Change your password</span></button>");
    out.push_str("<hr>");
    if super::html::in_shell() {
        out.push_str("<button type=\"button\" role=\"menuitem\" data-action=\"change-server\">Change server…</button>");
    }
    out.push_str("<button type=\"button\" role=\"menuitem\" data-action=\"sign-out\">Sign out</button></div>");
    out
}

/// The open conversation's menu.
pub(crate) fn conversation_menu(core: &ClientCore, id: ConversationId) -> String {
    let mut out = String::from("<div class=\"menu\" role=\"menu\">");
    let favorite = core.user_state(id).is_some_and(|s| s.favorite);
    push!(
        out,
        "<button type=\"button\" role=\"menuitem\" data-action=\"favorite\" data-conv=\"{id}\">{}</button>",
        if favorite { "Unstar" } else { "Star" }
    );
    if core.can_edit_details(id) {
        push!(
            out,
            "<button type=\"button\" role=\"menuitem\" data-action=\"edit-topic\" data-conv=\"{id}\">Edit topic</button>"
        );
    }
    if core.can_rename(id) {
        push!(
            out,
            "<button type=\"button\" role=\"menuitem\" data-action=\"rename\" data-conv=\"{id}\">Rename channel</button>"
        );
    }
    if core.can_leave(id) {
        push!(
            out,
            "<button type=\"button\" role=\"menuitem\" data-action=\"leave\" data-conv=\"{id}\">Leave channel</button>"
        );
    }
    out.push_str("</div>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::testing::world;

    #[test]
    fn the_workspace_menu_offers_settings_to_managers_only() {
        let w = world();
        let html = workspace_menu(&w.core);
        assert_eq!(
            html.contains("data-action=\"settings\""),
            w.core.can_manage_workspace(),
            "{html}"
        );
    }

    #[test]
    fn the_sidebar_names_the_workspace_with_text_until_it_has_a_logo() {
        let w = world();
        let html = sidebar(&w.core, &Ui::default());
        assert!(html.contains("class=\"ws-name\""));
        assert!(!html.contains("ws-wordmark") && !html.contains("ws-mark"));
    }

    #[test]
    fn the_sidebar_lists_channels_and_people() {
        let w = world();
        let html = sidebar(&w.core, &Ui::default());
        assert!(
            html.contains("<span class=\"ws-name\">Lazy</span>"),
            "{html}"
        );
        assert!(html.contains("Channels"));
        assert!(html.contains(&format!("data-conv=\"{}\"", w.general)));
        assert!(html.contains(">general</span>"), "{html}");
        assert!(html.contains(">Bo</span>"), "{html}");
        assert!(html.contains("Ada Lovelace"));
        assert!(
            html.contains("data-action=\"account-menu\""),
            "the name opens a menu"
        );
        let menu = account_menu(&w.core);
        assert!(menu.contains("data-action=\"sign-out\""));
        assert!(
            menu.contains(&format!("@{}", w.me.username.as_str())),
            "{menu}"
        );
        assert!(menu.contains("data-page=\"profile\""));
        assert!(menu.contains("data-page=\"security\""));
    }
}
