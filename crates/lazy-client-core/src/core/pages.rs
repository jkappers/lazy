//! Pages (D55): lists of pages by space (D56), and one open page that is edited and saved.
//!
//! Pages are asked for, not pushed. A save names the revision it started from; the answer to a
//! save of a revision someone else has changed is a conflict, never an overwrite. A save whose
//! outcome is unknown is sent again with the **same** operation id, which the server answers
//! with the page as it now stands if it already applied it.

use lazy_domain::{OperationId, PageId, WorkspaceId};
use lazy_protocol::{
    CreatePageRequest, ErrorCode, Page, PageBodyMode, PageList, PageSummary, UpdatePageRequest,
};

use super::*;
use crate::pages::{OpenPage, PageListKey, PageListView, PageLoad, SaveInFlight, SaveState};

/// Everything held about pages and spaces.
#[derive(Debug, Default)]
pub(super) struct PagesState {
    /// The workspace the lists and spaces are of; they are dropped when another one is asked for.
    pub(super) workspace: Option<WorkspaceId>,
    pub(super) lists: HashMap<PageListKey, PageListView>,
    pub(super) open: Option<OpenPage>,
    pub(super) in_flight: Option<SaveInFlight>,
    /// Creates on their way, by page id, with the number of times each was sent again.
    creating: HashMap<PageId, (CreatePageRequest, u32)>,
    /// The spaces of `workspace` (D56).
    pub(super) spaces: crate::pages::SpacesView,
    /// The space showing with its members, if any.
    pub(super) open_space: Option<crate::pages::OpenSpace>,
    /// A space create on its way, with the number of times it was sent again.
    pub(super) space_creating: Option<(lazy_protocol::CreateSpaceRequest, u32)>,
    /// The history of the open page, while it is showing (task 8.4).
    pub(super) versions: Option<crate::pages::VersionsView>,
    pub(super) restoring: Option<crate::pages::RestoreInFlight>,
    /// Where moving the open page has got to (task 8.7).
    pub(super) move_state: crate::pages::MoveState,
    pub(super) moving: Option<crate::pages::MoveInFlight>,
    /// The search over the workspace's pages, while there is text.
    pub(super) search: Option<crate::pages::PageSearchView>,
    /// Files being added to the open page, and each one's send (with how many times it was sent
    /// again) while it is on its way.
    pub(super) uploads: Vec<crate::pages::PageUpload>,
    pub(super) upload_sends: HashMap<lazy_domain::AttachmentId, (crate::effect::Effect, u32)>,
    /// The library of files on the workspace's pages, while it is showing.
    pub(super) library: Option<crate::pages::FilesView>,
    /// Edits that are not saved, by page, as last handed to the runtime to keep (task 8.1).
    pub(super) drafts: HashMap<PageId, crate::model::PageDraft>,
    /// The page audit log, while it is showing (task 8.8).
    pub(super) audit: Option<crate::pages::AuditView>,
}

fn summary_of(page: &Page) -> PageSummary {
    PageSummary {
        id: page.id,
        space_id: page.space_id,
        space_name: page.space_name.clone(),
        creator_id: page.creator_id,
        title: page.title.clone(),
        excerpt: lazy_domain::page_markdown::plain_excerpt(
            &page.title,
            &page.body,
            lazy_domain::page::EXCERPT_CHARS,
        ),
        revision: page.revision,
        created_at: page.created_at,
        updated_at: page.updated_at,
        updated_by: page.updated_by,
        trashed_at: page.trashed_at,
        can_edit: page.can_edit,
        can_purge: page.can_purge,
    }
}

impl ClientCore {
    /// Pages of one space, or (`None`) of every space the person can see, as last asked for.
    pub fn page_list(&self, key: PageListKey) -> Option<&PageListView> {
        self.pages.lists.get(&key)
    }

    /// The page that is open, if any.
    pub fn open_page(&self) -> Option<&OpenPage> {
        self.pages.open.as_ref()
    }

    /// Forgets everything held about pages (the session ended).
    pub(super) fn clear_pages(&mut self) {
        self.pages = PagesState::default();
    }

    /// The active workspace, with the lists and spaces held dropped if they were of another one.
    pub(super) fn pages_workspace(&mut self, out: &mut Output) -> Option<WorkspaceId> {
        if !self.ready() {
            return None;
        }
        let workspace = self.active_workspace()?;
        if self.pages.workspace != Some(workspace) {
            self.pages.workspace = Some(workspace);
            self.pages.lists.clear();
            self.pages.spaces = crate::pages::SpacesView::default();
            self.pages.open_space = None;
            self.pages.space_creating = None;
            self.pages.search = None;
            self.pages.library = None;
            self.pages.audit = None;
            out.changes.push(Change::PagesChanged);
            out.changes.push(Change::SpacesChanged);
        }
        Some(workspace)
    }

