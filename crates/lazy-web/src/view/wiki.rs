//! The wiki in the web client (D55, D56): pages in spaces, in place of the conversation.
//!
//! Pure functions from the core and [`Ui`] to HTML, like the rest of [`crate::view`]. The page
//! that is being written is the exception: its title, its body, and the search box are elements
//! [`crate::app`] keeps and never replaces, so what a person types is never redrawn under them.
//! Everything else here can be redrawn at any time.
//!
//! Times in what can hold a half-written reply (the notes) are the time of day, not "3 minutes
//! ago", so redrawing them on the clock does not change the markup.

use lazy_client_core::{
    ClientCore, NotesLoad, OpenPage, PageLoad, PageUploadState, RestoreState, SaveState, SpaceLoad,
    VersionPreview, VersionsLoad,
};
use lazy_domain::{SpaceRole, SpaceVisibility, Timestamp};
use lazy_protocol::{PageAuditAction, PageSummary, Space};

use super::html::{esc, push};
use super::icons::icon;
use super::time::{Clock, day_label, time_of_day};
use super::{Ui, avatar};
use crate::route::Wiki;

/// The side panel beside an open page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PagePanel {
    Notes,
    History,
}

/// How long ago, in words: "just now", "5 minutes ago", "3 hours ago", then the day.
pub(crate) fn ago(clock: &dyn Clock, at: Timestamp) -> String {
    let seconds = (clock.now().as_offset_date_time() - at.as_offset_date_time()).whole_seconds();
    match seconds {
        ..60 => "just now".to_owned(),
        60..3_600 => plural(seconds / 60, "minute"),
        3_600..86_400 => plural(seconds / 3_600, "hour"),
        _ => day_label(clock, at),
    }
}

fn plural(n: i64, unit: &str) -> String {
    if n == 1 {
        format!("1 {unit} ago")
    } else {
        format!("{n} {unit}s ago")
    }
}

fn visibility_icon(space: &Space) -> &'static str {
    match space.visibility {
        SpaceVisibility::Private => icon("lock"),
        SpaceVisibility::Visible => icon("eye"),
        SpaceVisibility::Open => icon("people"),
    }
}

fn space_label(space: &Space) -> String {
    if space.owner_id.is_some() {
        format!("{} (only you)", space.name)
    } else {
        space.name.clone()
    }
}

/// The Wiki group in the sidebar: pages, spaces, and the notes waiting for the person.
pub(crate) fn sidebar_section(core: &ClientCore, ui: &Ui) -> String {
    let mut out = String::new();
    let place = ui.wiki;
    let open_notes = core
        .primary_workspace_id()
        .map_or(0, |workspace| core.open_note_count(workspace));
    push!(
        out,
        "<section class=\"sb-section\" aria-label=\"Wiki\"><div class=\"sb-title\"><h2>Wiki</h2><button type=\"button\" class=\"icon add\" data-action=\"wiki-new-page\" title=\"New page\" aria-label=\"New page\">{}</button></div><ul>",
        icon("plus")
    );
    let pages_on = matches!(
        place,
        Some(Wiki::Pages(_) | Wiki::Page(_) | Wiki::Files | Wiki::Trash | Wiki::Activity)
    );
    let spaces_on = matches!(place, Some(Wiki::Spaces | Wiki::Space(_)));
    let inbox_on = place == Some(Wiki::Inbox);
    let row = |out: &mut String, place: &str, on: bool, glyph: &str, name: &str, extra: String| {
        push!(
            out,
            "<li><button type=\"button\" class=\"conv{}\" data-action=\"wiki\" data-place=\"{place}\"{}><span class=\"glyph\">{glyph}</span><span class=\"conv-name\">{name}</span>{extra}</button></li>",
            if on { " active" } else { "" },
            if on { " aria-current=\"page\"" } else { "" },
        );
    };
    row(
        &mut out,
        "pages",
        pages_on,
        icon("file"),
        "Pages",
        String::new(),
    );
    row(
        &mut out,
        "spaces",
        spaces_on,
        icon("people"),
        "Spaces",
        String::new(),
    );
    let badge = if open_notes > 0 {
        format!(
            "<span class=\"badge\" aria-label=\"{open_notes} open\">{}</span>",
            super::html::count(open_notes)
        )
    } else {
        String::new()
    };
    row(&mut out, "inbox", inbox_on, icon("clock"), "Inbox", badge);
    out.push_str("</ul></section>");
    out
}

fn menu_toggle() -> String {
    format!(
        "<button type=\"button\" class=\"icon menu-toggle\" data-action=\"toggle-sidebar\" aria-label=\"Conversations\">{}</button>",
        icon("menu")
    )
}

/// The header above a wiki place other than a page.
pub(crate) fn head(core: &ClientCore, wiki: Wiki) -> String {
    let mut out = menu_toggle();
    let spaces = core.spaces();
    let (title, sub) = match wiki {
        Wiki::Pages(Some(space)) => match spaces.get(space) {
            Some(space) => (
                space_label(space),
                visibility_line(space.visibility, space.owner_id.is_some()),
            ),
            None => ("Pages".to_owned(), String::new()),
        },
        Wiki::Pages(None) => ("Pages".to_owned(), "Every space you can read".to_owned()),
        Wiki::Files => ("Files".to_owned(), "Files on pages you can read".to_owned()),
        Wiki::Trash => (
            "Trash".to_owned(),
            "Pages here are deleted for good after 30 days".to_owned(),
        ),
        Wiki::Activity => (
            "Activity".to_owned(),
            "What happened to pages and spaces".to_owned(),
        ),
        Wiki::Inbox => ("Inbox".to_owned(), "Notes waiting for you".to_owned()),
        Wiki::Spaces => (
            "Spaces".to_owned(),
            "Where pages live, and who reads them".to_owned(),
        ),
        Wiki::Space(id) => (
            spaces
                .get(id)
                .map_or_else(|| "Space".to_owned(), |space| space.name.clone()),
            "Settings".to_owned(),
        ),
        Wiki::Page(_) => (String::new(), String::new()),
    };
    push!(
        out,
        "<div class=\"hd-main\"><h1 class=\"hd-title\"><span class=\"hd-name\">{}</span></h1><span class=\"hd-topic\">{}</span></div>",
        esc(&title),
        esc(&sub)
    );
    if matches!(wiki, Wiki::Pages(_)) {
        push!(
            out,
            "<div class=\"hd-side\"><button type=\"button\" class=\"primary\" data-action=\"wiki-new-page\">New page</button></div>"
        );
    }
    if wiki == Wiki::Spaces {
        out.push_str("<div class=\"hd-side\"><button type=\"button\" class=\"primary\" data-action=\"new-space\">New space</button></div>");
    }
    out
}

fn visibility_line(visibility: SpaceVisibility, personal: bool) -> String {
    if personal {
        "Only you can see this space".to_owned()
    } else {
        visibility.description().to_owned()
    }
}

