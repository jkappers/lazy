//! Pages (D55): markdown documents in a space (D56).
//!
//! Who may do what follows the page's space (`lazy_domain::PageFacts` over `SpaceFacts`). Pages
//! are fetched, not pushed: a client asks for the pages when it shows them, and learns of someone
//! else's change when its own save is answered `stale_revision`. Because no event is appended, a
//! page change takes no position in the workspace log (D3); two changes to one page exclude each
//! other on the page's row, and a change holds its space's row shared so the space cannot be
//! deleted, or the person's role changed, under it.

use std::collections::HashMap;

use lazy_domain::page::{self, PageFacts};
use lazy_domain::page_markdown::plain_excerpt;
use lazy_domain::{PageId, PageVersionId, SpaceId, Timestamp, UserId, WorkspaceId};
use lazy_protocol::{
    CreatePageRequest, ErrorCode, MAX_PAGES_LISTED, MovePageRequest, Page, PageBodyMode, PageList,
    PageListQuery, PageSearchQuery, PageSearchResponse, PageSummary, PageVersion, PageVersionList,
    PageVersionReason, PageVersionSummary, RestorePageVersionRequest, UpdatePageRequest,
};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::AppError;
use crate::spaces::{self, Loaded, Lock};

#[derive(sqlx::FromRow)]
pub(crate) struct PageRow {
    pub(crate) id: Uuid,
    pub(crate) space_id: Uuid,
    pub(crate) creator_id: Uuid,
    pub(crate) title: String,
    body: String,
    revision: i32,
    last_operation_id: Option<Uuid>,
    create_hash: Vec<u8>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    updated_by: Uuid,
    pub(crate) trashed_at: Option<OffsetDateTime>,
}

/// The columns of [`PageRow`], as a literal so queries can be built with `concat!`.
macro_rules! columns {
    () => {
        "id, space_id, creator_id, title, body, revision, last_operation_id, create_hash, \
         created_at, updated_at, updated_by, trashed_at"
    };
}

impl PageRow {
    pub(crate) fn into_page(self, space: &Loaded, actor: UserId) -> Result<Page, AppError> {
        let facts = self.facts(space, actor);
        Ok(Page {
            id: PageId::from_uuid(self.id),
            space_id: SpaceId::from_uuid(self.space_id),
            space_name: space.name().to_owned(),
            creator_id: UserId::from_uuid(self.creator_id),
            title: self.title,
            body: self.body,
            revision: u32::try_from(self.revision)
                .map_err(|_| AppError::internal("stored page revision is negative"))?,
            created_at: Timestamp::from(self.created_at),
            updated_at: Timestamp::from(self.updated_at),
            updated_by: UserId::from_uuid(self.updated_by),
            trashed_at: self.trashed_at.map(Timestamp::from),
            can_edit: facts.space.can_edit(),
            can_purge: PageFacts {
                trashed: true,
                ..facts
            }
            .can_purge(),
        })
    }

