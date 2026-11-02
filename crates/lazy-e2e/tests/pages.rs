//! Pages (D42) end to end: real clients, a real server, and real Postgres.

mod support;

use lazy_client_core::{Input, PageLoad, SaveState};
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