/// The tabs over the pages: pages, files, trash, and for admins the activity.
fn tabs(core: &ClientCore, wiki: Wiki) -> String {
    let mut out = String::from("<nav class=\"tabs wiki-tabs\" aria-label=\"Pages\">");
    let mut tab = |place: &str, label: &str, on: bool| {
        push!(
            out,
            "<button type=\"button\" class=\"tab{}\" data-action=\"wiki\" data-place=\"{place}\"{}>{label}</button>",
            if on { " on" } else { "" },
            if on { " aria-current=\"page\"" } else { "" }
        );
    };
    tab("pages", "Pages", matches!(wiki, Wiki::Pages(_)));
    tab("files", "Files", wiki == Wiki::Files);
    tab("trash", "Trash", wiki == Wiki::Trash);
    if core.can_view_page_audit() {
        tab("activity", "Activity", wiki == Wiki::Activity);
    }
    out.push_str("</nav>");
    out
}

/// The chips that choose which space's pages are listed.
fn space_filter(core: &ClientCore, chosen: Option<lazy_domain::SpaceId>) -> String {
    let spaces = core.spaces();
    let mut out = String::from("<div class=\"chips-row\" role=\"group\" aria-label=\"Space\">");
    push!(
        out,
        "<button type=\"button\" class=\"chip{}\" data-action=\"wiki\" data-place=\"pages\" aria-pressed=\"{}\">All spaces</button>",
        if chosen.is_none() { " on" } else { "" },
        chosen.is_none()
    );
    for space in &spaces.spaces {
        let on = chosen == Some(space.id);
        push!(
            out,
            "<button type=\"button\" class=\"chip{}\" data-action=\"wiki\" data-place=\"space-pages\" data-space=\"{}\" aria-pressed=\"{on}\">{} {}</button>",
            if on { " on" } else { "" },
            space.id,
            visibility_icon(space),
            esc(&space.name)
        );
    }
    out.push_str("</div>");
    out
}

fn skeleton() -> String {
    "<div class=\"skel\" aria-hidden=\"true\"><i></i><i></i><i></i></div>".to_owned()
}

fn empty(text: &str, button: Option<(&str, &str)>) -> String {
    let mut out = format!("<div class=\"empty\"><p>{}</p>", esc(text));
    if let Some((action, label)) = button {
        push!(
            out,
            "<p><button type=\"button\" class=\"primary\" data-action=\"{action}\">{}</button></p>",
            esc(label)
        );
    }
    out.push_str("</div>");
    out
}

fn error_line(error: Option<&String>) -> String {
    error.map_or_else(String::new, |error| {
        format!("<p class=\"wiki-error\" role=\"alert\">{}</p>", esc(error))
    })
}

/// One page in a list: its title, the start of its text, its space, who changed it, and when.
fn page_row(core: &ClientCore, clock: &dyn Clock, page: &PageSummary, show_space: bool) -> String {
    let mut meta = String::new();
    if show_space {
        push!(
            meta,
            "<span class=\"space-chip\">{}</span>",
            esc(&page.space_name)
        );
    }
    push!(
        meta,
        "{}<span>{}</span><span aria-hidden=\"true\">·</span><span>{}</span>",
        avatar(core, page.updated_by, "tiny"),
        esc(core.display_name(page.updated_by)),
        esc(&ago(clock, page.updated_at))
    );
    let excerpt = if page.excerpt.is_empty() {
        "<span class=\"pr-excerpt empty-text\">Nothing written yet</span>".to_owned()
    } else {
        format!("<span class=\"pr-excerpt\">{}</span>", esc(&page.excerpt))
    };
    format!(
        "<li><button type=\"button\" class=\"page-row\" data-action=\"open-page\" data-page=\"{}\"><span class=\"pr-title\">{}</span>{excerpt}<span class=\"pr-meta\">{meta}</span></button></li>",
        page.id,
        esc(&page.title),
    )
}

/// The body of a wiki place other than a page.
pub(crate) fn body(core: &ClientCore, ui: &Ui, clock: &dyn Clock, wiki: Wiki) -> String {
    match wiki {
        Wiki::Pages(space) => pages(core, ui, clock, space),
        Wiki::Files => files(core, clock),
        Wiki::Trash => trash(core, clock),
        Wiki::Activity => activity(core, clock),
        Wiki::Inbox => inbox(core, clock),
        Wiki::Spaces => spaces(core, ui),
        Wiki::Space(id) => space_settings(core, id),
        Wiki::Page(_) => String::new(),
    }
}

fn pages(
    core: &ClientCore,
    ui: &Ui,
    clock: &dyn Clock,
    space: Option<lazy_domain::SpaceId>,
) -> String {
    let mut out = tabs(core, Wiki::Pages(space));
    out.push_str(&space_filter(core, space));
    let searching = core
        .page_search()
        .filter(|_| !ui.wiki_query.trim().is_empty());
    if let Some(search) = searching {
        push!(
            out,
            "<h2 class=\"list-head\">Pages matching “{}”</h2>",
            esc(search.text.trim())
        );
        match &search.load {
            NotesLoad::Loading => out.push_str(&skeleton()),
            NotesLoad::Failed(error) => out.push_str(&error_line(Some(error))),
            NotesLoad::Ready if search.results.is_empty() => {
                out.push_str(&empty("No page has those words.", None));
            }
            NotesLoad::Ready => {
                out.push_str("<ul class=\"page-list\">");
                for page in &search.results {
                    out.push_str(&page_row(core, clock, page, true));
                }
                out.push_str("</ul>");
            }
        }
        return out;
    }
    let Some(view) = core.page_list(space) else {
        out.push_str(&skeleton());
        return out;
    };
    out.push_str(&error_line(view.error.as_ref()));
    if !view.loaded && view.pages.is_empty() {
        out.push_str(&skeleton());
        return out;
    }
    if view.pages.is_empty() {
        let writable = space.is_none_or(|id| core.spaces().get(id).is_some_and(|s| s.can_edit));
        out.push_str(&empty(
            if space.is_some() {
                "This space has no pages yet."
            } else {
                "No pages yet. Write down what your team keeps explaining."
            },
            writable.then_some(("wiki-new-page", "New page")),
        ));
        return out;
    }
    out.push_str("<ul class=\"page-list\">");
    for page in &view.pages {
        out.push_str(&page_row(core, clock, page, space.is_none()));
    }
    out.push_str("</ul>");
    out
}

