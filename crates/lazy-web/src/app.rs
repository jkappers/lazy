//! The page: holds the core, feeds it inputs, puts the views on the page, and turns what the
//! person does into inputs.
//!
//! # Inputs and drawing
//!
//! [`dispatch`] queues an input and, unless the queue is already being worked through, handles
//! every queued input in order: the core changes, its effects go to the [`Runtime`] (which may
//! queue more inputs, handled in the same pass), and a frame is requested. Drawing happens once per
//! animation frame however many inputs arrived, and never while the core is borrowed for an input.
//!
//! # What is never redrawn
//!
//! The text a person is typing lives in elements that are drawn once (the composers, the dialogs'
//! fields): drawing sets their value only when the core changed it (a sent message empties the
//! composer), never while they type. Lists are drawn by key ([`patch_rows`]): a row is replaced only
//! when its markup changed, so an image does not reload and a hovered row does not flicker when a
//! message arrives.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use lazy_client_core::{
    ClientCore, ComposerTarget, FileBytes, FileSource, HistoryStatus, Input, LocalFile,
    SessionPhase,
};
use lazy_domain::{
    AttachmentId, ConversationId, MessageId, OperationId, ReactionEmoji, UserId, WorkspaceId,
};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{
    Document, Element, Event, HtmlElement, HtmlInputElement, HtmlTextAreaElement, KeyboardEvent,
};

use crate::route::Route;
use crate::runtime::Runtime;
use crate::view::time::BrowserClock;
use crate::view::timeline::{Place, Row};
use crate::view::{self, AuthPath, Dialog, Menu, PickerFor, Setup, Suggesting, Ui};

mod editor;
mod wiki;

/// How often the core is told the time when nothing else happens.
const CLOCK_EVERY_MS: i32 = 30_000;

/// How close to the edge of a list counts as being at it, in pixels.
const EDGE: i32 = 48;

/// What the page shows as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Screen {
    None,
    Splash(String),
    SignIn {
        path: AuthPath,
        facts: Option<lazy_client_core::ServerFacts>,
    },
    /// Signed in, in no workspace: enter an invitation code.
    NoWorkspace,
    /// The guided steps after an owner makes an account.
    Setup(Setup, Option<String>, Vec<view::Emailed>),
    Shell,
}

/// What is on the page now, so drawing changes only what differs.
struct Page {
    screen: Screen,
    regions: HashMap<&'static str, String>,
    rows: Vec<(String, String)>,
    thread_rows: Vec<(String, String)>,
    dialog: Option<&'static str>,
    picker: bool,
    shown_conversation: Option<ConversationId>,
    shown_thread: Option<MessageId>,
    /// The next drawing scrolls the conversation to its newest message.
    to_bottom: bool,
    thread_to_bottom: bool,
    /// What was last told to the core about the lists' bottoms.
    reported_bottom: Option<(ConversationId, bool)>,
    reported_thread_bottom: Option<(MessageId, bool)>,
    /// The editing state the composer shows.
    shown_editing: Option<(ConversationId, MessageId)>,
}

pub(crate) struct App {
    core: RefCell<ClientCore>,
    ui: RefCell<Ui>,
    runtime: RefCell<Option<Rc<Runtime>>>,
    queue: RefCell<VecDeque<Input>>,
    draining: Cell<bool>,
    frame_requested: Cell<bool>,
    clock: BrowserClock,
    page: RefCell<Page>,
    /// A channel joined from the directory, to open once the core has it.
    open_when_joined: Cell<Option<ConversationId>>,
    /// A route from the address (opened page, back/forward) still to be shown, once signed in.
    pending_route: Cell<Option<Route>>,
    /// The next address change replaces the entry instead of adding one (it follows the address).
    replace_url: Cell<bool>,
    /// The open thread added a history entry, so Back (or the phone shell's back) can close it.
    thread_pushed: Cell<bool>,
    /// A selector to focus once the next drawing is done (a menu or the drawer closed: focus goes
    /// back to what opened it, which the redraw replaced).
    focus_after: Cell<Option<&'static str>>,
    /// The address has been brought in line with the page at least once.
    url_synced: Cell<bool>,
    /// Which composer the file chooser is for.
    attach_target: Cell<Option<ComposerTarget>>,
    /// Which logo the logo chooser is for.
    attach_logo: Cell<Option<lazy_domain::branding::LogoKind>>,
    /// The look on the page now: its stylesheet, forced scheme, and logo versions.
    applied_brand: RefCell<Option<AppliedBrand>>,
    /// Where the emoji picker was opened, to place it.
    picker_anchor: RefCell<Option<Element>>,
    /// A page is being made: open it when it arrives (D55).
    new_page_wanted: Cell<bool>,
    /// Counts edits to the open page; the save scheduled after the last one is the one that runs.
    autosave_epoch: Cell<u32>,
    /// A save of the open page is scheduled.
    autosave_pending: Cell<bool>,
    /// Counts keystrokes in the wiki's search; only the last one's search is sent.
    search_epoch: Cell<u32>,
    /// The page editor (D57), once its script has loaded and it is on the page.
    editor: RefCell<Option<JsValue>>,
    editor_loading: Cell<bool>,
    editor_sent: RefCell<editor::EditorSent>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn app() -> Option<Rc<App>> {
    APP.with(|app| app.borrow().clone())
}

/// The look the server shows before sign-in, or none (D53). Drawn only while signed out.
pub(crate) fn server_branding(branding: Option<lazy_domain::branding::WorkspaceBranding>) {
    if let Some(app) = app() {
        app.ui.borrow_mut().sign_in_brand = branding;
        app.request_frame();
    }
}

/// Queues an input for the core and handles the queue.
pub(crate) fn dispatch(input: Input) {
    if let Some(app) = app() {
        app.dispatch(input);
    }
}

/// The code in what a person typed or pasted: a whole invite link works as well as the code.
fn invite_code_from(text: &str) -> String {
    let text = text.trim();
    match text.split_once("invite=") {
        Some((_, rest)) => rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .collect(),
        None => text.to_owned(),
    }
}

fn document() -> Document {
    web_sys::window()
        .and_then(|window| window.document())
        .expect("a document")
}

/// What the page shows of the workspace's branding.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AppliedBrand {
    css: String,
    scheme: Option<&'static str>,
    logos: (u32, u32),
    title: Option<String>,
}

thread_local! {
    /// The workspace's stylesheets: `brand` (saved) and `preview` (being edited), in that order.
    static SHEETS: RefCell<HashMap<&'static str, JsValue>> = RefCell::new(HashMap::new());
}

/// Sets, or with `None` removes, one of the workspace's stylesheets. They are constructed
/// stylesheets adopted by the document, because the page's content security policy allows no
/// inline `<style>` (D47); adopted sheets come after the page's own, so they override it.
fn set_sheet(name: &'static str, css: Option<&str>) {
    use js_sys::{Array, Function, Reflect};
    let Some(window) = web_sys::window() else {
        return;
    };
    SHEETS.with(|sheets| {
        let mut sheets = sheets.borrow_mut();
        let mut removed = None;
        match css {
            Some(css) => {
                if !sheets.contains_key(name) {
                    let made = Reflect::get(&window, &"CSSStyleSheet".into())
                        .ok()
                        .and_then(|ctor| ctor.dyn_into::<Function>().ok())
                        .and_then(|ctor| Reflect::construct(&ctor, &Array::new()).ok());
                    match made {
                        Some(sheet) => {
                            sheets.insert(name, sheet);
                        }
                        // A browser without constructable stylesheets keeps the built-in look.
                        None => return,
                    }
                }
                if let Some(sheet) = sheets.get(name)
                    && let Some(replace) = Reflect::get(sheet, &"replaceSync".into())
                        .ok()
                        .and_then(|f| f.dyn_into::<Function>().ok())
                {
                    let _ = replace.call1(sheet, &JsValue::from_str(css));
                }
            }
            None => {
                if let Some(gone) = sheets.remove(name) {
                    removed = Some(gone);
                }
            }
        }
        // Others' sheets (the page editor's, D57) stay, ahead of these two.
        let ours: Vec<&JsValue> = sheets.values().chain(removed.as_ref()).collect();
        let adopted = Array::new();
        if let Ok(current) = Reflect::get(&document(), &"adoptedStyleSheets".into()) {
            for sheet in Array::from(&current).iter() {
                if !ours.iter().any(|mine| **mine == sheet) {
                    adopted.push(&sheet);
                }
            }
        }
        for key in ["brand", "preview"] {
            if let Some(sheet) = sheets.get(key) {
                adopted.push(sheet);
            }
        }
        let _ = Reflect::set(&document(), &"adoptedStyleSheets".into(), &adopted);
    });
}

fn set_scheme(scheme: Option<&str>) {
    if let Some(root) = document().document_element() {
        match scheme {
            Some(scheme) => {
                let _ = root.set_attribute("data-scheme", scheme);
            }
            None => {
                let _ = root.remove_attribute("data-scheme");
            }
        }
    }
}

/// Puts a look on the page: its stylesheet, and the forced color scheme (or none, to follow the
/// system). The built-in stylesheet stays; this one overrides its colors.
fn set_look(css: &str, scheme: Option<&str>) {
    set_sheet("brand", Some(css));
    set_scheme(scheme);
}