    pub(super) fn load_pages(&mut self, key: PageListKey, out: &mut Output) {
        let Some(workspace) = self.pages_workspace(out) else {
            return;
        };
        out.effects.push(Effect::LoadPages {
            workspace,
            space: key,
        });
    }

    pub(super) fn pages_loaded(
        &mut self,
        key: PageListKey,
        result: Result<PageList, RequestError>,
        out: &mut Output,
    ) {
        let view = self.pages.lists.entry(key).or_default();
        match result {
            Ok(list) => {
                view.pages = list.pages;
                view.loaded = true;
                view.error = None;
            }
            Err(error) => view.error = Some(error.message()),
        }
        out.changes.push(Change::PagesChanged);
    }

    /// Makes a page and opens it. The core chooses the id, so a send that is repeated is the same
    /// create.
    pub(super) fn create_page(
        &mut self,
        space: Option<lazy_domain::SpaceId>,
        title: String,
        out: &mut Output,
    ) {
        let Some(workspace) = self.pages_workspace(out) else {
            return;
        };
        let request = CreatePageRequest {
            page_id: PageId::generate(),
            space_id: space,
            title,
            body: String::new(),
        };
        self.pages
            .creating
            .insert(request.page_id, (request.clone(), 0));
        out.effects.push(Effect::CreatePage { workspace, request });
    }

    pub(super) fn page_created(
        &mut self,
        page_id: PageId,
        result: Result<Page, RequestError>,
        out: &mut Output,
    ) {
        let Some((request, resends)) = self.pages.creating.remove(&page_id) else {
            return;
        };
        match result {
            Ok(page) => {
                self.put_summary(&page);
                out.changes.push(Change::PagesChanged);
                let id = page.id;
                self.show_page(page, out);
                self.start_notes(id, out);
            }
            Err(RequestError::Unknown(_)) if resends < MAX_RESENDS => {
                let Some(workspace) = self.pages.workspace else {
                    return;
                };
                self.pages
                    .creating
                    .insert(page_id, (request.clone(), resends + 1));
                out.effects.push(Effect::CreatePage { workspace, request });
            }
            Err(error) => {
                self.pages.lists.entry(request.space_id).or_default().error = Some(error.message());
                out.changes.push(Change::PagesChanged);
            }
        }
    }

    pub(super) fn open_page_by_id(&mut self, id: PageId, out: &mut Output) {
        if !self.ready() {
            return;
        }
        if self.pages.open.as_ref().is_some_and(|open| open.id == id) {
            return;
        }
        self.pages.in_flight = None;
        self.reset_move();
        self.close_versions(out);
        self.end_notes(out);
        self.end_uploads(out);
        self.pages.open = Some(OpenPage {
            id,
            load: PageLoad::Loading,
            page: None,
            title: String::new(),
            body: String::new(),
            save: SaveState::Idle,
        });
        out.changes.push(Change::OpenPageChanged);
        out.effects.push(Effect::LoadPage { page: id });
    }

    /// Shows `page` as the open page, replacing whatever was open.
    pub(super) fn show_page(&mut self, page: Page, out: &mut Output) {
        self.pages.in_flight = None;
        let mut open = OpenPage {
            id: page.id,
            load: PageLoad::Ready,
            title: page.title.clone(),
            body: page.body.clone(),
            page: Some(page.clone()),
            save: SaveState::Idle,
        };
        // Edits kept from before a crash or quit come back, as unsaved edits; over a page that has
        // changed since they started they come back as a conflict, so nothing is overwritten.
        if let Some(draft) = self.pages.drafts.get(&page.id).cloned() {
            if draft.title == page.title && draft.body == page.body {
                self.pages.drafts.remove(&page.id);
                self.persist_page_drafts(out);
            } else {
                open.title = draft.title;
                open.body = draft.body;
                if draft.base_revision != page.revision {
                    open.save = SaveState::Conflict;
                }
            }
        }
        self.pages.open = Some(open);
        out.changes.push(Change::OpenPageChanged);
    }

    fn persist_page_drafts(&self, out: &mut Output) {
        let mut drafts: Vec<crate::model::PageDraft> =
            self.pages.drafts.values().cloned().collect();
        drafts.sort_by_key(|draft| draft.page.as_uuid());
        out.effects.push(Effect::PersistPageDrafts(drafts));
    }

