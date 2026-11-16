//! The wiki on the page (D55, D56): going between its places, drawing them, and turning what a
//! person does there into inputs.
//!
//! A child of [`crate::app`], so it shares the app's state. The open page's title and body are
//! elements this module keeps and only fills when the page arrives or changes under them (a
//! reload after a conflict, a restored version), so typing is never redrawn. Saving is the core's:
//! this schedules a save 800 ms after the last edit, as the desktop does, and the core sends it
//! with the revision it started from.

use lazy_client_core::{Input, PageLoad, SaveState};
use lazy_domain::{PageId, PageNoteId, PageVersionId, SpaceId, SpaceRole, SpaceVisibility, UserId};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;
use web_sys::{Element, Event, HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement};

use super::editor::call;
use super::{App, by_id, confirm, document, set_class, set_hidden, textarea};
use crate::route::Wiki;
use crate::view::wiki::PagePanel;
use crate::view::{self, NoteQuote};

/// How long after the last edit a page saves by itself.
const AUTOSAVE_MS: i32 = 800;
/// How long after the last keystroke the search asks the server.
const SEARCH_MS: i32 = 250;

/// The byte offset in `text` of a position counted in UTF-16 units, as the browser counts.
pub(super) fn byte_offset(text: &str, utf16: u32) -> usize {
    let mut units = 0u32;
    for (index, c) in text.char_indices() {
        if units >= utf16 {
            return index;
        }
        units += c.len_utf16() as u32;
    }
    text.len()
}

fn after(ms: i32, task: impl FnOnce() + 'static) {
    let closure = Closure::once_into_js(task);
    if let Some(window) = web_sys::window() {
        let _ = window
            .set_timeout_with_callback_and_timeout_and_arguments_0(closure.unchecked_ref(), ms);
    }
}

fn copy_text(text: &str) {
    if let Some(window) = web_sys::window() {
        let _ = window.navigator().clipboard().write_text(text);
    }
}

impl App {
    /// The wiki place showing, if any.
    pub(super) fn wiki(&self) -> Option<Wiki> {
        self.ui.borrow().wiki
    }

    /// Shows a wiki place, letting go of what the one before held.
    pub(super) fn go_wiki(self: &std::rc::Rc<Self>, place: Wiki) {
        let previous = self.wiki();
        let mut inputs = Vec::new();
        if let Some(Wiki::Page(old)) = previous
            && place != Wiki::Page(old)
        {
            // Closing sends edits that were not saved.
            inputs.push(Input::ClosePage);
        }
        match previous {
            Some(Wiki::Files) if place != Wiki::Files => inputs.push(Input::CloseFiles),
            Some(Wiki::Activity) if place != Wiki::Activity => inputs.push(Input::ClosePageAudit),
            Some(Wiki::Inbox) if place != Wiki::Inbox => inputs.push(Input::CloseNoteInbox),
            Some(Wiki::Space(old)) if place != Wiki::Space(old) => inputs.push(Input::CloseSpace),
            _ => {}
        }
        let searching = !self.ui.borrow().wiki_query.is_empty();
        let same_kind = matches!(
            (previous, place),
            (Some(Wiki::Pages(_)), Wiki::Pages(_)) | (Some(Wiki::Files), Wiki::Files)
        );
        if searching && !same_kind {
            inputs.push(Input::ClearPageSearch);
        }
        {
            let mut ui = self.ui.borrow_mut();
            ui.wiki = Some(place);
            ui.sidebar_open = false;
            ui.page_menu = false;
            if !same_kind {
                ui.wiki_query.clear();
                if let Some(search) =
                    by_id("wiki-search").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
                {
                    search.set_value("");
                }
            }
            if !matches!(place, Wiki::Page(_)) {
                ui.page_panel = None;
                ui.page_preview = false;
                ui.note_quote = None;
            }
            if place != Wiki::Spaces {
                ui.new_space = false;
            }
        }
        let open = self.core.borrow().open_page().map(|open| open.id);
        match place {
            Wiki::Pages(space) => {
                inputs.push(Input::LoadSpaces);
                inputs.push(Input::LoadPages { space });
            }
            Wiki::Files => inputs.push(Input::OpenFiles),
            Wiki::Trash => inputs.push(Input::LoadTrash { space: None }),
            Wiki::Activity => inputs.push(Input::OpenPageAudit),
            Wiki::Inbox => inputs.push(Input::OpenNoteInbox),
            Wiki::Spaces => inputs.push(Input::LoadSpaces),
            Wiki::Space(space) => {
                inputs.push(Input::LoadSpaces);
                inputs.push(Input::OpenSpace { space });
            }
            Wiki::Page(page) => {
                if open != Some(page) {
                    inputs.push(Input::OpenPage { page });
                }
                inputs.push(Input::LoadSpaces);
            }
        }
        for input in inputs {
            self.dispatch(input);
        }
        if let Some(scroll) = by_id("wiki-scroll") {
            scroll.set_scroll_top(0);
        }
    }