/// Shows a look that is not saved yet, over the saved one; `None` takes it away and goes back to
/// the saved look's scheme.
fn set_preview(look: Option<(String, Option<&'static str>)>, saved: Option<&'static str>) {
    match look {
        Some((css, scheme)) => {
            set_sheet("preview", Some(&css));
            set_scheme(scheme);
        }
        None => {
            set_sheet("preview", None);
            set_scheme(saved);
        }
    }
}

/// Colors the preset swatches: `data-colors` holds three colors, which the page's content
/// security policy does not let an inline `style` attribute carry, so they are set through the
/// element's style object instead.
fn paint_swatches(root: &Element) {
    let Ok(swatches) = root.query_selector_all(".swatch[data-colors]") else {
        return;
    };
    for index in 0..swatches.length() {
        if let Some(swatch) = swatches
            .item(index)
            .and_then(|n| n.dyn_into::<HtmlElement>().ok())
            && let Some(colors) = swatch.get_attribute("data-colors")
        {
            let parts: Vec<&str> = colors.split(',').collect();
            if let [a, b, c] = parts[..] {
                let _ = swatch.style().set_property(
                    "background",
                    &format!("linear-gradient(90deg,{a} 0 33%,{b} 33% 66%,{c} 66%)"),
                );
            }
        }
    }
}

fn by_id(id: &str) -> Option<Element> {
    document().get_element_by_id(id)
}

fn textarea(id: &str) -> Option<HtmlTextAreaElement> {
    by_id(id).and_then(|element| element.dyn_into().ok())
}

fn input(id: &str) -> Option<HtmlInputElement> {
    by_id(id).and_then(|element| element.dyn_into().ok())
}

/// Starts the web client on the page's `#app` element.
pub(crate) fn start() {
    let app = Rc::new(App {
        core: RefCell::new(ClientCore::new()),
        ui: RefCell::new(Ui::default()),
        runtime: RefCell::new(None),
        queue: RefCell::new(VecDeque::new()),
        draining: Cell::new(false),
        frame_requested: Cell::new(false),
        clock: BrowserClock::new(),
        page: RefCell::new(Page {
            screen: Screen::None,
            regions: HashMap::new(),
            rows: Vec::new(),
            thread_rows: Vec::new(),
            dialog: None,
            picker: false,
            shown_conversation: None,
            shown_thread: None,
            to_bottom: true,
            thread_to_bottom: true,
            reported_bottom: None,
            reported_thread_bottom: None,
            shown_editing: None,
        }),
        open_when_joined: Cell::new(None),
        pending_route: Cell::new(None),
        replace_url: Cell::new(false),
        thread_pushed: Cell::new(false),
        focus_after: Cell::new(None),
        url_synced: Cell::new(false),
        attach_target: Cell::new(None),
        attach_logo: Cell::new(None),
        applied_brand: RefCell::new(None),
        picker_anchor: RefCell::new(None),
        new_page_wanted: Cell::new(false),
        autosave_epoch: Cell::new(0),
        autosave_pending: Cell::new(false),
        search_epoch: Cell::new(0),
        editor: RefCell::new(None),
        editor_loading: Cell::new(false),
        editor_sent: RefCell::new(editor::EditorSent::default()),
    });
    let runtime = Runtime::new(Rc::new(dispatch));
    let startup = runtime.startup_state();
    *app.runtime.borrow_mut() = Some(runtime);
    APP.with(|slot| *slot.borrow_mut() = Some(app.clone()));
    listen();
    // Start in the look last shown, until the workspace says what it is now.
    // A page that will ask for a sign-in starts in what strangers are shown, not in a past
    // member's look (D54).
    let cached = if startup.session_restored {
        crate::store::branding()
    } else {
        crate::store::signin_brand().unwrap_or_default()
    };
    set_look(&cached.css(), cached.scheme.forced());
    // An invite link opens the join form with its code in and checked.
    if let Some(search) = web_sys::window().and_then(|window| window.location().search().ok()) {
        let code = invite_code_from(search.trim_start_matches('?'));
        if search.contains("invite=") && !code.is_empty() {
            let mut ui = app.ui.borrow_mut();
            ui.path = AuthPath::Join;
            ui.invite = code;
            ui.invite_to_preview = true;
        }
    }
    if let Some(window) = web_sys::window() {
        let shell = window
            .navigator()
            .user_agent()
            .is_ok_and(|agent| agent.contains("LazyShell/"));
        view::html::set_in_shell(shell);
        // The address may name a place to open once signed in (D51).
        if let Ok(path) = window.location().pathname() {
            let route = Route::parse(&path);
            if route != Route::Home {
                app.pending_route.set(Some(route));
            }
        }
        let on_pop = app.clone();
        let popped = Closure::<dyn Fn()>::new(move || on_pop.on_popstate());
        let _ =
            window.add_event_listener_with_callback("popstate", popped.as_ref().unchecked_ref());
        popped.forget();
        let back = Closure::<dyn Fn() -> bool>::new(go_back);
        let _ = js_sys::Reflect::set(&window, &JsValue::from_str("lazyBack"), back.as_ref());
        back.forget();
    }
    // The core has no clock: it is told the time now and every half minute, as the desktop
    // runtime does (and before each batch of realtime frames, `realtime.rs`).
    app.dispatch(Input::Clock(lazy_domain::Timestamp::now()));
    let tick = Closure::<dyn Fn()>::new(|| dispatch(Input::Clock(lazy_domain::Timestamp::now())));
    if let Some(window) = web_sys::window() {
        let _ = window.set_interval_with_callback_and_timeout_and_arguments_0(
            tick.as_ref().unchecked_ref(),
            CLOCK_EVERY_MS,
        );
    }
    tick.forget();
    app.dispatch(Input::Started(startup));
    app.dispatch(Input::NotificationPermissionChanged(
        crate::runtime::notification_permission(),
    ));
    report_window_active();
}

impl App {
    fn dispatch(self: &Rc<Self>, input: Input) {
        // Going to a conversation, or another workspace, leaves the wiki (D55).
        if matches!(
            input,
            Input::SelectConversation(_)
                | Input::OpenThread { .. }
                | Input::OpenPermalink(_)
                | Input::SwitchWorkspace(_)
        ) && self.ui.borrow().wiki.is_some()
        {
            self.close_wiki();
        }
        self.queue.borrow_mut().push_back(input);
        if self.draining.replace(true) {
            return;
        }
        loop {
            let Some(input) = self.queue.borrow_mut().pop_front() else {
                break;
            };
            let output = self.core.borrow_mut().handle(input);
            for change in &output.changes {
                self.note_change(change);
            }
            let runtime = self.runtime.borrow().clone();
            if let Some(runtime) = runtime {
                for effect in output.effects {
                    runtime.execute(effect);
                }
            }
        }
        self.draining.set(false);
        self.after_inputs();
        self.follow_address();
        self.request_frame();
    }

    /// What a change means for the page beyond redrawing.
    fn note_change(&self, change: &lazy_client_core::Change) {
        use lazy_client_core::Change;
        match change {
            Change::TimelineReset { conversation } => {
                if Some(*conversation) == self.core.borrow().selected_conversation() {
                    self.page.borrow_mut().to_bottom = true;
                }
            }
            Change::ThreadReset { .. } => self.page.borrow_mut().thread_to_bottom = true,
            Change::ConversationOpened(_) => {
                let mut ui = self.ui.borrow_mut();
                if matches!(
                    ui.dialog,
                    Some(Dialog::CreateChannel | Dialog::NewMessage { .. } | Dialog::Browse)
                ) {
                    ui.dialog = None;
                }
            }
            Change::PhaseChanged => {
                let signed_out =
                    matches!(self.core.borrow().phase(), SessionPhase::SignedOut { .. });
                if signed_out {
                    let mut ui = self.ui.borrow_mut();
                    *ui = Ui {
                        path: ui.path,
                        invite: std::mem::take(&mut ui.invite),
                        invite_to_preview: ui.invite_to_preview,
                        server_asked: ui.server_asked,
                        ..Ui::default()
                    };
                }
            }
            _ => {}
        }
    }

    /// Shows the route the address names, once signed in, then keeps the address in line with
    /// the page (D51): a new entry for what a person does, the same entry for what the address
    /// itself caused.
    fn follow_address(self: &Rc<Self>) {
        if !matches!(self.core.borrow().phase(), SessionPhase::Ready) {
            return;
        }
        if let Some(route) = self.pending_route.take() {
            let was = self.replace_url.replace(true);
            self.apply_route(route);
            self.replace_url.set(was);
        }
        self.sync_address();
    }

    fn apply_route(self: &Rc<Self>, route: Route) {
        let mut wiki_place = None;
        let inputs = {
            let core = self.core.borrow();
            let known = |ws| core.workspaces().iter().any(|info| info.workspace.id == ws);
            let mut inputs = Vec::new();
            match route {
                Route::Home => {}
                Route::Workspace(ws) if known(ws) => {
                    inputs.push(Input::SwitchWorkspace(ws));
                    if core.open_thread().is_some() {
                        inputs.push(Input::CloseThread);
                    }
                }
                Route::Conversation(ws, conversation)
                    if known(ws) && core.conversation(conversation).is_some() =>
                {
                    inputs.push(Input::SwitchWorkspace(ws));
                    if core.open_thread().is_some() {
                        inputs.push(Input::CloseThread);
                    }
                    inputs.push(Input::SelectConversation(conversation));
                }
                Route::Thread(ws, conversation, root)
                    if known(ws) && core.conversation(conversation).is_some() =>
                {
                    inputs.push(Input::SwitchWorkspace(ws));
                    inputs.push(Input::OpenThread { conversation, root });
                }
                // The core says why when it cannot (not a member, deleted, not joined).
                Route::Message(workspace_id, conversation_id, message_id) => {
                    inputs.push(Input::OpenPermalink(lazy_domain::Permalink {
                        workspace_id,
                        conversation_id,
                        message_id,
                    }));
                }
                Route::Wiki(ws, place) if known(ws) => {
                    inputs.push(Input::SwitchWorkspace(ws));
                    wiki_place = Some(place);
                }
                // Not there for this person: the page keeps its own default.
                Route::Workspace(_)
                | Route::Conversation(..)
                | Route::Thread(..)
                | Route::Wiki(..) => {}
            }
            inputs
        };
        if !inputs.is_empty() {
            self.ui.borrow_mut().sidebar_open = false;
        }
        for input in inputs {
            self.dispatch(input);
        }
        if let Some(place) = wiki_place {
            self.go_wiki(place);
        }
    }

    /// The route of what the page shows now.
    fn route_now(&self) -> Option<Route> {
        let core = self.core.borrow();
        if !matches!(core.phase(), SessionPhase::Ready) {
            return None;
        }
        let ws = core.primary_workspace()?.workspace.id;
        if let Some(place) = self.ui.borrow().wiki {
            return Some(Route::Wiki(ws, place));
        }
        Some(match (core.open_thread(), core.selected_conversation()) {
            (Some(thread), _) => Route::Thread(ws, thread.conversation, thread.root),
            (None, Some(conversation)) => Route::Conversation(ws, conversation),
            (None, None) => Route::Workspace(ws),
        })
    }

    fn sync_address(&self) {
        if self.pending_route.get().is_some() {
            return;
        }
        let Some(target) = self.route_now() else {
            return;
        };
        let Some(window) = web_sys::window() else {
            return;
        };
        let location = window.location();
        let path = location.pathname().unwrap_or_default();
        let search = location.search().unwrap_or_default();
        let current = Route::parse(&path);
        // A shared message stays in the address while its conversation is what is shown.
        let keeps = matches!((current, target), (Route::Message(w, c, _), Route::Conversation(tw, tc)) if w == tw && c == tc);
        self.thread_pushed
            .set(self.thread_pushed.get() && matches!(target, Route::Thread(..)));
        if (keeps || path == target.to_path()) && search.is_empty() {
            self.url_synced.set(true);
            return;
        }
        let replace = self.replace_url.get() || !self.url_synced.get() || !search.is_empty();
        let Ok(history) = window.history() else {
            return;
        };
        let url = target.to_path();
        let _ = if replace {
            history.replace_state_with_url(&JsValue::NULL, "", Some(&url))
        } else {
            history.push_state_with_url(&JsValue::NULL, "", Some(&url))
        };
        if !replace && matches!(target, Route::Thread(..)) && !matches!(current, Route::Thread(..))
        {
            self.thread_pushed.set(true);
        }
        self.url_synced.set(true);
    }

    /// Back or forward: the address is the truth now.
    fn on_popstate(self: &Rc<Self>) {
        let path = web_sys::window()
            .and_then(|window| window.location().pathname().ok())
            .unwrap_or_default();
        self.pending_route.set(Some(Route::parse(&path)));
        self.follow_address();
    }

    /// Follow-ups that need the inputs to have settled.
    fn after_inputs(self: &Rc<Self>) {
        // A password change that was answered: a refusal is shown by the action; one that went
        // through empties the fields and says so.
        if self.ui.borrow().password_sent {
            let state = self
                .core
                .borrow()
                .action(lazy_client_core::ActionKind::ChangePassword)
                .clone();
            match state {
                lazy_client_core::ActionState::InFlight => {}
                lazy_client_core::ActionState::Failed(_) => {
                    self.ui.borrow_mut().password_sent = false;
                }
                lazy_client_core::ActionState::Idle => {
                    {
                        let mut ui = self.ui.borrow_mut();
                        ui.password_sent = false;
                        ui.password_changed = true;
                    }
                    if let Ok(fields) =
                        document().query_selector_all("#password-form input[type=password]")
                    {
                        for index in 0..fields.length() {
                            if let Some(field) = fields
                                .item(index)
                                .and_then(|node| node.dyn_into::<HtmlInputElement>().ok())
                            {
                                field.set_value("");
                            }
                        }
                    }
                }
            }
        }
        if self.ui.borrow().setup_sent {
            let core = self.core.borrow();
            let state = |kind| core.action(kind).clone();
            let renamed = state(lazy_client_core::ActionKind::UpdateWorkspace);
            let created = state(lazy_client_core::ActionKind::CreateWorkspace);
            drop(core);
            use lazy_client_core::ActionState::{Failed, Idle, InFlight};
            let busy = matches!(renamed, InFlight) || matches!(created, InFlight);
            let failed = matches!(renamed, Failed(_)) || matches!(created, Failed(_));
            if failed {
                self.ui.borrow_mut().setup_sent = false;
            } else if !busy {
                let mut ui = self.ui.borrow_mut();
                ui.setup_sent = false;
                ui.setup = Some(Setup::Invite);
                drop(ui);
                // An invitation can only be made once the list is open.
                self.dispatch(Input::OpenInvitations);
                self.dispatch(Input::CreateInvitation {
                    expires_in_secs: Some(lazy_domain::workspace::DEFAULT_INVITE_TTL_SECS),
                    max_uses: None,
                });
            }
            let _ = Idle;
        }
        if let Some(id) = self.open_when_joined.get() {
            let joined = self.core.borrow().conversation(id).is_some();
            if joined {
                self.open_when_joined.set(None);
                self.ui.borrow_mut().dialog = None;
                self.dispatch(Input::SelectConversation(id));
            }
        }
        self.wiki_after_inputs();
    }

    /// The link to hand out for an invitation's code: this page's address plus the code.
    fn link_for(code: &str) -> Option<String> {
        let location = web_sys::window()?.location();
        let origin = location.origin().ok()?;
        let path = location.pathname().ok()?;
        Some(format!("{origin}{path}?invite={code}"))
    }

    /// Files the invitation just made: a link for anyone goes in the box, one emailed to a person
    /// goes on the list (with its link, if the email could not be sent), once each.
    fn track_invitations(&self) {
        let created = self.core.borrow().invitations().created.clone();
        let Some(created) = created else { return };
        let Some(link) = Self::link_for(created.code.expose()) else {
            return;
        };
        let mut ui = self.ui.borrow_mut();
        match created.invitation.invitee_email {
            None => ui.setup_link = Some(link),
            Some(email) => {
                if !ui
                    .setup_emailed
                    .iter()
                    .any(|e| e.id == created.invitation.id)
                {
                    ui.setup_emailed.push(view::Emailed {
                        id: created.invitation.id,
                        email,
                        sent: created.emailed,
                        link,
                    });
                }
            }
        }
    }

    fn request_frame(self: &Rc<Self>) {
        if self.frame_requested.replace(true) {
            return;
        }
        let this = self.clone();
        let callback = Closure::once_into_js(move || {
            this.frame_requested.set(false);
            this.draw();
        });
        if let Some(window) = web_sys::window() {
            let _ = window.request_animation_frame(callback.unchecked_ref());
        }
    }

    // ----- Drawing -----

    fn draw(self: &Rc<Self>) {
        let phase = self.core.borrow().phase().clone();
        match phase {
            SessionPhase::Loading => self.show_screen(Screen::Splash("Loading…".to_owned())),
            SessionPhase::Unreachable { message } => {
                self.show_screen(Screen::Splash(message));
            }
            SessionPhase::SignedOut { .. } | SessionPhase::SigningIn => {
                let (path, ask_server, preview) = {
                    let mut ui = self.ui.borrow_mut();
                    let ask = !ui.server_asked && matches!(phase, SessionPhase::SignedOut { .. });
                    ui.server_asked |= ask;
                    (ui.path, ask, std::mem::take(&mut ui.invite_to_preview))
                };
                let facts = self.core.borrow().server_facts();
                self.show_screen(Screen::SignIn { path, facts });
                self.draw_sign_in_brand();
                if ask_server {
                    // What the server says about taking accounts shapes which paths are offered.
                    self.dispatch(Input::CheckServer);
                }
                if preview {
                    let code = self.ui.borrow().invite.clone();
                    self.dispatch(Input::PreviewInvitation { code });
                }
                self.patch(
                    "invite-preview",
                    view::signin::invite_preview(&self.core.borrow()),
                );
                let (status, busy) = view::signin::status(&self.core.borrow());
                self.patch("signin-status", status);
                if let Some(button) = by_id("signin-submit") {
                    let _ = if busy {
                        button.set_attribute("disabled", "")
                    } else {
                        button.remove_attribute("disabled")
                    };
                }
            }
            SessionPhase::Ready => {
                if self.core.borrow().workspaces().is_empty() {
                    self.show_screen(Screen::NoWorkspace);
                    let state = self
                        .core
                        .borrow()
                        .action(lazy_client_core::ActionKind::AcceptInvitation)
                        .clone();
                    let text = match state {
                        lazy_client_core::ActionState::Failed(message) => {
                            format!("<span class=\"error\">{}</span>", view::html::esc(&message))
                        }
                        lazy_client_core::ActionState::InFlight => "Joining…".to_owned(),
                        lazy_client_core::ActionState::Idle => String::new(),
                    };
                    self.patch("join-status", text);
                    return;
                }
                let setup = self.ui.borrow().setup;
                if let Some(step) = setup {
                    if step == Setup::Invite {
                        self.track_invitations();
                    }
                    let (link, emailed) = {
                        let ui = self.ui.borrow();
                        match step {
                            Setup::Invite => (ui.setup_link.clone(), ui.setup_emailed.clone()),
                            Setup::Name => (None, Vec::new()),
                        }
                    };
                    self.show_screen(Screen::Setup(step, link, emailed));
                    let core = self.core.borrow();
                    let state = match step {
                        Setup::Invite => core
                            .action(lazy_client_core::ActionKind::CreateInvitation)
                            .clone(),
                        Setup::Name => match core
                            .action(lazy_client_core::ActionKind::UpdateWorkspace)
                            .clone()
                        {
                            lazy_client_core::ActionState::Idle => core
                                .action(lazy_client_core::ActionKind::CreateWorkspace)
                                .clone(),
                            other => other,
                        },
                    };
                    drop(core);
                    let text = match state {
                        lazy_client_core::ActionState::Failed(message) => {
                            format!("<span class=\"error\">{}</span>", view::html::esc(&message))
                        }
                        lazy_client_core::ActionState::InFlight => match step {
                            Setup::Invite => "Sending…".to_owned(),
                            Setup::Name => "Saving…".to_owned(),
                        },
                        lazy_client_core::ActionState::Idle => String::new(),
                    };
                    self.patch("setup-status", text);
                    return;
                }
                self.show_screen(Screen::Shell);
                self.draw_shell();
            }
        }
    }

    fn show_screen(&self, screen: Screen) {
        let mut page = self.page.borrow_mut();
        if page.screen == screen {
            return;
        }
        let Some(root) = by_id("app") else { return };
        let html = match &screen {
            Screen::None => String::new(),
            Screen::Splash(text) => {
                let retry = matches!(self.core.borrow().phase(), SessionPhase::Unreachable { .. });
                view::splash(text, retry)
            }
            Screen::SignIn { path, .. } => {
                let core = self.core.borrow();
                view::signin::form(&core, *path, &self.ui.borrow().invite)
            }
            Screen::NoWorkspace => view::signin::no_workspace(),
            Screen::Setup(step, link, emailed) => {
                view::signin::setup(*step, link.as_deref(), emailed)
            }
            Screen::Shell => SHELL
                .replace("{attach}", view::icons::icon("attach"))
                .replace("{smile}", view::icons::icon("smile"))
                .replace("{jump}", view::jump_key_plain()),
        };
        root.set_inner_html(&html);
        *page = Page {
            screen: screen.clone(),
            regions: HashMap::new(),
            rows: Vec::new(),
            thread_rows: Vec::new(),
            dialog: None,
            picker: false,
            shown_conversation: None,
            shown_thread: None,
            to_bottom: true,
            thread_to_bottom: true,
            reported_bottom: None,
            reported_thread_bottom: None,
            shown_editing: None,
        };
        drop(page);
        if matches!(
            screen,
            Screen::SignIn { .. } | Screen::NoWorkspace | Screen::Setup(..)
        ) {
            self.settle_auth_focus();
        }
        if screen == Screen::Shell {
            listen_scrolling();
        }
    }

    /// After a sign-in card is drawn: refill what was typed before a path change, then put focus
    /// on the path button that was pressed, or else on the first field.
    fn settle_auth_focus(&self) {
        let (draft, pressed) = {
            let mut ui = self.ui.borrow_mut();
            (std::mem::take(&mut ui.draft), ui.focus_path.take())
        };
        for (name, value) in draft {
            if let Some(field) = document()
                .query_selector(&format!(".signin input[name={name}]"))
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                field.set_value(&value);
            }
        }
        let target = pressed
            .and_then(|action| {
                document()
                    .query_selector(&format!(".paths [data-action=\"{action}\"]"))
                    .ok()
                    .flatten()
            })
            .or_else(|| {
                document()
                    .query_selector(".signin input:not([readonly])")
                    .ok()
                    .flatten()
            })
            .and_then(|e| e.dyn_into::<HtmlElement>().ok());
        if let Some(target) = target {
            let _ = target.focus();
        }
    }

    /// Sets a region's markup if it changed.
    fn patch(&self, id: &'static str, html: String) {
        let mut page = self.page.borrow_mut();
        if page.regions.get(id) == Some(&html) {
            return;
        }
        if let Some(element) = by_id(id) {
            element.set_inner_html(&html);
            page.regions.insert(id, html);
        }
    }

    /// Puts the workspace's branding on the page when it changed: colors, the browser tab's icon
    /// and title. Remembers it for the next page load.
    fn apply_branding(&self) {
        let core = self.core.borrow();
        let Some(branding) = core.workspace_branding() else {
            return;
        };
        let name = core
            .workspace_rail()
            .into_iter()
            .find(|item| item.active)
            .map(|item| item.name);
        let branded =
            !branding.is_default_look() || branding.mark_version + branding.wordmark_version > 0;
        let now = AppliedBrand {
            css: branding.css(),
            scheme: branding.scheme.forced(),
            logos: (branding.mark_version, branding.wordmark_version),
            title: if branded { name } else { None },
        };
        if self.applied_brand.borrow().as_ref() == Some(&now) {
            return;
        }
        set_look(&now.css, now.scheme);
        crate::store::save_branding(&branding);
        let document = document();
        document.set_title(now.title.as_deref().unwrap_or("Lazy"));
        if let (Some(link), Some(workspace)) = (
            document.query_selector("link[rel=icon]").ok().flatten(),
            core.primary_workspace_id(),
        ) {
            if branding.mark_version > 0 {
                let href = lazy_protocol::paths::workspace_logo(
                    workspace,
                    lazy_domain::branding::LogoKind::Mark,
                    branding.mark_version,
                );
                let _ = link.set_attribute("href", &href);
                let _ = link.set_attribute("type", "image/png");
            } else {
                let _ = link.set_attribute("href", "favicon.svg");
                let _ = link.set_attribute("type", "image/svg+xml");
            }
        }
        *self.applied_brand.borrow_mut() = Some(now);
    }

    /// The sign-in screen in the workspace's look, when the owners show it there: its colors,
    /// and its wordmark or icon in place of the product name.
    fn draw_sign_in_brand(&self) {
        use lazy_domain::branding::LogoKind;
        // What is on the page before sign-in: what the server says strangers see, or until it has
        // answered the same as last time. A member's look is never used here (D54).
        let brand = self
            .ui
            .borrow()
            .sign_in_brand
            .or_else(crate::store::signin_brand);
        let look = brand.unwrap_or_default();
        *self.applied_brand.borrow_mut() = None;
        set_look(&look.css(), look.scheme.forced());
        let html = match brand {
            Some(b) if b.wordmark_version > 0 => format!(
                "<img class=\"brand-logo\" src=\"{}\" alt=\"Sign in\">",
                lazy_protocol::paths::server_logo(LogoKind::Wordmark, b.wordmark_version)
            ),
            Some(b) if b.mark_version > 0 => format!(
                "<img class=\"brand-logo mark\" src=\"{}\" alt=\"Sign in\">",
                lazy_protocol::paths::server_logo(LogoKind::Mark, b.mark_version)
            ),
            _ => "Lazy".to_owned(),
        };
        self.patch("signin-brand", html);
    }

    fn draw_shell(self: &Rc<Self>) {
        self.apply_branding();
        let core = self.core.borrow();
        let ui = self.ui.borrow();
        self.patch("sidebar", view::sidebar::sidebar(&core, &ui));
        set_class(&by_id("shell"), "sidebar-open", ui.sidebar_open);
        if let Some(selector) = self.focus_after.take()
            && let Some(element) = document()
                .query_selector(selector)
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        {
            let _ = element.focus();
        }
        if let Some(place) = ui.wiki {
            drop(ui);
            drop(core);
            self.draw_wiki(place);
            self.draw_overlays();
            return;
        }
        set_hidden(&by_id("wiki"), true);
        set_hidden(&by_id("main"), false);
        let selected = core.selected_conversation();

        // The composer follows the conversation.
        let changed = self.page.borrow().shown_conversation != selected;
        if changed {
            {
                let mut page = self.page.borrow_mut();
                page.shown_conversation = selected;
                page.rows.clear();
                page.to_bottom = true;
                page.reported_bottom = None;
                page.shown_editing = None;
            }
            if let Some(rows) = by_id("rows") {
                rows.set_inner_html("");
            }
            if let (Some(draft), Some(id)) = (textarea("draft"), selected) {
                draft.set_value(core.draft(id));
                draft.set_placeholder(&view::composer_placeholder(&core, id));
                autosize(&draft);
                if !is_narrow() {
                    let _ = draft.focus();
                }
            }
        }
        let Some(id) = selected else {
            self.patch("header", String::new());
            self.patch(
                "rows",
                "<div class=\"empty\"><img class=\"moss\" src=\"moss-welcome.webp\" alt=\"\" width=\"104\" height=\"104\"><p>Pick a conversation to start.</p></div>".to_owned(),
            );
            return;
        };
        self.patch("header", view::header(&core, id));
        self.patch("banner", view::banner(&core));

        // Composer: blocked, editing, or writing.
        let blocker = view::composer_blocker(&core, id);
        set_hidden(&by_id("composer"), blocker.is_some());
        self.patch("blocker", blocker.unwrap_or_default());
        self.patch(
            "chips",
            view::chips(&core, ComposerTarget::Conversation(id)),
        );
        self.patch("suggest", suggestions(&core, &ui, "draft", id));
        let editing = ui.editing.filter(|(conversation, _)| *conversation == id);
        if self.page.borrow().shown_editing != editing {
            self.page.borrow_mut().shown_editing = editing;
            if let Some(draft) = textarea("draft") {
                match editing {
                    Some((conversation, message)) => {
                        let text = core.edit_text(conversation, message).unwrap_or_default();
                        draft.set_value(&text);
                        let _ = draft.focus();
                    }
                    None => draft.set_value(core.draft(id)),
                }
                autosize(&draft);
            }
            self.patch(
                "editing-bar",
                if editing.is_some() {
                    "<span>Editing your message</span><button type=\"button\" class=\"link\" data-action=\"stop-editing\">Cancel</button><span class=\"muted\">Enter to save · Esc to cancel</span>".to_owned()
                } else {
                    String::new()
                },
            );
            set_class(&by_id("composer"), "is-editing", editing.is_some());
        } else if editing.is_none()
            && let Some(draft) = textarea("draft")
            && draft.value() != core.draft(id)
        {
            // The core changed the draft (a message was sent).
            draft.set_value(core.draft(id));
            autosize(&draft);
        }

        // The messages.
        let rows = view::timeline::conversation_rows(&core, &ui, &self.clock, id);
        if let Some(scroller) = by_id("timeline") {
            let to_bottom = self.page.borrow().to_bottom;
            let was_at_bottom = at_bottom(&scroller);
            let (height, top) = (scroller.scroll_height(), scroller.scroll_top());
            let first_before = first_message_key(&self.page.borrow().rows);
            {
                let mut page = self.page.borrow_mut();
                if let Some(container) = by_id("rows") {
                    patch_rows(&container, &mut page.rows, rows);
                }
            }
            let first_after = first_message_key(&self.page.borrow().rows);
            if to_bottom || was_at_bottom {
                scroller.set_scroll_top(scroller.scroll_height());
                self.page.borrow_mut().to_bottom = false;
            } else if first_before != first_after {
                // Older messages arrived above: keep what was on screen where it was.
                scroller.set_scroll_top(scroller.scroll_height() - (height - top));
            }
        }

        // A message to show: a permalink or a search result.
        if let Some(target) = core.jump_target()
            && target.thread.is_none()
            && target.conversation == id
        {
            let key = view::key_text(target.key);
            if let Some(row) = document()
                .query_selector(&format!("#rows [data-key=\"{key}\"]"))
                .ok()
                .flatten()
            {
                row.scroll_into_view_with_bool(false);
                flash(&row);
                self.page.borrow_mut().to_bottom = false;
                let this = self.clone();
                defer(move || this.dispatch(Input::ClearJumpTarget));
            }
        }

        drop(ui);
        drop(core);
        self.draw_thread();
        self.draw_overlays();
        self.report_bottoms();
    }

    fn draw_thread(self: &Rc<Self>) {
        let core = self.core.borrow();
        let ui = self.ui.borrow();
        let open = core.open_thread();
        set_hidden(&by_id("thread"), open.is_none());
        set_class(&by_id("shell"), "thread-open", open.is_some());
        let Some(open) = open else {
            self.page.borrow_mut().shown_thread = None;
            return;
        };
        let root = open.root;
        if self.page.borrow().shown_thread != Some(root) {
            {
                let mut page = self.page.borrow_mut();
                page.shown_thread = Some(root);
                page.thread_rows.clear();
                page.thread_to_bottom = true;
                page.reported_thread_bottom = None;
            }
            if let Some(rows) = by_id("thread-rows") {
                rows.set_inner_html("");
            }
            if let Some(draft) = textarea("thread-draft") {
                draft.set_value(core.thread_draft(root));
                autosize(&draft);
                // On a phone this would raise the keyboard over the thread just opened to read.
                if !is_narrow() {
                    let _ = draft.focus();
                }
            }
        } else if let Some(draft) = textarea("thread-draft")
            && draft.value() != core.thread_draft(root)
        {
            draft.set_value(core.thread_draft(root));
            autosize(&draft);
        }
        let following = core.thread_state(root).is_some_and(|state| state.following);
        self.patch(
            "thread-head",
            format!(
                "<div><h2>Thread</h2><span class=\"muted\">{}</span></div><div class=\"hd-side\"><button type=\"button\" class=\"small\" data-action=\"follow-thread\" data-msg=\"{root}\" aria-pressed=\"{following}\">{}</button><button type=\"button\" class=\"icon\" data-action=\"close-thread\" aria-label=\"Close the thread\">{}</button></div>",
                view::html::esc(&view::conversation_name(&core, open.conversation)),
                if following { "Following" } else { "Follow" },
                view::icons::icon("close")
            ),
        );
        self.patch(
            "thread-chips",
            view::chips(&core, ComposerTarget::Thread(root)),
        );
        self.patch(
            "thread-suggest",
            suggestions(&core, &ui, "thread-draft", open.conversation),
        );
        let Some(thread) = core.thread(root) else {
            return;
        };
        // The root and the replies each have their own day dividers: their keys are kept apart.
        let section = |prefix: &str, rows: Vec<Row>| -> Vec<Row> {
            rows.into_iter()
                .map(|(key, html)| (format!("{prefix}{key}"), html))
                .collect()
        };
        let mut rows: Vec<Row> = Vec::new();
        if let Some(root_item) = thread.root {
            rows.extend(section(
                "t",
                view::timeline::item_rows(
                    &core,
                    &ui,
                    &self.clock,
                    open.conversation,
                    std::slice::from_ref(root_item),
                    None,
                    Place::Thread,
                ),
            ));
            let count = thread.replies.len();
            rows.push((
                "replies".to_owned(),
                format!(
                    "<div class=\"replies-line\"><span>{}</span></div>",
                    match count {
                        0 => "No replies yet".to_owned(),
                        1 => "1 reply".to_owned(),
                        n => format!("{n} replies"),
                    }
                ),
            ));
        }
        match thread.history {
            HistoryStatus::Ready { has_more: true } => rows.push((
                "older".to_owned(),
                format!("<div class=\"history\"><button type=\"button\" class=\"link\" data-action=\"older-replies\" data-msg=\"{root}\">Show older replies</button></div>"),
            )),
            HistoryStatus::Loading | HistoryStatus::NotLoaded => rows.push((
                "older".to_owned(),
                "<div class=\"history\">Loading replies…</div>".to_owned(),
            )),
            HistoryStatus::Failed { message } => rows.push((
                "older".to_owned(),
                format!(
                    "<div class=\"history failed\">{} <button type=\"button\" class=\"link\" data-action=\"older-replies\" data-msg=\"{root}\">Try again</button></div>",
                    view::html::esc(message)
                ),
            )),
            HistoryStatus::Ready { has_more: false } => {}
        }
        rows.extend(section(
            "r",
            view::timeline::item_rows(
                &core,
                &ui,
                &self.clock,
                open.conversation,
                thread.replies,
                None,
                Place::Thread,
            ),
        ));
        if let Some(scroller) = by_id("thread-scroll") {
            let to_bottom = self.page.borrow().thread_to_bottom;
            let was_at_bottom = at_bottom(&scroller);
            {
                let mut page = self.page.borrow_mut();
                if let Some(container) = by_id("thread-rows") {
                    patch_rows(&container, &mut page.thread_rows, rows);
                }
            }
            if to_bottom || was_at_bottom {
                scroller.set_scroll_top(scroller.scroll_height());
                self.page.borrow_mut().thread_to_bottom = false;
            }
        }
    }

    fn draw_overlays(self: &Rc<Self>) {
        let core = self.core.borrow();
        let ui = self.ui.borrow();
        // A dialog.
        let kind = ui.dialog.as_ref().map(Dialog::kind);
        if self.page.borrow().dialog != kind {
            self.page.borrow_mut().dialog = kind;
            self.page.borrow_mut().regions.remove("dlg-body");
            self.page.borrow_mut().regions.remove("dlg-status");
            if let Some(overlay) = by_id("overlay") {
                match &ui.dialog {
                    Some(dialog) => {
                        overlay.set_inner_html(&view::dialogs::shell(&core, dialog));
                        paint_swatches(&overlay);
                        if let Some(field) = overlay
                            .query_selector(".dialog input")
                            .ok()
                            .flatten()
                            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
                        {
                            let _ = field.focus();
                        }
                    }
                    None => overlay.set_inner_html(""),
                }
            }
        }
        if let Some(dialog) = &ui.dialog {
            self.patch("dlg-body", view::dialogs::body(&core, &self.clock, dialog));
            if let Dialog::Account(page) = dialog {
                self.patch(
                    "dlg-status",
                    view::dialogs::account_status(&core, *page, ui.password_changed),
                );
            }
            if let Dialog::Settings(page) = dialog {
                self.patch("dlg-status", view::settings::status(&core));
                if *page == view::SettingsPage::Branding {
                    self.patch("brand-logos", view::settings::logos(&core));
                }
            }
            if let Dialog::CreateChannel = dialog {
                self.patch(
                    "dlg-status",
                    view::dialogs::action_status(
                        &core,
                        lazy_client_core::ActionKind::CreateChannel,
                    ),
                );
            }
        }
        // The emoji picker or a menu, in the popover.
        let popover = by_id("popover");
        if let Some(_target) = ui.picker {
            if !self.page.borrow().picker {
                self.page.borrow_mut().picker = true;
                self.page.borrow_mut().regions.remove("picker-body");
                self.page.borrow_mut().regions.remove("popover-menu");
                if let Some(popover) = &popover {
                    popover.set_inner_html(&view::dialogs::picker_shell());
                    place_popover(popover, self.picker_anchor.borrow().as_ref(), 340, 380);
                }
                if let Some(field) = input("picker-q") {
                    field.set_value(&ui.picker_query);
                    let _ = field.focus();
                }
            }
            self.patch(
                "picker-body",
                view::dialogs::picker_body(&core, &ui.picker_query),
            );
        } else {
            let menu_html = match ui.menu {
                Some(Menu::Workspace) => Some(view::sidebar::workspace_menu(&core)),
                Some(Menu::Account) => Some(view::sidebar::account_menu(&core)),
                Some(Menu::Conversation(id)) => Some(view::sidebar::conversation_menu(&core, id)),
                None => None,
            };
            let was_picker = self.page.borrow_mut().picker;
            self.page.borrow_mut().picker = false;
            if let Some(popover) = &popover {
                match menu_html {
                    Some(html) => {
                        let key = format!("{:?}", ui.menu);
                        let shown = self.page.borrow().regions.get("popover-menu").cloned();
                        if shown.as_deref() != Some(&format!("{key}{html}")) || was_picker {
                            popover.set_inner_html(&html);
                            let first = popover
                                .query_selector(".menu button")
                                .ok()
                                .flatten()
                                .and_then(|e| e.dyn_into::<HtmlElement>().ok());
                            let anchor = match ui.menu {
                                Some(Menu::Workspace) => {
                                    document().query_selector(".sb-head .ws").ok().flatten()
                                }
                                Some(Menu::Account) => {
                                    document().query_selector(".sb-me .me").ok().flatten()
                                }
                                _ => document()
                                    .query_selector("[data-action=\"conversation-menu\"]")
                                    .ok()
                                    .flatten(),
                            };
                            let height = if ui.menu == Some(Menu::Account) {
                                270
                            } else {
                                200
                            };
                            place_popover(popover, anchor.as_ref(), 260, height);
                            if let Some(first) = first {
                                let _ = first.focus();
                            }
                            self.page
                                .borrow_mut()
                                .regions
                                .insert("popover-menu", format!("{key}{html}"));
                        }
                    }
                    None => {
                        if self.page.borrow().regions.contains_key("popover-menu") || was_picker {
                            popover.set_inner_html("");
                            self.page.borrow_mut().regions.remove("popover-menu");
                        }
                    }
                }
            }
        }
    }

    /// Tells the core whether the newest message of each list is on screen (it marks them read
    /// only then).
    fn report_bottoms(self: &Rc<Self>) {
        let selected = self.core.borrow().selected_conversation();
        if let (Some(id), Some(scroller)) = (selected, by_id("timeline")) {
            let bottom = at_bottom(&scroller) && page_visible();
            if self.page.borrow().reported_bottom != Some((id, bottom)) {
                self.page.borrow_mut().reported_bottom = Some((id, bottom));
                let this = self.clone();
                defer(move || {
                    this.dispatch(Input::TimelineAtBottom {
                        conversation: id,
                        at_bottom: bottom,
                    })
                });
            }
        }
        let thread = self.core.borrow().open_thread();
        if let (Some(open), Some(scroller)) = (thread, by_id("thread-scroll")) {
            let bottom = at_bottom(&scroller) && page_visible();
            if self.page.borrow().reported_thread_bottom != Some((open.root, bottom)) {
                self.page.borrow_mut().reported_thread_bottom = Some((open.root, bottom));
                let this = self.clone();
                defer(move || {
                    this.dispatch(Input::ThreadAtBottom {
                        root: open.root,
                        at_bottom: bottom,
                    })
                });
            }
        }
    }

    /// Asks for older messages when the list is scrolled near its top.
    fn scrolled(self: &Rc<Self>) {
        let selected = self.core.borrow().selected_conversation();
        if let (Some(id), Some(scroller)) = (selected, by_id("timeline"))
            && scroller.scroll_top() < EDGE * 4
        {
            let more = matches!(
                self.core.borrow().history_status(id),
                HistoryStatus::Ready { has_more: true }
            );
            if more {
                self.dispatch(Input::LoadOlder { conversation: id });
            }
        }
        let thread = self.core.borrow().open_thread();
        if let Some(open) = thread
            && let Some(scroller) = by_id("thread-scroll")
            && scroller.scroll_top() < EDGE
        {
            let more = self.core.borrow().thread(open.root).is_some_and(|thread| {
                matches!(thread.history, HistoryStatus::Ready { has_more: true })
            });
            if more {
                let this = self.clone();
                defer(move || this.dispatch(Input::LoadOlderReplies { root: open.root }));
            }
        }
        self.report_bottoms();
    }

    // ----- What the person does -----

    fn send_composer(self: &Rc<Self>) {
        let Some(draft) = textarea("draft") else {
            return;
        };
        let Some(id) = self.core.borrow().selected_conversation() else {
            return;
        };
        let text = draft.value();
        self.ui.borrow_mut().suggest = None;
        let editing = self.ui.borrow().editing;
        if let Some((conversation, message)) = editing {
            self.ui.borrow_mut().editing = None;
            self.dispatch(Input::EditMessage {
                conversation,
                message,
                text,
            });
            return;
        }
        self.dispatch(Input::SendMessage {
            conversation: id,
            text,
        });
        self.page.borrow_mut().to_bottom = true;
    }

    fn send_reply(self: &Rc<Self>) {
        let Some(open) = self.core.borrow().open_thread() else {
            return;
        };
        let Some(draft) = textarea("thread-draft") else {
            return;
        };
        let also = input("also-channel").is_some_and(|check| check.checked());
        self.ui.borrow_mut().suggest = None;
        self.dispatch(Input::SendReply {
            conversation: open.conversation,
            root: open.root,
            text: draft.value(),
            also_in_channel: also,
        });
        if let Some(check) = input("also-channel") {
            check.set_checked(false);
        }
        self.page.borrow_mut().thread_to_bottom = true;
    }

    /// Edits the person's newest message (Up in an empty composer).
    fn edit_last(self: &Rc<Self>) -> bool {
        let core = self.core.borrow();
        let Some(id) = core.selected_conversation() else {
            return false;
        };
        let last = core
            .timeline(id)
            .iter()
            .rev()
            .filter_map(|item| item.message_id())
            .find(|message| core.can_edit_message(id, *message));
        drop(core);
        match last {
            Some(message) => {
                self.ui.borrow_mut().editing = Some((id, message));
                self.request_frame();
                true
            }
            None => false,
        }
    }

    fn stop_editing(self: &Rc<Self>) {
        self.ui.borrow_mut().editing = None;
        self.request_frame();
    }

    fn close_dialog(self: &Rc<Self>) {
        let dialog = self.ui.borrow_mut().dialog.take();
        match dialog {
            Some(Dialog::Browse) => self.dispatch(Input::CloseBrowse),
            Some(Dialog::NewMessage { .. }) => self.dispatch(Input::ClosePeople),
            Some(Dialog::Search) => self.dispatch(Input::CloseSearch),
            Some(Dialog::CreateChannel) => self.dispatch(Input::DismissAction(
                lazy_client_core::ActionKind::CreateChannel,
            )),
            Some(Dialog::Settings(_)) => {
                // A look tried but not saved goes away with the dialog.
                let saved = self
                    .core
                    .borrow()
                    .workspace_branding()
                    .map(|b| b.scheme.forced());
                set_preview(None, saved.flatten());
                self.dispatch(Input::DismissAction(
                    lazy_client_core::ActionKind::UpdateWorkspace,
                ));
            }
            Some(Dialog::Account(_)) => {
                {
                    let mut ui = self.ui.borrow_mut();
                    ui.password_sent = false;
                    ui.password_changed = false;
                }
                self.dispatch(Input::DismissAction(
                    lazy_client_core::ActionKind::ChangePassword,
                ));
                self.dispatch(Input::DismissAction(
                    lazy_client_core::ActionKind::UpdateProfile,
                ));
            }
            _ => self.request_frame(),
        }
    }

    fn open_dialog(self: &Rc<Self>, dialog: Dialog) {
        self.close_popover();
        if self.ui.borrow().dialog.is_some() {
            self.close_dialog();
        }
        let input = match &dialog {
            Dialog::Browse => Some(Input::BrowseChannels),
            Dialog::NewMessage { .. } => Some(Input::OpenPeople),
            Dialog::Search => Some(Input::OpenSearch),
            _ => None,
        };
        self.ui.borrow_mut().dialog = Some(dialog);
        match input {
            Some(input) => self.dispatch(input),
            None => self.request_frame(),
        }
    }

    fn close_popover(self: &Rc<Self>) {
        let mut ui = self.ui.borrow_mut();
        let open = ui.picker.is_some() || ui.menu.is_some();
        let back = match ui.menu {
            Some(Menu::Workspace) => Some(".sb-head .ws"),
            Some(Menu::Account) => Some(".sb-me .me"),
            Some(Menu::Conversation(_)) => Some("[data-action=\"conversation-menu\"]"),
            None => None,
        };
        ui.picker = None;
        ui.picker_query.clear();
        ui.menu = None;
        let page_menu = std::mem::take(&mut ui.page_menu);
        drop(ui);
        if page_menu {
            self.request_frame();
        }
        if open {
            self.focus_after.set(back);
            self.request_frame();
        }
    }

    fn open_picker(self: &Rc<Self>, target: PickerFor, anchor: Element) {
        *self.picker_anchor.borrow_mut() = Some(anchor);
        let mut ui = self.ui.borrow_mut();
        ui.menu = None;
        ui.picker = Some(target);
        ui.picker_query.clear();
        drop(ui);
        self.page.borrow_mut().picker = false;
        self.request_frame();
    }

    fn pick_emoji(self: &Rc<Self>, emoji: ReactionEmoji) {
        let target = self.ui.borrow().picker;
        self.close_popover();
        match target {
            Some(PickerFor::Reaction {
                conversation,
                message,
            }) => {
                self.dispatch(Input::RecordEmojiUse(emoji));
                if !self
                    .core
                    .borrow()
                    .reacted_by_me(conversation, message, emoji)
                {
                    self.dispatch(Input::ToggleReaction {
                        conversation,
                        message,
                        emoji,
                    });
                }
            }
            Some(PickerFor::Composer) => {
                self.dispatch(Input::RecordEmojiUse(emoji));
                let text = emoji_text(&self.core.borrow(), emoji);
                self.insert_text("draft", &text);
            }
            Some(PickerFor::Thread) => {
                self.dispatch(Input::RecordEmojiUse(emoji));
                let text = emoji_text(&self.core.borrow(), emoji);
                self.insert_text("thread-draft", &text);
            }
            None => {}
        }
    }

    /// Puts text at the caret of a composer, as if typed.
    fn insert_text(self: &Rc<Self>, id: &str, text: &str) {
        let Some(area) = textarea(id) else { return };
        let value = area.value();
        let units: Vec<u16> = value.encode_utf16().collect();
        let start = area
            .selection_start()
            .ok()
            .flatten()
            .unwrap_or(units.len() as u32) as usize;
        let end = area.selection_end().ok().flatten().unwrap_or(start as u32) as usize;
        let (start, end) = (
            start.min(units.len()),
            end.min(units.len()).max(start.min(units.len())),
        );
        let before = String::from_utf16_lossy(&units[..start]);
        let after = String::from_utf16_lossy(&units[end..]);
        let new = format!("{before}{text}{after}");
        area.set_value(&new);
        let caret = (start + text.encode_utf16().count()) as u32;
        let _ = area.set_selection_range(caret, caret);
        let _ = area.focus();
        self.typed(id);
    }

    /// A composer's text changed.
    fn typed(self: &Rc<Self>, id: &str) {
        let Some(area) = textarea(id) else { return };
        autosize(&area);
        self.update_suggest(id, &area);
        match id {
            "draft" => {
                if self.ui.borrow().editing.is_some() {
                    return;
                }
                let selected = self.core.borrow().selected_conversation();
                if let Some(conversation) = selected {
                    self.dispatch(Input::SetDraft {
                        conversation,
                        text: area.value(),
                    });
                }
            }
            "thread-draft" => {
                let open = self.core.borrow().open_thread();
                if let Some(open) = open {
                    self.dispatch(Input::SetThreadDraft {
                        root: open.root,
                        text: area.value(),
                    });
                }
            }
            _ => {}
        }
    }

    /// Opens, moves, or closes the suggestions for the word at the caret of a composer.
    fn update_suggest(self: &Rc<Self>, id: &str, area: &HtmlTextAreaElement) {
        let field: &'static str = match id {
            "draft" => "draft",
            "thread-draft" => "thread-draft",
            _ => return,
        };
        let caret = area.selection_start().ok().flatten().unwrap_or(0);
        let token = view::suggest::token_at(&area.value(), caret);
        let mut ui = self.ui.borrow_mut();
        let next = token.map(|token| {
            let highlighted = match &ui.suggest {
                Some(open) if open.field == field && open.token.query == token.query => {
                    open.highlighted
                }
                _ => 0,
            };
            Suggesting {
                field,
                token,
                highlighted,
            }
        });
        if ui.suggest != next {
            ui.suggest = next;
            drop(ui);
            self.request_frame();
        }
    }

    /// The suggestions now on offer, for the open list.
    fn suggestion_items(&self) -> Vec<view::suggest::Item> {
        let ui = self.ui.borrow();
        let Some(open) = &ui.suggest else {
            return Vec::new();
        };
        let core = self.core.borrow();
        let conversation = match open.field {
            "thread-draft" => core.open_thread().map(|t| t.conversation),
            _ => core.selected_conversation(),
        };
        conversation
            .map(|id| view::suggest::items(&core, id, &open.token))
            .unwrap_or_default()
    }

    /// Keys while suggestions are open. `true` when the key was used.
    fn suggest_key(self: &Rc<Self>, key: &str) -> bool {
        let count = self.suggestion_items().len();
        if count == 0 {
            return false;
        }
        match key {
            "ArrowDown" | "ArrowUp" => {
                if let Some(open) = &mut self.ui.borrow_mut().suggest {
                    let step: isize = if key == "ArrowDown" { 1 } else { -1 };
                    open.highlighted =
                        (open.highlighted as isize + step).rem_euclid(count as isize) as usize;
                }
                self.request_frame();
                true
            }
            "Enter" | "Tab" => {
                let index = self
                    .ui
                    .borrow()
                    .suggest
                    .as_ref()
                    .map_or(0, |s| s.highlighted);
                self.pick_suggestion(index);
                true
            }
            "Escape" => {
                self.ui.borrow_mut().suggest = None;
                self.request_frame();
                true
            }
            _ => false,
        }
    }

    /// Replaces the word being typed with suggestion `index`.
    fn pick_suggestion(self: &Rc<Self>, index: usize) {
        let items = self.suggestion_items();
        let Some(open) = self.ui.borrow_mut().suggest.take() else {
            return;
        };
        let Some(item) = items.get(index.min(items.len().saturating_sub(1))) else {
            return;
        };
        let Some(area) = textarea(open.field) else {
            return;
        };
        let units: Vec<u16> = area.value().encode_utf16().collect();
        let start = (open.token.start as usize).min(units.len());
        let end = (open.token.end as usize).clamp(start, units.len());
        let new = format!(
            "{}{}{}",
            String::from_utf16_lossy(&units[..start]),
            item.insert,
            String::from_utf16_lossy(&units[end..])
        );
        area.set_value(&new);
        let caret = (start + item.insert.encode_utf16().count()) as u32;
        let _ = area.set_selection_range(caret, caret);
        let _ = area.focus();
        self.typed(open.field);
        self.request_frame();
    }

    fn set_logo(self: &Rc<Self>, kind: lazy_domain::branding::LogoKind, file: web_sys::File) {
        let this = self.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let Ok(buffer) = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await else {
                return;
            };
            let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
            this.dispatch(Input::SetWorkspaceLogo {
                kind,
                source: FileSource::Bytes(FileBytes::new(bytes)),
            });
        });
    }

    /// Fills the branding form from a `branding.json` and shows it, or says why it cannot be used.
    fn load_branding_file(self: &Rc<Self>, file: web_sys::File) {
        let this = self.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let Ok(buffer) = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await else {
                return;
            };
            let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
            let loaded = String::from_utf8(bytes)
                .map_err(|_| "That file is not a Lazy branding file.".to_owned())
                .and_then(|text| view::settings::branding_from_file(&text));
            match loaded {
                Ok(branding) => {
                    this.fill_branding_form(branding);
                    if let Some(show) = by_id("branding-form")
                        .and_then(|form| {
                            form.query_selector("[name=\"show_on_sign_in\"]")
                                .ok()
                                .flatten()
                        })
                        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
                    {
                        show.set_checked(branding.show_on_sign_in);
                    }
                    this.preview_branding();
                }
                Err(message) => this.patch(
                    "dlg-status",
                    format!("<span class=\"error\">{}</span>", view::html::esc(&message)),
                ),
            }
        });
    }

    fn attach(self: &Rc<Self>, target: ComposerTarget, files: web_sys::FileList) {
        let files: Vec<web_sys::File> = (0..files.length()).filter_map(|i| files.get(i)).collect();
        if files.is_empty() {
            return;
        }
        let this = self.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let mut chosen = Vec::new();
            for file in files {
                let Ok(buffer) = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await
                else {
                    continue;
                };
                let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
                chosen.push(LocalFile {
                    source: FileSource::Bytes(FileBytes::new(bytes)),
                    name: file.name(),
                });
            }
            if !chosen.is_empty() {
                this.dispatch(Input::AttachFiles {
                    target,
                    files: chosen,
                });
            }
        });
    }

    fn on_action(self: &Rc<Self>, action: &str, element: &Element, event: &Event) {
        if self.on_wiki_action(action, element, event) {
            return;
        }
        let attr = |name: &str| {
            element
                .get_attribute(&format!("data-{name}"))
                .unwrap_or_default()
        };
        let conv = || attr("conv").parse::<ConversationId>().ok();
        let msg = || attr("msg").parse::<MessageId>().ok();
        match action {
            "select" => {
                if let Some(id) = conv() {
                    let mut ui = self.ui.borrow_mut();
                    ui.sidebar_open = false;
                    ui.editing = None;
                    ui.suggest = None;
                    drop(ui);
                    self.dispatch(Input::SelectConversation(id));
                }
            }
            "toggle-sidebar" => {
                let open = !self.ui.borrow().sidebar_open;
                self.ui.borrow_mut().sidebar_open = open;
                self.focus_after.set(Some(if open {
                    ".sidebar .conv.active, .sidebar .conv"
                } else {
                    ".menu-toggle"
                }));
                self.request_frame();
            }
            "load-older" => {
                if let Some(id) = conv() {
                    self.dispatch(Input::LoadOlder { conversation: id });
                }
            }
            "open-thread" => {
                if let (Some(conversation), Some(root)) = (conv(), msg()) {
                    self.dispatch(Input::OpenThread { conversation, root });
                }
            }
            "close-thread" => self.dispatch(Input::CloseThread),
            "older-replies" => {
                if let Some(root) = msg() {
                    self.dispatch(Input::LoadOlderReplies { root });
                }
            }
            "follow-thread" => {
                if let Some(root) = msg() {
                    let following = self
                        .core
                        .borrow()
                        .thread_state(root)
                        .is_some_and(|state| state.following);
                    self.dispatch(Input::SetThreadFollow {
                        root,
                        following: !following,
                    });
                }
            }
            "edit" => {
                if let (Some(conversation), Some(message)) = (conv(), msg()) {
                    self.ui.borrow_mut().editing = Some((conversation, message));
                    self.request_frame();
                }
            }
            "stop-editing" => self.stop_editing(),
            "delete" => {
                if let (Some(conversation), Some(message)) = (conv(), msg())
                    && confirm("Delete this message? This can't be undone.")
                {
                    self.dispatch(Input::DeleteMessage {
                        conversation,
                        message,
                    });
                }
            }
            "react" => {
                if let (Some(conversation), Some(message)) = (conv(), msg()) {
                    self.open_picker(
                        PickerFor::Reaction {
                            conversation,
                            message,
                        },
                        element.clone(),
                    );
                }
            }
            "toggle-reaction" => {
                if let (Some(conversation), Some(message), Ok(emoji)) =
                    (conv(), msg(), ReactionEmoji::parse(&attr("emoji")))
                {
                    self.dispatch(Input::ToggleReaction {
                        conversation,
                        message,
                        emoji,
                    });
                }
            }
            "pick-emoji" => {
                if let Ok(emoji) = ReactionEmoji::parse(&attr("emoji")) {
                    self.pick_emoji(emoji);
                }
            }
            "composer-emoji" => self.open_picker(PickerFor::Composer, element.clone()),
            "thread-emoji" => self.open_picker(PickerFor::Thread, element.clone()),
            "attach" => {
                let target = if attr("target") == "thread" {
                    self.core
                        .borrow()
                        .open_thread()
                        .map(|open| ComposerTarget::Thread(open.root))
                } else {
                    self.core
                        .borrow()
                        .selected_conversation()
                        .map(ComposerTarget::Conversation)
                };
                if let (Some(target), Some(chooser)) = (target, input("file-input")) {
                    self.attach_target.set(Some(target));
                    chooser.set_value("");
                    chooser.click();
                }
            }
            "remove-file" | "retry-file" => {
                let target = if attr("target") == "thread" {
                    self.core
                        .borrow()
                        .open_thread()
                        .map(|open| ComposerTarget::Thread(open.root))
                } else {
                    self.core
                        .borrow()
                        .selected_conversation()
                        .map(ComposerTarget::Conversation)
                };
                if let (Some(target), Ok(attachment)) = (target, attr("id").parse::<AttachmentId>())
                {
                    self.dispatch(if action == "remove-file" {
                        Input::RemoveAttachment { target, attachment }
                    } else {
                        Input::RetryAttachment { target, attachment }
                    });
                }
            }
            "send" => self.send_composer(),
            "send-reply" => self.send_reply(),
            "retry-send" | "discard-send" => {
                if let (Some(conversation), Ok(operation)) =
                    (conv(), attr("op").parse::<OperationId>())
                {
                    self.dispatch(if action == "retry-send" {
                        Input::RetryOperation {
                            conversation,
                            operation,
                        }
                    } else {
                        Input::DiscardOperation {
                            conversation,
                            operation,
                        }
                    });
                }
            }
            "retry-edit" | "cancel-edit" => {
                if let (Some(conversation), Some(message)) = (conv(), msg()) {
                    self.dispatch(if action == "retry-edit" {
                        Input::RetryEdit {
                            conversation,
                            message,
                        }
                    } else {
                        Input::CancelEdit {
                            conversation,
                            message,
                        }
                    });
                }
            }
            "favorite" => {
                if let Some(id) = conv() {
                    let favorite = self
                        .core
                        .borrow()
                        .user_state(id)
                        .is_some_and(|s| s.favorite);
                    self.ui.borrow_mut().menu = None;
                    self.dispatch(Input::SetFavorite {
                        id,
                        favorite: !favorite,
                    });
                }
            }
            "conversation-menu" => {
                if let Some(id) = conv() {
                    let open = self.ui.borrow().menu == Some(Menu::Conversation(id));
                    self.ui.borrow_mut().picker = None;
                    self.ui.borrow_mut().menu = (!open).then_some(Menu::Conversation(id));
                    self.request_frame();
                }
            }
            "account-menu" => {
                let open = self.ui.borrow().menu == Some(Menu::Account);
                self.ui.borrow_mut().picker = None;
                self.ui.borrow_mut().menu = (!open).then_some(Menu::Account);
                self.request_frame();
            }
            "account" => {
                if let Some(page) = view::AccountPage::parse(&attr("page")) {
                    self.ui.borrow_mut().menu = None;
                    self.open_dialog(Dialog::Account(page));
                }
            }
            "settings" => {
                if let Some(page) = view::SettingsPage::parse(&attr("page")) {
                    self.ui.borrow_mut().menu = None;
                    if self.core.borrow().can_manage_workspace() {
                        self.open_dialog(Dialog::Settings(page));
                    }
                }
            }
            "brand-preset" => {
                let index: usize = attr("index").parse().unwrap_or(0);
                if let Some(preset) = lazy_domain::branding::PRESETS.get(index) {
                    self.fill_branding_form(preset.branding);
                    self.preview_branding();
                }
            }
            "brand-reset" => {
                self.fill_branding_form(lazy_domain::branding::WorkspaceBranding::default());
                self.preview_branding();
            }
            "brand-export" => match self.read_branding_form() {
                Ok(branding) => {
                    let text = view::settings::branding_file(branding);
                    let href = format!(
                        "data:application/json;charset=utf-8,{}",
                        js_sys::encode_uri_component(&text)
                    );
                    if let Ok(link) = document().create_element("a") {
                        let _ = link.set_attribute("href", &href);
                        let _ = link.set_attribute("download", "branding.json");
                        if let Ok(link) = link.dyn_into::<HtmlElement>() {
                            link.click();
                        }
                    }
                }
                Err(message) => self.patch(
                    "dlg-status",
                    format!("<span class=\"error\">{}</span>", view::html::esc(&message)),
                ),
            },
            "brand-import" => {
                if let Some(chooser) = input("brand-file") {
                    chooser.set_value("");
                    chooser.click();
                }
            }
            "logo-pick" | "logo-remove" => {
                if let Some(kind) = lazy_domain::branding::LogoKind::parse(&attr("kind")) {
                    if action == "logo-remove" {
                        self.dispatch(Input::RemoveWorkspaceLogo { kind });
                    } else if let Some(chooser) = input("logo-input") {
                        self.attach_logo.set(Some(kind));
                        chooser.set_value("");
                        chooser.click();
                    }
                }
            }
            "workspace-menu" => {
                let open = self.ui.borrow().menu == Some(Menu::Workspace);
                self.ui.borrow_mut().picker = None;
                self.ui.borrow_mut().menu = (!open).then_some(Menu::Workspace);
                self.request_frame();
            }
            "leave" => {
                if let Some(id) = conv() {
                    self.ui.borrow_mut().menu = None;
                    let name = view::conversation_name(&self.core.borrow(), id);
                    if confirm(&format!("Leave {name}?")) {
                        self.dispatch(Input::LeaveChannel(id));
                    } else {
                        self.request_frame();
                    }
                }
            }
            "join" => {
                if let Some(id) = conv() {
                    self.open_when_joined.set(Some(id));
                    self.dispatch(Input::JoinChannel(id));
                }
            }
            "open-channel" => {
                if let Some(id) = conv() {
                    if self.core.borrow().conversation(id).is_some() {
                        self.ui.borrow_mut().dialog = None;
                        self.dispatch(Input::CloseBrowse);
                        self.dispatch(Input::SelectConversation(id));
                    } else {
                        self.open_when_joined.set(Some(id));
                        self.dispatch(Input::JoinChannel(id));
                    }
                }
            }
            "switch-workspace" => {
                if let Ok(id) = attr("id").parse::<WorkspaceId>() {
                    self.ui.borrow_mut().menu = None;
                    self.dispatch(Input::SwitchWorkspace(id));
                }
            }
            // The shell takes this address and shows its server screen (D49).
            "change-server" => {
                if let Some(window) = web_sys::window() {
                    let _ = window.location().set_href("lazy-shell://change-server");
                }
            }
            "sign-out" => {
                self.ui.borrow_mut().menu = None;
                self.dispatch(Input::SignOut);
            }
            "browse" => self.open_dialog(Dialog::Browse),
            "create-channel" => self.open_dialog(Dialog::CreateChannel),
            "new-message" => self.open_dialog(Dialog::NewMessage { picked: Vec::new() }),
            "open-search" => self.open_dialog(Dialog::Search),
            "open-switcher" => self.open_dialog(Dialog::Switcher {
                query: String::new(),
                highlighted: 0,
            }),
            "close-dialog" => self.close_dialog(),
            "pick-person" | "unpick-person" => {
                if let Ok(user) = attr("id").parse::<UserId>() {
                    if let Some(Dialog::NewMessage { picked }) = &mut self.ui.borrow_mut().dialog {
                        if let Some(at) = picked.iter().position(|p| *p == user) {
                            picked.remove(at);
                        } else if action == "pick-person" {
                            picked.push(user);
                        }
                    }
                    self.request_frame();
                }
            }
            "start-conversation" => {
                let picked = match &self.ui.borrow().dialog {
                    Some(Dialog::NewMessage { picked }) => picked.clone(),
                    _ => Vec::new(),
                };
                if !picked.is_empty() {
                    self.dispatch(Input::OpenConversation {
                        participants: picked,
                    });
                }
            }
            "recent-search" => {
                let query = attr("q");
                if let Some(field) = input("search-q") {
                    field.set_value(&query);
                }
                self.dispatch(Input::SetSearchQuery { text: query });
                self.dispatch(Input::RunSearch);
            }
            "open-hit" => {
                if let Ok(index) = attr("index").parse::<usize>() {
                    self.ui.borrow_mut().dialog = None;
                    self.dispatch(Input::OpenSearchHit(index));
                    self.dispatch(Input::CloseSearch);
                }
            }
            "search-more" => self.dispatch(Input::LoadMoreSearch),
            "browse-more" => self.dispatch(Input::LoadMoreBrowse),
            "people-more" => self.dispatch(Input::LoadMorePeople),
            "dialog-retry" => {
                let dialog = self.ui.borrow().dialog.clone();
                match dialog {
                    Some(Dialog::Browse) => {
                        let query = input("browse-q").map(|f| f.value()).unwrap_or_default();
                        self.dispatch(Input::SetBrowseQuery(query));
                    }
                    Some(Dialog::NewMessage { .. }) => {
                        let query = input("people-q").map(|f| f.value()).unwrap_or_default();
                        self.dispatch(Input::SetPeopleQuery(query));
                    }
                    _ => {}
                }
            }
            "switch-to" => {
                if let Ok(index) = attr("index").parse::<usize>() {
                    self.choose_switcher(index);
                }
            }
            "suggest-pick" => {
                if let Ok(index) = attr("index").parse::<usize>() {
                    self.pick_suggestion(index);
                }
            }
            "dismiss-notice" => self.dispatch(Input::DismissNotice),
            "notifications-on" => self.dispatch(Input::TurnOnNotifications),
            "notifications-later" => self.dispatch(Input::DismissNotificationPrompt),
            "edit-topic" | "rename" => {
                if let Some(id) = conv() {
                    self.ui.borrow_mut().menu = None;
                    let (question, current) = {
                        let core = self.core.borrow();
                        let conversation = core.conversation(id);
                        if action == "rename" {
                            (
                                "The channel's new name:",
                                conversation
                                    .and_then(|c| c.name.as_ref())
                                    .map(|name| name.as_str().to_owned())
                                    .unwrap_or_default(),
                            )
                        } else {
                            (
                                "The channel's topic (empty to clear it):",
                                conversation
                                    .and_then(|c| c.topic.clone())
                                    .unwrap_or_default(),
                            )
                        }
                    };
                    let answer = web_sys::window()
                        .and_then(|w| w.prompt_with_message_and_default(question, &current).ok())
                        .flatten();
                    match answer {
                        Some(text) if text != current => self.dispatch(if action == "rename" {
                            Input::UpdateConversation {
                                id,
                                name: Some(text),
                                topic: None,
                                description: None,
                            }
                        } else {
                            Input::UpdateConversation {
                                id,
                                name: None,
                                topic: Some(text),
                                description: None,
                            }
                        }),
                        _ => self.request_frame(),
                    }
                }
            }
            "retry-load" => self.dispatch(Input::RetryLoad),
            "path-sign-in" | "path-join" | "path-create" => {
                // The card is redrawn for the new path: carry what was typed, and put focus back
                // on the control that was pressed instead of the first field.
                let mut draft = HashMap::new();
                for name in ["display_name", "username"] {
                    let value = document()
                        .query_selector(&format!(".signin input[name={name}]"))
                        .ok()
                        .flatten()
                        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
                        .map(|field| field.value())
                        .filter(|value| !value.is_empty());
                    if let Some(value) = value {
                        draft.insert(name, value);
                    }
                }
                let mut ui = self.ui.borrow_mut();
                ui.draft = draft;
                ui.focus_path = Some(action.to_owned());
                ui.path = match action {
                    "path-join" => AuthPath::Join,
                    "path-create" => AuthPath::Create,
                    _ => AuthPath::SignIn,
                };
                drop(ui);
                // The form for the new path is drawn from scratch; the code (if any) stays.
                self.page.borrow_mut().screen = Screen::None;
                self.ui.borrow_mut().invite_to_preview = true;
                self.request_frame();
            }
            "setup-skip" => {
                {
                    let mut ui = self.ui.borrow_mut();
                    ui.setup = None;
                    ui.setup_link = None;
                    ui.setup_emailed.clear();
                }
                self.dispatch(Input::CloseInvitations);
            }
            "copy-invite" => {
                if let Some(window) = web_sys::window() {
                    let _ = window.navigator().clipboard().write_text(&attr("text"));
                }
                element.set_text_content(Some("Copied"));
            }
            // The address of one message (D51): opens in this client for anyone in the team.
            "copy-message-link" => {
                let workspace = self
                    .core
                    .borrow()
                    .primary_workspace()
                    .map(|info| info.workspace.id);
                if let (Some(workspace), Some(conversation), Some(message), Some(window)) =
                    (workspace, conv(), msg(), web_sys::window())
                {
                    let path = Route::Message(workspace, conversation, message).to_path();
                    if let Ok(origin) = window.location().origin() {
                        let _ = window
                            .navigator()
                            .clipboard()
                            .write_text(&format!("{origin}{path}"));
                        let _ = element.set_attribute("title", "Link copied");
                    }
                }
            }
            "permalink" => {
                if let Some(link) = lazy_domain::Permalink::parse(&attr("url")) {
                    self.dispatch(Input::OpenPermalink(link));
                }
            }
            _ => return,
        }
        event.prevent_default();
    }

    fn choose_switcher(self: &Rc<Self>, index: usize) {
        let query = match &self.ui.borrow().dialog {
            Some(Dialog::Switcher { query, .. }) => query.clone(),
            _ => return,
        };
        let results = self.core.borrow().quick_switcher_results(&query);
        if let Some(item) = results.get(index.min(results.len().saturating_sub(1))) {
            let target = item.target.clone();
            self.ui.borrow_mut().dialog = None;
            match target {
                lazy_client_core::QuickSwitcherTarget::BrowseChannels { .. } => {
                    self.open_dialog(Dialog::Browse)
                }
                lazy_client_core::QuickSwitcherTarget::Search => self.open_dialog(Dialog::Search),
                target => self.dispatch(Input::ChooseQuickSwitcher(target)),
            }
        }
    }

    fn on_submit(self: &Rc<Self>, form: &Element) {
        if self.on_wiki_submit(form) {
            return;
        }
        let field = |name: &str| {
            form.query_selector(&format!("[name=\"{name}\"]"))
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        };
        let value = |name: &str| field(name).map(|f| f.value()).unwrap_or_default();
        match form.id().as_str() {
            "signin-form" => self.dispatch(Input::SignIn {
                username: value("username"),
                password: value("password"),
            }),
            "create-form" => {
                self.ui.borrow_mut().setup = Some(Setup::Name);
                self.dispatch(Input::Register {
                    username: value("username"),
                    display_name: value("display_name"),
                    password: value("password"),
                    invite_code: invite_code_from(&value("invite_code")),
                });
            }
            "join-form" => self.dispatch(Input::AcceptInvitation {
                code: invite_code_from(&value("code")),
            }),
            "setup-email-form" => self.dispatch(Input::EmailInvitation {
                email: value("email"),
            }),
            "setup-name-form" => {
                let name = value("workspace_name");
                // A fresh server already seeded the owner's team; otherwise they make a new one.
                let rename = {
                    let core = self.core.borrow();
                    core.workspaces().len() == 1 && core.can_manage_workspace()
                };
                self.ui.borrow_mut().setup_sent = true;
                if rename {
                    self.dispatch(Input::UpdateWorkspace {
                        name: Some(name),
                        settings: None,
                        branding: None,
                    });
                } else {
                    self.dispatch(Input::CreateWorkspace { name });
                }
            }
            "register-form" => self.dispatch(Input::Register {
                username: value("username"),
                display_name: value("display_name"),
                password: value("password"),
                invite_code: invite_code_from(&value("invite_code")),
            }),
            "create-channel-form" => {
                let private = field("private").is_some_and(|f| f.checked());
                self.dispatch(Input::CreateChannel {
                    name: value("name"),
                    visibility: if private {
                        lazy_domain::ChannelVisibility::Private
                    } else {
                        lazy_domain::ChannelVisibility::Public
                    },
                    topic: value("topic"),
                    description: String::new(),
                });
            }
            "settings-form" => {
                let get = |name: &str| field(name).map(|f| f.value());
                self.dispatch(Input::UpdateWorkspace {
                    name: get("name"),
                    settings: Some(view::settings::settings_from_form(&get)),
                    branding: None,
                });
            }
            "branding-form" => match self.read_branding_form() {
                Ok(branding) => self.dispatch(Input::UpdateWorkspace {
                    name: None,
                    settings: None,
                    branding: Some(branding),
                }),
                Err(message) => self.patch(
                    "dlg-status",
                    format!("<span class=\"error\">{}</span>", view::html::esc(&message)),
                ),
            },
            "profile-form" => self.dispatch(Input::UpdateProfile {
                display_name: Some(value("display_name")),
            }),
            "password-form" => {
                {
                    let mut ui = self.ui.borrow_mut();
                    ui.password_sent = true;
                    ui.password_changed = false;
                }
                self.dispatch(Input::ChangePassword {
                    current: value("current"),
                    new: value("new"),
                    confirm: value("confirm"),
                });
            }
            "search-form" => {
                let query = input("search-q").map(|f| f.value()).unwrap_or_default();
                self.dispatch(Input::SetSearchQuery { text: query });
                self.dispatch(Input::RunSearch);
            }
            _ => {}
        }
    }

    /// The branding form as it stands, on top of the saved branding (which keeps the logos).
    fn read_branding_form(&self) -> Result<lazy_domain::branding::WorkspaceBranding, String> {
        let base = self.core.borrow().workspace_branding().unwrap_or_default();
        let Some(form) = by_id("branding-form") else {
            return Ok(base);
        };
        let get = |name: &str| {
            let field = form
                .query_selector(&format!("[name=\"{name}\"]"))
                .ok()
                .flatten()?
                .dyn_into::<HtmlInputElement>()
                .ok();
            match field {
                Some(field) if field.type_() == "checkbox" => {
                    Some(if field.checked() { "true" } else { "false" }.to_owned())
                }
                Some(field) => Some(field.value()),
                // A `select`.
                None => form
                    .query_selector(&format!("select[name=\"{name}\"]"))
                    .ok()
                    .flatten()
                    .and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
                    .map(|s| s.value()),
            }
        };
        view::settings::branding_from_form(base, &get)
    }

    /// Writes a look into the branding form's fields.
    fn fill_branding_form(&self, branding: lazy_domain::branding::WorkspaceBranding) {
        let Some(form) = by_id("branding-form") else {
            return;
        };
        let set = |name: &str, value: &str| {
            if let Some(element) = form
                .query_selector(&format!("[name=\"{name}\"]"))
                .ok()
                .flatten()
            {
                if let Ok(field) = element.clone().dyn_into::<HtmlInputElement>() {
                    field.set_value(value);
                } else if let Ok(select) = element.dyn_into::<web_sys::HtmlSelectElement>() {
                    select.set_value(value);
                }
            }
            if let Some(hex) = form
                .query_selector(&format!("[data-for=\"{name}\"]"))
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                hex.set_value(value);
            }
        };
        for (scheme, palette) in [("light", branding.light), ("dark", branding.dark)] {
            set(&format!("{scheme}.accent"), &palette.accent.to_string());
            set(&format!("{scheme}.sidebar"), &palette.sidebar.to_string());
            set(&format!("{scheme}.surface"), &palette.surface.to_string());
            set(&format!("{scheme}.text"), &palette.text.to_string());
        }
        set(
            "scheme",
            match branding.scheme {
                lazy_domain::branding::Scheme::Auto => "auto",
                lazy_domain::branding::Scheme::Light => "light",
                lazy_domain::branding::Scheme::Dark => "dark",
            },
        );
        set(
            "radius",
            match branding.radius {
                lazy_domain::branding::Radius::Sharp => "sharp",
                lazy_domain::branding::Radius::Soft => "soft",
                lazy_domain::branding::Radius::Round => "round",
            },
        );
    }

    /// Shows the branding form's look on the whole page while it is being edited, or says why it
    /// cannot be used.
    fn preview_branding(&self) {
        let saved = self
            .core
            .borrow()
            .workspace_branding()
            .and_then(|b| b.scheme.forced());
        match self.read_branding_form() {
            Ok(branding) => {
                // A default look has no stylesheet of its own, so the preview needs the saved
                // one taken away: an empty override is not enough when the saved look is not.
                set_preview(Some((branding.css(), branding.scheme.forced())), saved);
                self.patch("dlg-status", String::new());
            }
            Err(message) => self.patch(
                "dlg-status",
                format!("<span class=\"error\">{}</span>", view::html::esc(&message)),
            ),
        }
    }

    fn on_input(self: &Rc<Self>, target: &Element) {
        if self.on_wiki_input(target) {
            return;
        }
        if let Some(field) = target.dyn_ref::<HtmlInputElement>()
            && target.closest("#branding-form").ok().flatten().is_some()
        {
            // The color picker and its hex box follow each other.
            if field.type_() == "color" {
                let name = field.name();
                if let Some(hex) = by_id("branding-form")
                    .and_then(|f| {
                        f.query_selector(&format!("[data-for=\"{name}\"]"))
                            .ok()
                            .flatten()
                    })
                    .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
                {
                    hex.set_value(&field.value());
                }
            } else if let Some(name) = field.get_attribute("data-for")
                && lazy_domain::branding::Rgb::parse(field.value().trim()).is_ok()
                && let Some(color) = by_id("branding-form")
                    .and_then(|f| {
                        f.query_selector(&format!("[name=\"{name}\"]"))
                            .ok()
                            .flatten()
                    })
                    .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                color.set_value(field.value().trim());
            }
            // A hex box that is half typed has no color yet: the picker keeps the last good one.
            self.preview_branding();
            return;
        }
        match target.id().as_str() {
            id @ ("draft" | "thread-draft") => self.typed(id),
            "invite-code" => {
                if let Some(field) = input("invite-code") {
                    let code = invite_code_from(&field.value());
                    self.ui.borrow_mut().invite = code.clone();
                    self.dispatch(Input::PreviewInvitation { code });
                }
            }
            "browse-q" => {
                if let Some(field) = input("browse-q") {
                    self.dispatch(Input::SetBrowseQuery(field.value()));
                }
            }
            "people-q" => {
                if let Some(field) = input("people-q") {
                    self.dispatch(Input::SetPeopleQuery(field.value()));
                }
            }
            "switcher-q" => {
                if let Some(field) = input("switcher-q") {
                    if let Some(Dialog::Switcher { query, highlighted }) =
                        &mut self.ui.borrow_mut().dialog
                    {
                        *query = field.value();
                        *highlighted = 0;
                    }
                    self.request_frame();
                }
            }
            "picker-q" => {
                if let Some(field) = input("picker-q") {
                    self.ui.borrow_mut().picker_query = field.value();
                    self.request_frame();
                }
            }
            _ => {}
        }
    }

    /// Keys. `true` when the key was used.
    fn on_key(self: &Rc<Self>, event: &KeyboardEvent, target: Option<&Element>) -> bool {
        if self.on_wiki_key(event) {
            return true;
        }
        let key = event.key();
        let composing = event.is_composing() || event.key_code() == 229;
        let id = target.map(|t| t.id()).unwrap_or_default();
        let command = event.ctrl_key() || event.meta_key();
        if command && key.eq_ignore_ascii_case("k") && self.page.borrow().screen == Screen::Shell {
            self.open_dialog(Dialog::Switcher {
                query: String::new(),
                highlighted: 0,
            });
            return true;
        }
        if self.ui.borrow().menu.is_some()
            && matches!(key.as_str(), "ArrowDown" | "ArrowUp" | "Home" | "End")
            && let Ok(items) = document().query_selector_all(".popover .menu button")
        {
            let count = items.length();
            let focused = document().active_element();
            let current = (0..count).find(|i| {
                items
                    .item(*i)
                    .and_then(|n| n.dyn_into::<Element>().ok())
                    .is_some_and(|e| Some(e) == focused)
            });
            let next = match (key.as_str(), current) {
                ("Home", _) | ("ArrowDown", None) => 0,
                ("End", _) | ("ArrowUp", None) => count.saturating_sub(1),
                ("ArrowDown", Some(i)) => (i + 1) % count.max(1),
                (_, Some(i)) => (i + count.max(1) - 1) % count.max(1),
                _ => 0,
            };
            if let Some(button) = items
                .item(next)
                .and_then(|n| n.dyn_into::<HtmlElement>().ok())
            {
                let _ = button.focus();
            }
            return true;
        }
        if key == "Escape" {
            if self.ui.borrow().picker.is_some() || self.ui.borrow().menu.is_some() {
                self.close_popover();
                return true;
            }
            if self.ui.borrow().sidebar_open && self.ui.borrow().dialog.is_none() {
                self.ui.borrow_mut().sidebar_open = false;
                self.focus_after.set(Some(".menu-toggle"));
                self.request_frame();
                return true;
            }
            if self.ui.borrow().dialog.is_some() {
                self.close_dialog();
                return true;
            }
            if self.ui.borrow().editing.is_some() {
                self.stop_editing();
                return true;
            }
            if self.core.borrow().open_thread().is_some() && id == "thread-draft" {
                self.dispatch(Input::CloseThread);
                return true;
            }
            return false;
        }
        let suggesting = self.ui.borrow().suggest.as_ref().map(|s| s.field);
        if !composing && suggesting == Some(id.as_str()) && self.suggest_key(&key) {
            return true;
        }
        match id.as_str() {
            "draft" | "thread-draft" if key == "Enter" && !event.shift_key() && !composing => {
                if id == "draft" {
                    self.send_composer();
                } else {
                    self.send_reply();
                }
                true
            }
            "draft" if key == "ArrowUp" && !composing => {
                let empty = textarea("draft").is_some_and(|d| d.value().is_empty());
                empty && self.ui.borrow().editing.is_none() && self.edit_last()
            }
            "switcher-q" => {
                let count = match &self.ui.borrow().dialog {
                    Some(Dialog::Switcher { query, .. }) => {
                        self.core.borrow().quick_switcher_results(query).len()
                    }
                    _ => 0,
                };
                let step: isize = match key.as_str() {
                    "ArrowDown" => 1,
                    "ArrowUp" => -1,
                    "Enter" => {
                        let index = match &self.ui.borrow().dialog {
                            Some(Dialog::Switcher { highlighted, .. }) => *highlighted,
                            _ => 0,
                        };
                        self.choose_switcher(index);
                        return true;
                    }
                    _ => return false,
                };
                if let Some(Dialog::Switcher { highlighted, .. }) = &mut self.ui.borrow_mut().dialog
                    && count > 0
                {
                    *highlighted =
                        (*highlighted as isize + step).rem_euclid(count as isize) as usize;
                }
                self.request_frame();
                true
            }
            _ => false,
        }
    }
}

