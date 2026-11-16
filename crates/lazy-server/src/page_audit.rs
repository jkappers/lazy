//! The record of what happened to pages and spaces (D55, D56, task 8.8): who created, changed,
//! moved, trashed, restored and removed pages, who added and removed their files, and who made,
//! changed, and deleted spaces and set their members.
//!
//! Written in the same transaction as the change where there is one. Edits by one person to one
//! page that follow each other within ten minutes are one entry, so autosave does not fill the
//! log. Read by the workspace's admins and owners only, and never what happened in someone else's
//! personal space. Entries go after a year.

use lazy_domain::{PageId, SpaceId, Timestamp, UserId, WorkspaceId};
use lazy_protocol::{PageAuditAction, PageAuditEntry, PageAuditList, PageAuditQuery};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::error::AppError;

/// Edits closer together than this, by one person to one page, are one entry.
const COLLAPSE_MINUTES: i32 = 10;
/// How long entries are kept.
pub const RETENTION_DAYS: i32 = 365;
const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 100;

fn name(action: PageAuditAction) -> &'static str {
    match action {
        PageAuditAction::Created => "created",
        PageAuditAction::Updated => "updated",
        PageAuditAction::Moved => "moved",
        PageAuditAction::Trashed => "trashed",
        PageAuditAction::Restored => "restored",
        PageAuditAction::Purged => "purged",
        PageAuditAction::VersionRestored => "version_restored",
        PageAuditAction::FileAdded => "file_added",
        PageAuditAction::FileRemoved => "file_removed",
        PageAuditAction::SpaceCreated => "space_created",
        PageAuditAction::SpaceUpdated => "space_updated",
        PageAuditAction::SpaceMemberSet => "space_member_set",
        PageAuditAction::SpaceDeleted => "space_deleted",
        // Never written: it stands for what a newer server wrote.
        PageAuditAction::Unknown => "unknown",
    }
}

fn parse(name: &str) -> PageAuditAction {
    match name {
        "created" => PageAuditAction::Created,
        "updated" => PageAuditAction::Updated,
        "moved" => PageAuditAction::Moved,
        "trashed" => PageAuditAction::Trashed,
        "restored" => PageAuditAction::Restored,
        "purged" => PageAuditAction::Purged,
        "version_restored" => PageAuditAction::VersionRestored,
        "file_added" => PageAuditAction::FileAdded,
        "file_removed" => PageAuditAction::FileRemoved,
        "space_created" => PageAuditAction::SpaceCreated,
        "space_updated" => PageAuditAction::SpaceUpdated,
        "space_member_set" => PageAuditAction::SpaceMemberSet,
        "space_deleted" => PageAuditAction::SpaceDeleted,
        _ => PageAuditAction::Unknown,
    }
}

/// Notes that `actor` did `action` to the space itself.
pub(crate) async fn record_space(
    conn: &mut PgConnection,
    space: &crate::spaces::Loaded,
    actor: UserId,
    action: PageAuditAction,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO page_audit (workspace_id, space_id, space_name, actor_id, action) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(space.workspace().as_uuid())
    .bind(space.id().as_uuid())
    .bind(space.name())
    .bind(actor.as_uuid())
    .bind(name(action))
    .execute(conn)
    .await?;
    Ok(())
}

/// Notes that `actor` did `action` to a page in `space`.
pub(crate) async fn record(
    conn: &mut PgConnection,
    space: &crate::spaces::Loaded,
    page: PageId,
    title: &str,
    actor: UserId,
    action: PageAuditAction,
) -> Result<(), AppError> {
    if action == PageAuditAction::Updated {
        // The same person's latest entry for this page, if it was an edit a moment ago, is
        // brought up to date instead of adding another.
        let merged = sqlx::query(
            "UPDATE page_audit SET created_at = clock_timestamp(), page_title = $3, \
                    space_id = $5, space_name = $6 \
             WHERE id = (SELECT id FROM page_audit WHERE page_id = $1 ORDER BY id DESC LIMIT 1) \
               AND actor_id = $2 AND action = 'updated' \
               AND created_at > clock_timestamp() - make_interval(mins => $4)",
        )
        .bind(page.as_uuid())
        .bind(actor.as_uuid())
        .bind(title)
        .bind(COLLAPSE_MINUTES)
        .bind(space.id().as_uuid())
        .bind(space.name())
        .execute(&mut *conn)
        .await?
        .rows_affected();
        if merged > 0 {
            return Ok(());
        }
    }
    sqlx::query(
        "INSERT INTO page_audit (workspace_id, space_id, space_name, page_id, page_title, \
                                 actor_id, action) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(space.workspace().as_uuid())
    .bind(space.id().as_uuid())
    .bind(space.name())
    .bind(page.as_uuid())
    .bind(title)
    .bind(actor.as_uuid())
    .bind(name(action))
    .execute(conn)
    .await?;
    Ok(())
}

/// Lists the workspace's entries, newest first. Admins and owners only.
pub async fn list(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    query: &PageAuditQuery,
) -> Result<PageAuditList, AppError> {
    let mut conn = pool.acquire().await?;
    crate::github::require_admin(&mut conn, workspace, actor).await?;
    let limit = i64::from(query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT));
    type Row = (
        i64,
        Uuid,
        String,
        Option<Uuid>,
        Option<String>,
        Uuid,
        String,
        time::OffsetDateTime,
    );
    // Someone else's personal space is theirs alone, admins included: its entries are left out.
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT a.id, a.space_id, a.space_name, a.page_id, a.page_title, a.actor_id, a.action, \
                a.created_at \
         FROM page_audit a \
         WHERE a.workspace_id = $1 AND ($2::uuid IS NULL OR a.page_id = $2) \
           AND ($3::bigint IS NULL OR a.id < $3) \
           AND NOT EXISTS (SELECT 1 FROM spaces s WHERE s.id = a.space_id \
                           AND s.owner_id IS NOT NULL AND s.owner_id <> $5) \
         ORDER BY a.id DESC LIMIT $4",
    )
    .bind(workspace.as_uuid())
    .bind(query.page.map(|page| page.as_uuid()))
    .bind(query.before)
    .bind(limit + 1)
    .bind(actor.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let more = rows.len() as i64 > limit;
    let entries: Vec<PageAuditEntry> = rows
        .into_iter()
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .map(
            |(id, space, space_name, page, title, actor, action, at)| PageAuditEntry {
                id,
                space_id: SpaceId::from_uuid(space),
                space_name,
                page_id: page.map(PageId::from_uuid),
                page_title: title,
                actor_id: UserId::from_uuid(actor),
                action: parse(&action),
                at: Timestamp::from_offset_date_time(at),
            },
        )
        .collect();
    let next = if more {
        entries.last().map(|entry| entry.id)
    } else {
        None
    };
    Ok(PageAuditList { entries, next })
}

/// Removes entries older than the retention period; returns how many.
pub async fn prune(pool: &PgPool) -> Result<u64, AppError> {
    Ok(
        sqlx::query("DELETE FROM page_audit WHERE created_at < now() - make_interval(days => $1)")
            .bind(RETENTION_DAYS)
            .execute(pool)
            .await?
            .rows_affected(),
    )
}
