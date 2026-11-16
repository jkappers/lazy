//! Files on pages (D55, task 8.6): uploading to a page, listing the workspace's files, and removing
//! one.
//!
//! The bytes, the type sniffing, the thumbnails and the download all are the attachment code's: a page
//! file is an attachment with a page instead of a message. Who may do what follows the page's
//! space (D56): adding and removing take what editing the page takes, reading takes what reading
//! the space takes, and a file follows its page when it moves.

use axum::body::Body;
use axum::http::HeaderMap;
use lazy_domain::{AttachmentId, PageId, Timestamp, UserId, WorkspaceId};
use lazy_protocol::{Attachment, PageFile, PageFileList, PageFilesQuery};
use sqlx::PgPool;
use uuid::Uuid;

use crate::app::AppState;
use crate::attachments::Home;
use crate::error::AppError;
use crate::logging::Describe;
use crate::spaces::{self, Lock};

/// Most files the library lists.
const LIST_LIMIT: i64 = 50;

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
    let (workspace, space_id) = {
        let mut conn = state.pool.acquire().await?;
        let row = crate::pages::fetch_row(&mut conn, page, false)
            .await?
            .ok_or_else(|| AppError::not_found("page not found"))?;
        let space = spaces::load_visible(&mut conn, actor, row.space_id, Lock::None)
            .await
            .map_err(|_| AppError::not_found("page not found"))?;
        if !row.facts(&space, actor).can_edit() {
            return Err(AppError::forbidden("you cannot add files to this page"));
        }
        (space.workspace(), row.space_id)
    };
    let attachment = crate::attachments::upload_for(
        state,
        actor,
        Home::Page { page, workspace },
        id,
        headers,
        body,
    )
    .await?;
    note(
        &state.pool,
        actor,
        space_id,
        page,
        lazy_protocol::PageAuditAction::FileAdded,
    )
    .await;
    Ok(attachment)
}

/// Writes the audit entry for a file change that has already happened; a failure is logged, not
/// reported, since the change stands.
async fn note(
    pool: &PgPool,
    actor: UserId,
    space: Uuid,
    page: PageId,
    action: lazy_protocol::PageAuditAction,
) {
    let result = async {
        let mut conn = pool.acquire().await?;
        let title: Option<String> = sqlx::query_scalar("SELECT title FROM pages WHERE id = $1")
            .bind(page.as_uuid())
            .fetch_optional(&mut *conn)
            .await?;
        let space = spaces::load(&mut conn, actor, space, Lock::None).await?;
        if let (Some(title), Some(space)) = (title, space) {
            crate::page_audit::record(&mut conn, &space, page, &title, actor, action).await?;
        }
        Ok::<(), AppError>(())
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(error = %error.describe(), "page audit entry not written");
    }
}

/// The files on the pages of the spaces the person can see that match `query`, newest first.
pub async fn list(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    query: &PageFilesQuery,
) -> Result<PageFileList, AppError> {
    let mut conn = pool.acquire().await?;
    let visible = spaces::visible_by_id(&mut conn, actor, workspace).await?;
    let ids: Vec<Uuid> = visible.keys().copied().collect();
    let text = query.q.trim();
    let like = format!(
        "%{}%",
        text.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let rows =
        crate::attachments::page_files(&mut conn, workspace, &ids, &like, query.kind, LIST_LIMIT)
            .await?;
    let files = rows
        .into_iter()
        .map(|row| PageFile {
            space_name: visible
                .get(&row.space_id.as_uuid())
                .map(|space| space.name().to_owned())
                .unwrap_or_default(),
            attachment: row.attachment,
            page_id: row.page_id,
            page_title: row.page_title,
            space_id: row.space_id,
            uploader_id: row.uploader_id,
            created_at: Timestamp::from(row.created_at),
        })
        .collect();
    Ok(PageFileList { files })
}

/// Removes a file from its page: whoever can edit the page. A file that is not on a page, or is
/// already gone, is `not_found`.
pub async fn delete(pool: &PgPool, actor: UserId, id: AttachmentId) -> Result<(), AppError> {
    let mut conn = pool.acquire().await?;
    let file = crate::attachments::page_file(&mut conn, id)
        .await?
        .ok_or_else(|| AppError::not_found("file not found"))?;
    let space = spaces::load_visible(&mut conn, actor, file.space_id.as_uuid(), Lock::None)
        .await
        .map_err(|_| AppError::not_found("file not found"))?;
    if !space.facts.can_edit() {
        return Err(AppError::forbidden(
            "you cannot remove files from this page",
        ));
    }
    crate::attachments::delete_page_file(&mut conn, id).await?;
    note(
        pool,
        actor,
        file.space_id.as_uuid(),
        file.page_id,
        lazy_protocol::PageAuditAction::FileRemoved,
    )
    .await;
    Ok(())
}