/// The page's frame, drawn once after sign-in. The composers and fields in it keep what is typed.
const SHELL: &str = r#"<div class="shell" id="shell">
<nav class="sidebar" id="sidebar" aria-label="Conversations"></nav>
<button type="button" class="scrim-side" data-action="toggle-sidebar" aria-label="Close conversations" tabindex="-1"></button>
<main class="main" id="main">
  <header class="header" id="header"></header>
  <div id="banner" class="banner"></div>
  <div class="timeline" id="timeline" tabindex="-1"><div class="rows" id="rows" role="log" aria-live="polite"></div></div>
  <div class="composer-wrap">
    <div id="blocker"></div>
    <div class="composer" id="composer">
      <div class="suggest" id="suggest"></div>
      <div class="editing-bar" id="editing-bar"></div>
      <div class="chips" id="chips"></div>
      <div class="composer-box">
        <textarea id="draft" rows="1" aria-label="Message" enterkeyhint="send"></textarea>
        <div class="composer-tools">
          <button type="button" class="icon" data-action="attach" data-target="conversation" title="Attach files" aria-label="Attach files">{attach}</button>
          <button type="button" class="icon" data-action="composer-emoji" title="Emoji" aria-label="Emoji">{smile}</button>
          <button type="button" class="primary send" data-action="send">Send</button>
        </div>
      </div>
      <div class="hint">Enter to send · Shift+Enter for a new line · **bold** _italic_ `code` · {jump} to jump</div>
    </div>
  </div>
