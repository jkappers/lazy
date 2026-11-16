//! Pages in the core (D55): lists by space (D56), creating and opening, editing and saving with
//! revisions, conflicts, saves of unknown outcome, and the trash.

mod common;

use common::{Driver, World};
use lazy_client_core::{Change, Effect, Input, PageLoad, RequestError, SaveState};
use lazy_domain::{PageId, SpaceId, Timestamp, UserId};
use lazy_protocol::{ApiError, ErrorCode, Page, PageList, PageSummary};

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_offset_date_time(
        time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(seconds),
    )
}

fn page(id: PageId, conversation: SpaceId, creator: UserId, revision: u32, body: &str) -> Page {
    Page {
        id,
        space_id: conversation,
        space_name: "General".into(),
        creator_id: creator,
        title: "Plan".into(),
        body: body.into(),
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
        trashed_at: None,
        can_edit: true,
        can_purge: true,
    }
}

fn rejected(code: ErrorCode) -> RequestError {
    RequestError::Rejected(ApiError {
        code,
        message: "no".into(),
    })
}

/// A ready session with one page open and loaded at revision 1.
fn with_open_page() -> (Driver, World, Page) {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let id = PageId::generate();
    let page = page(id, world.space, world.me.id, 1, "one");
    driver.send(Input::OpenPage { page: id });
    driver.send(Input::PageLoaded {
        page: id,
        result: Ok(page.clone()),
    });
    (driver, world, page)
}

fn saves(effects: &[Effect]) -> Vec<(PageId, lazy_protocol::UpdatePageRequest)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::SavePage { page, request } => Some((*page, request.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_channels_pages_are_asked_for_and_kept() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let out = driver.send(Input::LoadPages {
        space: Some(world.space),
    });
    assert_eq!(
        out.effects,
        [Effect::LoadPages {
            workspace: world.workspace.id,
            space: Some(world.space)
        }]
    );
    assert!(driver.core.page_list(Some(world.space)).is_none());

    let a = page(PageId::generate(), world.space, world.me.id, 1, "a");
    driver.send(Input::PagesLoaded {
        space: Some(world.space),
        result: Ok(PageList {
            pages: vec![summary(&a)],
        }),
    });
    let view = driver.core.page_list(Some(world.space)).unwrap();
    assert!(view.loaded && view.error.is_none());
    assert_eq!(view.pages, [summary(&a)]);
    assert!(driver.changes.contains(&Change::PagesChanged));

    driver.send(Input::PagesLoaded {
        space: Some(world.space),
        result: Err(RequestError::Unknown("timed out".into())),
    });
    let view = driver.core.page_list(Some(world.space)).unwrap();
    assert_eq!(view.pages.len(), 1, "a failure keeps what was shown");
    assert!(view.error.is_some());
}

#[test]
fn creating_a_page_opens_it_and_repeats_the_same_create_after_an_unknown_outcome() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let out = driver.send(Input::CreatePage {
        space: Some(world.space),
        title: "Plan".into(),
    });
    let [Effect::CreatePage { request, .. }] = &out.effects[..] else {
        panic!("expected one create, got {:?}", out.effects);
    };
    let request = request.clone();

    let out = driver.send(Input::PageCreated {
        page: request.page_id,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    let [Effect::CreatePage { request: again, .. }] = &out.effects[..] else {
        panic!("expected the same create again");
    };
    assert_eq!(*again, request, "the same page id");

    let created = page(request.page_id, world.space, world.me.id, 1, "");
    driver.send(Input::PageCreated {
        page: request.page_id,
        result: Ok(created.clone()),
    });
    let open = driver.core.open_page().unwrap();
    assert_eq!((open.id, &open.load), (created.id, &PageLoad::Ready));
    assert_eq!(
        driver
            .core
            .page_list(Some(world.space))
            .unwrap()
            .pages
            .len(),
        1
    );

    // An answer for a create that is no longer pending changes nothing.
    driver.send(Input::PageCreated {
        page: request.page_id,
        result: Ok(created),
    });
    assert_eq!(
        driver
            .core
            .page_list(Some(world.space))
            .unwrap()
            .pages
            .len(),
        1
    );
}

#[test]
fn a_rejected_create_is_shown_and_not_repeated() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let out = driver.send(Input::CreatePage {
        space: Some(world.space),
        title: String::new(),
    });
    let Effect::CreatePage { request, .. } = &out.effects[0] else {
        panic!()
    };
    let out = driver.send(Input::PageCreated {
        page: request.page_id,
        result: Err(rejected(ErrorCode::Forbidden)),
    });
    assert!(out.effects.is_empty());
    assert!(
        driver
            .core
            .page_list(Some(world.space))
            .unwrap()
            .error
            .is_some()
    );
    assert!(driver.core.open_page().is_none());
}

#[test]
fn opening_a_page_loads_it_and_a_failure_is_shown() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let id = PageId::generate();
    let out = driver.send(Input::OpenPage { page: id });
    assert_eq!(out.effects, [Effect::LoadPage { page: id }]);
    assert_eq!(driver.core.open_page().unwrap().load, PageLoad::Loading);
    // Opening what is already open asks again for nothing.
    assert!(driver.send(Input::OpenPage { page: id }).effects.is_empty());

    // Another page's late answer is dropped.
    driver.send(Input::PageLoaded {
        page: PageId::generate(),
        result: Ok(page(PageId::generate(), world.space, world.me.id, 1, "x")),
    });
    assert_eq!(driver.core.open_page().unwrap().load, PageLoad::Loading);

    driver.send(Input::PageLoaded {
        page: id,
        result: Err(rejected(ErrorCode::NotFound)),
    });
    assert!(matches!(
        driver.core.open_page().unwrap().load,
        PageLoad::Failed(_)
    ));
    driver.send(Input::ClosePage);
    assert!(driver.core.open_page().is_none());
}

