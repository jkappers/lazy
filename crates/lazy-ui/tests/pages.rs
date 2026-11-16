//! Pages (D55) on GPUI's test platform: the sidebar entry, the list, opening a page, typing into
//! it, saving, a conflict and its reload, and the reader someone sees when they cannot write.
//! The real views and the real core run; a recording effect sink stands in for the runtime.
//!
//! Keyboard claims use real key events and mouse claims real mouse events. The test platform
//! gives every character the same width, so nothing here says how a page looks, and nothing
//! exercises a real input method or screen reader.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, WindowAppearance,
};
use lazy_client_core::{
    Effect, Input, NoteRequest, PageLoad, RequestError, SaveState, StartupState,
};
use lazy_domain::notification::NotificationSettings;
use lazy_domain::{
    ChannelName, ChannelVisibility, ConversationId, ConversationKind, DisplayName, EventSeq,
    PageId, PageVersionId, Timestamp, UserId, Username, WorkspaceId, WorkspaceRole,
};
use lazy_domain::{PageNoteId, PageNoteReplyId};
use lazy_protocol::{
    ApiError, BootstrapResponse, Conversation, ConversationUserState, ErrorCode, HistoryPage,
    PROTOCOL_VERSION, Page, PageList, PageSummary, PageVersion, PageVersionList, PageVersionReason,
    PageVersionSummary, User, Workspace, WorkspaceBootstrap,
};
use lazy_protocol::{InboxNote, PageNote, PageNoteInbox, PageNoteList, PageNoteReply};
use lazy_ui::app_model::{AppModel, EffectSink};
use lazy_ui::root_view::RootView;

#[derive(Default)]
struct Recorder(RefCell<Vec<Effect>>);

impl EffectSink for Recorder {
    fn execute(&self, effects: Vec<Effect>) {
        self.0.borrow_mut().extend(effects);
    }
}

struct World {
    model: Entity<AppModel>,
    effects: Rc<Recorder>,
    root: Entity<RootView>,
    me: User,
    bob: User,
    workspace: WorkspaceId,
    general: ConversationId,
    /// A second channel the person is in, to move pages to.
    design: ConversationId,
    /// The spaces pages live in (D56): a shared one and another to move pages to.
    general_space: lazy_domain::SpaceId,
    design_space: lazy_domain::SpaceId,
    /// Whether #general is archived, which leaves the person able to read but not write.
    archived: bool,
    role: WorkspaceRole,
}

fn person(name: &str, display: &str) -> User {
    User {
        is_bot: false,
        deactivated: false,
        avatar_version: 0,
        status: None,
        id: UserId::generate(),
        username: Username::parse(name).unwrap(),
        display_name: DisplayName::parse(display).unwrap(),
    }
}

fn start(cx: &mut TestAppContext, archived: bool) -> (World, &mut VisualTestContext) {
    cx.update(|cx| lazy_ui::init(cx, WindowAppearance::Light));
    let effects = Rc::new(Recorder::default());
    let model = cx.new(|_| AppModel::new(effects.clone()));
    let (root, cx) = cx.add_window_view({
        let model = model.clone();
        move |window, cx| RootView::new(model, window, cx)
    });
    let world = World {
        model,
        effects,
        root,
        me: person("myself", "Me Myself"),
        bob: person("bob", "Bob Okafor"),
        workspace: WorkspaceId::generate(),
        general: ConversationId::generate(),
        design: ConversationId::generate(),
        general_space: lazy_domain::SpaceId::generate(),
        design_space: lazy_domain::SpaceId::generate(),
        archived,
        role: WorkspaceRole::Member,
    };
    (world, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_offset_date_time(
        time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(seconds),
    )
}

impl World {
    fn bootstrap(&self) -> BootstrapResponse {
        BootstrapResponse {
            protocol_version: PROTOCOL_VERSION,
            user: self.me.clone(),
            workspaces: vec![WorkspaceBootstrap {
                saved: Vec::new(),
                notification_settings: NotificationSettings::default(),
                conversation_notification_prefs: Vec::new(),
                custom_emoji: Vec::new(),
                threads: Vec::new(),
                groups: Vec::new(),
                workspace: Workspace {
                    id: self.workspace,
                    name: "Lazy".into(),
                    settings: Default::default(),
                    branding: Default::default(),
                },
                role: self.role,
                conversations: vec![
                    Conversation {
                        id: self.general,
                        workspace_id: self.workspace,
                        kind: ConversationKind::Channel,
                        name: Some(ChannelName::parse("general").unwrap()),
                        topic: None,
                        description: None,
                        visibility: ChannelVisibility::Public,
                        archived: self.archived,
                        is_default: true,
                        created_by: None,
                        participants: vec![],
                        member_count: 1,
                        drop_in: None,
                    },
                    Conversation {
                        id: self.design,
                        workspace_id: self.workspace,
                        kind: ConversationKind::Channel,
                        name: Some(ChannelName::parse("design").unwrap()),
                        topic: None,
                        description: None,
                        visibility: ChannelVisibility::Public,
                        archived: false,
                        is_default: false,
                        created_by: None,
                        participants: vec![],
                        member_count: 1,
                        drop_in: None,
                    },
                ],
                user_state: vec![
                    ConversationUserState {
                        conversation_id: self.general,
                        favorite: false,
                        last_read: EventSeq::ZERO,
                        unread_count: 0,
                        mention_count: 0,
                    },
                    ConversationUserState {
                        conversation_id: self.design,
                        favorite: false,
                        last_read: EventSeq::ZERO,
                        unread_count: 0,
                        mention_count: 0,
                    },
                ],
                members: vec![self.me.clone(), self.bob.clone()],
                head: EventSeq::ZERO,
            }],
        }
    }

    fn dispatch(&self, cx: &mut VisualTestContext, input: Input) {
        self.model.update(cx, |model, cx| model.dispatch(input, cx));
        cx.run_until_parked();
    }

    /// The effects since the last call, without those that only keep things on disk (what the
    /// screens do is what the tests are about).
    fn take_effects(&self) -> Vec<Effect> {
        std::mem::take(&mut *self.effects.0.borrow_mut())
            .into_iter()
            .filter(|effect| !matches!(effect, Effect::PersistPageDrafts(_)))
            .collect()
    }

    fn reach(&self, cx: &mut VisualTestContext) {
        cx.simulate_resize(gpui::size(gpui::px(1500.), gpui::px(1200.)));
        self.dispatch(
            cx,
            Input::Started(StartupState {
                session_restored: true,
                ..Default::default()
            }),
        );
        self.dispatch(cx, Input::BootstrapLoaded(Box::new(self.bootstrap())));
        self.dispatch(cx, Input::Clock(Timestamp::now()));
        let generation = self
            .take_effects()
            .into_iter()
            .find_map(|effect| match effect {
                Effect::FetchHistory { generation, .. } => Some(generation),
                _ => None,
            })
            .expect("loading #general fetches its history");
        self.dispatch(
            cx,
            Input::HistoryLoaded {
                conversation: self.general,
                generation,
                result: Ok(HistoryPage {
                    messages: vec![],
                    has_more: false,
                }),
            },
        );
        draw(cx);
    }

    fn page(&self, title: &str, body: &str, revision: u32) -> Page {
        Page {
            id: PageId::generate(),
            space_id: self.general_space,
            space_name: "General".into(),
            creator_id: self.me.id,
            title: title.into(),
            body: body.into(),
            revision,
            created_at: at(1_000),
            updated_at: at(2_000 + i64::from(revision)),
            updated_by: self.me.id,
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
            excerpt: page.body.clone(),
            revision: page.revision,
            created_at: page.created_at,
            updated_at: page.updated_at,
            updated_by: page.updated_by,
            trashed_at: None,
            can_edit: true,
            can_purge: true,
        }
    }

    fn on_screen(&self, cx: &mut VisualTestContext, selector: &'static str) -> bool {
        draw(cx);
        cx.debug_bounds(selector).is_some()
    }

    /// Opens the "…" menu of the open page (Move, Move to trash) if it is not already open.
    fn more(&self, cx: &mut VisualTestContext) {
        if !self.on_screen(cx, "pages-move") {
            self.click(cx, "pages-more");
        }
    }

    /// Picks a tab of the list. Activity is there only for those who may see it, which moves
    /// Trash up one.
    /// Shows the page as it reads, in place of the source.
    fn preview(&self, cx: &mut VisualTestContext) {
        if !self.on_screen(cx, "pages-preview") {
            self.click(cx, "pages-preview-toggle");
        }
    }

    fn tab(&self, cx: &mut VisualTestContext, name: &str) {
        let with_activity = self.on_screen(cx, "pages-tabs-3");
        let selector = match (name, with_activity) {
            ("files", _) => "pages-tabs-1",
            ("audit", _) => "pages-tabs-2",
            ("trash", true) => "pages-tabs-3",
            ("trash", false) => "pages-tabs-2",
            _ => "pages-tabs-0",
        };
        self.click(cx, selector);
    }

    fn click(&self, cx: &mut VisualTestContext, selector: &'static str) {
        draw(cx);
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("nothing is labelled {selector:?} on screen"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn texts(&self, cx: &mut VisualTestContext) -> (String, String) {
        let shell = self
            .root
            .read_with(cx, |root, _| root.shell().expect("the shell").clone());
        let view = shell.read_with(cx, |shell, _| shell.pages_view().clone());
        view.read_with(cx, |view, cx| view.input_texts(cx))
    }

    /// The two spaces, as the server lists them: both writable.
    fn spaces_loaded(&self, cx: &mut VisualTestContext) {
        let space = |id, name: &str| lazy_protocol::Space {
            id,
            workspace_id: self.workspace,
            name: name.into(),
            visibility: lazy_domain::SpaceVisibility::Open,
            owner_id: None,
            role: None,
            can_edit: true,
            can_manage: false,
            member_count: 0,
            page_count: 1,
            has_trashed_pages: false,
            created_at: at(1),
            updated_at: at(1),
        };
        self.dispatch(
            cx,
            Input::SpacesLoaded {
                workspace: self.workspace,
                result: Ok(lazy_protocol::SpaceList {
                    spaces: vec![
                        space(self.general_space, "General"),
                        space(self.design_space, "Design"),
                    ],
                }),
            },
        );
    }

    fn open_page(&self, cx: &mut VisualTestContext) -> Page {
        let page = self.page("Plan", "# Plan\n\nShip it.", 1);
        self.click(cx, "sidebar-pages");
        self.spaces_loaded(cx);
        self.dispatch(
            cx,
            Input::PagesLoaded {
                space: None,
                result: Ok(PageList {
                    pages: vec![Self::summary(&page)],
                }),
            },
        );
        self.click(cx, "pages-row-0");
        assert!(
            self.take_effects()
                .contains(&Effect::LoadPage { page: page.id }),
            "a click on a row opens the page"
        );
        self.dispatch(
            cx,
            Input::PageLoaded {
                page: page.id,
                result: Ok(page.clone()),
            },
        );
        draw(cx);
        page
    }

    fn open_state<R>(
        &self,
        cx: &VisualTestContext,
        read: impl FnOnce(&lazy_client_core::OpenPage) -> R,
    ) -> R {
        self.model.read_with(cx, |model, _| {
            read(model.core().open_page().expect("a page is open"))
        })
    }
}

#[gpui::test]
fn the_sidebar_entry_opens_the_list_and_escape_closes_it(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    assert!(!world.on_screen(cx, "pages-view"));

    world.click(cx, "sidebar-pages");
    assert!(world.on_screen(cx, "pages-view"));
    assert!(
        world.take_effects().contains(&Effect::LoadPages {
            workspace: world.workspace,
            space: None
        }),
        "opening asks for the channel's pages"
    );
    assert!(world.on_screen(cx, "pages-loading"));

    let (a, b) = (
        world.page("Launch", "one", 3),
        world.page("Handbook", "two", 1),
    );
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![World::summary(&a), World::summary(&b)],
            }),
        },
    );
    assert!(world.on_screen(cx, "pages-row-0") && world.on_screen(cx, "pages-row-1"));
    assert!(!world.on_screen(cx, "pages-row-2"));

    cx.simulate_keystrokes("escape");
    assert!(!world.on_screen(cx, "pages-view"));
    assert!(world.model.read_with(cx, |model, _| !model.pages_open()));
}

