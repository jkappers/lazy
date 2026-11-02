//! Pages: long-form markdown documents that live in one channel.
//!
//! A page's body is markdown text (D42). Who may do what follows the channel the page is in, so
//! a page needs no access rules of its own.

use crate::PageId;
use crate::authz::{ChannelAccess, WorkspaceRole};

/// Longest title, in characters.
pub const TITLE_MAX: usize = 255;
/// Longest body, in characters.
pub const BODY_MAX: usize = 1_000_000;
/// The title of a page whose title was left blank.
pub const UNTITLED: &str = "Untitled";
/// How long a trashed page is kept before it is removed for good.
pub const TRASH_RETENTION_DAYS: i64 = 30;
/// The shortest time between two versions kept automatically, in seconds.
pub const VERSION_INTERVAL_SECS: i64 = 300;
/// Most versions kept per page; older ones are removed as new ones are kept.
pub const MAX_VERSIONS: i64 = 100;
/// Longest quote a note is anchored to, in characters.
pub const NOTE_QUOTE_MAX: usize = 2_000;
/// Longest note or reply, in characters.
pub const NOTE_BODY_MAX: usize = 5_000;
/// Length of the excerpt shown in lists, in characters.
pub const EXCERPT_CHARS: usize = 160;

/// Why a title or body was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PageError {
    #[error("a page title can be at most {TITLE_MAX} characters")]
    TitleTooLong,
    #[error("a page can hold at most {BODY_MAX} characters")]
    BodyTooLong,
    #[error("a note needs some words")]
    NoteEmpty,
    #[error("a note can be at most {NOTE_BODY_MAX} characters")]
    NoteTooLong,
    #[error("a note needs some words of the page to be about")]
    NoteQuoteEmpty,
    #[error("a note can be about at most {NOTE_QUOTE_MAX} characters of the page")]
    NoteQuoteTooLong,
}

/// Trims a title; a blank one becomes [`UNTITLED`].
pub fn normalize_title(raw: &str) -> Result<String, PageError> {
    let title = raw.trim();
    if title.is_empty() {
        return Ok(UNTITLED.to_owned());
    }
    if title.chars().count() > TITLE_MAX {
        return Err(PageError::TitleTooLong);
    }
    Ok(title.to_owned())
}

/// The address a link to a page carries in markdown: `lazy-page:` and the page's id. The page's
/// channel is not part of it, because a page can move; opening it finds the page first.
pub fn page_link(id: PageId) -> String {
    format!("lazy-page:{id}")
}

/// The page a link address names, if it is a [`page_link`].
pub fn parse_page_link(address: &str) -> Option<PageId> {
    address.strip_prefix("lazy-page:")?.parse().ok()
}

/// The address a link to a file of a page carries in markdown: `lazy-file:` and the file's id. A
/// picture is written `![name](lazy-file:id)` and anything else `[name](lazy-file:id)`.
pub fn file_link(id: crate::AttachmentId) -> String {
    format!("lazy-file:{id}")
}

/// The file a link address names, if it is a [`file_link`].
pub fn parse_file_link(address: &str) -> Option<crate::AttachmentId> {
    address.strip_prefix("lazy-file:")?.parse().ok()
}

/// Trims a note's or reply's text. Empty, or longer than [`NOTE_BODY_MAX`], is refused.
pub fn normalize_note_text(raw: &str) -> Result<String, PageError> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(PageError::NoteEmpty);
    }
    if text.chars().count() > NOTE_BODY_MAX {
        return Err(PageError::NoteTooLong);
    }
    Ok(text.to_owned())
}

/// Checks a note's quote: not empty and at most [`NOTE_QUOTE_MAX`] characters.
pub fn check_note_quote(quote: &str) -> Result<(), PageError> {
    if quote.trim().is_empty() {
        return Err(PageError::NoteQuoteEmpty);
    }
    if quote.chars().count() > NOTE_QUOTE_MAX {
        return Err(PageError::NoteQuoteTooLong);
    }
    Ok(())
}

/// Checks a body's length.
pub fn check_body(body: &str) -> Result<(), PageError> {
    if body.chars().count() > BODY_MAX {
        return Err(PageError::BodyTooLong);
    }
    Ok(())
}

/// The first [`EXCERPT_CHARS`] characters of a body, for lists.
pub fn excerpt(body: &str) -> String {
    body.chars().take(EXCERPT_CHARS).collect()
}

/// One person's relationship to one page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageFacts {
    /// The person's access to the page's channel.
    pub access: ChannelAccess,
    /// The page is in the trash.
    pub trashed: bool,
}

