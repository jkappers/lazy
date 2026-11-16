//! The trash, moving, and searching of pages in the core (D55, task 8.7).

mod common;

use common::{Driver, World};
use lazy_client_core::{Effect, Input, MoveState, NotesLoad, RequestError};
use lazy_domain::{PageId, SpaceId, Timestamp, UserId};
use lazy_protocol::{ApiError, ErrorCode, Page, PageList, PageSearchResponse, PageSummary};

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_offset_date_time(
        time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(seconds),
    )
}

fn rejected(code: ErrorCode) -> RequestError {
    RequestError::Rejected(ApiError {
        code,
        message: "no".into(),
    })
}

fn page(conversation: SpaceId, creator: UserId, revision: u32, title: &str) -> Page {
    Page {
        id: PageId::generate(),
        space_id: conversation,
        space_name: "General".into(),
        creator_id: creator,
        title: title.into(),
        body: "body".into(),
        revision,
        created_at: at(1_000),
        updated_at: at(1_000 + i64::from(revision)),
        updated_by: creator,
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
        trashed_at: page.trashed_at,
        can_edit: true,
        can_purge: true,
    }
}

fn trashed(mut page: Page) -> Page {
    page.trashed_at = Some(at(9_000));
    page
}

/// A ready session with a page open (and clean) in the first channel.
fn with_open_page() -> (Driver, World, Page) {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let page = page(world.space, world.me.id, 3, "Plan");
    driver.send(Input::PagesLoaded {
        space: Some(world.space),
        result: Ok(PageList {
            pages: vec![summary(&page)],
        }),
    });
    driver.send(Input::OpenPage { page: page.id });
    driver.send(Input::PageLoaded {
        page: page.id,
        result: Ok(page.clone()),
    });
    (driver, world, page)
}

