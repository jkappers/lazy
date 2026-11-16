//! Spaces in the core (D56): the list, making a shared space (sent again as the same create after
//! an unknown outcome), changes to the showing space, and a space that disappears.

mod common;

use common::{Driver, World};
use lazy_client_core::{Change, Effect, Input, RequestError, SpaceLoad};
use lazy_domain::{SpaceId, SpaceRole, SpaceVisibility, Timestamp};
use lazy_protocol::{ApiError, ErrorCode, Space, SpaceList, SpaceResponse};

fn space(world: &World, id: SpaceId, name: &str, owner: bool) -> Space {
    Space {
        id,
        workspace_id: world.workspace.id,
        name: name.into(),
        visibility: if owner {
            SpaceVisibility::Private
        } else {
            SpaceVisibility::Visible
        },
        owner_id: owner.then_some(world.me.id),
        role: (!owner).then_some(SpaceRole::Manager),
        can_edit: true,
        can_manage: true,
        member_count: u32::from(!owner),
        page_count: 0,
        has_trashed_pages: false,
        created_at: Timestamp::from_offset_date_time(time::OffsetDateTime::UNIX_EPOCH),
        updated_at: Timestamp::from_offset_date_time(time::OffsetDateTime::UNIX_EPOCH),
    }
}

fn response(space: Space) -> SpaceResponse {
    SpaceResponse {
        space,
        members: Vec::new(),
    }
}

#[test]
fn the_spaces_of_the_active_workspace_are_asked_for_and_kept() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let out = driver.send(Input::LoadSpaces);
    assert_eq!(
        out.effects,
        [Effect::LoadSpaces {
            workspace: world.workspace.id
        }]
    );
    assert_eq!(driver.core.spaces().load, SpaceLoad::Loading);
    let mine = space(&world, world.space, "My space", true);
    let shared = space(&world, world.second_space, "Design", false);
    let out = driver.send(Input::SpacesLoaded {
        workspace: world.workspace.id,
        result: Ok(SpaceList {
            spaces: vec![mine.clone(), shared.clone()],
        }),
    });
    assert!(out.changes.contains(&Change::SpacesChanged));
    let view = driver.core.spaces();
    assert_eq!(view.load, SpaceLoad::Ready);
    assert_eq!(view.personal().map(|s| s.id), Some(mine.id));
    assert_eq!(view.get(shared.id).map(|s| s.name.as_str()), Some("Design"));

    // A failure afterwards keeps what was shown and says so.
    driver.send(Input::SpacesLoaded {
        workspace: world.workspace.id,
        result: Err(RequestError::Unknown("offline".into())),
    });
    assert_eq!(driver.core.spaces().spaces.len(), 2);
    assert!(driver.core.spaces().error.is_some());
}

#[test]
fn a_create_of_unknown_outcome_is_sent_again_as_the_same_create() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let out = driver.send(Input::CreateSpace {
        name: "Design".into(),
        visibility: SpaceVisibility::Open,
    });
    let [Effect::CreateSpace { request, .. }] = &out.effects[..] else {
        panic!("{:?}", out.effects);
    };
    let request = request.clone();
    assert_eq!(driver.core.spaces().creating, Some(request.space_id));
    // A second ask while one is on its way does nothing.
    assert!(
        driver
            .send(Input::CreateSpace {
                name: "Other".into(),
                visibility: SpaceVisibility::Open,
            })
            .effects
            .is_empty()
    );

    let out = driver.send(Input::SpaceCreated {
        space: request.space_id,
        result: Err(RequestError::Unknown("timed out".into())),
    });
    let [Effect::CreateSpace { request: again, .. }] = &out.effects[..] else {
        panic!("{:?}", out.effects);
    };
    assert_eq!(*again, request, "the same id, so the server knows it");

    let made = space(&world, request.space_id, "Design", false);
    driver.send(Input::SpaceCreated {
        space: request.space_id,
        result: Ok(response(made.clone())),
    });
    assert_eq!(driver.core.spaces().creating, None);
    assert!(driver.core.spaces().get(made.id).is_some());
    let open = driver.core.open_space().expect("shown once made");
    assert_eq!((open.id, &open.load), (made.id, &SpaceLoad::Ready));
}

#[test]
fn changes_to_the_showing_space_go_one_at_a_time_and_a_lost_space_is_gone() {
    let world = World::new();
    let mut driver = Driver::ready(&world);
    let id = world.second_space;
    driver.send(Input::OpenSpace { space: id });
    driver.send(Input::SpaceLoaded {
        space: id,
        result: Ok(Some(response(space(&world, id, "Design", false)))),
    });

    let out = driver.send(Input::SetSpaceMember {
        space: id,
        user: world.other.id,
        role: Some(SpaceRole::Editor),
    });
    assert_eq!(
        out.effects,
        [Effect::SetSpaceMember {
            space: id,
            user: world.other.id,
            role: Some(SpaceRole::Editor)
        }]
    );
    assert!(driver.core.open_space().unwrap().busy);
    // Busy: another change waits for the answer.
    assert!(
        driver
            .send(Input::DeleteSpace { space: id })
            .effects
            .is_empty()
    );
    // A refusal is said, and what was shown stays.
    driver.send(Input::SpaceLoaded {
        space: id,
        result: Err(RequestError::Rejected(ApiError {
            code: ErrorCode::InvalidRequest,
            message: "a space needs at least one manager".into(),
        })),
    });
    let open = driver.core.open_space().unwrap();
    assert!(!open.busy && open.detail.is_some());
    assert_eq!(
        open.error.as_deref(),
        Some("a space needs at least one manager")
    );

    // Deleted: it is gone from the list and the view says so.
    driver.send(Input::DeleteSpace { space: id });
    driver.send(Input::SpaceLoaded {
        space: id,
        result: Ok(None),
    });
    assert!(driver.core.open_space().unwrap().gone);
    assert!(driver.core.spaces().get(id).is_none());
}
