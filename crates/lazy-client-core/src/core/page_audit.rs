//! The page audit log (D55, task 8.8): what happened to the workspace's pages, for the people who
//! manage the workspace. The server decides who may read it; the core only offers it to admins
//! and owners.

use lazy_domain::{WorkspaceId, WorkspaceRole};
use lazy_protocol::PageAuditList;

use super::*;
use crate::pages::{AuditView, NotesLoad};

impl ClientCore {
    /// The audit log while it is showing.
    pub fn page_audit(&self) -> Option<&AuditView> {
        self.pages.audit.as_ref()
    }

    /// Whether to offer the audit log: admins and owners of the active workspace.
    pub fn can_view_page_audit(&self) -> bool {
        self.active_workspace().is_some_and(|workspace| {
            self.role_in(workspace)
                .is_some_and(|role| role >= WorkspaceRole::Admin)
        })
    }

    pub(super) fn open_page_audit(&mut self, out: &mut Output) {
        if !self.ready() || self.pages.audit.is_some() || !self.can_view_page_audit() {
            return;
        }
        let Some(workspace) = self.active_workspace() else {
            return;
        };
        self.pages.audit = Some(AuditView {
            workspace,
            load: NotesLoad::Loading,
            entries: Vec::new(),
            next: None,
            loading_more: false,
        });
        out.effects.push(Effect::LoadPageAudit {
            workspace,
            before: None,
        });
        out.changes.push(Change::PageAuditChanged);
    }

    pub(super) fn close_page_audit(&mut self, out: &mut Output) {
        if self.pages.audit.take().is_some() {
            out.changes.push(Change::PageAuditChanged);
        }
    }

    pub(super) fn load_more_page_audit(&mut self, out: &mut Output) {
        let Some(view) = self.pages.audit.as_mut() else {
            return;
        };
        let (Some(before), false) = (view.next, view.loading_more) else {
            return;
        };
        view.loading_more = true;
        out.effects.push(Effect::LoadPageAudit {
            workspace: view.workspace,
            before: Some(before),
        });
        out.changes.push(Change::PageAuditChanged);
    }

    pub(super) fn page_audit_loaded(
        &mut self,
        workspace: WorkspaceId,
        before: Option<i64>,
        result: Result<PageAuditList, RequestError>,
        out: &mut Output,
    ) {
        let Some(view) = self
            .pages
            .audit
            .as_mut()
            .filter(|view| view.workspace == workspace)
        else {
            return;
        };
        match (before, result) {
            // The first page.
            (None, Ok(list)) => {
                view.entries = list.entries;
                view.next = list.next;
                view.load = NotesLoad::Ready;
            }
            (None, Err(error)) => view.load = NotesLoad::Failed(error.message()),
            // Older entries: only if they are the ones asked for.
            (Some(asked), Ok(list)) if view.loading_more && view.next == Some(asked) => {
                view.entries.extend(list.entries);
                view.next = list.next;
                view.loading_more = false;
            }
            // A failure to read older ones leaves the cursor so the person can try again.
            (Some(asked), Err(_)) if view.next == Some(asked) => view.loading_more = false,
            _ => return,
        }
        out.changes.push(Change::PageAuditChanged);
    }
}