    /// Keeps the open page's unsaved edits on disk, and lets go of them once they are saved.
    /// Called after every input; it does nothing unless the edits changed.
    pub(super) fn sync_page_draft(&mut self, out: &mut Output) {
        let Some(open) = self.pages.open.as_ref() else {
            return;
        };
        let (PageLoad::Ready, Some(page)) = (&open.load, &open.page) else {
            return;
        };
        let id = open.id;
        let existing = self.pages.drafts.get(&id);
        if !open.has_unsaved() {
            if existing.is_some() {
                self.pages.drafts.remove(&id);
                self.persist_page_drafts(out);
            }
            return;
        }
        // While in conflict the edits still started from the revision they started from.
        let base_revision = match (&open.save, existing) {
            (SaveState::Conflict, Some(draft)) => draft.base_revision,
            _ => page.revision,
        };
        if existing.is_some_and(|draft| {
            draft.base_revision == base_revision
                && draft.title == open.title
                && draft.body == open.body
        }) {
            return;
        }
        let draft = crate::model::PageDraft {
            page: id,
            base_revision,
            title: open.title.clone(),
            body: open.body.clone(),
        };
        self.pages.drafts.insert(id, draft);
        self.persist_page_drafts(out);
    }

    pub(super) fn page_loaded(
        &mut self,
        id: PageId,
        result: Result<Page, RequestError>,
        out: &mut Output,
    ) {
        let Some(open) = self.pages.open.as_mut().filter(|open| open.id == id) else {
            return;
        };
        match result {
            Ok(page) => {
                self.put_summary(&page);
                self.show_page(page, out);
                self.start_notes(id, out);
                out.changes.push(Change::PagesChanged);
            }
            Err(error) => {
                open.load = PageLoad::Failed(error.message());
                out.changes.push(Change::OpenPageChanged);
            }
        }
    }

    /// Closes the open page. Edits that were not saved are sent first, once: the page is gone by
    /// the time the answer comes, so a refusal or an unknown outcome is not shown or repeated.
    /// Nothing is sent when a save is already on its way (its edits are the ones it carries), or
    /// when the page is in conflict (those edits would be refused again).
    pub(super) fn close_page(&mut self, out: &mut Output) {
        let Some(open) = self.pages.open.take() else {
            return;
        };
        self.close_versions(out);
        self.end_notes(out);
        self.end_uploads(out);
        self.reset_move();
        let sendable = self.pages.in_flight.is_none()
            && open.load == PageLoad::Ready
            && open.save != SaveState::Conflict
            && open.has_unsaved()
            && self.ready();
        if sendable && let Some(page) = &open.page {
            let flush = SaveInFlight {
                operation: OperationId::generate(),
                base_revision: page.revision,
                title: open.title.clone(),
                body: open.body.clone(),
                resends: 0,
            };
            out.effects.push(save_effect(open.id, &flush));
        }
        self.pages.in_flight = None;
        out.changes.push(Change::OpenPageChanged);
    }

    /// The person changed the title and/or body of the open page.
    pub(super) fn edit_page(
        &mut self,
        title: Option<String>,
        body: Option<String>,
        out: &mut Output,
    ) {
        let Some(open) = self.pages.open.as_mut() else {
            return;
        };
        let editable = open.load == PageLoad::Ready
            && open
                .page
                .as_ref()
                .is_some_and(|page| page.trashed_at.is_none());
        if !editable {
            return;
        }
        let mut changed = false;
        if let Some(title) = title.filter(|title| *title != open.title) {
            open.title = title;
            changed = true;
        }
        if let Some(body) = body.filter(|body| *body != open.body) {
            open.body = body;
            changed = true;
        }
        if changed {
            // A new edit makes an earlier failure or conflict stale news only for failures; a
            // conflict stays until the person reloads.
            if matches!(open.save, SaveState::Failed(_)) {
                open.save = SaveState::Idle;
            }
            out.changes.push(Change::OpenPageChanged);
        }
    }

    /// Sends the open page's edits, unless a save is already on its way or nothing changed.
    pub(super) fn save_page(&mut self, out: &mut Output) {
        if !self.ready() || self.pages.in_flight.is_some() {
            return;
        }
        let Some(open) = self.pages.open.as_mut() else {
            return;
        };
        if open.load != PageLoad::Ready || open.save == SaveState::Conflict || !open.has_unsaved() {
            return;
        }
        let Some(base_revision) = open.page.as_ref().map(|page| page.revision) else {
            return;
        };
        let in_flight = SaveInFlight {
            operation: OperationId::generate(),
            base_revision,
            title: open.title.clone(),
            body: open.body.clone(),
            resends: 0,
        };
        open.save = SaveState::Saving;
        let effect = save_effect(open.id, &in_flight);
        self.pages.in_flight = Some(in_flight);
        out.effects.push(effect);
        out.changes.push(Change::OpenPageChanged);
    }

