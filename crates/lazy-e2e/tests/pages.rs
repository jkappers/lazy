//! Pages (D55) in spaces (D56) end to end: real clients, a real server, and real Postgres.

mod support;

use lazy_client_core::{
    FileBytes, FileSource, Input, MoveState, NotesLoad, PageLoad, PageUploadState, RestoreState,
    SaveState, VersionPreview, VersionsLoad,
};
use lazy_client_runtime::MemoryStorage;
use sqlx::PgPool;
use support::{Client, World};

/// Makes an open space (everyone in the workspace reads and writes it) and returns its id.
async fn open_space(client: &Client, name: &str) -> lazy_domain::SpaceId {
    client.act(Input::LoadSpaces);
    client.act(Input::CreateSpace {
        name: name.into(),
        visibility: lazy_domain::SpaceVisibility::Open,
    });
    let wanted = name.to_owned();
    client
        .wait_until("the space made", move |core| {
            core.spaces().creating.is_none()
                && core
                    .spaces()
                    .spaces
                    .iter()
                    .any(|space| space.name == wanted)
        })
        .await;
    let wanted = name.to_owned();
    client.read(move |core| {
        core.spaces()
            .spaces
            .iter()
            .find(|space| space.name == wanted)
            .map(|space| space.id)
            .unwrap()
    })
}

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
    let channel = open_space(&alice, "General").await;

    alice.act(Input::CreatePage {
        space: Some(channel),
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

    // Bob asks for the space's pages and opens the page.
    bob.act(Input::LoadPages {
        space: Some(channel),
    });
    bob.wait_until("the list", move |core| {
        core.page_list(Some(channel))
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
    let channel = open_space(&alice, "General").await;

    alice.act(Input::CreatePage {
        space: Some(channel),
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
    let channel = open_space(&alice, "General").await;
    alice.act(Input::CreatePage {
        space: Some(channel),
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
                    .page_list(Some(channel))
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
    let channel = open_space(&alice, "General").await;

    alice.act(Input::CreatePage {
        space: Some(channel),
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

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn a_note_assigned_to_someone_reaches_their_inbox_and_can_be_answered_and_finished(
    pool: PgPool,
) {
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let (alice, bob) = (
        start(&world, dir.path(), "alice"),
        start(&world, dir.path(), "bob"),
    );
    alice.register("alice").await;
    bob.register("bob").await;
    let channel = open_space(&alice, "General").await;
    let workspace = alice.read(|core| core.active_workspace().expect("a workspace"));
    let bob_id = bob.read(|core| core.me().unwrap().id);

    alice.act(Input::CreatePage {
        space: Some(channel),
        title: "Plan".into(),
    });
    alice
        .wait_until("the page open and its notes", |core| {
            core.open_page().is_some()
                && core
                    .page_notes()
                    .is_some_and(|view| view.load == NotesLoad::Ready)
        })
        .await;
    let page = alice.read(|core| core.open_page().unwrap().id);

    alice.act(Input::AddNote {
        quote: "Ship it".into(),
        from: 9,
        to: 16,
        body: "Is this the right date?".into(),
        assignee: Some(bob_id),
    });
    alice
        .wait_until("the note", |core| {
            core.page_notes().is_some_and(|view| view.notes.len() == 1)
        })
        .await;
    let note = alice.read(|core| core.page_notes().unwrap().notes[0].id);

    // Bob's inbox has it, and the count says one.
    bob.act(Input::OpenNoteInbox);
    bob.wait_until("the inbox", move |core| {
        core.note_inbox()
            .is_some_and(|view| view.load == NotesLoad::Ready && view.items.len() == 1)
            && core.open_note_count(workspace) == 1
    })
    .await;
    let item = bob.read(|core| core.note_inbox().unwrap().items[0].clone());
    assert_eq!(
        (item.page_title.as_str(), item.note.body.as_str()),
        ("Plan", "Is this the right date?")
    );
    assert_eq!(item.space_id, channel);

    // Bob opens the page, sees the note, answers it, and finishes it.
    bob.act(Input::OpenPage { page });
    bob.wait_until("the page and its notes", |core| {
        core.page_notes()
            .is_some_and(|view| view.load == NotesLoad::Ready && view.notes.len() == 1)
    })
    .await;
    bob.act(Input::AnswerNote {
        note,
        body: "Yes, Friday.".into(),
    });
    bob.wait_until("the reply", |core| {
        core.page_notes()
            .is_some_and(|view| view.notes.first().is_some_and(|n| n.replies.len() == 1))
    })
    .await;
    bob.act(Input::FinishNote { note, done: true });
    bob.wait_until("the note done and the count down", move |core| {
        core.page_notes()
            .is_some_and(|view| view.notes.first().is_some_and(|n| n.completed_at.is_some()))
            && core.open_note_count(workspace) == 0
    })
    .await;

    // Alice asks again and sees the reply and who finished it.
    alice.act(Input::LoadNotes);
    alice
        .wait_until("bob's work", move |core| {
            core.page_notes().is_some_and(|view| {
                view.notes
                    .first()
                    .is_some_and(|n| n.replies.len() == 1 && n.resolved_by == Some(bob_id))
            })
        })
        .await;

    // Bob's finished list has it.
    bob.act(Input::ShowDoneNotes(true));
    bob.wait_until("the finished list", |core| {
        core.note_inbox()
            .is_some_and(|view| view.done && view.items.len() == 1)
    })
    .await;
    alice.stop().await;
    bob.stop().await;
}

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn the_trash_restores_and_purges_a_page_moves_and_is_found(pool: PgPool) {
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let alice = start(&world, dir.path(), "alice");
    alice.register("alice").await;
    let general = open_space(&alice, "General").await;
    let workspace = alice.read(|core| core.active_workspace().expect("a workspace"));

    // Make a page with some words, and wait for its save.
    alice.act(Input::CreatePage {
        space: Some(general),
        title: "Launch plan".into(),
    });
    alice
        .wait_until("the page open", |core| core.open_page().is_some())
        .await;
    let id = alice.read(|core| core.open_page().unwrap().id);
    alice.act(Input::EditPage {
        title: None,
        body: Some("The rollout steps".into()),
    });
    alice.act(Input::SavePage);
    alice
        .wait_until("the save", |core| {
            core.open_page()
                .is_some_and(|open| !open.has_unsaved() && open.save == SaveState::Idle)
        })
        .await;

    // Found by a word of its body.
    alice.act(Input::SearchPages("rollout".into()));
    alice
        .wait_until("the search", move |core| {
            core.page_search().is_some_and(|view| {
                view.load == NotesLoad::Ready && view.results.iter().any(|p| p.id == id)
            })
        })
        .await;

    // Moved to a space the person makes.
    let design = open_space(&alice, "Design").await;
    alice.act(Input::MovePage { to: design });
    alice
        .wait_until("the move", move |core| {
            core.open_page()
                .is_some_and(|open| open.page.as_ref().is_some_and(|p| p.space_id == design))
                && *core.page_move() == MoveState::Idle
        })
        .await;

    // Trashed, listed in the trash, restored, then trashed again and removed for good.
    alice.act(Input::TrashPage { page: id });
    alice
        .wait_until("the trash", |core| core.open_page().is_none())
        .await;
    alice.act(Input::LoadTrash {
        space: Some(design),
    });
    alice
        .wait_until("the trash list", move |core| {
            core.page_list(Some(design))
                .is_some_and(|view| view.trash.iter().any(|p| p.id == id))
        })
        .await;
    alice.act(Input::RestorePage { page: id });
    alice
        .wait_until("the restore", move |core| {
            core.page_list(Some(design)).is_some_and(|view| {
                view.trash.iter().all(|p| p.id != id) && view.pages.iter().any(|p| p.id == id)
            })
        })
        .await;
    alice.act(Input::TrashPage { page: id });
    alice
        .wait_until("the page trashed again", move |core| {
            core.page_list(Some(design))
                .is_some_and(|view| view.pages.iter().all(|p| p.id != id))
        })
        .await;
    alice.act(Input::LoadTrash {
        space: Some(design),
    });
    alice
        .wait_until("the trash again", move |core| {
            core.page_list(Some(design))
                .is_some_and(|view| view.trash.iter().any(|p| p.id == id))
        })
        .await;
    alice.act(Input::PurgePage { page: id });
    alice
        .wait_until("the purge", move |core| {
            core.page_list(Some(design))
                .is_some_and(|view| view.trash.iter().all(|p| p.id != id))
        })
        .await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM pages WHERE id = $1")
        .bind(id.as_uuid())
        .fetch_one(&world.pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    let _ = workspace;
    alice.stop().await;
}

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn a_file_is_added_to_a_page_listed_in_the_library_seen_by_another_and_removed(pool: PgPool) {
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let (alice, bob) = (
        start(&world, dir.path(), "alice"),
        start(&world, dir.path(), "bob"),
    );
    alice.register("alice").await;
    bob.register("bob").await;
    let channel = open_space(&alice, "General").await;
    alice.act(Input::CreatePage {
        space: Some(channel),
        title: "Docs".into(),
    });
    alice
        .wait_until("the page open", |core| core.open_page().is_some())
        .await;

    // One file from disk, one from pasted bytes.
    let path = dir.path().join("report.txt");
    std::fs::write(&path, b"quarterly numbers").unwrap();
    alice.act(Input::AttachFile {
        name: "report.txt".into(),
        source: FileSource::Path(path),
    });
    alice.act(Input::AttachFile {
        name: "pasted.png".into(),
        source: FileSource::Bytes(FileBytes::new(b"not really a png".to_vec())),
    });
    alice
        .wait_until("both uploads settled", |core| {
            let uploads = core.page_uploads();
            uploads.len() == 2
                && uploads
                    .iter()
                    .all(|u| !matches!(u.state, PageUploadState::Uploading))
        })
        .await;
    let uploads: Vec<_> = alice.read(|core| core.page_uploads().to_vec());
    // Both are stored: the server decides what a file is from its bytes, so the "png" that is not a
    // picture is kept as plain data rather than refused.
    let stored_of = |name: &str| match &uploads.iter().find(|u| u.name == name).unwrap().state {
        PageUploadState::Done(stored) => stored.clone(),
        other => panic!("{name}: {other:?}"),
    };
    let stored = stored_of("report.txt");
    assert_eq!((stored.name.as_str(), stored.size), ("report.txt", 17));
    assert_eq!(stored.media_type, "text/plain");
    assert_eq!(
        stored_of("pasted.png").media_type,
        "application/octet-stream"
    );
    let id = stored.id;

    // Bob sees it in the library, searches it by name, and cannot find what is not there.
    bob.act(Input::OpenFiles);
    bob.wait_until("the library", move |core| {
        core.page_files().is_some_and(|view| {
            view.load == NotesLoad::Ready && view.files.iter().any(|f| f.attachment.id == id)
        })
    })
    .await;
    bob.act(Input::SearchFiles {
        query: "REPORT".into(),
        kind: lazy_protocol::PageFileKind::Document,
    });
    bob.wait_until("the document search", move |core| {
        core.page_files().is_some_and(|view| {
            view.load == NotesLoad::Ready
                && view.files.len() == 1
                && view.files[0].attachment.id == id
        })
    })
    .await;
    bob.act(Input::SearchFiles {
        query: "report".into(),
        kind: lazy_protocol::PageFileKind::Image,
    });
    bob.wait_until("no pictures", |core| {
        core.page_files()
            .is_some_and(|view| view.load == NotesLoad::Ready && view.files.is_empty())
    })
    .await;

    // Alice removes it, and it is gone from the library and the store.
    alice.act(Input::OpenFiles);
    alice
        .wait_until("alice's library", move |core| {
            core.page_files()
                .is_some_and(|view| view.files.iter().any(|f| f.attachment.id == id))
        })
        .await;
    alice.act(Input::DeletePageFile(id));
    alice
        .wait_until("the removal", move |core| {
            core.page_files()
                .is_some_and(|view| view.files.iter().all(|f| f.attachment.id != id))
        })
        .await;
    let live: i64 =
        sqlx::query_scalar("SELECT count(*) FROM attachments WHERE id = $1 AND deleted_at IS NULL")
            .bind(id.as_uuid())
            .fetch_one(&world.pool)
            .await
            .unwrap();
    assert_eq!(live, 0);
    alice.stop().await;
    bob.stop().await;
}

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn the_owner_reads_what_happened_to_pages_and_a_member_is_not_offered_it(pool: PgPool) {
    use lazy_protocol::PageAuditAction;
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let (alice, bob) = (
        start(&world, dir.path(), "alice"),
        start(&world, dir.path(), "bob"),
    );
    alice.register("alice").await;
    bob.register("bob").await;
    let channel = open_space(&alice, "General").await;

    alice.act(Input::CreatePage {
        space: Some(channel),
        title: "Plan".into(),
    });
    alice
        .wait_until("the new page open", |core| {
            core.open_page()
                .is_some_and(|open| open.load == PageLoad::Ready)
        })
        .await;
    alice.act(Input::EditPage {
        title: None,
        body: Some("text".into()),
    });
    alice.act(Input::SavePage);
    alice
        .wait_until("the save to settle", |core| {
            let open = core.open_page().unwrap();
            open.save == SaveState::Idle && !open.has_unsaved()
        })
        .await;

    alice.act(Input::OpenPageAudit);
    alice
        .wait_until("the log", |core| {
            core.page_audit()
                .is_some_and(|view| view.load == NotesLoad::Ready && view.entries.len() >= 2)
        })
        .await;
    let actions = alice.read(|core| {
        core.page_audit()
            .unwrap()
            .entries
            .iter()
            // The space's own entry (made) is not about the page.
            .filter(|entry| entry.page_id.is_some())
            .map(|entry| entry.action)
            .collect::<Vec<_>>()
    });
    assert_eq!(
        actions,
        [PageAuditAction::Updated, PageAuditAction::Created]
    );

    // A member is not offered it, and asking does nothing.
    assert!(!bob.read(|core| core.can_view_page_audit()));
    bob.act(Input::OpenPageAudit);
    assert!(bob.read(|core| core.page_audit().is_none()));
}

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn unsaved_edits_survive_a_quit_and_meet_a_page_that_changed_meanwhile_as_a_conflict(
    pool: PgPool,
) {
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemoryStorage::new();
    let profile = dir.path().join("alice");
    let alice = Client::start("alice", &world.server.base_url, &profile, secrets.clone());
    let bob = start(&world, dir.path(), "bob");
    alice.register("alice").await;
    bob.register("bob").await;
    let channel = open_space(&alice, "General").await;

    alice.act(Input::CreatePage {
        space: Some(channel),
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
        body: Some("typed and never saved".into()),
    });
    // The app is quit with the edits unsaved and the page still open.
    alice.stop().await;

    // Opened again, the words are back as unsaved edits, over the same revision.
    let alice = Client::start("alice", &world.server.base_url, &profile, secrets.clone());
    alice.wait_until_ready().await;
    alice.act(Input::OpenPage { page: id });
    alice
        .wait_until("the page", |core| {
            core.open_page()
                .is_some_and(|open| open.load == PageLoad::Ready)
        })
        .await;
    let (body, unsaved, save) = alice.read(|core| {
        let open = core.open_page().unwrap();
        (open.body.clone(), open.has_unsaved(), open.save.clone())
    });
    assert_eq!(
        (body.as_str(), unsaved, save),
        ("typed and never saved", true, SaveState::Idle)
    );
    alice.stop().await;

    // While alice is away bob changes the page. Her words are not lost, and do not overwrite his.
    bob.act(Input::OpenPage { page: id });
    bob.wait_until("the page", |core| {
        core.open_page()
            .is_some_and(|open| open.load == PageLoad::Ready)
    })
    .await;
    bob.act(Input::EditPage {
        title: None,
        body: Some("bob was here".into()),
    });
    bob.act(Input::SavePage);
    bob.wait_until("bob's save", |core| {
        let open = core.open_page().unwrap();
        open.save == SaveState::Idle && !open.has_unsaved()
    })
    .await;

    let alice = Client::start("alice", &world.server.base_url, &profile, secrets);
    alice.wait_until_ready().await;
    alice.act(Input::OpenPage { page: id });
    alice
        .wait_until("the page", |core| {
            core.open_page()
                .is_some_and(|open| open.load == PageLoad::Ready)
        })
        .await;
    let (body, save, theirs) = alice.read(|core| {
        let open = core.open_page().unwrap();
        (
            open.body.clone(),
            open.save.clone(),
            open.page.as_ref().unwrap().body.clone(),
        )
    });
    assert_eq!(body, "typed and never saved");
    assert_eq!(save, SaveState::Conflict);
    assert_eq!(theirs, "bob was here");
    alice.stop().await;
}

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn unsaved_edits_are_on_disk_after_the_save_delay_without_a_clean_quit(pool: PgPool) {
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemoryStorage::new();
    let profile = dir.path().join("alice");
    let alice = Client::start("alice", &world.server.base_url, &profile, secrets.clone());
    alice.register("alice").await;
    let channel = open_space(&alice, "General").await;
    alice.act(Input::CreatePage {
        space: Some(channel),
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
        body: Some("typed before the process died".into()),
    });
    // Longer than the save delay, then the process goes with no chance to flush: the runtime is
    // dropped, never shut down.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    drop(alice);

    let alice = Client::start("alice", &world.server.base_url, &profile, secrets);
    alice.wait_until_ready().await;
    alice.act(Input::OpenPage { page: id });
    alice
        .wait_until("the page", |core| {
            core.open_page()
                .is_some_and(|open| open.load == PageLoad::Ready)
        })
        .await;
    assert_eq!(
        alice.read(|core| core.open_page().unwrap().body.clone()),
        "typed before the process died"
    );
    alice.stop().await;
}

#[sqlx::test(migrations = "../lazy-server/migrations")]
async fn a_private_space_is_read_by_its_members_and_written_by_its_editors(pool: PgPool) {
    let world = World::start(pool).await;
    let dir = tempfile::tempdir().unwrap();
    let (alice, bob, carol, dave) = (
        start(&world, dir.path(), "alice"),
        start(&world, dir.path(), "bob"),
        start(&world, dir.path(), "carol"),
        start(&world, dir.path(), "dave"),
    );
    alice.register("alice").await;
    bob.register("bob").await;
    carol.register("carol").await;
    dave.register("dave").await;
    let bob_id = bob.read(|core| core.me().unwrap().id);
    let carol_id = carol.read(|core| core.me().unwrap().id);

    // Alice makes a private space, adds bob as an editor and carol as a viewer.
    alice.act(Input::LoadSpaces);
    alice.act(Input::CreateSpace {
        name: "Leads".into(),
        visibility: lazy_domain::SpaceVisibility::Private,
    });
    alice
        .wait_until("the space shown", |core| {
            core.open_space().is_some_and(|open| open.detail.is_some())
        })
        .await;
    let space = alice.read(|core| core.open_space().unwrap().id);
    for (user, role) in [
        (bob_id, lazy_domain::SpaceRole::Editor),
        (carol_id, lazy_domain::SpaceRole::Viewer),
    ] {
        alice.act(Input::SetSpaceMember {
            space,
            user,
            role: Some(role),
        });
        alice
            .wait_until("the member set", move |core| {
                core.open_space().is_some_and(|open| {
                    !open.busy
                        && open
                            .detail
                            .as_ref()
                            .is_some_and(|d| d.members.iter().any(|m| m.user_id == user))
                })
            })
            .await;
    }
    alice.act(Input::CreatePage {
        space: Some(space),
        title: "Plan".into(),
    });
    alice
        .wait_until("the page open", |core| {
            core.open_page()
                .is_some_and(|open| open.load == PageLoad::Ready)
        })
        .await;
    let id = alice.read(|core| core.open_page().unwrap().id);

    // Bob, an editor, sees the space and saves the page.
    bob.act(Input::LoadSpaces);
    bob.wait_until("bob sees the space", move |core| {
        core.spaces().get(space).is_some_and(|s| s.can_edit)
    })
    .await;
    bob.act(Input::OpenPage { page: id });
    bob.wait_until("bob's copy", |core| {
        core.open_page()
            .is_some_and(|open| open.load == PageLoad::Ready)
    })
    .await;
    bob.act(Input::EditPage {
        title: None,
        body: Some("bob's words".into()),
    });
    bob.act(Input::SavePage);
    bob.wait_until("bob saved", |core| {
        core.open_page()
            .is_some_and(|open| open.save == SaveState::Idle && !open.has_unsaved())
    })
    .await;

    // Carol, a viewer, reads it but her save is refused.
    carol.act(Input::OpenPage { page: id });
    carol
        .wait_until("carol's copy", |core| {
            core.open_page().is_some_and(|open| {
                open.load == PageLoad::Ready && open.page.as_ref().is_some_and(|p| !p.can_edit)
            })
        })
        .await;
    assert_eq!(
        carol.read(|core| core.open_page().unwrap().body.clone()),
        "bob's words"
    );
    carol.act(Input::EditPage {
        title: None,
        body: Some("carol's words".into()),
    });
    carol.act(Input::SavePage);
    carol
        .wait_until("carol refused", |core| {
            core.open_page()
                .is_some_and(|open| matches!(open.save, SaveState::Failed(_)))
                || core.open_page().is_some_and(|open| !open.has_unsaved())
        })
        .await;

    // Dave, not a member, does not see the space or the page.
    dave.act(Input::LoadSpaces);
    dave.wait_until("dave's spaces", |core| {
        core.spaces().load == lazy_client_core::SpaceLoad::Ready
    })
    .await;
    assert!(dave.read(move |core| core.spaces().get(space).is_none()));
    dave.act(Input::OpenPage { page: id });
    dave.wait_until("dave refused", |core| {
        core.open_page()
            .is_some_and(|open| matches!(open.load, PageLoad::Failed(_)))
    })
    .await;
    for client in [alice, bob, carol, dave] {
        client.stop().await;
    }
}
