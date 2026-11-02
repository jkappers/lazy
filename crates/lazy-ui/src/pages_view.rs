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
use lazy_client_core::{Change, ClientCore, Input, OpenPage, PageLoad, SaveState};
use lazy_domain::page_markdown::PageDocument;
use lazy_domain::{ConversationId, PageId};
use lazy_protocol::PageSummary;

use crate::app_model::{AppEvent, AppModel};
use crate::form::{self, ButtonKind};
use crate::inbox_view::note_block;
use crate::page_preview::{PreviewProps, render_page};
use crate::states;
use crate::text_input::{FormatMarkers, TextInput, TextInputEvent, TextInputOptions};
use crate::theme::Theme;
use crate::time_fmt::{ago_label, to_zoned};

/// How long after the last edit the page is saved by itself.
pub const AUTOSAVE_DELAY: Duration = Duration::from_millis(800);

/// What the pages view asks the shell to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagesEvent {
    /// Escape or Close: leave the view and give the keyboard back.
    Close,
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
    /// The page whose text the inputs were last filled from; the inputs then belong to the
    /// person until the page changes or reloads.
    synced: Option<PageId>,
    /// The body the preview was read from, and what was read, so a render that changes nothing
    /// in the text does not read it again.
    preview_text: String,
    preview_doc: PageDocument,
    /// Counts edits that want saving; a timer saves only if no later edit has come.
    autosave_epoch: u64,
    zone: TimeZone,
    new_focus: FocusHandle,
    close_focus: FocusHandle,
    back_focus: FocusHandle,
    save_focus: FocusHandle,
    reload_focus: FocusHandle,
    trash_focus: FocusHandle,
    retry_focus: FocusHandle,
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
                    .max_bytes(lazy_domain::page::TITLE_MAX * 4),
                cx,
            )
        });
        let body_input = cx.new(|cx| {
            TextInput::new(
                TextInputOptions::new("Write in markdown")
                    .accessible_label("Page body")
                    // Bold, italic, strikethrough, and code wrap the selection in the markers
                    // a page is written with (not the message syntax).
                    .formatting_shortcuts(true)
                    .format_markers(FormatMarkers::MARKDOWN)
                    .max_lines(40)
                    .max_bytes(lazy_domain::page::BODY_MAX),
                cx,
            )
        });
        let changes = cx.subscribe_in(
            &model,
            window,
            |this, _model, event: &AppEvent, _window, cx| {
                let AppEvent::Changed(changes) = event;
                if changes.iter().any(|change| {
                    matches!(
                        change,
                        Change::OpenPageChanged | Change::PagesChanged { .. }
                    )
                }) {
                    this.sync_inputs(cx);
                }
                if changes
                    .iter()
                    .any(|change| matches!(change, Change::OpenPageChanged))
                {
                    this.autosave_if_wanted(cx);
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
            |this, input, event: &TextInputEvent, _window, cx| {
                if matches!(event, TextInputEvent::Changed) {
                    let body = input.read(cx).text().to_owned();
                    this.dispatch(
                        Input::EditPage {
                            title: None,
                            body: Some(body),
                        },
                        cx,
                    );
                }
            },
        );
        Self {
            model,
            conversation: None,
            title_input,
            body_input,
            synced: None,
            preview_text: String::new(),
            preview_doc: PageDocument::default(),
            autosave_epoch: 0,
            zone: TimeZone::system(),
            new_focus: cx.focus_handle().tab_stop(true),
            close_focus: cx.focus_handle().tab_stop(true),
            back_focus: cx.focus_handle().tab_stop(true),
            save_focus: cx.focus_handle().tab_stop(true),
            reload_focus: cx.focus_handle().tab_stop(true),
            trash_focus: cx.focus_handle().tab_stop(true),
            retry_focus: cx.focus_handle().tab_stop(true),
            _subscriptions: vec![changes, title_events, body_events],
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
        self.synced = None;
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

    /// Fills the inputs from the open page when it has just arrived. After that they are the
    /// person's, and the core follows them.
    fn sync_inputs(&mut self, cx: &mut Context<Self>) {
        let target = {
            let core = self.model.read(cx).core();
            match core.open_page() {
                Some(open) if open.load == PageLoad::Ready => {
                    Some((open.id, open.title.clone(), open.body.clone()))
                }
                _ => None,
            }
        };
        match target {
            Some((id, title, body)) if self.synced != Some(id) => {
                self.synced = Some(id);
                self.title_input
                    .update(cx, |input, cx| input.set_text(&title, cx));
                self.body_input
                    .update(cx, |input, cx| input.set_text(&body, cx));
            }
            Some(_) => {}
            None => self.synced = None,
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
                || "Pages".to_owned(),
                |conversation| {
                    format!(
                        "Pages in {}",
                        crate::saved_view::place_label(core, conversation)
                    )
                },
            )
    }

    // ----- Acting -----

    fn new_page(&mut self, cx: &mut Context<Self>) {
        if let Some(conversation) = self.conversation {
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
        self.synced = None;
        self.dispatch(Input::OpenPage { page }, cx);
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(Input::ClosePage, cx);
        window.focus(&self.new_focus, cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Input::SavePage, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.synced = None;
        self.dispatch(Input::ReloadPage, cx);
    }

    fn trash(&mut self, page: PageId, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(Input::TrashPage { page }, cx);
        window.focus(&self.new_focus, cx);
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
        if modifiers.modified() || key != "escape" {
            return;
        }
        if self.model.read(cx).core().open_page().is_some() {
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
        let header = self.header(
            theme,
            self.place(cx),
            vec![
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
            ],
        );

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
                    "Pages are longer notes and documents that live in this channel.".to_owned()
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

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn editor(&mut self, theme: &Theme, open: OpenPage, cx: &mut Context<Self>) -> AnyElement {
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let id = open.id;
        let ready = open.load == PageLoad::Ready;
        let trashed = open.page.as_ref().is_some_and(|p| p.trashed_at.is_some());
        let writable = self.can_write(cx) && ready && !trashed;
        let status = match &open.load {
            PageLoad::Loading => "Loading…".to_owned(),
            PageLoad::Failed(reason) => format!("Couldn't open. {}", states::sentence(reason)),
            PageLoad::Ready => save_status(&open),
        };
        let conflict = open.save == SaveState::Conflict;
        let can_save = writable
            && open.has_unsaved()
            && !matches!(open.save, SaveState::Saving | SaveState::Conflict);

        let (back_to, save_to, reload_to, trash_to) =
            (this.clone(), this.clone(), this.clone(), this.clone());
        let mut right = vec![
            div()
                .debug_selector(|| "pages-status".into())
                .flex_none()
                .text_size(theme.type_scale.small)
                .text_color(if matches!(open.save, SaveState::Failed(_)) || conflict {
                    colors.danger
                } else {
                    colors.text_muted
                })
                .child(status)
                .into_any_element(),
        ];
        if conflict {
            right.push(
                form::button(
                    theme,
                    "pages-reload",
                    "Reload",
                    ButtonKind::Primary,
                    true,
                    &self.reload_focus,
                    move |_, cx| {
                        reload_to.update(cx, |view, cx| view.reload(cx)).ok();
                    },
                )
                .into_any_element(),
            );
        }
        if writable {
            right.push(
                form::button(
                    theme,
                    "pages-save",
                    "Save",
                    ButtonKind::Primary,
                    can_save,
                    &self.save_focus,
                    move |_, cx| {
                        save_to.update(cx, |view, cx| view.save(cx)).ok();
                    },
                )
                .into_any_element(),
            );
            right.push(
                form::button(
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
                )
                .into_any_element(),
            );
        }
        right.insert(
            0,
            form::button(
                theme,
                "pages-back",
                "‹ Pages",
                ButtonKind::Ghost,
                true,
                &self.back_focus,
                move |window, cx| {
                    back_to.update(cx, |view, cx| view.back(window, cx)).ok();
                },
            )
            .into_any_element(),
        );

        let title = if open.title.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            open.title.clone()
        };
        let header = self.header(theme, title, right);
        let editing = ready;
        self.title_input
            .update(cx, |input, cx| input.set_enabled(writable, cx));
        self.body_input
            .update(cx, |input, cx| input.set_enabled(writable, cx));

        if self.preview_text != open.body {
            self.preview_doc = PageDocument::parse(&open.body);
            self.preview_text = open.body.clone();
        }
        let preview = render_page(
            &self.preview_doc,
            theme,
            &PreviewProps {
                on_link: crate::rich_text::open_external_only(),
                id: format!("page-{id}").into(),
            },
        );
        let content = if editing && writable {
            // The source on one side, the page as it will read on the other. They wrap under
            // each other when the window is narrow.
            div()
                .id("pages-editor")
                .size_full()
                .overflow_y_scroll()
                .px_6()
                .py_4()
                .flex()
                .flex_wrap()
                .gap_6()
                .items_start()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(320.))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .debug_selector(|| "pages-title-input".into())
                                .child(self.title_input.clone()),
                        )
                        .child(
                            div()
                                .debug_selector(|| "pages-body-input".into())
                                .child(self.body_input.clone()),
                        ),
                )
                .child(
                    div()
                        .id("pages-preview")
                        .debug_selector(|| "pages-preview".into())
                        .flex_1()
                        .min_w(px(320.))
                        .role(Role::Document)
                        .aria_label("Preview")
                        .child(preview),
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
                .py_4()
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
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().child(content))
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
