//! The record of what happened to pages (D42, task 8.8): who created, changed, moved, trashed,
//! restored and removed them, and who added and removed their files.
//!
//! Written in the same transaction as the change where there is one. Edits by one person to one
//! page that follow each other within ten minutes are one entry, so autosave does not fill the
//! log. Read by the workspace's admins and owners only. Entries go after a year.

use lazy_domain::{PageId, Timestamp, UserId, WorkspaceId};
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
        _ => PageAuditAction::FileRemoved,
    }
}

/// Notes that `actor` did `action` to a page.
pub async fn record(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
    page: PageId,
    title: &str,
    actor: UserId,
    action: PageAuditAction,
) -> Result<(), AppError> {
    if action == PageAuditAction::Updated {
        // The same person's latest entry for this page, if it was an edit a moment ago, is
        // brought up to date instead of adding another.
        let merged = sqlx::query(
            "UPDATE page_audit SET created_at = clock_timestamp(), page_title = $3 \
             WHERE id = (SELECT id FROM page_audit WHERE page_id = $1 ORDER BY id DESC LIMIT 1) \
               AND actor_id = $2 AND action = 'updated' \
               AND created_at > clock_timestamp() - make_interval(mins => $4)",
        )
        .bind(page.as_uuid())
        .bind(actor.as_uuid())
        .bind(title)
        .bind(COLLAPSE_MINUTES)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        if merged > 0 {
            return Ok(());
        }
    }
    sqlx::query(
        "INSERT INTO page_audit (workspace_id, page_id, page_title, actor_id, action) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(workspace.as_uuid())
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
    let rows: Vec<(i64, Uuid, String, Uuid, String, time::OffsetDateTime)> = sqlx::query_as(
        "SELECT id, page_id, page_title, actor_id, action, created_at FROM page_audit \
         WHERE workspace_id = $1 AND ($2::uuid IS NULL OR page_id = $2) \
           AND ($3::bigint IS NULL OR id < $3) \
         ORDER BY id DESC LIMIT $4",
    )
    .bind(workspace.as_uuid())
    .bind(query.page.map(|page| page.as_uuid()))
    .bind(query.before)
    .bind(limit + 1)
    .fetch_all(&mut *conn)
    .await?;
    let more = rows.len() as i64 > limit;
    let entries: Vec<PageAuditEntry> = rows
        .into_iter()
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .map(|(id, page, title, actor, action, at)| PageAuditEntry {
            id,
            page_id: PageId::from_uuid(page),
            page_title: title,
            actor_id: UserId::from_uuid(actor),
            action: parse(&action),
            at: Timestamp::from_offset_date_time(at),
        })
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
