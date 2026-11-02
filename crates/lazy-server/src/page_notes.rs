//! Notes on pages (D42, task 8.5): comments anchored to a quote, assigned to someone, answered by
//! replies, marked done, and listed in the inbox of whoever they are assigned to.
//!
//! Who may do what follows `lazy_domain::NoteFacts`, which follows the page's channel. A note is
//! anchored by its quote and the range the quote had; the server stores both and never reads
//! them against the page, since the page changes and finding the quote again is the view's job.
//! Notes are fetched, not pushed (as pages are, D42): nothing is appended to the event log.

use std::collections::HashMap;

use lazy_domain::page::{self, NoteFacts, PageFacts};
use lazy_domain::{
    ConversationId, PageId, PageNoteId, PageNoteReplyId, Timestamp, UserId, WorkspaceId,
};
use lazy_protocol::{
    CreatePageNoteReplyRequest, CreatePageNoteRequest, ErrorCode, InboxNote, PageNote,
    PageNoteInbox, PageNoteList, PageNoteReply, UpdatePageNoteRequest,
};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::conversations::{self, Loaded};
use crate::error::AppError;
use crate::pages::{self, PageRow};

/// Most notes the inbox looks through for one person in one workspace.
const INBOX_LIMIT: i64 = 500;

#[derive(sqlx::FromRow)]
struct NoteRow {
    id: Uuid,
    page_id: Uuid,
    author_id: Uuid,
    assignee_id: Uuid,
    quote: String,
    range_from: i32,
    range_to: i32,
    body: String,
    create_hash: Vec<u8>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    completed_at: Option<OffsetDateTime>,
    resolved_by_id: Option<Uuid>,
}

macro_rules! note_columns {
    () => {
        "id, page_id, author_id, assignee_id, quote, range_from, range_to, body, create_hash, \
         created_at, updated_at, completed_at, resolved_by_id"
    };
}

#[derive(sqlx::FromRow)]
struct ReplyRow {
    id: Uuid,
    note_id: Uuid,
    author_id: Uuid,
    body: String,
    create_hash: Vec<u8>,
    created_at: OffsetDateTime,
}

macro_rules! reply_columns {
    () => {
        "id, note_id, author_id, body, create_hash, created_at"
    };
}

impl NoteRow {
    fn into_note(self, replies: Vec<PageNoteReply>) -> Result<PageNote, AppError> {
        let range = |value: i32| {
            u32::try_from(value).map_err(|_| AppError::internal("stored note range is negative"))
        };
        Ok(PageNote {
            id: PageNoteId::from_uuid(self.id),
            page_id: PageId::from_uuid(self.page_id),
            author_id: UserId::from_uuid(self.author_id),
            assignee_id: UserId::from_uuid(self.assignee_id),
            quote: self.quote,
            from: range(self.range_from)?,
            to: range(self.range_to)?,
            body: self.body,
            created_at: Timestamp::from(self.created_at),
            updated_at: Timestamp::from(self.updated_at),
            completed_at: self.completed_at.map(Timestamp::from),
            resolved_by: self.resolved_by_id.map(UserId::from_uuid),
            replies,
        })
    }
}

impl ReplyRow {
    fn into_reply(self) -> PageNoteReply {
        PageNoteReply {
            id: PageNoteReplyId::from_uuid(self.id),
            note_id: PageNoteId::from_uuid(self.note_id),
            author_id: UserId::from_uuid(self.author_id),
            body: self.body,
            created_at: Timestamp::from(self.created_at),
        }
    }
}

fn note_not_found() -> AppError {
    AppError::not_found("note not found")
}

fn invalid(error: page::PageError) -> AppError {
    AppError::invalid(error.to_string())
}

/// The notes in `rows` with their replies, in the order of `rows`.
async fn with_replies(
    conn: &mut PgConnection,
    rows: Vec<NoteRow>,
) -> Result<Vec<PageNote>, AppError> {
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let replies: Vec<ReplyRow> = sqlx::query_as(concat!(
        "SELECT ",
        reply_columns!(),
        " FROM page_note_replies WHERE note_id = ANY($1) ORDER BY created_at, id"
    ))
    .bind(&ids)
    .fetch_all(conn)
    .await?;
    let mut by_note: HashMap<Uuid, Vec<PageNoteReply>> = HashMap::new();
    for reply in replies {
        by_note
            .entry(reply.note_id)
            .or_default()
            .push(reply.into_reply());
    }
    rows.into_iter()
        .map(|row| {
            let replies = by_note.remove(&row.id).unwrap_or_default();
            row.into_note(replies)
        })
        .collect()
}

