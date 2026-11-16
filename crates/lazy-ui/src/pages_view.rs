//! Pages (D42): a channel's pages in place of the conversation, and the page that is open.
//!
//! The list shows each page's title, the start of its body, and when it changed; a click opens
//! it. An open page is a title and a body that the person edits, with a status that says whether
//! the edits are saved. For now the body is plain markdown text; the block editor comes later
//! (Phase 8, task 8.2).
//!
//! # Keyboard
//!
//! Escape closes the open page (asking nothing: its unsaved edits are kept in the page until
//! then), or the view when no page is open. Cmd/Ctrl+S saves. Tab order: New page, the rows,
//! Close; in a page, Back, Save, Reload, Move to trash, the title, the body.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, IntoElement,
    KeyDownEvent, ParentElement, Render, Role, Styled, Subscription, Window, div, prelude::*, px,
};
use jiff::Zoned;
use jiff::tz::TimeZone;
use lazy_client_core::{
    Change, ClientCore, ImageState, Input, MoveState, NotesLoad, OpenPage, PageLoad,
    PageUploadState, RestoreState, SaveState, VersionPreview, VersionsLoad, VersionsView,
};
use lazy_domain::page_markdown::PageDocument;
use lazy_domain::{AttachmentId, ConversationId, PageId, PageVersionId};
use lazy_protocol::PageSummary;

use crate::app_model::{AppEvent, AppModel};
use crate::form::{self, ButtonKind};
use crate::image_store::{ImageKey, ImageStore, Slot, Source, THUMBNAIL_EDGE};
use crate::inbox_view::note_block;
use crate::page_commands::{self, AtTrigger, BlockCommand, SlashTrigger};
use crate::page_history::{group_by_day, reason_label};
use crate::page_notes_view::{NotesEvent, PageNotesPanel};
use crate::page_preview::{
    CopyHandler, FileLinkHandler, PageLinkHandler, PreviewImage, PreviewProps, file_images,
    render_page,
};
use crate::states;
use crate::text_input::{
    FormatMarkers, SubmitChord, SuggestionKey, TextInput, TextInputEvent, TextInputOptions,
};
use crate::theme::Theme;
use crate::time_fmt::{ago_label, clock_label, day_label, to_zoned};

/// How long after the last change to the search text the search is asked for.
pub const SEARCH_DELAY: Duration = Duration::from_millis(250);

/// How long after the last edit the page is saved by itself.
pub const AUTOSAVE_DELAY: Duration = Duration::from_millis(800);

/// The slash menu while it is showing.
#[derive(Debug, Clone)]
struct SlashMenu {
    trigger: SlashTrigger,
    items: Vec<&'static BlockCommand>,
    selected: usize,
}

/// The `@` picker while it is showing.
#[derive(Debug, Clone)]
struct AtMenu {
    trigger: AtTrigger,
    selected: usize,
}

/// The words a link is being made for, and where they are in the body.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LinkDraft {
    from: usize,
    to: usize,
    text: String,
}

/// How long after the last change to the picker's text the pages are asked for.
const AT_DELAY: Duration = Duration::from_millis(250);

/// What a code block's Copy button does: puts the code on the clipboard.
fn copy_handler() -> CopyHandler {
    std::rc::Rc::new(|text, _window, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
    })
}

/// What the pages view asks the shell to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagesEvent {
    /// Escape or Close: leave the view and give the keyboard back.
    Close,
    /// A search result in another channel: go there and open the page.
    OpenElsewhere {
        conversation: ConversationId,
        page: PageId,
    },
}

/// The words for where an open page's save has got to.
pub fn save_status(open: &OpenPage) -> String {
    match (&open.save, open.has_unsaved()) {
        (SaveState::Saving, _) => "Saving…".to_owned(),
        (SaveState::Conflict, _) => "Changed elsewhere. Reload to get the latest.".to_owned(),
        (SaveState::Failed(reason), _) => {
            format!("Not saved. {}", states::sentence(reason))
        }
        (SaveState::Idle, true) => "Unsaved".to_owned(),
        (SaveState::Idle, false) => "Saved".to_owned(),
    }
}

