//! Spaces (D56): where pages live.
//!
//! Who may do what is `lazy_domain::SpaceFacts`; this module loads the facts and keeps the rules
//! that need the database: one personal space per person, at least one manager per shared space,
//! and no deleting a space that has pages. Every list of pages, files, notes, or audit entries
//! asks [`visible`] which spaces the person can see and keeps to those.
//!
//! A change to a space holds its row (`FOR UPDATE`); a change to a page holds its space's row
//! shared (`FOR SHARE`), so a space cannot be deleted, or a member's role changed, under a page
//! write that checked it.

use std::collections::HashMap;

use lazy_domain::space::{self, SpaceError};
use lazy_domain::{
    SpaceFacts, SpaceId, SpaceKind, SpaceRole, SpaceVisibility, Timestamp, UserId, WorkspaceId,
    WorkspaceRole,
};
use lazy_protocol::{
    CreateSpaceRequest, PageAuditAction, SetSpaceMemberRequest, Space, SpaceList, SpaceMember,
    SpaceResponse, UpdateSpaceRequest,
};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::access;
use crate::error::AppError;

/// What a personal space is called until its owner renames it.
pub const PERSONAL_NAME: &str = "My space";

#[derive(sqlx::FromRow, Debug, Clone)]
pub(crate) struct SpaceRow {
    pub(crate) id: Uuid,
    pub(crate) workspace_id: Uuid,
    pub(crate) name: String,
    visibility: String,
    pub(crate) owner_id: Option<Uuid>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
}

macro_rules! columns {
    ($alias:literal) => {
        concat!(
            $alias,
            ".id, ",
            $alias,
            ".workspace_id, ",
            $alias,
            ".name, ",
            $alias,
            ".visibility, ",
            $alias,
            ".owner_id, ",
            $alias,
            ".created_by, ",
            $alias,
            ".create_hash, ",
            $alias,
            ".created_at, ",
            $alias,
            ".updated_at"
        )
    };
}

impl SpaceRow {
    fn visibility(&self) -> Result<SpaceVisibility, AppError> {
        SpaceVisibility::parse(&self.visibility)
            .ok_or_else(|| AppError::internal("stored space visibility is unknown"))
    }

    pub(crate) fn workspace(&self) -> WorkspaceId {
        WorkspaceId::from_uuid(self.workspace_id)
    }
}

/// A space and one person's relationship to it.
#[derive(Debug, Clone)]
pub(crate) struct Loaded {
    pub(crate) row: SpaceRow,
    pub(crate) facts: SpaceFacts,
    pub(crate) member_role: Option<SpaceRole>,
}

impl Loaded {
    pub(crate) fn id(&self) -> SpaceId {
        SpaceId::from_uuid(self.row.id)
    }

    pub(crate) fn workspace(&self) -> WorkspaceId {
        self.row.workspace()
    }

    pub(crate) fn name(&self) -> &str {
        &self.row.name
    }
}

fn facts_of(
    row: &SpaceRow,
    actor: UserId,
    workspace_role: Option<WorkspaceRole>,
    member_role: Option<SpaceRole>,
) -> Result<SpaceFacts, AppError> {
    let kind = match row.owner_id {
        Some(owner) => SpaceKind::Personal {
            is_owner: owner == actor.as_uuid(),
        },
        None => SpaceKind::Shared(row.visibility()?),
    };
    Ok(SpaceFacts {
        workspace_role,
        kind,
        member_role: if row.owner_id.is_some() {
            None
        } else {
            member_role
        },
    })
}

fn parse_role(stored: Option<String>) -> Result<Option<SpaceRole>, AppError> {
    stored
        .map(|role| {
            SpaceRole::parse(&role)
                .ok_or_else(|| AppError::internal("stored space role is unknown"))
        })
        .transpose()
}

#[derive(sqlx::FromRow)]
struct RowWithRole {
    #[sqlx(flatten)]
    row: SpaceRow,
    member_role: Option<String>,
}

/// How a load holds the space's row until the transaction ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lock {
    None,
    /// Writing a page in it: the space stays as it is (not deleted, roles unchanged).
    Share,
    /// Changing the space itself.
    Update,
}

