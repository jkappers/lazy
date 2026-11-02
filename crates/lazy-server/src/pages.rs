//! Pages (D42): markdown documents in a channel.
//!
//! Who may do what follows the channel (`lazy_domain::PageFacts`). Pages are fetched, not pushed:
//! a client asks for a channel's pages when it shows them, and learns of someone else's change
//! when its own save is answered `stale_revision`. Because no event is appended, a page change
//! takes no position in the workspace log (D3); two changes to one page exclude each other on the
//! page's row.

use lazy_domain::page::{self, PageFacts};
use lazy_domain::{ConversationId, PageId, Timestamp, UserId};
use lazy_protocol::{
    CreatePageRequest, ErrorCode, Page, PageBodyMode, PageList, PageSummary, UpdatePageRequest,
};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::conversations::{self, Loaded, Lock};
use crate::error::AppError;

#[derive(sqlx::FromRow)]
struct PageRow {
    id: Uuid,
    conversation_id: Uuid,
    creator_id: Uuid,
    title: String,
    body: String,
    revision: i32,
    last_operation_id: Option<Uuid>,
    create_hash: Vec<u8>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    trashed_at: Option<OffsetDateTime>,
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

    fn facts(&self, loaded: &Loaded) -> PageFacts {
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
        "INSERT INTO pages (id, workspace_id, conversation_id, creator_id, title, body, create_hash, \
                            created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, clock_timestamp(), clock_timestamp()) \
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
        .map(|row| {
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
        })
        .collect::<Result<_, AppError>>()?;
    Ok(PageList { pages })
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
    let updated: PageRow = sqlx::query_as(concat!(
        "UPDATE pages SET title = $2, body = $3, last_operation_id = $4, \
                revision = revision + $5, updated_at = CASE WHEN $5 = 1 THEN clock_timestamp() ELSE updated_at END \
         WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(id.as_uuid())
    .bind(&new_title)
    .bind(&new_body)
    .bind(request.operation_id.as_uuid())
    .bind(i32::from(changed))
    .fetch_one(&mut *tx)
    .await?;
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
    sqlx::query("DELETE FROM pages WHERE id = $1")
        .bind(id.as_uuid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Removes pages that have been in the trash longer than the retention period; returns how many.
pub async fn prune_trash(pool: &PgPool) -> Result<u64, AppError> {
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

async fn fetch_row(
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
async fn begin_page(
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