async fn fetch_note(
    conn: &mut PgConnection,
    id: PageNoteId,
    lock: bool,
) -> Result<Option<NoteRow>, AppError> {
    let sql = if lock {
        concat!(
            "SELECT ",
            note_columns!(),
            " FROM page_notes WHERE id = $1 FOR NO KEY UPDATE"
        )
    } else {
        concat!("SELECT ", note_columns!(), " FROM page_notes WHERE id = $1")
    };
    Ok(sqlx::query_as(sql)
        .bind(id.as_uuid())
        .fetch_optional(conn)
        .await?)
}

/// Starts a transaction holding the note's channel. A note that does not exist, or whose
/// channel the person cannot read, is `not_found`.
async fn begin_note(
    pool: &PgPool,
    actor: UserId,
    id: PageNoteId,
) -> Result<(Transaction<'static, Postgres>, Loaded, PageId), AppError> {
    let page: Option<Uuid> = sqlx::query_scalar("SELECT page_id FROM page_notes WHERE id = $1")
        .bind(id.as_uuid())
        .fetch_optional(pool)
        .await?;
    let page = page.map(PageId::from_uuid).ok_or_else(note_not_found)?;
    let (tx, loaded, _) =
        pages::begin_page(pool, actor, page)
            .await
            .map_err(|error| match error {
                AppError::Api(api) if api.code == ErrorCode::NotFound => note_not_found(),
                other => other,
            })?;
    Ok((tx, loaded, page))
}

fn note_facts(actor: UserId, note: &NoteRow, page: &PageRow, loaded: &Loaded) -> NoteFacts {
    NoteFacts {
        page: page.facts(loaded),
        is_author: note.author_id == actor.as_uuid(),
        is_assignee: note.assignee_id == actor.as_uuid(),
        completed: note.completed_at.is_some(),
    }
}

/// Whether `person` can read the channel a page is in: who a note may be for.
async fn can_read_channel(
    conn: &mut PgConnection,
    person: UserId,
    conversation: ConversationId,
) -> Result<bool, AppError> {
    Ok(conversations::load(conn, person, conversation)
        .await?
        .is_some_and(|loaded| loaded.can_read()))
}

fn create_note_fingerprint(
    page: PageId,
    author: UserId,
    request: &CreatePageNoteRequest,
    body: &str,
    assignee: UserId,
) -> [u8; 32] {
    crate::crypto::command_fingerprint(
        "create_note",
        &[
            request.note_id.as_uuid().as_bytes(),
            page.as_uuid().as_bytes(),
            author.as_uuid().as_bytes(),
            request.quote.as_bytes(),
            &request.from.to_be_bytes(),
            &request.to.to_be_bytes(),
            body.as_bytes(),
            assignee.as_uuid().as_bytes(),
        ],
    )
}