#[gpui::test]
fn an_empty_channel_says_so_and_a_failure_offers_another_try(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    world.click(cx, "sidebar-pages");
    world.take_effects();
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Err(RequestError::Unknown("timed out".into())),
        },
    );
    assert!(world.on_screen(cx, "pages-failed"));
    world.click(cx, "pages-retry");
    assert!(world.take_effects().contains(&Effect::LoadPages {
        workspace: world.workspace,
        space: None
    }));

    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList { pages: vec![] }),
        },
    );
    assert!(world.on_screen(cx, "pages-empty"));
    assert!(!world.on_screen(cx, "pages-failed"));
}

#[gpui::test]
fn new_page_asks_the_core_to_create_one_here(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    world.click(cx, "sidebar-pages");
    world.take_effects();
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList { pages: vec![] }),
        },
    );
    world.click(cx, "pages-new");
    let creates: Vec<_> = world
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::CreatePage { workspace, request } => Some((workspace, request)),
            _ => None,
        })
        .collect();
    assert_eq!(creates.len(), 1);
    assert_eq!(creates[0].0, world.workspace);
}

#[gpui::test]
fn an_opened_page_fills_the_inputs_and_shows_a_preview(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let _page = world.open_page(cx);
    assert_eq!(
        world.texts(cx),
        ("Plan".to_owned(), "# Plan\n\nShip it.".to_owned())
    );
    assert!(world.on_screen(cx, "pages-title-input"));
    assert!(world.on_screen(cx, "pages-body-input"));
    // The source is what shows; the page as it reads is one click away, and back.
    assert!(!world.on_screen(cx, "pages-preview"));
    world.click(cx, "pages-preview-toggle");
    assert!(
        world.on_screen(cx, "pages-preview"),
        "the page, as it reads"
    );
    assert!(!world.on_screen(cx, "pages-body-input"));
    world.click(cx, "pages-preview-toggle");
    assert!(world.on_screen(cx, "pages-body-input"));
    assert!(!world.on_screen(cx, "pages-reader"));
    assert!(world.open_state(cx, |open| open.load == PageLoad::Ready
        && !open.has_unsaved()));
    // Nothing is said about a page that is saved, and there is no Save button.
    assert!(!world.on_screen(cx, "pages-save"));
}

#[gpui::test]
fn typing_marks_the_page_unsaved_and_the_save_key_sends_the_text(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);

    world.click(cx, "pages-body-input");
    cx.simulate_input(" More.");
    let body = world.open_state(cx, |open| open.body.clone());
    assert!(body.contains(" More."), "body after typing: {body:?}");
    assert!(world.open_state(cx, |open| open.has_unsaved()));
    assert!(
        world
            .take_effects()
            .iter()
            .all(|e| !matches!(e, Effect::SavePage { .. })),
        "typing alone does not save"
    );

    cx.simulate_keystrokes("ctrl-s");
    let saves: Vec<_> = world
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::SavePage { page, request } => Some((page, request)),
            _ => None,
        })
        .collect();
    assert_eq!(saves.len(), 1, "the save key sends one save");
    assert_eq!(saves[0].0, page.id);
    assert_eq!(saves[0].1.base_revision, 1);
    assert!(saves[0].1.body.as_deref().unwrap().contains(" More."));
    assert_eq!(
        world.open_state(cx, |open| open.save.clone()),
        SaveState::Saving
    );

    let saved = Page {
        body: saves[0].1.body.clone().unwrap(),
        revision: 2,
        ..page
    };
    world.dispatch(
        cx,
        Input::PageSaved {
            page: saved.id,
            operation: saves[0].1.operation_id,
            result: Ok(saved),
        },
    );
    assert!(world.open_state(cx, |open| open.save == SaveState::Idle
        && !open.has_unsaved()));
}

#[gpui::test]
fn a_conflict_offers_reload_which_refills_the_inputs(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    world.click(cx, "pages-body-input");
    cx.simulate_input("mine");
    cx.simulate_keystrokes("ctrl-s");
    let operation = world
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            Effect::SavePage { request, .. } => Some(request.operation_id),
            _ => None,
        })
        .expect("a save was sent");
    world.dispatch(
        cx,
        Input::PageSaved {
            page: page.id,
            operation,
            result: Err(RequestError::Rejected(ApiError {
                code: ErrorCode::StaleRevision,
                message: "changed".into(),
            })),
        },
    );
    assert!(world.on_screen(cx, "pages-reload"));
    assert!(
        world.texts(cx).1.contains("mine"),
        "the person's words stay"
    );

    world.click(cx, "pages-reload");
    assert!(
        world
            .take_effects()
            .contains(&Effect::LoadPage { page: page.id })
    );
    let theirs = Page {
        body: "theirs".into(),
        revision: 5,
        ..page
    };
    world.dispatch(
        cx,
        Input::PageLoaded {
            page: theirs.id,
            result: Ok(theirs),
        },
    );
    draw(cx);
    assert_eq!(world.texts(cx).1, "theirs");
    assert!(!world.on_screen(cx, "pages-reload"));
}

#[gpui::test]
fn someone_who_cannot_write_reads_the_page_without_its_source(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, true);
    world.reach(cx);
    let _page = world.open_page(cx);
    assert!(world.on_screen(cx, "pages-reader"));
    assert!(!world.on_screen(cx, "pages-body-input"));
    assert!(!world.on_screen(cx, "pages-title-input"));
    assert!(!world.on_screen(cx, "pages-save"));
    assert!(!world.on_screen(cx, "pages-trash"));
}

#[gpui::test]
fn back_closes_the_page_and_trash_asks_the_core(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    world.more(cx);
    world.click(cx, "pages-trash");
    assert!(
        world
            .take_effects()
            .contains(&Effect::TrashPage { page: page.id })
    );

    world.click(cx, "pages-back");
    assert!(
        world
            .model
            .read_with(cx, |model, _| model.core().open_page().is_none())
    );
    assert!(world.on_screen(cx, "pages-list"));
}

#[gpui::test]
fn the_page_saves_itself_shortly_after_the_last_edit(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    let saves = |world: &World| {
        world
            .effects
            .0
            .borrow()
            .iter()
            .filter(|e| matches!(e, Effect::SavePage { .. }))
            .count()
    };
    world.take_effects();

    world.click(cx, "pages-body-input");
    cx.simulate_input("a");
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(saves(&world), 0, "not yet");

    // Another edit starts the wait over.
    cx.simulate_input("b");
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(saves(&world), 0, "500 ms since the last edit");
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert_eq!(saves(&world), 1, "800 ms since the last edit");
    let operation = world
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            Effect::SavePage { request, .. } => Some((request.operation_id, request.body)),
            _ => None,
        })
        .unwrap();
    assert!(operation.1.as_deref().unwrap().contains("ab"));

    // Typing while the save is on its way is saved when the answer comes.
    cx.simulate_input("c");
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(saves(&world), 0, "one save at a time");
    let saved = Page {
        body: operation.1.clone().unwrap(),
        revision: 2,
        ..page
    };
    world.dispatch(
        cx,
        Input::PageSaved {
            page: saved.id,
            operation: operation.0,
            result: Ok(saved),
        },
    );
    cx.executor().advance_clock(Duration::from_millis(900));
    cx.run_until_parked();
    assert_eq!(saves(&world), 1, "the typing during the save is saved next");
}

#[gpui::test]
fn a_failed_autosave_waits_for_the_next_edit(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    world.take_effects();
    world.click(cx, "pages-body-input");
    cx.simulate_input("x");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let operation = world
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            Effect::SavePage { request, .. } => Some(request.operation_id),
            _ => None,
        })
        .expect("autosaved");
    world.dispatch(
        cx,
        Input::PageSaved {
            page: page.id,
            operation,
            result: Err(RequestError::Rejected(ApiError {
                code: ErrorCode::Forbidden,
                message: "no".into(),
            })),
        },
    );
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert!(
        world
            .take_effects()
            .iter()
            .all(|e| !matches!(e, Effect::SavePage { .. })),
        "a refusal is not asked again on a timer"
    );
    assert!(matches!(
        world.open_state(cx, |open| open.save.clone()),
        SaveState::Failed(_)
    ));

    cx.simulate_input("y");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(
        world
            .take_effects()
            .iter()
            .any(|e| matches!(e, Effect::SavePage { .. })),
        "the next edit tries again"
    );
}

