//! Pages: long-form markdown documents that live in one channel.
//!
//! A page's body is markdown text (D42). Who may do what follows the channel the page is in, so
//! a page needs no access rules of its own.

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
/// Length of the excerpt shown in lists, in characters.
pub const EXCERPT_CHARS: usize = 160;

/// Why a title or body was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PageError {
    #[error("a page title can be at most {TITLE_MAX} characters")]
    TitleTooLong,
    #[error("a page can hold at most {BODY_MAX} characters")]
    BodyTooLong,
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

    fn is_admin_reader(&self) -> bool {
        self.access.can_read()
            && matches!(
                self.access.workspace_role,
                Some(WorkspaceRole::Admin | WorkspaceRole::Owner)
            )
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
}
