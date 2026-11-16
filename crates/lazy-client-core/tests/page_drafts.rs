//! Unsaved page edits kept across a crash or a quit (D55, task 8.1): they are handed to the
//! runtime as they change, let go once saved, and come back when the page opens again, as a
//! conflict if the page moved on meanwhile.

mod common;

use common::{Driver, World};
use lazy_client_core::{
    Effect, Input, PageDraft, PageLoad, RequestError, SaveState, SessionPhase, StartupState,
};
use lazy_domain::{PageId, Timestamp};
use lazy_protocol::Page;

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_offset_date_time(
        time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(seconds),
    )
}

fn page(world: &World, id: PageId, title: &str, body: &str, revision: u32) -> Page {
    Page {
        id,
        conversation_id: world.channel.id,
        creator_id: world.me.id,
        title: title.into(),
        body: body.into(),
        revision,
        created_at: at(1),
        updated_at: at(1),
        trashed_at: None,
    }
}

fn started_with(world: &World, drafts: Vec<PageDraft>) -> Driver {
    let mut driver = Driver::new();
    driver.send(Input::Started(StartupState {
        session_restored: true,
        page_drafts: drafts,
        ..Default::default()
    }));
    driver.send(Input::BootstrapLoaded(Box::new(world.bootstrap())));
    assert_eq!(driver.core.phase(), &SessionPhase::Ready);
    driver
}

fn persisted(effects: &[Effect]) -> Vec<Vec<PageDraft>> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::PersistPageDrafts(drafts) => Some(drafts.clone()),
            _ => None,
        })
        .collect()
}

fn open(driver: &mut Driver, page: &Page) {
    driver.send(Input::OpenPage { page: page.id });
    driver.send(Input::PageLoaded {
        page: page.id,
        result: Ok(page.clone()),
    });
}

#[test]
fn edits_are_kept_as_they_change_and_let_go_once_saved() {
    let world = World::new();
    let mut driver = started_with(&world, Vec::new());
    let saved = page(&world, PageId::generate(), "Plan", "one", 3);
    open(&mut driver, &saved);

    let out = driver.send(Input::EditPage {
        title: None,
        body: Some("one two".into()),
    });
    let kept = persisted(&out.effects);
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (
            kept[0].len(),
            kept[0][0].base_revision,
            kept[0][0].body.as_str()
        ),
        (1, 3, "one two")
    );
    // The same edit again, or an input that changes nothing about the page, writes nothing.
    assert!(persisted(&driver.send(Input::Clock(at(5))).effects).is_empty());

    // Saved: the draft goes.
    let out = driver.send(Input::SavePage);
    let operation = out
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::SavePage { request, .. } => Some(request.operation_id),
            _ => None,
        })
        .expect("a save");
    let mut after = saved.clone();
    after.body = "one two".into();
    after.revision = 4;
    let out = driver.send(Input::PageSaved {
        page: saved.id,
        operation,
        result: Ok(after),
    });
    assert_eq!(persisted(&out.effects), [Vec::<PageDraft>::new()]);

    // Putting the text back to what the server has also lets go of it.
    driver.send(Input::EditPage {
        title: None,
        body: Some("changed".into()),
    });
    let out = driver.send(Input::EditPage {
        title: None,
        body: Some("one two".into()),
    });
    assert_eq!(persisted(&out.effects), [Vec::<PageDraft>::new()]);
}

#[test]
fn kept_edits_come_back_on_the_same_revision_as_unsaved_edits() {
    let world = World::new();
    let id = PageId::generate();
    let draft = PageDraft {
        page: id,
        conversation: world.channel.id,
        base_revision: 3,
        title: "Plan v2".into(),
        body: "my unsaved words".into(),
    };
    let mut driver = started_with(&world, vec![draft]);
    open(&mut driver, &page(&world, id, "Plan", "one", 3));
    let open_page = driver.core.open_page().unwrap();
    assert_eq!(open_page.load, PageLoad::Ready);
    assert_eq!(
        (
            open_page.title.as_str(),
            open_page.body.as_str(),
            &open_page.save
        ),
        ("Plan v2", "my unsaved words", &SaveState::Idle)
    );
    assert!(open_page.has_unsaved());
    // They are still kept (nothing was written again, since nothing changed).
    assert!(persisted(&driver.send(Input::Clock(at(9))).effects).is_empty());
}