#[test]
fn edits_are_unsaved_until_a_save_succeeds() {
    let (mut driver, world, page) = with_open_page();
    assert!(!driver.core.open_page().unwrap().has_unsaved());
    assert!(
        driver.send(Input::SavePage).effects.is_empty(),
        "nothing changed, nothing to send"
    );

    driver.send(Input::EditPage {
        title: None,
        body: Some("two".into()),
    });
    assert!(driver.core.open_page().unwrap().has_unsaved());

    let out = driver.send(Input::SavePage);
    let [(id, request)] = &saves(&out.effects)[..] else {
        panic!("expected one save")
    };
    assert_eq!(*id, page.id);
    assert_eq!(request.base_revision, 1);
    assert_eq!(request.body.as_deref(), Some("two"));
    assert_eq!(request.title.as_deref(), Some("Plan"));
    assert_eq!(driver.core.open_page().unwrap().save, SaveState::Saving);
    // One save at a time.
    assert!(driver.send(Input::SavePage).effects.is_empty());

    let saved = lazy_protocol::Page {
        body: "two".into(),
        ..self::page(page.id, world.space, world.me.id, 2, "two")
    };
    driver.send(Input::PageSaved {
        page: page.id,
        operation: request.operation_id,
        result: Ok(saved),
    });
    let open = driver.core.open_page().unwrap();
    assert_eq!(open.save, SaveState::Idle);
    assert!(!open.has_unsaved());
    assert_eq!(open.page.as_ref().unwrap().revision, 2);
    assert_eq!(
        driver.core.page_list(Some(world.space)).unwrap().pages[0].revision,
        2
    );
}

