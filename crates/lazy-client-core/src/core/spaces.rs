//! Spaces (D56): the spaces of the active workspace, and one space showing with its members.
//!
//! Spaces are asked for, not pushed, as pages are. Creating a shared space carries an id the core
//! chooses, so a create whose outcome is unknown is sent again as the same create. The other
//! changes (name, visibility, a member's role, deleting) set a state, so they are safe to repeat;
//! the core sends each once and shows a failure instead of guessing.

use lazy_domain::{SpaceId, SpaceRole, SpaceVisibility, UserId, WorkspaceId};
use lazy_protocol::{CreateSpaceRequest, ErrorCode, SpaceList, SpaceResponse, UpdateSpaceRequest};

use super::*;
use crate::pages::{OpenSpace, SpaceLoad, SpacesView};

impl ClientCore {
    /// The spaces of the active workspace the person can see, as last asked for.
    pub fn spaces(&self) -> &SpacesView {
        &self.pages.spaces
    }

    /// The space showing with its members, if any.
    pub fn open_space(&self) -> Option<&OpenSpace> {
        self.pages.open_space.as_ref()
    }

    pub(super) fn load_spaces(&mut self, out: &mut Output) {
        let Some(workspace) = self.pages_workspace(out) else {
            return;
        };
        if self.pages.spaces.workspace != Some(workspace) {
            self.pages.spaces = SpacesView {
                workspace: Some(workspace),
                ..SpacesView::default()
            };
            out.changes.push(Change::SpacesChanged);
        }
        out.effects.push(Effect::LoadSpaces { workspace });
    }

    pub(super) fn spaces_loaded(
        &mut self,
        workspace: WorkspaceId,
        result: Result<SpaceList, RequestError>,
        out: &mut Output,
    ) {
        if self.pages.workspace != Some(workspace) {
            return;
        }
        let view = &mut self.pages.spaces;
        view.workspace = Some(workspace);
        match result {
            Ok(list) => {
                view.spaces = list.spaces;
                view.load = SpaceLoad::Ready;
            }
            // What was shown stays; the failure is said once.
            Err(error) if view.load == SpaceLoad::Ready => view.error = Some(error.message()),
            Err(error) => view.load = SpaceLoad::Failed(error.message()),
        }
        out.changes.push(Change::SpacesChanged);
    }

    /// Keeps `space` in the list as the server last described it.
    fn put_space(&mut self, space: &lazy_protocol::Space) {
        if self.pages.workspace != Some(space.workspace_id) {
            return;
        }
        self.pages.spaces.workspace = Some(space.workspace_id);
        let spaces = &mut self.pages.spaces.spaces;
        match spaces.iter_mut().find(|held| held.id == space.id) {
            Some(held) => *held = space.clone(),
            None => {
                spaces.push(space.clone());
                // The personal space first, then by name.
                spaces.sort_by_key(|space| (space.owner_id.is_none(), space.name.to_lowercase()));
            }
        }
    }

    pub(super) fn open_space_by_id(&mut self, space: SpaceId, out: &mut Output) {
        if self.pages_workspace(out).is_none() {
            return;
        }
        self.pages.open_space = Some(OpenSpace {
            id: space,
            load: SpaceLoad::Loading,
            detail: None,
            busy: false,
            error: None,
            gone: false,
        });
        out.changes.push(Change::SpacesChanged);
        out.effects.push(Effect::LoadSpace { space });
    }

    pub(super) fn close_space(&mut self, out: &mut Output) {
        if self.pages.open_space.take().is_some() {
            out.changes.push(Change::SpacesChanged);
        }
    }

