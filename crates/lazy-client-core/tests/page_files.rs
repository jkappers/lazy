//! Files on pages in the core (D55, task 8.6): adding a file to the open page, and the library of
//! files on the workspace's pages.

mod common;

use common::{Driver, World};
use lazy_client_core::{
    Effect, FileBytes, FileSource, Input, NotesLoad, PageUploadState, RequestError, TransferError,
};
use lazy_domain::{AttachmentId, PageId, Timestamp, UserId};
use lazy_protocol::{ApiError, Attachment, ErrorCode, Page, PageFile, PageFileKind, PageFileList};

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_offset_date_time(
        time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(seconds),
    )
}

fn attachment(id: AttachmentId, name: &str) -> Attachment {
    Attachment {
        id,
        name: name.into(),
        media_type: "text/plain".into(),
        size: 4,
        sha256: "00".repeat(32),
        width: None,
        height: None,
        has_thumbnail: false,
    }
}

fn open_page() -> (Driver, World, Page) {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let id = PageId::generate();
    let page = Page {
        id,
        space_id: world.space,
        space_name: "General".into(),
        creator_id: world.me.id,
        title: "Docs".into(),
        body: String::new(),
        revision: 1,
        created_at: at(1),
        updated_at: at(1),
        updated_by: world.me.id,
        trashed_at: None,
        can_edit: true,
        can_purge: true,
    };
    driver.send(Input::OpenPage { page: id });
    driver.send(Input::PageLoaded {
        page: id,
        result: Ok(page.clone()),
    });
    (driver, world, page)
}

fn upload_effects(effects: &[Effect]) -> Vec<(PageId, AttachmentId)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::UploadPageFile {
                page, attachment, ..
            } => Some((*page, *attachment)),
            _ => None,
        })
        .collect()
}

fn bytes(text: &str) -> FileSource {
    FileSource::Bytes(FileBytes::new(text.as_bytes().to_vec()))
}

#[test]
fn a_file_is_sent_to_the_open_page_and_shown_done_when_the_server_has_it() {
    let (mut driver, _, page) = open_page();
    let out = driver.send(Input::AttachFile {
        name: "plan.txt".into(),
        source: bytes("plan"),
    });
    let [(on, id)] = &upload_effects(&out.effects)[..] else {
        panic!("expected one upload, got {:?}", out.effects);
    };
    assert_eq!(*on, page.id);
    let uploads = driver.core.page_uploads();
    assert_eq!(
        (uploads[0].name.as_str(), &uploads[0].state),
        ("plan.txt", &PageUploadState::Uploading)
    );

    let done = attachment(*id, "plan.txt");
    driver.send(Input::PageFileUploaded {
        page: page.id,
        attachment: *id,
        result: Ok(done.clone()),
    });
    assert_eq!(
        driver.core.page_uploads()[0].state,
        PageUploadState::Done(done)
    );

    // Dismissing a finished one forgets it; one still uploading cannot be dismissed.
    let out = driver.send(Input::AttachFile {
        name: "b.txt".into(),
        source: bytes("b"),
    });
    let (_, second) = upload_effects(&out.effects)[0];
    driver.send(Input::DismissPageUpload(second));
    assert_eq!(driver.core.page_uploads().len(), 2);
    driver.send(Input::DismissPageUpload(*id));
    assert_eq!(driver.core.page_uploads().len(), 1);
}

#[test]
fn nothing_is_sent_without_a_writable_open_page() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let out = driver.send(Input::AttachFile {
        name: "a".into(),
        source: bytes("a"),
    });
    assert!(upload_effects(&out.effects).is_empty(), "no page is open");

    // A page in the trash takes no files.
    let (mut driver, _, page) = open_page();
    driver.send(Input::PageLoaded {
        page: page.id,
        result: Ok(Page {
            trashed_at: Some(at(9)),
            ..page.clone()
        }),
    });
    let out = driver.send(Input::AttachFile {
        name: "a".into(),
        source: bytes("a"),
    });
    assert!(upload_effects(&out.effects).is_empty());
}