fn files(core: &ClientCore, clock: &dyn Clock) -> String {
    let mut out = tabs(core, Wiki::Files);
    let Some(view) = core.page_files() else {
        out.push_str(&skeleton());
        return out;
    };
    let kind = view.kind;
    out.push_str("<div class=\"chips-row\" role=\"group\" aria-label=\"Kind\">");
    for (value, label, on) in [
        ("any", "All", kind == lazy_protocol::PageFileKind::Any),
        (
            "image",
            "Pictures",
            kind == lazy_protocol::PageFileKind::Image,
        ),
        (
            "document",
            "Documents",
            kind == lazy_protocol::PageFileKind::Document,
        ),
    ] {
        push!(
            out,
            "<button type=\"button\" class=\"chip{}\" data-action=\"files-kind\" data-kind=\"{value}\" aria-pressed=\"{on}\">{label}</button>",
            if on { " on" } else { "" }
        );
    }
    out.push_str("</div>");
    out.push_str(&error_line(view.error.as_ref()));
    match &view.load {
        NotesLoad::Loading => out.push_str(&skeleton()),
        NotesLoad::Failed(error) => out.push_str(&error_line(Some(error))),
        NotesLoad::Ready if view.files.is_empty() => out.push_str(&empty(
            if view.query.trim().is_empty() {
                "No files on pages yet. Drop one into a page to add it."
            } else {
                "No file has that name."
            },
            None,
        )),
        NotesLoad::Ready => {
            out.push_str("<ul class=\"file-list\">");
            for file in &view.files {
                let attachment = &file.attachment;
                push!(
                    out,
                    "<li class=\"file-row\"><span class=\"file-ic\">{}</span><span class=\"file-main\"><a class=\"file-name\" href=\"{}\" target=\"_blank\" rel=\"noopener\">{}</a><span class=\"pr-meta\"><button type=\"button\" class=\"link\" data-action=\"open-page\" data-page=\"{}\">{}</button><span class=\"space-chip\">{}</span><span>{}</span><span aria-hidden=\"true\">·</span><span>{}</span></span></span><button type=\"button\" class=\"small\" data-action=\"delete-file\" data-file=\"{}\" data-name=\"{}\">Delete</button></li>",
                    icon("file"),
                    esc(&lazy_protocol::api::paths::attachment(attachment.id)),
                    esc(&attachment.name),
                    file.page_id,
                    esc(&file.page_title),
                    esc(&file.space_name),
                    esc(&super::html::size(attachment.size)),
                    esc(&ago(clock, file.created_at)),
                    attachment.id,
                    esc(&attachment.name),
                );
            }
            out.push_str("</ul>");
        }
    }
    out
}

fn trash(core: &ClientCore, clock: &dyn Clock) -> String {
    let mut out = tabs(core, Wiki::Trash);
    let Some(view) = core.page_list(None).filter(|view| view.trash_loaded) else {
        out.push_str(&skeleton());
        return out;
    };
    out.push_str(&error_line(view.error.as_ref()));
    if view.trash.is_empty() {
        out.push_str(&empty("The trash is empty.", None));
        return out;
    }
    out.push_str("<ul class=\"page-list\">");
    let now = clock.now().as_offset_date_time();
    for page in &view.trash {
        let trashed = page.trashed_at.unwrap_or(page.updated_at);
        let gone = trashed.as_offset_date_time()
            + time::Duration::days(lazy_domain::page::TRASH_RETENTION_DAYS);
        let days = (gone - now).whole_days().max(0);
        let left = match days {
            0 => "Deleted for good today".to_owned(),
            1 => "1 day left".to_owned(),
            n => format!("{n} days left"),
        };
        let mut actions = String::new();
        if page.can_edit {
            push!(
                actions,
                "<button type=\"button\" class=\"small\" data-action=\"restore-page\" data-page=\"{}\">Restore</button>",
                page.id
            );
        }
        if page.can_purge {
            push!(
                actions,
                "<button type=\"button\" class=\"small danger\" data-action=\"purge-page\" data-page=\"{}\" data-title=\"{}\">Delete forever</button>",
                page.id,
                esc(&page.title)
            );
        }
        push!(
            out,
            "<li class=\"trash-row\"><span class=\"tr-main\"><span class=\"pr-title\">{}</span><span class=\"pr-meta\"><span class=\"space-chip\">{}</span><span>Trashed {}</span><span aria-hidden=\"true\">·</span><span>{left}</span></span></span><span class=\"tr-actions\">{actions}</span></li>",
            esc(&page.title),
            esc(&page.space_name),
            esc(&ago(clock, trashed).to_lowercase()),
        );
    }
    out.push_str("</ul>");
    out
}

fn verb(action: PageAuditAction) -> &'static str {
    match action {
        PageAuditAction::Created => "made",
        PageAuditAction::Updated => "edited",
        PageAuditAction::Moved => "moved",
        PageAuditAction::Trashed => "trashed",
        PageAuditAction::Restored => "restored",
        PageAuditAction::Purged => "deleted for good",
        PageAuditAction::VersionRestored => "restored an earlier version of",
        PageAuditAction::FileAdded => "added a file to",
        PageAuditAction::FileRemoved => "removed a file from",
        PageAuditAction::SpaceCreated => "made the space",
        PageAuditAction::SpaceUpdated => "changed the space",
        PageAuditAction::SpaceMemberSet => "changed who is in",
        PageAuditAction::SpaceDeleted => "deleted the space",
        PageAuditAction::Unknown => "changed",
    }
}

fn activity(core: &ClientCore, clock: &dyn Clock) -> String {
    let mut out = tabs(core, Wiki::Activity);
    let Some(view) = core.page_audit() else {
        out.push_str(&skeleton());
        return out;
    };
    match &view.load {
        NotesLoad::Loading if view.entries.is_empty() => out.push_str(&skeleton()),
        NotesLoad::Failed(error) if view.entries.is_empty() => {
            out.push_str(&error_line(Some(error)));
        }
        _ if view.entries.is_empty() => out.push_str(&empty("Nothing has happened yet.", None)),
        _ => {
            out.push_str("<ul class=\"activity\">");
            for entry in &view.entries {
                let what = match &entry.page_title {
                    Some(title) => format!(
                        "“{}” <span class=\"muted\">in {}</span>",
                        esc(title),
                        esc(&entry.space_name)
                    ),
                    None => format!("“{}”", esc(&entry.space_name)),
                };
                push!(
                    out,
                    "<li>{}<span class=\"act-text\"><strong>{}</strong> {} {what}</span><span class=\"muted act-when\">{}</span></li>",
                    avatar(core, entry.actor_id, "tiny"),
                    esc(core.display_name(entry.actor_id)),
                    verb(entry.action),
                    esc(&ago(clock, entry.at)),
                );
            }
            out.push_str("</ul>");
            if view.next.is_some() {
                push!(
                    out,
                    "<p class=\"more\"><button type=\"button\" class=\"small\" data-action=\"older-activity\"{}>{}</button></p>",
                    if view.loading_more { " disabled" } else { "" },
                    if view.loading_more {
                        "Loading…"
                    } else {
                        "Show older"
                    }
                );
            }
        }
    }
    out
}

