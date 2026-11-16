//! Notes on pages in the core (D55, task 8.5): the page's list, adding, changing, finishing,
//! answering and removing, requests sent again after an unknown outcome, and the inbox with its
//! count.

mod common;

use common::{Driver, World};
use lazy_client_core::{Change, Effect, Input, NoteOutcome, NoteRequest, NotesLoad, RequestError};
use lazy_domain::{PageId, PageNoteId, PageNoteReplyId, Timestamp, UserId, WorkspaceId};
use lazy_protocol::{
    ApiError, ErrorCode, InboxNote, Page, PageNote, PageNoteInbox, PageNoteList, PageNoteReply,
};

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

fn note(page: PageId, author: UserId, body: &str, created: i64) -> PageNote {
    PageNote {
        id: PageNoteId::generate(),
        page_id: page,
        author_id: author,
        assignee_id: author,
        quote: "Ship it".into(),
        from: 9,
        to: 16,
        body: body.into(),
        created_at: at(created),
        updated_at: at(created),
        completed_at: None,
        resolved_by: None,
        replies: Vec::new(),
    }
}

struct Setup {
    driver: Driver,
    world: World,
    page: Page,
    existing: PageNote,
}

/// A ready session with a page open and one note on it.
fn with_notes() -> Setup {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let id = PageId::generate();
    let page = Page {
        id,
        space_id: world.space,
        space_name: "General".into(),
        creator_id: world.me.id,
        title: "Plan".into(),
        body: "# Plan\n\nShip it.".into(),
        revision: 1,
        created_at: at(1_000),
        updated_at: at(1_001),
        updated_by: world.me.id,
        trashed_at: None,
        can_edit: true,
        can_purge: true,
    };
    driver.send(Input::OpenPage { page: id });
    let out = driver.send(Input::PageLoaded {
        page: id,
        result: Ok(page.clone()),
    });
    assert!(
        out.effects.contains(&Effect::LoadNotes { page: id }),
        "a page that arrives asks for its notes"
    );
    let existing = note(id, world.me.id, "first", 2_000);
    driver.send(Input::NotesLoaded {
        page: id,
        result: Ok(PageNoteList {
            notes: vec![existing.clone()],
        }),
    });
    Setup {
        driver,
        world,
        page,
        existing,
    }
}

fn requests(effects: &[Effect]) -> Vec<(u64, NoteRequest)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::NoteRequest { op, request } => Some((*op, request.clone())),
            _ => None,
        })
        .collect()
}

fn ids(setup: &Setup) -> Vec<PageNoteId> {
    setup
        .driver
        .core
        .page_notes()
        .unwrap()
        .notes
        .iter()
        .map(|n| n.id)
        .collect()
}