    pub(crate) fn facts(&self, space: &Loaded, actor: UserId) -> PageFacts {
        PageFacts {
            space: space.facts,
            is_creator: self.creator_id == actor.as_uuid(),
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
    space: Option<SpaceId>,
    request: &CreatePageRequest,
    title: &str,
) -> [u8; 32] {
    let space = space
        .map(|space| *space.as_uuid().as_bytes())
        .unwrap_or_default();
    crate::crypto::command_fingerprint(
        "create_page",
        &[
            request.page_id.as_uuid().as_bytes(),
            &space,
            title.as_bytes(),
            request.body.as_bytes(),
        ],
    )
}

/// Creates a page in a space of the workspace, or in the person's personal space. See
/// [`CreatePageRequest`].
pub async fn create_page(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    request: CreatePageRequest,
) -> Result<Page, AppError> {
    let title = page::normalize_title(&request.title).map_err(invalid)?;
    page::check_body(&request.body).map_err(invalid)?;
    let fingerprint = create_fingerprint(request.space_id, &request, &title);

    let mut tx = pool.begin().await?;
    // A retried create finds its page, if the person can still see it.
    if let Some(existing) = fetch_row(&mut tx, request.page_id, false).await? {
        if existing.creator_id != actor.as_uuid() || existing.create_hash != fingerprint[..] {
            return Err(AppError::conflict(
                "this page id was already used for something different",
            ));
        }
        let space = spaces::load_visible(&mut tx, actor, existing.space_id, Lock::None)
            .await
            .map_err(|_| not_found())?;
        tx.commit().await?;
        return existing.into_page(&space, actor);
    }
    let space = match request.space_id {
        Some(space) => spaces::load_visible(&mut tx, actor, space.as_uuid(), Lock::Share).await?,
        None => spaces::ensure_personal(&mut tx, actor, workspace).await?,
    };
    if space.workspace() != workspace {
        return Err(spaces_not_found());
    }
    if !space.facts.can_edit() {
        return Err(AppError::forbidden("you cannot add pages to this space"));
    }
    let row: PageRow = sqlx::query_as(concat!(
        "INSERT INTO pages (id, workspace_id, space_id, creator_id, updated_by, title, body, \
                            create_hash, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $4, $5, $6, $7, clock_timestamp(), clock_timestamp()) \
         RETURNING ",
        columns!()
    ))
    .bind(request.page_id.as_uuid())
    .bind(workspace.as_uuid())
    .bind(space.id().as_uuid())
    .bind(actor.as_uuid())
    .bind(&title)
    .bind(&request.body)
    .bind(&fingerprint[..])
    .fetch_one(&mut *tx)
    .await?;
    crate::page_audit::record(
        &mut tx,
        &space,
        request.page_id,
        &title,
        actor,
        lazy_protocol::PageAuditAction::Created,
    )
    .await?;
    tx.commit().await?;
    row.into_page(&space, actor)
}

fn spaces_not_found() -> AppError {
    AppError::not_found("space not found")
}

/// Lists the pages of the spaces the person can see (or of one of them), or the trash.
pub async fn list_pages(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    query: &PageListQuery,
) -> Result<PageList, AppError> {
    let mut tx = pool.begin().await?;
    let mut visible = spaces::visible_by_id(&mut tx, actor, workspace).await?;
    if let Some(space) = query.space {
        let one = visible
            .remove(&space.as_uuid())
            .ok_or_else(spaces_not_found)?;
        visible = HashMap::from([(space.as_uuid(), one)]);
    }
    let ids: Vec<Uuid> = visible.keys().copied().collect();
    let sql = if query.trashed {
        concat!(
            "SELECT ",
            columns!(),
            " FROM pages WHERE workspace_id = $1 AND space_id = ANY($2) \
               AND trashed_at IS NOT NULL \
             ORDER BY trashed_at DESC, id DESC LIMIT $3"
        )
    } else {
        concat!(
            "SELECT ",
            columns!(),
            " FROM pages WHERE workspace_id = $1 AND space_id = ANY($2) AND trashed_at IS NULL \
             ORDER BY updated_at DESC, id DESC LIMIT $3"
        )
    };
    let rows: Vec<PageRow> = sqlx::query_as(sql)
        .bind(workspace.as_uuid())
        .bind(&ids)
        .bind(i64::from(MAX_PAGES_LISTED))
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    let pages = rows
        .into_iter()
        .filter_map(|row| {
            let space = visible.get(&row.space_id)?;
            Some(summarize(row, space, actor))
        })
        .collect::<Result<_, AppError>>()?;
    Ok(PageList { pages })
}

/// A page as listed: no body, only the start of it as plain text.
pub(crate) fn summarize(
    row: PageRow,
    space: &Loaded,
    actor: UserId,
) -> Result<PageSummary, AppError> {
    let excerpt = plain_excerpt(&row.title, &row.body, page::EXCERPT_CHARS);
    let page = row.into_page(space, actor)?;
    Ok(PageSummary {
        id: page.id,
        space_id: page.space_id,
        space_name: page.space_name,
        creator_id: page.creator_id,
        title: page.title,
        excerpt,
        revision: page.revision,
        created_at: page.created_at,
        updated_at: page.updated_at,
        updated_by: page.updated_by,
        trashed_at: page.trashed_at,
        can_edit: page.can_edit,
        can_purge: page.can_purge,
    })
}

/// Returns one page, trashed or not, to anyone who can read its space.
pub async fn get_page(pool: &PgPool, actor: UserId, id: PageId) -> Result<Page, AppError> {
    let (mut tx, space) = begin_page(pool, actor, id, Lock::None).await?;
    let row = fetch_row(&mut tx, id, false).await?.ok_or_else(not_found)?;
    tx.commit().await?;
    row.into_page(&space, actor)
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

    let (mut tx, space) = begin_page(pool, actor, id, Lock::Share).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    let facts = row.facts(&space, actor);
    if row.trashed_at.is_some() {
        return Err(AppError::forbidden("this page is in the trash"));
    }
    if !facts.can_edit() {
        return Err(AppError::forbidden("you cannot edit this page"));
    }
    if row.last_operation_id == Some(request.operation_id.as_uuid()) {
        // A save whose answer was lost, sent again: it already happened.
        tx.commit().await?;
        return row.into_page(&space, actor);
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
            &space,
            id,
            &new_title,
            actor,
            lazy_protocol::PageAuditAction::Updated,
        )
        .await?;
    }
    tx.commit().await?;
    updated.into_page(&space, actor)
}

/// Puts a page in the trash. Idempotent: a trashed page stays as it is.
pub async fn trash_page(pool: &PgPool, actor: UserId, id: PageId) -> Result<Page, AppError> {
    let (mut tx, space) = begin_page(pool, actor, id, Lock::Share).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    let facts = row.facts(&space, actor);
    if row.trashed_at.is_some() {
        // Anyone who could take it out of the trash may be told it is there.
        if !facts.can_restore() {
            return Err(AppError::forbidden("you cannot trash this page"));
        }
        tx.commit().await?;
        return row.into_page(&space, actor);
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
        &space,
        id,
        &row.title,
        actor,
        lazy_protocol::PageAuditAction::Trashed,
    )
    .await?;
    tx.commit().await?;
    updated.into_page(&space, actor)
}

/// Brings a page back from the trash. Idempotent: a live page stays as it is.
pub async fn restore_page(pool: &PgPool, actor: UserId, id: PageId) -> Result<Page, AppError> {
    let (mut tx, space) = begin_page(pool, actor, id, Lock::Share).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    // Whoever could trash a page may bring it back (the same rule, as if it were in the trash).
    let facts = PageFacts {
        trashed: true,
        ..row.facts(&space, actor)
    };
    if !facts.can_restore() {
        return Err(AppError::forbidden("you cannot restore this page"));
    }
    if row.trashed_at.is_none() {
        tx.commit().await?;
        return row.into_page(&space, actor);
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
        &space,
        id,
        &row.title,
        actor,
        lazy_protocol::PageAuditAction::Restored,
    )
    .await?;
    tx.commit().await?;
    updated.into_page(&space, actor)
}

/// Removes a trashed page for good. A page that is not in the trash is `invalid_request`.
pub async fn purge_page(pool: &PgPool, actor: UserId, id: PageId) -> Result<(), AppError> {
    let (mut tx, space) = begin_page(pool, actor, id, Lock::Share).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    if row.trashed_at.is_none() {
        return Err(AppError::invalid(
            "only a page in the trash can be removed for good",
        ));
    }
    if !row.facts(&space, actor).can_purge() {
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
        &space,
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

/// Starts a transaction holding the page's space as `lock` says and returns it with the person's
/// relationship to it. A page that does not exist, or whose space the person cannot read, is
/// `not_found`.
pub(crate) async fn begin_page(
    pool: &PgPool,
    actor: UserId,
    id: PageId,
    lock: Lock,
) -> Result<(Transaction<'static, Postgres>, Loaded), AppError> {
    let mut tx = pool.begin().await?;
    let space: Option<Uuid> = sqlx::query_scalar("SELECT space_id FROM pages WHERE id = $1")
        .bind(id.as_uuid())
        .fetch_optional(&mut *tx)
        .await?;
    let space = space.ok_or_else(not_found)?;
    let loaded = spaces::load_visible(&mut tx, actor, space, lock)
        .await
        .map_err(|_| not_found())?;
    // The page may have moved between reading its space and holding it: read again under the hold.
    let now: Option<Uuid> = sqlx::query_scalar("SELECT space_id FROM pages WHERE id = $1")
        .bind(id.as_uuid())
        .fetch_optional(&mut *tx)
        .await?;
    if now != Some(space) {
        return Err(AppError::conflict("the page moved; try again"));
    }
    Ok((tx, loaded))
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

/// Lists a page's kept versions, newest first, to anyone who can read its space.
pub async fn list_versions(
    pool: &PgPool,
    actor: UserId,
    id: PageId,
) -> Result<PageVersionList, AppError> {
    let (mut tx, _) = begin_page(pool, actor, id, Lock::None).await?;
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
    let (mut tx, _) = begin_page(pool, actor, id, Lock::None).await?;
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
    let (mut tx, space) = begin_page(pool, actor, id, Lock::Share).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    let facts = row.facts(&space, actor);
    if row.trashed_at.is_some() {
        return Err(AppError::forbidden("this page is in the trash"));
    }
    if !facts.can_edit() {
        return Err(AppError::forbidden("you cannot edit this page"));
    }
    if row.last_operation_id == Some(request.operation_id.as_uuid()) {
        tx.commit().await?;
        return row.into_page(&space, actor);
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
        &space,
        id,
        &kept.title,
        actor,
        lazy_protocol::PageAuditAction::VersionRestored,
    )
    .await?;
    tx.commit().await?;
    updated.into_page(&space, actor)
}

// --- Moving and searching ------------------------------------------------------------------------

/// Most pages a search returns when it is not told, and the most it ever returns.
const SEARCH_DEFAULT: u32 = 25;
const SEARCH_MAX: u32 = 50;

/// Puts a page in another space of its workspace. See [`MovePageRequest`].
pub async fn move_page(
    pool: &PgPool,
    actor: UserId,
    id: PageId,
    request: MovePageRequest,
) -> Result<Page, AppError> {
    let (mut tx, space) = begin_page(pool, actor, id, Lock::Share).await?;
    let row = fetch_row(&mut tx, id, true).await?.ok_or_else(not_found)?;
    if row.trashed_at.is_some() {
        return Err(AppError::forbidden("this page is in the trash"));
    }
    if !row.facts(&space, actor).can_edit() {
        return Err(AppError::forbidden("you cannot move this page"));
    }
    if row.last_operation_id == Some(request.operation_id.as_uuid()) {
        tx.commit().await?;
        return row.into_page(&space, actor);
    }
    let current = u32::try_from(row.revision)
        .map_err(|_| AppError::internal("stored page revision is negative"))?;
    if request.base_revision != current {
        return Err(AppError::new(
            ErrorCode::StaleRevision,
            "the page has been changed since; fetch the current version",
        ));
    }
    let moved = request.space_id != space.id();
    let target = if moved {
        // Held for the rest of this transaction, so it cannot be deleted under the move.
        let target =
            spaces::load_visible(&mut tx, actor, request.space_id.as_uuid(), Lock::Share).await?;
        if target.workspace() != space.workspace() {
            return Err(AppError::invalid(
                "a page can only move within its workspace",
            ));
        }
        if !target.facts.can_edit() {
            return Err(AppError::forbidden("you cannot add pages to that space"));
        }
        target
    } else {
        space.clone()
    };
    let updated: PageRow = sqlx::query_as(concat!(
        "UPDATE pages SET space_id = $2, last_operation_id = $3, \
                revision = revision + $4, \
                updated_at = CASE WHEN $4 = 1 THEN clock_timestamp() ELSE updated_at END, \
                updated_by = CASE WHEN $4 = 1 THEN $5 ELSE updated_by END \
         WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id.as_uuid())
    .bind(target.id().as_uuid())
    .bind(request.operation_id.as_uuid())
    .bind(i32::from(moved))
    .bind(actor.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if moved {
        crate::page_audit::record(
            &mut tx,
            &target,
            id,
            &row.title,
            actor,
            lazy_protocol::PageAuditAction::Moved,
        )
        .await?;
    }
    tx.commit().await?;
    updated.into_page(&target, actor)
}

/// Searches the pages of a workspace. See [`PageSearchQuery`].
pub async fn search_pages(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    query: &PageSearchQuery,
) -> Result<PageSearchResponse, AppError> {
    let mut conn = pool.acquire().await?;
    let visible = spaces::visible_by_id(&mut conn, actor, workspace).await?;
    let text = query.q.trim();
    if text.is_empty() {
        return Ok(PageSearchResponse { pages: Vec::new() });
    }
    let limit = query.limit.unwrap_or(SEARCH_DEFAULT).clamp(1, SEARCH_MAX);
    // The words of the text as a part-of-a-title pattern, with the characters LIKE reads as its
    // own escaped.
    let pattern = format!(
        "%{}%",
        text.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let ids: Vec<Uuid> = visible.keys().copied().collect();
    let rows: Vec<PageRow> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM pages \
         WHERE workspace_id = $1 AND space_id = ANY($5) AND trashed_at IS NULL \
           AND (search @@ websearch_to_tsquery('simple', $2) OR title ILIKE $3 ESCAPE '\\') \
         ORDER BY (title ILIKE $3 ESCAPE '\\') DESC, \
                  ts_rank(search, websearch_to_tsquery('simple', $2)) DESC, \
                  updated_at DESC, id DESC \
         LIMIT $4"
    ))
    .bind(workspace.as_uuid())
    .bind(text)
    .bind(&pattern)
    .bind(i64::from(limit))
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let pages = rows
        .into_iter()
        .filter_map(|row| {
            let space = visible.get(&row.space_id)?;
            Some(summarize(row, space, actor))
        })
        .collect::<Result<_, AppError>>()?;
    Ok(PageSearchResponse { pages })
}