impl PageFacts {
    /// Anyone who can read the channel can read its pages, including trashed ones (the trash).
    pub fn can_view(&self) -> bool {
        self.access.can_read()
    }

    /// Writing a page takes what posting in its channel takes. A trashed page is read-only.
    pub fn can_edit(&self) -> bool {
        !self.trashed && self.access.can_post()
    }

    /// Whoever can edit a page can trash it. Admins and owners may also moderate pages in
    /// channels they can read, as with messages.
    pub fn can_trash(&self) -> bool {
        !self.trashed && (self.access.can_post() || self.is_admin_reader())
    }

    /// Bringing a page back needs the same as trashing it.
    pub fn can_restore(&self) -> bool {
        self.trashed && (self.access.can_post() || self.is_admin_reader())
    }

    /// Removing a trashed page for good needs the same as restoring it.
    pub fn can_purge(&self) -> bool {
        self.can_restore()
    }

    pub(crate) fn is_admin_reader(&self) -> bool {
        self.access.can_read()
            && matches!(
                self.access.workspace_role,
                Some(WorkspaceRole::Admin | WorkspaceRole::Owner)
            )
    }
}

/// One person's relationship to one note: who may change it, answer it, and remove it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteFacts {
    /// The person's relationship to the page the note is on.
    pub page: PageFacts,
    pub is_author: bool,
    pub is_assignee: bool,
    /// The note is marked done.
    pub completed: bool,
}

impl NoteFacts {
    /// Making a note takes what editing the page takes.
    pub fn can_create(page: PageFacts) -> bool {
        page.can_edit()
    }

    /// The author or the assignee may change the note's words or assignee, and mark it done or
    /// open again, while they can still read the page.
    pub fn can_update(&self) -> bool {
        self.page.can_view() && (self.is_author || self.is_assignee)
    }

    /// The author may remove a note, and so may an admin or owner (moderation), where they can
    /// read the page.
    pub fn can_delete(&self) -> bool {
        self.page.can_view() && (self.is_author || self.page.is_admin_reader())
    }

    /// Anyone who can edit the page may answer a note, until it is marked done.
    pub fn can_reply(&self) -> bool {
        !self.completed && self.page.can_edit()
    }

