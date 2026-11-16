//! What the client shows of pages (D55) and spaces (D56): the spaces, lists of pages, and the one
//! page that is open.

use lazy_domain::{
    AttachmentId, OperationId, PageId, PageNoteId, PageNoteReplyId, PageVersionId, WorkspaceId,
};
use lazy_protocol::{
    Attachment, CreatePageNoteReplyRequest, CreatePageNoteRequest, InboxNote, Page, PageFile,
    PageFileKind, PageNote, PageSummary, PageVersion, PageVersionSummary, UpdatePageNoteRequest,
};

/// Which list of pages: one space's, or (`None`) every space the person can see.
pub type PageListKey = Option<lazy_domain::SpaceId>;

/// Whether something asked for has arrived.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SpaceLoad {
    #[default]
    Loading,
    Ready,
    Failed(String),
}

/// The spaces of the active workspace the person can see: their personal space first, then shared
/// spaces by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpacesView {
    pub workspace: Option<WorkspaceId>,
    pub load: SpaceLoad,
    pub spaces: Vec<lazy_protocol::Space>,
    /// A space being made, by its id, while its create is on its way.
    pub creating: Option<lazy_domain::SpaceId>,
    /// Why the last create failed, in words for a person.
    pub error: Option<String>,
}

impl SpacesView {
    pub fn get(&self, id: lazy_domain::SpaceId) -> Option<&lazy_protocol::Space> {
        self.spaces.iter().find(|space| space.id == id)
    }

    /// The person's own space, once it has arrived.
    pub fn personal(&self) -> Option<&lazy_protocol::Space> {
        self.spaces.iter().find(|space| space.owner_id.is_some())
    }
}

/// A space that is showing with its members (its settings).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSpace {
    pub id: lazy_domain::SpaceId,
    pub load: SpaceLoad,
    pub detail: Option<lazy_protocol::SpaceResponse>,
    /// A change is on its way.
    pub busy: bool,
    /// Why the last change was refused or failed.
    pub error: Option<String>,
    /// The space was deleted, or the person can no longer see it.
    pub gone: bool,
}

/// Pages, as last asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageListView {
    /// Most recently changed first. Empty until `loaded`.
    pub pages: Vec<PageSummary>,
    /// The trash, most recently trashed first. Empty until `trash_loaded`.
    pub trash: Vec<PageSummary>,
    pub trash_loaded: bool,
    /// Whether the server has answered at least once.
    pub loaded: bool,
    /// Why the last request failed, in words for a person.
    pub error: Option<String>,
}

/// How far saving the open page has got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveState {
    /// Nothing is on its way. The page may still have unsaved edits (see
    /// [`OpenPage::has_unsaved`]).
    Idle,
    /// A save is on its way.
    Saving,
    /// The server refused the save, or could not be reached. The edits are kept; saving again
    /// sends them as a new save.
    Failed(String),
    /// Someone else changed the page first. The edits are kept; [`crate::Input::ReloadPage`]
    /// replaces them with the current page.
    Conflict,
}

/// Whether the open page has arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageLoad {
    Loading,
    Ready,
    Failed(String),
}

/// The page that is open, with the title and body as the person has edited them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPage {
    pub id: PageId,
    pub load: PageLoad,
    /// The page as the server last returned it. `None` until it arrives.
    pub page: Option<Page>,
    pub title: String,
    pub body: String,
    pub save: SaveState,
}

impl OpenPage {
    /// Whether the title or body differ from the server's copy.
    pub fn has_unsaved(&self) -> bool {
        self.page
            .as_ref()
            .is_some_and(|page| page.title != self.title || page.body != self.body)
    }
}

/// A save that is on its way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SaveInFlight {
    pub operation: OperationId,
    pub base_revision: u32,
    pub title: String,
    pub body: String,
    /// Times the same save was sent again after an unknown outcome.
    pub resends: u32,
}

/// Whether the open page's list of versions has arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionsLoad {
    Loading,
    Ready,
    Failed(String),
}

/// The version chosen in the history, and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionPreview {
    /// Nothing is chosen.
    None,
    Loading(PageVersionId),
    Ready(PageVersion),
    Failed(String),
}

/// Where making the chosen version current has got to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreState {
    Idle,
    Restoring,
    /// The server refused, or could not be reached. The version stays chosen.
    Failed(String),
}

/// The history of the open page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionsView {
    pub page: PageId,
    pub load: VersionsLoad,
    /// Newest first.
    pub versions: Vec<PageVersionSummary>,
    pub selected: Option<PageVersionId>,
    pub preview: VersionPreview,
    pub restore: RestoreState,
}

