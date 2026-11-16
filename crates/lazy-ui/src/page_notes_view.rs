//! The notes on the open page (D55, task 8.5), as a panel beside it: each note with the words it is
//! about, its answers, and what can be done to it, and the form that makes a new one.
//!
//! A note is made from the words selected in the page's source (the page view hands them over).
//! Everything drawn comes from the core; each action is an input, and the server decides whether
//! it is allowed (the buttons only hide what is plainly not the person's to do).
//!
//! # Keyboard
//!
//! Every button is a tab stop. In the form and the answer field Enter sends and Shift+Enter starts
//! a new line; Escape in either goes back to the list.

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    ParentElement, Render, Role, Styled, Subscription, Window, div, prelude::*, px,
};
use jiff::Zoned;
use jiff::tz::TimeZone;
use lazy_client_core::{Change, Input, NotesLoad};
use lazy_domain::{PageNoteId, PageNoteReplyId, UserId, WorkspaceRole};
use lazy_protocol::PageNote;

use crate::app_model::{AppEvent, AppModel};
use crate::form::{self, ButtonKind};
use crate::states;
use crate::text_input::{TextInput, TextInputEvent, TextInputOptions};
use crate::theme::Theme;
use crate::time_fmt::{ago_label, to_zoned};

/// Most people offered as someone to assign a note to at once.
const MAX_ASSIGNEES: usize = 6;

/// What choosing someone to assign a note to does.
type OnPick = Box<dyn Fn(&mut PageNotesPanel, &mut Context<PageNotesPanel>)>;

/// What the panel asks the page view to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesEvent {
    /// The person wants a note about the words now selected in the page.
    AddFromSelection,
}

/// The words a new note is about, and who it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Draft {
    quote: String,
    from: u32,
    to: u32,
    /// `None` is the person themself.
    assignee: Option<UserId>,
}

/// What the shared text field is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compose {
    Answer(PageNoteId),
    Edit(PageNoteId),
}