/// The space and the person's relationship to it, whatever that is; `None` if there is no such
/// space.
pub(crate) async fn load(
    conn: &mut PgConnection,
    actor: UserId,
    id: Uuid,
    lock: Lock,
) -> Result<Option<Loaded>, AppError> {
    let sql = match lock {
        Lock::None => concat!("SELECT ", columns!("s"), " FROM spaces s WHERE s.id = $1"),
        Lock::Share => concat!(
            "SELECT ",
            columns!("s"),
            " FROM spaces s WHERE s.id = $1 FOR SHARE"
        ),
        Lock::Update => concat!(
            "SELECT ",
            columns!("s"),
            " FROM spaces s WHERE s.id = $1 FOR UPDATE"
        ),
    };
    let Some(row): Option<SpaceRow> = sqlx::query_as(sql)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
    else {
        return Ok(None);
    };
    let workspace_role = access::active_role(conn, row.workspace(), actor).await?;
    let member_role: Option<String> =
        sqlx::query_scalar("SELECT role FROM space_members WHERE space_id = $1 AND user_id = $2")
            .bind(id)
            .bind(actor.as_uuid())
            .fetch_optional(&mut *conn)
            .await?;
    let member_role = parse_role(member_role)?;
    let facts = facts_of(&row, actor, workspace_role, member_role)?;
    Ok(Some(Loaded {
        row,
        facts,
        member_role: facts.member_role,
    }))
}

fn not_found() -> AppError {
    AppError::not_found("space not found")
}

/// [`load`], or `not_found` when there is no such space or the person cannot see it.
pub(crate) async fn load_visible(
    conn: &mut PgConnection,
    actor: UserId,
    id: Uuid,
    lock: Lock,
) -> Result<Loaded, AppError> {
    load(conn, actor, id, lock)
        .await?
        .filter(|loaded| loaded.facts.can_view())
        .ok_or_else(not_found)
}