    /// Leaves the wiki for the conversation, sending a page's unsaved edits.
    pub(super) fn close_wiki(self: &std::rc::Rc<Self>) {
        let Some(previous) = self.wiki() else { return };
        {
            let mut ui = self.ui.borrow_mut();
            ui.wiki = None;
            ui.page_panel = None;
            ui.page_menu = false;
            ui.page_preview = false;
            ui.note_quote = None;
            ui.new_space = false;
        }
        let input = match previous {
            Wiki::Page(_) => Some(Input::ClosePage),
            Wiki::Files => Some(Input::CloseFiles),
            Wiki::Activity => Some(Input::ClosePageAudit),
            Wiki::Inbox => Some(Input::CloseNoteInbox),
            Wiki::Space(_) => Some(Input::CloseSpace),
            Wiki::Pages(_) | Wiki::Trash | Wiki::Spaces => None,
        };
        if let Some(input) = input {
            self.dispatch(input);
        }
    }

    /// Follow-ups once inputs have settled: a page just made opens, a page that went away (to
    /// the trash) leaves its place, and edits waiting to be saved get a save scheduled.
    pub(super) fn wiki_after_inputs(self: &std::rc::Rc<Self>) {
        let (open, ready, wanted) = {
            let core = self.core.borrow();
            let open = core.open_page();
            (
                open.map(|open| open.id),
                open.is_some_and(|open| open.load == PageLoad::Ready),
                open.is_some_and(|open| {
                    open.load == PageLoad::Ready
                        && open.save == SaveState::Idle
                        && open.has_unsaved()
                        && open
                            .page
                            .as_ref()
                            .is_some_and(|page| page.can_edit && page.trashed_at.is_none())
                }),
            )
        };
        if self.new_page_wanted.get()
            && ready
            && let Some(id) = open
        {
            self.new_page_wanted.set(false);
            self.ui.borrow_mut().wiki = Some(Wiki::Page(id));
            self.focus_after.set(Some("#page-title"));
        }
        if let Some(Wiki::Page(id)) = self.wiki()
            && open != Some(id)
            && !self.new_page_wanted.get()
        {
            // Trashed, or replaced: back to the list.
            self.ui.borrow_mut().wiki = Some(Wiki::Pages(None));
            self.dispatch(Input::LoadPages { space: None });
        }
        // A space just made opens on its settings, to add its members.
        let made = {
            let core = self.core.borrow();
            let ui = self.ui.borrow();
            (ui.new_space && ui.wiki == Some(Wiki::Spaces) && core.spaces().creating.is_none())
                .then(|| {
                    core.open_space()
                        .filter(|open| open.detail.is_some())
                        .map(|o| o.id)
                })
                .flatten()
        };
        if let Some(space) = made {
            self.ui.borrow_mut().new_space = false;
            self.go_wiki(Wiki::Space(space));
        }
        self.insert_finished_uploads();
        if wanted && !self.autosave_pending.get() {
            self.schedule_autosave();
        }
    }

    /// Writes the link or picture of each file the server now has into the page, at the caret,
    /// and lets go of the upload. A failed upload stays until it is dismissed.
    fn insert_finished_uploads(self: &std::rc::Rc<Self>) {
        let done: Vec<lazy_protocol::Attachment> = self
            .core
            .borrow()
            .page_uploads()
            .iter()
            .filter_map(|upload| match &upload.state {
                lazy_client_core::PageUploadState::Done(attachment) => Some(attachment.clone()),
                _ => None,
            })
            .collect();
        for attachment in done {
            let address = lazy_domain::page::file_link(attachment.id);
            let label = attachment.name.replace('[', "\\[").replace(']', "\\]");
            let text = if attachment.media_type.starts_with("image/") {
                format!("![{label}]({address})")
            } else {
                format!("[{label}]({address})")
            };
            match self.editor() {
                Some(editor) => {
                    call(
                        &editor,
                        "insertBlock",
                        &[&wasm_bindgen::JsValue::from_str(&text)],
                    );
                }
                None => {
                    if let Some(body) = textarea("page-body") {
                        let value = body.value();
                        let joined = if value.trim().is_empty() {
                            format!("{text}\n")
                        } else {
                            format!("{}\n\n{text}\n", value.trim_end())
                        };
                        body.set_value(&joined);
                        self.dispatch(Input::EditPage {
                            title: None,
                            body: Some(joined),
                        });
                    }
                }
            }
            self.dispatch(Input::DismissPageUpload(attachment.id));
        }
    }