pub struct PagesView {
    model: Entity<AppModel>,
    conversation: Option<ConversationId>,
    title_input: Entity<TextInput>,
    body_input: Entity<TextInput>,
    /// The body the preview was read from, and what was read, so a render that changes nothing
    /// in the text does not read it again.
    preview_text: String,
    preview_doc: PageDocument,
    /// Counts edits that want saving; a timer saves only if no later edit has come.
    autosave_epoch: u64,
    /// The chosen version's text, read into blocks, so a render that changes nothing does not
    /// read it again.
    version_doc: Option<(PageVersionId, PageDocument)>,
    /// The notes on the open page, as a panel beside it.
    notes_panel: Entity<PageNotesPanel>,
    notes_open: bool,
    /// The rendered page shows in place of the source.
    preview_open: bool,
    /// A page was just made here: put the caret in its title when it opens.
    focus_title_next: bool,
    /// The page made here that has had nothing written in it; leaving it empty discards it.
    fresh_page: Option<PageId>,
    /// The "…" menu (Move, Move to trash) is showing.
    more_open: bool,
    more_focus: FocusHandle,
    preview_focus: FocusHandle,
    /// One tab stop for each of Pages, Files, Activity, Trash.
    tab_focus: Vec<FocusHandle>,
    /// Files whose link or picture has been written into the page, so each is written once.
    uploads_inserted: std::collections::HashSet<AttachmentId>,
    /// The slash menu, while a `/` at the start of a line is being typed.
    slash: Option<SlashMenu>,
    /// The `@` picker of pages, while an `@` that starts a word is being typed.
    at: Option<AtMenu>,
    /// Counts changes to the picker's text; a timer asks only if no later change has come.
    at_epoch: u64,
    /// The link bar, while a link is being made.
    link: Option<LinkDraft>,
    link_input: Entity<TextInput>,
    link_error: Option<&'static str>,
    link_apply_focus: FocusHandle,
    link_cancel_focus: FocusHandle,
    /// The channel's trash is showing instead of its pages.
    showing_trash: bool,
    /// The library of the workspace's files is showing instead of the pages.
    showing_files: bool,
    /// The record of what happened to pages is showing (admins and owners).
    showing_audit: bool,
    /// The name to look for among the files.
    files_input: Entity<TextInput>,
    files_epoch: u64,
    /// A file the person asked to remove and is being asked to confirm.
    confirming_file: Option<AttachmentId>,
    /// A trashed page the person asked to remove for good and is being asked to confirm.
    confirming_purge: Option<PageId>,
    /// The words to search the workspace's pages for.
    search_input: Entity<TextInput>,
    /// Counts changes to the search text; a timer asks only if no later change has come.
    search_epoch: u64,
    /// The channels a page can be moved to are showing.
    move_menu_open: bool,
    /// The list of languages for a code block is showing, and the hint when none is at the caret.
    language_menu_open: bool,
    language_hint: bool,
    move_focus: FocusHandle,
    /// Tab stops of the buttons on rows, handed out in order on each draw.
    row_focus: Vec<FocusHandle>,
    /// The person pressed Restore and is being asked to confirm.
    confirming_restore: bool,
    zone: TimeZone,
    new_focus: FocusHandle,
    close_focus: FocusHandle,
    back_focus: FocusHandle,
    reload_focus: FocusHandle,
    trash_focus: FocusHandle,
    retry_focus: FocusHandle,
    history_focus: FocusHandle,
    notes_focus: FocusHandle,
    restore_focus: FocusHandle,
    cancel_focus: FocusHandle,
    version_back_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PagesEvent> for PagesView {}

impl PagesView {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let title_input = cx.new(|cx| {
            TextInput::new(
                TextInputOptions::new("Untitled")
                    .accessible_label("Page title")
                    .single_line(true)
                    .font_scale(1.8)
                    .max_bytes(lazy_domain::page::TITLE_MAX * 4),
                cx,
            )
        });
        let body_input = cx.new(|cx| {
            TextInput::new(
                TextInputOptions::new("Start writing, or type / for headings, lists and files")
                    .accessible_label("Page body")
                    // Enter writes a new line (Cmd/Ctrl+Enter would submit, which a page does not need).
                    .submit_chord(SubmitChord::ModifierEnter)
                    // Pasting files or a picture adds them to the page.
                    .paste_attachments(true)
                    // Bold, italic, strikethrough, and code wrap the selection in the markers
                    // a page is written with (not the message syntax).
                    .formatting_shortcuts(true)
                    .format_markers(FormatMarkers::MARKDOWN)
                    // The page scrolls, not the input: it grows with what is written.
                    .max_lines(100_000)
                    .max_bytes(lazy_domain::page::BODY_MAX),
                cx,
            )
        });
        let changes = cx.subscribe_in(
            &model,
            window,
            |this, _model, event: &AppEvent, window, cx| {
                let AppEvent::Changed(changes) = event;
                if changes.iter().any(|change| {
                    matches!(
                        change,
                        Change::OpenPageChanged | Change::PagesChanged { .. }
                    )
                }) {
                    this.sync_inputs(cx);
                    this.focus_new_page_title(window, cx);
                }
                if changes
                    .iter()
                    .any(|change| matches!(change, Change::OpenPageChanged))
                {
                    this.autosave_if_wanted(cx);
                }
                this.follow_open_page_channel(cx);
                if changes
                    .iter()
                    .any(|change| matches!(change, Change::PageUploadsChanged))
                {
                    this.insert_finished_uploads(window, cx);
                }
                if this.model.read(cx).core().open_page().is_none() {
                    this.preview_open = false;
                    this.more_open = false;
                }
                if this.model.read(cx).core().open_page().is_none() && this.notes_open {
                    this.notes_open = false;
                    this.notes_panel.update(cx, |panel, cx| panel.reset(cx));
                }
                if changes
                    .iter()
                    .any(|change| matches!(change, Change::VersionsChanged))
                {
                    let chosen = this
                        .model
                        .read(cx)
                        .core()
                        .page_versions()
                        .is_some_and(|view| view.selected.is_some());
                    if !chosen {
                        this.confirming_restore = false;
                    }
                }
                cx.notify();
            },
        );
        let title_events = cx.subscribe_in(
            &title_input,
            window,
            |this, input, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => {
                    let title = input.read(cx).text().to_owned();
                    this.dispatch(
                        Input::EditPage {
                            title: Some(title),
                            body: None,
                        },
                        cx,
                    );
                }
                TextInputEvent::Submit | TextInputEvent::Tab { backwards: false } => {
                    this.body_input
                        .update(cx, |input, cx| input.focus(window, cx));
                }
                _ => {}
            },
        );
        let body_events = cx.subscribe_in(
            &body_input,
            window,
            |this, input, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => {
                    let body = input.read(cx).text().to_owned();
                    this.dispatch(
                        Input::EditPage {
                            title: None,
                            body: Some(body),
                        },
                        cx,
                    );
                    this.language_menu_open = false;
                    this.language_hint = false;
                    this.refresh_menus(cx);
                }
                TextInputEvent::Suggestion(key) => this.menu_key(*key, window, cx),
                TextInputEvent::PasteAttachments => this.paste_files(cx),
                _ => {}
            },
        );
        let search_input = cx.new(|cx| {
            TextInput::new(
                TextInputOptions::new("Search pages in this workspace")
                    .accessible_label("Search pages")
                    .single_line(true),
                cx,
            )
        });
        let search_events = cx.subscribe_in(
            &search_input,
            window,
            |this, _input, event: &TextInputEvent, _window, cx| {
                if matches!(event, TextInputEvent::Changed) {
                    this.search_changed(cx);
                }
            },
        );
        let files_input = cx.new(|cx| {
            TextInput::new(
                TextInputOptions::new("Search files by name")
                    .accessible_label("Search files")
                    .single_line(true),
                cx,
            )
        });
        let files_events = cx.subscribe_in(
            &files_input,
            window,
            |this, _input, event: &TextInputEvent, _window, cx| {
                if matches!(event, TextInputEvent::Changed) {
                    this.files_changed(cx);
                }
            },
        );
        let link_input = cx.new(|cx| {
            TextInput::new(
                TextInputOptions::new("https://")
                    .accessible_label("Link address")
                    .single_line(true),
                cx,
            )
        });
        let link_events = cx.subscribe_in(
            &link_input,
            window,
            |this, _input, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => this.apply_link(window, cx),
                TextInputEvent::Changed => {
                    this.link_error = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        let notes_panel = cx.new(|cx| PageNotesPanel::new(model.clone(), window, cx));
        let notes_events = cx.subscribe_in(
            &notes_panel,
            window,
            |this, _panel, event: &NotesEvent, window, cx| match event {
                NotesEvent::AddFromSelection => this.add_note_from_selection(window, cx),
            },
        );
        Self {
            model,
            conversation: None,
            title_input,
            body_input,
            preview_text: String::new(),
            preview_doc: PageDocument::default(),
            autosave_epoch: 0,
            version_doc: None,
            notes_panel,
            notes_open: false,
            preview_open: false,
            focus_title_next: false,
            fresh_page: None,
            more_open: false,
            more_focus: cx.focus_handle().tab_stop(true),
            preview_focus: cx.focus_handle().tab_stop(true),
            tab_focus: (0..4).map(|_| cx.focus_handle().tab_stop(true)).collect(),
            uploads_inserted: std::collections::HashSet::new(),
            slash: None,
            at: None,
            at_epoch: 0,
            link: None,
            link_input,
            link_error: None,
            link_apply_focus: cx.focus_handle().tab_stop(true),
            link_cancel_focus: cx.focus_handle().tab_stop(true),
            showing_trash: false,
            showing_files: false,
            showing_audit: false,
            files_input,
            files_epoch: 0,
            confirming_file: None,
            confirming_purge: None,
            search_input,
            search_epoch: 0,
            move_menu_open: false,
            language_menu_open: false,
            language_hint: false,
            move_focus: cx.focus_handle().tab_stop(true),
            row_focus: Vec::new(),
            confirming_restore: false,
            zone: TimeZone::system(),
            new_focus: cx.focus_handle().tab_stop(true),
            close_focus: cx.focus_handle().tab_stop(true),
            back_focus: cx.focus_handle().tab_stop(true),
            reload_focus: cx.focus_handle().tab_stop(true),
            trash_focus: cx.focus_handle().tab_stop(true),
            retry_focus: cx.focus_handle().tab_stop(true),
            history_focus: cx.focus_handle().tab_stop(true),
            notes_focus: cx.focus_handle().tab_stop(true),
            restore_focus: cx.focus_handle().tab_stop(true),
            cancel_focus: cx.focus_handle().tab_stop(true),
            version_back_focus: cx.focus_handle().tab_stop(true),
            _subscriptions: vec![
                changes,
                title_events,
                body_events,
                notes_events,
                search_events,
                files_events,
                link_events,
            ],
        }
    }

    // ----- For the shell and tests -----

    /// Shows the pages of `conversation`, asking for them afresh, with the keyboard on New page.
    pub fn reset(
        &mut self,
        conversation: ConversationId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.conversation = Some(conversation);
        self.dispatch(Input::LoadPages { conversation }, cx);
        window.focus(&self.new_focus, cx);
        cx.notify();
    }

    /// The conversation whose pages are shown.
    pub fn conversation(&self) -> Option<ConversationId> {
        self.conversation
    }

    /// The title and body inputs' text, for tests.
    pub fn input_texts(&self, cx: &gpui::App) -> (String, String) {
        (
            self.title_input.read(cx).text().to_owned(),
            self.body_input.read(cx).text().to_owned(),
        )
    }

    /// The title input and the body input, for tests that type.
    pub fn inputs(&self) -> (Entity<TextInput>, Entity<TextInput>) {
        (self.title_input.clone(), self.body_input.clone())
    }

    // ----- Reading the core -----

    fn dispatch(&self, input: Input, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.dispatch(input, cx));
    }

    /// Makes the inputs say what the core holds when the two differ. Typing reaches the core as
    /// it happens, so they differ only when the core replaced the text itself: a page that has
    /// just arrived, a reload, or a restored version. (Setting an input's text does not count as
    /// typing, so this does not feed back, and it leaves the caret and undo alone when the text
    /// is already the same.)
    fn sync_inputs(&mut self, cx: &mut Context<Self>) {
        let target = {
            let core = self.model.read(cx).core();
            match core.open_page() {
                Some(open) if open.load == PageLoad::Ready => {
                    Some((open.title.clone(), open.body.clone()))
                }
                _ => None,
            }
        };
        let Some((title, body)) = target else {
            return;
        };
        if self.title_input.read(cx).text() != title {
            self.title_input
                .update(cx, |input, cx| input.set_text(&title, cx));
        }
        if self.body_input.read(cx).text() != body {
            self.body_input
                .update(cx, |input, cx| input.set_text(&body, cx));
        }
    }

    /// A page just made here has opened: the caret goes to its title, ready to write.
    fn focus_new_page_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_title_next {
            return;
        }
        let ready = self.model.read(cx).core().open_page().and_then(|open| {
            (open.load == PageLoad::Ready && open.title.trim().is_empty() && open.body.is_empty())
                .then_some(open.id)
        });
        if let Some(id) = ready {
            self.focus_title_next = false;
            self.fresh_page = Some(id);
            self.title_input
                .update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// Saves the open page by itself shortly after the last edit. Called whenever the page
    /// changes: an edit starts the wait over, and edits made while a save was on its way get
    /// their own save when it settles. A save that failed waits for the next edit, so a refusal
    /// is not asked again and again.
    fn autosave_if_wanted(&mut self, cx: &mut Context<Self>) {
        let wanted = self.model.read(cx).core().open_page().is_some_and(|open| {
            open.load == PageLoad::Ready && open.save == SaveState::Idle && open.has_unsaved()
        });
        if !wanted {
            return;
        }
        self.autosave_epoch += 1;
        let epoch = self.autosave_epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            this.update(cx, |view, cx| {
                if view.autosave_epoch == epoch {
                    view.dispatch(Input::SavePage, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn can_write(&self, cx: &gpui::App) -> bool {
        let core = self.model.read(cx).core();
        self.conversation
            .and_then(|id| core.conversation(id))
            .is_some_and(|conversation| !conversation.archived)
    }

    fn place(&self, cx: &gpui::App) -> String {
        let core: &ClientCore = self.model.read(cx).core();
        self.conversation
            .and_then(|id| core.conversation(id))
            .map_or_else(
                || "Wiki".to_owned(),
                |conversation| {
                    format!(
                        "Wiki in {}",
                        crate::saved_view::place_label(core, conversation)
                    )
                },
            )
    }

    // ----- Acting -----

    fn new_page(&mut self, cx: &mut Context<Self>) {
        if let Some(conversation) = self.conversation {
            self.focus_title_next = true;
            self.dispatch(
                Input::CreatePage {
                    conversation,
                    title: String::new(),
                },
                cx,
            );
        }
    }

    fn open(&mut self, page: PageId, cx: &mut Context<Self>) {
        self.dispatch(Input::OpenPage { page }, cx);
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A page made here and left empty is not worth keeping: it goes to the trash.
        let empty_new = self
            .model
            .read(cx)
            .core()
            .open_page()
            .filter(|open| {
                Some(open.id) == self.fresh_page
                    && open.title.trim().is_empty()
                    && open.body.trim().is_empty()
            })
            .map(|open| open.id);
        self.fresh_page = None;
        if let Some(page) = empty_new {
            self.dispatch(Input::TrashPage { page }, cx);
            window.focus(&self.new_focus, cx);
            return;
        }
        self.dispatch(Input::ClosePage, cx);
        window.focus(&self.new_focus, cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Input::SavePage, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Input::ReloadPage, cx);
    }

    fn trash(&mut self, page: PageId, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(Input::TrashPage { page }, cx);
        window.focus(&self.new_focus, cx);
    }

    fn toggle_history(&mut self, cx: &mut Context<Self>) {
        let open = self.model.read(cx).core().page_versions().is_some();
        self.confirming_restore = false;
        if !open {
            // One panel beside the page at a time.
            self.notes_open = false;
        }
        self.dispatch(
            if open {
                Input::CloseVersions
            } else {
                Input::OpenVersions
            },
            cx,
        );
    }

    /// The search text changed: ask for the search a moment after the last change, or end it at
    /// once when the text is gone.
    fn search_changed(&mut self, cx: &mut Context<Self>) {
        self.search_epoch += 1;
        let epoch = self.search_epoch;
        let text = self.search_input.read(cx).text().trim().to_owned();
        if text.is_empty() {
            self.dispatch(Input::ClearPageSearch, cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            this.update(cx, |view, cx| {
                if view.search_epoch == epoch {
                    view.dispatch(Input::SearchPages(text), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows or hides the slash menu and the `@` picker from what the body says at the caret.
    fn refresh_menus(&mut self, cx: &mut Context<Self>) {
        let (text, caret) = {
            let input = self.body_input.read(cx);
            (input.text().to_owned(), input.cursor())
        };
        let menu = page_commands::slash_trigger(&text, caret).and_then(|trigger| {
            let items = page_commands::matching(&trigger.query);
            (!items.is_empty()).then(|| SlashMenu {
                selected: self
                    .slash
                    .as_ref()
                    .map_or(0, |old| old.selected)
                    .min(items.len() - 1),
                trigger,
                items,
            })
        });
        self.slash = menu;
        // An `@` asks for a page, unless a slash command is showing.
        let at = if self.slash.is_some() {
            None
        } else {
            page_commands::at_trigger(&text, caret).map(|trigger| AtMenu {
                selected: self.at.as_ref().map_or(0, |old| old.selected),
                trigger,
            })
        };
        let query_changed = at.as_ref().map(|menu| menu.trigger.query.clone())
            != self.at.as_ref().map(|menu| menu.trigger.query.clone());
        self.at = at;
        if self.at.is_some() && query_changed {
            self.ask_for_pages(cx);
        } else if self.at.is_none() {
            self.at_epoch += 1;
        }
        let showing = self.slash.is_some() || self.at.is_some();
        self.body_input
            .update(cx, |input, _| input.set_suggestions_open(showing));
        cx.notify();
    }

    /// Asks the workspace for pages matching what follows the `@`, a moment after the last
    /// change. With nothing after it the channel's own pages are offered, which are already here.
    fn ask_for_pages(&mut self, cx: &mut Context<Self>) {
        self.at_epoch += 1;
        let epoch = self.at_epoch;
        let query = self
            .at
            .as_ref()
            .map(|menu| menu.trigger.query.trim().to_owned())
            .unwrap_or_default();
        if query.is_empty() {
            self.dispatch(Input::ClearPageSearch, cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AT_DELAY).await;
            this.update(cx, |view, cx| {
                if view.at_epoch == epoch && view.at.is_some() {
                    view.dispatch(Input::SearchPages(query), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The pages the `@` picker offers: this channel's pages when nothing follows the `@`, else
    /// what the search found. Never the page being written.
    fn at_items(&self, cx: &gpui::App) -> Vec<(PageId, String)> {
        let core = self.model.read(cx).core();
        let current = core.open_page().map(|open| open.id);
        let query = self
            .at
            .as_ref()
            .map(|menu| menu.trigger.query.trim().to_owned())
            .unwrap_or_default();
        let summaries: Vec<&PageSummary> = if query.is_empty() {
            self.conversation
                .and_then(|id| core.page_list(id))
                .map(|view| view.pages.iter().collect())
                .unwrap_or_default()
        } else {
            core.page_search()
                .map(|view| view.results.iter().collect())
                .unwrap_or_default()
        };
        summaries
            .into_iter()
            .filter(|page| Some(page.id) != current)
            .take(8)
            .map(|page| (page.id, page.title.clone()))
            .collect()
    }

    fn dismiss_at(&mut self, cx: &mut Context<Self>) {
        if self.at.take().is_some() {
            self.at_epoch += 1;
            self.dispatch(Input::ClearPageSearch, cx);
            self.body_input
                .update(cx, |input, _| input.set_suggestions_open(false));
            cx.notify();
        }
    }

    /// Writes a link to the chosen page in place of the `@` and what followed it.
    fn choose_page(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.at.clone() else {
            return;
        };
        let Some((page, title)) = self.at_items(cx).into_iter().nth(index) else {
            return;
        };
        let caret = self.body_input.read(cx).cursor();
        let address = lazy_domain::page::page_link(page);
        let Ok(link) = page_commands::link_markdown(&title, &address) else {
            return;
        };
        self.at = None;
        self.at_epoch += 1;
        self.dispatch(Input::ClearPageSearch, cx);
        let (start, after) = (menu.trigger.start, menu.trigger.start + link.len());
        self.body_input.update(cx, |input, cx| {
            input.set_suggestions_open(false);
            input.replace_range(start..caret, &link, window, cx);
            input.set_selection(after, after, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    // ----- Links -----

    /// Opens the link bar for the words selected in the body (or, with none, for a new link).
    fn start_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).core().open_page().is_none() {
            return;
        }
        let (from, to, text) = {
            let input = self.body_input.read(cx);
            let (anchor, head) = input.selection();
            let (from, to) = (anchor.min(head), anchor.max(head));
            (
                from,
                to,
                input.text().get(from..to).unwrap_or_default().to_owned(),
            )
        };
        self.link = Some(LinkDraft { from, to, text });
        self.link_error = None;
        self.link_input.update(cx, |input, cx| input.clear(cx));
        self.link_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn apply_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.link.clone() else {
            return;
        };
        let address = self.link_input.read(cx).text().to_owned();
        match page_commands::link_markdown(&draft.text, &address) {
            Err(reason) => {
                self.link_error = Some(reason);
                // Back to the address, so it can be corrected without reaching for the mouse.
                self.link_input
                    .update(cx, |input, cx| input.focus(window, cx));
                cx.notify();
            }
            Ok(markdown) => {
                self.link = None;
                self.link_error = None;
                let after = draft.from + markdown.len();
                self.body_input.update(cx, |input, cx| {
                    input.replace_range(draft.from..draft.to, &markdown, window, cx);
                    input.set_selection(after, after, cx);
                    input.focus(window, cx);
                });
                cx.notify();
            }
        }
    }

    fn cancel_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.link.take().is_some() {
            self.link_error = None;
            self.body_input
                .update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
        }
    }

    /// A link to a page was clicked: save what is being written, then go to the page.
    fn follow_page_link(&mut self, page: PageId, cx: &mut Context<Self>) {
        // Closing sends edits that were not saved; opening the page replaces this one.
        self.dispatch(Input::ClosePage, cx);
        self.dispatch(Input::OpenPage { page }, cx);
    }

    /// The handler the preview calls for a click on a link to a page.
    fn page_link_handler(&self, cx: &mut Context<Self>) -> PageLinkHandler {
        let this = cx.entity().downgrade();
        std::rc::Rc::new(move |page, _window, cx| {
            this.update(cx, |view, cx| view.follow_page_link(page, cx))
                .ok();
        })
    }

    fn dismiss_slash(&mut self, cx: &mut Context<Self>) {
        if self.slash.take().is_some() {
            self.body_input
                .update(cx, |input, _| input.set_suggestions_open(false));
            cx.notify();
        }
    }

    fn menu_key(&mut self, key: SuggestionKey, window: &mut Window, cx: &mut Context<Self>) {
        if self.at.is_some() {
            let count = self.at_items(cx).len();
            let Some(menu) = self.at.as_mut() else {
                return;
            };
            match key {
                SuggestionKey::Up if count > 0 => {
                    menu.selected = menu.selected.checked_sub(1).unwrap_or(count - 1);
                    cx.notify();
                }
                SuggestionKey::Down if count > 0 => {
                    menu.selected = (menu.selected + 1) % count;
                    cx.notify();
                }
                SuggestionKey::Accept if count > 0 => {
                    let chosen = menu.selected.min(count - 1);
                    self.choose_page(chosen, window, cx);
                }
                _ => {}
            }
            return;
        }
        let Some(menu) = self.slash.as_mut() else {
            return;
        };
        match key {
            SuggestionKey::Up => {
                menu.selected = menu.selected.checked_sub(1).unwrap_or(menu.items.len() - 1);
                cx.notify();
            }
            SuggestionKey::Down => {
                menu.selected = (menu.selected + 1) % menu.items.len();
                cx.notify();
            }
            SuggestionKey::Accept => {
                let chosen = menu.selected;
                self.choose_slash(chosen, window, cx);
            }
        }
    }

    /// Writes the chosen command's markdown in place of the slash and what was typed after it.
    fn choose_slash(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.slash.take() else {
            return;
        };
        let Some(command) = menu.items.get(index) else {
            return;
        };
        let caret = self.body_input.read(cx).cursor();
        let edit = page_commands::apply(&menu.trigger, caret, command);
        self.body_input.update(cx, |input, cx| {
            input.set_suggestions_open(false);
            input.replace_range(edit.replace.clone(), edit.with, window, cx);
            input.set_selection(edit.caret, edit.caret, cx);
            input.focus(window, cx);
        });
        if edit.attach {
            self.attach_files(cx);
        }
        cx.notify();
    }

    /// A page that arrived in another channel than the one showing (opened by a link) takes the
    /// view there.
    fn follow_open_page_channel(&mut self, cx: &mut Context<Self>) {
        let found = self.model.read(cx).core().open_page().and_then(|open| {
            open.page
                .as_ref()
                .map(|page| (page.conversation_id, page.id))
        });
        if let Some((conversation, page)) = found
            && Some(conversation) != self.conversation
        {
            cx.emit(PagesEvent::OpenElsewhere { conversation, page });
        }
    }

    /// Wraps the selected words in a mark, as the formatting keys do.
    fn format_selection(
        &mut self,
        open: &'static str,
        close: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.body_input.update(cx, |input, cx| {
            input.wrap_selection(open, close, window, cx);
            input.focus(window, cx);
        });
    }

    /// The language button: opens the list for the code block at the caret, or says there is none.
    pub fn toggle_language_menu(&mut self, cx: &mut Context<Self>) {
        let (text, caret) = {
            let input = self.body_input.read(cx);
            (input.text().to_owned(), input.cursor())
        };
        if page_commands::fence_at(&text, caret).is_some() {
            self.language_menu_open = !self.language_menu_open;
            self.language_hint = false;
        } else {
            self.language_menu_open = false;
            self.language_hint = true;
        }
        cx.notify();
    }

    /// Sets the language of the code block at the caret by rewriting its opening line.
    fn choose_language(
        &mut self,
        language: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.language_menu_open = false;
        let (text, caret) = {
            let input = self.body_input.read(cx);
            (input.text().to_owned(), input.cursor())
        };
        if let Some(fence) = page_commands::fence_at(&text, caret) {
            let line = format!(
                "{}{}{}",
                " ".repeat(fence.indent),
                "`".repeat(fence.ticks),
                language
            );
            let after = if caret >= fence.open.end {
                caret + line.len() - fence.open.len()
            } else {
                caret.min(fence.open.start + line.len())
            };
            self.body_input.update(cx, |input, cx| {
                input.replace_range(fence.open.clone(), &line, window, cx);
                input.set_selection(after, after, cx);
                input.focus(window, cx);
            });
        }
        cx.notify();
    }

    /// The row of buttons over the body that do what the formatting keys do.
    fn format_bar(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let m = FormatMarkers::MARKDOWN;
        type Act = Box<dyn Fn(&mut PagesView, &mut Window, &mut Context<PagesView>)>;
        let marks: Vec<(&'static str, &'static str, &'static str, Act)> = vec![
            (
                "pages-format-bold",
                "Bold",
                "Bold",
                Box::new(move |v, w, cx| v.format_selection(m.bold.0, m.bold.1, w, cx)),
            ),
            (
                "pages-format-italic",
                "Italic",
                "Italic",
                Box::new(move |v, w, cx| v.format_selection(m.italic.0, m.italic.1, w, cx)),
            ),
            (
                "pages-format-strike",
                "Strikethrough",
                "Strike",
                Box::new(move |v, w, cx| v.format_selection(m.strike.0, m.strike.1, w, cx)),
            ),
            (
                "pages-format-code",
                "Code",
                "Code",
                Box::new(move |v, w, cx| {
                    if let Some((open, close)) = m.code {
                        v.format_selection(open, close, w, cx);
                    }
                }),
            ),
            (
                "pages-format-link",
                "Link",
                "Link",
                Box::new(|v, w, cx| v.start_link(w, cx)),
            ),
            (
                "pages-format-language",
                "Language of the code block",
                "Language",
                Box::new(|v, _, cx| v.toggle_language_menu(cx)),
            ),
            (
                "pages-format-file",
                "Add a file or picture",
                "File",
                Box::new(|v, _, cx| v.attach_files(cx)),
            ),
            (
                "pages-format-note",
                "Add a note about the selection",
                "Note",
                Box::new(|v, w, cx| v.add_note_from_selection(w, cx)),
            ),
        ];
        // The language is only for a code block, so it is offered only with the caret in one.
        let in_code_block = {
            let input = self.body_input.read(cx);
            page_commands::fence_at(input.text(), input.cursor()).is_some()
        };
        let buttons = marks
            .into_iter()
            .filter(|(id, ..)| {
                *id != "pages-format-language" || in_code_block || self.language_menu_open
            })
            .map(|(id, label, text, act)| {
                let to = this.clone();
                div()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .role(Role::Button)
                    .aria_label(label)
                    .px_2()
                    .py_0p5()
                    .rounded(theme.radii.small)
                    .text_size(theme.type_scale.small)
                    .text_color(colors.text_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(colors.surface_hover))
                    .on_click(move |_, window, cx| {
                        to.update(cx, |view, cx| act(view, window, cx)).ok();
                    })
                    .child(text)
            });
        let menu =
            self.language_menu_open.then(|| {
                let current = {
                    let input = self.body_input.read(cx);
                    page_commands::fence_at(input.text(), input.cursor())
                        .map(|fence| fence.language.to_ascii_lowercase())
                        .unwrap_or_default()
                };
                let rows = page_commands::CODE_LANGUAGES.iter().enumerate().map(
                    |(index, (label, name))| {
                        let to = this.clone();
                        let name: &'static str = name;
                        let chosen = !name.is_empty() && name == current
                            || (name.is_empty() && current.is_empty());
                        div()
                            .id(("pages-language", index))
                            .debug_selector(move || format!("pages-language-{index}"))
                            .role(Role::ListItem)
                            .aria_label(*label)
                            .px_2()
                            .py_1()
                            .rounded(theme.radii.small)
                            .cursor_pointer()
                            .text_color(colors.text)
                            .when(chosen, |d| d.bg(colors.selection))
                            .when(!chosen, |d| d.hover(move |s| s.bg(colors.surface_hover)))
                            .on_click(move |_, window, cx| {
                                to.update(cx, |view, cx| view.choose_language(name, window, cx))
                                    .ok();
                            })
                            .child(*label)
                    },
                );
                div()
                    .id("pages-language-menu")
                    .debug_selector(|| "pages-language-menu".into())
                    .role(Role::List)
                    .aria_label("Code language")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .p_1()
                    .rounded(theme.radii.medium)
                    .border_1()
                    .border_color(colors.border_strong)
                    .bg(colors.surface_raised)
                    .children(rows)
            });
        let hint: Option<gpui::Div> = None;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .debug_selector(|| "pages-format-bar".into())
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(buttons),
            )
            .children(menu)
            .children(hint)
            .into_any_element()
    }

    /// Asks for files with the system's chooser and adds each to the page.
    fn attach_files(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Add".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                this.update(cx, |view, cx| {
                    for path in paths {
                        let name = path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "file".to_owned());
                        view.dispatch(
                            Input::AttachFile {
                                name,
                                source: lazy_client_core::FileSource::Path(path),
                            },
                            cx,
                        );
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Ctrl/Cmd+V with files or a picture (and no text) on the clipboard.
    fn paste_files(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        match crate::attachments::classify_clipboard(&item) {
            Some(crate::attachments::Pasted::Files(paths)) => {
                for path in paths {
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "file".to_owned());
                    self.dispatch(
                        Input::AttachFile {
                            name,
                            source: lazy_client_core::FileSource::Path(path),
                        },
                        cx,
                    );
                }
            }
            Some(crate::attachments::Pasted::Image { bytes, format }) => {
                if let Ok(png) = crate::attachments::to_png(bytes, format) {
                    self.dispatch(
                        Input::AttachFile {
                            name: "pasted image.png".to_owned(),
                            source: lazy_client_core::FileSource::Bytes(
                                lazy_client_core::FileBytes::new(png),
                            ),
                        },
                        cx,
                    );
                }
            }
            None => {}
        }
    }

    /// Writes the link or picture of each file the server now has into the body, at the caret, and
    /// forgets the upload. A failed upload stays until it is dismissed.
    fn insert_finished_uploads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let done: Vec<lazy_protocol::Attachment> = self
            .model
            .read(cx)
            .core()
            .page_uploads()
            .iter()
            .filter_map(|upload| match &upload.state {
                PageUploadState::Done(attachment)
                    if !self.uploads_inserted.contains(&upload.attachment) =>
                {
                    Some(attachment.clone())
                }
                _ => None,
            })
            .collect();
        for attachment in done {
            self.uploads_inserted.insert(attachment.id);
            let address = lazy_domain::page::file_link(attachment.id);
            let label = attachment.name.replace('[', "\\[").replace(']', "\\]");
            let block = if attachment.media_type.starts_with("image/") {
                format!("![{label}]({address})")
            } else {
                format!("[{label}]({address})")
            };
            let (caret, before) = {
                let input = self.body_input.read(cx);
                let caret = input.cursor().min(input.text().len());
                (caret, input.text()[..caret].to_owned())
            };
            let text = page_commands::block_at_caret(&before, &block);
            let after = caret + text.len();
            self.body_input.update(cx, |input, cx| {
                input.replace_range(caret..caret, &text, window, cx);
                input.set_selection(after, after, cx);
            });
            self.dispatch(Input::DismissPageUpload(attachment.id), cx);
        }
    }

    /// The pictures of a page as far as they are known; asks for what is not, and decodes what has
    /// arrived, once the drawing is done.
    fn page_images(
        &mut self,
        ids: Vec<AttachmentId>,
        cx: &mut Context<Self>,
    ) -> std::rc::Rc<std::collections::HashMap<AttachmentId, PreviewImage>> {
        let mut known = std::collections::HashMap::new();
        let mut fetch: Vec<AttachmentId> = Vec::new();
        let mut decode: Vec<(ImageKey, Source)> = Vec::new();
        {
            let store = ImageStore::global(cx).read(cx);
            let core = self.model.read(cx).core();
            for id in ids {
                let key = ImageKey::Thumbnail(id);
                let shown = match store.get(&key) {
                    Some(Slot::Ready(decoded)) => {
                        PreviewImage::Ready(decoded.image.clone(), decoded.width, decoded.height)
                    }
                    Some(Slot::Failed(_)) => PreviewImage::Failed,
                    Some(Slot::Decoding) => PreviewImage::Loading,
                    None => match core.thumbnail(id) {
                        Some(ImageState::Ready(data)) => {
                            decode.push((key, Source::Data(data.clone())));
                            PreviewImage::Loading
                        }
                        Some(ImageState::Failed) => PreviewImage::Failed,
                        Some(ImageState::Loading) => PreviewImage::Loading,
                        None => {
                            fetch.push(id);
                            PreviewImage::Loading
                        }
                    },
                };
                known.insert(id, shown);
            }
        }
        if !fetch.is_empty() || !decode.is_empty() {
            let model = self.model.clone();
            cx.defer(move |cx| {
                model.update(cx, |model, cx| {
                    for id in fetch {
                        model.dispatch(Input::LoadThumbnail(id), cx);
                    }
                });
                ImageStore::global(cx).update(cx, |store, cx| {
                    for (key, source) in decode {
                        store.request(key, source, THUMBNAIL_EDGE, cx);
                    }
                });
            });
        }
        std::rc::Rc::new(known)
    }

    /// The handler the preview calls for a click on a link to a file: the files of the pages.
    fn file_link_handler(&self, cx: &mut Context<Self>) -> FileLinkHandler {
        let this = cx.entity().downgrade();
        std::rc::Rc::new(move |_file, _window, cx| {
            this.update(cx, |view, cx| view.show_library(cx)).ok();
        })
    }

    /// Leaves the open page (saving what is unsaved) for the library of the pages' files.
    fn show_library(&mut self, cx: &mut Context<Self>) {
        self.leave_audit(cx);
        self.dispatch(Input::ClosePage, cx);
        self.showing_trash = false;
        self.showing_files = true;
        self.dispatch(Input::OpenFiles, cx);
        cx.notify();
    }

    /// What is being added to the page, and why one could not be.
    fn uploads_bar(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let uploads = self.model.read(cx).core().page_uploads().to_vec();
        if uploads.is_empty() {
            return None;
        }
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let rows = uploads.into_iter().enumerate().map(|(index, upload)| {
            let id = upload.attachment;
            let to = this.clone();
            let (text, failed) = match &upload.state {
                PageUploadState::Uploading => (format!("Adding {}…", upload.name), false),
                PageUploadState::Done(_) => (format!("Added {}", upload.name), false),
                PageUploadState::Failed(reason) => (
                    format!("{} wasn't added. {}", upload.name, states::sentence(reason)),
                    true,
                ),
            };
            div()
                .debug_selector(move || format!("pages-upload-{index}"))
                .flex()
                .items_center()
                .gap_2()
                .text_size(theme.type_scale.small)
                .text_color(if failed {
                    colors.danger
                } else {
                    colors.text_muted
                })
                .child(div().flex_1().min_w_0().child(text))
                .children(failed.then(|| {
                    div()
                        .id(("pages-upload-dismiss", index))
                        .debug_selector(move || format!("pages-upload-dismiss-{index}"))
                        .role(Role::Button)
                        .aria_label("Dismiss")
                        .px_2()
                        .rounded(theme.radii.small)
                        .border_1()
                        .border_color(colors.border_strong)
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            to.update(cx, |view, cx| {
                                view.dispatch(Input::DismissPageUpload(id), cx)
                            })
                            .ok();
                        })
                        .child("Dismiss")
                }))
        });
        Some(
            div()
                .debug_selector(|| "pages-uploads".into())
                .flex()
                .flex_col()
                .gap_1()
                .children(rows)
                .into_any_element(),
        )
    }

    /// The name being looked for changed: ask a moment after the last change.
    fn files_changed(&mut self, cx: &mut Context<Self>) {
        self.files_epoch += 1;
        let epoch = self.files_epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            this.update(cx, |view, cx| {
                if view.files_epoch == epoch {
                    view.search_files(None, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Asks for the files named like the search box says, of the given kind (or the shown kind).
    fn search_files(&mut self, kind: Option<lazy_protocol::PageFileKind>, cx: &mut Context<Self>) {
        let query = self.files_input.read(cx).text().trim().to_owned();
        let kind = kind.unwrap_or_else(|| {
            self.model
                .read(cx)
                .core()
                .page_files()
                .map(|view| view.kind)
                .unwrap_or_default()
        });
        self.dispatch(Input::SearchFiles { query, kind }, cx);
    }

    fn leave_audit(&mut self, cx: &mut Context<Self>) {
        if self.showing_audit {
            self.showing_audit = false;
            self.dispatch(Input::ClosePageAudit, cx);
        }
    }

    pub fn toggle_audit(&mut self, cx: &mut Context<Self>) {
        if self.showing_audit {
            self.leave_audit(cx);
        } else {
            if self.showing_files {
                self.showing_files = false;
                self.dispatch(Input::CloseFiles, cx);
            }
            self.showing_trash = false;
            self.showing_audit = true;
            self.dispatch(Input::OpenPageAudit, cx);
        }
        cx.notify();
    }

    pub fn toggle_files(&mut self, cx: &mut Context<Self>) {
        self.leave_audit(cx);
        self.showing_trash = false;
        self.confirming_file = None;
        if self.showing_files {
            self.showing_files = false;
            self.dispatch(Input::CloseFiles, cx);
        } else {
            self.showing_files = true;
            self.dispatch(Input::OpenFiles, cx);
        }
        cx.notify();
    }

    /// The tab showing in the list: 0 Pages, 1 Files, 2 Activity, 3 Trash.
    fn current_tab(&self) -> usize {
        if self.showing_audit {
            2
        } else if self.showing_files {
            1
        } else if self.showing_trash {
            3
        } else {
            0
        }
    }

    fn select_tab(&mut self, tab: usize, cx: &mut Context<Self>) {
        let current = self.current_tab();
        if tab == current {
            return;
        }
        for t in [current, tab] {
            match t {
                1 => self.toggle_files(cx),
                2 => self.toggle_audit(cx),
                3 => self.toggle_trash(cx),
                _ => {}
            }
        }
    }

    fn toggle_trash(&mut self, cx: &mut Context<Self>) {
        self.leave_audit(cx);
        if self.showing_files {
            self.showing_files = false;
            self.dispatch(Input::CloseFiles, cx);
        }
        self.showing_trash = !self.showing_trash;
        self.confirming_purge = None;
        if self.showing_trash
            && let Some(conversation) = self.conversation
        {
            self.dispatch(Input::LoadTrash { conversation }, cx);
        }
        cx.notify();
    }

    /// Opens a search result: here if it is in this channel, else in its own.
    fn open_result(&mut self, conversation: ConversationId, page: PageId, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| input.clear(cx));
        self.dispatch(Input::ClearPageSearch, cx);
        if Some(conversation) == self.conversation {
            self.open(page, cx);
        } else {
            cx.emit(PagesEvent::OpenElsewhere { conversation, page });
        }
    }

    fn row_handle(&mut self, n: usize, cx: &mut Context<Self>) -> FocusHandle {
        while self.row_focus.len() <= n {
            self.row_focus.push(cx.focus_handle().tab_stop(true));
        }
        self.row_focus[n].clone()
    }

    fn toggle_move_menu(&mut self, cx: &mut Context<Self>) {
        self.move_menu_open = !self.move_menu_open;
        cx.notify();
    }

    fn move_to(&mut self, to: ConversationId, cx: &mut Context<Self>) {
        self.move_menu_open = false;
        self.dispatch(Input::MovePage { to }, cx);
    }

    fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_open = !self.preview_open;
        self.slash = None;
        self.at = None;
        cx.notify();
    }

    fn toggle_more(&mut self, cx: &mut Context<Self>) {
        self.more_open = !self.more_open;
        if !self.more_open {
            self.move_menu_open = false;
        }
        cx.notify();
    }

    fn toggle_notes(&mut self, cx: &mut Context<Self>) {
        self.notes_open = !self.notes_open;
        if self.notes_open && self.model.read(cx).core().page_versions().is_some() {
            self.dispatch(Input::CloseVersions, cx);
        }
        if !self.notes_open {
            self.notes_panel.update(cx, |panel, cx| panel.reset(cx));
        }
        cx.notify();
    }

    /// Starts a note about the words selected in the page's text.
    fn add_note_from_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).core().page_versions().is_some() {
            self.dispatch(Input::CloseVersions, cx);
        }
        self.notes_open = true;
        let (anchor, head, text) = {
            let input = self.body_input.read(cx);
            let (anchor, head) = input.selection();
            (anchor, head, input.text().to_owned())
        };
        let (from, to) = (anchor.min(head), anchor.max(head));
        let quote = text.get(from..to).unwrap_or_default().to_owned();
        if quote.trim().is_empty() {
            self.notes_panel
                .update(cx, |panel, cx| panel.nothing_selected(cx));
        } else {
            let (from, to) = (from as u32, to as u32);
            self.notes_panel.update(cx, |panel, cx| {
                panel.start_note(quote, from, to, window, cx)
            });
        }
        cx.notify();
    }

    fn choose_version(&mut self, version: PageVersionId, cx: &mut Context<Self>) {
        self.confirming_restore = false;
        self.dispatch(Input::SelectVersion { version }, cx);
    }

    fn leave_version(&mut self, cx: &mut Context<Self>) {
        self.confirming_restore = false;
        self.dispatch(Input::ClearVersion, cx);
    }

    fn ask_restore(&mut self, cx: &mut Context<Self>) {
        self.confirming_restore = true;
        cx.notify();
    }

    fn cancel_restore(&mut self, cx: &mut Context<Self>) {
        self.confirming_restore = false;
        cx.notify();
    }

    fn confirm_restore(&mut self, cx: &mut Context<Self>) {
        self.confirming_restore = false;
        self.dispatch(Input::RestoreVersion, cx);
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some(conversation) = self.conversation {
            self.dispatch(Input::LoadPages { conversation }, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if (modifiers.platform || modifiers.control) && key == "s" && !modifiers.shift {
            if self.model.read(cx).core().open_page().is_some() {
                self.save(cx);
                cx.stop_propagation();
            }
            return;
        }
        if (modifiers.platform || modifiers.control)
            && modifiers.shift
            && key == "p"
            && self.model.read(cx).core().open_page().is_some()
        {
            self.toggle_preview(cx);
            cx.stop_propagation();
            return;
        }
        if (modifiers.platform || modifiers.control)
            && modifiers.alt
            && key == "m"
            && self.model.read(cx).core().open_page().is_some()
        {
            self.add_note_from_selection(window, cx);
            cx.stop_propagation();
            return;
        }
        if (modifiers.platform || modifiers.control)
            && modifiers.alt
            && key == "k"
            && self.model.read(cx).core().open_page().is_some()
        {
            self.start_link(window, cx);
            cx.stop_propagation();
            return;
        }
        if modifiers.modified() || key != "escape" {
            return;
        }
        // Escape peels one layer: the slash menu, a chosen version, the history, the notes, the
        // page, then the list.
        if self.slash.is_some() {
            self.dismiss_slash(cx);
            cx.stop_propagation();
            return;
        }
        if self.at.is_some() {
            self.dismiss_at(cx);
            cx.stop_propagation();
            return;
        }
        if self.link.is_some() {
            self.cancel_link(window, cx);
            cx.stop_propagation();
            return;
        }
        let (history, chosen) = self
            .model
            .read(cx)
            .core()
            .page_versions()
            .map_or((false, false), |view| (true, view.selected.is_some()));
        if chosen {
            self.leave_version(cx);
        } else if history {
            self.toggle_history(cx);
        } else if self.notes_open {
            self.toggle_notes(cx);
        } else if self.model.read(cx).core().open_page().is_some() {
            self.back(window, cx);
        } else {
            cx.emit(PagesEvent::Close);
        }
        cx.stop_propagation();
    }

    // ----- Drawing -----

    fn header(&self, theme: &Theme, title: String, right: Vec<AnyElement>) -> AnyElement {
        let colors = theme.colors;
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .h(px(52.))
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .debug_selector(|| "pages-title".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(theme.type_scale.title)
                    .text_color(colors.text)
                    .child(title),
            )
            .children(right)
            .into_any_element()
    }

    fn list(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let writable = self.can_write(cx);
        let (pages, loaded, error): (Vec<PageSummary>, bool, Option<String>) = self
            .conversation
            .and_then(|id| self.model.read(cx).core().page_list(id))
            .map(|view| (view.pages.clone(), view.loaded, view.error.clone()))
            .unwrap_or_default();

        let new_to = this.clone();
        let close_to = this.clone();
        let tabs_to = this.clone();
        let showing_trash = self.showing_trash;
        let showing_files = self.showing_files;
        let showing_audit = self.showing_audit;
        let can_audit = self.model.read(cx).core().can_view_page_audit();
        // Pages, Files, Activity (for those who may see it), Trash: indexes into `select_tab`.
        let tab_ids: Vec<usize> = if can_audit {
            vec![0, 1, 2, 3]
        } else {
            vec![0, 1, 3]
        };
        let tab_names = ["Pages", "Files", "Activity", "Trash"];
        let current_tab = self.current_tab();
        let tab_buttons: Vec<AnyElement> = tab_ids
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let tab = *tab;
                let to = tabs_to.clone();
                form::button(
                    theme,
                    format!("pages-tabs-{index}"),
                    tab_names[tab],
                    if tab == current_tab {
                        ButtonKind::Secondary
                    } else {
                        ButtonKind::Ghost
                    },
                    true,
                    &self.tab_focus[tab],
                    move |_, cx| {
                        to.update(cx, |view, cx| view.select_tab(tab, cx)).ok();
                    },
                )
                .into_any_element()
            })
            .collect();
        let mut header_items = tab_buttons;
        header_items.extend([
            form::button(
                theme,
                "pages-new",
                "New page",
                ButtonKind::Primary,
                writable,
                &self.new_focus,
                move |_, cx| {
                    new_to.update(cx, |view, cx| view.new_page(cx)).ok();
                },
            )
            .into_any_element(),
            form::button(
                theme,
                "pages-close",
                "Close",
                ButtonKind::Secondary,
                true,
                &self.close_focus,
                move |_, cx| {
                    close_to.update(cx, |_, cx| cx.emit(PagesEvent::Close)).ok();
                },
            )
            .into_any_element(),
        ]);
        let header = self.header(theme, self.place(cx), header_items);

        let body = if let (Some(reason), true) = (&error, pages.is_empty()) {
            let retry_to = this.clone();
            note_block(
                theme,
                "pages-failed",
                Some("The pages didn't load"),
                states::sentence(reason),
                Some(
                    form::button(
                        theme,
                        "pages-retry",
                        states::TRY_AGAIN,
                        ButtonKind::Primary,
                        true,
                        &self.retry_focus,
                        move |_, cx| {
                            retry_to.update(cx, |view, cx| view.retry(cx)).ok();
                        },
                    )
                    .into_any_element(),
                ),
            )
        } else if !loaded {
            div()
                .debug_selector(|| "pages-loading".into())
                .p_4()
                .text_color(colors.text_muted)
                .child("Loading pages…")
                .into_any_element()
        } else if pages.is_empty() {
            note_block(
                theme,
                "pages-empty",
                Some("No pages yet"),
                if writable {
                    "Pages are longer documents that live in this channel.".to_owned()
                } else {
                    "Nobody has written a page here yet.".to_owned()
                },
                None,
            )
        } else {
            let now = Zoned::now();
            let rows = pages.iter().enumerate().map(|(index, page)| {
                let id = page.id;
                let open_to = this.clone();
                let updated = ago_label(&to_zoned(page.updated_at, &self.zone), &now);
                div()
                    .id(("pages-row", index))
                    .debug_selector(move || format!("pages-row-{index}"))
                    .role(Role::ListItem)
                    .aria_label(format!("{}. {}", page.title, page.excerpt))
                    .w_full()
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .rounded(theme.radii.medium)
                    .cursor_pointer()
                    .hover(move |s| s.bg(colors.surface_hover))
                    .on_click(move |_, _, cx| {
                        open_to.update(cx, |view, cx| view.open(id, cx)).ok();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors.text)
                                    .child(page.title.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(theme.type_scale.small)
                                    .text_color(colors.text_muted)
                                    .child(updated),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme.type_scale.small)
                            .text_color(colors.text_muted)
                            .child(page.excerpt.lines().next().unwrap_or("").to_owned()),
                    )
                    .into_any_element()
            });
            div()
                .id("pages-list")
                .debug_selector(|| "pages-list".into())
                .role(Role::List)
                .aria_label("Pages")
                .size_full()
                .overflow_y_scroll()
                .p_2()
                .children(rows)
                .into_any_element()
        };

        let searching = self.model.read(cx).core().page_search().is_some();
        let body = if showing_audit {
            self.audit_body(theme, cx)
        } else if showing_files {
            self.files_body(theme, cx)
        } else if searching {
            self.search_body(theme, cx)
        } else if showing_trash {
            self.trash_body(theme, writable, cx)
        } else {
            body
        };
        let search_row = div()
            .flex_none()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(colors.border)
            .debug_selector(|| "pages-search".into())
            .child(if showing_files {
                self.files_input.clone()
            } else {
                self.search_input.clone()
            });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .when(!showing_audit, |d| d.child(search_row))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// The slash menu's list, under the body.
    fn slash_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.slash.clone()?;
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let rows = menu.items.iter().enumerate().map(|(index, command)| {
            let to = this.clone();
            let chosen = index == menu.selected;
            div()
                .id(("pages-slash", index))
                .debug_selector(move || format!("pages-slash-{index}"))
                .role(Role::ListItem)
                .aria_label(format!("{}, {}", command.label, command.hint))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded(theme.radii.small)
                .cursor_pointer()
                .when(chosen, |d| d.bg(colors.selection))
                .when(!chosen, |d| d.hover(move |s| s.bg(colors.surface_hover)))
                .on_click(move |_, window, cx| {
                    to.update(cx, |view, cx| view.choose_slash(index, window, cx))
                        .ok();
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(colors.text)
                        .child(command.label),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(theme.type_scale.small)
                        .text_color(colors.text_muted)
                        .child(command.hint),
                )
        });
        Some(
            div()
                .id("pages-slash-menu")
                .debug_selector(|| "pages-slash-menu".into())
                .role(Role::List)
                .aria_label("Insert a block")
                .max_h(px(260.))
                .overflow_y_scroll()
                .p_1()
                .rounded(theme.radii.medium)
                .border_1()
                .border_color(colors.border_strong)
                .bg(colors.surface_raised)
                .children(rows)
                .into_any_element(),
        )
    }

    /// The `@` picker's list, under the body.
    fn at_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.at.clone()?;
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let items = self.at_items(cx);
        let waiting = !menu.trigger.query.trim().is_empty()
            && self
                .model
                .read(cx)
                .core()
                .page_search()
                .is_none_or(|view| view.load != NotesLoad::Ready);
        let rows: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(index, (_, title))| {
                let to = this.clone();
                let chosen = index == menu.selected.min(items.len().saturating_sub(1));
                div()
                    .id(("pages-at", index))
                    .debug_selector(move || format!("pages-at-{index}"))
                    .role(Role::ListItem)
                    .aria_label(format!("Link to {title}"))
                    .px_2()
                    .py_1()
                    .rounded(theme.radii.small)
                    .cursor_pointer()
                    .truncate()
                    .text_color(colors.text)
                    .when(chosen, |d| d.bg(colors.selection))
                    .when(!chosen, |d| d.hover(move |s| s.bg(colors.surface_hover)))
                    .on_click(move |_, window, cx| {
                        to.update(cx, |view, cx| view.choose_page(index, window, cx))
                            .ok();
                    })
                    .child(title.clone())
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        Some(
            div()
                .id("pages-at-menu")
                .debug_selector(|| "pages-at-menu".into())
                .role(Role::List)
                .aria_label("Link to a page")
                .max_h(px(260.))
                .overflow_y_scroll()
                .p_1()
                .rounded(theme.radii.medium)
                .border_1()
                .border_color(colors.border_strong)
                .bg(colors.surface_raised)
                .children(rows)
                .children(empty.then(|| {
                    div()
                        .debug_selector(|| "pages-at-empty".into())
                        .px_2()
                        .py_1()
                        .text_color(colors.text_muted)
                        .child(if waiting {
                            "Searching…"
                        } else {
                            "No pages found."
                        })
                }))
                .into_any_element(),
        )
    }

    /// The bar where the address of a link is typed.
    fn link_bar(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.link.clone()?;
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let (apply_to, cancel_to) = (this.clone(), this);
        Some(
            div()
                .debug_selector(|| "pages-link-bar".into())
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(colors.border)
                .child(div().flex_none().text_color(colors.text_muted).child(
                    if draft.text.trim().is_empty() {
                        "Link address".to_owned()
                    } else {
                        "Link the selected words to".to_owned()
                    },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.))
                        .child(self.link_input.clone()),
                )
                .child(form::button(
                    theme,
                    "pages-link-apply",
                    "Add link",
                    ButtonKind::Primary,
                    true,
                    &self.link_apply_focus,
                    move |window, cx| {
                        apply_to
                            .update(cx, |view, cx| view.apply_link(window, cx))
                            .ok();
                    },
                ))
                .child(form::button(
                    theme,
                    "pages-link-cancel",
                    "Cancel",
                    ButtonKind::Secondary,
                    true,
                    &self.link_cancel_focus,
                    move |window, cx| {
                        cancel_to
                            .update(cx, |view, cx| view.cancel_link(window, cx))
                            .ok();
                    },
                ))
                .children(self.link_error.map(|reason| {
                    div()
                        .debug_selector(|| "pages-link-error".into())
                        .w_full()
                        .text_size(theme.type_scale.small)
                        .text_color(colors.danger)
                        .child(reason)
                }))
                .into_any_element(),
        )
    }

    /// What the workspace search found.
    fn search_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let Some(view) = self.model.read(cx).core().page_search().cloned() else {
            return div().into_any_element();
        };
        let now = Zoned::now();
        let mut list = div()
            .id("pages-search-results")
            .debug_selector(|| "pages-search-results".into())
            .role(Role::List)
            .aria_label("Search results")
            .size_full()
            .overflow_y_scroll()
            .p_2();
        match &view.load {
            NotesLoad::Failed(reason) => {
                list = list.child(
                    div()
                        .debug_selector(|| "pages-search-failed".into())
                        .p_2()
                        .text_color(colors.danger)
                        .child(format!("The search failed. {}", states::sentence(reason))),
                );
            }
            NotesLoad::Loading if view.results.is_empty() => {
                list = list.child(
                    div()
                        .debug_selector(|| "pages-search-loading".into())
                        .p_2()
                        .text_color(colors.text_muted)
                        .child("Searching…"),
                );
            }
            NotesLoad::Ready if view.results.is_empty() => {
                list = list.child(
                    div()
                        .debug_selector(|| "pages-search-empty".into())
                        .p_2()
                        .text_color(colors.text_muted)
                        .child("No pages found."),
                );
            }
            _ => {
                for (index, hit) in view.results.iter().enumerate() {
                    let (conversation, id) = (hit.conversation_id, hit.id);
                    let to = this.clone();
                    let place = {
                        let core = self.model.read(cx).core();
                        core.conversation(conversation).map_or_else(
                            || "another channel".to_owned(),
                            |c| crate::saved_view::place_label(core, c),
                        )
                    };
                    let updated = ago_label(&to_zoned(hit.updated_at, &self.zone), &now);
                    list = list.child(
                        div()
                            .id(("pages-hit", index))
                            .debug_selector(move || format!("pages-hit-{index}"))
                            .role(Role::ListItem)
                            .aria_label(format!("{} in {place}. {}", hit.title, hit.excerpt))
                            .w_full()
                            .px_3()
                            .py_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .rounded(theme.radii.medium)
                            .cursor_pointer()
                            .hover(move |s| s.bg(colors.surface_hover))
                            .on_click(move |_, _, cx| {
                                to.update(cx, |view, cx| view.open_result(conversation, id, cx))
                                    .ok();
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(colors.text)
                                            .child(hit.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(theme.type_scale.small)
                                            .text_color(colors.text_muted)
                                            .child(format!("{place} · {updated}")),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(theme.type_scale.small)
                                    .text_color(colors.text_muted)
                                    .child(hit.excerpt.lines().next().unwrap_or("").to_owned()),
                            ),
                    );
                }
            }
        }
        list.into_any_element()
    }

    /// The channel's trash, with the days left and what can be done to each page.
    /// The library: files on the pages of the workspace, with a name search and a kind filter.
    fn files_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use lazy_protocol::PageFileKind;
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let Some(view) = self.model.read(cx).core().page_files().cloned() else {
            return div()
                .debug_selector(|| "pages-files-loading".into())
                .p_4()
                .text_color(colors.text_muted)
                .child("Loading files…")
                .into_any_element();
        };
        let mut kinds = div().flex().items_center().gap_2().px_3().py_2();
        for (kind, label, id) in [
            (PageFileKind::Any, "All", "pages-files-kind-any"),
            (PageFileKind::Image, "Pictures", "pages-files-kind-image"),
            (
                PageFileKind::Document,
                "Documents",
                "pages-files-kind-document",
            ),
        ] {
            let to = this.clone();
            let focus = self.row_handle(
                match kind {
                    PageFileKind::Any => 0,
                    PageFileKind::Image => 1,
                    PageFileKind::Document => 2,
                },
                cx,
            );
            kinds = kinds.child(form::button(
                theme,
                id,
                label,
                if view.kind == kind {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Secondary
                },
                true,
                &focus,
                move |_, cx| {
                    to.update(cx, |view, cx| view.search_files(Some(kind), cx))
                        .ok();
                },
            ));
        }
        let content: AnyElement = if let NotesLoad::Failed(reason) = &view.load {
            note_block(
                theme,
                "pages-files-failed",
                Some("The files didn't load"),
                states::sentence(reason),
                None,
            )
        } else if view.load != NotesLoad::Ready {
            div()
                .debug_selector(|| "pages-files-loading".into())
                .p_4()
                .text_color(colors.text_muted)
                .child("Loading files…")
                .into_any_element()
        } else if view.files.is_empty() {
            note_block(
                theme,
                "pages-files-empty",
                Some("No files"),
                if view.query.is_empty() && view.kind == PageFileKind::Any {
                    "Files you add to pages show up here.".to_owned()
                } else {
                    "No file matches.".to_owned()
                },
                None,
            )
        } else {
            let mut list = div()
                .id("pages-files-list")
                .debug_selector(|| "pages-files-list".into())
                .role(Role::List)
                .aria_label("Files on pages")
                .size_full()
                .overflow_y_scroll()
                .p_2()
                .flex()
                .flex_col()
                .gap_1();
            if let Some(reason) = &view.error {
                list = list.child(
                    div()
                        .debug_selector(|| "pages-files-error".into())
                        .px_3()
                        .text_color(colors.danger)
                        .child(states::sentence(reason)),
                );
            }
            let mut slot = 3;
            for (index, file) in view.files.iter().enumerate() {
                let (go_to, save_to, delete_to) = (this.clone(), this.clone(), this.clone());
                let attachment = file.attachment.clone();
                let id = attachment.id;
                let (conversation, page) = (file.conversation_id, file.page_id);
                let confirming = self.confirming_file == Some(id);
                let (a, b, c) = (
                    self.row_handle(slot, cx),
                    self.row_handle(slot + 1, cx),
                    self.row_handle(slot + 2, cx),
                );
                slot += 3;
                let mut actions = div().flex().items_center().gap_2();
                if confirming {
                    let no_to = this.clone();
                    actions = actions
                        .child(
                            div()
                                .debug_selector(move || format!("pages-file-confirm-{index}"))
                                .text_color(colors.text)
                                .child("Remove it from its page?"),
                        )
                        .child(form::button(
                            theme,
                            format!("pages-file-yes-{index}"),
                            "Remove",
                            ButtonKind::Danger,
                            true,
                            &a,
                            move |_, cx| {
                                delete_to
                                    .update(cx, |view, cx| {
                                        view.confirming_file = None;
                                        view.dispatch(Input::DeletePageFile(id), cx);
                                    })
                                    .ok();
                            },
                        ))
                        .child(form::button(
                            theme,
                            format!("pages-file-no-{index}"),
                            "Keep",
                            ButtonKind::Secondary,
                            true,
                            &b,
                            move |_, cx| {
                                no_to
                                    .update(cx, |view, cx| {
                                        view.confirming_file = None;
                                        cx.notify();
                                    })
                                    .ok();
                            },
                        ));
                } else {
                    let ask_to = delete_to;
                    actions = actions
                        .child(form::button(
                            theme,
                            format!("pages-file-go-{index}"),
                            "Go to page",
                            ButtonKind::Secondary,
                            true,
                            &a,
                            move |_, cx| {
                                go_to
                                    .update(cx, |view, cx| view.open_result(conversation, page, cx))
                                    .ok();
                            },
                        ))
                        .child(form::button(
                            theme,
                            format!("pages-file-save-{index}"),
                            "Download",
                            ButtonKind::Secondary,
                            true,
                            &b,
                            move |_, cx| {
                                let model = save_to.update(cx, |view, _| view.model.clone()).ok();
                                if let Some(model) = model {
                                    crate::downloads::start(
                                        model,
                                        attachment.clone(),
                                        None,
                                        |_, _| {},
                                        cx,
                                    );
                                }
                            },
                        ))
                        .child(form::button(
                            theme,
                            format!("pages-file-delete-{index}"),
                            "Delete",
                            ButtonKind::Secondary,
                            true,
                            &c,
                            move |_, cx| {
                                ask_to
                                    .update(cx, |view, cx| {
                                        view.confirming_file = Some(id);
                                        cx.notify();
                                    })
                                    .ok();
                            },
                        ));
                }
                list = list.child(
                    div()
                        .id(("pages-file", index))
                        .debug_selector(move || format!("pages-file-{index}"))
                        .role(Role::ListItem)
                        .aria_label(format!("{}, on {}", file.attachment.name, file.page_title))
                        .w_full()
                        .px_3()
                        .py_2()
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded(theme.radii.medium)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(colors.text)
                                        .child(file.attachment.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(theme.type_scale.small)
                                        .text_color(colors.text_muted)
                                        .child(format!(
                                            "{} · {}",
                                            crate::attachments::format_size(file.attachment.size),
                                            file.page_title
                                        )),
                                ),
                        )
                        .child(actions),
                );
            }
            list.into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(kinds)
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }

    /// The record of what happened to pages, newest first.
    fn audit_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use lazy_protocol::PageAuditAction as A;
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let Some(view) = self.model.read(cx).core().page_audit().cloned() else {
            return div().into_any_element();
        };
        if let NotesLoad::Failed(reason) = &view.load {
            return note_block(
                theme,
                "pages-audit-failed",
                Some("The activity didn't load"),
                states::sentence(reason),
                None,
            );
        }
        if view.load != NotesLoad::Ready {
            return div()
                .debug_selector(|| "pages-audit-loading".into())
                .p_4()
                .text_color(colors.text_muted)
                .child("Loading activity…")
                .into_any_element();
        }
        if view.entries.is_empty() {
            return note_block(
                theme,
                "pages-audit-empty",
                Some("Nothing yet"),
                "What happens to pages is recorded here for a year.".to_owned(),
                None,
            );
        }
        let now = Zoned::now();
        let mut list = div()
            .id("pages-audit-list")
            .debug_selector(|| "pages-audit-list".into())
            .role(Role::List)
            .aria_label("Activity on pages")
            .size_full()
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap_1();
        for (index, entry) in view.entries.iter().enumerate() {
            let verb = match entry.action {
                A::Created => "created",
                A::Updated => "edited",
                A::Moved => "moved",
                A::Trashed => "trashed",
                A::Restored => "restored",
                A::Purged => "deleted for good",
                A::VersionRestored => "restored an earlier version of",
                A::FileAdded => "added a file to",
                A::FileRemoved => "removed a file from",
            };
            let who = self
                .model
                .read(cx)
                .core()
                .display_name(entry.actor_id)
                .to_owned();
            let when = ago_label(&to_zoned(entry.at, &self.zone), &now);
            list = list.child(
                div()
                    .id(("pages-audit", index))
                    .debug_selector(move || format!("pages-audit-{index}"))
                    .role(Role::ListItem)
                    .aria_label(format!("{who} {verb} {}, {when}", entry.page_title))
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(colors.text)
                            .child(format!("{who} {verb} “{}”", entry.page_title)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(theme.type_scale.small)
                            .text_color(colors.text_muted)
                            .child(when),
                    ),
            );
        }
        if view.next.is_some() {
            let more_to = this.clone();
            let focus = self.row_handle(0, cx);
            list = list.child(div().p_2().child(form::button(
                theme,
                "pages-audit-more",
                if view.loading_more {
                    "Loading…"
                } else {
                    "Older"
                },
                ButtonKind::Secondary,
                !view.loading_more,
                &focus,
                move |_, cx| {
                    more_to
                        .update(cx, |view, cx| view.dispatch(Input::LoadMorePageAudit, cx))
                        .ok();
                },
            )));
        }
        list.into_any_element()
    }

    fn trash_body(&mut self, theme: &Theme, writable: bool, cx: &mut Context<Self>) -> AnyElement {
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let (pages, loaded, error): (Vec<PageSummary>, bool, Option<String>) = self
            .conversation
            .and_then(|id| self.model.read(cx).core().page_list(id))
            .map(|view| (view.trash.clone(), view.trash_loaded, view.error.clone()))
            .unwrap_or_default();
        if !loaded {
            return div()
                .debug_selector(|| "pages-trash-loading".into())
                .p_4()
                .text_color(colors.text_muted)
                .child(match error {
                    Some(reason) => format!("The trash didn't load. {}", states::sentence(&reason)),
                    None => "Loading the trash…".to_owned(),
                })
                .into_any_element();
        }
        if pages.is_empty() {
            return note_block(
                theme,
                "pages-trash-empty",
                Some("The trash is empty"),
                format!(
                    "Pages you move to the trash stay here for {} days.",
                    lazy_domain::page::TRASH_RETENTION_DAYS
                ),
                None,
            );
        }
        let now = Zoned::now();
        let mut list = div()
            .id("pages-trash-list")
            .debug_selector(|| "pages-trash-list".into())
            .role(Role::List)
            .aria_label("Pages in the trash")
            .size_full()
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap_1();
        if let Some(reason) = &error {
            list = list.child(
                div()
                    .debug_selector(|| "pages-trash-error".into())
                    .px_3()
                    .text_color(colors.danger)
                    .child(states::sentence(reason)),
            );
        }
        let mut slot = 0;
        for (index, page) in pages.iter().enumerate() {
            let id = page.id;
            let left = page.trashed_at.map_or(0, |at| {
                let days = (now.timestamp().as_second()
                    - to_zoned(at, &self.zone).timestamp().as_second())
                    / 86_400;
                (lazy_domain::page::TRASH_RETENTION_DAYS - days).max(0)
            });
            let confirming = self.confirming_purge == Some(id);
            let mut actions = div().flex().items_center().gap_2();
            if writable {
                if confirming {
                    let (yes_to, no_to) = (this.clone(), this.clone());
                    let (yes_focus, no_focus) =
                        (self.row_handle(slot, cx), self.row_handle(slot + 1, cx));
                    slot += 2;
                    actions = actions
                        .child(
                            div()
                                .debug_selector(move || format!("pages-purge-confirm-{index}"))
                                .text_color(colors.text)
                                .child("Delete it for good? This cannot be undone."),
                        )
                        .child(form::button(
                            theme,
                            format!("pages-purge-yes-{index}"),
                            "Delete",
                            ButtonKind::Danger,
                            true,
                            &yes_focus,
                            move |_, cx| {
                                yes_to
                                    .update(cx, |view, cx| {
                                        view.confirming_purge = None;
                                        view.dispatch(Input::PurgePage { page: id }, cx);
                                    })
                                    .ok();
                            },
                        ))
                        .child(form::button(
                            theme,
                            format!("pages-purge-no-{index}"),
                            "Keep",
                            ButtonKind::Secondary,
                            true,
                            &no_focus,
                            move |_, cx| {
                                no_to
                                    .update(cx, |view, cx| {
                                        view.confirming_purge = None;
                                        cx.notify();
                                    })
                                    .ok();
                            },
                        ));
                } else {
                    let (restore_to, purge_to) = (this.clone(), this.clone());
                    let (restore_focus, purge_focus) =
                        (self.row_handle(slot, cx), self.row_handle(slot + 1, cx));
                    slot += 2;
                    actions = actions
                        .child(form::button(
                            theme,
                            format!("pages-restore-{index}"),
                            "Restore",
                            ButtonKind::Primary,
                            true,
                            &restore_focus,
                            move |_, cx| {
                                restore_to
                                    .update(cx, |view, cx| {
                                        view.dispatch(Input::RestorePage { page: id }, cx)
                                    })
                                    .ok();
                            },
                        ))
                        .child(form::button(
                            theme,
                            format!("pages-purge-{index}"),
                            "Delete forever",
                            ButtonKind::Secondary,
                            true,
                            &purge_focus,
                            move |_, cx| {
                                purge_to
                                    .update(cx, |view, cx| {
                                        view.confirming_purge = Some(id);
                                        cx.notify();
                                    })
                                    .ok();
                            },
                        ));
                }
            }
            list = list.child(
                div()
                    .id(("pages-trash-row", index))
                    .debug_selector(move || format!("pages-trash-row-{index}"))
                    .role(Role::ListItem)
                    .aria_label(format!("{}, {left} days left", page.title))
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .rounded(theme.radii.medium)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors.text)
                                    .child(page.title.clone()),
                            )
                            .child(
                                div()
                                    .debug_selector(move || format!("pages-days-left-{index}"))
                                    .flex_none()
                                    .text_size(theme.type_scale.small)
                                    .text_color(colors.text_muted)
                                    .child(match left {
                                        0 => "Removed soon".to_owned(),
                                        1 => "1 day left".to_owned(),
                                        n => format!("{n} days left"),
                                    }),
                            ),
                    )
                    .child(actions),
            );
        }
        list.into_any_element()
    }

    fn editor(&mut self, theme: &Theme, open: OpenPage, cx: &mut Context<Self>) -> AnyElement {
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let id = open.id;
        let ready = open.load == PageLoad::Ready;
        let trashed = open.page.as_ref().is_some_and(|p| p.trashed_at.is_some());
        let writable = self.can_write(cx) && ready && !trashed;
        let move_state = self.model.read(cx).core().page_move().clone();
        let status = match &open.load {
            PageLoad::Loading => "Loading…".to_owned(),
            PageLoad::Failed(reason) => format!("Couldn't open. {}", states::sentence(reason)),
            PageLoad::Ready => match &move_state {
                MoveState::Moving => "Moving…".to_owned(),
                MoveState::Failed(reason) => states::sentence(reason),
                MoveState::Idle => save_status(&open),
            },
        };
        let conflict = open.save == SaveState::Conflict;
        let failed = matches!(open.save, SaveState::Failed(_));

        let (back_to, reload_to, trash_to, history_to, more_to, preview_to) = (
            this.clone(),
            this.clone(),
            this.clone(),
            this.clone(),
            this.clone(),
            this.clone(),
        );
        let preview_open = self.preview_open;
        let move_to_menu = this.clone();
        let notes_to = this.clone();
        let open_notes = self.model.read(cx).core().page_notes().map_or(0, |view| {
            view.notes
                .iter()
                .filter(|note| note.completed_at.is_none())
                .count()
        });
        // A saved page says nothing; only what needs attention is shown.
        let status = if status == "Saved" {
            String::new()
        } else {
            status
        };
        let mut right = vec![
            div()
                .debug_selector(|| "pages-status".into())
                .flex_none()
                .max_w(px(280.))
                .truncate()
                .text_size(theme.type_scale.small)
                .text_color(if failed || conflict {
                    colors.danger
                } else {
                    colors.text_muted
                })
                .child(status)
                .into_any_element(),
        ];
        if conflict || failed {
            right.push(
                form::button(
                    theme,
                    "pages-reload",
                    if conflict { "Reload" } else { "Retry" },
                    ButtonKind::Primary,
                    true,
                    &self.reload_focus,
                    move |_, cx| {
                        reload_to
                            .update(cx, |view, cx| {
                                // A conflict takes the latest; a failed save tries again.
                                if conflict {
                                    view.reload(cx)
                                } else {
                                    view.save(cx)
                                }
                            })
                            .ok();
                    },
                )
                .into_any_element(),
            );
        }
        if ready && !trashed {
            right.push(
                form::button(
                    theme,
                    "pages-notes",
                    if open_notes > 0 {
                        format!("Notes {open_notes}")
                    } else {
                        "Notes".to_owned()
                    },
                    ButtonKind::Ghost,
                    true,
                    &self.notes_focus,
                    move |_, cx| {
                        notes_to.update(cx, |view, cx| view.toggle_notes(cx)).ok();
                    },
                )
                .into_any_element(),
            );
            right.push(
                form::button(
                    theme,
                    "pages-history",
                    "History",
                    ButtonKind::Ghost,
                    true,
                    &self.history_focus,
                    move |_, cx| {
                        history_to
                            .update(cx, |view, cx| view.toggle_history(cx))
                            .ok();
                    },
                )
                .into_any_element(),
            );
        }
        if ready {
            // Reading the page as it will look, or writing it as source.
            right.push(
                form::button(
                    theme,
                    "pages-preview-toggle",
                    if preview_open { "Edit" } else { "Preview" },
                    ButtonKind::Ghost,
                    true,
                    &self.preview_focus,
                    move |_, cx| {
                        preview_to
                            .update(cx, |view, cx| view.toggle_preview(cx))
                            .ok();
                    },
                )
                .into_any_element(),
            );
        }
        if writable {
            right.push(
                form::button(
                    theme,
                    "pages-more",
                    "…",
                    ButtonKind::Ghost,
                    true,
                    &self.more_focus,
                    move |_, cx| {
                        more_to.update(cx, |view, cx| view.toggle_more(cx)).ok();
                    },
                )
                .into_any_element(),
            );
        }
        let place = self.place(cx);
        let crumb = place.strip_prefix("Wiki in ").unwrap_or(&place).to_owned();
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .h(px(44.))
            .border_b_1()
            .border_color(colors.border)
            .child(form::button(
                theme,
                "pages-back",
                "‹ Wiki",
                ButtonKind::Ghost,
                true,
                &self.back_focus,
                move |window, cx| {
                    back_to.update(cx, |view, cx| view.back(window, cx)).ok();
                },
            ))
            .child(
                div()
                    .debug_selector(|| "pages-title".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme.type_scale.small)
                    .text_color(colors.text_muted)
                    .child(crumb),
            )
            .children(right)
            .into_any_element();
        let editing = ready;
        self.title_input
            .update(cx, |input, cx| input.set_enabled(writable, cx));
        self.body_input
            .update(cx, |input, cx| input.set_enabled(writable, cx));

        if self.preview_text != open.body {
            self.preview_doc = PageDocument::parse(&open.body);
            self.preview_text = open.body.clone();
        }
        let preview_ids = file_images(&self.preview_doc);
        let preview_images = self.page_images(preview_ids, cx);
        let preview = render_page(
            &self.preview_doc,
            theme,
            &PreviewProps {
                on_link: crate::rich_text::open_external_only(),
                on_page: self.page_link_handler(cx),
                on_copy: copy_handler(),
                on_file: self.file_link_handler(cx),
                images: preview_images,
                id: format!("page-{id}").into(),
                highlights: self
                    .model
                    .read(cx)
                    .core()
                    .page_notes()
                    .map(|view| {
                        view.notes
                            .iter()
                            .filter(|note| note.completed_at.is_none())
                            .map(|note| PageDocument::parse(&note.quote).plain_text())
                            .filter(|words| !words.is_empty() && !words.contains('\n'))
                            .collect()
                    })
                    .unwrap_or_default(),
            },
        );
        let content = if editing && writable {
            // One centered column: the title, then the source (or the page as it reads, when
            // Preview is on). The page scrolls as a whole.
            let body: AnyElement = if self.preview_open {
                div()
                    .id("pages-preview")
                    .debug_selector(|| "pages-preview".into())
                    .role(Role::Document)
                    .aria_label("Preview")
                    .child(preview)
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.format_bar(theme, cx))
                    .children(self.uploads_bar(theme, cx))
                    .child({
                        // The blank space under the text is part of the page: a click there
                        // puts the caret in the body.
                        let input = self.body_input.clone();
                        div()
                            .id("pages-body-area")
                            .debug_selector(|| "pages-body-input".into())
                            .min_h(px(240.))
                            .cursor_text()
                            .on_click(move |_, window, cx| {
                                let handle = gpui::Focusable::focus_handle(input.read(cx), cx);
                                window.focus(&handle, cx);
                            })
                            .child(self.body_input.clone())
                    })
                    .children(self.slash_menu(theme, cx))
                    .children(self.at_menu(theme, cx))
                    .into_any_element()
            };
            div()
                .id("pages-editor")
                .size_full()
                .overflow_y_scroll()
                .px_6()
                .py_8()
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .w_full()
                        .max_w(px(680.))
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .debug_selector(|| "pages-title-input".into())
                                .child(self.title_input.clone()),
                        )
                        .child(body),
                )
                .into_any_element()
        } else if editing {
            // Someone who cannot write reads the page, not its source.
            div()
                .id("pages-reader")
                .debug_selector(|| "pages-reader".into())
                .size_full()
                .overflow_y_scroll()
                .px_6()
                .py_8()
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .w_full()
                        .max_w(px(680.))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            crate::fonts::heading(div())
                                .text_size(theme.type_scale.title * 1.25)
                                .text_color(colors.text)
                                .child(if open.title.trim().is_empty() {
                                    "Untitled".to_owned()
                                } else {
                                    open.title.clone()
                                }),
                        )
                        .child(
                            div()
                                .id("pages-reader-text")
                                .role(Role::Document)
                                .child(preview),
                        ),
                )
                .into_any_element()
        } else if let PageLoad::Failed(reason) = &open.load {
            note_block(
                theme,
                "pages-open-failed",
                Some("The page didn't load"),
                states::sentence(reason),
                None,
            )
        } else {
            div()
                .p_4()
                .text_color(colors.text_muted)
                .child("Loading…")
                .into_any_element()
        };
        let content = if self.more_open && writable {
            let more_bar = div()
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .px_4()
                .py_1()
                .border_b_1()
                .border_color(colors.border)
                .child(form::button(
                    theme,
                    "pages-move",
                    "Move to another channel",
                    ButtonKind::Secondary,
                    !matches!(move_state, MoveState::Moving),
                    &self.move_focus,
                    move |_, cx| {
                        move_to_menu
                            .update(cx, |view, cx| view.toggle_move_menu(cx))
                            .ok();
                    },
                ))
                .child(form::button(
                    theme,
                    "pages-trash",
                    "Move to trash",
                    ButtonKind::Secondary,
                    true,
                    &self.trash_focus,
                    move |window, cx| {
                        trash_to
                            .update(cx, |view, cx| view.trash(id, window, cx))
                            .ok();
                    },
                ));
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(more_bar)
                .child(div().flex_1().min_h_0().child(content))
                .into_any_element()
        } else {
            content
        };
        let content = if self.move_menu_open && writable {
            let current = open.page.as_ref().map(|page| page.conversation_id);
            let channels: Vec<(ConversationId, String)> = {
                let core = self.model.read(cx).core();
                core.conversations()
                    .iter()
                    .filter(|c| {
                        c.kind == lazy_domain::ConversationKind::Channel
                            && !c.archived
                            && Some(c.id) != current
                    })
                    .map(|c| (c.id, crate::saved_view::place_label(core, c)))
                    .collect()
            };
            let this = cx.entity().downgrade();
            let mut bar = div()
                .debug_selector(|| "pages-move-menu".into())
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(colors.border)
                .child(div().text_color(colors.text_muted).child("Move to"));
            if channels.is_empty() {
                bar = bar.child(
                    div()
                        .debug_selector(|| "pages-move-none".into())
                        .text_color(colors.text_muted)
                        .child("There is no other channel to move it to."),
                );
            }
            for (index, (id, name)) in channels.into_iter().enumerate() {
                let to = this.clone();
                bar = bar.child(
                    div()
                        .id(("pages-move-to", index))
                        .debug_selector(move || format!("pages-move-to-{index}"))
                        .role(Role::Button)
                        .aria_label(format!("Move to {name}"))
                        .px_2()
                        .py_0p5()
                        .rounded(theme.radii.small)
                        .border_1()
                        .border_color(colors.border_strong)
                        .text_color(colors.text)
                        .cursor_pointer()
                        .hover(move |s| s.bg(colors.surface_hover))
                        .on_click(move |_, _, cx| {
                            to.update(cx, |view, cx| view.move_to(id, cx)).ok();
                        })
                        .child(name),
                );
            }
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(bar)
                .child(div().flex_1().min_h_0().child(content))
                .into_any_element()
        } else {
            content
        };
        let content = match self.link_bar(theme, cx) {
            Some(bar) if writable => div()
                .size_full()
                .flex()
                .flex_col()
                .child(bar)
                .child(div().flex_1().min_h_0().child(content))
                .into_any_element(),
            _ => content,
        };
        let versions = self.model.read(cx).core().page_versions().cloned();
        let content = match versions {
            Some(view) if ready => {
                let main = if view.selected.is_some() {
                    self.version_view(theme, &open, &view, writable, cx)
                } else {
                    content
                };
                div()
                    .size_full()
                    .flex()
                    .child(div().flex_1().min_w_0().h_full().child(main))
                    .child(self.history_aside(theme, &view, cx))
                    .into_any_element()
            }
            _ if self.notes_open && ready => div()
                .size_full()
                .flex()
                .child(div().flex_1().min_w_0().h_full().child(content))
                .child(self.notes_panel.clone())
                .into_any_element(),
            _ => content,
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }

    /// The list of versions, under the day each was kept.
    fn history_aside(
        &mut self,
        theme: &Theme,
        view: &VersionsView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let today = Zoned::now().date();
        let mut list = div()
            .id("pages-history-list")
            .role(Role::List)
            .aria_label("Versions")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap_1();
        match &view.load {
            VersionsLoad::Loading => {
                list = list.child(
                    div()
                        .debug_selector(|| "pages-history-loading".into())
                        .p_2()
                        .text_color(colors.text_muted)
                        .child("Loading…"),
                );
            }
            VersionsLoad::Failed(reason) => {
                list = list.child(
                    div()
                        .debug_selector(|| "pages-history-failed".into())
                        .p_2()
                        .text_color(colors.danger)
                        .child(format!(
                            "The history didn't load. {}",
                            states::sentence(reason)
                        )),
                );
            }
            VersionsLoad::Ready if view.versions.is_empty() => {
                list = list.child(
                    div()
                        .debug_selector(|| "pages-history-empty".into())
                        .p_2()
                        .text_color(colors.text_muted)
                        .child("No earlier versions yet. One is kept when the page changes."),
                );
            }
            VersionsLoad::Ready => {
                for group in group_by_day(&view.versions, &self.zone, today) {
                    list = list.child(
                        div()
                            .px_2()
                            .pt_2()
                            .text_size(theme.type_scale.small)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text_muted)
                            .child(group.label.clone()),
                    );
                    for index in group.rows {
                        let version = &view.versions[index];
                        let id = version.id;
                        let chosen = view.selected == Some(id);
                        let to = this.clone();
                        let when = to_zoned(version.created_at, &self.zone);
                        let who = self
                            .model
                            .read(cx)
                            .core()
                            .display_name(version.user_id)
                            .to_owned();
                        let label = format!(
                            "{}, {}, by {}",
                            clock_label(&when),
                            reason_label(version.reason),
                            who
                        );
                        list = list.child(
                            div()
                                .id(("pages-version", index))
                                .debug_selector(move || format!("pages-version-{index}"))
                                .role(Role::ListItem)
                                .aria_label(label)
                                .px_2()
                                .py_1p5()
                                .rounded(theme.radii.medium)
                                .cursor_pointer()
                                .when(chosen, |d| d.bg(colors.selection))
                                .when(!chosen, |d| d.hover(move |s| s.bg(colors.surface_hover)))
                                .on_click(move |_, _, cx| {
                                    to.update(cx, |view, cx| view.choose_version(id, cx)).ok();
                                })
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_none()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(colors.text)
                                                .child(clock_label(&when)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(colors.text_muted)
                                                .child(reason_label(version.reason)),
                                        ),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(theme.type_scale.small)
                                        .text_color(colors.text_muted)
                                        .child(who),
                                ),
                        );
                    }
                }
            }
        }
        div()
            .id("pages-history-panel")
            .debug_selector(|| "pages-history-panel".into())
            .flex_none()
            .w(px(300.))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .py_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.text)
                    .child("History"),
            )
            .child(list)
            .into_any_element()
    }

    /// The chosen version, read-only, with the way to make it current.
    fn version_view(
        &mut self,
        theme: &Theme,
        open: &OpenPage,
        view: &VersionsView,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let today = Zoned::now().date();
        let chosen = view
            .selected
            .and_then(|id| view.versions.iter().find(|version| version.id == id))
            .cloned();
        let when = chosen.as_ref().map(|version| {
            let at = to_zoned(version.created_at, &self.zone);
            format!("{}, {}", day_label(at.date(), today), clock_label(&at))
        });
        let who = chosen.as_ref().map(|version| {
            self.model
                .read(cx)
                .core()
                .display_name(version.user_id)
                .to_owned()
        });
        let restoring = view.restore == RestoreState::Restoring;
        let unsaved = open.has_unsaved() || open.save == SaveState::Saving;
        let can_restore =
            writable && !unsaved && !restoring && matches!(view.preview, VersionPreview::Ready(_));

        let back_to = this.clone();
        let ask_to = this.clone();
        let confirm_to = this.clone();
        let cancel_to = this.clone();
        let mut actions = div().flex().items_center().gap_2().flex_wrap();
        actions = actions.child(form::button(
            theme,
            "pages-version-back",
            "Back to current",
            ButtonKind::Ghost,
            true,
            &self.version_back_focus,
            move |_, cx| {
                back_to.update(cx, |view, cx| view.leave_version(cx)).ok();
            },
        ));
        if writable {
            if self.confirming_restore && can_restore {
                actions = actions
                    .child(
                        div()
                            .debug_selector(|| "pages-restore-confirm".into())
                            .text_color(colors.text)
                            .child(
                                "Replace the current page with this version? What is there now is kept in the history.",
                            ),
                    )
                    .child(form::button(
                        theme,
                        "pages-restore-yes",
                        "Restore",
                        ButtonKind::Primary,
                        true,
                        &self.restore_focus,
                        move |_, cx| {
                            confirm_to
                                .update(cx, |view, cx| view.confirm_restore(cx))
                                .ok();
                        },
                    ))
                    .child(form::button(
                        theme,
                        "pages-restore-no",
                        "Cancel",
                        ButtonKind::Secondary,
                        true,
                        &self.cancel_focus,
                        move |_, cx| {
                            cancel_to
                                .update(cx, |view, cx| view.cancel_restore(cx))
                                .ok();
                        },
                    ));
            } else {
                actions = actions.child(form::button(
                    theme,
                    "pages-restore",
                    if restoring {
                        "Restoring…"
                    } else {
                        "Restore this version"
                    },
                    ButtonKind::Primary,
                    can_restore,
                    &self.restore_focus,
                    move |_, cx| {
                        ask_to.update(cx, |view, cx| view.ask_restore(cx)).ok();
                    },
                ));
            }
        }

        let note = match &view.restore {
            RestoreState::Failed(reason) => Some(states::sentence(reason)),
            _ if writable && unsaved => {
                Some("You have unsaved changes. Save them to restore a version.".to_owned())
            }
            _ => None,
        };

        if let VersionPreview::Ready(version) = &view.preview {
            let stale = self
                .version_doc
                .as_ref()
                .is_none_or(|(id, _)| *id != version.summary.id);
            if stale {
                self.version_doc = Some((version.summary.id, PageDocument::parse(&version.body)));
            }
        }
        let body = match &view.preview {
            VersionPreview::None => div().into_any_element(),
            VersionPreview::Loading(_) => div()
                .debug_selector(|| "pages-version-loading".into())
                .p_4()
                .text_color(colors.text_muted)
                .child("Loading…")
                .into_any_element(),
            VersionPreview::Failed(reason) => note_block(
                theme,
                "pages-version-failed",
                Some("The version didn't load"),
                states::sentence(reason),
                None,
            ),
            VersionPreview::Ready(version) => {
                let doc = self
                    .version_doc
                    .as_ref()
                    .map(|(_, doc)| doc.clone())
                    .unwrap_or_default();
                let version_ids = file_images(&doc);
                let version_images = self.page_images(version_ids, cx);
                div()
                    .id("pages-version-text")
                    .debug_selector(|| "pages-version-text".into())
                    .size_full()
                    .overflow_y_scroll()
                    .px_6()
                    .py_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        crate::fonts::heading(div())
                            .text_size(theme.type_scale.title * 1.25)
                            .text_color(colors.text)
                            .child(version.summary.title.clone()),
                    )
                    .child(div().id("pages-version-reader").role(Role::Document).child(
                        render_page(
                            &doc,
                            theme,
                            &PreviewProps {
                                on_link: crate::rich_text::open_external_only(),
                                on_page: self.page_link_handler(cx),
                                on_copy: copy_handler(),
                                on_file: self.file_link_handler(cx),
                                images: version_images,
                                id: format!("version-{}", version.summary.id).into(),
                                highlights: Vec::new(),
                            },
                        ),
                    ))
                    .into_any_element()
            }
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "pages-version-banner".into())
                    .flex_none()
                    .px_4()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .bg(colors.accent_surface)
                    .border_b_1()
                    .border_color(colors.border)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text)
                            .child(match (&when, &who) {
                                (Some(when), Some(who)) => {
                                    format!("Version from {when}, written by {who}")
                                }
                                _ => "An earlier version".to_owned(),
                            }),
                    )
                    .child(actions)
                    .children(note.map(|note| {
                        div()
                            .debug_selector(|| "pages-restore-note".into())
                            .text_size(theme.type_scale.small)
                            .text_color(match &view.restore {
                                RestoreState::Failed(_) => colors.danger,
                                _ => colors.text_muted,
                            })
                            .child(note)
                    })),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}

impl Focusable for PagesView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.new_focus.clone()
    }
}

impl Render for PagesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let open = self.model.read(cx).core().open_page().cloned();
        let content = match open {
            Some(open) => self.editor(&theme, open, cx),
            None => self.list(&theme, cx),
        };
        div()
            .id("pages-view")
            .debug_selector(|| "pages-view".into())
            .size_full()
            .bg(theme.colors.surface)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_key_down(event, window, cx)
            }))
            .child(content)
    }
}
