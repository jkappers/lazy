//! Files on pages (D55, task 8.6): uploading to a page, listing the workspace's files, and removing
//! one.
//!
//! The bytes, the type sniffing, the thumbnails and the download all are the attachment code's: a page
//! file is an attachment with a page instead of a message. Who may do what follows the page's
//! channel: adding and removing take what editing the page takes, reading takes what reading the
//! channel takes, and a file follows its page when it moves.

use std::collections::HashMap;

use axum::body::Body;
use axum::http::HeaderMap;
use lazy_domain::page::PageFacts;
use lazy_domain::{AttachmentId, ConversationId, PageId, Timestamp, UserId, WorkspaceId};
use lazy_protocol::{Attachment, PageFile, PageFileList, PageFilesQuery};
use sqlx::PgPool;
use uuid::Uuid;

use crate::app::AppState;
use crate::conversations;
use crate::error::AppError;
use crate::logging::Describe;

/// Most files the library lists.
const LIST_LIMIT: usize = 50;
/// Most files it reads before leaving out those in channels the person cannot read.
const CANDIDATES: i64 = 300;

/// Stores a file on a page. See `attachments::upload` for the upload itself; this checks that the
/// person may add files to the page.
pub async fn upload(
    state: &AppState,
    actor: UserId,
    page: PageId,
    id: AttachmentId,
    headers: &HeaderMap,
    body: Body,
) -> Result<Attachment, AppError> {
    let (workspace, facts) = {
        let mut conn = state.pool.acquire().await?;
        let found: Option<(Uuid, Option<time::OffsetDateTime>)> =
            sqlx::query_as("SELECT conversation_id, trashed_at FROM pages WHERE id = $1")
                .bind(page.as_uuid())
                .fetch_optional(&mut *conn)
                .await?;
        let (conversation, trashed) = found.ok_or_else(|| AppError::not_found("page not found"))?;
        let conversation = ConversationId::from_uuid(conversation);
        let loaded = conversations::load(&mut conn, actor, conversation)
            .await?
            .filter(conversations::Loaded::can_read)
            .ok_or_else(|| AppError::not_found("page not found"))?;
        (
            loaded.workspace_id,
            (
                conversation,
                PageFacts {
                    access: loaded.access(),
                    trashed: trashed.is_some(),
                },
            ),
        )
    };
    let (conversation, facts) = facts;
    if !facts.can_edit() {
        return Err(AppError::forbidden("you cannot add files to this page"));
    }
    let attachment =
        crate::attachments::upload_for(state, actor, conversation, Some(page), id, headers, body)
            .await?;
    note(
        &state.pool,
        workspace,
        page,
        actor,
        lazy_protocol::PageAuditAction::FileAdded,
    )
    .await;
    Ok(attachment)
}

/// Writes the audit entry for a file change that has already happened; a failure is logged, not
/// reported, since the change stands.
async fn note(
    pool: &PgPool,
    workspace: WorkspaceId,
    page: PageId,
    actor: UserId,
    action: lazy_protocol::PageAuditAction,
) {
    let result = async {
        let mut conn = pool.acquire().await?;
        let title: Option<String> = sqlx::query_scalar("SELECT title FROM pages WHERE id = $1")
            .bind(page.as_uuid())
            .fetch_optional(&mut *conn)
            .await?;
        if let Some(title) = title {
            crate::page_audit::record(&mut conn, workspace, page, &title, actor, action).await?;
        }
        Ok::<(), AppError>(())
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(error = %error.describe(), "page audit entry not written");
    }
}

/// The files on the workspace's pages that match `query`, newest first.
pub async fn list(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    query: &PageFilesQuery,
) -> Result<PageFileList, AppError> {
    if crate::accounts::workspace_role(pool, workspace, actor)
        .await?
        .is_none()
    {
        return Err(AppError::not_found("workspace not found"));
    }
    let text = query.q.trim();
    let like = format!(
        "%{}%",
        text.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let mut conn = pool.acquire().await?;
    let rows =
        crate::attachments::page_files(&mut conn, workspace, &like, query.kind, CANDIDATES).await?;
    let mut readable: HashMap<ConversationId, bool> = HashMap::new();
    let mut files = Vec::new();
    for row in rows {
        let ok = match readable.get(&row.conversation_id) {
            Some(ok) => *ok,
            None => {
                let ok = conversations::load(&mut conn, actor, row.conversation_id)
                    .await?
                    .is_some_and(|loaded| loaded.can_read());
                readable.insert(row.conversation_id, ok);
                ok
            }
        };
        if ok {
            files.push(PageFile {
                attachment: row.attachment,
                page_id: row.page_id,
                page_title: row.page_title,
                conversation_id: row.conversation_id,
                uploader_id: row.uploader_id,
                created_at: Timestamp::from(row.created_at),
            });
            if files.len() == LIST_LIMIT {
                break;
            }
        }
    }
    Ok(PageFileList { files })
}

/// Removes a file from its page: whoever can edit the page, or an admin or owner who can read it.
/// A file that is not on a page, or is already gone, is `not_found`.
pub async fn delete(pool: &PgPool, actor: UserId, id: AttachmentId) -> Result<(), AppError> {
    let mut conn = pool.acquire().await?;
    let file = crate::attachments::page_file(&mut conn, id)
        .await?
        .ok_or_else(|| AppError::not_found("file not found"))?;
    let loaded = conversations::load(&mut conn, actor, file.conversation_id)
        .await?
        .filter(conversations::Loaded::can_read)
        .ok_or_else(|| AppError::not_found("file not found"))?;
    let facts = PageFacts {
        access: loaded.access(),
        trashed: false,
    };
    if !(facts.can_edit() || facts.can_trash()) {
        return Err(AppError::forbidden(
            "you cannot remove files from this page",
        ));
    }
    crate::attachments::delete_page_file(&mut conn, id).await?;
    note(
        pool,
        loaded.workspace_id,
        file.page_id,
        actor,
        lazy_protocol::PageAuditAction::FileRemoved,
    )
    .await;
    Ok(())
}
