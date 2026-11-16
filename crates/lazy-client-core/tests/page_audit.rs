//! The page audit log in the core (D55, task 8.8): offered to admins, read from the newest,
//! older entries by cursor, and answers for what is no longer asked for dropped.

mod common;

use common::{Driver, World};
use lazy_client_core::{Effect, Input, NotesLoad, RequestError};
use lazy_domain::{PageId, Timestamp, WorkspaceRole};
use lazy_protocol::{PageAuditAction, PageAuditEntry, PageAuditList};

fn entry(id: i64, world: &World) -> PageAuditEntry {
    PageAuditEntry {
        id,
        space_id: lazy_domain::SpaceId::generate(),
        space_name: "General".into(),
        page_id: Some(PageId::generate()),
        page_title: Some(format!("Page {id}")),
        actor_id: world.me.id,
        action: PageAuditAction::Updated,
        at: Timestamp::from_offset_date_time(
            time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(id),
        ),
    }
}

fn audit_asks(effects: &[Effect]) -> Vec<Option<i64>> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::LoadPageAudit { before, .. } => Some(*before),
            _ => None,
        })
        .collect()
}

#[test]
fn only_admins_are_offered_the_log() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    assert!(!driver.core.can_view_page_audit());
    let out = driver.send(Input::OpenPageAudit);
    assert!(audit_asks(&out.effects).is_empty());
    assert!(driver.core.page_audit().is_none());

    let mut world = World::new();
    world.role = WorkspaceRole::Admin;
    let driver = Driver::ready(&world);
    assert!(driver.core.can_view_page_audit());
}

#[test]
fn the_log_is_read_from_the_newest_then_older_by_cursor() {
    let mut world = World::new();
    world.role = WorkspaceRole::Admin;
    let mut driver = Driver::ready(&world);
    let workspace = world.workspace.id;

    let out = driver.send(Input::OpenPageAudit);
    assert_eq!(audit_asks(&out.effects), [None]);
    assert_eq!(driver.core.page_audit().unwrap().load, NotesLoad::Loading);
    // Opening again asks for nothing more.
    assert!(audit_asks(&driver.send(Input::OpenPageAudit).effects).is_empty());

    driver.send(Input::PageAuditLoaded {
        workspace,
        before: None,
        result: Ok(PageAuditList {
            entries: vec![entry(9, &world), entry(8, &world)],
            next: Some(8),
        }),
    });
    let view = driver.core.page_audit().unwrap();
    assert_eq!(
        (view.load.clone(), view.entries.len(), view.next),
        (NotesLoad::Ready, 2, Some(8))
    );

    // Older entries are asked for once while they are coming.
    let out = driver.send(Input::LoadMorePageAudit);
    assert_eq!(audit_asks(&out.effects), [Some(8)]);
    assert!(audit_asks(&driver.send(Input::LoadMorePageAudit).effects).is_empty());
    driver.send(Input::PageAuditLoaded {
        workspace,
        before: Some(8),
        result: Ok(PageAuditList {
            entries: vec![entry(7, &world)],
            next: None,
        }),
    });
    let view = driver.core.page_audit().unwrap();
    assert_eq!(
        (view.entries.len(), view.next, view.loading_more),
        (3, None, false)
    );
    // At the end there is nothing more to ask.
    assert!(audit_asks(&driver.send(Input::LoadMorePageAudit).effects).is_empty());

    driver.send(Input::ClosePageAudit);
    assert!(driver.core.page_audit().is_none());
}

#[test]
fn failures_are_shown_and_a_late_answer_changes_nothing() {
    let mut world = World::new();
    world.role = WorkspaceRole::Admin;
    let mut driver = Driver::ready(&world);
    let workspace = world.workspace.id;
    driver.send(Input::OpenPageAudit);
    driver.send(Input::PageAuditLoaded {
        workspace,
        before: None,
        result: Err(RequestError::Unknown("offline".into())),
    });
    assert!(matches!(
        driver.core.page_audit().unwrap().load,
        NotesLoad::Failed(_)
    ));

    // A failed read of older entries keeps the cursor, so it can be tried again.
    driver.send(Input::ClosePageAudit);
    driver.send(Input::OpenPageAudit);
    driver.send(Input::PageAuditLoaded {
        workspace,
        before: None,
        result: Ok(PageAuditList {
            entries: vec![entry(5, &world)],
            next: Some(5),
        }),
    });
    driver.send(Input::LoadMorePageAudit);
    driver.send(Input::PageAuditLoaded {
        workspace,
        before: Some(5),
        result: Err(RequestError::Unknown("offline".into())),
    });
    let view = driver.core.page_audit().unwrap();
    assert_eq!(
        (view.next, view.loading_more, view.entries.len()),
        (Some(5), false, 1)
    );
    assert_eq!(
        audit_asks(&driver.send(Input::LoadMorePageAudit).effects),
        [Some(5)]
    );

    // An answer after the log was closed is ignored.
    driver.send(Input::ClosePageAudit);
    driver.send(Input::PageAuditLoaded {
        workspace,
        before: Some(5),
        result: Ok(PageAuditList {
            entries: vec![entry(4, &world)],
            next: None,
        }),
    });
    assert!(driver.core.page_audit().is_none());
}