fn inbox(core: &ClientCore, clock: &dyn Clock) -> String {
    let mut out = String::new();
    let Some(view) = core.note_inbox() else {
        out.push_str(&skeleton());
        return out;
    };
    push!(
        out,
        "<div class=\"chips-row\" role=\"group\" aria-label=\"Which notes\"><button type=\"button\" class=\"chip{}\" data-action=\"inbox-done\" data-done=\"false\" aria-pressed=\"{}\">Open</button><button type=\"button\" class=\"chip{}\" data-action=\"inbox-done\" data-done=\"true\" aria-pressed=\"{}\">Done</button></div>",
        if view.done { "" } else { " on" },
        !view.done,
        if view.done { " on" } else { "" },
        view.done
    );
    out.push_str(&error_line(view.error.as_ref()));
    match &view.load {
        NotesLoad::Loading => out.push_str(&skeleton()),
        NotesLoad::Failed(error) => out.push_str(&error_line(Some(error))),
        NotesLoad::Ready if view.items.is_empty() => out.push_str(&empty(
            if view.done {
                "Nothing finished yet."
            } else {
                "Nothing is waiting for you."
            },
            None,
        )),
        NotesLoad::Ready => {
            out.push_str("<ul class=\"inbox-list\">");
            for item in &view.items {
                let note = &item.note;
                push!(
                    out,
                    "<li class=\"inbox-row\"><blockquote class=\"note-quote\">{}</blockquote><p class=\"note-body\">{}</p><p class=\"pr-meta\">{}<span>{}</span><span aria-hidden=\"true\">·</span><span>{}</span><span aria-hidden=\"true\">·</span><span>{}</span></p><p class=\"inbox-actions\"><button type=\"button\" class=\"small\" data-action=\"open-page\" data-page=\"{}\">Go to “{}”</button><button type=\"button\" class=\"small\" data-action=\"finish-note\" data-note=\"{}\" data-done=\"{}\">{}</button></p></li>",
                    esc(&note.quote),
                    esc(&note.body),
                    avatar(core, note.author_id, "tiny"),
                    esc(core.display_name(note.author_id)),
                    esc(&item.space_name),
                    esc(&ago(clock, note.created_at)),
                    note.page_id,
                    esc(&item.page_title),
                    note.id,
                    !view.done,
                    if view.done { "Open again" } else { "Done" },
                );
            }
            out.push_str("</ul>");
        }
    }
    out
}

fn spaces(core: &ClientCore, ui: &Ui) -> String {
    let view = core.spaces();
    let mut out = String::new();
    if ui.new_space {
        let busy = view.creating.is_some();
        let mut choices = String::new();
        for visibility in SpaceVisibility::ALL {
            push!(
                choices,
                "<label class=\"choice\"><input type=\"radio\" name=\"visibility\" value=\"{}\"{}><span><strong>{}</strong><span class=\"muted\">{}</span></span></label>",
                visibility.as_str(),
                if visibility == SpaceVisibility::Visible {
                    " checked"
                } else {
                    ""
                },
                visibility.label(),
                visibility.description()
            );
        }
        push!(
            out,
            "<form class=\"card-form stack\" id=\"space-form\" data-form=\"new-space\"><h2>New space</h2><label>Name<input name=\"name\" maxlength=\"255\" required autocomplete=\"off\" placeholder=\"Engineering, Handbook, Launch…\"></label><fieldset class=\"choices\"><legend>Who can read and write</legend>{choices}</fieldset><p class=\"form-status\" role=\"status\">{}</p><div class=\"dlg-buttons\"><button type=\"button\" data-action=\"cancel-new-space\">Cancel</button><button type=\"submit\" class=\"primary\"{}>{}</button></div></form>",
            view.error.as_deref().map(esc).unwrap_or_default(),
            if busy { " disabled" } else { "" },
            if busy { "Making…" } else { "Make space" }
        );
    }
    match &view.load {
        SpaceLoad::Loading if view.spaces.is_empty() => {
            out.push_str(&skeleton());
            return out;
        }
        SpaceLoad::Failed(error) => {
            out.push_str(&error_line(Some(error)));
            return out;
        }
        _ => {}
    }
    out.push_str("<ul class=\"space-list\">");
    for space in &view.spaces {
        let role = match (space.owner_id.is_some(), space.role) {
            (true, _) => "Yours".to_owned(),
            (false, Some(role)) => role.label().to_owned(),
            (false, None) if space.can_manage => "You manage it".to_owned(),
            (false, None) => String::new(),
        };
        let people = if space.owner_id.is_some() {
            String::new()
        } else {
            format!(
                "<span>{} {}</span>",
                space.member_count,
                if space.member_count == 1 {
                    "member"
                } else {
                    "members"
                }
            )
        };
        push!(
            out,
            "<li class=\"space-row\"><button type=\"button\" class=\"space-open\" data-action=\"wiki\" data-place=\"space-pages\" data-space=\"{0}\"><span class=\"sp-icon\">{1}</span><span class=\"sp-main\"><span class=\"pr-title\">{2}</span><span class=\"pr-meta\"><span>{3}</span>{4}<span>{5} {6}</span>{7}</span></span></button><button type=\"button\" class=\"small\" data-action=\"wiki\" data-place=\"space\" data-space=\"{0}\">{8}</button></li>",
            space.id,
            visibility_icon(space),
            esc(&space_label(space)),
            if space.owner_id.is_some() {
                "Private"
            } else {
                space.visibility.label()
            },
            people,
            space.page_count,
            if space.page_count == 1 {
                "page"
            } else {
                "pages"
            },
            if role.is_empty() {
                String::new()
            } else {
                format!("<span class=\"role\">{}</span>", esc(&role))
            },
            if space.can_manage {
                "Settings"
            } else {
                "About"
            },
        );
    }
    out.push_str("</ul>");
    out
}