    /// Saves the open page 800 ms after the last edit: an edit starts the wait over.
    pub(super) fn schedule_autosave(self: &std::rc::Rc<Self>) {
        let epoch = self.autosave_epoch.get().wrapping_add(1);
        self.autosave_epoch.set(epoch);
        self.autosave_pending.set(true);
        let this = self.clone();
        after(AUTOSAVE_MS, move || {
            if this.autosave_epoch.get() != epoch {
                return;
            }
            this.autosave_pending.set(false);
            let wanted = this.core.borrow().open_page().is_some_and(|open| {
                open.load == PageLoad::Ready && open.save == SaveState::Idle && open.has_unsaved()
            });
            if wanted {
                this.dispatch(Input::SavePage);
            }
        });
    }

    /// Whether leaving the page would lose edits (the browser asks first).
    pub(super) fn page_unsaved(&self) -> bool {
        self.core
            .borrow()
            .open_page()
            .is_some_and(|open| open.has_unsaved())
    }

    // ----- Drawing -----

    pub(super) fn draw_wiki(self: &std::rc::Rc<Self>, wiki: Wiki) {
        set_hidden(&by_id("main"), true);
        set_hidden(&by_id("thread"), true);
        set_class(&by_id("shell"), "thread-open", false);
        set_hidden(&by_id("wiki"), false);
        let page_place = matches!(wiki, Wiki::Page(_));
        set_hidden(&by_id("wiki-body"), page_place);
        set_hidden(&by_id("page"), !page_place);
        set_hidden(
            &by_id("wiki-search-row"),
            !matches!(wiki, Wiki::Pages(_) | Wiki::Files),
        );
        if let Some(search) = by_id("wiki-search") {
            let label = if wiki == Wiki::Files {
                "Search file names"
            } else {
                "Search pages"
            };
            let _ = search.set_attribute("placeholder", label);
            let _ = search.set_attribute("aria-label", label);
        }
        if page_place {
            self.draw_page();
            return;
        }
        let (head, body) = {
            let core = self.core.borrow();
            let ui = self.ui.borrow();
            (
                view::wiki::head(&core, wiki),
                view::wiki::body(&core, &ui, &self.clock, wiki),
            )
        };
        self.patch("wiki-head", head);
        self.patch("wiki-body", body);
        self.patch("page-menu", String::new());
    }

    fn draw_page(self: &std::rc::Rc<Self>) {
        let core = self.core.borrow();
        let ui = self.ui.borrow();
        let bar = view::wiki::page_bar(&core, &ui);
        let banner = view::wiki::page_banner(&core);
        let menu = if ui.page_menu {
            view::wiki::page_menu(&core)
        } else {
            String::new()
        };
        let side = match ui.page_panel {
            Some(PagePanel::Notes) => Some(view::wiki::notes_panel(&core, &self.clock, &ui)),
            Some(PagePanel::History) => Some(view::wiki::history_panel(&core, &self.clock)),
            None => None,
        };
        let open = core.open_page().cloned();
        let preview = ui.page_preview;
        drop(ui);
        drop(core);
        self.patch("wiki-head", bar);
        self.patch("page-banner", banner);
        self.patch("page-menu", menu);
        set_hidden(&by_id("page-side"), side.is_none());
        set_class(&by_id("page"), "with-side", side.is_some());
        if let Some(side) = side {
            self.patch("page-side", side);
        }
        let Some(open) = open else { return };
        let ready = open.load == PageLoad::Ready && open.page.is_some();
        set_class(&by_id("page"), "loading", !ready);
        if !ready {
            return;
        }
        let page = open.page.as_ref().expect("ready");
        let writable = page.can_edit && page.trashed_at.is_none();
        let title = textarea("page-title");
        let body = textarea("page-body");
        // Fill the fields only when the page's text is not what they hold: a page arriving, a
        // reload, a restore. Typing has already told the core, so the two are the same.
        if let Some(title) = &title {
            if title.value() != open.title {
                title.set_value(&open.title);
            }
            title.set_read_only(!writable);
            super::autosize(title);
        }
        match self.editor() {
            Some(editor) => self.sync_editor(&editor),
            None => {
                if let Some(body) = &body {
                    if body.value() != open.body {
                        body.set_value(&open.body);
                    }
                    body.set_read_only(!writable);
                    super::autosize(body);
                }
                self.load_editor();
            }
        }
        let reading = preview || !writable;
        set_hidden(&by_id("page-editor"), reading);
        set_hidden(&by_id("page-preview"), !reading);
        if reading {
            self.patch(
                "page-preview",
                view::page_doc::document(&open.title, &open.body),
            );
        }
    }