#[test]
fn a_page_asks_for_its_notes_and_shows_them_or_the_failure() {
    let setup = with_notes();
    let view = setup.driver.core.page_notes().unwrap();
    assert_eq!(view.load, NotesLoad::Ready);
    assert_eq!(view.notes, std::slice::from_ref(&setup.existing));
    assert!(setup.driver.changes.contains(&Change::NotesChanged));

    // Asking again keeps what is showing; a refresh that fails says so and leaves the notes.
    let mut refreshed = with_notes();
    let out = refreshed.driver.send(Input::LoadNotes);
    assert_eq!(
        out.effects,
        [Effect::LoadNotes {
            page: refreshed.page.id
        }]
    );
    assert_eq!(refreshed.driver.core.page_notes().unwrap().notes.len(), 1);
    refreshed.driver.send(Input::NotesLoaded {
        page: refreshed.page.id,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    let view = refreshed.driver.core.page_notes().unwrap();
    assert_eq!((view.load.clone(), view.notes.len()), (NotesLoad::Ready, 1));
    assert!(view.error.is_some());

    // A first load that fails is a failure.
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let id = PageId::generate();
    driver.send(Input::OpenPage { page: id });
    driver.send(Input::PageLoaded {
        page: id,
        result: Ok(Page {
            id,
            space_id: world.space,
            space_name: "General".into(),
            creator_id: world.me.id,
            title: "T".into(),
            body: String::new(),
            revision: 1,
            created_at: at(1),
            updated_at: at(1),
            updated_by: world.me.id,
            trashed_at: None,
            can_edit: true,
            can_purge: true,
        }),
    });
    driver.send(Input::NotesLoaded {
        page: id,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert!(matches!(
        driver.core.page_notes().unwrap().load,
        NotesLoad::Failed(_)
    ));
    assert!(driver.core.open_page().is_some());
}

#[test]
fn adding_a_note_sends_one_create_and_shows_it_when_answered() {
    let mut setup = with_notes();
    let out = setup.driver.send(Input::AddNote {
        quote: "Ship it".into(),
        from: 9,
        to: 16,
        body: "when?".into(),
        assignee: Some(setup.world.other.id),
    });
    let [(op, NoteRequest::Create { page, request })] = &requests(&out.effects)[..] else {
        panic!("expected one create, got {:?}", out.effects);
    };
    assert_eq!(*page, setup.page.id);
    assert_eq!(request.assignee, Some(setup.world.other.id));
    assert_eq!((request.from, request.to), (9, 16));
    // Nothing is shown until the server has answered.
    assert_eq!(ids(&setup).len(), 1);

    let mut made = note(setup.page.id, setup.world.me.id, "when?", 3_000);
    made.id = request.note_id;
    setup.driver.send(Input::NoteRequestDone {
        op: *op,
        result: Ok(NoteOutcome::Note(Box::new(made.clone()))),
    });
    assert_eq!(ids(&setup), [setup.existing.id, made.id], "oldest first");
    // An answer for an operation that is not pending changes nothing.
    setup.driver.send(Input::NoteRequestDone {
        op: *op,
        result: Ok(NoteOutcome::Note(Box::new(made))),
    });
    assert_eq!(ids(&setup).len(), 2);
}

#[test]
fn a_change_of_unknown_outcome_is_sent_again_unchanged_then_reported() {
    let mut setup = with_notes();
    let out = setup.driver.send(Input::AddNote {
        quote: "q".into(),
        from: 0,
        to: 1,
        body: "b".into(),
        assignee: None,
    });
    let first = requests(&out.effects)[0].clone();
    for _ in 0..3 {
        let out = setup.driver.send(Input::NoteRequestDone {
            op: first.0,
            result: Err(RequestError::Unknown("timed out".into())),
        });
        assert_eq!(
            requests(&out.effects),
            std::slice::from_ref(&first),
            "the same note id"
        );
    }
    let out = setup.driver.send(Input::NoteRequestDone {
        op: first.0,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert!(requests(&out.effects).is_empty());
    assert!(setup.driver.core.page_notes().unwrap().error.is_some());
    assert_eq!(ids(&setup).len(), 1);
}

#[test]
fn a_refusal_is_shown_and_the_next_change_clears_it() {
    let mut setup = with_notes();
    let out = setup.driver.send(Input::FinishNote {
        note: setup.existing.id,
        done: true,
    });
    let (op, request) = requests(&out.effects)[0].clone();
    assert_eq!(
        request,
        NoteRequest::Done {
            note: setup.existing.id,
            done: true
        }
    );
    setup.driver.send(Input::NoteRequestDone {
        op,
        result: Err(rejected(ErrorCode::Forbidden)),
    });
    assert!(setup.driver.core.page_notes().unwrap().error.is_some());
    assert!(
        setup.driver.core.page_notes().unwrap().notes[0]
            .completed_at
            .is_none(),
        "the note is as it was"
    );
    setup.driver.send(Input::AnswerNote {
        note: setup.existing.id,
        body: "ok".into(),
    });
    assert!(setup.driver.core.page_notes().unwrap().error.is_none());
}

#[test]
fn finishing_changing_and_answering_replace_the_note_as_the_server_returns_it() {
    let mut setup = with_notes();
    let id = setup.existing.id;
    let mut returned = setup.existing.clone();

    // Finish.
    let (op, _) = requests(
        &setup
            .driver
            .send(Input::FinishNote {
                note: id,
                done: true,
            })
            .effects,
    )[0]
    .clone();
    returned.completed_at = Some(at(4_000));
    returned.resolved_by = Some(setup.world.me.id);
    setup.driver.send(Input::NoteRequestDone {
        op,
        result: Ok(NoteOutcome::Note(Box::new(returned.clone()))),
    });
    assert_eq!(setup.driver.core.page_notes().unwrap().notes[0], returned);

    // Change the words and the assignee.
    let out = setup.driver.send(Input::ChangeNote {
        note: id,
        body: Some("second".into()),
        assignee: Some(setup.world.other.id),
    });
    let (op, request) = requests(&out.effects)[0].clone();
    let NoteRequest::Update { request, .. } = request else {
        panic!("expected an update");
    };
    assert_eq!(request.body.as_deref(), Some("second"));
    returned.body = "second".into();
    returned.assignee_id = setup.world.other.id;
    setup.driver.send(Input::NoteRequestDone {
        op,
        result: Ok(NoteOutcome::Note(Box::new(returned.clone()))),
    });
    assert_eq!(
        setup.driver.core.page_notes().unwrap().notes[0].body,
        "second"
    );

    // Answer: a reply the core names, so a resend is the same reply.
    let out = setup.driver.send(Input::AnswerNote {
        note: id,
        body: "yes".into(),
    });
    let (op, request) = requests(&out.effects)[0].clone();
    let NoteRequest::Reply { request, .. } = request else {
        panic!("expected a reply");
    };
    returned.replies.push(PageNoteReply {
        id: request.reply_id,
        note_id: id,
        author_id: setup.world.me.id,
        body: "yes".into(),
        created_at: at(5_000),
    });
    setup.driver.send(Input::NoteRequestDone {
        op,
        result: Ok(NoteOutcome::Note(Box::new(returned.clone()))),
    });
    assert_eq!(
        setup.driver.core.page_notes().unwrap().notes[0]
            .replies
            .len(),
        1
    );
}

#[test]
fn removing_a_reply_or_a_note_and_what_is_already_gone() {
    let mut setup = with_notes();
    let id = setup.existing.id;
    // A reply on the note.
    let reply = PageNoteReply {
        id: PageNoteReplyId::generate(),
        note_id: id,
        author_id: setup.world.me.id,
        body: "r".into(),
        created_at: at(2_500),
    };
    let mut with_reply = setup.existing.clone();
    with_reply.replies = vec![reply.clone()];
    setup.driver.send(Input::NotesLoaded {
        page: setup.page.id,
        result: Ok(PageNoteList {
            notes: vec![with_reply],
        }),
    });

    let out = setup.driver.send(Input::RemoveNoteReply {
        note: id,
        reply: reply.id,
    });
    let (op, _) = requests(&out.effects)[0].clone();
    setup.driver.send(Input::NoteRequestDone {
        op,
        result: Ok(NoteOutcome::Removed),
    });
    assert!(
        setup.driver.core.page_notes().unwrap().notes[0]
            .replies
            .is_empty()
    );

    // The note: removing something already gone is what was asked for.
    let out = setup.driver.send(Input::RemoveNote { note: id });
    let (op, _) = requests(&out.effects)[0].clone();
    setup.driver.send(Input::NoteRequestDone {
        op,
        result: Err(rejected(ErrorCode::NotFound)),
    });
    assert!(ids(&setup).is_empty());
    assert!(setup.driver.core.page_notes().unwrap().error.is_none());
}

#[test]
fn notes_end_with_their_page_and_a_late_answer_is_ignored() {
    let mut setup = with_notes();
    let out = setup.driver.send(Input::AddNote {
        quote: "q".into(),
        from: 0,
        to: 1,
        body: "b".into(),
        assignee: None,
    });
    let (op, request) = requests(&out.effects)[0].clone();
    let NoteRequest::Create { request, .. } = request else {
        panic!()
    };
    setup.driver.send(Input::ClosePage);
    assert!(setup.driver.core.page_notes().is_none());
    let mut made = note(setup.page.id, setup.world.me.id, "b", 3_000);
    made.id = request.note_id;
    setup.driver.send(Input::NoteRequestDone {
        op,
        result: Ok(NoteOutcome::Note(Box::new(made))),
    });
    assert!(setup.driver.core.page_notes().is_none());

    // Opening another page starts a fresh list.
    let mut other = with_notes();
    other.driver.send(Input::OpenPage {
        page: PageId::generate(),
    });
    assert!(other.driver.core.page_notes().is_none());
}

fn inbox_note(setup: &Setup, body: &str, created: i64) -> InboxNote {
    InboxNote {
        note: note(setup.page.id, setup.world.me.id, body, created),
        page_title: "Plan".into(),
        space_id: setup.world.space,
        space_name: "General".into(),
    }
}

#[test]
fn the_inbox_lists_open_notes_then_finished_ones_and_keeps_the_count() {
    let mut setup = with_notes();
    let workspace = setup.world.workspace.id;
    let out = setup.driver.send(Input::OpenNoteInbox);
    assert_eq!(
        out.effects,
        [Effect::LoadNoteInbox {
            workspace,
            done: false
        }]
    );
    let item = inbox_note(&setup, "open one", 6_000);
    setup.driver.send(Input::NoteInboxLoaded {
        workspace,
        done: false,
        result: Ok(PageNoteInbox {
            notes: vec![item.clone()],
            open_count: 3,
        }),
    });
    let view = setup.driver.core.note_inbox().unwrap();
    assert_eq!((view.done, &view.load), (false, &NotesLoad::Ready));
    assert_eq!(view.items, [item]);
    assert_eq!(setup.driver.core.open_note_count(workspace), 3);

    // Finished notes: a new request; the open list is cleared meanwhile.
    let out = setup.driver.send(Input::ShowDoneNotes(true));
    assert_eq!(
        out.effects,
        [Effect::LoadNoteInbox {
            workspace,
            done: true
        }]
    );
    assert!(setup.driver.core.note_inbox().unwrap().items.is_empty());
    // A late answer for the open list is not taken for the finished list...
    setup.driver.send(Input::NoteInboxLoaded {
        workspace,
        done: false,
        result: Ok(PageNoteInbox {
            notes: vec![inbox_note(&setup, "late", 7_000)],
            open_count: 2,
        }),
    });
    assert!(setup.driver.core.note_inbox().unwrap().items.is_empty());
    // ...but it does update the count.
    assert_eq!(setup.driver.core.open_note_count(workspace), 2);

    setup.driver.send(Input::NoteInboxLoaded {
        workspace,
        done: true,
        result: Ok(PageNoteInbox {
            notes: vec![inbox_note(&setup, "done one", 5_000)],
            open_count: 2,
        }),
    });
    assert_eq!(setup.driver.core.note_inbox().unwrap().items.len(), 1);
    // Showing the same list again asks for nothing.
    assert!(
        setup
            .driver
            .send(Input::ShowDoneNotes(true))
            .effects
            .is_empty()
    );

    setup.driver.send(Input::CloseNoteInbox);
    assert!(setup.driver.core.note_inbox().is_none());
}

#[test]
fn a_failed_inbox_is_shown_and_a_bootstrap_asks_for_the_count() {
    let world = World::new();
    let mut driver = Driver::new();
    driver.send(Input::Started(lazy_client_core::StartupState {
        session_restored: true,
        ..Default::default()
    }));
    let out = driver.send(Input::BootstrapLoaded(Box::new(world.bootstrap())));
    assert!(
        out.effects.contains(&Effect::LoadNoteInbox {
            workspace: world.workspace.id,
            done: false
        }),
        "the count is asked for as soon as the session is ready"
    );
    driver.send(Input::OpenNoteInbox);
    driver.send(Input::NoteInboxLoaded {
        workspace: world.workspace.id,
        done: false,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert!(matches!(
        driver.core.note_inbox().unwrap().load,
        NotesLoad::Failed(_)
    ));
    // A workspace that was never counted has none.
    assert_eq!(driver.core.open_note_count(WorkspaceId::generate()), 0);
}

#[test]
fn a_change_to_a_note_refreshes_the_count() {
    let mut setup = with_notes();
    let out = setup.driver.send(Input::FinishNote {
        note: setup.existing.id,
        done: true,
    });
    let (op, _) = requests(&out.effects)[0].clone();
    let mut done = setup.existing.clone();
    done.completed_at = Some(at(4_000));
    let out = setup.driver.send(Input::NoteRequestDone {
        op,
        result: Ok(NoteOutcome::Note(Box::new(done))),
    });
    assert!(out.effects.contains(&Effect::LoadNoteInbox {
        workspace: setup.world.workspace.id,
        done: false
    }));
}

#[test]
fn a_note_is_finished_from_the_inbox_with_no_page_open() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let workspace = world.workspace.id;
    driver.send(Input::OpenNoteInbox);
    let page = PageId::generate();
    let mut item = InboxNote {
        note: note(page, world.me.id, "q", 6_000),
        page_title: "Plan".into(),
        space_id: world.space,
        space_name: "General".into(),
    };
    driver.send(Input::NoteInboxLoaded {
        workspace,
        done: false,
        result: Ok(PageNoteInbox {
            notes: vec![item.clone()],
            open_count: 1,
        }),
    });

    let out = driver.send(Input::FinishNote {
        note: item.note.id,
        done: true,
    });
    let [
        (
            op,
            NoteRequest::Done {
                note: id,
                done: true,
            },
        ),
    ] = &requests(&out.effects)[..]
    else {
        panic!("expected one request, got {:?}", out.effects);
    };
    assert_eq!(*id, item.note.id);
    item.note.completed_at = Some(at(7_000));
    let out = driver.send(Input::NoteRequestDone {
        op: *op,
        result: Ok(NoteOutcome::Note(Box::new(item.note.clone()))),
    });
    // The count is asked for again; no page's notes were showing, so none changed.
    assert!(out.effects.contains(&Effect::LoadNoteInbox {
        workspace,
        done: false
    }));
    assert!(driver.core.page_notes().is_none());

    // A refusal is shown in the inbox.
    let out = driver.send(Input::FinishNote {
        note: item.note.id,
        done: false,
    });
    let (op, _) = requests(&out.effects)[0].clone();
    driver.send(Input::NoteRequestDone {
        op,
        result: Err(rejected(ErrorCode::Forbidden)),
    });
    assert!(driver.core.note_inbox().unwrap().error.is_some());
    // And the next change clears it.
    driver.send(Input::FinishNote {
        note: item.note.id,
        done: true,
    });
    assert!(driver.core.note_inbox().unwrap().error.is_none());

    // With the finished list showing, a change asks for that list again.
    driver.send(Input::ShowDoneNotes(true));
    let out = driver.send(Input::FinishNote {
        note: item.note.id,
        done: false,
    });
    let (op, _) = requests(&out.effects)[0].clone();
    let out = driver.send(Input::NoteRequestDone {
        op,
        result: Ok(NoteOutcome::Note(Box::new(item.note))),
    });
    assert!(out.effects.contains(&Effect::LoadNoteInbox {
        workspace,
        done: true
    }));
}

#[test]
fn the_open_count_is_asked_for_again_every_few_minutes() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let workspace = world.workspace.id;
    let asks = |out: &lazy_client_core::Output| {
        out.effects
            .iter()
            .filter(|e| matches!(e, Effect::LoadNoteInbox { done: false, .. }))
            .count()
    };
    let start = time::OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000);
    let tick = |driver: &mut Driver, minutes: i64| {
        driver.send(Input::Clock(Timestamp::from_offset_date_time(
            start + time::Duration::minutes(minutes),
        )))
    };
    // The first tick only notes the time; a tick a minute later is too soon.
    assert_eq!(asks(&tick(&mut driver, 0)), 0);
    assert_eq!(asks(&tick(&mut driver, 1)), 0);
    assert_eq!(asks(&tick(&mut driver, 4)), 0);
    // Five minutes on, it asks for each workspace, once, and then waits again.
    let out = tick(&mut driver, 5);
    assert_eq!(asks(&out), 1);
    assert!(out.effects.contains(&Effect::LoadNoteInbox {
        workspace,
        done: false
    }));
    assert_eq!(asks(&tick(&mut driver, 6)), 0);
    assert_eq!(asks(&tick(&mut driver, 10)), 1);
}

#[test]
fn a_rise_in_the_open_count_while_the_inbox_is_closed_is_news_and_nothing_else_is() {
    use lazy_protocol::PageNoteInbox;
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let workspace = world.workspace.id;
    let loaded = |count| Input::NoteInboxLoaded {
        workspace,
        done: false,
        result: Ok(PageNoteInbox {
            notes: Vec::new(),
            open_count: count,
        }),
    };
    let notified = |out: &lazy_client_core::Output| {
        out.effects
            .iter()
            .filter_map(|e| match e {
                Effect::NotifyNotes { count } => Some(*count),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // The first count has nothing to compare with.
    assert!(notified(&driver.send(loaded(2))).is_empty());
    // The same, or fewer: nothing.
    assert!(notified(&driver.send(loaded(2))).is_empty());
    assert!(notified(&driver.send(loaded(1))).is_empty());
    // More: the person is told how many are open.
    assert_eq!(notified(&driver.send(loaded(4))), [4]);
    // While the inbox is open the person is looking at it.
    driver.send(Input::OpenNoteInbox);
    assert!(notified(&driver.send(loaded(6))).is_empty());
}
