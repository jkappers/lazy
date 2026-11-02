//! Pages (D42): creating, listing and reading, saving with revisions, the trash, who may do
//! what, and the races between savers.

mod common;

use common::*;
use futures_util::future::join_all;
use lazy_domain::{ConversationId, OperationId, PageId};
use lazy_protocol::api::paths;
use lazy_protocol::{ErrorCode, Page, PageList, PageResponse};
use serde_json::json;
use sqlx::PgPool;

async fn denied(response: reqwest::Response, code: ErrorCode) {
    let (status, error) = api_error(response).await;
    assert_error(status, &error, code);
}

async fn page_of(response: reqwest::Response) -> Page {
    let status = response.status();
    assert!(status.is_success(), "expected success, got {status}");
    response.json::<PageResponse>().await.expect("json").page
}

impl App {
    async fn create_page_raw(
        &self,
        who: &Account,
        conversation: ConversationId,
        id: PageId,
        title: &str,
        body: &str,
    ) -> reqwest::Response {
        self.call(
            reqwest::Method::POST,
            &paths::pages(conversation),
            who,
            Some(json!({ "page_id": id, "title": title, "body": body })),
        )
        .await
    }

    async fn create_page(
        &self,
        who: &Account,
        conversation: ConversationId,
        title: &str,
        body: &str,
    ) -> Page {
        page_of(
            self.create_page_raw(who, conversation, PageId::generate(), title, body)
                .await,
        )
        .await
    }

    async fn save_raw(
        &self,
        who: &Account,
        page: &Page,
        operation: OperationId,
        base_revision: u32,
        patch: serde_json::Value,
    ) -> reqwest::Response {
        let mut body = json!({ "operation_id": operation, "base_revision": base_revision });
        body.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        self.call(
            reqwest::Method::PATCH,
            &paths::page(page.id),
            who,
            Some(body),
        )
        .await
    }

    async fn save(&self, who: &Account, page: &Page, patch: serde_json::Value) -> Page {
        page_of(
            self.save_raw(who, page, OperationId::generate(), page.revision, patch)
                .await,
        )
        .await
    }

    async fn get_page_raw(&self, who: &Account, id: PageId) -> reqwest::Response {
        self.call(reqwest::Method::GET, &paths::page(id), who, None)
            .await
    }

    async fn list_pages(
        &self,
        who: &Account,
        conversation: ConversationId,
        trashed: bool,
    ) -> PageList {
        let response = self
            .call(
                reqwest::Method::GET,
                &format!("{}?trashed={trashed}", paths::pages(conversation)),
                who,
                None,
            )
            .await;
        assert!(
            response.status().is_success(),
            "list: {}",
            response.status()
        );
        response.json().await.expect("json")
    }

    async fn trash_raw(&self, who: &Account, id: PageId) -> reqwest::Response {
        self.call(reqwest::Method::DELETE, &paths::page(id), who, None)
            .await
    }

    async fn restore_raw(&self, who: &Account, id: PageId) -> reqwest::Response {
        self.call(reqwest::Method::POST, &paths::page_restore(id), who, None)
            .await
    }

    async fn purge_raw(&self, who: &Account, id: PageId) -> reqwest::Response {
        self.call(reqwest::Method::DELETE, &paths::page_purge(id), who, None)
            .await
    }
}