#[gpui::test]
fn the_formatting_keys_wrap_the_selection_in_page_markers(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.page("Notes", "word", 1);
    world.click(cx, "sidebar-pages");
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![World::summary(&page)],
            }),
        },
    );
    world.click(cx, "pages-row-0");
    world.dispatch(
        cx,
        Input::PageLoaded {
            page: page.id,
            result: Ok(page.clone()),
        },
    );
    draw(cx);
    world.click(cx, "pages-body-input");
    let body = |world: &World, cx: &mut VisualTestContext| world.texts(cx).1;

    // The input binds Cmd on a Mac and Ctrl elsewhere.
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let keys = |cx: &mut VisualTestContext, keys: &str| {
        cx.simulate_keystrokes(&keys.replace("mod", m));
    };

    keys(cx, "mod-a mod-b");
    assert_eq!(
        body(&world, cx),
        "**word**",
        "bold is two stars, not the message syntax"
    );
    keys(cx, "mod-b");
    assert_eq!(body(&world, cx), "word", "again takes it off");
    keys(cx, "mod-i");
    assert_eq!(body(&world, cx), "_word_");
    keys(cx, "mod-i mod-e");
    assert_eq!(body(&world, cx), "`word`");
    keys(cx, "mod-e mod-shift-x");
    assert_eq!(body(&world, cx), "~~word~~");
    // What the person typed is what the core holds, so it is what is saved.
    assert!(world.open_state(cx, |open| open.body == "~~word~~"));
}

// --- History -----------------------------------------------------------------------------------

impl World {
    fn version(&self, page: &Page, revision: u32, minutes_ago: i64) -> PageVersionSummary {
        PageVersionSummary {
            id: PageVersionId::generate(),
            page_id: page.id,
            user_id: self.me.id,
            title: page.title.clone(),
            revision,
            reason: PageVersionReason::Autosave,
            created_at: Timestamp::from_offset_date_time(
                time::OffsetDateTime::now_utc() - time::Duration::minutes(minutes_ago),
            ),
        }
    }

    /// Opens the history of the open page and answers with two versions, newest first.
    fn open_history(&self, cx: &mut VisualTestContext, page: &Page) -> Vec<PageVersionSummary> {
        self.click(cx, "pages-history");
        assert!(
            self.take_effects()
                .contains(&Effect::LoadVersions { page: page.id }),
            "the History button asks for the versions"
        );
        assert!(self.on_screen(cx, "pages-history-loading"));
        let versions = vec![self.version(page, 2, 5), self.version(page, 1, 90)];
        self.dispatch(
            cx,
            Input::VersionsLoaded {
                page: page.id,
                result: Ok(PageVersionList {
                    versions: versions.clone(),
                }),
            },
        );
        draw(cx);
        versions
    }

    fn choose_version(
        &self,
        cx: &mut VisualTestContext,
        page: &Page,
        version: &PageVersionSummary,
        selector: &'static str,
        body: &str,
    ) {
        self.click(cx, selector);
        assert!(
            self.take_effects().contains(&Effect::LoadVersion {
                page: page.id,
                version: version.id
            }),
            "a click on a version asks for its text"
        );
        self.dispatch(
            cx,
            Input::VersionLoaded {
                page: page.id,
                version: version.id,
                result: Ok(PageVersion {
                    summary: version.clone(),
                    body: body.into(),
                }),
            },
        );
        draw(cx);
    }
}

#[gpui::test]
fn the_history_lists_versions_and_a_click_shows_one_read_only(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    assert!(world.on_screen(cx, "pages-history"), "the button");
    assert!(!world.on_screen(cx, "pages-history-panel"));
    let versions = world.open_history(cx, &page);
    assert!(world.on_screen(cx, "pages-history-panel"));
    // A row per version.
    assert!(world.on_screen(cx, "pages-version-0") && world.on_screen(cx, "pages-version-1"));
    assert!(
        !world.on_screen(cx, "pages-version-banner"),
        "nothing chosen yet"
    );
    assert!(
        world.on_screen(cx, "pages-body-input"),
        "the page is still being edited"
    );

    world.choose_version(
        cx,
        &page,
        &versions[1],
        "pages-version-1",
        "# Old\n\nolder words",
    );
    assert!(world.on_screen(cx, "pages-version-banner"));
    assert!(
        world.on_screen(cx, "pages-version-text"),
        "the version is drawn"
    );
    assert!(
        !world.on_screen(cx, "pages-body-input"),
        "and is not editable"
    );

    // Back to current returns to the page.
    world.click(cx, "pages-version-back");
    assert!(!world.on_screen(cx, "pages-version-banner"));
    assert!(world.on_screen(cx, "pages-body-input"));
    // The history itself closes with its button.
    world.click(cx, "pages-history");
    assert!(!world.on_screen(cx, "pages-history-panel"));
    assert!(!world.on_screen(cx, "pages-version-0"));
}

#[gpui::test]
fn escape_peels_a_chosen_version_then_the_history_then_the_page(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    let versions = world.open_history(cx, &page);
    world.choose_version(cx, &page, &versions[0], "pages-version-0", "newer");

    cx.simulate_keystrokes("escape");
    assert!(!world.on_screen(cx, "pages-version-banner"));
    assert!(
        world.on_screen(cx, "pages-version-0"),
        "the history is still showing"
    );
    cx.simulate_keystrokes("escape");
    assert!(!world.on_screen(cx, "pages-version-0"));
    assert!(
        world.on_screen(cx, "pages-body-input"),
        "the page is still open"
    );
    cx.simulate_keystrokes("escape");
    assert!(world.on_screen(cx, "pages-list"), "then the list");
}

#[gpui::test]
fn restoring_asks_to_confirm_and_cancel_changes_nothing(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    let versions = world.open_history(cx, &page);
    world.choose_version(cx, &page, &versions[0], "pages-version-0", "older words");
    world.take_effects();

    world.click(cx, "pages-restore");
    assert!(
        world.on_screen(cx, "pages-restore-confirm"),
        "it asks first"
    );
    assert!(
        world
            .take_effects()
            .iter()
            .all(|e| !matches!(e, Effect::RestoreVersion { .. })),
        "nothing is sent by asking"
    );
    world.click(cx, "pages-restore-no");
    assert!(!world.on_screen(cx, "pages-restore-confirm"));
    assert!(world.on_screen(cx, "pages-restore"));
    assert!(world.take_effects().is_empty());

    world.click(cx, "pages-restore");
    world.click(cx, "pages-restore-yes");
    let restores: Vec<_> = world
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::RestoreVersion {
                page: p,
                version,
                request,
            } => Some((p, version, request)),
            _ => None,
        })
        .collect();
    assert_eq!(restores.len(), 1);
    assert_eq!((restores[0].0, restores[0].1), (page.id, versions[0].id));
    assert_eq!(restores[0].2.base_revision, 1);

    // The answer replaces the page and closes the chosen version.
    let restored = Page {
        body: "older words".into(),
        revision: 2,
        ..page.clone()
    };
    world.dispatch(
        cx,
        Input::VersionRestored {
            page: page.id,
            operation: restores[0].2.operation_id,
            result: Ok(restored),
        },
    );
    draw(cx);
    assert!(!world.on_screen(cx, "pages-version-banner"));
    assert_eq!(world.texts(cx).1, "older words");
}

#[gpui::test]
fn restoring_waits_for_unsaved_edits_to_be_saved(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    let versions = world.open_history(cx, &page);
    world.click(cx, "pages-body-input");
    cx.simulate_input("x");
    world.choose_version(cx, &page, &versions[0], "pages-version-0", "older");
    world.take_effects();

    assert!(world.on_screen(cx, "pages-restore-note"), "it says why");
    world.click(cx, "pages-restore");
    assert!(
        !world.on_screen(cx, "pages-restore-confirm"),
        "a disabled button does not ask"
    );
    assert!(
        world
            .take_effects()
            .iter()
            .all(|e| !matches!(e, Effect::RestoreVersion { .. }))
    );
}

#[gpui::test]
fn someone_who_cannot_write_can_read_the_history_but_not_restore(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, true);
    world.reach(cx);
    let page = world.open_page(cx);
    let versions = world.open_history(cx, &page);
    world.choose_version(cx, &page, &versions[0], "pages-version-0", "older");
    assert!(world.on_screen(cx, "pages-version-banner"));
    assert!(world.on_screen(cx, "pages-version-text"));
    assert!(!world.on_screen(cx, "pages-restore"));
}

#[gpui::test]
fn a_failed_history_says_so(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    world.click(cx, "pages-history");
    world.take_effects();
    world.dispatch(
        cx,
        Input::VersionsLoaded {
            page: page.id,
            result: Err(RequestError::Unknown("timed out".into())),
        },
    );
    assert!(world.on_screen(cx, "pages-history-failed"));
    world.dispatch(cx, Input::CloseVersions);
    world.click(cx, "pages-history");
    world.dispatch(
        cx,
        Input::VersionsLoaded {
            page: page.id,
            result: Ok(PageVersionList { versions: vec![] }),
        },
    );
    assert!(world.on_screen(cx, "pages-history-empty"));
}

// --- Notes -------------------------------------------------------------------------------------

impl World {
    fn note_on(&self, page: &Page, body: &str, minutes_ago: i64) -> PageNote {
        let at = Timestamp::from_offset_date_time(
            time::OffsetDateTime::now_utc() - time::Duration::minutes(minutes_ago),
        );
        PageNote {
            id: PageNoteId::generate(),
            page_id: page.id,
            author_id: self.me.id,
            assignee_id: self.me.id,
            quote: "Ship it".into(),
            from: 8,
            to: 15,
            body: body.into(),
            created_at: at,
            updated_at: at,
            completed_at: None,
            resolved_by: None,
            replies: Vec::new(),
        }
    }

    /// Answers the page's request for its notes.
    fn answer_notes(&self, cx: &mut VisualTestContext, page: &Page, notes: Vec<PageNote>) {
        self.dispatch(
            cx,
            Input::NotesLoaded {
                page: page.id,
                result: Ok(PageNoteList { notes }),
            },
        );
        draw(cx);
    }

    fn note_requests(&self) -> Vec<NoteRequest> {
        self.take_effects()
            .into_iter()
            .filter_map(|effect| match effect {
                Effect::NoteRequest { request, .. } => Some(request),
                _ => None,
            })
            .collect()
    }
}

