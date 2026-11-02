//! The history of the open page (D42, task 8.4): the list of kept versions, the text of the one
//! chosen, and making it current.
//!
//! Restoring is a save: it names the revision the page is at, so it is refused here while the
//! page has edits that were not saved (they would be lost) or a save is on its way, and by the
//! server when someone else changed the page. An unknown outcome is sent again with the **same**
//! operation id, which the server answers with the page as it now stands if it already applied it.

use lazy_domain::{OperationId, PageId, PageVersionId};
use lazy_protocol::{ErrorCode, Page, PageVersion, PageVersionList, RestorePageVersionRequest};

use super::*;
use crate::pages::{RestoreInFlight, RestoreState, VersionPreview, VersionsLoad, VersionsView};

impl ClientCore {
    /// The history of the open page, while it is showing.
    pub fn page_versions(&self) -> Option<&VersionsView> {
        self.pages.versions.as_ref()
    }

    pub(super) fn open_versions(&mut self, out: &mut Output) {
        if !self.ready() {
            return;
        }
        let Some(page) = self
            .pages
            .open
            .as_ref()
            .filter(|open| open.page.is_some())
            .map(|o| o.id)
        else {
            return;
        };
        if self
            .pages
            .versions
            .as_ref()
            .is_some_and(|view| view.page == page)
        {
            return;
        }
        self.pages.versions = Some(VersionsView {
            page,
            load: VersionsLoad::Loading,
            versions: Vec::new(),
            selected: None,
            preview: VersionPreview::None,
            restore: RestoreState::Idle,
        });
        self.pages.restoring = None;
        out.effects.push(Effect::LoadVersions { page });
        out.changes.push(Change::VersionsChanged);
    }

    pub(super) fn close_versions(&mut self, out: &mut Output) {
        if self.pages.versions.take().is_some() {
            self.pages.restoring = None;
            out.changes.push(Change::VersionsChanged);
        }
    }

    pub(super) fn versions_loaded(
        &mut self,
        page: PageId,
        result: Result<PageVersionList, RequestError>,
        out: &mut Output,
    ) {
        let Some(view) = self
            .pages
            .versions
            .as_mut()
            .filter(|view| view.page == page)
        else {
            return;
        };
        match result {
            Ok(list) => {
                view.versions = list.versions;
                view.load = VersionsLoad::Ready;
                // A chosen version that is gone (removed to make room) is no longer chosen.
                if let Some(chosen) = view.selected
                    && !view.versions.iter().any(|version| version.id == chosen)
                {
                    view.selected = None;
                    view.preview = VersionPreview::None;
                }
            }
            Err(error) => view.load = VersionsLoad::Failed(error.message()),
        }
        out.changes.push(Change::VersionsChanged);
    }

    /// Chooses a version of the list and asks for its text.
    pub(super) fn select_version(&mut self, version: PageVersionId, out: &mut Output) {
        let Some(view) = self.pages.versions.as_mut() else {
            return;
        };
        if !view.versions.iter().any(|known| known.id == version) {
            return;
        }
        if view.restore == RestoreState::Restoring {
            return;
        }
        view.selected = Some(version);
        view.preview = VersionPreview::Loading(version);
        view.restore = RestoreState::Idle;
        let page = view.page;
        out.effects.push(Effect::LoadVersion { page, version });
        out.changes.push(Change::VersionsChanged);
    }

    /// Goes back to the page as it is, with nothing chosen.
    pub(super) fn clear_version(&mut self, out: &mut Output) {
        let Some(view) = self.pages.versions.as_mut() else {
            return;
        };
        if view.restore == RestoreState::Restoring {
            return;
        }
        view.selected = None;
        view.preview = VersionPreview::None;
        view.restore = RestoreState::Idle;
        out.changes.push(Change::VersionsChanged);
    }

