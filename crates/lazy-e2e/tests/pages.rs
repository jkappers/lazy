//! Pages (D42) end to end: real clients, a real server, and real Postgres.

mod support;

use lazy_client_core::{Input, PageLoad, RestoreState, SaveState, VersionPreview, VersionsLoad};
use lazy_client_runtime::MemoryStorage;
use sqlx::PgPool;
use support::{Client, World};

fn start(world: &World, dir: &std::path::Path, name: &'static str) -> Client {
    Client::start(
        name,
        &world.server.base_url,
        &dir.join(name),
        MemoryStorage::new(),
    )
}

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn a_page_is_created_edited_and_seen_by_another_person(pool: PgPool) {
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let (alice, bob) = (
        start(&world, dir.path(), "alice"),
        start(&world, dir.path(), "bob"),
    );
    alice.register("alice").await;
    bob.register("bob").await;
    let channel = alice.read(|core| core.selected_conversation().expect("a channel"));

    alice.act(Input::CreatePage {
        conversation: channel,
        title: "Plan".into(),
    });
    alice
        .wait_until("the new page open", |core| {
            core.open_page()
                .is_some_and(|open| open.load == PageLoad::Ready)
        })
        .await;
    let id = alice.read(|core| core.open_page().unwrap().id);

    alice.act(Input::EditPage {
        title: None,
        body: Some("# Plan\n\nShip it.".into()),
    });
    alice.act(Input::SavePage);
    alice
        .wait_until("the save to settle", |core| {
            let open = core.open_page().unwrap();
            open.save == SaveState::Idle && !open.has_unsaved()
        })
        .await;
    assert_eq!(
        alice.read(|core| core.open_page().unwrap().page.as_ref().unwrap().revision),
        2
    );

    // Bob asks for the channel's pages and opens the page.
    bob.act(Input::LoadPages {
        conversation: channel,
    });
    bob.wait_until("the list", move |core| {
        core.page_list(channel)
            .is_some_and(|view| view.pages.iter().any(|p| p.id == id && p.revision == 2))
    })
    .await;
    bob.act(Input::OpenPage { page: id });
    bob.wait_until("the page", |core| {
        core.open_page()
            .is_some_and(|open| open.load == PageLoad::Ready)
    })
    .await;
    assert_eq!(
        bob.read(|core| core.open_page().unwrap().body.clone()),
        "# Plan\n\nShip it."
    );
    alice.stop().await;
    bob.stop().await;
}

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn a_save_from_a_stale_copy_is_a_conflict_and_reloading_recovers(pool: PgPool) {
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let (alice, bob) = (
        start(&world, dir.path(), "alice"),
        start(&world, dir.path(), "bob"),
    );
    alice.register("alice").await;
    bob.register("bob").await;
    let channel = alice.read(|core| core.selected_conversation().expect("a channel"));

    alice.act(Input::CreatePage {
        conversation: channel,
        title: "Shared".into(),
    });
    alice
        .wait_until("the page open", |core| core.open_page().is_some())
        .await;
    let id = alice.read(|core| core.open_page().unwrap().id);
    bob.act(Input::OpenPage { page: id });
    bob.wait_until("bob's copy", |core| {
        core.open_page()
            .is_some_and(|open| open.load == PageLoad::Ready)
    })
    .await;

    // Both start from revision 1. Alice saves first.
    alice.act(Input::EditPage {
        title: None,
        body: Some("alice's words".into()),
    });
    alice.act(Input::SavePage);
    alice
        .wait_until("alice saved", |core| {
            core.open_page()
                .is_some_and(|open| !open.has_unsaved() && open.save == SaveState::Idle)
        })
        .await;

    bob.act(Input::EditPage {
        title: None,
        body: Some("bob's words".into()),
    });
    bob.act(Input::SavePage);
    bob.wait_until("a conflict", |core| {
        core.open_page()
            .is_some_and(|open| open.save == SaveState::Conflict)
    })
    .await;
    assert_eq!(
        bob.read(|core| core.open_page().unwrap().body.clone()),
        "bob's words",
        "his edits are kept"
    );

    bob.act(Input::ReloadPage);
    bob.wait_until("the current page", |core| {
        core.open_page().is_some_and(|open| {
            open.load == PageLoad::Ready && open.body == "alice's words" && !open.has_unsaved()
        })
    })
    .await;
    alice.stop().await;
    bob.stop().await;
}

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn a_trashed_page_leaves_the_list(pool: PgPool) {
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let alice = start(&world, dir.path(), "alice");
    alice.register("alice").await;
    let channel = alice.read(|core| core.selected_conversation().expect("a channel"));
    alice.act(Input::CreatePage {
        conversation: channel,
        title: "Temp".into(),
    });
    alice
        .wait_until("the page open", |core| core.open_page().is_some())
        .await;
    let id = alice.read(|core| core.open_page().unwrap().id);

    alice.act(Input::TrashPage { page: id });
    alice
        .wait_until("the page gone", move |core| {
            core.open_page().is_none()
                && core
                    .page_list(channel)
                    .is_some_and(|view| view.pages.iter().all(|p| p.id != id))
        })
        .await;
    alice.stop().await;
}

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn an_earlier_version_can_be_looked_at_and_restored(pool: PgPool) {
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let alice = start(&world, dir.path(), "alice");
    alice.register("alice").await;
    let channel = alice.read(|core| core.selected_conversation().expect("a channel"));

    alice.act(Input::CreatePage {
        conversation: channel,
        title: "History".into(),
    });
    alice
        .wait_until("the page open", |core| core.open_page().is_some())
        .await;
    let id = alice.read(|core| core.open_page().unwrap().id);

    let save = |text: &'static str| {
        alice.act(Input::EditPage {
            title: None,
            body: Some(text.into()),
        });
        alice.act(Input::SavePage);
    };
    save("first words");
    alice
        .wait_until("the first save", |core| {
            core.open_page()
                .is_some_and(|open| !open.has_unsaved() && open.save == SaveState::Idle)
        })
        .await;
    // Make the version just kept old enough that the next edit keeps another.
    sqlx::query("UPDATE page_versions SET created_at = created_at - interval '10 minutes'")
        .execute(&world.pool)
        .await
        .unwrap();
    save("second words");
    alice
        .wait_until("the second save", |core| {
            core.open_page().is_some_and(|open| {
                !open.has_unsaved()
                    && open.save == SaveState::Idle
                    && open.page.as_ref().is_some_and(|p| p.revision == 3)
            })
        })
        .await;

    alice.act(Input::OpenVersions);
    alice
        .wait_until("the history", |core| {
            core.page_versions()
                .is_some_and(|view| view.load == VersionsLoad::Ready && view.versions.len() == 2)
        })
        .await;
    // Newest first: the page as it was before "second words" was "first words".
    let newest = alice.read(|core| core.page_versions().unwrap().versions[0].id);
    alice.act(Input::SelectVersion { version: newest });
    alice
        .wait_until("its text", |core| {
            matches!(
                &core.page_versions().unwrap().preview,
                VersionPreview::Ready(version) if version.body == "first words"
            )
        })
        .await;

    alice.act(Input::RestoreVersion);
    alice
        .wait_until("the restore", |core| {
            core.open_page().is_some_and(|open| {
                open.body == "first words"
                    && open.page.as_ref().is_some_and(|p| p.revision == 4)
                    && !open.has_unsaved()
            }) && core.page_versions().is_some_and(|view| {
                view.restore == RestoreState::Idle
                    && view.load == VersionsLoad::Ready
                    && view.versions.len() == 3
            })
        })
        .await;
    // What the restore replaced is in the history, so it can be undone.
    let kept = sqlx::query_scalar::<_, String>(
        "SELECT body FROM page_versions WHERE page_id = $1 AND reason = 'pre_restore'",
    )
    .bind(id.as_uuid())
    .fetch_one(&world.pool)
    .await
    .unwrap();
    assert_eq!(kept, "second words");
    alice.stop().await;
}