#[test]
fn an_upload_of_unknown_outcome_is_sent_again_unchanged_then_reported() {
    let (mut driver, _, page) = open_page();
    let out = driver.send(Input::AttachFile {
        name: "a.txt".into(),
        source: bytes("a"),
    });
    let first = out.effects[0].clone();
    let (_, id) = upload_effects(&out.effects)[0];
    for _ in 0..3 {
        let out = driver.send(Input::PageFileUploaded {
            page: page.id,
            attachment: id,
            result: Err(TransferError::Request(RequestError::Unknown(
                "timed out".into(),
            ))),
        });
        assert_eq!(
            out.effects,
            std::slice::from_ref(&first),
            "the same file and the same id"
        );
    }
    let out = driver.send(Input::PageFileUploaded {
        page: page.id,
        attachment: id,
        result: Err(TransferError::Request(RequestError::Unknown(
            "timed out".into(),
        ))),
    });
    assert!(out.effects.is_empty());
    assert!(matches!(
        driver.core.page_uploads()[0].state,
        PageUploadState::Failed(_)
    ));
}

#[test]
fn a_refused_or_oversize_or_unreadable_file_says_why() {
    let (mut driver, _, page) = open_page();
    for error in [
        TransferError::Request(RequestError::Rejected(ApiError {
            code: ErrorCode::Forbidden,
            message: "you cannot add files to this page".into(),
        })),
        TransferError::TooLarge {
            size: 40 * 1024 * 1024,
        },
        TransferError::Unreadable("permission denied".into()),
    ] {
        let out = driver.send(Input::AttachFile {
            name: "a.bin".into(),
            source: bytes("a"),
        });
        let (_, id) = upload_effects(&out.effects)[0];
        let sent = driver.send(Input::PageFileUploaded {
            page: page.id,
            attachment: id,
            result: Err(error),
        });
        assert!(sent.effects.is_empty(), "a refusal is not sent again");
    }
    let texts: Vec<String> = driver
        .core
        .page_uploads()
        .iter()
        .map(|u| match &u.state {
            PageUploadState::Failed(text) => text.clone(),
            other => panic!("expected a failure, got {other:?}"),
        })
        .collect();
    assert!(texts[0].contains("cannot add files"));
    assert!(
        texts[1].contains("40 MB") && texts[1].contains("25 MB"),
        "{}",
        texts[1]
    );
    assert!(texts[2].contains("could not be read"));
}

#[test]
fn closing_the_page_forgets_its_uploads_and_a_late_answer_changes_nothing() {
    let (mut driver, _, page) = open_page();
    let out = driver.send(Input::AttachFile {
        name: "a.txt".into(),
        source: bytes("a"),
    });
    let (_, id) = upload_effects(&out.effects)[0];
    driver.send(Input::ClosePage);
    assert!(driver.core.page_uploads().is_empty());
    let out = driver.send(Input::PageFileUploaded {
        page: page.id,
        attachment: id,
        result: Ok(attachment(id, "a.txt")),
    });
    assert!(out.effects.is_empty());
    assert!(driver.core.page_uploads().is_empty());
}

fn file(world: &World, name: &str, created: i64) -> PageFile {
    PageFile {
        attachment: attachment(AttachmentId::generate(), name),
        page_id: PageId::generate(),
        page_title: "Docs".into(),
        space_id: world.space,
        space_name: "General".into(),
        uploader_id: UserId::generate(),
        created_at: at(created),
    }
}