    // ----- What a person does -----

    /// Handles a click on something of the wiki's; `false` when it is not one.
    pub(super) fn on_wiki_action(
        self: &std::rc::Rc<Self>,
        action: &str,
        element: &Element,
        event: &Event,
    ) -> bool {
        let attr = |name: &str| {
            element
                .get_attribute(&format!("data-{name}"))
                .unwrap_or_default()
        };
        let space = || attr("space").parse::<SpaceId>().ok();
        let page = || attr("page").parse::<PageId>().ok();
        let note = || attr("note").parse::<PageNoteId>().ok();
        let user = || attr("user").parse::<UserId>().ok();
        match action {
            "wiki" => {
                let place = match attr("place").as_str() {
                    "pages" => Some(Wiki::Pages(None)),
                    "space-pages" => space().map(|s| Wiki::Pages(Some(s))),
                    "files" => Some(Wiki::Files),
                    "trash" => Some(Wiki::Trash),
                    "activity" => Some(Wiki::Activity),
                    "inbox" => Some(Wiki::Inbox),
                    "spaces" => Some(Wiki::Spaces),
                    "space" => space().map(Wiki::Space),
                    _ => None,
                };
                if let Some(place) = place {
                    self.go_wiki(place);
                }
            }
            "wiki-spaces" => self.go_wiki(Wiki::Spaces),
            "wiki-new-page" => {
                // Into the space being looked at when the person can write there, else their own.
                let chosen = match self.wiki() {
                    Some(Wiki::Pages(Some(id))) => Some(id),
                    _ => None,
                };
                let space = chosen.filter(|id| {
                    self.core
                        .borrow()
                        .spaces()
                        .get(*id)
                        .is_some_and(|s| s.can_edit)
                });
                if let Some(Wiki::Page(_)) = self.wiki() {
                    self.dispatch(Input::ClosePage);
                }
                self.new_page_wanted.set(true);
                self.ui.borrow_mut().sidebar_open = false;
                self.dispatch(Input::CreatePage {
                    space,
                    title: String::new(),
                });
            }
            "open-page" => {
                event.prevent_default();
                if let Some(id) = page() {
                    self.go_wiki(Wiki::Page(id));
                }
            }
            "new-space" => {
                self.ui.borrow_mut().new_space = true;
                self.focus_after.set(Some("#space-form input[name=name]"));
            }
            "cancel-new-space" => self.ui.borrow_mut().new_space = false,
            "files-kind" => {
                let kind = match attr("kind").as_str() {
                    "image" => lazy_protocol::PageFileKind::Image,
                    "document" => lazy_protocol::PageFileKind::Document,
                    _ => lazy_protocol::PageFileKind::Any,
                };
                let query = self.ui.borrow().wiki_query.clone();
                self.dispatch(Input::SearchFiles { query, kind });
            }
            "restore-page" => {
                if let Some(page) = page() {
                    self.dispatch(Input::RestorePage { page });
                }
            }
            "purge-page" => {
                if let Some(page) = page()
                    && confirm(&format!(
                        "Delete “{}” for good? Its history, notes, and files go with it.",
                        attr("title")
                    ))
                {
                    self.dispatch(Input::PurgePage { page });
                }
            }
            "delete-file" => {
                if let Ok(file) = attr("file").parse()
                    && confirm(&format!("Delete {} from its page?", attr("name")))
                {
                    self.dispatch(Input::DeletePageFile(file));
                }
            }
            "older-activity" => self.dispatch(Input::LoadMorePageAudit),
            "inbox-done" => self.dispatch(Input::ShowDoneNotes(attr("done") == "true")),
            "finish-note" => {
                if let Some(note) = note() {
                    self.dispatch(Input::FinishNote {
                        note,
                        done: attr("done") == "true",
                    });
                }
            }
            "remove-note" => {
                if let Some(note) = note()
                    && confirm("Delete this note and its replies?")
                {
                    self.dispatch(Input::RemoveNote { note });
                }
            }
            "delete-space" => {
                if let Some(space) = space()
                    && confirm(&format!("Delete the space “{}”?", attr("name")))
                {
                    self.dispatch(Input::DeleteSpace { space });
                }
            }
            "remove-member" => {
                if let (Some(space), Some(user)) = (space(), user()) {
                    let me = self.core.borrow().me().map(|me| me.id) == Some(user);
                    if !me || confirm("Leave this space? You may lose access to its pages.") {
                        self.dispatch(Input::SetSpaceMember {
                            space,
                            user,
                            role: None,
                        });
                    }
                }
            }
            "page-notes" | "page-history" => {
                let panel = if action == "page-notes" {
                    PagePanel::Notes
                } else {
                    PagePanel::History
                };
                let was = self.ui.borrow().page_panel;
                let now = if was == Some(panel) {
                    None
                } else {
                    Some(panel)
                };
                self.ui.borrow_mut().page_panel = now;
                if was == Some(PagePanel::History) && now != was {
                    self.dispatch(Input::CloseVersions);
                }
                if now == Some(PagePanel::History) {
                    self.dispatch(Input::OpenVersions);
                }
            }
            "close-panel" => {
                let was = self.ui.borrow_mut().page_panel.take();
                self.ui.borrow_mut().note_quote = None;
                if was == Some(PagePanel::History) {
                    self.dispatch(Input::CloseVersions);
                }
            }
            "page-preview" => {
                let mut ui = self.ui.borrow_mut();
                ui.page_preview = !ui.page_preview;
            }
            "page-menu" => {
                let mut ui = self.ui.borrow_mut();
                ui.page_menu = !ui.page_menu;
            }
            "move-page" => {
                self.ui.borrow_mut().page_menu = false;
                if let Some(to) = space() {
                    self.dispatch(Input::MovePage { to });
                }
            }
            "trash-page" => {
                self.ui.borrow_mut().page_menu = false;
                if let Some(page) = page()
                    && confirm("Move this page to the trash? It can be brought back for 30 days.")
                {
                    self.dispatch(Input::TrashPage { page });
                }
            }
            "reload-page" => self.dispatch(Input::ReloadPage),
            "copy-page" => {
                let body = self
                    .core
                    .borrow()
                    .open_page()
                    .map(|open| open.body.clone())
                    .unwrap_or_default();
                copy_text(&body);
            }
            "start-note" => self.start_note(),
            "cancel-note" => self.ui.borrow_mut().note_quote = None,
            "select-version" => {
                if let Ok(version) = attr("version").parse::<PageVersionId>() {
                    self.dispatch(Input::SelectVersion { version });
                }
            }
            "restore-version" => {
                if confirm(
                    "Make this version the page? The page as it is now is kept in the history.",
                ) {
                    self.dispatch(Input::RestoreVersion);
                }
            }
            "dismiss-upload" => {
                if let Ok(file) = attr("file").parse() {
                    self.dispatch(Input::DismissPageUpload(file));
                }
            }
            "copy-code" => {
                let text = element
                    .closest(".code-block")
                    .ok()
                    .flatten()
                    .and_then(|block| block.query_selector("code").ok().flatten())
                    .and_then(|code| code.text_content())
                    .unwrap_or_default();
                copy_text(&text);
            }
            _ => return false,
        }
        self.request_frame();
        true
    }

