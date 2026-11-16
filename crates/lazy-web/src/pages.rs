//! Pages (D55) and spaces (D56) over `fetch`: each page or space effect becomes one request and
//! the input that answers it, as the desktop runtime does.
//!
//! Reads, and changes that set a state (trash, restore, remove for good, delete a file), are sent
//! again while their outcome is unknown. Creates, saves, moves, and restores are sent once: the
//! core repeats an unknown outcome with the same id, which the server recognizes.

use lazy_client_core::{
    Effect, FileSource, Input, NoteOutcome, NoteRequest, RequestError, TransferError,
};
use lazy_protocol::api::paths;
use lazy_protocol::{
    AttachmentResponse, PageAuditList, PageAuditQuery, PageFileList, PageFilesQuery, PageList,
    PageListQuery, PageNoteInbox, PageNoteInboxQuery, PageNoteList, PageNoteResponse, PageResponse,
    PageSearchQuery, PageSearchResponse, PageVersionList, PageVersionResponse,
    SetSpaceMemberRequest, SpaceList, SpaceResponse,
};

use crate::api;

async fn read<T: serde::de::DeserializeOwned>(path: String) -> Result<T, RequestError> {
    api::retry_read(|| api::get::<T>(&path)).await
}

/// Carries out one page or space effect and returns the input that answers it.
pub(crate) async fn run(effect: Effect) -> Input {
    match effect {
        Effect::LoadSpaces { workspace } => Input::SpacesLoaded {
            workspace,
            result: read::<SpaceList>(paths::spaces(workspace)).await,
        },
        Effect::LoadSpace { space } => Input::SpaceLoaded {
            space,
            result: read::<SpaceResponse>(paths::space(space)).await.map(Some),
        },
        Effect::CreateSpace { workspace, request } => {
            let space = request.space_id;
            Input::SpaceCreated {
                space,
                result: api::post::<SpaceResponse, _>(&paths::spaces(workspace), &request).await,
            }
        }
        Effect::UpdateSpace { space, request } => Input::SpaceLoaded {
            space,
            result: api::patch::<SpaceResponse, _>(&paths::space(space), &request)
                .await
                .map(Some),
        },
        Effect::SetSpaceMember { space, user, role } => {
            let path = paths::space_member(space, user);
            let result = match role {
                Some(role) => {
                    api::put::<SpaceResponse, _>(&path, &SetSpaceMemberRequest { role }).await
                }
                None => api::delete::<SpaceResponse>(&path).await,
            };
            Input::SpaceLoaded {
                space,
                result: result.map(Some),
            }
        }
        Effect::DeleteSpace { space } => Input::SpaceLoaded {
            space,
            result: api::delete_unit(&paths::space(space)).await.map(|()| None),
        },
        Effect::LoadPages { workspace, space } => {
            let query = PageListQuery {
                space,
                trashed: false,
            };
            Input::PagesLoaded {
                space,
                result: read::<PageList>(api::with_query(&paths::pages(workspace), &query)).await,
            }
        }
        Effect::LoadTrash { workspace, space } => {
            let query = PageListQuery {
                space,
                trashed: true,
            };
            Input::TrashLoaded {
                space,
                result: read::<PageList>(api::with_query(&paths::pages(workspace), &query)).await,
            }
        }
        Effect::CreatePage { workspace, request } => {
            let page = request.page_id;
            Input::PageCreated {
                page,
                result: api::post::<PageResponse, _>(&paths::pages(workspace), &request)
                    .await
                    .map(|response| response.page),
            }
        }
        Effect::LoadPage { page } => Input::PageLoaded {
            page,
            result: read::<PageResponse>(paths::page(page))
                .await
                .map(|response| response.page),
        },
        Effect::SavePage { page, request } => {
            let operation = request.operation_id;
            Input::PageSaved {
                page,
                operation,
                result: api::patch::<PageResponse, _>(&paths::page(page), &request)
                    .await
                    .map(|response| response.page),
            }
        }
        Effect::TrashPage { page } => {
            let path = paths::page(page);
            Input::PageTrashed {
                page,
                result: api::retry_read(|| api::delete::<PageResponse>(&path))
                    .await
                    .map(|response| response.page),
            }
        }
        Effect::RestorePage { page } => {
            let path = paths::page_restore(page);
            Input::PageRestored {
                page,
                result: api::retry_read(|| api::post_empty::<PageResponse>(&path))
                    .await
                    .map(|response| response.page),
            }
        }
        Effect::PurgePage { page } => {
            let path = paths::page_purge(page);
            Input::PagePurged {
                page,
                result: api::retry_read(|| api::delete_unit(&path)).await,
            }
        }
        Effect::MovePage { page, request } => {
            let operation = request.operation_id;
            Input::PageMoved {
                page,
                operation,
                result: api::post::<PageResponse, _>(&paths::page_move(page), &request)
                    .await
                    .map(|response| response.page),
            }
        }
        Effect::SearchPages { workspace, text } => {
            let query = PageSearchQuery {
                q: text.clone(),
                limit: None,
            };
            let path = api::with_query(&paths::workspace_page_search(workspace), &query);
            Input::PagesSearched {
                workspace,
                text,
                result: api::get::<PageSearchResponse>(&path).await,
            }
        }
        Effect::UploadPageFile {
            page,
            attachment,
            name,
            source,
        } => Input::PageFileUploaded {
            page,
            attachment,
            result: upload(page, attachment, &name, source).await,
        },
        Effect::LoadFiles {
            workspace,
            query,
            kind,
        } => {
            let asked = PageFilesQuery {
                q: query.clone(),
                kind,
            };
            let path = api::with_query(&paths::workspace_page_files(workspace), &asked);
            Input::FilesLoaded {
                workspace,
                query,
                kind,
                result: read::<PageFileList>(path).await,
            }
        }
        Effect::DeletePageFile { attachment } => {
            let path = paths::page_file(attachment);
            Input::PageFileDeleted {
                attachment,
                result: api::retry_read(|| api::delete_unit(&path)).await,
            }
        }
        Effect::LoadPageAudit { workspace, before } => {
            let asked = PageAuditQuery {
                page: None,
                before,
                limit: None,
            };
            let path = api::with_query(&paths::workspace_page_audit(workspace), &asked);
            Input::PageAuditLoaded {
                workspace,
                before,
                result: read::<PageAuditList>(path).await,
            }
        }
        Effect::LoadNotes { page } => Input::NotesLoaded {
            page,
            result: read::<PageNoteList>(paths::page_notes(page)).await,
        },
        Effect::NoteRequest { op, request } => Input::NoteRequestDone {
            op,
            result: note_request(request).await,
        },
        Effect::LoadNoteInbox { workspace, done } => {
            let path = api::with_query(
                &paths::workspace_notes(workspace),
                &PageNoteInboxQuery { done },
            );
            Input::NoteInboxLoaded {
                workspace,
                done,
                result: read::<PageNoteInbox>(path).await,
            }
        }
        Effect::LoadVersions { page } => Input::VersionsLoaded {
            page,
            result: read::<PageVersionList>(paths::page_versions(page)).await,
        },
        Effect::LoadVersion { page, version } => Input::VersionLoaded {
            page,
            version,
            result: read::<PageVersionResponse>(paths::page_version(page, version))
                .await
                .map(|response| response.version),
        },
        Effect::RestoreVersion {
            page,
            version,
            request,
        } => {
            let operation = request.operation_id;
            Input::VersionRestored {
                page,
                operation,
                result: api::post::<PageResponse, _>(
                    &paths::page_version_restore(page, version),
                    &request,
                )
                .await
                .map(|response| response.page),
            }
        }
        other => unreachable!("not a page effect: {other:?}"),
    }
}

