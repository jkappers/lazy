//! Page history in the core (D55, task 8.4): the list of versions, choosing one to look at,
//! and restoring it.

mod common;

use common::{Driver, World};
use lazy_client_core::{
    Change, Effect, Input, RequestError, RestoreState, VersionPreview, VersionsLoad,
};
use lazy_domain::{OperationId, PageId, PageVersionId, SpaceId, Timestamp, UserId};
use lazy_protocol::{
    ApiError, ErrorCode, Page, PageVersion, PageVersionList, PageVersionReason, PageVersionSummary,
};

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

fn summary(page: PageId, user: UserId, revision: u32) -> PageVersionSummary {
    PageVersionSummary {
        id: PageVersionId::generate(),
        page_id: page,
        user_id: user,
        title: "Plan".into(),
        revision,
        reason: PageVersionReason::Autosave,
        created_at: at(500 + i64::from(revision)),
    }
}

fn rejected(code: ErrorCode) -> RequestError {
    RequestError::Rejected(ApiError {
        code,
        message: "no".into(),
    })
}

struct Setup {
    driver: Driver,
    world: World,
    page: Page,
    /// Newest first, as the server lists them.
    versions: Vec<PageVersionSummary>,
}

/// A ready session with a page open at revision 3 and its history showing.
fn with_history() -> Setup {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let id = PageId::generate();
    let page = page(id, world.space, world.me.id, 3, "current");
    driver.send(Input::OpenPage { page: id });
    driver.send(Input::PageLoaded {
        page: id,
        result: Ok(page.clone()),
    });
    let versions = vec![summary(id, world.me.id, 2), summary(id, world.other.id, 1)];
    let out = driver.send(Input::OpenVersions);
    assert_eq!(out.effects, [Effect::LoadVersions { page: id }]);
    driver.send(Input::VersionsLoaded {
        page: id,
        result: Ok(PageVersionList {
            versions: versions.clone(),
        }),
    });
    Setup {
        driver,
        world,
        page,
        versions,
    }
}

fn restores(effects: &[Effect]) -> Vec<(PageVersionId, lazy_protocol::RestorePageVersionRequest)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::RestoreVersion {
                version, request, ..
            } => Some((*version, request.clone())),
            _ => None,
        })
        .collect()
}

/// Chooses a version and answers with its text.
fn choose(setup: &mut Setup, index: usize, body: &str) -> PageVersionId {
    let chosen = setup.versions[index].clone();
    let out = setup
        .driver
        .send(Input::SelectVersion { version: chosen.id });
    assert_eq!(
        out.effects,
        [Effect::LoadVersion {
            page: setup.page.id,
            version: chosen.id
        }]
    );
    setup.driver.send(Input::VersionLoaded {
        page: setup.page.id,
        version: chosen.id,
        result: Ok(PageVersion {
            summary: chosen.clone(),
            body: body.into(),
        }),
    });
    chosen.id
}