fn space_settings(core: &ClientCore, id: lazy_domain::SpaceId) -> String {
    let mut out = String::new();
    push!(
        out,
        "<p class=\"back-line\"><button type=\"button\" class=\"link\" data-action=\"wiki\" data-place=\"spaces\">All spaces</button></p>"
    );
    let Some(open) = core.open_space().filter(|open| open.id == id) else {
        out.push_str(&skeleton());
        return out;
    };
    if open.gone {
        out.push_str(&empty(
            "This space is gone, or you can no longer see it.",
            Some(("wiki-spaces", "All spaces")),
        ));
        return out;
    }
    let Some(detail) = open.detail.as_ref() else {
        match &open.load {
            SpaceLoad::Failed(error) => out.push_str(&error_line(Some(error))),
            _ => out.push_str(&skeleton()),
        }
        return out;
    };
    let space = &detail.space;
    let personal = space.owner_id.is_some();
    let manage = space.can_manage;
    let disabled = if manage && !open.busy {
        ""
    } else {
        " disabled"
    };
    out.push_str(&error_line(open.error.as_ref()));

    // General.
    let mut choices = String::new();
    if !personal {
        for visibility in SpaceVisibility::ALL {
            push!(
                choices,
                "<label class=\"choice\"><input type=\"radio\" name=\"visibility\" value=\"{}\"{}{disabled}><span><strong>{}</strong><span class=\"muted\">{}</span></span></label>",
                visibility.as_str(),
                if visibility == space.visibility {
                    " checked"
                } else {
                    ""
                },
                visibility.label(),
                visibility.description()
            );
        }
        choices = format!(
            "<fieldset class=\"choices\"><legend>Who can read and write</legend>{choices}</fieldset>"
        );
    } else {
        choices = "<p class=\"muted\">Only you can see this space and its pages. Nobody else can open it, workspace admins included.</p>".to_owned();
    }
    push!(
        out,
        "<form class=\"card-form stack\" data-form=\"space-general\" data-space=\"{}\"><h2>General</h2><label>Name<input name=\"name\" value=\"{}\" maxlength=\"255\" required autocomplete=\"off\"{disabled}></label>{choices}{}</form>",
        space.id,
        esc(&space.name),
        if manage {
            format!(
                "<div class=\"dlg-buttons\"><button type=\"submit\" class=\"primary\"{disabled}>{}</button></div>",
                if open.busy { "Saving…" } else { "Save" }
            )
        } else {
            String::new()
        }
    );

    // Members.
    if !personal {
        push!(out, "<section class=\"card-form\"><h2>Members</h2>");
        if detail.members.is_empty() {
            out.push_str("<p class=\"muted\">No members yet.</p>");
        }
        out.push_str("<ul class=\"member-list\">");
        for member in &detail.members {
            let name = core.display_name(member.user_id);
            let control = if manage {
                let mut options = String::new();
                for role in SpaceRole::ALL {
                    push!(
                        options,
                        "<option value=\"{}\"{}>{}</option>",
                        role.as_str(),
                        if role == member.role { " selected" } else { "" },
                        role.label()
                    );
                }
                format!(
                    "<select data-action=\"member-role\" data-space=\"{}\" data-user=\"{}\" aria-label=\"Role of {}\"{disabled}>{options}</select><button type=\"button\" class=\"small\" data-action=\"remove-member\" data-space=\"{}\" data-user=\"{}\"{disabled}>Remove</button>",
                    space.id,
                    member.user_id,
                    esc(name),
                    space.id,
                    member.user_id
                )
            } else {
                format!("<span class=\"role\">{}</span>", member.role.label())
            };
            push!(
                out,
                "<li class=\"member-row\">{}<span class=\"member-name\">{}</span>{control}</li>",
                avatar(core, member.user_id, "small"),
                esc(name)
            );
        }
        out.push_str("</ul>");
        if manage {
            let mut people = String::new();
            for user in core.members() {
                if detail.members.iter().any(|m| m.user_id == user.id) {
                    continue;
                }
                push!(
                    people,
                    "<option value=\"{}\">{}</option>",
                    user.id,
                    esc(user.display_name.as_str())
                );
            }
            if people.is_empty() {
                out.push_str("<p class=\"muted\">Everyone in the workspace is a member.</p>");
            } else {
                let mut roles = String::new();
                for role in SpaceRole::ALL {
                    push!(
                        roles,
                        "<option value=\"{}\"{}>{}</option>",
                        role.as_str(),
                        if role == SpaceRole::Editor {
                            " selected"
                        } else {
                            ""
                        },
                        role.label()
                    );
                }
                push!(
                    out,
                    "<form class=\"add-member\" data-form=\"add-member\" data-space=\"{}\"><select name=\"user\" aria-label=\"Person\"{disabled}>{people}</select><select name=\"role\" aria-label=\"Role\"{disabled}>{roles}</select><button type=\"submit\" class=\"small\"{disabled}>Add</button></form>",
                    space.id
                );
            }
            out.push_str("<p class=\"field-hint\">Managers change the space and its members. Editors write pages. Viewers read them, even in a private space.</p>");
        }
        out.push_str("</section>");

        // Danger zone.
        if manage {
            let has_pages = space.page_count > 0 || space.has_trashed_pages;
            push!(
                out,
                "<section class=\"card-form danger-zone\"><h2>Delete this space</h2><p class=\"muted\">{}</p><button type=\"button\" class=\"small danger\" data-action=\"delete-space\" data-space=\"{}\" data-name=\"{}\"{}>Delete space</button></section>",
                if has_pages {
                    "Move or delete this space’s pages first, including those in the trash."
                } else {
                    "The space is empty. Deleting it cannot be undone."
                },
                space.id,
                esc(&space.name),
                if has_pages || open.busy {
                    " disabled"
                } else {
                    ""
                }
            );
        }
    }
    out
}

// ----- An open page -----

/// What the save status says, and whether it is a problem.
fn save_status(open: &OpenPage) -> (&'static str, &'static str) {
    match (&open.save, open.has_unsaved()) {
        (SaveState::Saving, _) => ("Saving…", "busy"),
        (SaveState::Failed(_), _) => ("Not saved", "bad"),
        (SaveState::Conflict, _) => ("Changed elsewhere", "bad"),
        (SaveState::Idle, true) => ("Unsaved", "busy"),
        (SaveState::Idle, false) => ("Saved", "ok"),
    }
}

/// The bar over an open page: back, its space, the save status, and what can be done.
pub(crate) fn page_bar(core: &ClientCore, ui: &Ui) -> String {
    let mut out = menu_toggle();
    let Some(open) = core.open_page() else {
        return out;
    };
    let page = open.page.as_ref();
    let back = page.map_or_else(
        || "data-place=\"pages\"".to_owned(),
        |page| {
            format!(
                "data-place=\"space-pages\" data-space=\"{}\"",
                page.space_id
            )
        },
    );
    push!(
        out,
        "<div class=\"hd-main\"><button type=\"button\" class=\"crumb\" data-action=\"wiki\" {back} title=\"Back to the pages\">{}<span>{}</span></button></div>",
        icon("caret"),
        esc(page.map_or("Pages", |page| page.space_name.as_str()))
    );
    out.push_str("<div class=\"hd-side page-tools\">");
    if open.load == PageLoad::Ready && page.is_some() {
        let writable = page.is_some_and(|page| page.can_edit && page.trashed_at.is_none());
        if writable {
            let (text, tone) = save_status(open);
            push!(
                out,
                "<span class=\"save-state {tone}\" role=\"status\" aria-live=\"polite\">{text}</span>"
            );
        } else {
            out.push_str("<span class=\"save-state\">Read only</span>");
        }
        let notes = core.page_notes().map_or(0, |view| {
            view.notes
                .iter()
                .filter(|n| n.completed_at.is_none())
                .count()
        });
        let tool = |out: &mut String, action: &str, label: &str, on: bool, extra: String| {
            push!(
                out,
                "<button type=\"button\" class=\"tool-btn{}\" data-action=\"{action}\" aria-pressed=\"{on}\">{label}{extra}</button>",
                if on { " on" } else { "" }
            );
        };
        tool(
            &mut out,
            "page-notes",
            "Notes",
            ui.page_panel == Some(PagePanel::Notes),
            if notes > 0 {
                format!("<span class=\"count\">{notes}</span>")
            } else {
                String::new()
            },
        );
        tool(
            &mut out,
            "page-history",
            "History",
            ui.page_panel == Some(PagePanel::History),
            String::new(),
        );
        if writable {
            tool(
                &mut out,
                "page-preview",
                "Preview",
                ui.page_preview,
                String::new(),
            );
            push!(
                out,
                "<button type=\"button\" class=\"icon\" data-action=\"page-menu\" aria-haspopup=\"menu\" aria-expanded=\"{}\" aria-label=\"More\">{}</button>",
                ui.page_menu,
                icon("more")
            );
        }
    }
    out.push_str("</div>");
    out
}