/// Sends a file to a page. A file on a web page is always bytes the page holds.
async fn upload(
    page: lazy_domain::PageId,
    attachment: lazy_domain::AttachmentId,
    name: &str,
    source: FileSource,
) -> Result<lazy_protocol::Attachment, TransferError> {
    let FileSource::Bytes(bytes) = source else {
        return Err(TransferError::Unreadable(
            "not a file of this page".to_owned(),
        ));
    };
    let size = bytes.len() as u64;
    if size > lazy_domain::attachment::MAX_ATTACHMENT_BYTES {
        return Err(TransferError::TooLarge { size });
    }
    let timeout = api::UPLOAD_TIMEOUT + std::time::Duration::from_secs(size / (64 * 1024));
    let answer = api::send(
        "PUT",
        &paths::page_file_upload(page, attachment),
        api::Body::Bytes {
            bytes: bytes.as_slice().to_vec(),
            content_type: lazy_client_core::guess_media_type(name).to_owned(),
            headers: vec![(paths::ATTACHMENT_NAME_HEADER, api::percent_encode(name))],
        },
        timeout,
    )
    .await;
    api::decode::<AttachmentResponse>(answer, api::classify_failure)
        .map(|response| response.attachment)
        .map_err(TransferError::Request)
}

/// Sends one change to a note and says what it came to.
async fn note_request(request: NoteRequest) -> Result<NoteOutcome, RequestError> {
    let note = |response: PageNoteResponse| NoteOutcome::Note(Box::new(response.note));
    match request {
        NoteRequest::Create { page, request } => {
            api::post::<PageNoteResponse, _>(&paths::page_notes(page), &request)
                .await
                .map(note)
        }
        NoteRequest::Update { note: id, request } => {
            api::patch::<PageNoteResponse, _>(&paths::note(id), &request)
                .await
                .map(note)
        }
        NoteRequest::Done { note: id, done } => {
            let path = paths::note_completion(id);
            if done {
                api::put::<PageNoteResponse, _>(&path, &()).await.map(note)
            } else {
                api::delete::<PageNoteResponse>(&path).await.map(note)
            }
        }
        NoteRequest::Reply { note: id, request } => {
            api::post::<PageNoteResponse, _>(&paths::note_replies(id), &request)
                .await
                .map(note)
        }
        NoteRequest::DeleteNote { note: id } => api::delete_unit(&paths::note(id))
            .await
            .map(|()| NoteOutcome::Removed),
        NoteRequest::DeleteReply { reply, .. } => api::delete_unit(&paths::note_reply(reply))
            .await
            .map(|()| NoteOutcome::Removed),
    }
}
