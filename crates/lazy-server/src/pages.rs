//! Pages (D55): markdown documents in a channel.
//!
//! Who may do what follows the channel (`lazy_domain::PageFacts`). Pages are fetched, not pushed:
//! a client asks for a channel's pages when it shows them, and learns of someone else's change
//! when its own save is answered `stale_revision`. Because no event is appended, a page change
//! takes no position in the workspace log (D3); two changes to one page exclude each other on the
//! page's row.

use lazy_domain::page::{self, PageFacts};
use lazy_domain::{ConversationId, PageId, PageVersionId, Timestamp, UserId, WorkspaceId};
use lazy_protocol::{
    CreatePageRequest, ErrorCode, MovePageRequest, Page, PageBodyMode, PageList, PageSearchQuery,
    PageSearchResponse, PageSummary, PageVersion, PageVersionList, PageVersionReason,
    PageVersionSummary, RestorePageVersionRequest, UpdatePageRequest,
};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::conversations::{self, Loaded, Lock};
use crate::error::AppError;

#[derive(sqlx::FromRow)]
pub(crate) struct PageRow {
    pub(crate) id: Uuid,
    pub(crate) conversation_id: Uuid,
    creator_id: Uuid,
    pub(crate) title: String,
    body: String,
    revision: i32,
    last_operation_id: Option<Uuid>,
    create_hash: Vec<u8>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    pub(crate) trashed_at: Option<OffsetDateTime>,
}

/// The columns of [`PageRow`], as a literal so queries can be built with `concat!`.
macro_rules! columns {
    () => {
        "id, conversation_id, creator_id, title, body, revision, last_operation_id, create_hash, \
         created_at, updated_at, trashed_at"
    };
}

impl PageRow {
    fn into_page(self) -> Result<Page, AppError> {
        Ok(Page {
            id: PageId::from_uuid(self.id),
            conversation_id: ConversationId::from_uuid(self.conversation_id),
            creator_id: UserId::from_uuid(self.creator_id),
            title: self.title,
            body: self.body,
            revision: u32::try_from(self.revision)
                .map_err(|_| AppError::internal("stored page revision is negative"))?,
            created_at: Timestamp::from(self.created_at),
            updated_at: Timestamp::from(self.updated_at),
            trashed_at: self.trashed_at.map(Timestamp::from),
        })
    }

    pub(crate) fn facts(&self, loaded: &Loaded) -> PageFacts {
        PageFacts {
            access: loaded.access(),
            trashed: self.trashed_at.is_some(),
        }
    }
}

fn not_found() -> AppError {
    AppError::not_found("page not found")
}

fn invalid(error: page::PageError) -> AppError {
    AppError::invalid(error.to_string())
}

fn create_fingerprint(
    conversation: ConversationId,
    request: &CreatePageRequest,
    title: &str,
) -> [u8; 32] {
    crate::crypto::command_fingerprint(
        "create_page",
        &[
            request.page_id.as_uuid().as_bytes(),
            conversation.as_uuid().as_bytes(),
            title.as_bytes(),
            request.body.as_bytes(),
        ],
    )
}