#[gpui::test]
fn the_notes_panel_lists_notes_and_acts_on_them(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    let first = world.note_on(&page, "Is this the date?", 30);
    let mut second = world.note_on(&page, "Old question", 90);
    second.replies.push(PageNoteReply {
        id: PageNoteReplyId::generate(),
        note_id: second.id,
        author_id: world.me.id,
        body: "Friday".into(),
        created_at: second.created_at,
    });
    world.answer_notes(cx, &page, vec![second.clone(), first.clone()]);
    assert!(!world.on_screen(cx, "pages-notes-panel"));

    world.click(cx, "pages-notes");
    assert!(world.on_screen(cx, "pages-notes-panel"));
    assert!(world.on_screen(cx, "pages-note-0") && world.on_screen(cx, "pages-note-1"));
    assert!(!world.on_screen(cx, "pages-note-2"));
    // The page stays editable beside it.
    assert!(world.on_screen(cx, "pages-body-input"));
    world.take_effects();

    // Done, then Delete, ask the core for exactly those changes to that note.
    world.click(cx, "pages-note-done-0");
    assert_eq!(
        world.note_requests(),
        [NoteRequest::Done {
            note: second.id,
            done: true
        }]
    );
    world.click(cx, "pages-note-delete-1");
    assert_eq!(
        world.note_requests(),
        [NoteRequest::DeleteNote { note: first.id }]
    );
    // A reply of the person's own can be removed.
    world.click(cx, "pages-note-0-reply-remove-0");
    let removed = world.note_requests();
    assert!(matches!(
        removed[..],
        [NoteRequest::DeleteReply { note, .. }] if note == second.id
    ));
    // The panel closes with its button and with Escape.
    world.click(cx, "pages-notes");
    assert!(!world.on_screen(cx, "pages-notes-panel"));
    world.click(cx, "pages-notes");
    cx.simulate_keystrokes("escape");
    assert!(!world.on_screen(cx, "pages-notes-panel"));
    assert!(
        world.on_screen(cx, "pages-body-input"),
        "the page itself stays open"
    );
}

#[gpui::test]
fn a_note_is_made_from_the_selected_words(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    world.answer_notes(cx, &page, vec![]);
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };

    // Nothing selected: it says what to do instead of making an empty note.
    world.click(cx, "pages-notes");
    world.click(cx, "pages-note-add");
    assert!(world.on_screen(cx, "pages-notes-hint"));
    assert!(!world.on_screen(cx, "pages-note-draft"));

    // With the whole text selected, the add key starts a note about it.
    world.click(cx, "pages-body-input");
    cx.simulate_keystrokes(&format!("{m}-a {m}-alt-m"));
    assert!(world.on_screen(cx, "pages-note-draft"));
    cx.simulate_input("Is this the date?");
    world.take_effects();
    world.click(cx, "pages-note-save");
    let requests = world.note_requests();
    let [NoteRequest::Create { page: on, request }] = &requests[..] else {
        panic!("expected one create, got {requests:?}");
    };
    assert_eq!(*on, page.id);
    assert_eq!(request.body, "Is this the date?");
    assert_eq!(request.quote, "# Plan\n\nShip it.");
    assert_eq!((request.from, request.to), (0, 16));
    assert_eq!(
        request.assignee, None,
        "for the person themself unless chosen"
    );
    assert!(!world.on_screen(cx, "pages-note-draft"), "the form is done");
}

#[gpui::test]
fn a_note_can_be_for_someone_else_and_cancel_makes_nothing(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    world.answer_notes(cx, &page, vec![]);
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    world.click(cx, "pages-notes");
    world.click(cx, "pages-body-input");
    cx.simulate_keystrokes(&format!("{m}-a {m}-alt-m"));
    cx.simulate_input("for you");
    // The person themself, then the one other member.
    assert!(world.on_screen(cx, "pages-note-assignee-me"));
    assert!(world.on_screen(cx, "pages-note-assignee-0"));
    assert!(!world.on_screen(cx, "pages-note-assignee-1"));
    world.click(cx, "pages-note-assignee-0");
    world.take_effects();
    world.click(cx, "pages-note-save");
    let requests = world.note_requests();
    let [NoteRequest::Create { request, .. }] = &requests[..] else {
        panic!("expected one create, got {requests:?}");
    };
    assert_eq!(request.assignee, Some(world.bob.id));

    // Cancelling a second draft makes nothing.
    world.click(cx, "pages-note-add");
    world.click(cx, "pages-body-input");
    cx.simulate_keystrokes(&format!("{m}-a {m}-alt-m"));
    cx.simulate_input("never mind");
    world.take_effects();
    world.click(cx, "pages-note-cancel");
    assert!(!world.on_screen(cx, "pages-note-draft"));
    assert!(world.note_requests().is_empty(), "cancelling sends nothing");
}

#[gpui::test]
fn an_existing_note_can_be_handed_to_someone_else(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    let note = world.note_on(&page, "q", 5);
    world.answer_notes(cx, &page, vec![note.clone()]);
    world.click(cx, "pages-notes");
    assert!(!world.on_screen(cx, "pages-note-assign-0"));
    world.click(cx, "pages-note-assign-button-0");
    assert!(world.on_screen(cx, "pages-note-assign-0"));
    world.take_effects();
    // Choosing the one it is already for sends nothing; choosing Bob sends a change.
    world.click(cx, "pages-note-0-assign-0");
    assert!(world.note_requests().is_empty());
    world.click(cx, "pages-note-assign-button-0");
    world.click(cx, "pages-note-0-assign-1");
    let requests = world.note_requests();
    let [NoteRequest::Update { note: id, request }] = &requests[..] else {
        panic!("expected one update, got {requests:?}");
    };
    assert_eq!((*id, request.assignee), (note.id, Some(world.bob.id)));
    assert_eq!(request.body, None);
    assert!(
        !world.on_screen(cx, "pages-note-assign-0"),
        "the choices close"
    );
}

#[gpui::test]
fn replying_sends_the_words_and_escape_abandons_them(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    let note = world.note_on(&page, "q", 10);
    world.answer_notes(cx, &page, vec![note.clone()]);
    world.click(cx, "pages-notes");
    world.take_effects();

    world.click(cx, "pages-note-reply-0");
    assert!(world.on_screen(cx, "pages-note-compose-0"));
    cx.simulate_input("Friday");
    cx.simulate_keystrokes("enter");
    let requests = world.note_requests();
    let [NoteRequest::Reply { note: to, request }] = &requests[..] else {
        panic!("expected one reply, got {requests:?}");
    };
    assert_eq!((*to, request.body.as_str()), (note.id, "Friday"));
    assert!(!world.on_screen(cx, "pages-note-compose-0"));

    world.click(cx, "pages-note-reply-0");
    cx.simulate_input("never mind");
    cx.simulate_keystrokes("escape");
    assert!(!world.on_screen(cx, "pages-note-compose-0"));
    assert!(world.note_requests().is_empty());
}

#[gpui::test]
fn a_refused_change_and_a_failed_load_are_said(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    world.click(cx, "pages-notes");
    assert!(world.on_screen(cx, "pages-notes-loading"));
    world.dispatch(
        cx,
        Input::NotesLoaded {
            page: page.id,
            result: Err(RequestError::Unknown("timed out".into())),
        },
    );
    assert!(world.on_screen(cx, "pages-notes-failed"));
    world.take_effects();
    world.click(cx, "pages-notes-retry");
    assert!(
        world
            .take_effects()
            .contains(&Effect::LoadNotes { page: page.id })
    );

    let note = world.note_on(&page, "q", 5);
    world.answer_notes(cx, &page, vec![note.clone()]);
    world.take_effects();
    world.click(cx, "pages-note-done-0");
    let op = world
        .take_effects()
        .into_iter()
        .find_map(|e| match e {
            Effect::NoteRequest { op, .. } => Some(op),
            _ => None,
        })
        .unwrap();
    world.dispatch(
        cx,
        Input::NoteRequestDone {
            op,
            result: Err(RequestError::Rejected(ApiError {
                code: ErrorCode::Forbidden,
                message: "you cannot change this note".into(),
            })),
        },
    );
    assert!(world.on_screen(cx, "pages-notes-error"));
    assert!(world.on_screen(cx, "pages-note-0"), "the note is as it was");
}

#[gpui::test]
fn history_and_notes_do_not_share_the_aside(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    world.answer_notes(cx, &page, vec![]);
    world.click(cx, "pages-notes");
    assert!(world.on_screen(cx, "pages-notes-panel"));
    world.click(cx, "pages-history");
    assert!(world.on_screen(cx, "pages-history-panel"));
    assert!(
        !world.on_screen(cx, "pages-notes-panel"),
        "one panel at a time"
    );
    world.click(cx, "pages-notes");
    assert!(world.on_screen(cx, "pages-notes-panel"));
    assert!(!world.on_screen(cx, "pages-history-panel"));
}

// --- The inbox ---------------------------------------------------------------------------------