#[test]
fn edits_made_while_saving_are_kept_and_saved_next() {
    let (mut driver, world, page) = with_open_page();
    driver.send(Input::EditPage {
        title: None,
        body: Some("two".into()),
    });
    let out = driver.send(Input::SavePage);
    let request = saves(&out.effects)[0].1.clone();
    driver.send(Input::EditPage {
        title: None,
        body: Some("three".into()),
    });
    driver.send(Input::PageSaved {
        page: page.id,
        operation: request.operation_id,
        result: Ok(self::page(page.id, world.space, world.me.id, 2, "two")),
    });
    let open = driver.core.open_page().unwrap();
    assert_eq!(open.body, "three", "the newer edit is not overwritten");
    assert!(open.has_unsaved());

    let out = driver.send(Input::SavePage);
    let (_, next) = &saves(&out.effects)[0];
    assert_eq!(next.base_revision, 2);
    assert_eq!(next.body.as_deref(), Some("three"));
    assert_ne!(
        next.operation_id, request.operation_id,
        "a new save is a new operation"
    );
}

#[test]
fn a_save_of_unknown_outcome_is_sent_again_with_the_same_operation() {
    let (mut driver, _, page) = with_open_page();
    driver.send(Input::EditPage {
        title: None,
        body: Some("two".into()),
    });
    let first = saves(&driver.send(Input::SavePage).effects)[0].1.clone();
    for _ in 0..3 {
        let out = driver.send(Input::PageSaved {
            page: page.id,
            operation: first.operation_id,
            result: Err(RequestError::Unknown("timed out".into())),
        });
        assert_eq!(saves(&out.effects), [(page.id, first.clone())]);
        assert_eq!(driver.core.open_page().unwrap().save, SaveState::Saving);
    }
    // After the allowed resends, it stops and keeps the edits.
    let out = driver.send(Input::PageSaved {
        page: page.id,
        operation: first.operation_id,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert!(out.effects.is_empty());
    let open = driver.core.open_page().unwrap();
    assert!(matches!(open.save, SaveState::Failed(_)));
    assert_eq!(open.body, "two");
    // Saving again is a new save.
    let again = saves(&driver.send(Input::SavePage).effects)[0].1.clone();
    assert_ne!(again.operation_id, first.operation_id);
}

#[test]
fn a_stale_save_is_a_conflict_that_keeps_the_edits_until_reloaded() {
    let (mut driver, world, page) = with_open_page();
    driver.send(Input::EditPage {
        title: None,
        body: Some("mine".into()),
    });
    let request = saves(&driver.send(Input::SavePage).effects)[0].1.clone();
    driver.send(Input::PageSaved {
        page: page.id,
        operation: request.operation_id,
        result: Err(rejected(ErrorCode::StaleRevision)),
    });
    let open = driver.core.open_page().unwrap();
    assert_eq!(open.save, SaveState::Conflict);
    assert_eq!(open.body, "mine");
    assert!(
        driver.send(Input::SavePage).effects.is_empty(),
        "no save until the person reloads"
    );

    let out = driver.send(Input::ReloadPage);
    // The edits are let go of on disk too, then the current page is asked for.
    assert_eq!(
        out.effects,
        [
            Effect::PersistPageDrafts(Vec::new()),
            Effect::LoadPage { page: page.id }
        ]
    );
    driver.send(Input::PageLoaded {
        page: page.id,
        result: Ok(self::page(page.id, world.space, world.me.id, 5, "theirs")),
    });
    let open = driver.core.open_page().unwrap();
    assert_eq!(
        (open.body.as_str(), open.save.clone()),
        ("theirs", SaveState::Idle)
    );
    assert!(!open.has_unsaved());
}

#[test]
fn a_late_answer_for_a_closed_page_is_ignored() {
    let (mut driver, world, page) = with_open_page();
    driver.send(Input::EditPage {
        title: None,
        body: Some("two".into()),
    });
    let request = saves(&driver.send(Input::SavePage).effects)[0].1.clone();
    driver.send(Input::ClosePage);
    driver.send(Input::PageSaved {
        page: page.id,
        operation: request.operation_id,
        result: Ok(self::page(page.id, world.space, world.me.id, 2, "two")),
    });
    assert!(driver.core.open_page().is_none());
}

#[test]
fn trashing_removes_the_page_from_the_list_and_closes_it() {
    let (mut driver, world, page) = with_open_page();
    driver.send(Input::PagesLoaded {
        space: Some(world.space),
        result: Ok(PageList {
            pages: vec![summary(&page)],
        }),
    });
    let out = driver.send(Input::TrashPage { page: page.id });
    assert_eq!(out.effects, [Effect::TrashPage { page: page.id }]);
    let trashed = Page {
        trashed_at: Some(at(9_000)),
        ..page.clone()
    };
    driver.send(Input::PageTrashed {
        page: page.id,
        result: Ok(trashed),
    });
    assert!(
        driver
            .core
            .page_list(Some(world.space))
            .unwrap()
            .pages
            .is_empty()
    );
    assert!(driver.core.open_page().is_none());
}

#[test]
fn signing_out_forgets_pages() {
    let (mut driver, world, page) = with_open_page();
    driver.send(Input::PagesLoaded {
        space: Some(world.space),
        result: Ok(PageList {
            pages: vec![summary(&page)],
        }),
    });
    driver.send(Input::SignOut);
    assert!(driver.core.open_page().is_none());
    assert!(driver.core.page_list(Some(world.space)).is_none());
}

#[test]
fn closing_a_page_sends_edits_that_were_not_saved() {
    let (mut driver, _, page) = with_open_page();
    driver.send(Input::EditPage {
        title: Some("Renamed".into()),
        body: Some("two".into()),
    });
    let out = driver.send(Input::ClosePage);
    let [(id, request)] = &saves(&out.effects)[..] else {
        panic!("expected one save, got {:?}", out.effects);
    };
    assert_eq!(*id, page.id);
    assert_eq!(request.base_revision, 1);
    assert_eq!(request.title.as_deref(), Some("Renamed"));
    assert_eq!(request.body.as_deref(), Some("two"));
    assert!(driver.core.open_page().is_none());
    // The answer comes after the page is gone and changes nothing.
    let answered = driver.send(Input::PageSaved {
        page: page.id,
        operation: request.operation_id,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert!(
        answered.effects.is_empty(),
        "a closed page's save is not repeated"
    );
}

#[test]
fn closing_sends_nothing_when_there_is_nothing_to_send_or_it_would_be_refused() {
    // Nothing changed.
    let (mut driver, _, _) = with_open_page();
    assert!(driver.send(Input::ClosePage).effects.is_empty());

    // A save is already on its way: it carries what it carries.
    let (mut driver, _, _) = with_open_page();
    driver.send(Input::EditPage {
        title: None,
        body: Some("two".into()),
    });
    driver.send(Input::SavePage);
    driver.send(Input::EditPage {
        title: None,
        body: Some("three".into()),
    });
    assert!(saves(&driver.send(Input::ClosePage).effects).is_empty());

    // In conflict, the edits would be refused again.
    let (mut driver, _, page) = with_open_page();
    driver.send(Input::EditPage {
        title: None,
        body: Some("mine".into()),
    });
    let request = saves(&driver.send(Input::SavePage).effects)[0].1.clone();
    driver.send(Input::PageSaved {
        page: page.id,
        operation: request.operation_id,
        result: Err(rejected(ErrorCode::StaleRevision)),
    });
    assert!(saves(&driver.send(Input::ClosePage).effects).is_empty());
}

#[test]
fn trashing_a_page_with_unsaved_edits_does_not_send_them() {
    let (mut driver, _, page) = with_open_page();
    driver.send(Input::EditPage {
        title: None,
        body: Some("unsaved".into()),
    });
    driver.send(Input::TrashPage { page: page.id });
    let out = driver.send(Input::PageTrashed {
        page: page.id,
        result: Ok(Page {
            trashed_at: Some(at(9_000)),
            ..page
        }),
    });
    assert!(saves(&out.effects).is_empty());
    assert!(driver.core.open_page().is_none());
}
