//! Spaces: where pages live (D56).
//!
//! A workspace has shared spaces, which anyone may create, and one personal space per person,
//! made the first time it is needed. Who may read and write a space's pages follows the space's
//! visibility and the person's role in it:
//!
//! | Visibility | Read                  | Edit                        |
//! | ---------- | --------------------- | --------------------------- |
//! | Open       | every workspace member | every workspace member     |
//! | Visible    | every workspace member | space editors and managers |
//! | Private    | space members          | space editors and managers |
//!
//! Workspace admins and owners manage every shared space. A personal space is private to its
//! owner: nobody else may open it, admins and owners included.

use serde::{Deserialize, Serialize};

use crate::authz::WorkspaceRole;

/// Longest space name, in characters.
pub const NAME_MAX: usize = 255;

/// Who may read and write a shared space's pages besides its members.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceVisibility {
    /// Every workspace member reads and edits.
    Open,
    /// Every workspace member reads; editors and managers edit.
    Visible,
    /// Only members read; editors and managers edit.
    Private,
}

impl SpaceVisibility {
    pub const ALL: [Self; 3] = [Self::Open, Self::Visible, Self::Private];

    /// The stored spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Visible => "visible",
            Self::Private => "private",
        }
    }

    pub fn parse(stored: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == stored)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Visible => "Visible",
            Self::Private => "Private",
        }
    }

    /// One line on what the choice means, for the settings form.
    pub fn description(self) -> &'static str {
        match self {
            Self::Open => "Everyone can read and edit.",
            Self::Visible => "Everyone can read. Members edit.",
            Self::Private => "Members only.",
        }
    }
}

/// A person's role in a shared space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceRole {
    /// Edits pages, renames the space, changes its visibility, sets members, and deletes it.
    Manager,
    /// Edits pages.
    Editor,
    /// Reads pages, even in a private space.
    Viewer,
}

impl SpaceRole {
    pub const ALL: [Self; 3] = [Self::Manager, Self::Editor, Self::Viewer];

    /// The stored spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manager => "manager",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
        }
    }

    pub fn parse(stored: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == stored)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Manager => "Manager",
            Self::Editor => "Editor",
            Self::Viewer => "Viewer",
        }
    }

    pub fn can_edit(self) -> bool {
        !matches!(self, Self::Viewer)
    }
}

/// Whether a space is shared or someone's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceKind {
    Shared(SpaceVisibility),
    /// A personal space, and whether the person asking owns it.
    Personal {
        is_owner: bool,
    },
}

/// One person's relationship to one space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpaceFacts {
    /// The person's role in the space's workspace; `None` when they are not an active member.
    pub workspace_role: Option<WorkspaceRole>,
    pub kind: SpaceKind,
    /// The person's role in the space; always `None` for a personal space.
    pub member_role: Option<SpaceRole>,
}

impl SpaceFacts {
    fn active(&self) -> bool {
        self.workspace_role.is_some()
    }

    pub fn is_personal(&self) -> bool {
        matches!(self.kind, SpaceKind::Personal { .. })
    }

    /// Workspace admins and owners govern every shared space.
    fn governs(&self) -> bool {
        matches!(self.kind, SpaceKind::Shared(_))
            && matches!(
                self.workspace_role,
                Some(WorkspaceRole::Admin | WorkspaceRole::Owner)
            )
    }

    /// Renaming the space, and for a shared space changing its visibility: its owner, its
    /// managers, and workspace admins and owners (shared spaces only).
    pub fn can_manage(&self) -> bool {
        self.active()
            && (matches!(self.kind, SpaceKind::Personal { is_owner: true })
                || self.governs()
                || self.member_role == Some(SpaceRole::Manager))
    }

    /// Setting members and deleting: what managing takes, on a shared space.
    pub fn can_manage_members(&self) -> bool {
        self.can_manage() && !self.is_personal()
    }

    /// Writing the space's pages: whoever manages it, its editors, and everyone in an open space.
    pub fn can_edit(&self) -> bool {
        self.active()
            && (self.can_manage()
                || self.member_role.is_some_and(SpaceRole::can_edit)
                || self.kind == SpaceKind::Shared(SpaceVisibility::Open))
    }

    /// Reading the space and its pages: whoever may edit, any member, and everyone in a space
    /// that is not private.
    pub fn can_view(&self) -> bool {
        self.active()
            && (self.can_edit()
                || self.member_role.is_some()
                || matches!(
                    self.kind,
                    SpaceKind::Shared(SpaceVisibility::Open | SpaceVisibility::Visible)
                ))
    }
}