    /// The answer to asking for a space, or to a change made to it.
    pub(super) fn space_loaded(
        &mut self,
        space: SpaceId,
        result: Result<Option<SpaceResponse>, RequestError>,
        out: &mut Output,
    ) {
        let gone = match &result {
            Ok(None) => true,
            Err(RequestError::Rejected(api)) => api.code == ErrorCode::NotFound,
            _ => false,
        };
        if gone {
            self.pages.spaces.spaces.retain(|held| held.id != space);
            self.pages.lists.remove(&Some(space));
        }
        if let Ok(Some(response)) = &result {
            self.put_space(&response.space);
        }
        if let Some(open) = self
            .pages
            .open_space
            .as_mut()
            .filter(|open| open.id == space)
        {
            open.busy = false;
            match result {
                Ok(Some(response)) => {
                    open.detail = Some(response);
                    open.load = SpaceLoad::Ready;
                    open.error = None;
                }
                _ if gone => open.gone = true,
                Ok(None) => {}
                Err(error) if open.load == SpaceLoad::Ready => open.error = Some(error.message()),
                Err(error) => open.load = SpaceLoad::Failed(error.message()),
            }
        }
        if gone {
            out.changes.push(Change::PagesChanged);
        }
        out.changes.push(Change::SpacesChanged);
    }

    pub(super) fn create_space(
        &mut self,
        name: String,
        visibility: SpaceVisibility,
        out: &mut Output,
    ) {
        let Some(workspace) = self.pages_workspace(out) else {
            return;
        };
        if self.pages.space_creating.is_some() {
            return;
        }
        let request = CreateSpaceRequest {
            space_id: SpaceId::generate(),
            name,
            visibility,
        };
        self.pages.spaces.creating = Some(request.space_id);
        self.pages.spaces.error = None;
        self.pages.space_creating = Some((request.clone(), 0));
        out.effects.push(Effect::CreateSpace { workspace, request });
        out.changes.push(Change::SpacesChanged);
    }

    pub(super) fn space_created(
        &mut self,
        space: SpaceId,
        result: Result<SpaceResponse, RequestError>,
        out: &mut Output,
    ) {
        let Some((request, resends)) = self
            .pages
            .space_creating
            .take_if(|(request, _)| request.space_id == space)
        else {
            return;
        };
        match result {
            Ok(response) => {
                self.pages.spaces.creating = None;
                self.put_space(&response.space);
                // Shown at once, as made.
                self.pages.open_space = Some(OpenSpace {
                    id: space,
                    load: SpaceLoad::Ready,
                    detail: Some(response),
                    busy: false,
                    error: None,
                    gone: false,
                });
            }
            Err(RequestError::Unknown(_)) if resends < MAX_RESENDS => {
                if let Some(workspace) = self.pages.workspace {
                    self.pages.space_creating = Some((request.clone(), resends + 1));
                    out.effects.push(Effect::CreateSpace { workspace, request });
                    return;
                }
            }
            Err(error) => {
                self.pages.spaces.creating = None;
                self.pages.spaces.error = Some(error.message());
            }
        }
        out.changes.push(Change::SpacesChanged);
    }

    /// Marks the open space busy before a change to it is sent; `false` when it is not the one
    /// showing or a change is already on its way.
    fn start_space_change(&mut self, space: SpaceId, out: &mut Output) -> bool {
        if !self.ready() {
            return false;
        }
        let Some(open) = self
            .pages
            .open_space
            .as_mut()
            .filter(|open| open.id == space)
        else {
            return false;
        };
        if open.busy || open.gone {
            return false;
        }
        open.busy = true;
        open.error = None;
        out.changes.push(Change::SpacesChanged);
        true
    }

    pub(super) fn update_space(
        &mut self,
        space: SpaceId,
        request: UpdateSpaceRequest,
        out: &mut Output,
    ) {
        if self.start_space_change(space, out) {
            out.effects.push(Effect::UpdateSpace { space, request });
        }
    }

    pub(super) fn set_space_member(
        &mut self,
        space: SpaceId,
        user: UserId,
        role: Option<SpaceRole>,
        out: &mut Output,
    ) {
        if self.start_space_change(space, out) {
            out.effects
                .push(Effect::SetSpaceMember { space, user, role });
        }
    }

    pub(super) fn delete_space(&mut self, space: SpaceId, out: &mut Output) {
        if self.start_space_change(space, out) {
            out.effects.push(Effect::DeleteSpace { space });
        }
    }
}