/// Creates a page in a conversation. See [`CreatePageRequest`].
pub async fn create_page(
    pool: &PgPool,
    actor: UserId,
    conversation: ConversationId,
    request: CreatePageRequest,
) -> Result<Page, AppError> {
    let title = page::normalize_title(&request.title).map_err(invalid)?;
    page::check_body(&request.body).map_err(invalid)?;
    let fingerprint = create_fingerprint(conversation, &request, &title);

    let (mut tx, loaded) =
        conversations::begin_visible(pool, actor, conversation, Lock::Shared).await?;
    // A retried create finds its page, whoever can still see it.
    if let Some(existing) = fetch_row(&mut tx, request.page_id, false).await? {
        if existing.creator_id != actor.as_uuid() || existing.create_hash != fingerprint[..] {
            return Err(AppError::conflict(
                "this page id was already used for something different",
            ));
        }
        return existing.into_page();
    }
    let facts = PageFacts {
        access: loaded.access(),
        trashed: false,
    };
    if !facts.can_edit() {
        return Err(AppError::forbidden("you cannot create pages here"));
    }
    let row: PageRow = sqlx::query_as(concat!(
        "INSERT INTO pages (id, workspace_id, conversation_id, creator_id, updated_by, title, body, \
                            create_hash, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $4, $5, $6, $7, clock_timestamp(), clock_timestamp()) \
         RETURNING ",
        columns!()
    ))
    .bind(request.page_id.as_uuid())
    .bind(loaded.workspace_id.as_uuid())
    .bind(conversation.as_uuid())
    .bind(actor.as_uuid())
    .bind(&title)
    .bind(&request.body)
    .bind(&fingerprint[..])
    .fetch_one(&mut *tx)
    .await?;
    crate::page_audit::record(
        &mut tx,
        loaded.workspace_id,
        request.page_id,
        &title,
        actor,
        lazy_protocol::PageAuditAction::Created,
    )
    .await?;
    tx.commit().await?;
    row.into_page()
}

/// Lists a conversation's pages, or its trash.
pub async fn list_pages(
    pool: &PgPool,
    actor: UserId,
    conversation: ConversationId,
    trashed: bool,
) -> Result<PageList, AppError> {
    let (mut tx, _) = conversations::begin_visible(pool, actor, conversation, Lock::Shared).await?;
    let sql = if trashed {
        concat!(
            "SELECT ",
            columns!(),
            " FROM pages WHERE conversation_id = $1 AND trashed_at IS NOT NULL \
             ORDER BY trashed_at DESC, id DESC"
        )
    } else {
        concat!(
            "SELECT ",
            columns!(),
            " FROM pages WHERE conversation_id = $1 AND trashed_at IS NULL \
             ORDER BY updated_at DESC, id DESC"
        )
    };
    let rows: Vec<PageRow> = sqlx::query_as(sql)
        .bind(conversation.as_uuid())
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    let pages = rows
        .into_iter()
        .map(summarize)
        .collect::<Result<_, AppError>>()?;
    Ok(PageList { pages })
}

/// A page as listed: no body, only the start of it.
fn summarize(row: PageRow) -> Result<PageSummary, AppError> {
    let excerpt = page::excerpt(&row.body);
    let page = row.into_page()?;
    Ok(PageSummary {
        id: page.id,
        conversation_id: page.conversation_id,
        creator_id: page.creator_id,
        title: page.title,
        excerpt,
        revision: page.revision,
        created_at: page.created_at,
        updated_at: page.updated_at,
        trashed_at: page.trashed_at,
    })
}

/// Returns one page, trashed or not, to anyone who can read its channel.
pub async fn get_page(pool: &PgPool, actor: UserId, id: PageId) -> Result<Page, AppError> {
    let (mut tx, _, _) = begin_page(pool, actor, id).await?;
    let row = fetch_row(&mut tx, id, false).await?.ok_or_else(not_found)?;
    tx.commit().await?;
    row.into_page()
}