    pub(super) fn version_loaded(
        &mut self,
        page: PageId,
        version: PageVersionId,
        result: Result<PageVersion, RequestError>,
        out: &mut Output,
    ) {
        let Some(view) = self
            .pages
            .versions
            .as_mut()
            .filter(|view| view.page == page)
        else {
            return;
        };
        // An answer for a version that is no longer the chosen one is dropped.
        if view.selected != Some(version) {
            return;
        }
        view.preview = match result {
            Ok(loaded) => VersionPreview::Ready(loaded),
            Err(error) => VersionPreview::Failed(error.message()),
        };
        out.changes.push(Change::VersionsChanged);
    }

    /// Makes the chosen version the page's current one.
    pub(super) fn restore_version(&mut self, out: &mut Output) {
        if !self.ready() || self.pages.restoring.is_some() {
            return;
        }
        let Some(open) = self.pages.open.as_ref() else {
            return;
        };
        let Some(view) = self.pages.versions.as_mut() else {
            return;
        };
        let (Some(version), VersionPreview::Ready(_), Some(page)) =
            (view.selected, &view.preview, open.page.as_ref())
        else {
            return;
        };
        if view.page != open.id || page.trashed_at.is_some() {
            return;
        }
        if open.has_unsaved() || self.pages.in_flight.is_some() {
            view.restore = RestoreState::Failed(
                "Save or discard your changes first, then restore.".to_owned(),
            );
            out.changes.push(Change::VersionsChanged);
            return;
        }
        let in_flight = RestoreInFlight {
            operation: OperationId::generate(),
            version,
            base_revision: page.revision,
            resends: 0,
        };
        view.restore = RestoreState::Restoring;
        let effect = restore_effect(view.page, &in_flight);
        self.pages.restoring = Some(in_flight);
        out.effects.push(effect);
        out.changes.push(Change::VersionsChanged);
    }

    pub(super) fn version_restored(
        &mut self,
        page: PageId,
        operation: OperationId,
        result: Result<Page, RequestError>,
        out: &mut Output,
    ) {
        let Some(in_flight) = self
            .pages
            .restoring
            .take_if(|sent| sent.operation == operation)
        else {
            return;
        };
        if self
            .pages
            .versions
            .as_ref()
            .is_none_or(|view| view.page != page)
        {
            return;
        }
        match result {
            Ok(restored) => {
                self.put_summary(&restored);
                let conversation = restored.conversation_id;
                if self.pages.open.as_ref().is_some_and(|open| open.id == page) {
                    self.show_page(restored, out);
                }
                if let Some(view) = self.pages.versions.as_mut() {
                    view.selected = None;
                    view.preview = VersionPreview::None;
                    view.restore = RestoreState::Idle;
                    // The restore kept what it replaced: the list has one more.
                    view.load = VersionsLoad::Loading;
                }
                out.effects.push(Effect::LoadVersions { page });
                out.changes.push(Change::PagesChanged { conversation });
                out.changes.push(Change::VersionsChanged);
            }
            Err(RequestError::Unknown(_)) if in_flight.resends < MAX_RESENDS => {
                let resent = RestoreInFlight {
                    resends: in_flight.resends + 1,
                    ..in_flight
                };
                out.effects.push(restore_effect(page, &resent));
                self.pages.restoring = Some(resent);
            }
            Err(error) => {
                let message = match &error {
                    RequestError::Rejected(api) if api.code == ErrorCode::StaleRevision => {
                        "The page changed while you were looking. Reload it and try again."
                            .to_owned()
                    }
                    other => other.message(),
                };
                if let Some(view) = self.pages.versions.as_mut() {
                    view.restore = RestoreState::Failed(message);
                }
                out.changes.push(Change::VersionsChanged);
            }
        }
    }
}

fn restore_effect(page: PageId, restore: &RestoreInFlight) -> Effect {
    Effect::RestoreVersion {
        page,
        version: restore.version,
        request: RestorePageVersionRequest {
            operation_id: restore.operation,
            base_revision: restore.base_revision,
        },
    }
}