/// Every space of the workspace the person can see, their personal space first and then by name.
/// The person must be an active member (else `not_found`). Their personal space is included only
/// if it exists; see [`ensure_personal`].
pub(crate) async fn visible(
    conn: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<Vec<Loaded>, AppError> {
    let role = access::require_member(conn, workspace, actor).await?;
    let rows: Vec<RowWithRole> = sqlx::query_as(concat!(
        "SELECT ",
        columns!("s"),
        ", m.role AS member_role FROM spaces s \
         LEFT JOIN space_members m ON m.space_id = s.id AND m.user_id = $2 \
         WHERE s.workspace_id = $1 AND (s.owner_id IS NULL OR s.owner_id = $2) \
         ORDER BY (s.owner_id IS NULL), lower(s.name), s.id"
    ))
    .bind(workspace.as_uuid())
    .bind(actor.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let mut spaces = Vec::with_capacity(rows.len());
    for RowWithRole { row, member_role } in rows {
        let member_role = parse_role(member_role)?;
        let facts = facts_of(&row, actor, Some(role), member_role)?;
        if facts.can_view() {
            spaces.push(Loaded {
                row,
                facts,
                member_role: facts.member_role,
            });
        }
    }
    Ok(spaces)
}

/// [`visible`] keyed by id.
pub(crate) async fn visible_by_id(
    conn: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<HashMap<Uuid, Loaded>, AppError> {
    Ok(visible(conn, actor, workspace)
        .await?
        .into_iter()
        .map(|loaded| (loaded.row.id, loaded))
        .collect())
}

/// The person's personal space in the workspace, made now if they have none. The person must be
/// an active member.
pub(crate) async fn ensure_personal(
    conn: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<Loaded, AppError> {
    access::require_member(conn, workspace, actor).await?;
    sqlx::query(
        "INSERT INTO spaces (id, workspace_id, name, visibility, owner_id, created_by, \
                             created_at, updated_at) \
         VALUES ($1, $2, $3, 'private', $4, $4, clock_timestamp(), clock_timestamp()) \
         ON CONFLICT (workspace_id, owner_id) WHERE owner_id IS NOT NULL DO NOTHING",
    )
    .bind(SpaceId::generate().as_uuid())
    .bind(workspace.as_uuid())
    .bind(PERSONAL_NAME)
    .bind(actor.as_uuid())
    .execute(&mut *conn)
    .await?;
    let id: Uuid =
        sqlx::query_scalar("SELECT id FROM spaces WHERE workspace_id = $1 AND owner_id = $2")
            .bind(workspace.as_uuid())
            .bind(actor.as_uuid())
            .fetch_one(&mut *conn)
            .await?;
    load_visible(conn, actor, id, Lock::None).await
}

#[derive(sqlx::FromRow, Default)]
struct Counts {
    member_count: i64,
    page_count: i64,
    has_trashed_pages: bool,
}

async fn counts(conn: &mut PgConnection, ids: &[Uuid]) -> Result<HashMap<Uuid, Counts>, AppError> {
    let rows: Vec<(Uuid, i64, i64, bool)> = sqlx::query_as(
        "SELECT s.id, \
                (SELECT count(*) FROM space_members m WHERE m.space_id = s.id), \
                (SELECT count(*) FROM pages p WHERE p.space_id = s.id AND p.trashed_at IS NULL), \
                EXISTS (SELECT 1 FROM pages p WHERE p.space_id = s.id \
                        AND p.trashed_at IS NOT NULL) \
         FROM spaces s WHERE s.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, member_count, page_count, has_trashed_pages)| {
            (
                id,
                Counts {
                    member_count,
                    page_count,
                    has_trashed_pages,
                },
            )
        })
        .collect())
}

fn to_space(loaded: &Loaded, counts: &Counts) -> Result<Space, AppError> {
    let row = &loaded.row;
    Ok(Space {
        id: loaded.id(),
        workspace_id: loaded.workspace(),
        name: row.name.clone(),
        visibility: row.visibility()?,
        owner_id: row.owner_id.map(UserId::from_uuid),
        role: loaded.member_role,
        can_edit: loaded.facts.can_edit(),
        can_manage: loaded.facts.can_manage(),
        member_count: u32::try_from(counts.member_count).unwrap_or(u32::MAX),
        page_count: u32::try_from(counts.page_count).unwrap_or(u32::MAX),
        has_trashed_pages: counts.has_trashed_pages,
        created_at: Timestamp::from(row.created_at),
        updated_at: Timestamp::from(row.updated_at),
    })
}

async fn response(conn: &mut PgConnection, loaded: &Loaded) -> Result<SpaceResponse, AppError> {
    let counts = counts(conn, &[loaded.row.id]).await?.remove(&loaded.row.id);
    let members: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT m.user_id, m.role FROM space_members m JOIN users u ON u.id = m.user_id \
         WHERE m.space_id = $1 ORDER BY lower(u.display_name), m.user_id",
    )
    .bind(loaded.row.id)
    .fetch_all(&mut *conn)
    .await?;
    let members = members
        .into_iter()
        .map(|(user, role)| {
            Ok(SpaceMember {
                user_id: UserId::from_uuid(user),
                role: SpaceRole::parse(&role)
                    .ok_or_else(|| AppError::internal("stored space role is unknown"))?,
            })
        })
        .collect::<Result<_, AppError>>()?;
    Ok(SpaceResponse {
        space: to_space(loaded, &counts.unwrap_or_default())?,
        members,
    })
}

fn invalid(error: SpaceError) -> AppError {
    AppError::invalid(error.to_string())
}

/// Lists the spaces the person can see; their personal space is made first if they have none.
pub async fn list_spaces(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<SpaceList, AppError> {
    let mut tx = pool.begin().await?;
    ensure_personal(&mut tx, actor, workspace).await?;
    let loaded = visible(&mut tx, actor, workspace).await?;
    let ids: Vec<Uuid> = loaded.iter().map(|l| l.row.id).collect();
    let mut counts = counts(&mut tx, &ids).await?;
    tx.commit().await?;
    let spaces = loaded
        .iter()
        .map(|l| to_space(l, &counts.remove(&l.row.id).unwrap_or_default()))
        .collect::<Result<_, _>>()?;
    Ok(SpaceList { spaces })
}

/// A space with its members.
pub async fn get_space(
    pool: &PgPool,
    actor: UserId,
    id: SpaceId,
) -> Result<SpaceResponse, AppError> {
    let mut conn = pool.acquire().await?;
    let loaded = load_visible(&mut conn, actor, id.as_uuid(), Lock::None).await?;
    response(&mut conn, &loaded).await
}

fn create_fingerprint(request: &CreateSpaceRequest, name: &str) -> [u8; 32] {
    crate::crypto::command_fingerprint(
        "create_space",
        &[
            request.space_id.as_uuid().as_bytes(),
            name.as_bytes(),
            request.visibility.as_str().as_bytes(),
        ],
    )
}

/// Makes a shared space with the person as its manager. See [`CreateSpaceRequest`].
pub async fn create_space(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    request: CreateSpaceRequest,
) -> Result<SpaceResponse, AppError> {
    let name = space::normalize_name(&request.name).map_err(invalid)?;
    let fingerprint = create_fingerprint(&request, &name);
    let mut tx = pool.begin().await?;
    access::require_member(&mut tx, workspace, actor).await?;
    let existing: Option<(Uuid, Uuid, Option<Vec<u8>>)> =
        sqlx::query_as("SELECT workspace_id, created_by, create_hash FROM spaces WHERE id = $1")
            .bind(request.space_id.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((existing_workspace, creator, hash)) = existing {
        if existing_workspace != workspace.as_uuid()
            || creator != actor.as_uuid()
            || hash.as_deref() != Some(&fingerprint[..])
        {
            return Err(AppError::conflict(
                "this space id was already used for something different",
            ));
        }
        // A retried create: answer with the space as it now stands, if they can still see it.
        let loaded = load_visible(&mut tx, actor, request.space_id.as_uuid(), Lock::None).await?;
        let answer = response(&mut tx, &loaded).await?;
        tx.commit().await?;
        return Ok(answer);
    }
    sqlx::query(
        "INSERT INTO spaces (id, workspace_id, name, visibility, created_by, create_hash, \
                             created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, clock_timestamp(), clock_timestamp())",
    )
    .bind(request.space_id.as_uuid())
    .bind(workspace.as_uuid())
    .bind(&name)
    .bind(request.visibility.as_str())
    .bind(actor.as_uuid())
    .bind(&fingerprint[..])
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO space_members (space_id, user_id, role, created_at) \
         VALUES ($1, $2, 'manager', clock_timestamp())",
    )
    .bind(request.space_id.as_uuid())
    .bind(actor.as_uuid())
    .execute(&mut *tx)
    .await?;
    let loaded = load_visible(&mut tx, actor, request.space_id.as_uuid(), Lock::None).await?;
    crate::page_audit::record_space(&mut tx, &loaded, actor, PageAuditAction::SpaceCreated).await?;
    let answer = response(&mut tx, &loaded).await?;
    tx.commit().await?;
    Ok(answer)
}

/// Renames a space and/or changes its visibility. See [`UpdateSpaceRequest`].
pub async fn update_space(
    pool: &PgPool,
    actor: UserId,
    id: SpaceId,
    request: UpdateSpaceRequest,
) -> Result<SpaceResponse, AppError> {
    let name = request
        .name
        .as_deref()
        .map(space::normalize_name)
        .transpose()
        .map_err(invalid)?;
    let mut tx = pool.begin().await?;
    let loaded = load_visible(&mut tx, actor, id.as_uuid(), Lock::Update).await?;
    if !loaded.facts.can_manage() {
        return Err(AppError::forbidden("you cannot change this space"));
    }
    let new_name = name.unwrap_or_else(|| loaded.row.name.clone());
    // A personal space is always private.
    let new_visibility = if loaded.facts.is_personal() {
        SpaceVisibility::Private
    } else {
        request.visibility.unwrap_or(loaded.row.visibility()?)
    };
    let changed =
        new_name != loaded.row.name || new_visibility.as_str() != loaded.row.visibility.as_str();
    if changed {
        sqlx::query(
            "UPDATE spaces SET name = $2, visibility = $3, updated_at = clock_timestamp() \
             WHERE id = $1",
        )
        .bind(id.as_uuid())
        .bind(&new_name)
        .bind(new_visibility.as_str())
        .execute(&mut *tx)
        .await?;
    }
    let loaded = load_visible(&mut tx, actor, id.as_uuid(), Lock::None).await?;
    if changed {
        crate::page_audit::record_space(&mut tx, &loaded, actor, PageAuditAction::SpaceUpdated)
            .await?;
    }
    let answer = response(&mut tx, &loaded).await?;
    tx.commit().await?;
    Ok(answer)
}

/// Adds a member, changes their role, or (with `None`) removes them. See
/// [`SetSpaceMemberRequest`].
pub async fn set_member(
    pool: &PgPool,
    actor: UserId,
    id: SpaceId,
    member: UserId,
    role: Option<SetSpaceMemberRequest>,
) -> Result<SpaceResponse, AppError> {
    let role = role.map(|request| request.role);
    let mut tx = pool.begin().await?;
    let loaded = load_visible(&mut tx, actor, id.as_uuid(), Lock::Update).await?;
    if !loaded.facts.can_manage_members() {
        return Err(AppError::forbidden(
            "you cannot change this space's members",
        ));
    }
    if role.is_some()
        && access::active_role(&mut tx, loaded.workspace(), member)
            .await?
            .is_none()
    {
        return Err(AppError::invalid("that person is not in this workspace"));
    }
    let current: Option<String> =
        sqlx::query_scalar("SELECT role FROM space_members WHERE space_id = $1 AND user_id = $2")
            .bind(id.as_uuid())
            .bind(member.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    let current = parse_role(current)?;
    if current == role {
        let answer = response(&mut tx, &loaded).await?;
        tx.commit().await?;
        return Ok(answer);
    }
    if current == Some(SpaceRole::Manager) && role != Some(SpaceRole::Manager) {
        let managers: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM space_members WHERE space_id = $1 AND role = 'manager'",
        )
        .bind(id.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
        if managers <= 1 {
            return Err(AppError::invalid("a space needs at least one manager"));
        }
    }
    match role {
        Some(role) => {
            sqlx::query(
                "INSERT INTO space_members (space_id, user_id, role, created_at) \
                 VALUES ($1, $2, $3, clock_timestamp()) \
                 ON CONFLICT (space_id, user_id) DO UPDATE SET role = EXCLUDED.role",
            )
            .bind(id.as_uuid())
            .bind(member.as_uuid())
            .bind(role.as_str())
            .execute(&mut *tx)
            .await?;
        }
        None => {
            sqlx::query("DELETE FROM space_members WHERE space_id = $1 AND user_id = $2")
                .bind(id.as_uuid())
                .bind(member.as_uuid())
                .execute(&mut *tx)
                .await?;
        }
    }
    crate::page_audit::record_space(&mut tx, &loaded, actor, PageAuditAction::SpaceMemberSet)
        .await?;
    // The person may have changed their own role (or left): answer as they now stand, and with
    // `not_found` if they can no longer see the space.
    let loaded = load(&mut tx, actor, id.as_uuid(), Lock::None)
        .await?
        .ok_or_else(not_found)?;
    let answer = if loaded.facts.can_view() {
        Some(response(&mut tx, &loaded).await?)
    } else {
        None
    };
    tx.commit().await?;
    answer.ok_or_else(not_found)
}

/// Removes a shared space that has no pages, trashed ones included.
pub async fn delete_space(pool: &PgPool, actor: UserId, id: SpaceId) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    let loaded = load_visible(&mut tx, actor, id.as_uuid(), Lock::Update).await?;
    if !loaded.facts.can_manage_members() {
        return Err(AppError::forbidden("you cannot delete this space"));
    }
    let has_pages: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pages WHERE space_id = $1)")
            .bind(id.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    if has_pages {
        return Err(AppError::invalid("move or delete this space's pages first"));
    }
    crate::page_audit::record_space(&mut tx, &loaded, actor, PageAuditAction::SpaceDeleted).await?;
    sqlx::query("DELETE FROM spaces WHERE id = $1")
        .bind(id.as_uuid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