#[gpui::test]
fn the_notes_inbox_lists_what_is_assigned_and_goes_to_the_page(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.page("Launch", "Ship it", 1);
    let note = world.note_on(&page, "Check the date", 20);
    let item = InboxNote {
        note: note.clone(),
        page_title: "Launch".into(),
        space_id: world.general_space,
        space_name: "General".into(),
    };
    // The count the bootstrap asked for shows as a badge on the sidebar entry.
    world.dispatch(
        cx,
        Input::NoteInboxLoaded {
            workspace: world.workspace,
            done: false,
            result: Ok(PageNoteInbox {
                notes: vec![item.clone()],
                open_count: 2,
            }),
        },
    );
    assert!(world.on_screen(cx, "badge-notes"));

    world.take_effects();
    world.click(cx, "sidebar-notes");
    assert!(world.on_screen(cx, "note-inbox"));
    assert!(world.take_effects().contains(&Effect::LoadNoteInbox {
        workspace: world.workspace,
        done: false
    }));
    world.dispatch(
        cx,
        Input::NoteInboxLoaded {
            workspace: world.workspace,
            done: false,
            result: Ok(PageNoteInbox {
                notes: vec![item],
                open_count: 1,
            }),
        },
    );
    assert!(world.on_screen(cx, "note-inbox-row-0"));
    assert!(!world.on_screen(cx, "note-inbox-row-1"));

    // Done is asked for from where it stands.
    world.take_effects();
    world.click(cx, "note-inbox-finish-0");
    assert_eq!(
        world.note_requests(),
        [NoteRequest::Done {
            note: note.id,
            done: true
        }]
    );

    // The finished list is a request of its own, and an empty list says so.
    world.take_effects();
    world.click(cx, "note-inbox-done");
    assert!(world.take_effects().contains(&Effect::LoadNoteInbox {
        workspace: world.workspace,
        done: true
    }));
    world.dispatch(
        cx,
        Input::NoteInboxLoaded {
            workspace: world.workspace,
            done: true,
            result: Ok(PageNoteInbox {
                notes: vec![],
                open_count: 1,
            }),
        },
    );
    assert!(world.on_screen(cx, "note-inbox-empty"));
    world.click(cx, "note-inbox-open");

    // Go to the page: its pages open and the page itself is asked for.
    world.dispatch(
        cx,
        Input::NoteInboxLoaded {
            workspace: world.workspace,
            done: false,
            result: Ok(PageNoteInbox {
                notes: vec![InboxNote {
                    note,
                    page_title: "Launch".into(),
                    space_id: world.general_space,
                    space_name: "General".into(),
                }],
                open_count: 1,
            }),
        },
    );
    world.take_effects();
    world.click(cx, "note-inbox-go-0");
    assert!(!world.on_screen(cx, "note-inbox"));
    assert!(world.on_screen(cx, "pages-view"));
    assert!(
        world
            .take_effects()
            .contains(&Effect::LoadPage { page: page.id })
    );
}

#[gpui::test]
fn escape_closes_the_inbox_and_it_gives_way_to_other_views(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    world.click(cx, "sidebar-notes");
    assert!(world.on_screen(cx, "note-inbox"));
    cx.simulate_keystrokes("escape");
    assert!(!world.on_screen(cx, "note-inbox"));

    // Opening the pages closes it, so two views never share the conversation's place.
    world.click(cx, "sidebar-notes");
    world.click(cx, "sidebar-pages");
    assert!(world.on_screen(cx, "pages-view"));
    assert!(!world.on_screen(cx, "note-inbox"));
    world.click(cx, "sidebar-notes");
    assert!(world.on_screen(cx, "note-inbox"));
    assert!(!world.on_screen(cx, "pages-view"));
}

// --- Trash, search, and moving -----------------------------------------------------------------

impl World {
    fn trashed_page(&self, title: &str, days_ago: i64) -> Page {
        let mut page = self.page(title, "words", 2);
        page.trashed_at = Some(Timestamp::from_offset_date_time(
            time::OffsetDateTime::now_utc() - time::Duration::days(days_ago),
        ));
        page
    }
}

#[gpui::test]
fn the_trash_lists_days_left_and_restores_or_removes_after_confirming(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    world.click(cx, "sidebar-pages");
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList { pages: vec![] }),
        },
    );
    world.take_effects();

    world.tab(cx, "trash");
    assert!(world.take_effects().contains(&Effect::LoadTrash {
        workspace: world.workspace,
        space: None
    }));
    assert!(world.on_screen(cx, "pages-trash-loading"));
    let (old, recent) = (
        world.trashed_page("Old plan", 28),
        world.trashed_page("Recent plan", 1),
    );
    world.dispatch(
        cx,
        Input::TrashLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![World::summary(&recent), World::summary(&old)],
            }),
        },
    );
    assert!(world.on_screen(cx, "pages-trash-row-0") && world.on_screen(cx, "pages-trash-row-1"));
    assert!(world.on_screen(cx, "pages-days-left-0") && world.on_screen(cx, "pages-days-left-1"));

    // Restore asks at once.
    world.click(cx, "pages-restore-0");
    assert_eq!(
        world.take_effects(),
        vec![Effect::RestorePage { page: recent.id }]
    );
    // Removing for good asks to confirm, and Keep sends nothing.
    world.click(cx, "pages-purge-1");
    assert!(world.on_screen(cx, "pages-purge-confirm-1"));
    assert!(world.take_effects().is_empty());
    world.click(cx, "pages-purge-no-1");
    assert!(!world.on_screen(cx, "pages-purge-confirm-1"));
    world.click(cx, "pages-purge-1");
    world.click(cx, "pages-purge-yes-1");
    assert_eq!(
        world.take_effects(),
        vec![Effect::PurgePage { page: old.id }]
    );

    // The trash empties, and the toggle goes back to the pages.
    world.dispatch(
        cx,
        Input::PagePurged {
            page: old.id,
            result: Ok(()),
        },
    );
    world.dispatch(
        cx,
        Input::PageRestored {
            page: recent.id,
            result: Ok(Page {
                trashed_at: None,
                ..recent.clone()
            }),
        },
    );
    assert!(world.on_screen(cx, "pages-trash-empty"));
    world.tab(cx, "pages");
    assert!(
        world.on_screen(cx, "pages-row-0"),
        "the restored page is back in the list"
    );
}

#[gpui::test]
fn the_search_asks_after_a_pause_shows_hits_and_opens_one(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (world, cx) = start(cx, false);
    world.reach(cx);
    world.click(cx, "sidebar-pages");
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList { pages: vec![] }),
        },
    );
    world.take_effects();

    world.click(cx, "pages-search");
    cx.simulate_input("lau");
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert!(
        world.take_effects().is_empty(),
        "not yet: the person is still typing"
    );
    cx.simulate_input("n");
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert!(world.take_effects().is_empty());
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(
        world.take_effects(),
        vec![Effect::SearchPages {
            workspace: world.workspace,
            text: "laun".into()
        }]
    );
    assert!(world.on_screen(cx, "pages-search-loading"));

    let here = world.page("Launch plan", "Steps for the rollout", 2);
    let mut elsewhere = world.page("Launch notes", "Notes", 1);
    elsewhere.space_id = world.design_space;
    world.dispatch(
        cx,
        Input::PagesSearched {
            workspace: world.workspace,
            text: "laun".into(),
            result: Ok(lazy_protocol::PageSearchResponse {
                pages: vec![World::summary(&here), World::summary(&elsewhere)],
            }),
        },
    );
    assert!(world.on_screen(cx, "pages-hit-0") && world.on_screen(cx, "pages-hit-1"));
    assert!(!world.on_screen(cx, "pages-hit-2"));

    // A hit in this channel opens here.
    world.click(cx, "pages-hit-0");
    assert!(
        world
            .take_effects()
            .contains(&Effect::LoadPage { page: here.id })
    );
    assert!(
        !world.on_screen(cx, "pages-search-results"),
        "the search ends"
    );
}

#[gpui::test]
fn a_hit_in_another_space_opens_here_and_nothing_found_says_so(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (world, cx) = start(cx, false);
    world.reach(cx);
    world.click(cx, "sidebar-pages");
    world.take_effects();
    world.click(cx, "pages-search");
    cx.simulate_input("zebra");
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    world.dispatch(
        cx,
        Input::PagesSearched {
            workspace: world.workspace,
            text: "zebra".into(),
            result: Ok(lazy_protocol::PageSearchResponse { pages: vec![] }),
        },
    );
    assert!(world.on_screen(cx, "pages-search-empty"));

    // Clearing the text ends the search at once.
    cx.simulate_keystrokes(&format!(
        "{}-a backspace",
        if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        }
    ));
    cx.run_until_parked();
    assert!(!world.on_screen(cx, "pages-search-empty"));

    // A hit in another space opens the page here: pages live in spaces, not channels (D56).
    cx.simulate_input("launch");
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    let mut elsewhere = world.page("Launch notes", "Notes", 1);
    elsewhere.space_id = world.design_space;
    world.dispatch(
        cx,
        Input::PagesSearched {
            workspace: world.workspace,
            text: "launch".into(),
            result: Ok(lazy_protocol::PageSearchResponse {
                pages: vec![World::summary(&elsewhere)],
            }),
        },
    );
    world.take_effects();
    world.click(cx, "pages-hit-0");
    assert_eq!(
        world
            .model
            .read_with(cx, |m, _| m.core().selected_conversation()),
        Some(world.general),
        "the channel stays"
    );
    assert!(
        world
            .take_effects()
            .contains(&Effect::LoadPage { page: elsewhere.id })
    );
    assert!(world.on_screen(cx, "pages-view"), "its pages are showing");
}

#[gpui::test]
fn a_page_is_moved_to_another_space_from_the_menu(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    assert!(!world.on_screen(cx, "pages-move-menu"));
    world.more(cx);
    world.click(cx, "pages-move");
    assert!(world.on_screen(cx, "pages-move-menu"));
    // Only the other space is offered.
    assert!(world.on_screen(cx, "pages-move-to-0") && !world.on_screen(cx, "pages-move-to-1"));
    world.take_effects();
    world.click(cx, "pages-move-to-0");
    let moves: Vec<_> = world
        .take_effects()
        .into_iter()
        .filter_map(|e| match e {
            Effect::MovePage { page, request } => Some((page, request)),
            _ => None,
        })
        .collect();
    assert_eq!(moves.len(), 1);
    assert_eq!(moves[0].0, page.id);
    assert_eq!(moves[0].1.space_id, world.design_space);
    assert_eq!(moves[0].1.base_revision, 1);
    assert!(!world.on_screen(cx, "pages-move-menu"), "the menu closes");

    world.dispatch(
        cx,
        Input::PageMoved {
            page: page.id,
            operation: moves[0].1.operation_id,
            result: Ok(Page {
                space_id: world.design_space,
                revision: 2,
                ..page
            }),
        },
    );
    assert!(
        world.on_screen(cx, "pages-body-input"),
        "the page stays open"
    );
}

#[gpui::test]
fn a_move_waits_for_unsaved_edits_and_a_reader_has_no_move(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let _page = world.open_page(cx);
    world.click(cx, "pages-body-input");
    cx.simulate_input("x");
    world.more(cx);
    world.click(cx, "pages-move");
    world.take_effects();
    world.click(cx, "pages-move-to-0");
    assert!(
        world
            .take_effects()
            .iter()
            .all(|e| !matches!(e, Effect::MovePage { .. })),
        "unsaved edits would be lost, so nothing is sent"
    );
    assert!(matches!(
        world
            .model
            .read_with(cx, |m, _| m.core().page_move().clone()),
        lazy_client_core::MoveState::Failed(_)
    ));
}

