//! Notes on the open page, and the inbox of notes assigned to the person (D42, task 8.5).
//!
//! The list of a page's notes is asked for when the page opens. Every change is a tracked request
//! that is sent again, unchanged, after an unknown outcome (a create names the id it makes, and
//! the others set a state or remove something), up to the usual number of times. Nothing is shown
//! before the server has answered: a refusal says why and leaves the notes as they were.

use lazy_domain::{PageId, PageNoteId, PageNoteReplyId, UserId, WorkspaceId};
use lazy_protocol::{
    CreatePageNoteReplyRequest, CreatePageNoteRequest, ErrorCode, PageNote, PageNoteInbox,
    PageNoteList, UpdatePageNoteRequest,
};

use super::*;
use crate::pages::{NoteInboxView, NoteOutcome, NoteRequest, NotesLoad, NotesView};

/// Everything held about notes.
#[derive(Debug, Default)]
pub(super) struct NotesState {
    /// The open page's notes.
    view: Option<NotesView>,
    /// Requests on their way: the page whose notes were showing when they were sent (none from the
    /// inbox), what was asked, and how many times it was sent again.
    pending: HashMap<u64, (Option<PageId>, NoteRequest, u32)>,
    next_op: u64,
    /// The inbox, while it is showing.
    inbox: Option<NoteInboxView>,
    /// How many open notes are assigned to the person, by workspace (for a badge).
    counts: HashMap<WorkspaceId, u32>,
    /// When the open count was last asked for on the clock's say-so.
    last_refresh: Option<lazy_domain::Timestamp>,
}

impl ClientCore {
    /// The open page's notes.
    pub fn page_notes(&self) -> Option<&NotesView> {
        self.notes.view.as_ref()
    }

    /// The inbox of notes assigned to the person, while it is showing.
    pub fn note_inbox(&self) -> Option<&NoteInboxView> {
        self.notes.inbox.as_ref()
    }

    /// How many open notes are assigned to the person in `workspace`, as last asked.
    pub fn open_note_count(&self, workspace: WorkspaceId) -> u32 {
        self.notes.counts.get(&workspace).copied().unwrap_or(0)
    }

    pub(super) fn clear_notes(&mut self) {
        self.notes = NotesState::default();
    }

    /// Asks for each workspace's open note count (after a bootstrap).
    pub(super) fn refresh_note_counts(&mut self, out: &mut Output) {
        if !self.ready() {
            return;
        }
        let workspaces: Vec<WorkspaceId> =
            self.workspaces().iter().map(|w| w.workspace.id).collect();
        for workspace in workspaces {
            out.effects.push(Effect::LoadNoteInbox {
                workspace,
                done: false,
            });
        }
    }

    /// Asks for the open note count again every few minutes, so a note someone else assigned
    /// shows on the badge without the person doing anything. Nothing is pushed for notes (D42), so
    /// this is how they are noticed.
    pub(super) fn refresh_counts_on_clock(
        &mut self,
        now: lazy_domain::Timestamp,
        out: &mut Output,
    ) {
        const EVERY: time::Duration = time::Duration::minutes(5);
        let Some(last) = self.notes.last_refresh else {
            self.notes.last_refresh = Some(now);
            return;
        };
        if now.as_offset_date_time() - last.as_offset_date_time() < EVERY {
            return;
        }
        self.notes.last_refresh = Some(now);
        self.refresh_note_counts(out);
    }

    /// Starts the notes of a page that has just arrived: asks for them.
    pub(super) fn start_notes(&mut self, page: PageId, out: &mut Output) {
        self.notes.view = Some(NotesView {
            page,
            load: NotesLoad::Loading,
            notes: Vec::new(),
            error: None,
        });
        self.notes.pending.clear();
        out.effects.push(Effect::LoadNotes { page });
        out.changes.push(Change::NotesChanged);
    }

    /// Ends the open page's notes (it closed, or another opened).
    pub(super) fn end_notes(&mut self, out: &mut Output) {
        if self.notes.view.take().is_some() {
            self.notes.pending.clear();
            out.changes.push(Change::NotesChanged);
        }
    }

    pub(super) fn load_notes(&mut self, out: &mut Output) {
        let Some(page) = self
            .pages
            .open
            .as_ref()
            .filter(|o| o.page.is_some())
            .map(|o| o.id)
        else {
            return;
        };
        // Asking again keeps the notes that are showing; only a first request starts from empty.
        if self
            .notes
            .view
            .as_ref()
            .is_some_and(|view| view.page == page)
        {
            out.effects.push(Effect::LoadNotes { page });
        } else {
            self.start_notes(page, out);
        }
    }