/// The menu under the page's "More" button: move it to another space, or to the trash.
pub(crate) fn page_menu(core: &ClientCore) -> String {
    let Some(page) = core.open_page().and_then(|open| open.page.as_ref()) else {
        return String::new();
    };
    let mut out =
        String::from("<div class=\"menu\" role=\"menu\"><p class=\"menu-label\">Move to</p>");
    let mut any = false;
    for space in core
        .spaces()
        .spaces
        .iter()
        .filter(|s| s.can_edit && s.id != page.space_id)
    {
        any = true;
        push!(
            out,
            "<button type=\"button\" role=\"menuitem\" data-action=\"move-page\" data-space=\"{}\">{} {}</button>",
            space.id,
            visibility_icon(space),
            esc(&space_label(space))
        );
    }
    if !any {
        out.push_str("<p class=\"menu-note\">No other space you can write in.</p>");
    }
    push!(
        out,
        "<hr><button type=\"button\" role=\"menuitem\" class=\"danger\" data-action=\"trash-page\" data-page=\"{}\">Move to trash</button></div>",
        page.id
    );
    out
}

/// Above the page: why it cannot be written, or what to do about a conflict or a failed save.
pub(crate) fn page_banner(core: &ClientCore) -> String {
    let Some(open) = core.open_page() else {
        return String::new();
    };
    match (&open.load, open.page.as_ref()) {
        (PageLoad::Loading, _) => return String::new(),
        (PageLoad::Failed(error), _) => {
            return format!(
                "<div class=\"page-note bad\" role=\"alert\"><strong>This page could not be opened.</strong> {}</div>",
                esc(error)
            );
        }
        (PageLoad::Ready, None) => return String::new(),
        (PageLoad::Ready, Some(page)) if page.trashed_at.is_some() => {
            return format!(
                "<div class=\"page-note\">This page is in the trash.{}</div>",
                if page.can_edit {
                    format!(
                        " <button type=\"button\" class=\"small\" data-action=\"restore-page\" data-page=\"{}\">Restore</button>",
                        page.id
                    )
                } else {
                    String::new()
                }
            );
        }
        (PageLoad::Ready, Some(page)) if !page.can_edit => {
            return format!(
                "<div class=\"page-note\">You can read this page. Ask a manager of {} to make you an editor to change it.</div>",
                esc(&page.space_name)
            );
        }
        _ => {}
    }
    let mut out = String::new();
    match &open.save {
        SaveState::Conflict => out.push_str(
            "<div class=\"page-note bad\" role=\"alert\"><strong>Someone changed this page while you were writing.</strong> Your words are kept here until you choose. <button type=\"button\" class=\"small\" data-action=\"reload-page\">Load their version</button><button type=\"button\" class=\"small\" data-action=\"copy-page\">Copy mine</button></div>",
        ),
        SaveState::Failed(error) => push!(
            out,
            "<div class=\"page-note bad\" role=\"alert\"><strong>Not saved.</strong> {} Your words are kept in this browser; editing again tries again.</div>",
            esc(error)
        ),
        _ => {}
    }
    if let lazy_client_core::MoveState::Failed(error) = core.page_move() {
        push!(
            out,
            "<div class=\"page-note bad\" role=\"alert\">{}</div>",
            esc(error)
        );
    }
    for upload in core.page_uploads() {
        match &upload.state {
            PageUploadState::Uploading => push!(
                out,
                "<div class=\"page-note\">Adding {}…</div>",
                esc(&upload.name)
            ),
            PageUploadState::Failed(error) => push!(
                out,
                "<div class=\"page-note bad\" role=\"alert\">{} was not added: {} <button type=\"button\" class=\"small\" data-action=\"dismiss-upload\" data-file=\"{}\">Dismiss</button></div>",
                esc(&upload.name),
                esc(error),
                upload.attachment
            ),
            PageUploadState::Done(_) => {}
        }
    }
    out
}

/// The notes on the open page, oldest first, with their replies.
pub(crate) fn notes_panel(core: &ClientCore, clock: &dyn Clock, ui: &Ui) -> String {
    let mut out = String::from(
        "<div class=\"side-head\"><h2>Notes</h2><button type=\"button\" class=\"icon\" data-action=\"close-panel\" aria-label=\"Close notes\">",
    );
    out.push_str(icon("close"));
    out.push_str("</button></div>");
    let writable = core
        .open_page()
        .and_then(|open| open.page.as_ref())
        .is_some_and(|page| page.can_edit && page.trashed_at.is_none());
    if let Some(quote) = &ui.note_quote {
        let mut people = String::new();
        for user in core.members() {
            push!(
                people,
                "<option value=\"{}\"{}>{}</option>",
                user.id,
                if core.me().is_some_and(|me| me.id == user.id) {
                    " selected"
                } else {
                    ""
                },
                esc(user.display_name.as_str())
            );
        }
        push!(
            out,
            "<form class=\"note-form stack\" data-form=\"add-note\"><blockquote class=\"note-quote\">{}</blockquote><label>Note<textarea name=\"body\" rows=\"3\" required maxlength=\"5000\"></textarea></label><label>For<select name=\"assignee\">{people}</select></label><div class=\"dlg-buttons\"><button type=\"button\" data-action=\"cancel-note\">Cancel</button><button type=\"submit\" class=\"primary\">Add note</button></div></form>",
            esc(&quote.quote)
        );
    } else if writable {
        out.push_str("<p class=\"field-hint side-hint\">Select words in the page, then Add note (⌥⌘M or Ctrl+Alt+M).</p><button type=\"button\" class=\"small\" data-action=\"start-note\">Add note</button>");
    }
    let Some(view) = core.page_notes() else {
        return out;
    };
    out.push_str(&error_line(view.error.as_ref()));
    match &view.load {
        NotesLoad::Loading if view.notes.is_empty() => out.push_str(&skeleton()),
        NotesLoad::Failed(error) => out.push_str(&error_line(Some(error))),
        _ if view.notes.is_empty() => {
            out.push_str("<p class=\"muted side-empty\">No notes on this page.</p>");
        }
        _ => {
            let me = core.me().map(|me| me.id);
            out.push_str("<ul class=\"notes\">");
            for note in &view.notes {
                let done = note.completed_at.is_some();
                let mine = me == Some(note.author_id) || me == Some(note.assignee_id);
                push!(
                    out,
                    "<li class=\"note{}\" data-note=\"{}\"><blockquote class=\"note-quote\">{}</blockquote><p class=\"note-head\">{}<strong>{}</strong><span class=\"muted\">for {} · {} {}</span></p><p class=\"note-body\">{}</p>",
                    if done { " done" } else { "" },
                    note.id,
                    esc(&note.quote),
                    avatar(core, note.author_id, "tiny"),
                    esc(core.display_name(note.author_id)),
                    esc(core.display_name(note.assignee_id)),
                    esc(&day_label(clock, note.created_at)),
                    esc(&time_of_day(clock, note.created_at)),
                    esc(&note.body)
                );
                for reply in &note.replies {
                    push!(
                        out,
                        "<p class=\"reply\"><strong>{}</strong> {}</p>",
                        esc(core.display_name(reply.author_id)),
                        esc(&reply.body)
                    );
                }
                out.push_str("<p class=\"note-actions\">");
                if mine {
                    push!(
                        out,
                        "<button type=\"button\" class=\"small\" data-action=\"finish-note\" data-note=\"{}\" data-done=\"{}\">{}</button>",
                        note.id,
                        !done,
                        if done { "Open again" } else { "Done" }
                    );
                }
                if me == Some(note.author_id) {
                    push!(
                        out,
                        "<button type=\"button\" class=\"small\" data-action=\"remove-note\" data-note=\"{}\">Delete</button>",
                        note.id
                    );
                }
                out.push_str("</p>");
                if writable && !done {
                    push!(
                        out,
                        "<form class=\"reply-form\" data-form=\"reply-note\" data-note=\"{}\"><input name=\"body\" maxlength=\"5000\" placeholder=\"Reply…\" aria-label=\"Reply\" autocomplete=\"off\"><button type=\"submit\" class=\"small\">Reply</button></form>",
                        note.id
                    );
                }
                out.push_str("</li>");
            }
            out.push_str("</ul>");
        }
    }
    out
}