#[gpui::test]
fn a_reader_has_no_move_button(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, true);
    world.reach(cx);
    let _page = world.open_page(cx);
    assert!(!world.on_screen(cx, "pages-move"));
}

// --- The slash menu ----------------------------------------------------------------------------

impl World {
    /// Opens a page whose body is empty, with the keyboard in the body.
    fn open_empty_page(&self, cx: &mut VisualTestContext) -> Page {
        let page = self.page("Blank", "", 1);
        self.click(cx, "sidebar-pages");
        self.dispatch(
            cx,
            Input::PagesLoaded {
                space: None,
                result: Ok(PageList {
                    pages: vec![World::summary(&page)],
                }),
            },
        );
        self.click(cx, "pages-row-0");
        self.dispatch(
            cx,
            Input::PageLoaded {
                page: page.id,
                result: Ok(page.clone()),
            },
        );
        draw(cx);
        self.click(cx, "pages-body-input");
        page
    }
}

#[gpui::test]
fn a_slash_at_the_start_of_a_line_offers_blocks_and_enter_writes_one(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let _page = world.open_empty_page(cx);
    assert!(!world.on_screen(cx, "pages-slash-menu"));

    cx.simulate_input("/");
    assert!(world.on_screen(cx, "pages-slash-menu"), "a slash opens it");
    assert!(world.on_screen(cx, "pages-slash-0") && world.on_screen(cx, "pages-slash-1"));
    // Typing narrows it.
    cx.simulate_input("head");
    assert!(world.on_screen(cx, "pages-slash-2"), "three headings");
    assert!(!world.on_screen(cx, "pages-slash-3"));
    // Down moves to Heading 2, and Enter writes it in place of the slash and the word.
    cx.simulate_keystrokes("down enter");
    assert!(!world.on_screen(cx, "pages-slash-menu"));
    assert_eq!(world.texts(cx).1, "## ");
    assert!(
        world
            .model
            .read_with(cx, |m, _| m.core().open_page().unwrap().body.clone())
            == "## ",
        "the core has it too, so it is saved"
    );
    // Typing goes on after it.
    cx.simulate_input("Plan");
    assert_eq!(world.texts(cx).1, "## Plan");
}

#[gpui::test]
fn the_menu_is_found_by_keyword_closed_by_escape_and_not_opened_mid_line(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let _page = world.open_empty_page(cx);

    // A slash in the middle of a line is only a slash.
    cx.simulate_input("a/");
    assert!(!world.on_screen(cx, "pages-slash-menu"));
    cx.simulate_keystrokes("enter");
    // A keyword finds a block, and a click writes it.
    cx.simulate_input("/todo");
    assert!(world.on_screen(cx, "pages-slash-0") && !world.on_screen(cx, "pages-slash-1"));
    world.click(cx, "pages-slash-0");
    assert_eq!(world.texts(cx).1, "a/\n- [ ] ");

    // Escape closes the menu and leaves the page open, and leaves the text.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("/");
    assert!(world.on_screen(cx, "pages-slash-menu"));
    cx.simulate_keystrokes("escape");
    assert!(!world.on_screen(cx, "pages-slash-menu"));
    assert!(
        world.on_screen(cx, "pages-body-input"),
        "the page is still open"
    );
    assert!(world.texts(cx).1.ends_with("/"));
    // A word with no match shows nothing.
    cx.simulate_input("zzz");
    assert!(!world.on_screen(cx, "pages-slash-menu"));
}

#[gpui::test]
fn a_code_block_puts_the_caret_inside_it(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let _page = world.open_empty_page(cx);
    cx.simulate_input("/code");
    cx.simulate_keystrokes("enter");
    assert_eq!(world.texts(cx).1, "```\n\n```\n");
    cx.simulate_input("let x = 1;");
    assert_eq!(
        world.texts(cx).1,
        "```\nlet x = 1;\n```\n",
        "typed between the fences"
    );
}

#[gpui::test]
fn enter_in_the_body_writes_a_new_line(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let _page = world.open_empty_page(cx);
    cx.simulate_input("one");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("two");
    assert_eq!(world.texts(cx).1, "one\ntwo");
    assert!(
        world
            .model
            .read_with(cx, |m, _| m.core().open_page().unwrap().body.clone())
            == "one\ntwo"
    );
}

// --- Links -------------------------------------------------------------------------------------

#[gpui::test]
fn the_link_key_wraps_the_selected_words_in_a_link(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.page("Notes", "the docs", 1);
    world.click(cx, "sidebar-pages");
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![World::summary(&page)],
            }),
        },
    );
    world.click(cx, "pages-row-0");
    world.dispatch(
        cx,
        Input::PageLoaded {
            page: page.id,
            result: Ok(page.clone()),
        },
    );
    draw(cx);
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    world.click(cx, "pages-body-input");
    cx.simulate_keystrokes(&format!("{m}-a {m}-alt-k"));
    assert!(world.on_screen(cx, "pages-link-bar"));

    // A bad address says why and writes nothing.
    cx.simulate_input("example.com");
    world.click(cx, "pages-link-apply");
    assert!(world.on_screen(cx, "pages-link-error"));
    assert_eq!(world.texts(cx).1, "the docs");
    // Typing again clears the complaint; a good address is written around the words.
    cx.simulate_keystrokes(&format!("{m}-a backspace"));
    cx.simulate_input("https://example.com/docs");
    assert!(!world.on_screen(cx, "pages-link-error"));
    world.click(cx, "pages-link-apply");
    assert!(!world.on_screen(cx, "pages-link-bar"));
    assert_eq!(world.texts(cx).1, "[the docs](https://example.com/docs)");
    assert!(
        world
            .model
            .read_with(cx, |m, _| m.core().open_page().unwrap().body.clone())
            == "[the docs](https://example.com/docs)"
    );

    // Escape abandons the bar and leaves the page open.
    cx.simulate_keystrokes(&format!("{m}-alt-k"));
    assert!(world.on_screen(cx, "pages-link-bar"));
    cx.simulate_keystrokes("escape");
    assert!(!world.on_screen(cx, "pages-link-bar"));
    assert!(world.on_screen(cx, "pages-body-input"));
}

#[gpui::test]
fn an_at_offers_the_channels_pages_and_writes_a_link_to_the_one_chosen(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let (current, handbook, launch) = (
        world.page("Plan", "", 1),
        world.page("Handbook", "x", 1),
        world.page("Launch", "y", 1),
    );
    world.click(cx, "sidebar-pages");
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![
                    World::summary(&current),
                    World::summary(&handbook),
                    World::summary(&launch),
                ],
            }),
        },
    );
    world.click(cx, "pages-row-0");
    world.dispatch(
        cx,
        Input::PageLoaded {
            page: current.id,
            result: Ok(current.clone()),
        },
    );
    draw(cx);
    world.click(cx, "pages-body-input");

    cx.simulate_input("see @");
    assert!(world.on_screen(cx, "pages-at-menu"));
    // The other two, newest first, not the page being written.
    assert!(world.on_screen(cx, "pages-at-0") && world.on_screen(cx, "pages-at-1"));
    assert!(!world.on_screen(cx, "pages-at-2"));
    cx.simulate_keystrokes("down enter");
    assert!(!world.on_screen(cx, "pages-at-menu"));
    assert_eq!(
        world.texts(cx).1,
        format!("see [Handbook](lazy-page:{})", handbook.id),
        "Down moved from Launch to Handbook"
    );
    // Typing goes on after the link.
    cx.simulate_input(" now");
    assert!(world.texts(cx).1.ends_with(" now"));

    // An email address does not ask for a page.
    cx.simulate_input(" me@");
    assert!(!world.on_screen(cx, "pages-at-menu"));
}

#[gpui::test]
fn text_after_the_at_searches_the_workspace_and_escape_closes_it(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_empty_page(cx);
    world.take_effects();
    cx.simulate_input("@lau");
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert!(world.take_effects().is_empty(), "not yet");
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    assert_eq!(
        world.take_effects(),
        vec![Effect::SearchPages {
            workspace: world.workspace,
            text: "lau".into()
        }]
    );
    assert!(world.on_screen(cx, "pages-at-empty"), "searching");

    let hit = world.page("Launch plan", "x", 1);
    world.dispatch(
        cx,
        Input::PagesSearched {
            workspace: world.workspace,
            text: "lau".into(),
            result: Ok(lazy_protocol::PageSearchResponse {
                pages: vec![World::summary(&hit), World::summary(&page)],
            }),
        },
    );
    assert!(world.on_screen(cx, "pages-at-0"));
    assert!(
        !world.on_screen(cx, "pages-at-1"),
        "never the page being written"
    );
    world.click(cx, "pages-at-0");
    assert_eq!(
        world.texts(cx).1,
        format!("[Launch plan](lazy-page:{})", hit.id)
    );
    assert!(
        world
            .model
            .read_with(cx, |m, _| m.core().page_search().is_none()),
        "choosing ends the search the picker started"
    );

    // Escape closes the picker and leaves the text.
    cx.simulate_input(" @x");
    assert!(world.on_screen(cx, "pages-at-menu"));
    cx.simulate_keystrokes("escape");
    assert!(!world.on_screen(cx, "pages-at-menu"));
    assert!(world.on_screen(cx, "pages-body-input"));
    assert!(world.texts(cx).1.ends_with("@x"));
}

#[gpui::test]
fn a_code_blocks_copy_button_puts_its_code_on_the_clipboard(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.page(
        "Snippets",
        "Intro\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n```sh\nls -la\n```\n",
        1,
    );
    world.click(cx, "sidebar-pages");
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![World::summary(&page)],
            }),
        },
    );
    world.click(cx, "pages-row-0");
    world.dispatch(
        cx,
        Input::PageLoaded {
            page: page.id,
            result: Ok(page.clone()),
        },
    );
    world.preview(cx);
    draw(cx);
    assert!(world.on_screen(cx, "page-code-copy-0") && world.on_screen(cx, "page-code-copy-1"));
    assert!(!world.on_screen(cx, "page-code-copy-2"));

    world.click(cx, "page-code-copy-1");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("ls -la".to_owned())
    );
    world.click(cx, "page-code-copy-0");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("fn main() {\n    println!(\"hi\");\n}".to_owned())
    );
}