#[test]
fn kept_edits_over_a_page_that_moved_on_come_back_as_a_conflict_and_stay_one() {
    let world = World::new();
    let id = PageId::generate();
    let draft = PageDraft {
        page: id,
        conversation: world.channel.id,
        base_revision: 3,
        title: "Plan".into(),
        body: "my unsaved words".into(),
    };
    let mut driver = started_with(&world, vec![draft.clone()]);
    open(&mut driver, &page(&world, id, "Plan", "theirs", 5));
    let open_page = driver.core.open_page().unwrap();
    assert_eq!(open_page.save, SaveState::Conflict);
    assert_eq!(
        open_page.body, "my unsaved words",
        "the edits are not thrown away"
    );
    // Nothing is sent over their changes.
    let out = driver.send(Input::SavePage);
    assert!(
        out.effects
            .iter()
            .all(|e| !matches!(e, Effect::SavePage { .. }))
    );
    // Another keystroke keeps the revision the edits started from, so another start is still a
    // conflict.
    let out = driver.send(Input::EditPage {
        title: None,
        body: Some("my unsaved words, more".into()),
    });
    let kept = persisted(&out.effects);
    assert_eq!(kept[0][0].base_revision, 3);

    // Reloading is the person choosing theirs: the draft goes.
    let out = driver.send(Input::ReloadPage);
    assert_eq!(persisted(&out.effects), [Vec::<PageDraft>::new()]);
}

#[test]
fn kept_edits_equal_to_the_page_are_dropped_and_other_pages_are_left_alone() {
    let world = World::new();
    let (a, b) = (PageId::generate(), PageId::generate());
    let draft = |page, body: &str| PageDraft {
        page,
        conversation: world.channel.id,
        base_revision: 1,
        title: "T".into(),
        body: body.into(),
    };
    let mut driver = started_with(&world, vec![draft(a, "same"), draft(b, "other")]);
    driver.send(Input::OpenPage { page: a });
    let out = driver.send(Input::PageLoaded {
        page: a,
        result: Ok(page(&world, a, "T", "same", 1)),
    });
    let kept = persisted(&out.effects);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].len(), 1);
    assert_eq!(kept[0][0].page, b);
    assert!(!driver.core.open_page().unwrap().has_unsaved());
}

#[test]
fn a_page_closed_with_edits_keeps_them_until_the_send_that_carries_them_lands() {
    let world = World::new();
    let mut driver = started_with(&world, Vec::new());
    let saved = page(&world, PageId::generate(), "Plan", "one", 1);
    open(&mut driver, &saved);
    driver.send(Input::EditPage {
        title: None,
        body: Some("one more".into()),
    });
    let out = driver.send(Input::ClosePage);
    let operation = out
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::SavePage { request, .. } => Some(request.operation_id),
            _ => None,
        })
        .expect("the edits are sent on close");
    // Closing does not let go of them.
    assert!(persisted(&out.effects).iter().all(|d| !d.is_empty()));

    // The send fails: the draft stays for next time.
    let out = driver.send(Input::PageSaved {
        page: saved.id,
        operation,
        result: Err(RequestError::Unknown("offline".into())),
    });
    assert!(persisted(&out.effects).is_empty());

    // Sent again, landing: it goes.
    let mut after = saved.clone();
    after.body = "one more".into();
    after.revision = 2;
    let out = driver.send(Input::PageSaved {
        page: saved.id,
        operation,
        result: Ok(after),
    });
    assert_eq!(persisted(&out.effects), [Vec::<PageDraft>::new()]);
}