/// A restore that is on its way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestoreInFlight {
    pub operation: OperationId,
    pub version: PageVersionId,
    pub base_revision: u32,
    pub resends: u32,
}

/// Whether a list of notes has arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotesLoad {
    Loading,
    Ready,
    Failed(String),
}

/// The open page's notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesView {
    pub page: PageId,
    pub load: NotesLoad,
    /// Oldest first, with their replies.
    pub notes: Vec<PageNote>,
    /// Why the last change to a note was refused or failed, in words for a person. Cleared by
    /// the next change that starts.
    pub error: Option<String>,
}

/// A change to a note, sent to the server. Each is safe to send again after an unknown outcome:
/// a create names the id it makes, and the rest set a state or remove something.
#[derive(Clone, PartialEq, Eq)]
pub enum NoteRequest {
    Create {
        page: PageId,
        request: CreatePageNoteRequest,
    },
    Update {
        note: PageNoteId,
        request: UpdatePageNoteRequest,
    },
    Done {
        note: PageNoteId,
        done: bool,
    },
    Reply {
        note: PageNoteId,
        request: CreatePageNoteReplyRequest,
    },
    DeleteNote {
        note: PageNoteId,
    },
    DeleteReply {
        note: PageNoteId,
        reply: PageNoteReplyId,
    },
}

impl std::fmt::Debug for NoteRequest {
    /// Names what is asked and of which note, never the words.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Create { page, request } => f
                .debug_struct("Create")
                .field("page", page)
                .field("note", &request.note_id)
                .finish_non_exhaustive(),
            Self::Update { note, .. } => f
                .debug_struct("Update")
                .field("note", note)
                .finish_non_exhaustive(),
            Self::Done { note, done } => f
                .debug_struct("Done")
                .field("note", note)
                .field("done", done)
                .finish(),
            Self::Reply { note, request } => f
                .debug_struct("Reply")
                .field("note", note)
                .field("reply", &request.reply_id)
                .finish_non_exhaustive(),
            Self::DeleteNote { note } => f.debug_struct("DeleteNote").field("note", note).finish(),
            Self::DeleteReply { note, reply } => f
                .debug_struct("DeleteReply")
                .field("note", note)
                .field("reply", reply)
                .finish(),
        }
    }
}

/// What a change to a note came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteOutcome {
    /// The note as it now stands, with its replies.
    Note(Box<PageNote>),
    /// A note or reply was removed.
    Removed,
}

/// The notes assigned to the person, for one workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteInboxView {
    pub workspace: WorkspaceId,
    /// Whether finished notes are listed instead of open ones.
    pub done: bool,
    pub load: NotesLoad,
    /// Newest first.
    pub items: Vec<InboxNote>,
    /// Why the last change to a note was refused or failed.
    pub error: Option<String>,
}

/// Where moving the open page to another space has got to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum MoveState {
    #[default]
    Idle,
    Moving,
    /// The server refused, or could not be reached.
    Failed(String),
}

/// A move that is on its way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MoveInFlight {
    pub operation: OperationId,
    pub to: lazy_domain::SpaceId,
    pub base_revision: u32,
    pub resends: u32,
}

/// A search over the workspace's pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSearchView {
    pub workspace: WorkspaceId,
    pub text: String,
    pub load: NotesLoad,
    pub results: Vec<PageSummary>,
}

/// Where a file being added to the open page has got to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageUploadState {
    Uploading,
    /// The server has it; this is what it decided about it.
    Done(Attachment),
    /// It was refused or could not be sent; the text is why, for a person.
    Failed(String),
}

/// A file being added to the open page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageUpload {
    pub attachment: AttachmentId,
    pub name: String,
    pub state: PageUploadState,
}

/// The record of what happened to the workspace's pages, newest first, for admins and owners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditView {
    pub workspace: WorkspaceId,
    pub load: NotesLoad,
    pub entries: Vec<lazy_protocol::PageAuditEntry>,
    /// The cursor for older entries; `None` at the end.
    pub next: Option<i64>,
    /// Older entries are being read.
    pub loading_more: bool,
}

/// The files on the workspace's pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesView {
    pub workspace: WorkspaceId,
    /// Part of a file's name, as asked for.
    pub query: String,
    pub kind: PageFileKind,
    pub load: NotesLoad,
    /// Newest first.
    pub files: Vec<PageFile>,
    /// Why the last removal failed.
    pub error: Option<String>,
}