#[gpui::test]
fn a_reader_can_copy_code_too(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, true);
    world.reach(cx);
    let page = world.page("Snippets", "```py\nprint(1)\n```", 1);
    world.click(cx, "sidebar-pages");
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![World::summary(&page)],
            }),
        },
    );
    world.click(cx, "pages-row-0");
    world.dispatch(
        cx,
        Input::PageLoaded {
            page: page.id,
            result: Ok(page),
        },
    );
    draw(cx);
    assert!(world.on_screen(cx, "pages-reader"));
    world.click(cx, "page-code-copy-0");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("print(1)".to_owned())
    );
}

// --- The format bar ----------------------------------------------------------------------------

#[gpui::test]
fn the_format_bar_does_what_the_keys_do(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.page("Notes", "word", 1);
    world.click(cx, "sidebar-pages");
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![World::summary(&page)],
            }),
        },
    );
    world.click(cx, "pages-row-0");
    world.dispatch(
        cx,
        Input::PageLoaded {
            page: page.id,
            result: Ok(page.clone()),
        },
    );
    draw(cx);
    assert!(world.on_screen(cx, "pages-format-bar"));
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    world.click(cx, "pages-body-input");
    cx.simulate_keystrokes(&format!("{m}-a"));

    world.click(cx, "pages-format-bold");
    assert_eq!(world.texts(cx).1, "**word**");
    world.click(cx, "pages-format-bold");
    assert_eq!(world.texts(cx).1, "word", "again takes it off");
    world.click(cx, "pages-format-italic");
    assert_eq!(world.texts(cx).1, "_word_");
    world.click(cx, "pages-format-italic");
    world.click(cx, "pages-format-strike");
    assert_eq!(world.texts(cx).1, "~~word~~");
    world.click(cx, "pages-format-strike");
    world.click(cx, "pages-format-code");
    assert_eq!(world.texts(cx).1, "`word`");
    assert!(
        world
            .model
            .read_with(cx, |m, _| m.core().open_page().unwrap().body.clone())
            == "`word`",
        "the core has what the buttons wrote, so it is saved"
    );

    // Link and Note open what their keys open.
    world.click(cx, "pages-format-link");
    assert!(world.on_screen(cx, "pages-link-bar"));
    world.click(cx, "pages-link-cancel");
    world.click(cx, "pages-format-note");
    assert!(world.on_screen(cx, "pages-notes-panel"));
}

#[gpui::test]
fn a_reader_has_no_format_bar(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, true);
    world.reach(cx);
    let _page = world.open_page(cx);
    assert!(!world.on_screen(cx, "pages-format-bar"));
}

// --- Closing the window ------------------------------------------------------------------------

impl World {
    fn may_close(&self, cx: &mut VisualTestContext) -> bool {
        self.root
            .update_in(cx, |root, window, cx| root.may_close(window, cx))
    }

    fn window_open(&self, cx: &mut VisualTestContext) -> bool {
        cx.update(|_, cx| !cx.windows().is_empty())
    }

    fn save_requests(&self) -> Vec<lazy_protocol::UpdatePageRequest> {
        self.take_effects()
            .into_iter()
            .filter_map(|e| match e {
                Effect::SavePage { request, .. } => Some(request),
                _ => None,
            })
            .collect()
    }
}

#[gpui::test]
fn the_window_closes_at_once_when_nothing_is_unsaved(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    assert!(world.may_close(cx), "no page open");
    let _page = world.open_page(cx);
    assert!(world.may_close(cx), "a page with nothing unsaved");
    assert!(world.window_open(cx));
}

#[gpui::test]
fn closing_with_unsaved_edits_saves_them_and_then_closes(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    world.click(cx, "pages-body-input");
    cx.simulate_input(" more");
    world.take_effects();

    assert!(!world.may_close(cx), "not yet: the edits are not saved");
    let saves = world.save_requests();
    assert_eq!(saves.len(), 1, "it asks for the save");
    assert!(saves[0].body.as_deref().unwrap().contains(" more"));
    assert!(world.window_open(cx));

    // Typing while the save is on its way is saved too, before the window goes.
    cx.simulate_input("!");
    world.dispatch(
        cx,
        Input::PageSaved {
            page: page.id,
            operation: saves[0].operation_id,
            result: Ok(Page {
                body: saves[0].body.clone().unwrap(),
                revision: 2,
                ..page.clone()
            }),
        },
    );
    assert!(world.window_open(cx), "there is still something unsaved");
    let next = world.save_requests();
    assert_eq!(next.len(), 1, "the new typing is sent");
    assert!(next[0].body.as_deref().unwrap().contains('!'));
    // The last answer lands: the window closes by itself. (Nothing may touch the window after
    // that, so the dispatch is made without the helper that waits on it.)
    world.model.update(cx, |model, cx| {
        model.dispatch(
            Input::PageSaved {
                page: page.id,
                operation: next[0].operation_id,
                result: Ok(Page {
                    body: next[0].body.clone().unwrap(),
                    revision: 3,
                    ..page.clone()
                }),
            },
            cx,
        )
    });
    assert!(
        world.root.read_with(cx, |root, _| root.closed_after_save()),
        "saved, so the window closes"
    );
}

#[gpui::test]
fn edits_that_cannot_be_saved_hold_the_close_up_once(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_page(cx);
    world.click(cx, "pages-body-input");
    cx.simulate_input("x");
    world.take_effects();

    // The save is refused: the window stays, and the page says why.
    assert!(!world.may_close(cx));
    let saves = world.save_requests();
    world.dispatch(
        cx,
        Input::PageSaved {
            page: page.id,
            operation: saves[0].operation_id,
            result: Err(RequestError::Rejected(ApiError {
                code: ErrorCode::StaleRevision,
                message: "changed".into(),
            })),
        },
    );
    assert!(
        world.window_open(cx),
        "a refused save does not close the window"
    );
    // Asking to close again: the first try is held up, the second goes.
    assert!(!world.may_close(cx), "held up once");
    assert!(
        world.may_close(cx),
        "and then it closes, discarding the edits"
    );
}

// --- Adding files and showing pictures ---------------------------------------------------------

fn png(width: u32, height: u32) -> Vec<u8> {
    let picture = image::RgbaImage::from_pixel(width, height, image::Rgba([200, 40, 40, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn stored(
    id: lazy_domain::AttachmentId,
    name: &str,
    media_type: &str,
) -> lazy_protocol::Attachment {
    lazy_protocol::Attachment {
        id,
        name: name.into(),
        media_type: media_type.into(),
        size: 10,
        sha256: "00".repeat(32),
        width: None,
        height: None,
        has_thumbnail: false,
    }
}

impl World {
    /// Starts adding a file to the open page and returns the id the core gave it.
    fn add_file(&self, cx: &mut VisualTestContext, name: &str) -> lazy_domain::AttachmentId {
        self.take_effects();
        self.dispatch(
            cx,
            Input::AttachFile {
                name: name.into(),
                source: lazy_client_core::FileSource::Bytes(lazy_client_core::FileBytes::new(
                    b"data".to_vec(),
                )),
            },
        );
        self.take_effects()
            .into_iter()
            .find_map(|e| match e {
                Effect::UploadPageFile { attachment, .. } => Some(attachment),
                _ => None,
            })
            .expect("the file is sent to the page")
    }
}

#[gpui::test]
fn a_finished_upload_is_written_into_the_page_at_the_caret(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_empty_page(cx);
    cx.simulate_input("intro");

    // A document becomes a link on a line of its own, after a blank line.
    let doc = world.add_file(cx, "report.pdf");
    assert!(
        world.on_screen(cx, "pages-upload-0"),
        "it says it is adding it"
    );
    world.dispatch(
        cx,
        Input::PageFileUploaded {
            page: page.id,
            attachment: doc,
            result: Ok(stored(doc, "report.pdf", "application/pdf")),
        },
    );
    assert_eq!(
        world.texts(cx).1,
        format!("intro\n\n[report.pdf](lazy-file:{doc})\n")
    );
    assert!(
        world
            .model
            .read_with(cx, |m, _| m.core().page_uploads().is_empty()),
        "the line goes once the link is written"
    );
    assert!(
        world
            .model
            .read_with(cx, |m, _| m.core().open_page().unwrap().body.clone())
            == format!("intro\n\n[report.pdf](lazy-file:{doc})\n"),
        "the core has it too, so it is saved"
    );

    // A picture becomes an image.
    let pic = world.add_file(cx, "chart [v2].png");
    world.dispatch(
        cx,
        Input::PageFileUploaded {
            page: page.id,
            attachment: pic,
            result: Ok(stored(pic, "chart [v2].png", "image/png")),
        },
    );
    assert!(
        world
            .texts(cx)
            .1
            .ends_with(&format!("![chart \\[v2\\].png](lazy-file:{pic})\n")),
        "brackets in the name are escaped: {:?}",
        world.texts(cx).1
    );
}

#[gpui::test]
fn a_file_that_could_not_be_added_says_so_until_dismissed(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let page = world.open_empty_page(cx);
    let id = world.add_file(cx, "huge.bin");
    world.dispatch(
        cx,
        Input::PageFileUploaded {
            page: page.id,
            attachment: id,
            result: Err(lazy_client_core::TransferError::TooLarge { size: 40 << 20 }),
        },
    );
    assert!(world.on_screen(cx, "pages-upload-0"));
    assert!(world.on_screen(cx, "pages-upload-dismiss-0"));
    assert_eq!(world.texts(cx).1, "", "nothing was written");
    world.click(cx, "pages-upload-dismiss-0");
    assert!(!world.on_screen(cx, "pages-upload-0"));
}

#[gpui::test]
fn the_slash_command_takes_the_slash_out_and_the_format_bar_has_a_file_button(
    cx: &mut TestAppContext,
) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let _page = world.open_empty_page(cx);
    assert!(world.on_screen(cx, "pages-format-file"));
    cx.simulate_input("/attach");
    assert!(world.on_screen(cx, "pages-slash-0"));
    cx.simulate_keystrokes("enter");
    assert_eq!(world.texts(cx).1, "", "the chooser writes nothing itself");
    assert!(!world.on_screen(cx, "pages-slash-menu"));
}

#[gpui::test]
fn a_pictures_of_the_page_are_fetched_and_drawn_when_they_arrive(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let pic = lazy_domain::AttachmentId::generate();
    let page = world.page(
        "Gallery",
        &format!("Look:\n\n![chart](lazy-file:{pic}#a=center&w=50)\n"),
        1,
    );
    world.take_effects();
    world.click(cx, "sidebar-pages");
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![World::summary(&page)],
            }),
        },
    );
    world.click(cx, "pages-row-0");
    world.dispatch(
        cx,
        Input::PageLoaded {
            page: page.id,
            result: Ok(page.clone()),
        },
    );
    draw(cx);
    cx.run_until_parked();

    // It is asked for once, and says it is loading meanwhile.
    assert!(
        world.take_effects().iter().any(
            |e| matches!(e, Effect::FetchImage { attachment, full: false } if *attachment == pic)
        ),
        "the thumbnail is asked for"
    );
    world.preview(cx);
    assert!(world.on_screen(cx, "page-picture-missing"));
    assert!(!world.on_screen(cx, "page-picture"));

    world.dispatch(
        cx,
        Input::ImageLoaded {
            attachment: pic,
            full: false,
            result: Ok(lazy_client_core::ImageData::new(png(60, 40))),
        },
    );
    draw(cx);
    cx.run_until_parked();
    draw(cx);
    assert!(world.on_screen(cx, "page-picture"), "the picture is drawn");
    assert!(!world.on_screen(cx, "page-picture-missing"));
}