    pub(super) fn page_saved(
        &mut self,
        id: PageId,
        operation: OperationId,
        result: Result<Page, RequestError>,
        out: &mut Output,
    ) {
        // A save whose page was closed meanwhile still settles the edits it carried.
        if let Ok(saved) = &result
            && self
                .pages
                .drafts
                .get(&id)
                .is_some_and(|draft| draft.title == saved.title && draft.body == saved.body)
        {
            self.pages.drafts.remove(&id);
            self.persist_page_drafts(out);
        }
        let Some(in_flight) = self
            .pages
            .in_flight
            .take_if(|sent| sent.operation == operation)
        else {
            return;
        };
        if self.pages.open.as_ref().is_none_or(|open| open.id != id) {
            return;
        }
        match result {
            Ok(page) => {
                self.put_summary(&page);
                if let Some(open) = self.pages.open.as_mut() {
                    // Edits made while the save was on its way stay; they are saved next.
                    open.page = Some(page);
                    open.save = SaveState::Idle;
                }
                out.changes.push(Change::PagesChanged);
                out.changes.push(Change::OpenPageChanged);
            }
            Err(RequestError::Unknown(_)) if in_flight.resends < MAX_RESENDS => {
                // The same save again: the server recognizes its operation id.
                let resent = SaveInFlight {
                    resends: in_flight.resends + 1,
                    ..in_flight
                };
                out.effects.push(save_effect(id, &resent));
                self.pages.in_flight = Some(resent);
            }
            Err(error) => {
                let state = match &error {
                    RequestError::Rejected(api) if api.code == ErrorCode::StaleRevision => {
                        SaveState::Conflict
                    }
                    other => SaveState::Failed(other.message()),
                };
                if let Some(open) = self.pages.open.as_mut() {
                    open.save = state;
                }
                out.changes.push(Change::OpenPageChanged);
            }
        }
    }

    /// Throws away the open page's edits and fetches the current page (the answer to a conflict).
    pub(super) fn reload_page(&mut self, out: &mut Output) {
        let Some(id) = self.pages.open.as_ref().map(|open| open.id) else {
            return;
        };
        self.pages.in_flight = None;
        self.pages.open = None;
        if self.pages.drafts.remove(&id).is_some() {
            self.persist_page_drafts(out);
        }
        self.open_page_by_id(id, out);
    }

    pub(super) fn trash_page(&mut self, id: PageId, out: &mut Output) {
        if !self.ready() {
            return;
        }
        out.effects.push(Effect::TrashPage { page: id });
    }

    pub(super) fn page_trashed(
        &mut self,
        id: PageId,
        result: Result<Page, RequestError>,
        out: &mut Output,
    ) {
        match result {
            Ok(_) => {
                for view in self.pages.lists.values_mut() {
                    view.pages.retain(|summary| summary.id != id);
                    view.trash_loaded = false;
                }
                if self.pages.open.as_ref().is_some_and(|open| open.id == id) {
                    // Gone, not closed: edits to a page in the trash are not sent.
                    self.pages.open = None;
                    self.pages.in_flight = None;
                    self.close_versions(out);
                    self.end_notes(out);
                    self.end_uploads(out);
                    self.reset_move();
                    out.changes.push(Change::OpenPageChanged);
                }
                out.changes.push(Change::PagesChanged);
            }
            Err(error) => {
                if let Some(open) = self.pages.open.as_mut().filter(|open| open.id == id) {
                    open.save = SaveState::Failed(error.message());
                    out.changes.push(Change::OpenPageChanged);
                }
            }
        }
    }

    /// Forgets a move that was on its way or had failed (the page changed or closed).
    pub(super) fn reset_move(&mut self) {
        self.pages.moving = None;
        self.pages.move_state = crate::pages::MoveState::Idle;
    }

    /// Records `page` in the lists it belongs in (every space's, and its space's), newest change
    /// first, and takes it out of the list of a space it has left.
    pub(super) fn put_summary(&mut self, page: &Page) {
        let summary = summary_of(page);
        for (key, view) in &mut self.pages.lists {
            let belongs = key.is_none_or(|space| space == page.space_id);
            let at = view
                .pages
                .iter()
                .position(|existing| existing.id == page.id);
            match (belongs, at) {
                (true, Some(at)) => view.pages[at] = summary.clone(),
                (true, None) => view.pages.push(summary.clone()),
                (false, Some(at)) => {
                    view.pages.remove(at);
                }
                _ => {}
            }
            view.pages
                .sort_by_key(|page| std::cmp::Reverse((page.updated_at, page.id)));
        }
        // A page arriving in a list nobody asked for yet still makes the list exist.
        for key in [None, Some(page.space_id)] {
            self.pages.lists.entry(key).or_insert_with(|| PageListView {
                pages: vec![summary.clone()],
                ..PageListView::default()
            });
        }
    }
}

fn save_effect(page: PageId, save: &SaveInFlight) -> Effect {
    Effect::SavePage {
        page,
        request: UpdatePageRequest {
            operation_id: save.operation,
            base_revision: save.base_revision,
            title: Some(save.title.clone()),
            body: Some(save.body.clone()),
            mode: PageBodyMode::Replace,
        },
    }
}
