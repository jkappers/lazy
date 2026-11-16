//! The notes assigned to the person (D55, task 8.5), in place of the conversation: open ones, or
//! finished ones, newest first, each with the page it is on and the words it is about.
//!
//! Each note can be finished (or opened again) where it stands, and a button goes to the page it
//! is on. The core keeps the list and the open count that the sidebar shows as a badge.
//!
//! # Keyboard
//!
//! Every button is a tab stop. Escape closes the view.

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    ParentElement, Render, Role, Styled, Subscription, Window, div, prelude::*, px,
};
use jiff::Zoned;
use jiff::tz::TimeZone;
use lazy_client_core::{Change, Input, NotesLoad};
use lazy_domain::{ConversationId, PageId};

use crate::app_model::{AppEvent, AppModel};
use crate::form::{self, ButtonKind};
use crate::states;
use crate::theme::Theme;
use crate::time_fmt::{ago_label, to_zoned};

/// What the inbox asks the shell to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteInboxEvent {
    /// Leave the view and give the keyboard back.
    Close,
    /// Go to a page: select its channel, show its pages, and open it.
    OpenPage {
        conversation: ConversationId,
        page: PageId,
    },
}

pub struct NoteInboxView {
    model: Entity<AppModel>,
    zone: TimeZone,
    open_focus: FocusHandle,
    done_focus: FocusHandle,
    close_focus: FocusHandle,
    retry_focus: FocusHandle,
    /// Tab stops of the buttons on the notes, handed out in order on each draw.
    card_focus: Vec<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NoteInboxEvent> for NoteInboxView {}

impl NoteInboxView {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let changes = cx.subscribe_in(
            &model,
            window,
            |_this, _model, event: &AppEvent, _window, cx| {
                let AppEvent::Changed(changes) = event;
                if changes
                    .iter()
                    .any(|c| matches!(c, Change::NoteInboxChanged | Change::NotesChanged))
                {
                    cx.notify();
                }
            },
        );
        Self {
            model,
            zone: TimeZone::system(),
            open_focus: cx.focus_handle().tab_stop(true),
            done_focus: cx.focus_handle().tab_stop(true),
            close_focus: cx.focus_handle().tab_stop(true),
            retry_focus: cx.focus_handle().tab_stop(true),
            card_focus: Vec::new(),
            _subscriptions: vec![changes],
        }
    }

    /// Starts afresh with the keyboard on the first button.
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.open_focus, cx);
        cx.notify();
    }

    fn dispatch(&self, input: Input, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.dispatch(input, cx));
    }

    fn handle(&mut self, n: usize, cx: &mut Context<Self>) -> FocusHandle {
        while self.card_focus.len() <= n {
            self.card_focus.push(cx.focus_handle().tab_stop(true));
        }
        self.card_focus[n].clone()
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
            cx.emit(NoteInboxEvent::Close);
            cx.stop_propagation();
        }
    }
}