/// Trims a space name. A blank one is refused.
pub fn normalize_name(raw: &str) -> Result<String, SpaceError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(SpaceError::NameEmpty);
    }
    if name.chars().count() > NAME_MAX {
        return Err(SpaceError::NameTooLong);
    }
    Ok(name.to_owned())
}

/// Why a space change was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpaceError {
    #[error("a space needs a name")]
    NameEmpty,
    #[error("a space name can be at most {NAME_MAX} characters")]
    NameTooLong,
}

#[cfg(test)]
mod tests {
    use super::*;
    use SpaceVisibility::*;

    fn shared(
        visibility: SpaceVisibility,
        role: Option<WorkspaceRole>,
        member: Option<SpaceRole>,
    ) -> SpaceFacts {
        SpaceFacts {
            workspace_role: role,
            kind: SpaceKind::Shared(visibility),
            member_role: member,
        }
    }

    const MEMBER: Option<WorkspaceRole> = Some(WorkspaceRole::Member);

    /// (visibility, member role) → (view, edit, manage) for a workspace member.
    #[test]
    fn the_access_table() {
        let cases = [
            (Open, None, (true, true, false)),
            (Open, Some(SpaceRole::Viewer), (true, true, false)),
            (Open, Some(SpaceRole::Editor), (true, true, false)),
            (Open, Some(SpaceRole::Manager), (true, true, true)),
            (Visible, None, (true, false, false)),
            (Visible, Some(SpaceRole::Viewer), (true, false, false)),
            (Visible, Some(SpaceRole::Editor), (true, true, false)),
            (Visible, Some(SpaceRole::Manager), (true, true, true)),
            (Private, None, (false, false, false)),
            (Private, Some(SpaceRole::Viewer), (true, false, false)),
            (Private, Some(SpaceRole::Editor), (true, true, false)),
            (Private, Some(SpaceRole::Manager), (true, true, true)),
        ];
        for (visibility, member, (view, edit, manage)) in cases {
            let facts = shared(visibility, MEMBER, member);
            assert_eq!(facts.can_view(), view, "{visibility:?} {member:?} view");
            assert_eq!(facts.can_edit(), edit, "{visibility:?} {member:?} edit");
            assert_eq!(
                facts.can_manage(),
                manage,
                "{visibility:?} {member:?} manage"
            );
            assert_eq!(facts.can_manage_members(), manage);
        }
    }

    #[test]
    fn admins_and_owners_govern_every_shared_space() {
        for role in [WorkspaceRole::Admin, WorkspaceRole::Owner] {
            for visibility in SpaceVisibility::ALL {
                let facts = shared(visibility, Some(role), None);
                assert!(facts.can_view() && facts.can_edit() && facts.can_manage());
                assert!(facts.can_manage_members());
            }
        }
    }

    #[test]
    fn a_personal_space_is_its_owners_alone() {
        let own = SpaceFacts {
            workspace_role: MEMBER,
            kind: SpaceKind::Personal { is_owner: true },
            member_role: None,
        };
        assert!(own.can_view() && own.can_edit() && own.can_manage());
        assert!(!own.can_manage_members(), "no members to set");
        for role in [
            WorkspaceRole::Member,
            WorkspaceRole::Admin,
            WorkspaceRole::Owner,
        ] {
            let other = SpaceFacts {
                workspace_role: Some(role),
                kind: SpaceKind::Personal { is_owner: false },
                member_role: None,
            };
            assert!(
                !other.can_view(),
                "{role:?} cannot open someone's personal space"
            );
            assert!(!other.can_edit() && !other.can_manage());
        }
    }

    #[test]
    fn someone_who_left_the_workspace_has_no_access() {
        let gone = shared(Open, None, Some(SpaceRole::Manager));
        assert!(!gone.can_view() && !gone.can_edit() && !gone.can_manage());
        let gone_owner = SpaceFacts {
            workspace_role: None,
            kind: SpaceKind::Personal { is_owner: true },
            member_role: None,
        };
        assert!(!gone_owner.can_view());
    }

    #[test]
    fn names_are_trimmed_and_checked() {
        assert_eq!(normalize_name("  Design  "), Ok("Design".to_owned()));
        assert_eq!(normalize_name("   "), Err(SpaceError::NameEmpty));
        assert_eq!(
            normalize_name(&"x".repeat(NAME_MAX + 1)),
            Err(SpaceError::NameTooLong)
        );
        for v in SpaceVisibility::ALL {
            assert_eq!(SpaceVisibility::parse(v.as_str()), Some(v));
        }
        for r in SpaceRole::ALL {
            assert_eq!(SpaceRole::parse(r.as_str()), Some(r));
        }
    }
}