    /// A reply's author may remove it, and so may an admin or owner.
    pub fn can_delete_reply(&self, is_reply_author: bool) -> bool {
        self.page.can_view() && (is_reply_author || self.page.is_admin_reader())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authz::ChannelVisibility;

    fn access(role: WorkspaceRole, member: bool, archived: bool) -> ChannelAccess {
        ChannelAccess {
            workspace_role: Some(role),
            is_channel_member: member,
            visibility: ChannelVisibility::Public,
            archived,
        }
    }

    #[test]
    fn blank_title_is_untitled_and_long_is_refused() {
        assert_eq!(normalize_title("  \n").unwrap(), UNTITLED);
        assert_eq!(normalize_title(" Plan ").unwrap(), "Plan");
        assert_eq!(normalize_title(&"a".repeat(255)).unwrap().len(), 255);
        assert_eq!(
            normalize_title(&"a".repeat(256)),
            Err(PageError::TitleTooLong)
        );
    }

    #[test]
    fn body_limit_counts_characters() {
        assert!(check_body(&"é".repeat(BODY_MAX)).is_ok());
        assert_eq!(
            check_body(&"é".repeat(BODY_MAX + 1)),
            Err(PageError::BodyTooLong)
        );
    }

    #[test]
    fn excerpt_cuts_on_characters() {
        assert_eq!(excerpt(&"é".repeat(500)).chars().count(), EXCERPT_CHARS);
        assert_eq!(excerpt("short"), "short");
    }

    #[test]
    fn members_edit_and_non_members_only_read() {
        let member = PageFacts {
            access: access(WorkspaceRole::Member, true, false),
            trashed: false,
        };
        assert!(member.can_view() && member.can_edit() && member.can_trash());
        let outsider = PageFacts {
            access: access(WorkspaceRole::Member, false, false),
            trashed: false,
        };
        assert!(outsider.can_view() && !outsider.can_edit() && !outsider.can_trash());
        let archived = PageFacts {
            access: access(WorkspaceRole::Member, true, true),
            trashed: false,
        };
        assert!(archived.can_view() && !archived.can_edit() && !archived.can_trash());
    }

    #[test]
    fn admins_moderate_without_joining() {
        let admin = PageFacts {
            access: access(WorkspaceRole::Admin, false, true),
            trashed: false,
        };
        assert!(!admin.can_edit() && admin.can_trash());
        let trashed = PageFacts {
            trashed: true,
            ..admin
        };
        assert!(!trashed.can_edit() && !trashed.can_trash());
        assert!(trashed.can_restore() && trashed.can_purge());
    }

    #[test]
    fn a_trashed_page_is_read_only() {
        let facts = PageFacts {
            access: access(WorkspaceRole::Member, true, false),
            trashed: true,
        };
        assert!(facts.can_view() && !facts.can_edit() && facts.can_restore());
    }

    #[test]
    fn note_text_is_trimmed_and_bounded() {
        assert_eq!(normalize_note_text("  hi \n").unwrap(), "hi");
        assert_eq!(normalize_note_text("  "), Err(PageError::NoteEmpty));
        assert!(normalize_note_text(&"é".repeat(NOTE_BODY_MAX)).is_ok());
        assert_eq!(
            normalize_note_text(&"é".repeat(NOTE_BODY_MAX + 1)),
            Err(PageError::NoteTooLong)
        );
        assert!(check_note_quote("some words").is_ok());
        assert_eq!(check_note_quote(" \n"), Err(PageError::NoteQuoteEmpty));
        assert_eq!(
            check_note_quote(&"a".repeat(NOTE_QUOTE_MAX + 1)),
            Err(PageError::NoteQuoteTooLong)
        );
    }

    #[test]
    fn who_may_do_what_to_a_note() {
        let member = PageFacts {
            access: access(WorkspaceRole::Member, true, false),
            trashed: false,
        };
        let note = |is_author, is_assignee, completed| NoteFacts {
            page: member,
            is_author,
            is_assignee,
            completed,
        };
        assert!(NoteFacts::can_create(member));
        // The author and the assignee change it; someone else does not.
        assert!(note(true, false, false).can_update());
        assert!(note(false, true, false).can_update());
        assert!(!note(false, false, false).can_update());
        // Only the author removes it (a member is not an admin).
        assert!(note(true, false, false).can_delete());
        assert!(!note(false, true, false).can_delete());
        // Anyone who can edit answers, until it is done.
        assert!(note(false, false, false).can_reply());
        assert!(!note(false, false, true).can_reply());
        // A reply's author removes it.
        assert!(note(false, false, false).can_delete_reply(true));
        assert!(!note(false, false, false).can_delete_reply(false));
    }

    #[test]
    fn a_reader_who_cannot_edit_cannot_make_or_answer_notes() {
        let reader = PageFacts {
            access: access(WorkspaceRole::Member, false, false),
            trashed: false,
        };
        assert!(!NoteFacts::can_create(reader));
        let facts = NoteFacts {
            page: reader,
            is_author: false,
            is_assignee: true,
            completed: false,
        };
        assert!(!facts.can_reply());
        assert!(
            facts.can_update(),
            "but the one it is assigned to can mark it done"
        );
    }

    #[test]
    fn an_admin_moderates_notes_without_joining() {
        let admin = PageFacts {
            access: access(WorkspaceRole::Admin, false, false),
            trashed: false,
        };
        let facts = NoteFacts {
            page: admin,
            is_author: false,
            is_assignee: false,
            completed: false,
        };
        assert!(facts.can_delete() && facts.can_delete_reply(false));
        assert!(!facts.can_update() && !facts.can_reply());
    }

    #[test]
    fn a_page_link_round_trips_and_nothing_else_is_one() {
        let id = PageId::generate();
        assert_eq!(parse_page_link(&page_link(id)), Some(id));
        assert_eq!(parse_page_link("lazy-page:not-an-id"), None);
        assert_eq!(parse_page_link("https://example.com"), None);
        assert_eq!(parse_page_link(&format!("lazy-page: {id}")), None);
        assert_eq!(parse_page_link(&format!("lazy-page:{id}/extra")), None);
        assert_eq!(parse_page_link(""), None);
    }

    #[test]
    fn a_file_link_round_trips_and_is_not_a_page_link() {
        let id = crate::AttachmentId::generate();
        assert_eq!(parse_file_link(&file_link(id)), Some(id));
        assert_eq!(parse_file_link("lazy-file:nope"), None);
        assert_eq!(parse_file_link("https://example.com"), None);
        assert_eq!(parse_file_link(&page_link(PageId::generate())), None);
        assert_eq!(parse_page_link(&file_link(id)), None);
    }
}