fn moves(effects: &[Effect]) -> Vec<(PageId, lazy_protocol::MovePageRequest)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::MovePage { page, request } => Some((*page, request.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn the_trash_is_asked_for_and_pages_leave_it_by_restore_or_removal() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let conversation = world.space;
    let out = driver.send(Input::LoadTrash {
        space: Some(conversation),
    });
    assert_eq!(
        out.effects,
        [Effect::LoadTrash {
            workspace: world.workspace.id,
            space: Some(conversation)
        }]
    );

    let (a, b) = (
        trashed(page(conversation, world.me.id, 1, "A")),
        trashed(page(conversation, world.me.id, 1, "B")),
    );
    driver.send(Input::TrashLoaded {
        space: Some(conversation),
        result: Ok(PageList {
            pages: vec![summary(&a), summary(&b)],
        }),
    });
    let view = driver.core.page_list(Some(conversation)).unwrap();
    assert!(view.trash_loaded);
    assert_eq!(view.trash.len(), 2);
    assert!(view.pages.is_empty(), "the trash is not the list");

    // Restoring asks, and the answer moves the page from the trash to the list.
    let out = driver.send(Input::RestorePage { page: a.id });
    assert_eq!(out.effects, [Effect::RestorePage { page: a.id }]);
    let back = Page {
        trashed_at: None,
        ..a.clone()
    };
    driver.send(Input::PageRestored {
        page: a.id,
        result: Ok(back.clone()),
    });
    let view = driver.core.page_list(Some(conversation)).unwrap();
    assert_eq!(view.trash.iter().map(|p| p.id).collect::<Vec<_>>(), [b.id]);
    assert_eq!(
        view.pages.iter().map(|p| p.id).collect::<Vec<_>>(),
        [back.id]
    );

    // Removing for good, and removing what is already gone, both empty the trash.
    let out = driver.send(Input::PurgePage { page: b.id });
    assert_eq!(out.effects, [Effect::PurgePage { page: b.id }]);
    driver.send(Input::PagePurged {
        page: b.id,
        result: Err(rejected(ErrorCode::NotFound)),
    });
    assert!(
        driver
            .core
            .page_list(Some(conversation))
            .unwrap()
            .trash
            .is_empty()
    );
}

#[test]
fn a_failed_change_in_the_trash_is_said_on_the_list() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let conversation = world.space;
    let a = trashed(page(conversation, world.me.id, 1, "A"));
    driver.send(Input::TrashLoaded {
        space: Some(conversation),
        result: Ok(PageList {
            pages: vec![summary(&a)],
        }),
    });
    driver.send(Input::PagePurged {
        page: a.id,
        result: Err(rejected(ErrorCode::Forbidden)),
    });
    let view = driver.core.page_list(Some(conversation)).unwrap();
    assert!(view.error.is_some());
    assert_eq!(view.trash.len(), 1, "it is still there");
    driver.send(Input::PageRestored {
        page: a.id,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert_eq!(
        driver
            .core
            .page_list(Some(conversation))
            .unwrap()
            .trash
            .len(),
        1
    );
}

#[test]
fn moving_sends_the_page_at_its_revision_and_it_changes_channel_when_answered() {
    let (mut driver, world, page) = with_open_page();
    let to = world.second_space;
    let out = driver.send(Input::MovePage { to });
    let [(id, request)] = &moves(&out.effects)[..] else {
        panic!("expected one move, got {:?}", out.effects);
    };
    assert_eq!(*id, page.id);
    assert_eq!((request.base_revision, request.space_id), (3, to));
    assert_eq!(*driver.core.page_move(), MoveState::Moving);
    // One at a time.
    assert!(moves(&driver.send(Input::MovePage { to }).effects).is_empty());

    let moved = Page {
        space_id: to,
        revision: 4,
        ..page.clone()
    };
    driver.send(Input::PageMoved {
        page: page.id,
        operation: request.operation_id,
        result: Ok(moved),
    });
    assert_eq!(*driver.core.page_move(), MoveState::Idle);
    assert!(
        driver
            .core
            .page_list(Some(world.space))
            .unwrap()
            .pages
            .is_empty()
    );
    let there = driver.core.page_list(Some(to)).unwrap();
    assert_eq!(
        there.pages.iter().map(|p| p.id).collect::<Vec<_>>(),
        [page.id]
    );
    let open = driver.core.open_page().unwrap();
    assert_eq!(open.page.as_ref().unwrap().space_id, to);
    assert_eq!(open.page.as_ref().unwrap().revision, 4);
}

#[test]
fn a_move_is_refused_for_the_same_channel_and_for_unsaved_edits() {
    let (mut driver, world, _) = with_open_page();
    // The channel it is in.
    assert!(moves(&driver.send(Input::MovePage { to: world.space }).effects).is_empty());
    assert_eq!(*driver.core.page_move(), MoveState::Idle);
    // Unsaved edits: they would be lost, so it says so and sends nothing.
    driver.send(Input::EditPage {
        title: None,
        body: Some("changed".into()),
    });
    let out = driver.send(Input::MovePage {
        to: world.second_space,
    });
    assert!(moves(&out.effects).is_empty());
    assert!(matches!(*driver.core.page_move(), MoveState::Failed(_)));
    assert_eq!(driver.core.open_page().unwrap().body, "changed");
}

#[test]
fn a_move_of_unknown_outcome_is_sent_again_with_the_same_operation() {
    let (mut driver, world, page) = with_open_page();
    let to = world.second_space;
    let first = moves(&driver.send(Input::MovePage { to }).effects)[0].clone();
    for _ in 0..3 {
        let out = driver.send(Input::PageMoved {
            page: page.id,
            operation: first.1.operation_id,
            result: Err(RequestError::Unknown("timed out".into())),
        });
        assert_eq!(moves(&out.effects), std::slice::from_ref(&first));
    }
    let out = driver.send(Input::PageMoved {
        page: page.id,
        operation: first.1.operation_id,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert!(moves(&out.effects).is_empty());
    assert!(matches!(*driver.core.page_move(), MoveState::Failed(_)));
    // Trying again is a new operation.
    let again = moves(&driver.send(Input::MovePage { to }).effects)[0].clone();
    assert_ne!(again.1.operation_id, first.1.operation_id);
}

#[test]
fn a_stale_move_says_so_and_a_late_answer_for_a_closed_page_is_ignored() {
    let (mut driver, world, page) = with_open_page();
    let to = world.second_space;
    let request = moves(&driver.send(Input::MovePage { to }).effects)[0]
        .1
        .clone();
    driver.send(Input::PageMoved {
        page: page.id,
        operation: request.operation_id,
        result: Err(rejected(ErrorCode::StaleRevision)),
    });
    let MoveState::Failed(message) = driver.core.page_move() else {
        panic!("expected a refusal");
    };
    assert!(message.contains("changed"), "{message}");

    // Closing ends a move and its answer changes nothing.
    let request = moves(&driver.send(Input::MovePage { to }).effects)[0]
        .1
        .clone();
    driver.send(Input::ClosePage);
    assert_eq!(*driver.core.page_move(), MoveState::Idle);
    driver.send(Input::PageMoved {
        page: page.id,
        operation: request.operation_id,
        result: Ok(Page {
            space_id: to,
            ..page.clone()
        }),
    });
    assert!(
        driver
            .core
            .page_list(Some(to))
            .is_none_or(|v| v.pages.is_empty())
    );
}

#[test]
fn a_search_is_asked_for_each_new_text_and_a_late_answer_is_dropped() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let workspace = world.workspace.id;
    let out = driver.send(Input::SearchPages("lau".into()));
    assert_eq!(
        out.effects,
        [Effect::SearchPages {
            workspace,
            text: "lau".into()
        }]
    );
    assert_eq!(driver.core.page_search().unwrap().load, NotesLoad::Loading);
    // The same text again asks for nothing.
    assert!(
        driver
            .send(Input::SearchPages(" lau ".into()))
            .effects
            .is_empty()
    );

    let hit = page(world.space, world.me.id, 1, "Launch plan");
    driver.send(Input::PagesSearched {
        workspace,
        text: "lau".into(),
        result: Ok(PageSearchResponse {
            pages: vec![summary(&hit)],
        }),
    });
    let view = driver.core.page_search().unwrap();
    assert_eq!((&view.load, view.results.len()), (&NotesLoad::Ready, 1));

    // More text: what was found stays while the new answer is on its way.
    driver.send(Input::SearchPages("launch".into()));
    let view = driver.core.page_search().unwrap();
    assert_eq!((&view.load, view.results.len()), (&NotesLoad::Loading, 1));
    // An answer for the earlier text is dropped.
    driver.send(Input::PagesSearched {
        workspace,
        text: "lau".into(),
        result: Ok(PageSearchResponse { pages: vec![] }),
    });
    assert_eq!(driver.core.page_search().unwrap().results.len(), 1);
    driver.send(Input::PagesSearched {
        workspace,
        text: "launch".into(),
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert!(matches!(
        driver.core.page_search().unwrap().load,
        NotesLoad::Failed(_)
    ));

    // Blank text ends it, and an answer after that changes nothing.
    driver.send(Input::SearchPages("   ".into()));
    assert!(driver.core.page_search().is_none());
    driver.send(Input::PagesSearched {
        workspace,
        text: "launch".into(),
        result: Ok(PageSearchResponse {
            pages: vec![summary(&hit)],
        }),
    });
    assert!(driver.core.page_search().is_none());
    driver.send(Input::SearchPages("x".into()));
    driver.send(Input::ClearPageSearch);
    assert!(driver.core.page_search().is_none());
}

#[test]
fn signing_out_forgets_the_search_and_the_trash() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let conversation = world.space;
    driver.send(Input::SearchPages("x".into()));
    driver.send(Input::TrashLoaded {
        space: Some(conversation),
        result: Ok(PageList { pages: vec![] }),
    });
    driver.send(Input::SignOut);
    assert!(driver.core.page_search().is_none());
    assert!(driver.core.page_list(Some(conversation)).is_none());
}