#[test]
fn the_history_is_asked_for_once_and_listed_newest_first() {
    let mut setup = with_history();
    let view = setup.driver.core.page_versions().unwrap();
    assert_eq!(view.load, VersionsLoad::Ready);
    assert_eq!(view.versions, setup.versions);
    assert_eq!(
        (view.selected, &view.preview),
        (None, &VersionPreview::None)
    );
    assert!(setup.driver.changes.contains(&Change::VersionsChanged));
    // Opening it again asks for nothing.
    assert!(setup.driver.send(Input::OpenVersions).effects.is_empty());

    // A failure is shown, and the page is still there.
    let mut failed = with_history();
    failed.driver.send(Input::CloseVersions);
    failed.driver.send(Input::OpenVersions);
    failed.driver.send(Input::VersionsLoaded {
        page: failed.page.id,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert!(matches!(
        failed.driver.core.page_versions().unwrap().load,
        VersionsLoad::Failed(_)
    ));
    assert!(failed.driver.core.open_page().is_some());
}

#[test]
fn choosing_a_version_loads_its_text_and_a_late_answer_for_another_is_dropped() {
    let mut setup = with_history();
    let first = setup.versions[0].id;
    let second = setup.versions[1].id;
    setup.driver.send(Input::SelectVersion { version: first });
    assert_eq!(
        setup.driver.core.page_versions().unwrap().preview,
        VersionPreview::Loading(first)
    );
    // The person moves on before the first arrives.
    setup.driver.send(Input::SelectVersion { version: second });
    setup.driver.send(Input::VersionLoaded {
        page: setup.page.id,
        version: first,
        result: Ok(PageVersion {
            summary: setup.versions[0].clone(),
            body: "stale".into(),
        }),
    });
    assert_eq!(
        setup.driver.core.page_versions().unwrap().preview,
        VersionPreview::Loading(second),
        "the answer for the one no longer chosen changes nothing"
    );
    setup.driver.send(Input::VersionLoaded {
        page: setup.page.id,
        version: second,
        result: Ok(PageVersion {
            summary: setup.versions[1].clone(),
            body: "older".into(),
        }),
    });
    let VersionPreview::Ready(shown) = &setup.driver.core.page_versions().unwrap().preview else {
        panic!("expected the text");
    };
    assert_eq!(shown.body, "older");

    // An unknown version is ignored, and clearing goes back to the page.
    assert!(
        setup
            .driver
            .send(Input::SelectVersion {
                version: PageVersionId::generate()
            })
            .effects
            .is_empty()
    );
    setup.driver.send(Input::ClearVersion);
    let view = setup.driver.core.page_versions().unwrap();
    assert_eq!(
        (view.selected, &view.preview),
        (None, &VersionPreview::None)
    );
}

#[test]
fn restoring_sends_the_chosen_version_at_the_current_revision_and_replaces_the_page() {
    let mut setup = with_history();
    // Nothing to restore until a version is chosen and its text is here.
    assert!(setup.driver.send(Input::RestoreVersion).effects.is_empty());
    let chosen = setup.versions[0].id;
    setup.driver.send(Input::SelectVersion { version: chosen });
    assert!(
        setup.driver.send(Input::RestoreVersion).effects.is_empty(),
        "its text has not arrived"
    );
    choose(&mut setup, 0, "older words");

    let out = setup.driver.send(Input::RestoreVersion);
    let [(version, request)] = &restores(&out.effects)[..] else {
        panic!("expected one restore, got {:?}", out.effects);
    };
    assert_eq!(*version, chosen);
    assert_eq!(request.base_revision, 3);
    assert_eq!(
        setup.driver.core.page_versions().unwrap().restore,
        RestoreState::Restoring
    );
    // One at a time.
    assert!(setup.driver.send(Input::RestoreVersion).effects.is_empty());

    let restored = page(
        setup.page.id,
        setup.world.space,
        setup.world.me.id,
        4,
        "older words",
    );
    let out = setup.driver.send(Input::VersionRestored {
        page: setup.page.id,
        operation: request.operation_id,
        result: Ok(restored),
    });
    let open = setup.driver.core.open_page().unwrap();
    assert_eq!(open.body, "older words");
    assert_eq!(open.page.as_ref().unwrap().revision, 4);
    assert!(!open.has_unsaved());
    // The restore kept what it replaced, so the list is asked for again.
    assert_eq!(
        out.effects,
        [Effect::LoadVersions {
            page: setup.page.id
        }]
    );
    let view = setup.driver.core.page_versions().unwrap();
    assert_eq!(
        (view.selected, &view.preview, &view.restore),
        (None, &VersionPreview::None, &RestoreState::Idle)
    );
}

#[test]
fn a_restore_is_refused_while_the_page_has_unsaved_edits_or_a_save_in_flight() {
    let mut setup = with_history();
    choose(&mut setup, 0, "older");
    setup.driver.send(Input::EditPage {
        title: None,
        body: Some("mine, unsaved".into()),
    });
    let out = setup.driver.send(Input::RestoreVersion);
    assert!(restores(&out.effects).is_empty());
    assert!(matches!(
        setup.driver.core.page_versions().unwrap().restore,
        RestoreState::Failed(_)
    ));
    assert_eq!(
        setup.driver.core.open_page().unwrap().body,
        "mine, unsaved",
        "the edits are untouched"
    );

    // With a save on its way, the same.
    let mut saving = with_history();
    choose(&mut saving, 0, "older");
    saving.driver.send(Input::EditPage {
        title: None,
        body: Some("two".into()),
    });
    saving.driver.send(Input::SavePage);
    saving.driver.send(Input::PageSaved {
        page: saving.page.id,
        operation: OperationId::generate(), // not the one sent: still in flight
        result: Ok(page(
            saving.page.id,
            saving.world.space,
            saving.world.me.id,
            4,
            "two",
        )),
    });
    let out = saving.driver.send(Input::RestoreVersion);
    assert!(restores(&out.effects).is_empty());
}

#[test]
fn a_restore_of_unknown_outcome_is_sent_again_with_the_same_operation() {
    let mut setup = with_history();
    choose(&mut setup, 0, "older");
    let first = restores(&setup.driver.send(Input::RestoreVersion).effects)[0].clone();
    for _ in 0..3 {
        let out = setup.driver.send(Input::VersionRestored {
            page: setup.page.id,
            operation: first.1.operation_id,
            result: Err(RequestError::Unknown("timed out".into())),
        });
        assert_eq!(
            restores(&out.effects),
            std::slice::from_ref(&first),
            "the same request"
        );
    }
    let out = setup.driver.send(Input::VersionRestored {
        page: setup.page.id,
        operation: first.1.operation_id,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert!(restores(&out.effects).is_empty());
    let view = setup.driver.core.page_versions().unwrap();
    assert!(matches!(view.restore, RestoreState::Failed(_)));
    assert!(
        view.selected.is_some(),
        "the version stays chosen to try again"
    );
    // Trying again is a new operation.
    let again = restores(&setup.driver.send(Input::RestoreVersion).effects)[0].clone();
    assert_ne!(again.1.operation_id, first.1.operation_id);
}

#[test]
fn a_restore_of_a_changed_page_says_so_and_changes_nothing() {
    let mut setup = with_history();
    choose(&mut setup, 0, "older");
    let request = restores(&setup.driver.send(Input::RestoreVersion).effects)[0]
        .1
        .clone();
    setup.driver.send(Input::VersionRestored {
        page: setup.page.id,
        operation: request.operation_id,
        result: Err(rejected(ErrorCode::StaleRevision)),
    });
    let RestoreState::Failed(message) = &setup.driver.core.page_versions().unwrap().restore else {
        panic!("expected a refusal");
    };
    assert!(message.contains("changed"), "{message}");
    assert_eq!(setup.driver.core.open_page().unwrap().body, "current");
}

#[test]
fn the_history_ends_with_the_page_it_belongs_to() {
    // Closing the page.
    let mut setup = with_history();
    setup.driver.send(Input::ClosePage);
    assert!(setup.driver.core.page_versions().is_none());

    // Opening another page.
    let mut setup = with_history();
    setup.driver.send(Input::OpenPage {
        page: PageId::generate(),
    });
    assert!(setup.driver.core.page_versions().is_none());

    // Trashing it.
    let mut setup = with_history();
    setup.driver.send(Input::TrashPage {
        page: setup.page.id,
    });
    setup.driver.send(Input::PageTrashed {
        page: setup.page.id,
        result: Ok(Page {
            trashed_at: Some(at(9_000)),
            ..setup.page.clone()
        }),
    });
    assert!(setup.driver.core.page_versions().is_none());

    // Reloading shows the page again without the history of the old copy.
    let mut setup = with_history();
    setup.driver.send(Input::ReloadPage);
    assert!(setup.driver.core.page_versions().is_none());

    // An answer that arrives after it closed changes nothing.
    let mut setup = with_history();
    let chosen = setup.versions[0].clone();
    setup
        .driver
        .send(Input::SelectVersion { version: chosen.id });
    setup.driver.send(Input::CloseVersions);
    setup.driver.send(Input::VersionLoaded {
        page: setup.page.id,
        version: chosen.id,
        result: Ok(PageVersion {
            summary: chosen,
            body: "late".into(),
        }),
    });
    assert!(setup.driver.core.page_versions().is_none());
}