    /// The words chosen in the page become the quote of a new note.
    fn start_note(self: &std::rc::Rc<Self>) {
        let (text, start, end) = match self.editor() {
            Some(editor) => {
                let text = self
                    .core
                    .borrow()
                    .open_page()
                    .map(|open| open.body.clone())
                    .unwrap_or_default();
                let range = js_sys::Array::from(&call(&editor, "selection", &[]));
                let at = |i| range.get(i).as_f64().unwrap_or(0.0) as u32;
                (text, at(0), at(1))
            }
            None => {
                let Some(body) = textarea("page-body") else {
                    return;
                };
                let start = body.selection_start().ok().flatten().unwrap_or(0);
                let end = body.selection_end().ok().flatten().unwrap_or(0);
                (body.value(), start, end)
            }
        };
        let (from, to) = (
            byte_offset(&text, start.min(end)),
            byte_offset(&text, start.max(end)),
        );
        let quote = text[from..to].trim().to_owned();
        let mut ui = self.ui.borrow_mut();
        ui.page_panel = Some(PagePanel::Notes);
        if quote.is_empty() {
            ui.note_quote = None;
            drop(ui);
            if let Some(window) = web_sys::window() {
                let _ = window.alert_with_message("Select the words the note is about first.");
            }
            return;
        }
        ui.note_quote = Some(NoteQuote {
            quote,
            from: from as u32,
            to: to as u32,
        });
        drop(ui);
        self.focus_after.set(Some(".note-form textarea"));
    }

