//! Multiline and single-line text input with full IME support, used by the message composer and
//! the sign-in form.
//!
//! The crate is split so that the rules are testable without a window:
//!
//! * [`model`] and [`unicode`] are pure: text, selection, composition, undo, and UTF-8/UTF-16/
//!   grapheme arithmetic.
//! * [`TextInput`] is the GPUI view: layout, painting, mouse and keyboard handling, and the
//!   platform input handler.
//!
//! # Accessibility
//!
//! The root element exposes a role (`MultilineTextInput`, `TextInput`, or `PasswordInput`), an
//! accessible name, the placeholder, and, except for masked inputs, the full text as its value.
//! Caret and selection positions and per-run text nodes are **not** exposed to assistive
//! technology yet, so a screen reader announces the field and its value but cannot follow the
//! caret. This has not been verified against a real screen reader.

mod element;
mod layout;
pub mod model;
mod style;
pub mod unicode;
mod view;

#[cfg(test)]
mod tests;

pub use model::{Direction, EditorModel, Selection, Unit};
pub use style::{FormatMarkers, SubmitChord, TextInputOptions, TextInputStyle};
pub use view::{
    KEY_CONTEXT, SuggestionKey, TextInput, TextInputEvent, any_input_composing, bind_keys,
    cancel_any_composition, editing_keystrokes, editing_keystrokes_for, focused_input,
};

/// The GPUI actions the input handles, for hosts that want to bind or dispatch them.
pub mod actions {
    pub use super::view::{
        Backspace, CopySelection, CutSelection, DeleteForward, DeleteWordBackward,
        DeleteWordForward, Enter, FormatBold, FormatCode, FormatItalic, FormatStrike,
        InsertNewline, MoveDocumentEnd, MoveDocumentStart, MoveDown, MoveLeft, MoveLineEnd,
        MoveLineStart, MoveRight, MoveUp, MoveWordLeft, MoveWordRight, PasteClipboard, Redo,
        SelectAll, SelectDocumentEnd, SelectDocumentStart, SelectDown, SelectLeft, SelectLineEnd,
        SelectLineStart, SelectRight, SelectUp, SelectWordLeft, SelectWordRight,
        ShowCharacterPalette, SubmitModified, Tab, TabBackwards, Undo,
    };
}

/// An eye button for a password field: hold it to see the text, let go to hide it again.
/// Releasing anywhere, including outside the button, hides the text.
pub fn reveal_button(
    theme: &crate::theme::Theme,
    id: impl Into<gpui::SharedString>,
    label: &'static str,
    input: &gpui::Entity<TextInput>,
) -> gpui::AnyElement {
    use gpui::prelude::*;
    use gpui::{MouseButton, div, px};
    let id: gpui::SharedString = id.into();
    let selector = id.to_string();
    let colors = theme.colors;
    let (show, hide, hide_out) = (input.clone(), input.clone(), input.clone());
    // The eye: an almond outline with a pupil, drawn so it needs no icon font.
    let eye = div()
        .size(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px(18.))
                .h(px(11.))
                .rounded(px(6.))
                .border_1()
                .border_color(colors.text_muted)
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(5.)).rounded_full().bg(colors.text_muted)),
        );
    div()
        .id(gpui::ElementId::Name(id))
        .debug_selector(move || selector)
        .role(gpui::Role::Button)
        .aria_label(label)
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .rounded(theme.radii.small)
        .hover(|style| style.bg(colors.surface_hover))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            show.update(cx, |input, cx| input.set_reveal(true, cx));
            cx.stop_propagation();
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            hide.update(cx, |input, cx| input.set_reveal(false, cx));
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            hide_out.update(cx, |input, cx| input.set_reveal(false, cx));
        })
        .child(eye)
        .into_any_element()
}