/// The kept versions of the open page, by day, and the chosen one's text.
pub(crate) fn history_panel(core: &ClientCore, clock: &dyn Clock) -> String {
    let mut out = String::from(
        "<div class=\"side-head\"><h2>History</h2><button type=\"button\" class=\"icon\" data-action=\"close-panel\" aria-label=\"Close history\">",
    );
    out.push_str(icon("close"));
    out.push_str("</button></div>");
    let Some(view) = core.page_versions() else {
        out.push_str(&skeleton());
        return out;
    };
    let open = core.open_page();
    let unsaved = open.is_some_and(OpenPage::has_unsaved);
    let writable = open
        .and_then(|open| open.page.as_ref())
        .is_some_and(|page| page.can_edit && page.trashed_at.is_none());
    match &view.load {
        VersionsLoad::Loading => out.push_str(&skeleton()),
        VersionsLoad::Failed(error) => out.push_str(&error_line(Some(error))),
        VersionsLoad::Ready if view.versions.is_empty() => out.push_str(
            "<p class=\"muted side-empty\">No earlier versions yet. One is kept at most every five minutes while the page changes.</p>",
        ),
        VersionsLoad::Ready => {
            let mut day = String::new();
            out.push_str("<div class=\"versions\">");
            for version in &view.versions {
                let label = day_label(clock, version.created_at);
                if label != day {
                    push!(out, "<h3 class=\"day\">{}</h3>", esc(&label));
                    day = label;
                }
                let on = view.selected == Some(version.id);
                push!(
                    out,
                    "<button type=\"button\" class=\"version{}\" data-action=\"select-version\" data-version=\"{}\" aria-pressed=\"{on}\"><span>{}</span><span class=\"muted\">{}{}</span></button>",
                    if on { " on" } else { "" },
                    version.id,
                    esc(&time_of_day(clock, version.created_at)),
                    esc(core.display_name(version.user_id)),
                    if version.reason == lazy_protocol::PageVersionReason::PreRestore {
                        " · before a restore"
                    } else {
                        ""
                    }
                );
            }
            out.push_str("</div>");
        }
    }
    match &view.preview {
        VersionPreview::None => {}
        VersionPreview::Loading(_) => out.push_str(&skeleton()),
        VersionPreview::Failed(error) => out.push_str(&error_line(Some(error))),
        VersionPreview::Ready(version) => {
            let restoring = view.restore == RestoreState::Restoring;
            push!(
                out,
                "<div class=\"version-view\"><h3>{}</h3><div class=\"doc small-doc\">{}</div>",
                esc(&version.summary.title),
                super::page_doc::document(&version.summary.title, &version.body)
            );
            if let RestoreState::Failed(error) = &view.restore {
                out.push_str(&error_line(Some(error)));
            }
            if writable {
                push!(
                    out,
                    "<p class=\"field-hint\">{}</p><button type=\"button\" class=\"primary\" data-action=\"restore-version\"{}>{}</button>",
                    if unsaved {
                        "Save or discard your changes first."
                    } else {
                        "The page as it is now is kept too, so a restore can be undone."
                    },
                    if unsaved || restoring {
                        " disabled"
                    } else {
                        ""
                    },
                    if restoring {
                        "Restoring…"
                    } else {
                        "Restore this version"
                    }
                );
            }
            out.push_str("</div>");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use lazy_client_core::Input;
    use lazy_domain::{PageId, SpaceId};
    use lazy_protocol::{Page, PageList, SpaceList};

    use super::*;
    use crate::view::testing::world;
    use crate::view::time::{FixedClock, at};

    fn clock() -> FixedClock {
        FixedClock {
            now: at("2026-11-16T12:00:00Z"),
            hour12: false,
        }
    }

    fn space(w: &crate::view::testing::World, name: &str, personal: bool) -> Space {
        Space {
            id: SpaceId::generate(),
            workspace_id: w.workspace,
            name: name.into(),
            visibility: if personal {
                SpaceVisibility::Private
            } else {
                SpaceVisibility::Visible
            },
            owner_id: personal.then_some(w.me.id),
            role: (!personal).then_some(SpaceRole::Manager),
            can_edit: true,
            can_manage: true,
            member_count: u32::from(!personal),
            page_count: 0,
            has_trashed_pages: false,
            created_at: at("2026-11-01T00:00:00Z"),
            updated_at: at("2026-11-01T00:00:00Z"),
        }
    }

    fn page(w: &crate::view::testing::World, space: &Space, title: &str, body: &str) -> Page {
        Page {
            id: PageId::generate(),
            space_id: space.id,
            space_name: space.name.clone(),
            creator_id: w.me.id,
            title: title.into(),
            body: body.into(),
            revision: 1,
            created_at: at("2026-11-16T09:00:00Z"),
            updated_at: at("2026-11-16T11:40:00Z"),
            updated_by: w.bo.id,
            trashed_at: None,
            can_edit: true,
            can_purge: true,
        }
    }

    fn summary(page: &Page) -> PageSummary {
        PageSummary {
            id: page.id,
            space_id: page.space_id,
            space_name: page.space_name.clone(),
            creator_id: page.creator_id,
            title: page.title.clone(),
            excerpt: lazy_domain::page_markdown::plain_excerpt(&page.title, &page.body, 160),
            revision: page.revision,
            created_at: page.created_at,
            updated_at: page.updated_at,
            updated_by: page.updated_by,
            trashed_at: page.trashed_at,
            can_edit: page.can_edit,
            can_purge: page.can_purge,
        }
    }

    #[test]
    fn ago_reads_like_a_person() {
        let clock = clock();
        assert_eq!(ago(&clock, at("2026-11-16T11:59:30Z")), "just now");
        assert_eq!(ago(&clock, at("2026-11-16T11:59:00Z")), "1 minute ago");
        assert_eq!(ago(&clock, at("2026-11-16T11:20:00Z")), "40 minutes ago");
        assert_eq!(ago(&clock, at("2026-11-16T09:00:00Z")), "3 hours ago");
        assert_eq!(
            ago(&clock, at("2026-11-14T09:00:00Z")),
            "Saturday, November 14"
        );
    }

    #[test]
    fn the_sidebar_lists_the_wiki_and_marks_where_the_person_is() {
        let w = world();
        let html = sidebar_section(&w.core, &Ui::default());
        assert!(html.contains("data-place=\"pages\""));
        assert!(html.contains("data-place=\"spaces\""));
        assert!(html.contains("data-place=\"inbox\""));
        assert!(!html.contains("active"));
        let ui = Ui {
            wiki: Some(Wiki::Spaces),
            ..Ui::default()
        };
        let html = sidebar_section(&w.core, &ui);
        assert!(html.contains("class=\"conv active\" data-action=\"wiki\" data-place=\"spaces\""));
    }

    #[test]
    fn the_pages_list_shows_titles_plain_excerpts_spaces_and_who_changed_them() {
        let mut w = world();
        let mine = space(&w, "My space", true);
        let eng = space(&w, "Engineering", false);
        w.core.handle(Input::LoadSpaces);
        w.core.handle(Input::SpacesLoaded {
            workspace: w.workspace,
            result: Ok(SpaceList {
                spaces: vec![mine.clone(), eng.clone()],
            }),
        });
        let launch = page(
            &w,
            &eng,
            "Launch checklist",
            "# Launch checklist\n\n- [ ] Final **QA** pass",
        );
        w.core.handle(Input::LoadPages { space: None });
        w.core.handle(Input::PagesLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![summary(&launch)],
            }),
        });
        let html = body(&w.core, &Ui::default(), &clock(), Wiki::Pages(None));
        assert!(html.contains("Launch checklist"));
        assert!(
            html.contains("<span class=\"pr-excerpt\">Final QA pass</span>"),
            "{html}"
        );
        assert!(html.contains("<span class=\"space-chip\">Engineering</span>"));
        assert!(html.contains("Bo"));
        assert!(html.contains("20 minutes ago"));
        assert!(html.contains("All spaces"));
        assert!(html.contains(&format!("data-space=\"{}\"", eng.id)));
        // One space's list does not repeat the space on each row.
        w.core.handle(Input::PagesLoaded {
            space: Some(eng.id),
            result: Ok(PageList {
                pages: vec![summary(&launch)],
            }),
        });
        let html = body(&w.core, &Ui::default(), &clock(), Wiki::Pages(Some(eng.id)));
        assert!(!html.contains("space-chip"));
    }

    #[test]
    fn an_empty_list_says_what_to_do() {
        let mut w = world();
        w.core.handle(Input::LoadPages { space: None });
        w.core.handle(Input::PagesLoaded {
            space: None,
            result: Ok(PageList { pages: vec![] }),
        });
        let html = body(&w.core, &Ui::default(), &clock(), Wiki::Pages(None));
        assert!(html.contains("No pages yet"));
        assert!(html.contains("data-action=\"wiki-new-page\""));
    }

    #[test]
    fn the_spaces_list_puts_the_personal_space_first_and_says_who_can_read() {
        let mut w = world();
        let mine = space(&w, "My space", true);
        let eng = space(&w, "Engineering", false);
        w.core.handle(Input::LoadSpaces);
        w.core.handle(Input::SpacesLoaded {
            workspace: w.workspace,
            result: Ok(SpaceList {
                spaces: vec![mine.clone(), eng.clone()],
            }),
        });
        let html = body(&w.core, &Ui::default(), &clock(), Wiki::Spaces);
        let first = html.find("My space (only you)").unwrap();
        let second = html.find("Engineering").unwrap();
        assert!(first < second);
        assert!(html.contains("Visible"));
        assert!(html.contains("<span class=\"role\">Manager</span>"));
        let ui = Ui {
            new_space: true,
            ..Ui::default()
        };
        let html = body(&w.core, &ui, &clock(), Wiki::Spaces);
        assert!(html.contains("data-form=\"new-space\""));
        assert!(html.contains("Everyone can read. Members edit."));
    }

    #[test]
    fn a_read_only_page_says_so_and_offers_no_writing() {
        let mut w = world();
        let eng = space(&w, "Engineering", false);
        let mut p = page(&w, &eng, "Plan", "Body");
        p.can_edit = false;
        w.core.handle(Input::OpenPage { page: p.id });
        w.core.handle(Input::PageLoaded {
            page: p.id,
            result: Ok(p.clone()),
        });
        let bar = page_bar(&w.core, &Ui::default());
        assert!(bar.contains("Read only"));
        assert!(!bar.contains("page-preview"));
        assert!(!bar.contains("page-menu"));
        assert!(page_banner(&w.core).contains("make you an editor"));
    }

    #[test]
    fn a_writable_page_shows_its_save_state_and_tools() {
        let mut w = world();
        let eng = space(&w, "Engineering", false);
        let p = page(&w, &eng, "Plan", "Body");
        w.core.handle(Input::OpenPage { page: p.id });
        w.core.handle(Input::PageLoaded {
            page: p.id,
            result: Ok(p.clone()),
        });
        let bar = page_bar(&w.core, &Ui::default());
        assert!(bar.contains(">Saved<"));
        assert!(bar.contains("data-action=\"page-notes\""));
        assert!(bar.contains("data-action=\"page-history\""));
        assert!(
            bar.contains(&format!("data-space=\"{}\"", eng.id)),
            "back goes to its space"
        );
        w.core.handle(Input::EditPage {
            title: None,
            body: Some("Body, changed".into()),
        });
        assert!(page_bar(&w.core, &Ui::default()).contains(">Unsaved<"));
    }
}