    pub(super) fn notes_loaded(
        &mut self,
        page: PageId,
        result: Result<PageNoteList, RequestError>,
        out: &mut Output,
    ) {
        let Some(view) = self.notes.view.as_mut().filter(|view| view.page == page) else {
            return;
        };
        match result {
            Ok(list) => {
                view.notes = list.notes;
                view.load = NotesLoad::Ready;
            }
            // A refresh that fails leaves the notes that are showing, and says so.
            Err(error) if view.load == NotesLoad::Ready => view.error = Some(error.message()),
            Err(error) => view.load = NotesLoad::Failed(error.message()),
        }
        out.changes.push(Change::NotesChanged);
    }

    /// Sends a change to a note and tracks it. It may come from the open page's notes or from the
    /// inbox, so nothing needs to be showing.
    fn note_request(&mut self, request: NoteRequest, out: &mut Output) {
        if !self.ready() {
            return;
        }
        let page = self.notes.view.as_mut().map(|view| {
            view.error = None;
            view.page
        });
        if let Some(inbox) = self.notes.inbox.as_mut() {
            inbox.error = None;
        }
        let op = self.notes.next_op;
        self.notes.next_op += 1;
        self.notes.pending.insert(op, (page, request.clone(), 0));
        out.effects.push(Effect::NoteRequest { op, request });
        out.changes.push(Change::NotesChanged);
    }

    pub(super) fn add_note(
        &mut self,
        quote: String,
        from: u32,
        to: u32,
        body: String,
        assignee: Option<UserId>,
        out: &mut Output,
    ) {
        let Some(page) = self.notes.view.as_ref().map(|view| view.page) else {
            return;
        };
        let request = CreatePageNoteRequest {
            note_id: PageNoteId::generate(),
            quote,
            from,
            to,
            body,
            assignee,
        };
        self.note_request(NoteRequest::Create { page, request }, out);
    }

    pub(super) fn change_note(
        &mut self,
        note: PageNoteId,
        body: Option<String>,
        assignee: Option<UserId>,
        out: &mut Output,
    ) {
        self.note_request(
            NoteRequest::Update {
                note,
                request: UpdatePageNoteRequest { body, assignee },
            },
            out,
        );
    }

    pub(super) fn finish_note(&mut self, note: PageNoteId, done: bool, out: &mut Output) {
        self.note_request(NoteRequest::Done { note, done }, out);
    }

    pub(super) fn answer_note(&mut self, note: PageNoteId, body: String, out: &mut Output) {
        self.note_request(
            NoteRequest::Reply {
                note,
                request: CreatePageNoteReplyRequest {
                    reply_id: PageNoteReplyId::generate(),
                    body,
                },
            },
            out,
        );
    }

    pub(super) fn remove_note(&mut self, note: PageNoteId, out: &mut Output) {
        self.note_request(NoteRequest::DeleteNote { note }, out);
    }

    pub(super) fn remove_reply(
        &mut self,
        note: PageNoteId,
        reply: PageNoteReplyId,
        out: &mut Output,
    ) {
        self.note_request(NoteRequest::DeleteReply { note, reply }, out);
    }

    pub(super) fn note_request_done(
        &mut self,
        op: u64,
        result: Result<NoteOutcome, RequestError>,
        out: &mut Output,
    ) {
        let Some((page, request, resends)) = self.notes.pending.remove(&op) else {
            return;
        };
        match result {
            Err(RequestError::Unknown(_)) if resends < MAX_RESENDS => {
                self.notes
                    .pending
                    .insert(op, (page, request.clone(), resends + 1));
                out.effects.push(Effect::NoteRequest { op, request });
                return;
            }
            Err(error) => {
                // Removing what is already gone is what was wanted.
                let gone = matches!(
                    (&request, &error),
                    (
                        NoteRequest::DeleteNote { .. } | NoteRequest::DeleteReply { .. },
                        RequestError::Rejected(api)
                    ) if api.code == ErrorCode::NotFound
                );
                if gone {
                    self.apply_removal(page, &request);
                } else if let Some(view) = self
                    .notes
                    .view
                    .as_mut()
                    .filter(|view| Some(view.page) == page)
                {
                    view.error = Some(error.message());
                } else if let Some(inbox) = self.notes.inbox.as_mut() {
                    inbox.error = Some(error.message());
                }
            }
            Ok(NoteOutcome::Note(note)) => self.apply_note(*note),
            Ok(NoteOutcome::Removed) => self.apply_removal(page, &request),
        }
        out.changes.push(Change::NotesChanged);
        // What is assigned to the person may have changed: the count, and a finished list that
        // is showing.
        self.refresh_active_note_count(out);
        if let Some(inbox) = self.notes.inbox.as_ref().filter(|inbox| inbox.done) {
            out.effects.push(Effect::LoadNoteInbox {
                workspace: inbox.workspace,
                done: true,
            });
        }
    }