</main>
<main class="wiki" id="wiki" hidden>
  <header class="wiki-head" id="wiki-head"></header>
  <div class="wiki-search" id="wiki-search-row" hidden><input type="search" id="wiki-search" placeholder="Search pages" aria-label="Search pages" autocomplete="off" enterkeyhint="search"></div>
  <div class="wiki-scroll" id="wiki-scroll">
    <div class="wiki-body" id="wiki-body"></div>
    <div class="page" id="page" hidden>
      <article class="page-col">
        <div id="page-banner"></div>
        <textarea id="page-title" class="page-title" rows="1" placeholder="Untitled" aria-label="Title" maxlength="255" spellcheck="true"></textarea>
        <div id="page-editor" class="page-editor"><textarea id="page-body" class="page-body" aria-label="Page" placeholder="Start writing. Markdown works: # headings, - lists, [ ] tasks, **bold**." spellcheck="true"></textarea></div>
        <div id="page-preview" class="doc" hidden></div>
      </article>
      <aside class="page-side" id="page-side" hidden aria-label="Notes and history"></aside>
    </div>
  </div>
  <div id="page-menu" class="page-menu"></div>
</main>
<aside class="thread" id="thread" hidden aria-label="Thread">
  <div class="thread-head" id="thread-head"></div>
  <div class="thread-scroll" id="thread-scroll"><div class="rows" id="thread-rows"></div></div>
  <div class="composer" id="thread-composer">
    <div class="suggest" id="thread-suggest"></div>
    <div class="chips" id="thread-chips"></div>
    <div class="composer-box">
      <textarea id="thread-draft" rows="1" aria-label="Reply" placeholder="Reply…" enterkeyhint="send"></textarea>
      <div class="composer-tools">
        <button type="button" class="icon" data-action="attach" data-target="thread" title="Attach files" aria-label="Attach files">{attach}</button>
        <button type="button" class="icon" data-action="thread-emoji" title="Emoji" aria-label="Emoji">{smile}</button>
        <button type="button" class="primary send" data-action="send-reply">Reply</button>
      </div>
    </div>
    <label class="check"><input type="checkbox" id="also-channel"> Also send to the channel</label>
  </div>