impl Render for NoteInboxView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let colors = theme.colors;
        let view = self.model.read(cx).core().note_inbox().cloned();
        let this = cx.entity().downgrade();
        let showing_done = view.as_ref().is_some_and(|view| view.done);

        let (open_to, done_to, close_to) = (this.clone(), this.clone(), this.clone());
        let header = div()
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
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(theme.type_scale.title)
                    .text_color(colors.text)
                    .child("Inbox"),
            )
            .child(form::button(
                &theme,
                "note-inbox-open",
                "Open",
                if showing_done {
                    ButtonKind::Secondary
                } else {
                    ButtonKind::Primary
                },
                true,
                &self.open_focus,
                move |_, cx| {
                    open_to
                        .update(cx, |view, cx| {
                            view.dispatch(Input::ShowDoneNotes(false), cx)
                        })
                        .ok();
                },
            ))
            .child(form::button(
                &theme,
                "note-inbox-done",
                "Done",
                if showing_done {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Secondary
                },
                true,
                &self.done_focus,
                move |_, cx| {
                    done_to
                        .update(cx, |view, cx| view.dispatch(Input::ShowDoneNotes(true), cx))
                        .ok();
                },
            ))
            .child(form::button(
                &theme,
                "note-inbox-close",
                "Close",
                ButtonKind::Secondary,
                true,
                &self.close_focus,
                move |_, cx| {
                    close_to
                        .update(cx, |_, cx| cx.emit(NoteInboxEvent::Close))
                        .ok();
                },
            ));

        let mut list = div()
            .id("note-inbox-list")
            .role(Role::List)
            .aria_label("Inbox")
            .size_full()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_2();
        let now = Zoned::now();
        let mut slot = 0;
        match &view {
            None => {}
            Some(view) => {
                if let Some(error) = &view.error {
                    list = list.child(
                        div()
                            .debug_selector(|| "note-inbox-error".into())
                            .text_size(theme.type_scale.small)
                            .text_color(colors.danger)
                            .child(states::sentence(error)),
                    );
                }
                match &view.load {
                    NotesLoad::Loading => {
                        list = list.child(
                            div()
                                .debug_selector(|| "note-inbox-loading".into())
                                .p_2()
                                .text_color(colors.text_muted)
                                .child("Loading…"),
                        );
                    }
                    NotesLoad::Failed(reason) => {
                        let retry_to = this.clone();
                        let done = view.done;
                        list = list.child(
                            div()
                                .debug_selector(|| "note-inbox-failed".into())
                                .p_2()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .text_color(colors.danger)
                                .child(format!(
                                    "Your notes didn't load. {}",
                                    states::sentence(reason)
                                ))
                                .child(form::button(
                                    &theme,
                                    "note-inbox-retry",
                                    states::TRY_AGAIN,
                                    ButtonKind::Primary,
                                    true,
                                    &self.retry_focus,
                                    move |_, cx| {
                                        retry_to
                                            .update(cx, |view, cx| {
                                                // Toggling to the other list and back asks again.
                                                view.dispatch(Input::CloseNoteInbox, cx);
                                                view.dispatch(Input::OpenNoteInbox, cx);
                                                if done {
                                                    view.dispatch(Input::ShowDoneNotes(true), cx);
                                                }
                                            })
                                            .ok();
                                    },
                                )),
                        );
                    }
                    NotesLoad::Ready if view.items.is_empty() => {
                        list = list.child(
                            div()
                                .debug_selector(|| "note-inbox-empty".into())
                                .p_2()
                                .text_color(colors.text_muted)
                                .child(if view.done {
                                    "No finished notes."
                                } else {
                                    "Nothing is waiting for you."
                                }),
                        );
                    }
                    NotesLoad::Ready => {
                        for (index, item) in view.items.iter().enumerate() {
                            let note = &item.note;
                            let id = note.id;
                            // Pages live in spaces (D56): the page opens beside the channel that is
                            // showing.
                            let page = note.page_id;
                            let conversation = self.model.read(cx).core().selected_conversation();
                            let author = self
                                .model
                                .read(cx)
                                .core()
                                .display_name(note.author_id)
                                .to_owned();
                            let when = ago_label(&to_zoned(note.created_at, &self.zone), &now);
                            let done = note.completed_at.is_some();
                            let go_focus = self.handle(slot, cx);
                            let finish_focus = self.handle(slot + 1, cx);
                            slot += 2;
                            let go_to = this.clone();
                            let finish_to = this.clone();
                            list = list.child(
                                div()
                                    .id(("note-inbox-row", index))
                                    .debug_selector(move || format!("note-inbox-row-{index}"))
                                    .role(Role::ListItem)
                                    .aria_label(format!(
                                        "{}: {} — {}",
                                        item.page_title, author, note.body
                                    ))
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .p_3()
                                    .rounded(theme.radii.medium)
                                    .border_1()
                                    .border_color(colors.border)
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(colors.text)
                                            .child(item.page_title.clone()),
                                    )
                                    .child(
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
                                                    .child(note.quote.clone()),
                                            ),
                                    )
                                    .child(div().text_color(colors.text).child(note.body.clone()))
                                    .child(
                                        div()
                                            .text_size(theme.type_scale.small)
                                            .text_color(colors.text_muted)
                                            .child(format!("{author} · {when}")),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(form::button(
                                                &theme,
                                                format!("note-inbox-go-{index}"),
                                                "Go to page",
                                                ButtonKind::Secondary,
                                                true,
                                                &go_focus,
                                                move |_, cx| {
                                                    if let Some(conversation) = conversation {
                                                        go_to
                                                            .update(cx, |_, cx| {
                                                                cx.emit(NoteInboxEvent::OpenPage {
                                                                    conversation,
                                                                    page,
                                                                })
                                                            })
                                                            .ok();
                                                    }
                                                },
                                            ))
                                            .child(form::button(
                                                &theme,
                                                format!("note-inbox-finish-{index}"),
                                                if done { "Open again" } else { "Done" },
                                                ButtonKind::Primary,
                                                true,
                                                &finish_focus,
                                                move |_, cx| {
                                                    finish_to
                                                        .update(cx, |view, cx| {
                                                            view.dispatch(
                                                                Input::FinishNote {
                                                                    note: id,
                                                                    done: !done,
                                                                },
                                                                cx,
                                                            )
                                                        })
                                                        .ok();
                                                },
                                            )),
                                    ),
                            );
                        }
                    }
                }
            }
        }
        div()
            .id("note-inbox")
            .debug_selector(|| "note-inbox".into())
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.surface)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_key_down(event, window, cx)
            }))
            .child(header)
            .child(div().flex_1().min_h_0().child(list))
    }
}