#[test]
fn the_library_is_asked_for_searched_and_kept_in_step_with_what_was_asked() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let workspace = world.workspace.id;
    let out = driver.send(Input::OpenFiles);
    assert_eq!(
        out.effects,
        [Effect::LoadFiles {
            workspace,
            query: String::new(),
            kind: PageFileKind::Any
        }]
    );
    let (report, logo) = (file(&world, "report.pdf", 20), file(&world, "logo.png", 10));
    driver.send(Input::FilesLoaded {
        workspace,
        query: String::new(),
        kind: PageFileKind::Any,
        result: Ok(PageFileList {
            files: vec![report.clone(), logo.clone()],
        }),
    });
    let view = driver.core.page_files().unwrap();
    assert_eq!((&view.load, view.files.len()), (&NotesLoad::Ready, 2));

    // A new search asks again; the same one asks for nothing; an old answer is dropped.
    let out = driver.send(Input::SearchFiles {
        query: " rep ".into(),
        kind: PageFileKind::Document,
    });
    assert_eq!(
        out.effects,
        [Effect::LoadFiles {
            workspace,
            query: "rep".into(),
            kind: PageFileKind::Document
        }]
    );
    assert!(
        driver
            .send(Input::SearchFiles {
                query: "rep".into(),
                kind: PageFileKind::Document
            })
            .effects
            .is_empty(),
        "still waiting for it"
    );
    driver.send(Input::FilesLoaded {
        workspace,
        query: String::new(),
        kind: PageFileKind::Any,
        result: Ok(PageFileList {
            files: vec![logo.clone()],
        }),
    });
    assert_eq!(driver.core.page_files().unwrap().load, NotesLoad::Loading);
    driver.send(Input::FilesLoaded {
        workspace,
        query: "rep".into(),
        kind: PageFileKind::Document,
        result: Ok(PageFileList {
            files: vec![report.clone()],
        }),
    });
    assert_eq!(driver.core.page_files().unwrap().files, [report]);

    // A failure is shown, and closing the library forgets it.
    driver.send(Input::SearchFiles {
        query: "x".into(),
        kind: PageFileKind::Any,
    });
    driver.send(Input::FilesLoaded {
        workspace,
        query: "x".into(),
        kind: PageFileKind::Any,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    assert!(matches!(
        driver.core.page_files().unwrap().load,
        NotesLoad::Failed(_)
    ));
    driver.send(Input::CloseFiles);
    assert!(driver.core.page_files().is_none());
}

#[test]
fn a_file_leaves_the_library_when_removed_even_if_it_was_already_gone() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let workspace = world.workspace.id;
    driver.send(Input::OpenFiles);
    let (a, b) = (file(&world, "a.txt", 2), file(&world, "b.txt", 1));
    driver.send(Input::FilesLoaded {
        workspace,
        query: String::new(),
        kind: PageFileKind::Any,
        result: Ok(PageFileList {
            files: vec![a.clone(), b.clone()],
        }),
    });

    let out = driver.send(Input::DeletePageFile(a.attachment.id));
    assert_eq!(
        out.effects,
        [Effect::DeletePageFile {
            attachment: a.attachment.id
        }]
    );
    driver.send(Input::PageFileDeleted {
        attachment: a.attachment.id,
        result: Ok(()),
    });
    assert_eq!(
        driver.core.page_files().unwrap().files,
        std::slice::from_ref(&b)
    );
    driver.send(Input::PageFileDeleted {
        attachment: b.attachment.id,
        result: Err(RequestError::Rejected(ApiError {
            code: ErrorCode::NotFound,
            message: "gone".into(),
        })),
    });
    assert!(driver.core.page_files().unwrap().files.is_empty());

    // A refusal is shown and nothing is removed.
    driver.send(Input::FilesLoaded {
        workspace,
        query: String::new(),
        kind: PageFileKind::Any,
        result: Ok(PageFileList {
            files: vec![a.clone()],
        }),
    });
    driver.send(Input::PageFileDeleted {
        attachment: a.attachment.id,
        result: Err(RequestError::Rejected(ApiError {
            code: ErrorCode::Forbidden,
            message: "no".into(),
        })),
    });
    let view = driver.core.page_files().unwrap();
    assert_eq!(view.files.len(), 1);
    assert!(view.error.is_some());
}