</aside>
</div>
<div id="overlay"></div>
<div id="popover" class="popover"></div>
<input type="file" id="file-input" multiple hidden>
<input type="file" id="logo-input" accept="image/png,image/jpeg,image/webp,image/gif" hidden>
<input type="file" id="brand-file" accept="application/json,.json" hidden>"#;

/// Puts `rows` in `container`, replacing only the rows whose markup changed and moving the rest.
/// `shown` is what the container holds, and becomes `rows`.
fn patch_rows(container: &Element, shown: &mut Vec<(String, String)>, rows: Vec<Row>) {
    if *shown == rows {
        return;
    }
    let mut existing: HashMap<String, Element> = HashMap::new();
    let children = container.children();
    for index in 0..children.length() {
        if let Some(child) = children.item(index)
            && let Some(key) = child.get_attribute("data-key")
        {
            existing.insert(key, child);
        }
    }
    let previous: HashMap<String, String> = shown.drain(..).collect();
    let document = document();
    let mut cursor = container.first_element_child();
    for (key, html) in &rows {
        let element = match existing.remove(key) {
            Some(element) => {
                if previous.get(key) != Some(html) {
                    element.set_inner_html(html);
                }
                element
            }
            None => {
                let Ok(element) = document.create_element("div") else {
                    continue;
                };
                element.set_class_name("r");
                let _ = element.set_attribute("data-key", key);
                element.set_inner_html(html);
                element
            }
        };
        let in_place = cursor
            .as_ref()
            .is_some_and(|c| c.is_same_node(Some(element.as_ref())));
        if in_place {
            cursor = element.next_element_sibling();
        } else {
            let before: Option<&web_sys::Node> = cursor.as_ref().map(|c| c.as_ref());
            let _ = container.insert_before(&element, before);
        }
    }
    for (_, stale) in existing {
        stale.remove();
    }
    *shown = rows;
}

