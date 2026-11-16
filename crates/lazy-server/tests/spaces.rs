//! Spaces (D56): personal and shared spaces, who sees and writes what, members and their roles, at
//! least one manager, deleting only empty spaces, and the audit entries spaces make.

mod common;

use common::*;
use lazy_domain::{PageId, SpaceId, SpaceRole, SpaceVisibility};
use lazy_protocol::api::paths;
use lazy_protocol::{
    ErrorCode, PageAuditAction, PageAuditList, PageResponse, Space, SpaceList, SpaceResponse,
};
use serde_json::json;
use sqlx::PgPool;

async fn denied(response: reqwest::Response, code: ErrorCode) {
    let (status, error) = api_error(response).await;
    assert_error(status, &error, code);
}

async fn space_of(response: reqwest::Response) -> SpaceResponse {
    let status = response.status();
    assert!(status.is_success(), "expected success, got {status}");
    response.json().await.expect("json")
}

impl App {
    async fn create_space_raw(
        &self,
        who: &Account,
        id: SpaceId,
        name: &str,
        visibility: &str,
    ) -> reqwest::Response {
        self.call(
            reqwest::Method::POST,
            &paths::spaces(self.workspace_id),
            who,
            Some(json!({ "space_id": id, "name": name, "visibility": visibility })),
        )
        .await
    }

    async fn new_space(&self, who: &Account, name: &str, visibility: &str) -> Space {
        space_of(
            self.create_space_raw(who, SpaceId::generate(), name, visibility)
                .await,
        )
        .await
        .space
    }

    async fn spaces(&self, who: &Account) -> Vec<Space> {
        let response = self
            .call(
                reqwest::Method::GET,
                &paths::spaces(self.workspace_id),
                who,
                None,
            )
            .await;
        assert!(response.status().is_success(), "{}", response.status());
        response.json::<SpaceList>().await.expect("json").spaces
    }

    async fn get_space_raw(&self, who: &Account, id: SpaceId) -> reqwest::Response {
        self.call(reqwest::Method::GET, &paths::space(id), who, None)
            .await
    }

    async fn patch_space(
        &self,
        who: &Account,
        id: SpaceId,
        body: serde_json::Value,
    ) -> reqwest::Response {
        self.call(reqwest::Method::PATCH, &paths::space(id), who, Some(body))
            .await
    }

    async fn set_member(
        &self,
        who: &Account,
        id: SpaceId,
        member: &Account,
        role: Option<&str>,
    ) -> reqwest::Response {
        let path = paths::space_member(id, member.user.id);
        match role {
            Some(role) => {
                self.call(
                    reqwest::Method::PUT,
                    &path,
                    who,
                    Some(json!({ "role": role })),
                )
                .await
            }
            None => self.call(reqwest::Method::DELETE, &path, who, None).await,
        }
    }

    async fn delete_space_raw(&self, who: &Account, id: SpaceId) -> reqwest::Response {
        self.call(reqwest::Method::DELETE, &paths::space(id), who, None)
            .await
    }

    async fn page_in(&self, who: &Account, space: Option<SpaceId>) -> reqwest::Response {
        let mut body = json!({ "page_id": PageId::generate(), "title": "T", "body": "" });
        if let Some(space) = space {
            body["space_id"] = json!(space);
        }
        self.call(
            reqwest::Method::POST,
            &paths::pages(self.workspace_id),
            who,
            Some(body),
        )
        .await
    }

    async fn audit(&self, who: &Account) -> Vec<lazy_protocol::PageAuditEntry> {
        let response = self
            .call(
                reqwest::Method::GET,
                &paths::workspace_page_audit(self.workspace_id),
                who,
                None,
            )
            .await;
        assert!(response.status().is_success(), "{}", response.status());
        response
            .json::<PageAuditList>()
            .await
            .expect("json")
            .entries
    }
}