    /// Puts a note, as the server returned it, into the open page's list (oldest first) if it is
    /// on that page.
    fn apply_note(&mut self, note: PageNote) {
        let Some(view) = self
            .notes
            .view
            .as_mut()
            .filter(|view| view.page == note.page_id)
        else {
            return;
        };
        match view.notes.iter_mut().find(|known| known.id == note.id) {
            Some(known) => *known = note,
            None => {
                view.notes.push(note);
                view.notes.sort_by_key(|n| (n.created_at, n.id));
            }
        }
    }

    fn apply_removal(&mut self, page: Option<PageId>, request: &NoteRequest) {
        let Some(view) = self
            .notes
            .view
            .as_mut()
            .filter(|view| Some(view.page) == page)
        else {
            return;
        };
        match request {
            NoteRequest::DeleteNote { note } => view.notes.retain(|n| n.id != *note),
            NoteRequest::DeleteReply { note, reply } => {
                if let Some(known) = view.notes.iter_mut().find(|n| n.id == *note) {
                    known.replies.retain(|r| r.id != *reply);
                }
            }
            _ => {}
        }
    }

    fn refresh_active_note_count(&mut self, out: &mut Output) {
        if let Some(workspace) = self.active_workspace() {
            out.effects.push(Effect::LoadNoteInbox {
                workspace,
                done: false,
            });
        }
    }

    // ----- The inbox -----

    pub(super) fn open_note_inbox(&mut self, out: &mut Output) {
        if !self.ready() {
            return;
        }
        let Some(workspace) = self.active_workspace() else {
            return;
        };
        if self.notes.inbox.is_some() {
            return;
        }
        self.notes.inbox = Some(NoteInboxView {
            workspace,
            done: false,
            load: NotesLoad::Loading,
            items: Vec::new(),
            error: None,
        });
        out.effects.push(Effect::LoadNoteInbox {
            workspace,
            done: false,
        });
        out.changes.push(Change::NoteInboxChanged);
    }

    pub(super) fn close_note_inbox(&mut self, out: &mut Output) {
        if self.notes.inbox.take().is_some() {
            out.changes.push(Change::NoteInboxChanged);
        }
    }

    /// Switches the inbox between open notes and finished ones.
    pub(super) fn show_done_notes(&mut self, done: bool, out: &mut Output) {
        let Some(inbox) = self.notes.inbox.as_mut() else {
            return;
        };
        if inbox.done == done {
            return;
        }
        inbox.done = done;
        inbox.load = NotesLoad::Loading;
        inbox.items.clear();
        let workspace = inbox.workspace;
        out.effects.push(Effect::LoadNoteInbox { workspace, done });
        out.changes.push(Change::NoteInboxChanged);
    }

    pub(super) fn note_inbox_loaded(
        &mut self,
        workspace: WorkspaceId,
        done: bool,
        result: Result<PageNoteInbox, RequestError>,
        out: &mut Output,
    ) {
        if let Ok(inbox) = &result
            && !done
        {
            // A rise while the inbox is not on screen is news: someone assigned a note. The first
            // count after sign-in has nothing to compare with and says nothing.
            let rose = self
                .notes
                .counts
                .get(&workspace)
                .is_some_and(|before| inbox.open_count > *before);
            if rose && self.notes.inbox.is_none() {
                out.effects.push(Effect::NotifyNotes {
                    count: inbox.open_count,
                });
            }
            self.notes.counts.insert(workspace, inbox.open_count);
            out.changes.push(Change::NoteInboxChanged);
        } else if let Ok(inbox) = &result {
            self.notes.counts.insert(workspace, inbox.open_count);
        }
        let Some(view) = self
            .notes
            .inbox
            .as_mut()
            .filter(|v| v.workspace == workspace && v.done == done)
        else {
            return;
        };
        match result {
            Ok(inbox) => {
                view.items = inbox.notes;
                view.load = NotesLoad::Ready;
            }
            Err(error) => view.load = NotesLoad::Failed(error.message()),
        }
        out.changes.push(Change::NoteInboxChanged);
    }
}