pub struct PageNotesPanel {
    model: Entity<AppModel>,
    draft: Option<Draft>,
    /// Said under the Add button when there was nothing selected to make a note about.
    hint: Option<String>,
    compose: Option<Compose>,
    /// The note whose assignee is being chosen, if any.
    assigning: Option<PageNoteId>,
    body_input: Entity<TextInput>,
    filter_input: Entity<TextInput>,
    compose_input: Entity<TextInput>,
    zone: TimeZone,
    add_focus: FocusHandle,
    /// Tab stops of the buttons on the notes, handed out in order on each draw.
    card_focus: Vec<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NotesEvent> for PageNotesPanel {}

impl PageNotesPanel {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let max_bytes = lazy_domain::page::NOTE_BODY_MAX * 4;
        let body_input = cx.new(|cx| {
            TextInput::new(
                TextInputOptions::new("What do you want to say?")
                    .accessible_label("Note")
                    .max_lines(5)
                    .max_bytes(max_bytes),
                cx,
            )
        });
        let filter_input = cx.new(|cx| {
            TextInput::new(
                TextInputOptions::new("Assign to…")
                    .accessible_label("Assign the note to")
                    .single_line(true),
                cx,
            )
        });
        let compose_input = cx.new(|cx| {
            TextInput::new(
                TextInputOptions::new("Write an answer")
                    .accessible_label("Answer")
                    .max_lines(4)
                    .max_bytes(max_bytes),
                cx,
            )
        });
        let changes = cx.subscribe_in(
            &model,
            window,
            |_this, _model, event: &AppEvent, _window, cx| {
                let AppEvent::Changed(changes) = event;
                if changes.iter().any(|c| matches!(c, Change::NotesChanged)) {
                    cx.notify();
                }
            },
        );
        let body_events = cx.subscribe_in(
            &body_input,
            window,
            |this, _input, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => this.save_draft(window, cx),
                TextInputEvent::Changed => cx.notify(),
                _ => {}
            },
        );
        let filter_events = cx.subscribe_in(
            &filter_input,
            window,
            |_this, _input, event: &TextInputEvent, _window, cx| {
                if matches!(event, TextInputEvent::Changed) {
                    cx.notify();
                }
            },
        );
        let compose_events = cx.subscribe_in(
            &compose_input,
            window,
            |this, _input, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Submit) {
                    this.send_compose(window, cx);
                }
            },
        );
        Self {
            model,
            draft: None,
            hint: None,
            compose: None,
            assigning: None,
            body_input,
            filter_input,
            compose_input,
            zone: TimeZone::system(),
            add_focus: cx.focus_handle().tab_stop(true),
            card_focus: Vec::new(),
            _subscriptions: vec![changes, body_events, filter_events, compose_events],
        }
    }

    // ----- For the page view and tests -----

    /// Starts a note about `quote`, found at `from..to` of the page's text, with the keyboard in
    /// the note's field.
    pub fn start_note(
        &mut self,
        quote: String,
        from: u32,
        to: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hint = None;
        self.compose = None;
        self.draft = Some(Draft {
            quote,
            from,
            to,
            assignee: None,
        });
        self.body_input.update(cx, |input, cx| input.clear(cx));
        self.filter_input.update(cx, |input, cx| input.clear(cx));
        self.body_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Says there was nothing selected to make a note about.
    pub fn nothing_selected(&mut self, cx: &mut Context<Self>) {
        self.hint = Some("Select some words in the page first, then add a note.".to_owned());
        cx.notify();
    }

    /// Whether a new note is being written.
    pub fn is_drafting(&self) -> bool {
        self.draft.is_some()
    }

    /// Gives the panel back to its list: no form, no answer being written.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.hint = None;
        self.compose = None;
        self.assigning = None;
        cx.notify();
    }

    // ----- Acting -----

    fn dispatch(&self, input: Input, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.dispatch(input, cx));
    }

    fn save_draft(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let body = self.body_input.read(cx).text().trim().to_owned();
        let Some(draft) = self.draft.clone() else {
            return;
        };
        if body.is_empty() {
            return;
        }
        self.dispatch(
            Input::AddNote {
                quote: draft.quote,
                from: draft.from,
                to: draft.to,
                body,
                assignee: draft.assignee,
            },
            cx,
        );
        self.draft = None;
        cx.notify();
    }

    fn cancel_draft(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        cx.notify();
    }

    fn assign_to(&mut self, person: Option<UserId>, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut() {
            draft.assignee = person;
        }
        cx.notify();
    }

    fn begin(&mut self, compose: Compose, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.compose = Some(compose);
        self.compose_input
            .update(cx, |input, cx| input.set_text(text, cx));
        self.compose_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn send_compose(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let body = self.compose_input.read(cx).text().trim().to_owned();
        let Some(compose) = self.compose else {
            return;
        };
        if body.is_empty() {
            return;
        }
        match compose {
            Compose::Answer(note) => self.dispatch(Input::AnswerNote { note, body }, cx),
            Compose::Edit(note) => self.dispatch(
                Input::ChangeNote {
                    note,
                    body: Some(body),
                    assignee: None,
                },
                cx,
            ),
        }
        self.compose = None;
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let escape = event.keystroke.key == "escape" && !event.keystroke.modifiers.modified();
        if escape && (self.draft.is_some() || self.compose.is_some()) {
            self.draft = None;
            self.compose = None;
            cx.notify();
            // The page view's Escape must not also close the panel's page.
            cx.stop_propagation();
        }
    }

    // ----- Drawing -----

    fn handle(&mut self, n: usize, cx: &mut Context<Self>) -> FocusHandle {
        while self.card_focus.len() <= n {
            self.card_focus.push(cx.focus_handle().tab_stop(true));
        }
        self.card_focus[n].clone()
    }

    #[allow(clippy::too_many_arguments)] // a drawing helper: what it draws, and what it does
    fn small_button(
        &mut self,
        theme: &Theme,
        id: String,
        label: &'static str,
        kind: ButtonKind,
        slot: &mut usize,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let focus = self.handle(*slot, cx);
        *slot += 1;
        let this = cx.entity().downgrade();
        form::button(theme, id, label, kind, true, &focus, move |window, cx| {
            this.update(cx, |view, cx| on(view, window, cx)).ok();
        })
        .into_any_element()
    }

    /// Who a note can be for: the person themself first, then others of the workspace.
    fn assignable(&self, filter: &str, cx: &Context<Self>) -> Vec<(UserId, String)> {
        let core = self.model.read(cx).core();
        let me = core.me().map(|user| user.id);
        core.members()
            .into_iter()
            .filter(|user| Some(user.id) != me && !user.is_bot && !user.deactivated)
            .filter(|user| {
                filter.is_empty()
                    || user.display_name.as_str().to_lowercase().contains(filter)
                    || user.username.as_str().to_lowercase().contains(filter)
            })
            .take(MAX_ASSIGNEES)
            .map(|user| (user.id, user.display_name.as_str().to_owned()))
            .collect()
    }

    /// The people a note can be handed to, as chips, with the one it is for marked.
    fn reassign_chips(
        &mut self,
        theme: &Theme,
        index: usize,
        note: &PageNote,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let id = note.id;
        let me = self.model.read(cx).core().me().map(|user| user.id);
        let mut options: Vec<(UserId, String)> = Vec::new();
        if let Some(me) = me {
            options.push((me, "Me".to_owned()));
        }
        options.extend(self.assignable("", cx));
        let chips = options.into_iter().enumerate().map(|(k, (person, label))| {
            let to = this.clone();
            let chosen = note.assignee_id == person;
            let selector = format!("pages-note-{index}-assign-{k}");
            div()
                .id(gpui::ElementId::Name(selector.clone().into()))
                .debug_selector(move || selector.clone())
                .role(Role::Button)
                .aria_label(format!("Assign to {label}"))
                .px_2()
                .py_0p5()
                .rounded(theme.radii.small)
                .border_1()
                .border_color(if chosen {
                    colors.accent
                } else {
                    colors.border_strong
                })
                .when(chosen, |d| d.bg(colors.accent_surface))
                .text_size(theme.type_scale.small)
                .text_color(colors.text)
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    to.update(cx, |view, cx| {
                        view.assigning = None;
                        if !chosen {
                            view.dispatch(
                                Input::ChangeNote {
                                    note: id,
                                    body: None,
                                    assignee: Some(person),
                                },
                                cx,
                            );
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .child(label)
        });
        div()
            .debug_selector(move || format!("pages-note-assign-{index}"))
            .flex()
            .flex_wrap()
            .gap_1()
            .children(chips)
            .into_any_element()
    }

    fn draft_form(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.draft.clone()?;
        let colors = theme.colors;
        let this = cx.entity().downgrade();
        let filter = self.filter_input.read(cx).text().trim().to_lowercase();
        let me = self.model.read(cx).core().me().map(|user| user.id);
        let people: Vec<(UserId, String)> = self
            .model
            .read(cx)
            .core()
            .members()
            .into_iter()
            .filter(|user| Some(user.id) != me && !user.is_bot && !user.deactivated)
            .filter(|user| {
                filter.is_empty()
                    || user.display_name.as_str().to_lowercase().contains(&filter)
                    || user.username.as_str().to_lowercase().contains(&filter)
            })
            .take(MAX_ASSIGNEES)
            .map(|user| (user.id, user.display_name.as_str().to_owned()))
            .collect();

        let chip = |id: String, label: String, chosen: bool, on: OnPick| {
            let to = this.clone();
            div()
                .id(gpui::ElementId::Name(id.clone().into()))
                .debug_selector(move || id.clone())
                .role(Role::Button)
                .aria_label(label.clone())
                .px_2()
                .py_0p5()
                .rounded(theme.radii.small)
                .border_1()
                .border_color(if chosen {
                    colors.accent
                } else {
                    colors.border_strong
                })
                .when(chosen, |d| d.bg(colors.accent_surface))
                .text_size(theme.type_scale.small)
                .text_color(colors.text)
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    to.update(cx, |view, cx| on(view, cx)).ok();
                })
                .child(label)
                .into_any_element()
        };
        let mut chips = vec![chip(
            "pages-note-assignee-me".into(),
            "Me".into(),
            draft.assignee.is_none(),
            Box::new(|view, cx| view.assign_to(None, cx)),
        )];
        for (index, (id, name)) in people.into_iter().enumerate() {
            chips.push(chip(
                format!("pages-note-assignee-{index}"),
                name,
                draft.assignee == Some(id),
                Box::new(move |view, cx| view.assign_to(Some(id), cx)),
            ));
        }

        let mut slot = 0;
        let save = self.small_button(
            theme,
            "pages-note-save".into(),
            "Add note",
            ButtonKind::Primary,
            &mut slot,
            cx,
            |view, window, cx| view.save_draft(window, cx),
        );
        let cancel = self.small_button(
            theme,
            "pages-note-cancel".into(),
            "Cancel",
            ButtonKind::Secondary,
            &mut slot,
            cx,
            |view, _, cx| view.cancel_draft(cx),
        );
        Some(
            div()
                .debug_selector(|| "pages-note-draft".into())
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded(theme.radii.medium)
                .border_1()
                .border_color(colors.border_strong)
                .child(quote_block(theme, &draft.quote))
                .child(self.body_input.clone())
                .child(
                    div()
                        .text_size(theme.type_scale.small)
                        .text_color(colors.text_muted)
                        .child("For"),
                )
                .child(div().flex().flex_wrap().gap_1().children(chips))
                .child(self.filter_input.clone())
                .child(div().flex().gap_2().child(save).child(cancel))
                .into_any_element(),
        )
    }

    fn card(
        &mut self,
        theme: &Theme,
        index: usize,
        note: &PageNote,
        slot: &mut usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = theme.colors;
        let (me, role, now) = {
            let core = self.model.read(cx).core();
            (core.me().map(|u| u.id), core.my_role(), Zoned::now())
        };
        let model = self.model.clone();
        let name =
            move |cx: &Context<Self>, id: UserId| model.read(cx).core().display_name(id).to_owned();
        let done = note.completed_at.is_some();
        let mine = Some(note.author_id) == me;
        let assigned_to_me = Some(note.assignee_id) == me;
        let admin = matches!(role, Some(WorkspaceRole::Admin | WorkspaceRole::Owner));
        let when = ago_label(&to_zoned(note.created_at, &self.zone), &now);
        let id = note.id;
        let answering = self.compose == Some(Compose::Answer(id));
        let editing = self.compose == Some(Compose::Edit(id));

        let mut actions = div().flex().flex_wrap().gap_1();
        if mine || assigned_to_me {
            actions = actions.child(self.small_button(
                theme,
                format!("pages-note-done-{index}"),
                if done { "Open again" } else { "Done" },
                ButtonKind::Secondary,
                slot,
                cx,
                move |view, _, cx| {
                    view.dispatch(
                        Input::FinishNote {
                            note: id,
                            done: !done,
                        },
                        cx,
                    )
                },
            ));
        }
        if !done {
            actions = actions.child(self.small_button(
                theme,
                format!("pages-note-reply-{index}"),
                "Reply",
                ButtonKind::Ghost,
                slot,
                cx,
                move |view, window, cx| view.begin(Compose::Answer(id), "", window, cx),
            ));
        }
        if mine || assigned_to_me {
            let body = note.body.clone();
            actions = actions.child(self.small_button(
                theme,
                format!("pages-note-edit-{index}"),
                "Edit",
                ButtonKind::Ghost,
                slot,
                cx,
                move |view, window, cx| view.begin(Compose::Edit(id), &body, window, cx),
            ));
        }
        if mine || assigned_to_me {
            actions = actions.child(self.small_button(
                theme,
                format!("pages-note-assign-button-{index}"),
                "Assign",
                ButtonKind::Ghost,
                slot,
                cx,
                move |view, _, cx| {
                    view.assigning = if view.assigning == Some(id) {
                        None
                    } else {
                        Some(id)
                    };
                    cx.notify();
                },
            ));
        }
        if mine || admin {
            actions = actions.child(self.small_button(
                theme,
                format!("pages-note-delete-{index}"),
                "Delete",
                ButtonKind::Ghost,
                slot,
                cx,
                move |view, _, cx| view.dispatch(Input::RemoveNote { note: id }, cx),
            ));
        }

        let mut replies = div().flex().flex_col().gap_1().pl_3();
        for (reply_index, reply) in note.replies.iter().enumerate() {
            let reply_id: PageNoteReplyId = reply.id;
            let removable = Some(reply.author_id) == me || admin;
            let remove = if removable {
                Some(self.small_button(
                    theme,
                    format!("pages-note-{index}-reply-remove-{reply_index}"),
                    "Remove",
                    ButtonKind::Ghost,
                    slot,
                    cx,
                    move |view, _, cx| {
                        view.dispatch(
                            Input::RemoveNoteReply {
                                note: id,
                                reply: reply_id,
                            },
                            cx,
                        )
                    },
                ))
            } else {
                None
            };
            replies = replies.child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme.type_scale.small)
                            .text_color(colors.text)
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name(cx, reply.author_id)),
                            )
                            .child(reply.body.clone()),
                    )
                    .children(remove),
            );
        }

        let composer = if answering || editing {
            let send = self.small_button(
                theme,
                format!("pages-note-send-{index}"),
                if editing { "Save" } else { "Send" },
                ButtonKind::Primary,
                slot,
                cx,
                |view, window, cx| view.send_compose(window, cx),
            );
            Some(
                div()
                    .debug_selector(move || format!("pages-note-compose-{index}"))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(self.compose_input.clone())
                    .child(send),
            )
        } else {
            None
        };

        div()
            .id(("pages-note", index))
            .debug_selector(move || format!("pages-note-{index}"))
            .role(Role::ListItem)
            .aria_label(format!(
                "{}: {}{}",
                name(cx, note.author_id),
                note.body,
                if done { " (done)" } else { "" }
            ))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(theme.radii.medium)
            .border_1()
            .border_color(colors.border)
            .when(done, |d| d.opacity(0.7))
            .child(quote_block(theme, &note.quote))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .text_size(theme.type_scale.small)
                    .text_color(colors.text_muted)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text)
                            .child(name(cx, note.author_id)),
                    )
                    .child(when)
                    .children(
                        (note.assignee_id != note.author_id)
                            .then(|| format!("for {}", name(cx, note.assignee_id))),
                    )
                    .children(done.then(|| match note.resolved_by {
                        Some(by) => format!("done by {}", name(cx, by)),
                        None => "done".to_owned(),
                    })),
            )
            .child(
                div()
                    .text_size(theme.type_scale.body)
                    .text_color(colors.text)
                    .child(note.body.clone()),
            )
            .child(replies)
            .children(composer)
            .children(
                (self.assigning == Some(id)).then(|| self.reassign_chips(theme, index, note, cx)),
            )
            .child(actions)
            .into_any_element()
    }
}

