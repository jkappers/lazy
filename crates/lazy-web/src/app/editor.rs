//! The page editor (D57): CodeMirror 6, from `static/editor.js`, in place of the plain text box.
//!
//! The editor's script is loaded the first time a page opens (`window.lazyEditorLoad` in
//! `main.js`), so the chat never pays for it. Until it arrives, or if it cannot load, the page is
//! written in the plain text box, which does everything but the live styling. The editor reports
//! each edit through a callback and is told the page's text when the page arrives or changes under
//! it; it never holds anything the core does not.

use std::rc::Rc;

use js_sys::{Array, Function, Object, Promise, Reflect};
use lazy_client_core::{FileBytes, FileSource, Input};
use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast, JsValue};

use super::{App, app, by_id};
use crate::route::Wiki;

/// Calls `target.name(...args)`, or does nothing when there is no such function.
pub(super) fn call(target: &JsValue, name: &str, args: &[&JsValue]) -> JsValue {
    let Some(function) = Reflect::get(target, &JsValue::from_str(name))
        .ok()
        .and_then(|f| f.dyn_into::<Function>().ok())
    else {
        return JsValue::UNDEFINED;
    };
    let list: Array = args.iter().copied().collect();
    function.apply(target, &list).unwrap_or(JsValue::UNDEFINED)
}

fn set(object: &Object, key: &str, value: &JsValue) {
    let _ = Reflect::set(object, &JsValue::from_str(key), value);
}

/// The number of UTF-16 units before `byte` in `text`: a position as the editor counts.
pub(super) fn utf16_offset(text: &str, byte: usize) -> u32 {
    let byte = byte.min(text.len());
    let byte = (0..=byte)
        .rev()
        .find(|b| text.is_char_boundary(*b))
        .unwrap_or(0);
    text[..byte].encode_utf16().count() as u32
}

impl App {
    /// The editor, once it is on the page.
    pub(super) fn editor(&self) -> Option<JsValue> {
        self.editor.borrow().clone()
    }

    /// Loads the editor's script, once, and puts the editor on the page when it arrives.
    pub(super) fn load_editor(self: &Rc<Self>) {
        if self.editor.borrow().is_some() || self.editor_loading.replace(true) {
            return;
        }
        let Some(window) = web_sys::window() else {
            return;
        };
        let Some(promise) = Reflect::get(&window, &JsValue::from_str("lazyEditorLoad"))
            .ok()
            .and_then(|f| f.dyn_into::<Function>().ok())
            .and_then(|f| f.call0(&window).ok())
            .and_then(|p| p.dyn_into::<Promise>().ok())
        else {
            return;
        };
        let this = self.clone();
        wasm_bindgen_futures::spawn_local(async move {
            match wasm_bindgen_futures::JsFuture::from(promise).await {
                Ok(module) => this.make_editor(&module),
                Err(error) => web_sys::console::warn_2(
                    &JsValue::from_str("The page editor could not load; the plain one stays."),
                    &error,
                ),
            }
        });
    }

    fn make_editor(self: &Rc<Self>, module: &JsValue) {
        let Some(parent) = by_id("page-editor") else {
            return;
        };
        let (doc, writable) = {
            let core = self.core.borrow();
            let open = core.open_page();
            (
                open.map(|open| open.body.clone()).unwrap_or_default(),
                open.and_then(|open| open.page.as_ref())
                    .is_some_and(|page| page.can_edit && page.trashed_at.is_none()),
            )
        };
        let options = Object::new();
        set(&options, "doc", &JsValue::from_str(&doc));
        set(&options, "readOnly", &JsValue::from_bool(!writable));
        set(
            &options,
            "placeholder",
            &JsValue::from_str("Start writing. Type / for headings, lists, tasks, and more."),
        );
        let on_change = Closure::<dyn Fn(String)>::new(|text: String| {
            if let Some(app) = app() {
                app.dispatch(Input::EditPage {
                    title: None,
                    body: Some(text),
                });
                app.schedule_autosave();
            }
        });
        set(&options, "onChange", on_change.as_ref());
        on_change.forget();
        let on_link = Closure::<dyn Fn(String)>::new(|address: String| {
            let Some(app) = app() else { return };
            if let Some(page) = lazy_domain::page::parse_page_link(&address) {
                app.go_wiki(Wiki::Page(page));
                app.request_frame();
            } else if (address.starts_with("https://")
                || address.starts_with("http://")
                || address.starts_with("mailto:")
                || address.starts_with('/'))
                && let Some(window) = web_sys::window()
            {
                let _ = window.open_with_url_and_target_and_features(
                    &address,
                    "_blank",
                    "noopener,noreferrer",
                );
            }
        });
        set(&options, "onOpenLink", on_link.as_ref());
        on_link.forget();
        let on_files = Closure::<dyn Fn(JsValue)>::new(|files: JsValue| {
            if let (Some(app), Ok(files)) = (app(), files.dyn_into::<web_sys::FileList>()) {
                app.attach_page_files(files);
            }
        });
        set(&options, "onFiles", on_files.as_ref());
        on_files.forget();
        // The plain box goes; the editor takes its place.
        if let Some(plain) = by_id("page-body") {
            plain.remove();
        }
        let handle = call(module, "create", &[&parent, &options]);
        if handle.is_undefined() {
            return;
        }
        *self.editor.borrow_mut() = Some(handle);
        *self.editor_sent.borrow_mut() = EditorSent::default();
        self.request_frame();
    }