#[sqlx::test]
async fn everyone_has_one_personal_space_that_only_they_see(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let boss = app.register("boss").await;
    app.set_role(&boss, "admin").await;

    let first = app.spaces(&alice).await;
    assert_eq!(first.len(), 1);
    let mine = &first[0];
    assert_eq!(mine.name, "My space");
    assert_eq!(mine.owner_id, Some(alice.user.id));
    assert_eq!(mine.visibility, SpaceVisibility::Private);
    assert!(mine.can_edit && mine.can_manage);
    // Asking again does not make another; a page without a space goes there.
    assert_eq!(app.spaces(&alice).await.len(), 1);
    let page = app.page_in(&alice, None).await;
    let page = page.json::<PageResponse>().await.unwrap().page;
    assert_eq!(page.space_id, mine.id);

    // Nobody else sees it, an admin included, in the list or by id.
    assert!(app.spaces(&boss).await.iter().all(|s| s.id != mine.id));
    denied(app.get_space_raw(&boss, mine.id).await, ErrorCode::NotFound).await;
    denied(
        app.patch_space(&boss, mine.id, json!({ "name": "Mine now" }))
            .await,
        ErrorCode::NotFound,
    )
    .await;

    // Its owner renames it, but it stays private and has no members to set; it cannot be deleted.
    let renamed = space_of(
        app.patch_space(
            &alice,
            mine.id,
            json!({ "name": "Drafts", "visibility": "open" }),
        )
        .await,
    )
    .await
    .space;
    assert_eq!(renamed.name, "Drafts");
    assert_eq!(renamed.visibility, SpaceVisibility::Private);
    denied(
        app.set_member(&alice, mine.id, &boss, Some("viewer")).await,
        ErrorCode::Forbidden,
    )
    .await;
    denied(
        app.delete_space_raw(&alice, mine.id).await,
        ErrorCode::Forbidden,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_shared_space_is_made_with_its_maker_as_manager_and_retried_safely(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;
    let id = SpaceId::generate();

    let made = space_of(
        app.create_space_raw(&alice, id, "  Design  ", "visible")
            .await,
    )
    .await;
    assert_eq!(made.space.name, "Design");
    assert_eq!(made.space.role, Some(SpaceRole::Manager));
    assert_eq!(made.members.len(), 1);
    assert_eq!(made.members[0].user_id, alice.user.id);

    let again = space_of(app.create_space_raw(&alice, id, "Design", "visible").await).await;
    assert_eq!(again.space.id, id);
    denied(
        app.create_space_raw(&alice, id, "Design", "open").await,
        ErrorCode::Conflict,
    )
    .await;
    denied(
        app.create_space_raw(&bob, id, "Design", "visible").await,
        ErrorCode::Conflict,
    )
    .await;
    denied(
        app.create_space_raw(&alice, SpaceId::generate(), "   ", "open")
            .await,
        ErrorCode::InvalidRequest,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn visibility_and_role_decide_who_reads_and_writes(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let viewer = app.register("viewer").await;
    let editor = app.register("editor").await;
    let outsider = app.register("outsider").await;

    for (visibility, outsider_reads, outsider_writes) in [
        ("open", true, true),
        ("visible", true, false),
        ("private", false, false),
    ] {
        let space = app.new_space(&owner, visibility, visibility).await;
        app.set_member(&owner, space.id, &viewer, Some("viewer"))
            .await;
        app.set_member(&owner, space.id, &editor, Some("editor"))
            .await;

        // Members always read; viewers write only where everyone does.
        let as_viewer = space_of(app.get_space_raw(&viewer, space.id).await)
            .await
            .space;
        assert_eq!(as_viewer.role, Some(SpaceRole::Viewer));
        assert_eq!(as_viewer.can_edit, visibility == "open", "{visibility}");
        assert!(!as_viewer.can_manage);
        let as_editor = space_of(app.get_space_raw(&editor, space.id).await)
            .await
            .space;
        assert!(as_editor.can_edit && !as_editor.can_manage);
        assert!(
            app.page_in(&editor, Some(space.id))
                .await
                .status()
                .is_success()
        );
        let viewer_writes = app.page_in(&viewer, Some(space.id)).await.status();
        assert_eq!(
            viewer_writes.is_success(),
            visibility == "open",
            "{visibility}"
        );

        // Someone who is not a member.
        let seen = app.get_space_raw(&outsider, space.id).await;
        assert_eq!(seen.status().is_success(), outsider_reads, "{visibility}");
        assert_eq!(
            app.spaces(&outsider).await.iter().any(|s| s.id == space.id),
            outsider_reads
        );
        let writes = app.page_in(&outsider, Some(space.id)).await.status();
        assert_eq!(writes.is_success(), outsider_writes, "{visibility}");
        if !outsider_reads {
            assert_eq!(
                writes, 404,
                "a private space does not exist for an outsider"
            );
        }

        // Only managers change the space.
        denied(
            app.patch_space(&editor, space.id, json!({ "name": "x" }))
                .await,
            ErrorCode::Forbidden,
        )
        .await;
    }
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn admins_govern_every_shared_space(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let boss = app.register("boss").await;
    let carol = app.register("carol").await;
    app.set_role(&boss, "admin").await;
    let private = app.new_space(&alice, "Secret", "private").await;

    let seen = app.spaces(&boss).await;
    let governed = seen.iter().find(|s| s.id == private.id).expect("listed");
    assert!(governed.can_manage && governed.role.is_none());
    space_of(
        app.patch_space(&boss, private.id, json!({ "visibility": "visible" }))
            .await,
    )
    .await;
    let with_carol = space_of(
        app.set_member(&boss, private.id, &carol, Some("editor"))
            .await,
    )
    .await;
    assert_eq!(with_carol.members.len(), 2);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_space_keeps_at_least_one_manager(pool: PgPool) {
    let app = App::start(pool).await;
    // The first account owns the workspace, and owners govern every shared space.
    let _owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;
    let space = app.new_space(&alice, "Team", "private").await;

    denied(
        app.set_member(&alice, space.id, &alice, Some("editor"))
            .await,
        ErrorCode::InvalidRequest,
    )
    .await;
    denied(
        app.set_member(&alice, space.id, &alice, None).await,
        ErrorCode::InvalidRequest,
    )
    .await;

    // With a second manager, the first may step down; then they can no longer manage it.
    space_of(
        app.set_member(&alice, space.id, &bob, Some("manager"))
            .await,
    )
    .await;
    let stepped = space_of(
        app.set_member(&alice, space.id, &alice, Some("viewer"))
            .await,
    )
    .await;
    assert_eq!(stepped.space.role, Some(SpaceRole::Viewer));
    assert!(!stepped.space.can_manage);
    // Setting the same role again changes nothing and is fine.
    space_of(app.set_member(&bob, space.id, &alice, Some("viewer")).await).await;
    // Removing yourself from a private space answers that it is gone for you.
    space_of(
        app.set_member(&bob, space.id, &alice, Some("manager"))
            .await,
    )
    .await;
    denied(
        app.set_member(&alice, space.id, &alice, None).await,
        ErrorCode::NotFound,
    )
    .await;
    denied(
        app.get_space_raw(&alice, space.id).await,
        ErrorCode::NotFound,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn members_must_be_in_the_workspace_and_leaving_it_ends_access(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let space = app.new_space(&owner, "Team", "private").await;
    space_of(
        app.set_member(&owner, space.id, &alice, Some("editor"))
            .await,
    )
    .await;
    assert!(
        app.page_in(&alice, Some(space.id))
            .await
            .status()
            .is_success()
    );

    app.deactivate(&owner, &alice, true).await;
    let gone = app.get_space_raw(&alice, space.id).await;
    assert!(!gone.status().is_success(), "{}", gone.status());
    // A deactivated person cannot be made a member.
    let bob = app.register("bob").await;
    app.deactivate(&owner, &bob, true).await;
    denied(
        app.set_member(&owner, space.id, &bob, Some("viewer")).await,
        ErrorCode::InvalidRequest,
    )
    .await;
    // Coming back, the membership is still there.
    app.deactivate(&owner, &alice, false).await;
    space_of(app.get_space_raw(&alice, space.id).await).await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn only_an_empty_space_is_deleted_and_spaces_are_audited(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let space = app.new_space(&owner, "Old", "open").await;
    let page = app.page_in(&alice, Some(space.id)).await;
    let page = page.json::<PageResponse>().await.unwrap().page;

    denied(
        app.delete_space_raw(&alice, space.id).await,
        ErrorCode::Forbidden,
    )
    .await;
    denied(
        app.delete_space_raw(&owner, space.id).await,
        ErrorCode::InvalidRequest,
    )
    .await;
    // A trashed page still counts.
    app.call(reqwest::Method::DELETE, &paths::page(page.id), &alice, None)
        .await;
    let listed = space_of(app.get_space_raw(&owner, space.id).await)
        .await
        .space;
    assert_eq!((listed.page_count, listed.has_trashed_pages), (0, true));
    denied(
        app.delete_space_raw(&owner, space.id).await,
        ErrorCode::InvalidRequest,
    )
    .await;
    assert_eq!(
        app.call(
            reqwest::Method::DELETE,
            &paths::page_purge(page.id),
            &alice,
            None
        )
        .await
        .status(),
        204
    );
    assert_eq!(app.delete_space_raw(&owner, space.id).await.status(), 204);
    denied(
        app.get_space_raw(&owner, space.id).await,
        ErrorCode::NotFound,
    )
    .await;

    // The log has the space's life, and nothing from anyone's personal space but the reader's own.
    app.page_in(&alice, None).await;
    let actions: Vec<_> = app
        .audit(&owner)
        .await
        .into_iter()
        .filter(|entry| entry.page_id.is_none())
        .map(|entry| entry.action)
        .collect();
    assert_eq!(
        actions,
        [PageAuditAction::SpaceDeleted, PageAuditAction::SpaceCreated]
    );
    assert!(
        app.audit(&owner)
            .await
            .iter()
            .all(|entry| entry.space_name != "My space"),
        "alice's personal page is not in the owner's log"
    );
    app.server.shutdown().await.unwrap();
}