/// Lists a page's notes, oldest first, with their replies.
pub async fn list_notes(
    pool: &PgPool,
    actor: UserId,
    page: PageId,
) -> Result<PageNoteList, AppError> {
    let (mut tx, _, _) = pages::begin_page(pool, actor, page).await?;
    let rows: Vec<NoteRow> = sqlx::query_as(concat!(
        "SELECT ",
        note_columns!(),
        " FROM page_notes WHERE page_id = $1 ORDER BY created_at, id"
    ))
    .bind(page.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    let notes = with_replies(&mut tx, rows).await?;
    tx.commit().await?;
    Ok(PageNoteList { notes })
}

/// Makes a note on a page. See [`CreatePageNoteRequest`].
pub async fn create_note(
    pool: &PgPool,
    actor: UserId,
    page: PageId,
    request: CreatePageNoteRequest,
) -> Result<PageNote, AppError> {
    let body = page::normalize_note_text(&request.body).map_err(invalid)?;
    page::check_note_quote(&request.quote).map_err(invalid)?;
    if request.to < request.from {
        return Err(AppError::invalid(
            "the range of a note cannot end before it starts",
        ));
    }
    let assignee = request.assignee.unwrap_or(actor);
    let fingerprint = create_note_fingerprint(page, actor, &request, &body, assignee);

    let (mut tx, loaded, _) = pages::begin_page(pool, actor, page).await?;
    // A retried create finds its note.
    if let Some(existing) = fetch_note(&mut tx, request.note_id, false).await? {
        if existing.page_id != page.as_uuid()
            || existing.author_id != actor.as_uuid()
            || existing.create_hash != fingerprint[..]
        {
            return Err(AppError::conflict(
                "this note id was already used for something different",
            ));
        }
        let note = with_replies(&mut tx, vec![existing]).await?.remove(0);
        tx.commit().await?;
        return Ok(note);
    }
    let row = pages::fetch_row(&mut tx, page, false)
        .await?
        .ok_or_else(|| AppError::not_found("page not found"))?;
    let facts = PageFacts {
        access: loaded.access(),
        trashed: row.trashed_at.is_some(),
    };
    if !NoteFacts::can_create(facts) {
        return Err(AppError::forbidden("you cannot add notes to this page"));
    }
    let conversation = ConversationId::from_uuid(row.conversation_id);
    if assignee != actor && !can_read_channel(&mut tx, assignee, conversation).await? {
        return Err(AppError::invalid(
            "that person cannot read this channel, so a note cannot be assigned to them",
        ));
    }
    let inserted: NoteRow = sqlx::query_as(concat!(
        "INSERT INTO page_notes (id, page_id, author_id, assignee_id, quote, range_from, range_to, \
                                 body, create_hash, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, clock_timestamp(), clock_timestamp()) \
         RETURNING ",
        note_columns!()
    ))
    .bind(request.note_id.as_uuid())
    .bind(page.as_uuid())
    .bind(actor.as_uuid())
    .bind(assignee.as_uuid())
    .bind(&request.quote)
    .bind(i32::try_from(request.from).unwrap_or(i32::MAX))
    .bind(i32::try_from(request.to).unwrap_or(i32::MAX))
    .bind(&body)
    .bind(&fingerprint[..])
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    inserted.into_note(Vec::new())
}

/// Changes a note's words and/or assignee. See [`UpdatePageNoteRequest`].
pub async fn update_note(
    pool: &PgPool,
    actor: UserId,
    id: PageNoteId,
    request: UpdatePageNoteRequest,
) -> Result<PageNote, AppError> {
    let body = request
        .body
        .as_deref()
        .map(page::normalize_note_text)
        .transpose()
        .map_err(invalid)?;
    let (mut tx, loaded, page_id) = begin_note(pool, actor, id).await?;
    let note = fetch_note(&mut tx, id, true)
        .await?
        .ok_or_else(note_not_found)?;
    let page = pages::fetch_row(&mut tx, page_id, false)
        .await?
        .ok_or_else(note_not_found)?;
    if !note_facts(actor, &note, &page, &loaded).can_update() {
        return Err(AppError::forbidden("you cannot change this note"));
    }
    let assignee = request
        .assignee
        .map_or(note.assignee_id, |assignee| assignee.as_uuid());
    if assignee != note.assignee_id
        && !can_read_channel(
            &mut tx,
            UserId::from_uuid(assignee),
            ConversationId::from_uuid(page.conversation_id),
        )
        .await?
    {
        return Err(AppError::invalid(
            "that person cannot read this channel, so a note cannot be assigned to them",
        ));
    }
    let new_body = body.unwrap_or_else(|| note.body.clone());
    let changed = new_body != note.body || assignee != note.assignee_id;
    let updated: NoteRow = sqlx::query_as(concat!(
        "UPDATE page_notes SET body = $2, assignee_id = $3, \
                updated_at = CASE WHEN $4 THEN clock_timestamp() ELSE updated_at END \
         WHERE id = $1 RETURNING ",
        note_columns!()
    ))
    .bind(id.as_uuid())
    .bind(&new_body)
    .bind(assignee)
    .bind(changed)
    .fetch_one(&mut *tx)
    .await?;
    let note = with_replies(&mut tx, vec![updated]).await?.remove(0);
    tx.commit().await?;
    Ok(note)
}

/// Removes a note and its replies: its author, or an admin or owner who can read the page.
pub async fn delete_note(pool: &PgPool, actor: UserId, id: PageNoteId) -> Result<(), AppError> {
    let (mut tx, loaded, page_id) = begin_note(pool, actor, id).await?;
    let note = fetch_note(&mut tx, id, true)
        .await?
        .ok_or_else(note_not_found)?;
    let page = pages::fetch_row(&mut tx, page_id, false)
        .await?
        .ok_or_else(note_not_found)?;
    if !note_facts(actor, &note, &page, &loaded).can_delete() {
        return Err(AppError::forbidden("you cannot remove this note"));
    }
    sqlx::query("DELETE FROM page_notes WHERE id = $1")
        .bind(id.as_uuid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Marks a note done (`done`) or open again. Idempotent: a note already in that state stays as
/// it is, with whoever marked it done first.
pub async fn set_completed(
    pool: &PgPool,
    actor: UserId,
    id: PageNoteId,
    done: bool,
) -> Result<PageNote, AppError> {
    let (mut tx, loaded, page_id) = begin_note(pool, actor, id).await?;
    let note = fetch_note(&mut tx, id, true)
        .await?
        .ok_or_else(note_not_found)?;
    let page = pages::fetch_row(&mut tx, page_id, false)
        .await?
        .ok_or_else(note_not_found)?;
    if !note_facts(actor, &note, &page, &loaded).can_update() {
        return Err(AppError::forbidden("you cannot change this note"));
    }
    let row = if done == note.completed_at.is_some() {
        note
    } else if done {
        sqlx::query_as(concat!(
            "UPDATE page_notes SET completed_at = clock_timestamp(), resolved_by_id = $2, \
                    updated_at = clock_timestamp() WHERE id = $1 RETURNING ",
            note_columns!()
        ))
        .bind(id.as_uuid())
        .bind(actor.as_uuid())
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_as(concat!(
            "UPDATE page_notes SET completed_at = NULL, resolved_by_id = NULL, \
                    updated_at = clock_timestamp() WHERE id = $1 RETURNING ",
            note_columns!()
        ))
        .bind(id.as_uuid())
        .fetch_one(&mut *tx)
        .await?
    };
    let note = with_replies(&mut tx, vec![row]).await?.remove(0);
    tx.commit().await?;
    Ok(note)
}

/// Answers a note. See [`CreatePageNoteReplyRequest`]. Returns the note with its replies.
pub async fn create_reply(
    pool: &PgPool,
    actor: UserId,
    note_id: PageNoteId,
    request: CreatePageNoteReplyRequest,
) -> Result<PageNote, AppError> {
    let body = page::normalize_note_text(&request.body).map_err(invalid)?;
    let fingerprint = crate::crypto::command_fingerprint(
        "create_note_reply",
        &[
            request.reply_id.as_uuid().as_bytes(),
            note_id.as_uuid().as_bytes(),
            actor.as_uuid().as_bytes(),
            body.as_bytes(),
        ],
    );
    let (mut tx, loaded, page_id) = begin_note(pool, actor, note_id).await?;
    let note = fetch_note(&mut tx, note_id, true)
        .await?
        .ok_or_else(note_not_found)?;
    // A retried create finds its reply.
    let existing: Option<ReplyRow> = sqlx::query_as(concat!(
        "SELECT ",
        reply_columns!(),
        " FROM page_note_replies WHERE id = $1"
    ))
    .bind(request.reply_id.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(existing) = existing {
        if existing.note_id != note_id.as_uuid()
            || existing.author_id != actor.as_uuid()
            || existing.create_hash != fingerprint[..]
        {
            return Err(AppError::conflict(
                "this reply id was already used for something different",
            ));
        }
    } else {
        let page = pages::fetch_row(&mut tx, page_id, false)
            .await?
            .ok_or_else(note_not_found)?;
        let facts = note_facts(actor, &note, &page, &loaded);
        if !facts.can_reply() {
            return Err(if note.completed_at.is_some() {
                AppError::conflict("this note is done; open it again to answer")
            } else {
                AppError::forbidden("you cannot answer this note")
            });
        }
        sqlx::query(
            "INSERT INTO page_note_replies (id, note_id, author_id, body, create_hash, created_at) \
             VALUES ($1, $2, $3, $4, $5, clock_timestamp())",
        )
        .bind(request.reply_id.as_uuid())
        .bind(note_id.as_uuid())
        .bind(actor.as_uuid())
        .bind(&body)
        .bind(&fingerprint[..])
        .execute(&mut *tx)
        .await?;
    }
    let note = with_replies(&mut tx, vec![note]).await?.remove(0);
    tx.commit().await?;
    Ok(note)
}

/// Removes a reply: its author, or an admin or owner who can read the page.
pub async fn delete_reply(
    pool: &PgPool,
    actor: UserId,
    id: PageNoteReplyId,
) -> Result<(), AppError> {
    let found: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT note_id, author_id FROM page_note_replies WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_optional(pool)
            .await?;
    let (note_id, author) = found.ok_or_else(|| AppError::not_found("reply not found"))?;
    let note_id = PageNoteId::from_uuid(note_id);
    let (mut tx, loaded, page_id) =
        begin_note(pool, actor, note_id)
            .await
            .map_err(|error| match error {
                AppError::Api(api) if api.code == ErrorCode::NotFound => {
                    AppError::not_found("reply not found")
                }
                other => other,
            })?;
    let note = fetch_note(&mut tx, note_id, false)
        .await?
        .ok_or_else(note_not_found)?;
    let page = pages::fetch_row(&mut tx, page_id, false)
        .await?
        .ok_or_else(note_not_found)?;
    let facts = note_facts(actor, &note, &page, &loaded);
    if !facts.can_delete_reply(author == actor.as_uuid()) {
        return Err(AppError::forbidden("you cannot remove this reply"));
    }
    sqlx::query("DELETE FROM page_note_replies WHERE id = $1")
        .bind(id.as_uuid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// The notes assigned to `actor` in a workspace: open ones, or (with `done`) finished ones,
/// newest first, on pages that are not in the trash and in channels the person can read.
pub async fn inbox(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    done: bool,
) -> Result<PageNoteInbox, AppError> {
    if crate::accounts::workspace_role(pool, workspace, actor)
        .await?
        .is_none()
    {
        return Err(AppError::not_found("workspace not found"));
    }
    let mut tx = pool.begin().await?;
    let rows: Vec<(NoteRow, String, Uuid)> = {
        #[derive(sqlx::FromRow)]
        struct Joined {
            #[sqlx(flatten)]
            note: NoteRow,
            page_title: String,
            conversation_id: Uuid,
        }
        let joined: Vec<Joined> = sqlx::query_as(
            "SELECT n.id, n.page_id, n.author_id, n.assignee_id, n.quote, n.range_from, n.range_to, \
                    n.body, n.create_hash, n.created_at, n.updated_at, n.completed_at, \
                    n.resolved_by_id, p.title AS page_title, p.conversation_id \
             FROM page_notes n JOIN pages p ON p.id = n.page_id \
             WHERE n.assignee_id = $1 AND p.workspace_id = $2 AND p.trashed_at IS NULL \
             ORDER BY n.created_at DESC, n.id DESC LIMIT $3",
        )
        .bind(actor.as_uuid())
        .bind(workspace.as_uuid())
        .bind(INBOX_LIMIT)
        .fetch_all(&mut *tx)
        .await?;
        joined
            .into_iter()
            .map(|j| (j.note, j.page_title, j.conversation_id))
            .collect()
    };
    // Only notes on pages in channels the person can read.
    let mut readable: HashMap<Uuid, bool> = HashMap::new();
    let mut kept = Vec::new();
    for (note, title, conversation) in rows {
        let ok = match readable.get(&conversation) {
            Some(ok) => *ok,
            None => {
                let ok = can_read_channel(&mut tx, actor, ConversationId::from_uuid(conversation))
                    .await?;
                readable.insert(conversation, ok);
                ok
            }
        };
        if ok {
            kept.push((note, title, conversation));
        }
    }
    let open_count = kept
        .iter()
        .filter(|(n, _, _)| n.completed_at.is_none())
        .count();
    let wanted: Vec<(NoteRow, String, Uuid)> = kept
        .into_iter()
        .filter(|(n, _, _)| n.completed_at.is_some() == done)
        .collect();
    let meta: Vec<(String, Uuid)> = wanted.iter().map(|(_, t, c)| (t.clone(), *c)).collect();
    let notes = with_replies(&mut tx, wanted.into_iter().map(|(n, _, _)| n).collect()).await?;
    tx.commit().await?;
    Ok(PageNoteInbox {
        notes: notes
            .into_iter()
            .zip(meta)
            .map(|(note, (page_title, conversation))| InboxNote {
                note,
                page_title,
                conversation_id: ConversationId::from_uuid(conversation),
            })
            .collect(),
        open_count: u32::try_from(open_count).unwrap_or(u32::MAX),
    })
}