    /// Sends files pasted or dropped into the page to it.
    pub(super) fn attach_page_files(self: &Rc<Self>, files: web_sys::FileList) {
        let files: Vec<web_sys::File> = (0..files.length()).filter_map(|i| files.get(i)).collect();
        let this = self.clone();
        wasm_bindgen_futures::spawn_local(async move {
            for file in files {
                let Ok(buffer) = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await
                else {
                    continue;
                };
                let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
                let name = if file.name().is_empty() {
                    "pasted".to_owned()
                } else {
                    file.name()
                };
                this.dispatch(Input::AttachFile {
                    name,
                    source: FileSource::Bytes(FileBytes::new(bytes)),
                });
            }
        });
    }

    /// Brings the editor in line with the open page: its text when it changed under the editor,
    /// whether it can be written, the words notes are about, and the pages `@` offers. Each is
    /// sent only when it changed.
    pub(super) fn sync_editor(&self, editor: &JsValue) {
        let core = self.core.borrow();
        let Some(open) = core.open_page() else { return };
        let Some(page) = open.page.as_ref() else {
            return;
        };
        let doc = call(editor, "getDoc", &[]).as_string().unwrap_or_default();
        if doc != open.body {
            call(editor, "setDoc", &[&JsValue::from_str(&open.body)]);
        }
        let read_only = !(page.can_edit && page.trashed_at.is_none());
        let mut sent = self.editor_sent.borrow_mut();
        if sent.read_only != Some(read_only) {
            sent.read_only = Some(read_only);
            call(editor, "setReadOnly", &[&JsValue::from_bool(read_only)]);
        }
        // The words of each open note, where they are found now.
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        if let Some(notes) = core.page_notes().filter(|notes| notes.page == open.id) {
            for note in notes.notes.iter().filter(|n| n.completed_at.is_none()) {
                let (from, to) = (note.from as usize, note.to as usize);
                let at = if open.body.get(from..to) == Some(note.quote.as_str()) {
                    Some(from)
                } else {
                    open.body.find(&note.quote)
                };
                if let Some(at) = at {
                    ranges.push((
                        utf16_offset(&open.body, at),
                        utf16_offset(&open.body, at + note.quote.len()),
                    ));
                }
            }
        }
        if sent.highlights != ranges {
            let list: Array = ranges
                .iter()
                .map(|(from, to)| -> JsValue {
                    let pair: Array = [JsValue::from(*from), JsValue::from(*to)]
                        .into_iter()
                        .collect();
                    pair.into()
                })
                .collect();
            call(editor, "setHighlights", &[&list]);
            sent.highlights = ranges;
        }
        let pages: Vec<(String, String, String)> = core
            .page_list(None)
            .map(|view| {
                view.pages
                    .iter()
                    .filter(|p| p.id != open.id)
                    .map(|p| (p.id.to_string(), p.title.clone(), p.space_name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        if sent.pages != pages {
            let list: Array = pages
                .iter()
                .map(|(id, title, space)| -> JsValue {
                    let item = Object::new();
                    set(&item, "id", &JsValue::from_str(id));
                    set(&item, "title", &JsValue::from_str(title));
                    set(&item, "space", &JsValue::from_str(space));
                    item.into()
                })
                .collect();
            call(editor, "setPages", &[&list]);
            sent.pages = pages;
        }
    }
}

/// What was last sent to the editor, so the same is not sent again on every frame.
#[derive(Default)]
pub(super) struct EditorSent {
    read_only: Option<bool>,
    highlights: Vec<(u32, u32)>,
    pages: Vec<(String, String, String)>,
}

#[cfg(test)]
mod tests {
    use super::utf16_offset;

    #[test]
    fn byte_offsets_become_utf16_positions() {
        let text = "aé😀b";
        assert_eq!(utf16_offset(text, 0), 0);
        assert_eq!(utf16_offset(text, 1), 1);
        assert_eq!(utf16_offset(text, 3), 2);
        assert_eq!(utf16_offset(text, 7), 4);
        assert_eq!(utf16_offset(text, 8), 5);
        assert_eq!(
            utf16_offset(text, 5),
            2,
            "inside a character counts from its start"
        );
    }
}