#[sqlx::test]
async fn a_page_can_be_created_read_and_listed(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;

    let page = app
        .create_page(&alice, app.general, "  Plan  ", "# Plan\n\nShip it.")
        .await;
    assert_eq!(page.title, "Plan");
    assert_eq!(page.revision, 1);
    assert_eq!(page.creator_id, alice.user.id);
    assert_eq!(page.trashed_at, None);

    let blank = app.create_page(&alice, app.general, "   ", "").await;
    assert_eq!(blank.title, "Untitled");
    assert_eq!(blank.body, "");

    let fetched = page_of(app.get_page_raw(&alice, page.id).await).await;
    assert_eq!(fetched, page);

    let list = app.list_pages(&alice, app.general, false).await;
    let ids: Vec<_> = list.pages.iter().map(|p| p.id).collect();
    assert_eq!(ids, vec![blank.id, page.id], "newest change first");
    assert_eq!(list.pages[1].excerpt, "# Plan\n\nShip it.");
    assert!(
        app.list_pages(&alice, app.general, true)
            .await
            .pages
            .is_empty()
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_retried_create_is_the_same_create(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;

    let id = PageId::generate();
    let first = page_of(
        app.create_page_raw(&alice, app.general, id, "A", "body")
            .await,
    )
    .await;
    let again = page_of(
        app.create_page_raw(&alice, app.general, id, "A", "body")
            .await,
    )
    .await;
    assert_eq!(first, again);
    assert_eq!(
        app.list_pages(&alice, app.general, false).await.pages.len(),
        1
    );

    // Later edits do not make the retry a conflict; it returns the page as it stands.
    let edited = app.save(&alice, &first, json!({ "body": "changed" })).await;
    let retried = page_of(
        app.create_page_raw(&alice, app.general, id, "A", "body")
            .await,
    )
    .await;
    assert_eq!(retried, edited);

    denied(
        app.create_page_raw(&alice, app.general, id, "A", "different")
            .await,
        ErrorCode::Conflict,
    )
    .await;
    denied(
        app.create_page_raw(&bob, app.general, id, "A", "body")
            .await,
        ErrorCode::Conflict,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn saves_carry_revisions_and_repeat_safely(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let page = app.create_page(&alice, app.general, "T", "one").await;

    let operation = OperationId::generate();
    let saved = page_of(
        app.save_raw(&alice, &page, operation, 1, json!({ "body": "two" }))
            .await,
    )
    .await;
    assert_eq!((saved.revision, saved.body.as_str()), (2, "two"));
    assert!(saved.updated_at >= page.updated_at);

    // The answer was lost; the same save sent again changes nothing.
    let repeated = page_of(
        app.save_raw(&alice, &page, operation, 1, json!({ "body": "two" }))
            .await,
    )
    .await;
    assert_eq!(repeated, saved);

    // A save from an old revision is refused and leaves the page alone.
    denied(
        app.save_raw(
            &alice,
            &page,
            OperationId::generate(),
            1,
            json!({ "body": "x" }),
        )
        .await,
        ErrorCode::StaleRevision,
    )
    .await;
    assert_eq!(
        page_of(app.get_page_raw(&alice, page.id).await).await,
        saved
    );

    // A save that changes nothing makes no revision.
    let same = app
        .save(&alice, &saved, json!({ "body": "two", "title": "T" }))
        .await;
    assert_eq!(same.revision, 2);

    // Title only, then append.
    let titled = app.save(&alice, &same, json!({ "title": "  New  " })).await;
    assert_eq!(
        (titled.title.as_str(), titled.body.as_str(), titled.revision),
        ("New", "two", 3)
    );
    let appended = app
        .save(
            &alice,
            &titled,
            json!({ "body": "three", "mode": "append" }),
        )
        .await;
    assert_eq!(appended.body, "two\n\nthree");
    let blank = app.save(&alice, &appended, json!({ "title": "" })).await;
    assert_eq!(blank.title, "Untitled");
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn limits_are_enforced(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;

    denied(
        app.create_page_raw(
            &alice,
            app.general,
            PageId::generate(),
            &"t".repeat(256),
            "",
        )
        .await,
        ErrorCode::InvalidRequest,
    )
    .await;
    // The largest body fits through the request limit; one more character does not.
    let big = "é".repeat(lazy_domain::page::BODY_MAX);
    let page = app.create_page(&alice, app.general, "Big", &big).await;
    assert_eq!(page.body.chars().count(), lazy_domain::page::BODY_MAX);
    denied(
        app.save_raw(
            &alice,
            &page,
            OperationId::generate(),
            1,
            json!({ "body": format!("{big}é") }),
        )
        .await,
        ErrorCode::InvalidRequest,
    )
    .await;
    // Appending past the limit is refused too.
    denied(
        app.save_raw(
            &alice,
            &page,
            OperationId::generate(),
            1,
            json!({ "body": "x", "mode": "append" }),
        )
        .await,
        ErrorCode::InvalidRequest,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn the_trash_holds_restores_and_purges(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let page = app.create_page(&alice, app.general, "Gone", "text").await;

    // Only a page in the trash can be purged.
    denied(
        app.purge_raw(&alice, page.id).await,
        ErrorCode::InvalidRequest,
    )
    .await;

    let trashed = page_of(app.trash_raw(&alice, page.id).await).await;
    assert!(trashed.trashed_at.is_some());
    assert_eq!(trashed.revision, page.revision);
    // Trashing again leaves it as it is.
    assert_eq!(page_of(app.trash_raw(&alice, page.id).await).await, trashed);
    assert!(
        app.list_pages(&alice, app.general, false)
            .await
            .pages
            .is_empty()
    );
    assert_eq!(
        app.list_pages(&alice, app.general, true).await.pages.len(),
        1
    );
    // Still readable, no longer writable.
    assert_eq!(
        page_of(app.get_page_raw(&alice, page.id).await).await,
        trashed
    );
    denied(
        app.save_raw(
            &alice,
            &page,
            OperationId::generate(),
            1,
            json!({ "body": "x" }),
        )
        .await,
        ErrorCode::Forbidden,
    )
    .await;

    let restored = page_of(app.restore_raw(&alice, page.id).await).await;
    assert_eq!(restored.trashed_at, None);
    assert_eq!(
        page_of(app.restore_raw(&alice, page.id).await).await,
        restored
    );
    assert_eq!(
        app.list_pages(&alice, app.general, false).await.pages.len(),
        1
    );

    app.trash_raw(&alice, page.id).await;
    assert_eq!(app.purge_raw(&alice, page.id).await.status(), 204);
    denied(app.get_page_raw(&alice, page.id).await, ErrorCode::NotFound).await;
    denied(app.purge_raw(&alice, page.id).await, ErrorCode::NotFound).await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn old_trash_is_pruned(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let old = app.create_page(&alice, app.general, "Old", "").await;
    let recent = app.create_page(&alice, app.general, "Recent", "").await;
    let live = app.create_page(&alice, app.general, "Live", "").await;
    app.trash_raw(&alice, old.id).await;
    app.trash_raw(&alice, recent.id).await;
    sqlx::query("UPDATE pages SET trashed_at = trashed_at - interval '31 days' WHERE id = $1")
        .bind(old.id.as_uuid())
        .execute(&app.pool)
        .await
        .unwrap();

    assert_eq!(lazy_server::pages::prune_trash(&app.pool).await.unwrap(), 1);
    denied(app.get_page_raw(&alice, old.id).await, ErrorCode::NotFound).await;
    page_of(app.get_page_raw(&alice, recent.id).await).await;
    page_of(app.get_page_raw(&alice, live.id).await).await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn pages_follow_the_channel(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;
    let boss = app.register("boss").await;
    app.set_role(&boss, "admin").await;

    // A public channel alice has not joined: she reads, but cannot write.
    let public = app.create_channel(&owner, "notes", "public").await;
    let page = app.create_page(&owner, public.id, "Notes", "text").await;
    assert_eq!(page_of(app.get_page_raw(&alice, page.id).await).await, page);
    assert_eq!(
        app.list_pages(&alice, public.id, false).await.pages.len(),
        1
    );
    denied(
        app.create_page_raw(&alice, public.id, PageId::generate(), "x", "")
            .await,
        ErrorCode::Forbidden,
    )
    .await;
    denied(
        app.save_raw(
            &alice,
            &page,
            OperationId::generate(),
            1,
            json!({ "body": "x" }),
        )
        .await,
        ErrorCode::Forbidden,
    )
    .await;
    denied(app.trash_raw(&alice, page.id).await, ErrorCode::Forbidden).await;

    // Joined, she writes; anyone in the channel may edit anyone's page.
    app.add_to_conversation(public.id, &alice).await;
    let edited = app
        .save(&alice, &page, json!({ "body": "alice was here" }))
        .await;
    assert_eq!(edited.creator_id, owner.user.id);

    // A private channel is invisible to someone outside it.
    let private = app.create_channel(&owner, "secret", "private").await;
    let secret = app.create_page(&owner, private.id, "Secret", "shh").await;
    denied(app.get_page_raw(&bob, secret.id).await, ErrorCode::NotFound).await;
    denied(
        app.call(reqwest::Method::GET, &paths::pages(private.id), &bob, None)
            .await,
        ErrorCode::NotFound,
    )
    .await;
    denied(
        app.create_page_raw(&bob, private.id, PageId::generate(), "x", "")
            .await,
        ErrorCode::NotFound,
    )
    .await;
    denied(app.trash_raw(&bob, secret.id).await, ErrorCode::NotFound).await;

    // An admin who is not in the channel can moderate: trash and purge, but not write.
    let moderated = app.create_page(&owner, public.id, "Spam", "").await;
    denied(
        app.save_raw(
            &boss,
            &moderated,
            OperationId::generate(),
            1,
            json!({ "body": "x" }),
        )
        .await,
        ErrorCode::Forbidden,
    )
    .await;
    assert!(
        page_of(app.trash_raw(&boss, moderated.id).await)
            .await
            .trashed_at
            .is_some()
    );
    assert_eq!(app.purge_raw(&boss, moderated.id).await.status(), 204);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_page_follows_a_member_who_leaves(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let private = app.create_channel(&owner, "team", "private").await;
    app.add_to_conversation(private.id, &alice).await;
    let page = app.create_page(&alice, private.id, "Mine", "text").await;

    app.remove_from_conversation(private.id, &alice).await;
    denied(app.get_page_raw(&alice, page.id).await, ErrorCode::NotFound).await;
    denied(
        app.save_raw(
            &alice,
            &page,
            OperationId::generate(),
            1,
            json!({ "body": "x" }),
        )
        .await,
        ErrorCode::NotFound,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn simultaneous_saves_from_one_revision_let_one_win(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let page = app.create_page(&alice, app.general, "Race", "start").await;

    let saves = (0..8).map(|n| {
        let app = &app;
        let alice = &alice;
        let page = &page;
        async move {
            app.save_raw(
                alice,
                page,
                OperationId::generate(),
                1,
                json!({ "body": format!("writer {n}") }),
            )
            .await
        }
    });
    let results = join_all(saves).await;
    let mut won = 0;
    for response in results {
        if response.status().is_success() {
            won += 1;
        } else {
            denied(response, ErrorCode::StaleRevision).await;
        }
    }
    assert_eq!(won, 1);
    let current = page_of(app.get_page_raw(&alice, page.id).await).await;
    assert_eq!(current.revision, 2);
    assert!(current.body.starts_with("writer "));
    app.server.shutdown().await.unwrap();
}