/// The suggestion list for a composer, when it has suggestions open.
fn suggestions(core: &ClientCore, ui: &Ui, field: &str, conversation: ConversationId) -> String {
    match &ui.suggest {
        Some(open) if open.field == field => {
            let items = view::suggest::items(core, conversation, &open.token);
            view::suggest::list(&items, open.highlighted)
        }
        _ => String::new(),
    }
}

/// The key of the first message row (not the history line or a divider).
fn first_message_key(rows: &[(String, String)]) -> Option<String> {
    rows.iter()
        .map(|(key, _)| key)
        .find(|key| key.starts_with('m') || key.starts_with('o'))
        .cloned()
}

fn at_bottom(scroller: &Element) -> bool {
    scroller.scroll_height() - scroller.scroll_top() - scroller.client_height() <= EDGE
}

fn page_visible() -> bool {
    let document = document();
    document.visibility_state() == web_sys::VisibilityState::Visible
}

fn is_narrow() -> bool {
    web_sys::window()
        .and_then(|window| window.inner_width().ok())
        .and_then(|width| width.as_f64())
        .is_some_and(|width| width < 760.0)
}

fn set_hidden(element: &Option<Element>, hidden: bool) {
    if let Some(element) = element
        && let Ok(element) = element.clone().dyn_into::<HtmlElement>()
        && element.hidden() != hidden
    {
        element.set_hidden(hidden);
    }
}

