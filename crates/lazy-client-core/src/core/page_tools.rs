//! The trash, moving, and searching of pages (D55, task 8.7).
//!
//! A channel's trash is asked for on its own. Restoring and removing for good set a state or remove
//! something, so they are safe to send again; a move is a save (it names the revision the page is
//! at and carries an operation id), so it is refused here while the page has unsaved edits and an
//! unknown outcome is sent again with the same operation id. A search is asked for each time the
//! text changes, and an answer for text that is no longer the text is dropped.

use lazy_domain::{ConversationId, OperationId, PageId, WorkspaceId};
use lazy_protocol::{ErrorCode, MovePageRequest, Page, PageList, PageSearchResponse};

use super::*;
use crate::pages::{MoveInFlight, MoveState, NotesLoad, PageSearchView};

/// A search is not made for less text than this (after trimming).
const MIN_SEARCH_CHARS: usize = 1;

impl ClientCore {
    /// Where moving the open page has got to.
    pub fn page_move(&self) -> &MoveState {
        &self.pages.move_state
    }

    /// The search over the workspace's pages, while there is text to search for.
    pub fn page_search(&self) -> Option<&PageSearchView> {
        self.pages.search.as_ref()
    }

    // ----- The trash -----

    pub(super) fn load_trash(&mut self, conversation: ConversationId, out: &mut Output) {
        if !self.ready() {
            return;
        }
        out.effects.push(Effect::LoadTrash { conversation });
    }

    pub(super) fn trash_loaded(
        &mut self,
        conversation: ConversationId,
        result: Result<PageList, RequestError>,
        out: &mut Output,
    ) {
        let view = self.pages.lists.entry(conversation).or_default();
        match result {
            Ok(list) => {
                view.trash = list.pages;
                view.trash_loaded = true;
                view.error = None;
            }
            Err(error) => view.error = Some(error.message()),
        }
        out.changes.push(Change::PagesChanged { conversation });
    }

    pub(super) fn restore_page(&mut self, page: PageId, out: &mut Output) {
        if !self.ready() {
            return;
        }
        out.effects.push(Effect::RestorePage { page });
    }

    pub(super) fn page_restored(
        &mut self,
        page: PageId,
        result: Result<Page, RequestError>,
        out: &mut Output,
    ) {
        match result {
            Ok(restored) => {
                let conversation = restored.conversation_id;
                if let Some(view) = self.pages.lists.get_mut(&conversation) {
                    view.trash.retain(|summary| summary.id != page);
                }
                self.put_summary(&restored);
                out.changes.push(Change::PagesChanged { conversation });
            }
            Err(error) => self.trash_error(page, error, out),
        }
    }

    pub(super) fn purge_page(&mut self, page: PageId, out: &mut Output) {
        if !self.ready() {
            return;
        }
        out.effects.push(Effect::PurgePage { page });
    }

    pub(super) fn page_purged(
        &mut self,
        page: PageId,
        result: Result<(), RequestError>,
        out: &mut Output,
    ) {
        // Removing what is already gone is what was asked for.
        let gone = match &result {
            Ok(()) => true,
            Err(RequestError::Rejected(api)) => api.code == ErrorCode::NotFound,
            Err(RequestError::Unknown(_)) => false,
        };
        if gone {
            let mut changed = Vec::new();
            for (conversation, view) in &mut self.pages.lists {
                let before = view.trash.len();
                view.trash.retain(|summary| summary.id != page);
                if view.trash.len() != before {
                    changed.push(*conversation);
                }
            }
            for conversation in changed {
                out.changes.push(Change::PagesChanged { conversation });
            }
        } else if let Err(error) = result {
            self.trash_error(page, error, out);
        }
    }

    /// Says on the channel's list why a change to a trashed page failed.
    fn trash_error(&mut self, page: PageId, error: RequestError, out: &mut Output) {
        let owner = self
            .pages
            .lists
            .iter()
            .find(|(_, view)| view.trash.iter().any(|summary| summary.id == page))
            .map(|(conversation, _)| *conversation);
        if let Some(conversation) = owner {
            self.pages.lists.entry(conversation).or_default().error = Some(error.message());
            out.changes.push(Change::PagesChanged { conversation });
        }
    }

    // ----- Moving -----