    /// Handles a form of the wiki's; `false` when it is not one.
    pub(super) fn on_wiki_submit(self: &std::rc::Rc<Self>, form: &Element) -> bool {
        let Some(kind) = form.get_attribute("data-form") else {
            return false;
        };
        let input = |name: &str| {
            form.query_selector(&format!("[name=\"{name}\"]"))
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        };
        let value = |name: &str| input(name).map(|f| f.value()).unwrap_or_default();
        let chosen = |name: &str| {
            form.query_selector(&format!("[name=\"{name}\"]:checked"))
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
                .map(|f| f.value())
                .unwrap_or_default()
        };
        let selected = |name: &str| {
            form.query_selector(&format!("select[name=\"{name}\"]"))
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
                .map(|s| s.value())
                .unwrap_or_default()
        };
        let space = form
            .get_attribute("data-space")
            .and_then(|s| s.parse::<SpaceId>().ok());
        match kind.as_str() {
            "new-space" => {
                let name = value("name");
                if name.trim().is_empty() {
                    return true;
                }
                let visibility = SpaceVisibility::parse(&chosen("visibility"))
                    .unwrap_or(SpaceVisibility::Visible);
                self.dispatch(Input::CreateSpace { name, visibility });
            }
            "space-general" => {
                if let Some(space) = space {
                    self.dispatch(Input::UpdateSpace {
                        space,
                        request: lazy_protocol::UpdateSpaceRequest {
                            name: Some(value("name")),
                            visibility: SpaceVisibility::parse(&chosen("visibility")),
                        },
                    });
                }
            }
            "add-member" => {
                if let (Some(space), Ok(user)) = (space, selected("user").parse::<UserId>()) {
                    let role = SpaceRole::parse(&selected("role")).unwrap_or(SpaceRole::Editor);
                    self.dispatch(Input::SetSpaceMember {
                        space,
                        user,
                        role: Some(role),
                    });
                }
            }
            "add-note" => {
                let body = form
                    .query_selector("textarea[name=body]")
                    .ok()
                    .flatten()
                    .and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
                    .map(|t| t.value())
                    .unwrap_or_default();
                let quote = self.ui.borrow_mut().note_quote.take();
                if let Some(quote) = quote
                    && !body.trim().is_empty()
                {
                    let assignee = selected("assignee").parse::<UserId>().ok();
                    self.dispatch(Input::AddNote {
                        quote: quote.quote,
                        from: quote.from,
                        to: quote.to,
                        body,
                        assignee,
                    });
                }
            }
            "reply-note" => {
                let note = form
                    .get_attribute("data-note")
                    .and_then(|n| n.parse::<PageNoteId>().ok());
                let body = value("body");
                if let Some(note) = note
                    && !body.trim().is_empty()
                {
                    if let Some(field) = input("body") {
                        field.set_value("");
                    }
                    self.dispatch(Input::AnswerNote { note, body });
                }
            }
            _ => return false,
        }
        self.request_frame();
        true
    }