fn set_class(element: &Option<Element>, class: &str, on: bool) {
    if let Some(element) = element {
        let _ = element.class_list().toggle_with_force(class, on);
    }
}

/// Grows a composer with its text, up to a limit set in the style sheet.
fn autosize(area: &HtmlTextAreaElement) {
    let style = area.style();
    let _ = style.set_property("height", "auto");
    let _ = style.set_property("height", &format!("{}px", area.scroll_height()));
}

/// Highlights a row for a moment.
fn flash(row: &Element) {
    let _ = row.class_list().add_1("flash");
    let row = row.clone();
    let clear = Closure::once_into_js(move || {
        let _ = row.class_list().remove_1("flash");
    });
    if let Some(window) = web_sys::window() {
        let _ = window
            .set_timeout_with_callback_and_timeout_and_arguments_0(clear.unchecked_ref(), 1600);
    }
}

/// Places the popover by its anchor, inside the window.
fn place_popover(popover: &Element, anchor: Option<&Element>, width: i32, height: i32) {
    let Ok(popover) = popover.clone().dyn_into::<HtmlElement>() else {
        return;
    };
    let window = web_sys::window();
    let view_w = window
        .as_ref()
        .and_then(|w| w.inner_width().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(1024.0) as i32;
    // What can be seen: a phone's keyboard covers the rest of the window.
    let view_h = window
        .as_ref()
        .and_then(|w| w.visual_viewport())
        .map(|v| v.height())
        .or_else(|| window.as_ref()?.inner_height().ok()?.as_f64())
        .unwrap_or(768.0) as i32;
    let (mut left, mut top) = (view_w / 2 - width / 2, view_h / 2 - height / 2);
    if let Some(anchor) = anchor {
        let rect = anchor.get_bounding_client_rect();
        left = rect.left() as i32;
        top = rect.bottom() as i32 + 4;
        if top + height > view_h - 8 {
            top = rect.top() as i32 - height - 4;
        }
    }
    left = left.clamp(8, (view_w - width - 8).max(8));
    top = top.clamp(8, (view_h - height - 8).max(8));
    let style = popover.style();
    let _ = style.set_property("left", &format!("{left}px"));
    let _ = style.set_property("top", &format!("{top}px"));
}

/// Runs `task` after the current event, outside any borrow.
fn defer(task: impl FnOnce() + 'static) {
    let callback = Closure::once_into_js(task);
    if let Some(window) = web_sys::window() {
        let _ = window
            .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), 0);
    }
}

fn confirm(text: &str) -> bool {
    web_sys::window()
        .and_then(|window| window.confirm_with_message(text).ok())
        .unwrap_or(false)
}

/// What an emoji is as composer text: the glyph, or a custom emoji's `:name:`.
fn emoji_text(core: &ClientCore, emoji: ReactionEmoji) -> String {
    match emoji {
        ReactionEmoji::Unicode(emoji) => emoji.as_str().to_owned(),
        ReactionEmoji::Custom(id) => core
            .custom_emoji_by_id(id)
            .map(|custom| format!(":{}: ", custom.name))
            .unwrap_or_default(),
    }
}

fn report_window_active() {
    let document = document();
    let active = document.visibility_state() == web_sys::VisibilityState::Visible
        && document.has_focus().unwrap_or(true);
    dispatch(Input::WindowActive(active));
    if let Some(app) = app() {
        app.page.borrow_mut().reported_bottom = None;
        app.page.borrow_mut().reported_thread_bottom = None;
        app.request_frame();
    }
}

/// The eye button an event happened on, if any.
fn reveal_button(event: &Event) -> Option<Element> {
    event
        .target()
        .and_then(|t| t.dyn_into::<Element>().ok())
        .and_then(|t| t.closest("[data-reveal]").ok().flatten())
}

/// Shows or hides the password beside an eye button.
fn reveal(button: &Element, show: bool) {
    let _ = button.set_attribute("aria-pressed", if show { "true" } else { "false" });
    let field = button
        .parent_element()
        .and_then(|pw| pw.query_selector("input").ok().flatten())
        .and_then(|input| input.dyn_into::<HtmlInputElement>().ok());
    if let Some(field) = field {
        field.set_type(if show { "text" } else { "password" });
    }
}

/// Hides every password that is showing.
fn hide_passwords() {
    if let Ok(buttons) = document().query_selector_all("[data-reveal][aria-pressed=true]") {
        for index in 0..buttons.length() {
            if let Some(button) = buttons
                .item(index)
                .and_then(|node| node.dyn_into::<Element>().ok())
            {
                reveal(&button, false);
            }
        }
    }
}