#[gpui::test]
fn a_picture_that_could_not_be_fetched_is_said_not_hidden(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let pic = lazy_domain::AttachmentId::generate();
    let page = world.page("Gallery", &format!("![chart](lazy-file:{pic})"), 1);
    world.click(cx, "sidebar-pages");
    world.dispatch(
        cx,
        Input::PagesLoaded {
            space: None,
            result: Ok(PageList {
                pages: vec![World::summary(&page)],
            }),
        },
    );
    world.click(cx, "pages-row-0");
    world.dispatch(
        cx,
        Input::PageLoaded {
            page: page.id,
            result: Ok(page),
        },
    );
    draw(cx);
    world.dispatch(
        cx,
        Input::ImageLoaded {
            attachment: pic,
            full: false,
            result: Err(lazy_client_core::TransferError::Missing),
        },
    );
    draw(cx);
    world.preview(cx);
    assert!(world.on_screen(cx, "page-picture-missing"));
    assert!(!world.on_screen(cx, "page-picture"));
}

// --- The library of files ----------------------------------------------------------------------

fn page_file(world: &World, name: &str, media_type: &str) -> lazy_protocol::PageFile {
    lazy_protocol::PageFile {
        attachment: stored(lazy_domain::AttachmentId::generate(), name, media_type),
        page_id: lazy_domain::PageId::generate(),
        page_title: "Plans".into(),
        space_id: world.general_space,
        space_name: "General".into(),
        uploader_id: world.me.id,
        created_at: at(1_000),
    }
}

#[gpui::test]
fn the_library_lists_files_filters_them_and_asks_before_removing(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    world.click(cx, "sidebar-pages");
    world.take_effects();
    world.tab(cx, "files");
    let asked: Vec<_> = world
        .take_effects()
        .into_iter()
        .filter(|e| matches!(e, Effect::LoadFiles { .. }))
        .collect();
    assert_eq!(asked.len(), 1, "opening the library asks for the files");
    assert!(world.on_screen(cx, "pages-files-loading"));

    let report = page_file(&world, "report.pdf", "application/pdf");
    let chart = page_file(&world, "chart.png", "image/png");
    world.dispatch(
        cx,
        Input::FilesLoaded {
            workspace: world.workspace,
            query: String::new(),
            kind: lazy_protocol::PageFileKind::Any,
            result: Ok(lazy_protocol::PageFileList {
                files: vec![report.clone(), chart.clone()],
            }),
        },
    );
    assert!(world.on_screen(cx, "pages-file-0"));
    assert!(world.on_screen(cx, "pages-file-1"));

    // A kind button asks again for that kind.
    world.take_effects();
    world.click(cx, "pages-files-kind-image");
    assert!(
        world.take_effects().iter().any(|e| matches!(
            e,
            Effect::LoadFiles {
                kind: lazy_protocol::PageFileKind::Image,
                ..
            }
        )),
        "the Pictures filter asks for pictures"
    );

    world.dispatch(
        cx,
        Input::FilesLoaded {
            workspace: world.workspace,
            query: String::new(),
            kind: lazy_protocol::PageFileKind::Image,
            result: Ok(lazy_protocol::PageFileList {
                files: vec![report.clone(), chart.clone()],
            }),
        },
    );

    // Delete asks first; Keep puts it back; Remove sends the removal.
    world.click(cx, "pages-file-delete-0");
    assert!(world.on_screen(cx, "pages-file-confirm-0"));
    world.click(cx, "pages-file-no-0");
    assert!(!world.on_screen(cx, "pages-file-confirm-0"));
    world.take_effects();
    world.click(cx, "pages-file-delete-0");
    world.click(cx, "pages-file-yes-0");
    assert!(
        world.take_effects().iter().any(|e| matches!(
            e,
            Effect::DeletePageFile { attachment } if *attachment == report.attachment.id
        )),
        "removal is sent only after the confirmation"
    );

    // The toggle goes back to the pages.
    world.tab(cx, "pages");
    assert!(!world.on_screen(cx, "pages-files-list"));
    assert!(world.on_screen(cx, "pages-new"));
}

#[gpui::test]
fn a_library_that_failed_to_load_says_so(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    world.click(cx, "sidebar-pages");
    world.tab(cx, "files");
    world.dispatch(
        cx,
        Input::FilesLoaded {
            workspace: world.workspace,
            query: String::new(),
            kind: lazy_protocol::PageFileKind::Any,
            result: Err(lazy_client_core::RequestError::Unknown("offline".into())),
        },
    );
    assert!(world.on_screen(cx, "pages-files-failed"));
}

// --- The audit log -----------------------------------------------------------------------------

#[gpui::test]
fn a_member_cannot_open_the_activity(cx: &mut TestAppContext) {
    // A member cannot open it: the button is there but does nothing.
    let (world, cx) = start(cx, false);
    world.reach(cx);
    world.click(cx, "sidebar-pages");
    world.take_effects();
    world.tab(cx, "audit");
    assert!(!world.on_screen(cx, "pages-audit-loading"));
    assert!(
        world
            .take_effects()
            .iter()
            .all(|e| !matches!(e, Effect::LoadPageAudit { .. }))
    );
}

#[gpui::test]
fn the_activity_lists_what_happened_with_older_ones_on_request(cx: &mut TestAppContext) {
    let (mut world, cx) = start(cx, false);
    world.role = WorkspaceRole::Admin;
    world.reach(cx);
    world.click(cx, "sidebar-pages");
    world.take_effects();
    world.tab(cx, "audit");
    assert!(
        world
            .take_effects()
            .iter()
            .any(|e| matches!(e, Effect::LoadPageAudit { before: None, .. }))
    );
    assert!(world.on_screen(cx, "pages-audit-loading"));
    assert!(
        !world.on_screen(cx, "pages-search"),
        "the search box is not for the log"
    );

    let entry = |id: i64, action| lazy_protocol::PageAuditEntry {
        id,
        space_id: world.general_space,
        space_name: "General".into(),
        page_id: Some(lazy_domain::PageId::generate()),
        page_title: Some(format!("Plan {id}")),
        actor_id: world.me.id,
        action,
        at: at(1_000),
    };
    world.dispatch(
        cx,
        Input::PageAuditLoaded {
            workspace: world.workspace,
            before: None,
            result: Ok(lazy_protocol::PageAuditList {
                entries: vec![
                    entry(3, lazy_protocol::PageAuditAction::Purged),
                    entry(2, lazy_protocol::PageAuditAction::Updated),
                ],
                next: Some(2),
            }),
        },
    );
    assert!(world.on_screen(cx, "pages-audit-0"));
    assert!(world.on_screen(cx, "pages-audit-1"));
    world.take_effects();
    world.click(cx, "pages-audit-more");
    assert!(world.take_effects().iter().any(|e| matches!(
        e,
        Effect::LoadPageAudit {
            before: Some(2),
            ..
        }
    )));

    // The toggle goes back to the pages and closes the log.
    world.tab(cx, "pages");
    assert!(!world.on_screen(cx, "pages-audit-list"));
    assert!(world.on_screen(cx, "pages-search"));
}

// --- The language of a code block --------------------------------------------------------------

#[gpui::test]
fn the_language_button_sets_the_code_block_at_the_caret(cx: &mut TestAppContext) {
    let (world, cx) = start(cx, false);
    world.reach(cx);
    let _page = world.open_empty_page(cx);
    // Outside a code block there is no language button to press.
    cx.simulate_input("intro");
    assert!(!world.on_screen(cx, "pages-format-language"));

    // Inside one it appears and lists the languages; choosing one rewrites the opening line.
    cx.simulate_input("\n```\nlet a = 1;");
    assert!(world.on_screen(cx, "pages-format-language"));
    world.click(cx, "pages-format-language");
    assert!(world.on_screen(cx, "pages-language-menu"));
    world.click(cx, "pages-language-1");
    assert_eq!(world.texts(cx).1, "intro\n```rust\nlet a = 1;");
    assert!(!world.on_screen(cx, "pages-language-menu"));
    assert!(
        world
            .model
            .read_with(cx, |m, _| m.core().open_page().unwrap().body.clone())
            == "intro\n```rust\nlet a = 1;",
        "the core has it too, so it is saved"
    );

    // Another language replaces it; plain text takes it out; typing goes on at the caret.
    world.click(cx, "pages-format-language");
    assert!(
        world.on_screen(cx, "pages-language-menu"),
        "second open: {:?}",
        world.texts(cx)
    );
    world.click(cx, "pages-language-7");
    assert_eq!(world.texts(cx).1, "intro\n```python\nlet a = 1;");
    world.click(cx, "pages-format-language");
    world.click(cx, "pages-language-0");
    assert_eq!(world.texts(cx).1, "intro\n```\nlet a = 1;");
    cx.simulate_input(" ok");
    assert_eq!(world.texts(cx).1, "intro\n```\nlet a = 1; ok");
}