    /// Moves the open page to another channel.
    pub(super) fn move_page(&mut self, to: ConversationId, out: &mut Output) {
        if !self.ready() || self.pages.moving.is_some() {
            return;
        }
        let Some(open) = self.pages.open.as_ref() else {
            return;
        };
        let Some(page) = open.page.as_ref() else {
            return;
        };
        if page.trashed_at.is_some() || page.conversation_id == to {
            return;
        }
        if open.has_unsaved() || self.pages.in_flight.is_some() {
            self.pages.move_state = MoveState::Failed(
                "Save or discard your changes first, then move the page.".to_owned(),
            );
            out.changes.push(Change::OpenPageChanged);
            return;
        }
        let in_flight = MoveInFlight {
            operation: OperationId::generate(),
            to,
            base_revision: page.revision,
            resends: 0,
        };
        let effect = move_effect(open.id, &in_flight);
        self.pages.move_state = MoveState::Moving;
        self.pages.moving = Some(in_flight);
        out.effects.push(effect);
        out.changes.push(Change::OpenPageChanged);
    }

    pub(super) fn page_moved(
        &mut self,
        page: PageId,
        operation: OperationId,
        result: Result<Page, RequestError>,
        out: &mut Output,
    ) {
        let Some(in_flight) = self
            .pages
            .moving
            .take_if(|sent| sent.operation == operation)
        else {
            return;
        };
        match result {
            Ok(moved) => {
                // The page leaves the list it was in and joins the other.
                for view in self.pages.lists.values_mut() {
                    view.pages.retain(|summary| summary.id != page);
                }
                self.put_summary(&moved);
                let conversation = moved.conversation_id;
                if self.pages.open.as_ref().is_some_and(|open| open.id == page) {
                    // Still open, now in its new channel, with the edits it had (none: a move
                    // is refused while there are any).
                    self.show_page(moved, out);
                }
                self.pages.move_state = MoveState::Idle;
                out.changes.push(Change::PagesChanged { conversation });
                out.changes.push(Change::PagesChanged {
                    conversation: in_flight.to,
                });
            }
            Err(RequestError::Unknown(_)) if in_flight.resends < MAX_RESENDS => {
                let resent = MoveInFlight {
                    resends: in_flight.resends + 1,
                    ..in_flight
                };
                out.effects.push(move_effect(page, &resent));
                self.pages.moving = Some(resent);
            }
            Err(error) => {
                self.pages.move_state = MoveState::Failed(match &error {
                    RequestError::Rejected(api) if api.code == ErrorCode::StaleRevision => {
                        "The page changed while you were looking. Reload it and try again."
                            .to_owned()
                    }
                    other => other.message(),
                });
                out.changes.push(Change::OpenPageChanged);
            }
        }
    }

    // ----- Searching -----

    /// Searches the workspace's pages for `text`. Blank text ends the search.
    pub(super) fn search_pages(&mut self, text: String, out: &mut Output) {
        if !self.ready() {
            return;
        }
        let trimmed = text.trim();
        if trimmed.chars().count() < MIN_SEARCH_CHARS {
            self.clear_page_search(out);
            return;
        }
        let Some(workspace) = self.active_workspace() else {
            return;
        };
        let text = trimmed.to_owned();
        if self
            .pages
            .search
            .as_ref()
            .is_some_and(|view| view.text == text && view.workspace == workspace)
        {
            return;
        }
        self.pages.search = Some(PageSearchView {
            workspace,
            text: text.clone(),
            load: NotesLoad::Loading,
            // What was found for the text before stays until the new answer replaces it.
            results: self
                .pages
                .search
                .take()
                .map(|view| view.results)
                .unwrap_or_default(),
        });
        out.effects.push(Effect::SearchPages { workspace, text });
        out.changes.push(Change::PageSearchChanged);
    }

    pub(super) fn clear_page_search(&mut self, out: &mut Output) {
        if self.pages.search.take().is_some() {
            out.changes.push(Change::PageSearchChanged);
        }
    }

    pub(super) fn pages_searched(
        &mut self,
        workspace: WorkspaceId,
        text: String,
        result: Result<PageSearchResponse, RequestError>,
        out: &mut Output,
    ) {
        // An answer for text that is no longer being searched for is dropped.
        let Some(view) = self
            .pages
            .search
            .as_mut()
            .filter(|view| view.workspace == workspace && view.text == text)
        else {
            return;
        };
        match result {
            Ok(response) => {
                view.results = response.pages;
                view.load = NotesLoad::Ready;
            }
            Err(error) => view.load = NotesLoad::Failed(error.message()),
        }
        out.changes.push(Change::PageSearchChanged);
    }
}

fn move_effect(page: PageId, moving: &MoveInFlight) -> Effect {
    Effect::MovePage {
        page,
        request: MovePageRequest {
            operation_id: moving.operation,
            base_revision: moving.base_revision,
            conversation_id: moving.to,
        },
    }
}