/// The words a note is about, set off with a bar.
fn quote_block(theme: &Theme, quote: &str) -> AnyElement {
    let colors = theme.colors;
    div()
        .flex()
        .gap_2()
        .child(
            div()
                .flex_none()
                .w(px(3.))
                .rounded(px(2.))
                .bg(colors.quote_bar),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .max_h(px(72.))
                .overflow_hidden()
                .text_size(theme.type_scale.small)
                .text_color(colors.text_muted)
                .child(quote.to_owned()),
        )
        .into_any_element()
}

impl Render for PageNotesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let colors = theme.colors;
        let view = self.model.read(cx).core().page_notes().cloned();
        let mut slot = 0;

        let add = {
            let to = cx.entity().downgrade();
            form::button(
                &theme,
                "pages-note-add",
                "Add note",
                ButtonKind::Primary,
                true,
                &self.add_focus,
                move |_, cx| {
                    to.update(cx, |_, cx| cx.emit(NotesEvent::AddFromSelection))
                        .ok();
                },
            )
        };
        let mut list = div()
            .id("pages-notes-list")
            .role(Role::List)
            .aria_label("Notes")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap_2();
        if let Some(draft) = self.draft_form(&theme, cx) {
            list = list.child(draft);
        }
        match &view {
            None => {}
            Some(view) => {
                if let Some(error) = &view.error {
                    list = list.child(
                        div()
                            .debug_selector(|| "pages-notes-error".into())
                            .text_size(theme.type_scale.small)
                            .text_color(colors.danger)
                            .child(states::sentence(error)),
                    );
                }
                match &view.load {
                    NotesLoad::Loading => {
                        list = list.child(
                            div()
                                .debug_selector(|| "pages-notes-loading".into())
                                .p_2()
                                .text_color(colors.text_muted)
                                .child("Loading…"),
                        );
                    }
                    NotesLoad::Failed(reason) => {
                        let retry = {
                            let to = cx.entity().downgrade();
                            let focus = self.handle(slot, cx);
                            form::button(
                                &theme,
                                "pages-notes-retry",
                                states::TRY_AGAIN,
                                ButtonKind::Primary,
                                true,
                                &focus,
                                move |_, cx| {
                                    to.update(cx, |view, cx| view.dispatch(Input::LoadNotes, cx))
                                        .ok();
                                },
                            )
                        };
                        list = list.child(
                            div()
                                .debug_selector(|| "pages-notes-failed".into())
                                .p_2()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .text_color(colors.danger)
                                .child(format!(
                                    "The notes didn't load. {}",
                                    states::sentence(reason)
                                ))
                                .child(retry),
                        );
                    }
                    NotesLoad::Ready if view.notes.is_empty() && self.draft.is_none() => {
                        list = list.child(
                            div()
                                .debug_selector(|| "pages-notes-empty".into())
                                .p_2()
                                .text_color(colors.text_muted)
                                .child("No notes yet. Select some words and add one."),
                        );
                    }
                    NotesLoad::Ready => {
                        for (index, note) in view.notes.iter().enumerate() {
                            list = list.child(self.card(&theme, index, note, &mut slot, cx));
                        }
                    }
                }
            }
        }
        div()
            .id("pages-notes-panel")
            .debug_selector(|| "pages-notes-panel".into())
            .flex_none()
            .w(px(320.))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(colors.border)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_key_down(event, window, cx)
            }))
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text)
                            .child("Notes"),
                    )
                    .child(add),
            )
            .children(self.hint.clone().map(|hint| {
                div()
                    .debug_selector(|| "pages-notes-hint".into())
                    .px_4()
                    .pb_2()
                    .text_size(theme.type_scale.small)
                    .text_color(colors.text_muted)
                    .child(hint)
            }))
            .child(list)
    }
}