    /// Handles typing in the wiki's own fields; `false` when the field is not one of them.
    pub(super) fn on_wiki_input(self: &std::rc::Rc<Self>, target: &Element) -> bool {
        match target.id().as_str() {
            "page-title" => {
                if let Some(field) = target.dyn_ref::<HtmlTextAreaElement>() {
                    // A title is one line.
                    let value = field.value();
                    let one_line = value.replace(['\n', '\r'], " ");
                    if one_line != value {
                        field.set_value(&one_line);
                    }
                    super::autosize(field);
                    self.dispatch(Input::EditPage {
                        title: Some(one_line),
                        body: None,
                    });
                    self.schedule_autosave();
                }
                true
            }
            "page-body" => {
                if let Some(field) = target.dyn_ref::<HtmlTextAreaElement>() {
                    super::autosize(field);
                    self.dispatch(Input::EditPage {
                        title: None,
                        body: Some(field.value()),
                    });
                    self.schedule_autosave();
                }
                true
            }
            "wiki-search" => {
                let Some(field) = target.dyn_ref::<HtmlInputElement>() else {
                    return true;
                };
                let text = field.value();
                self.ui.borrow_mut().wiki_query = text.clone();
                let epoch = self.search_epoch.get().wrapping_add(1);
                self.search_epoch.set(epoch);
                let this = self.clone();
                after(SEARCH_MS, move || {
                    if this.search_epoch.get() != epoch {
                        return;
                    }
                    match this.wiki() {
                        Some(Wiki::Files) => {
                            let kind = this
                                .core
                                .borrow()
                                .page_files()
                                .map(|view| view.kind)
                                .unwrap_or_default();
                            this.dispatch(Input::SearchFiles { query: text, kind });
                        }
                        Some(Wiki::Pages(_)) if text.trim().is_empty() => {
                            this.dispatch(Input::ClearPageSearch);
                        }
                        Some(Wiki::Pages(_)) => this.dispatch(Input::SearchPages(text)),
                        _ => {}
                    }
                });
                true
            }
            _ => false,
        }
    }

    /// A select of the wiki's changed (a member's role); `false` when it is not one.
    pub(super) fn on_wiki_change(self: &std::rc::Rc<Self>, target: &Element) -> bool {
        if target.get_attribute("data-action").as_deref() != Some("member-role") {
            return false;
        }
        let space = target
            .get_attribute("data-space")
            .and_then(|s| s.parse::<SpaceId>().ok());
        let user = target
            .get_attribute("data-user")
            .and_then(|s| s.parse::<UserId>().ok());
        let role = target
            .dyn_ref::<HtmlSelectElement>()
            .and_then(|s| SpaceRole::parse(&s.value()));
        if let (Some(space), Some(user), Some(role)) = (space, user, role) {
            self.dispatch(Input::SetSpaceMember {
                space,
                user,
                role: Some(role),
            });
        }
        true
    }

    /// The wiki's keys: save now, add a note, close the menu or panel. `true` when handled.
    pub(super) fn on_wiki_key(self: &std::rc::Rc<Self>, event: &web_sys::KeyboardEvent) -> bool {
        let Some(Wiki::Page(_)) = self.wiki() else {
            return false;
        };
        let command = event.ctrl_key() || event.meta_key();
        let key = event.key();
        if command && !event.shift_key() && key.eq_ignore_ascii_case("s") {
            self.dispatch(Input::SavePage);
            return true;
        }
        if command && event.alt_key() && (key.eq_ignore_ascii_case("m") || event.code() == "KeyM") {
            self.start_note();
            self.request_frame();
            return true;
        }
        if command && event.shift_key() && (key.eq_ignore_ascii_case("p") || event.code() == "KeyP")
        {
            let mut ui = self.ui.borrow_mut();
            ui.page_preview = !ui.page_preview;
            drop(ui);
            self.request_frame();
            return true;
        }
        if key == "Escape" {
            let mut ui = self.ui.borrow_mut();
            if ui.page_menu {
                ui.page_menu = false;
                drop(ui);
                self.request_frame();
                return true;
            }
        }
        // Enter in the title goes to the body.
        if key == "Enter"
            && document()
                .active_element()
                .is_some_and(|e| e.id() == "page-title")
        {
            match self.editor() {
                Some(editor) => {
                    call(&editor, "focus", &[]);
                }
                None => {
                    if let Some(body) = textarea("page-body") {
                        let _ = body.focus();
                        let _ = body.set_selection_range(0, 0);
                    }
                }
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::byte_offset;

    #[test]
    fn utf16_positions_become_byte_offsets() {
        let text = "aé😀b";
        assert_eq!(byte_offset(text, 0), 0);
        assert_eq!(byte_offset(text, 1), 1);
        assert_eq!(byte_offset(text, 2), 3);
        assert_eq!(
            byte_offset(text, 4),
            7,
            "the emoji is two units and four bytes"
        );
        assert_eq!(byte_offset(text, 5), 8);
        assert_eq!(byte_offset(text, 99), 8);
    }
}