/// Listens to the page: one listener per kind of event, for every element.
fn listen() {
    let document = document();
    // `Fn`, not `FnMut`: a handler can run inside itself (the attach button clicks the file
    // input, whose click reaches the same listener), which a `FnMut` closure refuses.
    let on = |target: &web_sys::EventTarget, kind: &str, handler: Box<dyn Fn(Event)>| {
        let closure = Closure::<dyn Fn(Event)>::wrap(handler);
        let _ = target.add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref());
        closure.forget();
    };
    on(
        document.as_ref(),
        "click",
        Box::new(|event: Event| {
            let Some(app) = app() else { return };
            let target = event.target().and_then(|t| t.dyn_into::<Element>().ok());
            let action = target
                .as_ref()
                .and_then(|t| t.closest("[data-action]").ok().flatten());
            // A click outside the popover closes it.
            let in_popover = target
                .as_ref()
                .and_then(|t| t.closest("#popover").ok().flatten())
                .is_some();
            if shell_picture_click(target.as_ref(), &event) {
                return;
            }
            if let Some(element) = action {
                let name = element.get_attribute("data-action").unwrap_or_default();
                let keeps_popover = in_popover
                    || matches!(
                        name.as_str(),
                        "workspace-menu"
                            | "conversation-menu"
                            | "account-menu"
                            | "react"
                            | "composer-emoji"
                            | "thread-emoji"
                    );
                if !keeps_popover {
                    app.close_popover();
                }
                app.on_action(&name, &element, &event);
            } else if !in_popover {
                app.close_popover();
            }
            pick_message(target.as_ref());
        }),
    );
    on(
        document.as_ref(),
        "input",
        Box::new(|event: Event| {
            let Some(app) = app() else { return };
            if let Some(target) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) {
                app.on_input(&target);
            }
        }),
    );
    on(
        document.as_ref(),
        "submit",
        Box::new(|event: Event| {
            event.prevent_default();
            let Some(app) = app() else { return };
            if let Some(form) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) {
                app.on_submit(&form);
            }
        }),
    );
    on(
        document.as_ref(),
        "keydown",
        Box::new(|event: Event| {
            let Some(app) = app() else { return };
            let Ok(key) = event.clone().dyn_into::<KeyboardEvent>() else {
                return;
            };
            let target = event.target().and_then(|t| t.dyn_into::<Element>().ok());
            if app.on_key(&key, target.as_ref()) {
                event.prevent_default();
            }
        }),
    );
    on(
        document.as_ref(),
        "change",
        Box::new(|event: Event| {
            let Some(app) = app() else { return };
            if let Some(target) = event.target().and_then(|t| t.dyn_into::<Element>().ok())
                && app.on_wiki_change(&target)
            {
                return;
            }
            if let Some(target) = event.target().and_then(|t| t.dyn_into::<Element>().ok())
                && target.closest("#branding-form").ok().flatten().is_some()
                && target
                    .dyn_ref::<HtmlInputElement>()
                    .is_none_or(|f| f.type_() == "checkbox")
            {
                // A select or the checkbox.
                app.preview_branding();
                return;
            }
            if let Some(chooser) = event
                .target()
                .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
                .filter(|t| t.id() == "brand-file")
            {
                if let Some(file) = chooser.files().and_then(|files| files.get(0)) {
                    app.load_branding_file(file);
                }
                return;
            }
            if let Some(logo) = event
                .target()
                .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
                .filter(|t| t.id() == "logo-input")
            {
                if let (Some(kind), Some(files)) = (app.attach_logo.take(), logo.files())
                    && let Some(file) = files.get(0)
                {
                    app.set_logo(kind, file);
                }
                return;
            }
            let Some(chooser) = event
                .target()
                .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
                .filter(|t| t.id() == "file-input")
            else {
                return;
            };
            if let (Some(target), Some(files)) = (app.attach_target.take(), chooser.files()) {
                app.attach(target, files);
            }
        }),
    );
    on(
        document.as_ref(),
        "paste",
        Box::new(|event: Event| {
            let Some(app) = app() else { return };
            let Ok(clip) = event.clone().dyn_into::<web_sys::ClipboardEvent>() else {
                return;
            };
            let target = event
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .map(|t| t.id())
                .unwrap_or_default();
            let composer = match target.as_str() {
                "draft" => app
                    .core
                    .borrow()
                    .selected_conversation()
                    .map(ComposerTarget::Conversation),
                "thread-draft" => app
                    .core
                    .borrow()
                    .open_thread()
                    .map(|open| ComposerTarget::Thread(open.root)),
                _ => None,
            };
            if let (Some(composer), Some(files)) = (
                composer,
                clip.clipboard_data().and_then(|data| data.files()),
            ) && files.length() > 0
            {
                event.prevent_default();
                app.attach(composer, files);
            }
        }),
    );
    for kind in ["dragover", "drop"] {
        on(
            document.as_ref(),
            kind,
            Box::new(move |event: Event| {
                let Some(app) = app() else { return };
                let Ok(drag) = event.clone().dyn_into::<web_sys::DragEvent>() else {
                    return;
                };
                let in_thread = event
                    .target()
                    .and_then(|t| t.dyn_into::<Element>().ok())
                    .and_then(|t| t.closest("#thread").ok().flatten())
                    .is_some();
                let composer = if in_thread {
                    app.core
                        .borrow()
                        .open_thread()
                        .map(|open| ComposerTarget::Thread(open.root))
                } else {
                    app.core
                        .borrow()
                        .selected_conversation()
                        .map(ComposerTarget::Conversation)
                };
                let Some(composer) = composer else { return };
                event.prevent_default();
                if event.type_() == "drop"
                    && let Some(files) = drag.data_transfer().and_then(|data| data.files())
                {
                    app.attach(composer, files);
                }
            }),
        );
    }
    if let Some(window) = web_sys::window() {
        for kind in ["focus", "blur"] {
            on(
                window.as_ref(),
                kind,
                Box::new(|_: Event| report_window_active()),
            );
        }
        // Width only: on Android a keyboard opening changes the height, and it opens when a field
        // in the popover (the emoji picker's search) is tapped.
        let width = Cell::new(window.inner_width().ok().and_then(|w| w.as_f64()));
        on(
            window.as_ref(),
            "resize",
            Box::new(move |_: Event| {
                let now = web_sys::window().and_then(|w| w.inner_width().ok()?.as_f64());
                if width.replace(now) != now
                    && let Some(app) = app()
                {
                    app.close_popover();
                }
            }),
        );
    }
    on(
        document.as_ref(),
        "visibilitychange",
        Box::new(|_: Event| report_window_active()),
    );
    // Hold the eye button to see a password; any release, cancel, blur, or submit hides it again.
    on(
        document.as_ref(),
        "pointerdown",
        Box::new(|event: Event| {
            if let Some(button) = reveal_button(&event) {
                // Keeps focus in the field and stops a long press from selecting or opening a menu.
                event.prevent_default();
                reveal(&button, true);
            }
        }),
    );
    for kind in ["pointerup", "pointercancel", "submit"] {
        on(
            document.as_ref(),
            kind,
            Box::new(|_: Event| hide_passwords()),
        );
    }
    if let Some(window) = web_sys::window() {
        on(
            window.as_ref(),
            "blur",
            Box::new(|_: Event| hide_passwords()),
        );
    }
    on(
        document.as_ref(),
        "contextmenu",
        Box::new(|event: Event| {
            if reveal_button(&event).is_some() {
                event.prevent_default();
            }
        }),
    );
    on(
        document.as_ref(),
        "keydown",
        Box::new(|event: Event| {
            let Some(button) = reveal_button(&event) else {
                return;
            };
            if let Ok(key) = event.clone().dyn_into::<KeyboardEvent>()
                && matches!(key.key().as_str(), " " | "Enter")
            {
                event.prevent_default();
                reveal(&button, true);
            }
        }),
    );
    on(
        document.as_ref(),
        "keyup",
        Box::new(|event: Event| {
            if reveal_button(&event).is_some() {
                hide_passwords();
            }
        }),
    );
    if let Some(window) = web_sys::window() {
        // A page with edits not yet saved asks before the tab closes or reloads; the edits are kept
        // in the browser either way (D55).
        on(
            window.as_ref(),
            "beforeunload",
            Box::new(|event: Event| {
                if let Some(app) = app()
                    && app.page_unsaved()
                {
                    event.prevent_default();
                    // Older browsers ask only when `returnValue` is set.
                    let _ = js_sys::Reflect::set(
                        &event,
                        &JsValue::from_str("returnValue"),
                        &JsValue::from_str("unsaved"),
                    );
                }
            }),
        );
    }
    if let Some(viewport) = web_sys::window().and_then(|w| w.visual_viewport()) {
        for kind in ["resize", "scroll"] {
            on(viewport.as_ref(), kind, Box::new(|_: Event| fit_viewport()));
        }
        fit_viewport();
    }
}

/// In a shell a picture opens over the page: following its link would replace the page with the
/// picture, with nothing to go back with on iOS. A tap on the picture puts it away.
fn shell_picture_click(target: Option<&Element>, event: &Event) -> bool {
    if !view::html::in_shell() {
        return false;
    }
    let Some(target) = target else { return false };
    if target.closest(".lightbox-save").ok().flatten().is_some() {
        return false;
    }
    if close_picture() {
        event.prevent_default();
        return true;
    }
    let Some(href) = target
        .closest("a.image")
        .ok()
        .flatten()
        .and_then(|link| link.get_attribute("href"))
    else {
        return false;
    };
    event.prevent_default();
    let document = document();
    let (Ok(cover), Ok(picture), Ok(save), Some(body)) = (
        document.create_element("div"),
        document.create_element("img"),
        document.create_element("a"),
        document.body(),
    ) else {
        return true;
    };
    cover.set_id("lightbox");
    cover.set_class_name("lightbox");
    let _ = picture.set_attribute("src", &href);
    let _ = picture.set_attribute("alt", "");
    save.set_class_name("lightbox-save primary");
    let _ = save.set_attribute("href", &href);
    let _ = save.set_attribute("download", "");
    save.set_text_content(Some("Save"));
    let _ = cover.append_child(&picture);
    let _ = cover.append_child(&save);
    let _ = body.append_child(&cover);
    true
}

/// Puts away the open picture; whether there was one.
fn close_picture() -> bool {
    match by_id("lightbox") {
        Some(cover) => {
            cover.remove();
            true
        }
        None => false,
    }
}

/// What the Android shell's back button calls: closes the topmost thing open, and answers whether
/// there was one (if not, the shell leaves the app).
fn go_back() -> bool {
    let Some(app) = app() else { return false };
    if close_picture() {
        return true;
    }
    if app.ui.borrow().picker.is_some() || app.ui.borrow().menu.is_some() {
        app.close_popover();
        return true;
    }
    if app.ui.borrow().dialog.is_some() {
        app.close_dialog();
        return true;
    }
    if app.ui.borrow().editing.is_some() {
        app.stop_editing();
        return true;
    }
    if app.ui.borrow().sidebar_open {
        app.ui.borrow_mut().sidebar_open = false;
        app.request_frame();
        return true;
    }
    if app.core.borrow().open_thread().is_some() {
        // The thread added an entry: leaving it by Back keeps history and page in step.
        if app.thread_pushed.get()
            && let Some(history) = web_sys::window().and_then(|window| window.history().ok())
        {
            let _ = history.back();
            return true;
        }
        app.dispatch(Input::CloseThread);
        return true;
    }
    false
}

/// Keeps the page the size of what can be seen. A phone's keyboard covers the page without
/// resizing it, so the composer would be under the keyboard; `--viewport-height` follows the part
/// still showing. A list that was at its newest message stays there as it shrinks.
fn fit_viewport() {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(viewport) = window.visual_viewport() else {
        return;
    };
    // Zooming in with two fingers also shrinks this viewport; the page must not follow that.
    if viewport.scale() > 1.01 {
        return;
    }
    // iOS scrolls the whole page to show a focused field, which would push the header off the top.
    window.scroll_to_with_x_and_y(0.0, 0.0);
    let Some(root) = document()
        .document_element()
        .and_then(|e| e.dyn_into::<HtmlElement>().ok())
    else {
        return;
    };
    let height = format!("{}px", viewport.height());
    let style = root.style();
    if style
        .get_property_value("--viewport-height")
        .ok()
        .as_deref()
        == Some(height.as_str())
    {
        return;
    }
    let following: Vec<Element> = ["timeline", "thread-scroll"]
        .into_iter()
        .filter_map(by_id)
        .filter(at_bottom)
        .collect();
    let _ = style.set_property("--viewport-height", &height);
    for scroller in following {
        scroller.set_scroll_top(scroller.scroll_height());
    }
    // An open popover moves up out of the keyboard's way.
    if let Some(popover) = by_id("popover").and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        let rect = popover.get_bounding_client_rect();
        if rect.height() > 0.0 && rect.bottom() > viewport.height() - 8.0 {
            let top = (viewport.height() - rect.height() - 8.0).max(8.0);
            let _ = popover.style().set_property("top", &format!("{top}px"));
        }
    }
}

/// A touchscreen cannot hover, which is how a message's actions appear: a tap on a message shows
/// them, and a tap on it again or anywhere else puts them away. Tapping something inside a message
/// (a link, a reaction, one of the actions) does not count as tapping the message.
fn pick_message(target: Option<&Element>) {
    let touch = web_sys::window()
        .and_then(|w| w.match_media("(hover: none)").ok().flatten())
        .is_some_and(|query| query.matches());
    if !touch {
        return;
    }
    let Some(target) = target else { return };
    let picked = document().query_selector(".msg.picked").ok().flatten();
    let inside = |selector: &str| target.closest(selector).ok().flatten();
    if inside("a, button, img, input, textarea").is_some() {
        if inside(".msg.picked").is_none()
            && let Some(picked) = picked
        {
            let _ = picked.class_list().remove_1("picked");
        }
        return;
    }
    // Finishing a text selection is not a tap.
    let selecting = web_sys::window()
        .and_then(|w| w.get_selection().ok().flatten())
        .is_some_and(|selection| !selection.is_collapsed());
    if selecting {
        return;
    }
    let tapped = inside(".msg");
    if let Some(picked) = &picked {
        let _ = picked.class_list().remove_1("picked");
    }
    if let Some(tapped) = tapped
        && picked.as_ref() != Some(&tapped)
    {
        let _ = tapped.class_list().add_1("picked");
        // The newest message's actions open below the bottom of the list.
        if let Ok(Some(actions)) = tapped.query_selector(".msg-actions") {
            let options = web_sys::ScrollIntoViewOptions::new();
            options.set_block(web_sys::ScrollLogicalPosition::Nearest);
            actions.scroll_into_view_with_scroll_into_view_options(&options);
        }
    }
}

/// Scrolling does not bubble: the lists are listened to themselves, once each is on the page.
fn listen_scrolling() {
    for id in ["timeline", "thread-scroll"] {
        if let Some(element) = by_id(id) {
            let closure = Closure::<dyn Fn(Event)>::new(|_: Event| {
                if let Some(app) = app() {
                    app.scrolled();
                }
            });
            let options = web_sys::AddEventListenerOptions::new();
            options.set_passive(true);
            let _ = element.add_event_listener_with_callback_and_add_event_listener_options(
                "scroll",
                closure.as_ref().unchecked_ref(),
                &options,
            );
            closure.forget();
        }
    }
}