/// Changes a page's title and/or body. See [`UpdatePageRequest`].
pub async fn update_page(
    pool: &PgPool,
    actor: UserId,
    id: PageId,
    request: UpdatePageRequest,
) -> Result<Page, AppError> {
    let title = request
        .title
        .as_deref()
        .map(page::normalize_title)
        .transpose()
        .map_err(invalid)?;
    if let Some(body) = &request.body {
        page::check_body(body).map_err(invalid)?;
    }

    let (mut tx, loaded, _) = begin_page(pool, actor, id).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    let facts = row.facts(&loaded);
    if row.trashed_at.is_some() {
        return Err(AppError::forbidden("this page is in the trash"));
    }
    if !facts.can_edit() {
        return Err(AppError::forbidden("you cannot edit this page"));
    }
    if row.last_operation_id == Some(request.operation_id.as_uuid()) {
        // A save whose answer was lost, sent again: it already happened.
        tx.commit().await?;
        return row.into_page();
    }
    let current = u32::try_from(row.revision)
        .map_err(|_| AppError::internal("stored page revision is negative"))?;
    if request.base_revision != current {
        return Err(AppError::new(
            ErrorCode::StaleRevision,
            "the page has been changed since; fetch the current version",
        ));
    }

    let new_title = title.unwrap_or_else(|| row.title.clone());
    let new_body = match (&request.body, request.mode) {
        (None, _) => row.body.clone(),
        (Some(body), PageBodyMode::Replace) => body.clone(),
        (Some(body), PageBodyMode::Append) if body.is_empty() => row.body.clone(),
        (Some(body), PageBodyMode::Append) if row.body.is_empty() => body.clone(),
        (Some(body), PageBodyMode::Append) => format!("{}\n\n{body}", row.body),
    };
    page::check_body(&new_body).map_err(invalid)?;

    let changed = new_title != row.title || new_body != row.body;
    if changed {
        keep_version(&mut tx, id, PageVersionReason::Autosave).await?;
    }
    let updated: PageRow = sqlx::query_as(concat!(
        "UPDATE pages SET title = $2, body = $3, last_operation_id = $4, \
                revision = revision + $5, \
                updated_at = CASE WHEN $5 = 1 THEN clock_timestamp() ELSE updated_at END, \
                updated_by = CASE WHEN $5 = 1 THEN $6 ELSE updated_by END \
         WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id.as_uuid())
    .bind(&new_title)
    .bind(&new_body)
    .bind(request.operation_id.as_uuid())
    .bind(i32::from(changed))
    .bind(actor.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if changed {
        crate::page_audit::record(
            &mut tx,
            loaded.workspace_id,
            id,
            &new_title,
            actor,
            lazy_protocol::PageAuditAction::Updated,
        )
        .await?;
    }
    tx.commit().await?;
    updated.into_page()
}

/// Puts a page in the trash. Idempotent: a trashed page stays as it is.
pub async fn trash_page(pool: &PgPool, actor: UserId, id: PageId) -> Result<Page, AppError> {
    let (mut tx, loaded, _) = begin_page(pool, actor, id).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    let facts = row.facts(&loaded);
    if row.trashed_at.is_some() {
        // Anyone who could take it out of the trash may be told it is there.
        if !facts.can_restore() {
            return Err(AppError::forbidden("you cannot trash this page"));
        }
        tx.commit().await?;
        return row.into_page();
    }
    if !facts.can_trash() {
        return Err(AppError::forbidden("you cannot trash this page"));
    }
    let updated: PageRow = sqlx::query_as(concat!(
        "UPDATE pages SET trashed_at = clock_timestamp() WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    crate::page_audit::record(
        &mut tx,
        loaded.workspace_id,
        id,
        &row.title,
        actor,
        lazy_protocol::PageAuditAction::Trashed,
    )
    .await?;
    tx.commit().await?;
    updated.into_page()
}

/// Brings a page back from the trash. Idempotent: a live page stays as it is.
pub async fn restore_page(pool: &PgPool, actor: UserId, id: PageId) -> Result<Page, AppError> {
    let (mut tx, loaded, _) = begin_page(pool, actor, id).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    // Whoever could trash a page may bring it back (the same rule, as if it were in the trash).
    let facts = PageFacts {
        trashed: true,
        ..row.facts(&loaded)
    };
    if !facts.can_restore() {
        return Err(AppError::forbidden("you cannot restore this page"));
    }
    if row.trashed_at.is_none() {
        tx.commit().await?;
        return row.into_page();
    }
    let updated: PageRow = sqlx::query_as(concat!(
        "UPDATE pages SET trashed_at = NULL WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    crate::page_audit::record(
        &mut tx,
        loaded.workspace_id,
        id,
        &row.title,
        actor,
        lazy_protocol::PageAuditAction::Restored,
    )
    .await?;
    tx.commit().await?;
    updated.into_page()
}

/// Removes a trashed page for good. A page that is not in the trash is `invalid_request`.
pub async fn purge_page(pool: &PgPool, actor: UserId, id: PageId) -> Result<(), AppError> {
    let (mut tx, loaded, _) = begin_page(pool, actor, id).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    if row.trashed_at.is_none() {
        return Err(AppError::invalid(
            "only a page in the trash can be removed for good",
        ));
    }
    if !row.facts(&loaded).can_purge() {
        return Err(AppError::forbidden("you cannot remove this page"));
    }
    // Its files are no longer wanted: marked deleted, the cleanup removes their bytes.
    sqlx::query(
        "UPDATE attachments SET deleted_at = COALESCE(deleted_at, now()) WHERE page_id = $1",
    )
    .bind(id.as_uuid())
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM pages WHERE id = $1")
        .bind(id.as_uuid())
        .execute(&mut *tx)
        .await?;
    crate::page_audit::record(
        &mut tx,
        loaded.workspace_id,
        id,
        &row.title,
        actor,
        lazy_protocol::PageAuditAction::Purged,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Removes pages that have been in the trash longer than the retention period; returns how many.
pub async fn prune_trash(pool: &PgPool) -> Result<u64, AppError> {
    sqlx::query(
        "UPDATE attachments SET deleted_at = COALESCE(deleted_at, now()) \
         WHERE page_id IN (SELECT id FROM pages WHERE trashed_at IS NOT NULL \
                           AND trashed_at < clock_timestamp() - make_interval(days => $1))",
    )
    .bind(i32::try_from(page::TRASH_RETENTION_DAYS).unwrap_or(30))
    .execute(pool)
    .await?;
    let removed = sqlx::query(
        "DELETE FROM pages WHERE trashed_at IS NOT NULL \
         AND trashed_at < clock_timestamp() - make_interval(days => $1)",
    )
    .bind(i32::try_from(page::TRASH_RETENTION_DAYS).unwrap_or(30))
    .execute(pool)
    .await?
    .rows_affected();
    Ok(removed)
}

pub(crate) async fn fetch_row(
    conn: &mut PgConnection,
    id: PageId,
    lock: bool,
) -> Result<Option<PageRow>, AppError> {
    let sql = if lock {
        concat!(
            "SELECT ",
            columns!(),
            " FROM pages WHERE id = $1 FOR NO KEY UPDATE"
        )
    } else {
        concat!("SELECT ", columns!(), " FROM pages WHERE id = $1")
    };
    let row = sqlx::query_as(sql)
        .bind(id.as_uuid())
        .fetch_optional(conn)
        .await?;
    Ok(row)
}

/// Starts a transaction holding the page's channel and returns it with the person's relationship
/// to it. A page that does not exist, or whose channel the person cannot read, is `not_found`.
pub(crate) async fn begin_page(
    pool: &PgPool,
    actor: UserId,
    id: PageId,
) -> Result<(Transaction<'static, Postgres>, Loaded, ConversationId), AppError> {
    let conversation: Option<Uuid> =
        sqlx::query_scalar("SELECT conversation_id FROM pages WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_optional(pool)
            .await?;
    let conversation = conversation
        .map(ConversationId::from_uuid)
        .ok_or_else(not_found)?;
    let (tx, loaded) = conversations::begin_visible(pool, actor, conversation, Lock::Shared)
        .await
        .map_err(|error| match error {
            AppError::Api(api) if api.code == ErrorCode::NotFound => not_found(),
            other => other,
        })?;
    Ok((tx, loaded, conversation))
}

// --- Versions ----------------------------------------------------------------------------------

#[derive(sqlx::FromRow)]
struct VersionRow {
    id: Uuid,
    page_id: Uuid,
    user_id: Uuid,
    title: String,
    body: String,
    revision: i32,
    reason: String,
    created_at: OffsetDateTime,
}

macro_rules! version_columns {
    () => {
        "id, page_id, user_id, title, body, revision, reason, created_at"
    };
}

impl VersionRow {
    fn summary(&self) -> Result<PageVersionSummary, AppError> {
        Ok(PageVersionSummary {
            id: PageVersionId::from_uuid(self.id),
            page_id: PageId::from_uuid(self.page_id),
            user_id: UserId::from_uuid(self.user_id),
            title: self.title.clone(),
            revision: u32::try_from(self.revision)
                .map_err(|_| AppError::internal("stored version revision is negative"))?,
            reason: match self.reason.as_str() {
                "autosave" => PageVersionReason::Autosave,
                "pre_restore" => PageVersionReason::PreRestore,
                other => {
                    return Err(AppError::internal(format!(
                        "unknown version reason {other:?}"
                    )));
                }
            },
            created_at: Timestamp::from(self.created_at),
        })
    }

    fn into_version(self) -> Result<PageVersion, AppError> {
        Ok(PageVersion {
            summary: self.summary()?,
            body: self.body,
        })
    }
}

/// Keeps the page's current title and body as a version, inside the transaction that is about to
/// replace them. An `autosave` is kept only when none was kept in the last
/// [`page::VERSION_INTERVAL_SECS`] seconds and the page differs from the latest one kept; a
/// `pre_restore` is always kept. Then versions beyond [`page::MAX_VERSIONS`] are removed, oldest
/// first. The caller holds the page's row.
async fn keep_version(
    conn: &mut PgConnection,
    id: PageId,
    reason: PageVersionReason,
) -> Result<(), AppError> {
    let reason = match reason {
        PageVersionReason::Autosave => "autosave",
        PageVersionReason::PreRestore => "pre_restore",
    };
    sqlx::query(
        "INSERT INTO page_versions (id, page_id, user_id, title, body, revision, reason, created_at) \
         SELECT $1, p.id, p.updated_by, p.title, p.body, p.revision, $3, clock_timestamp() \
         FROM pages p \
         WHERE p.id = $2 \
           AND ($3 = 'pre_restore' OR ( \
                NOT EXISTS (SELECT 1 FROM page_versions v WHERE v.page_id = p.id \
                            AND v.created_at > clock_timestamp() - make_interval(secs => $4)) \
                AND NOT EXISTS (SELECT 1 FROM page_versions v WHERE v.page_id = p.id \
                                AND v.title = p.title AND v.body = p.body \
                                AND v.created_at = (SELECT max(created_at) FROM page_versions \
                                                    WHERE page_id = p.id))))",
    )
    .bind(PageVersionId::generate().as_uuid())
    .bind(id.as_uuid())
    .bind(reason)
    .bind(page::VERSION_INTERVAL_SECS as f64)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "DELETE FROM page_versions WHERE page_id = $1 AND id NOT IN ( \
             SELECT id FROM page_versions WHERE page_id = $1 \
             ORDER BY created_at DESC, id DESC LIMIT $2)",
    )
    .bind(id.as_uuid())
    .bind(page::MAX_VERSIONS)
    .execute(conn)
    .await?;
    Ok(())
}

/// Lists a page's kept versions, newest first, to anyone who can read its channel.
pub async fn list_versions(
    pool: &PgPool,
    actor: UserId,
    id: PageId,
) -> Result<PageVersionList, AppError> {
    let (mut tx, _, _) = begin_page(pool, actor, id).await?;
    let rows: Vec<VersionRow> = sqlx::query_as(concat!(
        "SELECT ",
        version_columns!(),
        " FROM page_versions WHERE page_id = $1 ORDER BY created_at DESC, id DESC"
    ))
    .bind(id.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let versions = rows
        .iter()
        .map(VersionRow::summary)
        .collect::<Result<_, _>>()?;
    Ok(PageVersionList { versions })
}

/// Returns one kept version, with its text. A version of another page is `not_found`.
pub async fn get_version(
    pool: &PgPool,
    actor: UserId,
    id: PageId,
    version: PageVersionId,
) -> Result<PageVersion, AppError> {
    let (mut tx, _, _) = begin_page(pool, actor, id).await?;
    let row = fetch_version(&mut tx, id, version).await?;
    tx.commit().await?;
    row.into_version()
}

async fn fetch_version(
    conn: &mut PgConnection,
    id: PageId,
    version: PageVersionId,
) -> Result<VersionRow, AppError> {
    sqlx::query_as(concat!(
        "SELECT ",
        version_columns!(),
        " FROM page_versions WHERE id = $1 AND page_id = $2"
    ))
    .bind(version.as_uuid())
    .bind(id.as_uuid())
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| AppError::not_found("version not found"))
}

/// Makes a kept version the page's current title and body. See [`RestorePageVersionRequest`].
pub async fn restore_version(
    pool: &PgPool,
    actor: UserId,
    id: PageId,
    version: PageVersionId,
    request: RestorePageVersionRequest,
) -> Result<Page, AppError> {
    let (mut tx, loaded, _) = begin_page(pool, actor, id).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    let facts = row.facts(&loaded);
    if row.trashed_at.is_some() {
        return Err(AppError::forbidden("this page is in the trash"));
    }
    if !facts.can_edit() {
        return Err(AppError::forbidden("you cannot edit this page"));
    }
    if row.last_operation_id == Some(request.operation_id.as_uuid()) {
        tx.commit().await?;
        return row.into_page();
    }
    let kept = fetch_version(&mut tx, id, version).await?;
    let current = u32::try_from(row.revision)
        .map_err(|_| AppError::internal("stored page revision is negative"))?;
    if request.base_revision != current {
        return Err(AppError::new(
            ErrorCode::StaleRevision,
            "the page has been changed since; fetch the current version",
        ));
    }
    let changed = kept.title != row.title || kept.body != row.body;
    if changed {
        keep_version(&mut tx, id, PageVersionReason::PreRestore).await?;
    }
    let updated: PageRow = sqlx::query_as(concat!(
        "UPDATE pages SET title = $2, body = $3, last_operation_id = $4, \
                revision = revision + $5, \
                updated_at = CASE WHEN $5 = 1 THEN clock_timestamp() ELSE updated_at END, \
                updated_by = CASE WHEN $5 = 1 THEN $6 ELSE updated_by END \
         WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id.as_uuid())
    .bind(&kept.title)
    .bind(&kept.body)
    .bind(request.operation_id.as_uuid())
    .bind(i32::from(changed))
    .bind(actor.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    crate::page_audit::record(
        &mut tx,
        loaded.workspace_id,
        id,
        &kept.title,
        actor,
        lazy_protocol::PageAuditAction::VersionRestored,
    )
    .await?;
    tx.commit().await?;
    updated.into_page()
}

// --- Moving and searching ------------------------------------------------------------------------

/// Most pages a search returns when it is not told, and the most it ever returns.
const SEARCH_DEFAULT: u32 = 25;
const SEARCH_MAX: u32 = 50;
/// Most candidates a search reads before leaving out the channels the person cannot read.
const SEARCH_CANDIDATES: i64 = 200;

/// Puts a page in another channel of its workspace. See [`MovePageRequest`].
pub async fn move_page(
    pool: &PgPool,
    actor: UserId,
    id: PageId,
    request: MovePageRequest,
) -> Result<Page, AppError> {
    let (mut tx, loaded, source) = begin_page(pool, actor, id).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    if row.trashed_at.is_some() {
        return Err(AppError::forbidden("this page is in the trash"));
    }
    if !row.facts(&loaded).can_edit() {
        return Err(AppError::forbidden("you cannot move this page"));
    }
    if row.last_operation_id == Some(request.operation_id.as_uuid()) {
        tx.commit().await?;
        return row.into_page();
    }
    let current = u32::try_from(row.revision)
        .map_err(|_| AppError::internal("stored page revision is negative"))?;
    if request.base_revision != current {
        return Err(AppError::new(
            ErrorCode::StaleRevision,
            "the page has been changed since; fetch the current version",
        ));
    }
    let target = request.conversation_id;
    let moved = target != source;
    if moved {
        // Hold the new channel for the rest of this transaction, so it cannot be archived or
        // left under the move.
        let found: Option<bool> =
            sqlx::query_scalar("SELECT true FROM conversations WHERE id = $1 FOR SHARE")
                .bind(target.as_uuid())
                .fetch_optional(&mut *tx)
                .await?;
        if found.is_none() {
            return Err(AppError::not_found("channel not found"));
        }
        let target_loaded = conversations::load(&mut tx, actor, target)
            .await?
            .filter(Loaded::can_read)
            .ok_or_else(|| AppError::not_found("channel not found"))?;
        if target_loaded.workspace_id != loaded.workspace_id {
            return Err(AppError::invalid(
                "a page can only move within its workspace",
            ));
        }
        if !target_loaded.access().can_post() {
            return Err(AppError::forbidden("you cannot add pages to that channel"));
        }
    }
    if moved {
        // Its files follow it, so they are readable by the people who can read the new channel.
        sqlx::query("UPDATE attachments SET conversation_id = $2 WHERE page_id = $1")
            .bind(id.as_uuid())
            .bind(target.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    let updated: PageRow = sqlx::query_as(concat!(
        "UPDATE pages SET conversation_id = $2, last_operation_id = $3, \
                revision = revision + $4, \
                updated_at = CASE WHEN $4 = 1 THEN clock_timestamp() ELSE updated_at END, \
                updated_by = CASE WHEN $4 = 1 THEN $5 ELSE updated_by END \
         WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id.as_uuid())
    .bind(target.as_uuid())
    .bind(request.operation_id.as_uuid())
    .bind(i32::from(moved))
    .bind(actor.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if moved {
        crate::page_audit::record(
            &mut tx,
            loaded.workspace_id,
            id,
            &row.title,
            actor,
            lazy_protocol::PageAuditAction::Moved,
        )
        .await?;
    }
    tx.commit().await?;
    updated.into_page()
}

/// Searches the pages of a workspace. See [`PageSearchQuery`].
pub async fn search_pages(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    query: &PageSearchQuery,
) -> Result<PageSearchResponse, AppError> {
    if crate::accounts::workspace_role(pool, workspace, actor)
        .await?
        .is_none()
    {
        return Err(AppError::not_found("workspace not found"));
    }
    let text = query.q.trim();
    if text.is_empty() {
        return Ok(PageSearchResponse { pages: Vec::new() });
    }
    let limit = query.limit.unwrap_or(SEARCH_DEFAULT).clamp(1, SEARCH_MAX) as usize;
    // The words of the text as a part-of-a-title pattern, with the characters LIKE reads as its
    // own escaped.
    let pattern = format!(
        "%{}%",
        text.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let rows: Vec<PageRow> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM pages \
         WHERE workspace_id = $1 AND trashed_at IS NULL \
           AND (search @@ websearch_to_tsquery('simple', $2) OR title ILIKE $3 ESCAPE '\\') \
         ORDER BY (title ILIKE $3 ESCAPE '\\') DESC, \
                  ts_rank(search, websearch_to_tsquery('simple', $2)) DESC, \
                  updated_at DESC, id DESC \
         LIMIT $4"
    ))
    .bind(workspace.as_uuid())
    .bind(text)
    .bind(&pattern)
    .bind(SEARCH_CANDIDATES)
    .fetch_all(pool)
    .await?;
    let mut tx = pool.begin().await?;
    let mut readable: std::collections::HashMap<Uuid, bool> = std::collections::HashMap::new();
    let mut pages = Vec::new();
    for row in rows {
        let ok = match readable.get(&row.conversation_id) {
            Some(ok) => *ok,
            None => {
                let ok = conversations::load(
                    &mut tx,
                    actor,
                    ConversationId::from_uuid(row.conversation_id),
                )
                .await?
                .is_some_and(|loaded| loaded.can_read());
                readable.insert(row.conversation_id, ok);
                ok
            }
        };
        if ok {
            pages.push(summarize(row)?);
            if pages.len() == limit {
                break;
            }
        }
    }
    tx.commit().await?;
    Ok(PageSearchResponse { pages })
}
