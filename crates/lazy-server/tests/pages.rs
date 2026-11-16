//! Pages (D55) in spaces (D56): creating, listing and reading, saving with revisions, the trash,
//! who may do what, and the races between savers.

mod common;

use common::*;
use futures_util::future::join_all;
use lazy_domain::{
    AttachmentId, OperationId, PageId, PageNoteId, PageNoteReplyId, PageVersionId, SpaceId, UserId,
};
use lazy_protocol::api::paths;
use lazy_protocol::{
    ErrorCode, Page, PageFileList, PageList, PageNote, PageNoteInbox, PageNoteList,
    PageNoteResponse, PageResponse, PageSearchResponse, PageVersion, PageVersionList,
    PageVersionReason, PageVersionResponse, Space, SpaceResponse,
};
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
    /// A shared space made by `who` (its manager), with `visibility` "open", "visible", or
    /// "private".
    async fn space(&self, who: &Account, name: &str, visibility: &str) -> Space {
        let response = self
            .call(
                reqwest::Method::POST,
                &paths::spaces(self.workspace_id),
                who,
                Some(json!({ "space_id": SpaceId::generate(), "name": name, "visibility": visibility })),
            )
            .await;
        assert!(
            response.status().is_success(),
            "space: {}",
            response.status()
        );
        response.json::<SpaceResponse>().await.expect("json").space
    }

    /// Makes `who` an editor of `space` (straight in the database, as a manager would).
    async fn add_to_space(&self, space: SpaceId, who: &Account) {
        sqlx::query(
            "INSERT INTO space_members (space_id, user_id, role, created_at) \
             VALUES ($1, $2, 'editor', now()) ON CONFLICT (space_id, user_id) DO NOTHING",
        )
        .bind(space.as_uuid())
        .bind(who.user.id.as_uuid())
        .execute(&self.pool)
        .await
        .expect("add to space");
    }

    async fn remove_from_space(&self, space: SpaceId, who: &Account) {
        sqlx::query("DELETE FROM space_members WHERE space_id = $1 AND user_id = $2")
            .bind(space.as_uuid())
            .bind(who.user.id.as_uuid())
            .execute(&self.pool)
            .await
            .expect("remove from space");
    }

    async fn create_page_raw(
        &self,
        who: &Account,
        space: SpaceId,
        id: PageId,
        title: &str,
        body: &str,
    ) -> reqwest::Response {
        self.call(
            reqwest::Method::POST,
            &paths::pages(self.workspace_id),
            who,
            Some(json!({ "page_id": id, "space_id": space, "title": title, "body": body })),
        )
        .await
    }

    async fn create_page(&self, who: &Account, space: SpaceId, title: &str, body: &str) -> Page {
        page_of(
            self.create_page_raw(who, space, PageId::generate(), title, body)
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

    async fn list_pages(&self, who: &Account, space: SpaceId, trashed: bool) -> PageList {
        let response = self
            .call(
                reqwest::Method::GET,
                &format!(
                    "{}?space={space}&trashed={trashed}",
                    paths::pages(self.workspace_id)
                ),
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
    let general = app.space(&alice, "General", "open").await.id;

    let page = app
        .create_page(&alice, general, "  Plan  ", "# Plan\n\nShip it.")
        .await;
    assert_eq!(page.title, "Plan");
    assert_eq!(page.revision, 1);
    assert_eq!(page.creator_id, alice.user.id);
    assert_eq!(page.trashed_at, None);

    let blank = app.create_page(&alice, general, "   ", "").await;
    assert_eq!(blank.title, "Untitled");
    assert_eq!(blank.body, "");

    let fetched = page_of(app.get_page_raw(&alice, page.id).await).await;
    assert_eq!(fetched, page);

    let list = app.list_pages(&alice, general, false).await;
    let ids: Vec<_> = list.pages.iter().map(|p| p.id).collect();
    assert_eq!(ids, vec![blank.id, page.id], "newest change first");
    assert_eq!(
        list.pages[1].excerpt, "Ship it.",
        "plain text, without the heading that repeats the title"
    );
    assert!(app.list_pages(&alice, general, true).await.pages.is_empty());
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_retried_create_is_the_same_create(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let bob = app.register("bob").await;

    let id = PageId::generate();
    let first = page_of(app.create_page_raw(&alice, general, id, "A", "body").await).await;
    let again = page_of(app.create_page_raw(&alice, general, id, "A", "body").await).await;
    assert_eq!(first, again);
    assert_eq!(app.list_pages(&alice, general, false).await.pages.len(), 1);

    // Later edits do not make the retry a conflict; it returns the page as it stands.
    let edited = app.save(&alice, &first, json!({ "body": "changed" })).await;
    let retried = page_of(app.create_page_raw(&alice, general, id, "A", "body").await).await;
    assert_eq!(retried, edited);

    denied(
        app.create_page_raw(&alice, general, id, "A", "different")
            .await,
        ErrorCode::Conflict,
    )
    .await;
    denied(
        app.create_page_raw(&bob, general, id, "A", "body").await,
        ErrorCode::Conflict,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn saves_carry_revisions_and_repeat_safely(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "T", "one").await;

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
    let general = app.space(&alice, "General", "open").await.id;

    denied(
        app.create_page_raw(&alice, general, PageId::generate(), &"t".repeat(256), "")
            .await,
        ErrorCode::InvalidRequest,
    )
    .await;
    // The largest body fits through the request limit; one more character does not.
    let big = "é".repeat(lazy_domain::page::BODY_MAX);
    let page = app.create_page(&alice, general, "Big", &big).await;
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
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "Gone", "text").await;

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
        app.list_pages(&alice, general, false)
            .await
            .pages
            .is_empty()
    );
    assert_eq!(app.list_pages(&alice, general, true).await.pages.len(), 1);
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
    assert_eq!(app.list_pages(&alice, general, false).await.pages.len(), 1);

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
    let general = app.space(&alice, "General", "open").await.id;
    let old = app.create_page(&alice, general, "Old", "").await;
    let recent = app.create_page(&alice, general, "Recent", "").await;
    let live = app.create_page(&alice, general, "Live", "").await;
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
async fn pages_follow_the_space(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;
    let boss = app.register("boss").await;
    app.set_role(&boss, "admin").await;

    // A visible space alice is not a member of: she reads, but cannot write.
    let visible = app.space(&owner, "notes", "visible").await;
    let page = app.create_page(&owner, visible.id, "Notes", "text").await;
    assert!(page.can_edit);
    let seen = page_of(app.get_page_raw(&alice, page.id).await).await;
    assert_eq!((seen.id, seen.revision), (page.id, page.revision));
    assert!(!seen.can_edit, "the answer says what she may do");
    assert_eq!(
        app.list_pages(&alice, visible.id, false).await.pages.len(),
        1
    );
    denied(
        app.create_page_raw(&alice, visible.id, PageId::generate(), "x", "")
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

    // Made an editor, she writes; any editor may edit anyone's page.
    app.add_to_space(visible.id, &alice).await;
    let edited = app
        .save(&alice, &page, json!({ "body": "alice was here" }))
        .await;
    assert_eq!(edited.creator_id, owner.user.id);

    // A private space is invisible to someone outside it.
    let private = app.space(&owner, "secret", "private").await;
    let secret = app.create_page(&owner, private.id, "Secret", "shh").await;
    denied(app.get_page_raw(&bob, secret.id).await, ErrorCode::NotFound).await;
    denied(
        app.call(
            reqwest::Method::GET,
            &format!("{}?space={}", paths::pages(app.workspace_id), private.id),
            &bob,
            None,
        )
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
    assert!(
        app.list_pages(&bob, visible.id, false)
            .await
            .pages
            .iter()
            .all(|listed| listed.id != secret.id)
    );

    // An admin governs every shared space, private ones included: reads, writes, removes.
    let governed = app.save(&boss, &secret, json!({ "body": "seen" })).await;
    assert_eq!(governed.body, "seen");
    let spam = app.create_page(&owner, visible.id, "Spam", "").await;
    assert!(
        page_of(app.trash_raw(&boss, spam.id).await)
            .await
            .trashed_at
            .is_some()
    );
    assert_eq!(app.purge_raw(&boss, spam.id).await.status(), 204);

    // A personal space is its owner's alone: not even an admin can open it.
    let mine = page_of(
        app.call(
            reqwest::Method::POST,
            &paths::pages(app.workspace_id),
            &owner,
            Some(json!({ "page_id": PageId::generate(), "title": "Diary", "body": "" })),
        )
        .await,
    )
    .await;
    assert_eq!(mine.space_name, "My space");
    denied(app.get_page_raw(&boss, mine.id).await, ErrorCode::NotFound).await;
    denied(app.get_page_raw(&alice, mine.id).await, ErrorCode::NotFound).await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_page_follows_a_member_who_leaves(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let private = app.space(&owner, "team", "private").await;
    app.add_to_space(private.id, &alice).await;
    let page = app.create_page(&alice, private.id, "Mine", "text").await;

    app.remove_from_space(private.id, &alice).await;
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
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "Race", "start").await;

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

// --- Versions ----------------------------------------------------------------------------------

impl App {
    async fn versions(&self, who: &Account, page: &Page) -> Vec<lazy_protocol::PageVersionSummary> {
        let response = self
            .call(
                reqwest::Method::GET,
                &paths::page_versions(page.id),
                who,
                None,
            )
            .await;
        assert!(
            response.status().is_success(),
            "versions: {}",
            response.status()
        );
        response
            .json::<PageVersionList>()
            .await
            .expect("json")
            .versions
    }

    async fn version_raw(
        &self,
        who: &Account,
        page: PageId,
        version: PageVersionId,
    ) -> reqwest::Response {
        self.call(
            reqwest::Method::GET,
            &paths::page_version(page, version),
            who,
            None,
        )
        .await
    }

    async fn restore_version_raw(
        &self,
        who: &Account,
        page: PageId,
        version: PageVersionId,
        operation: OperationId,
        base_revision: u32,
    ) -> reqwest::Response {
        self.call(
            reqwest::Method::POST,
            &paths::page_version_restore(page, version),
            who,
            Some(json!({ "operation_id": operation, "base_revision": base_revision })),
        )
        .await
    }

    /// Makes every kept version of the page older than the automatic interval.
    async fn age_versions(&self, page: PageId) {
        sqlx::query(
            "UPDATE page_versions SET created_at = created_at - interval '10 minutes' WHERE page_id = $1",
        )
        .bind(page.as_uuid())
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn version_rows(&self, page: PageId) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM page_versions WHERE page_id = $1")
            .bind(page.as_uuid())
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

#[sqlx::test]
async fn an_edit_keeps_the_page_as_it_was_at_most_once_in_five_minutes(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "Plan", "one").await;
    assert!(
        app.versions(&alice, &page).await.is_empty(),
        "a new page has no history"
    );

    let two = app.save(&alice, &page, json!({ "body": "two" })).await;
    let versions = app.versions(&alice, &page).await;
    assert_eq!(versions.len(), 1, "the first edit keeps what it replaced");
    assert_eq!(versions[0].reason, PageVersionReason::Autosave);
    assert_eq!(
        (versions[0].revision, versions[0].user_id),
        (1, alice.user.id)
    );
    let kept = page_version(&app, &alice, page.id, versions[0].id).await;
    assert_eq!(
        (kept.summary.title.as_str(), kept.body.as_str()),
        ("Plan", "one")
    );

    // Edits soon after keep nothing more.
    let three = app.save(&alice, &two, json!({ "body": "three" })).await;
    assert_eq!(app.versions(&alice, &page).await.len(), 1);

    // After the interval the next edit keeps the page as it then was.
    app.age_versions(page.id).await;
    let four = app
        .save(&alice, &three, json!({ "title": "Renamed" }))
        .await;
    let versions = app.versions(&alice, &page).await;
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].revision, 3, "newest first");
    let newest = page_version(&app, &alice, page.id, versions[0].id).await;
    assert_eq!(
        (newest.summary.title.as_str(), newest.body.as_str()),
        ("Plan", "three")
    );

    // An edit that changes nothing keeps nothing.
    app.age_versions(page.id).await;
    app.save(
        &alice,
        &four,
        json!({ "title": "Renamed", "body": "three" }),
    )
    .await;
    assert_eq!(app.versions(&alice, &page).await.len(), 2);
    app.server.shutdown().await.unwrap();
}

async fn page_version(app: &App, who: &Account, page: PageId, id: PageVersionId) -> PageVersion {
    let response = app.version_raw(who, page, id).await;
    assert!(
        response.status().is_success(),
        "version: {}",
        response.status()
    );
    response
        .json::<PageVersionResponse>()
        .await
        .expect("json")
        .version
}

#[sqlx::test]
async fn a_page_equal_to_its_latest_version_is_not_kept_again(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let one = app.create_page(&alice, general, "T", "one").await;
    let two = app.save(&alice, &one, json!({ "body": "two" })).await; // keeps "one"
    let back = app.save(&alice, &two, json!({ "body": "one" })).await; // too soon to keep
    app.age_versions(one.id).await;
    app.save(&alice, &back, json!({ "body": "three" })).await;
    assert_eq!(
        app.versions(&alice, &one).await.len(),
        1,
        "the page was \"one\", which the latest version already holds"
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_version_says_who_wrote_what_it_holds(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let bob = app.register("bob").await;
    let page = app.create_page(&alice, general, "T", "alice's").await;
    let by_bob = app.save(&bob, &page, json!({ "body": "bob's" })).await;
    app.age_versions(page.id).await;
    app.save(&alice, &by_bob, json!({ "body": "alice again" }))
        .await;

    let versions = app.versions(&alice, &page).await;
    assert_eq!(versions.len(), 2);
    // Newest first: bob's words, which alice replaced, then alice's, which bob replaced.
    assert_eq!(versions[0].user_id, bob.user.id);
    assert_eq!(versions[1].user_id, alice.user.id);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn only_the_newest_hundred_versions_are_kept(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "T", "start").await;
    // A hundred old versions, one a minute apart, the oldest first.
    sqlx::query(
        "INSERT INTO page_versions (id, page_id, user_id, title, body, revision, reason, created_at) \
         SELECT gen_random_uuid(), $1, $2, 'T', 'old ' || n, 1, 'autosave', \
                clock_timestamp() - make_interval(mins => 1000 - n) \
         FROM generate_series(1, 100) n",
    )
    .bind(page.id.as_uuid())
    .bind(alice.user.id.as_uuid())
    .execute(&app.pool)
    .await
    .unwrap();
    let oldest: PageVersionId = sqlx::query_scalar::<_, uuid::Uuid>(
        "SELECT id FROM page_versions WHERE page_id = $1 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(page.id.as_uuid())
    .fetch_one(&app.pool)
    .await
    .map(PageVersionId::from_uuid)
    .unwrap();

    // Those are all older than five minutes, so this edit keeps one more: 101, then the oldest goes.
    app.save(&alice, &page, json!({ "body": "next" })).await;
    assert_eq!(app.version_rows(page.id).await, 100);
    denied(
        app.version_raw(&alice, page.id, oldest).await,
        ErrorCode::NotFound,
    )
    .await;
    assert_eq!(app.versions(&alice, &page).await[0].revision, 1);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn restoring_makes_a_version_current_and_keeps_what_it_replaced(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let one = app.create_page(&alice, general, "First title", "one").await;
    let two = app
        .save(&alice, &one, json!({ "title": "Second", "body": "two" }))
        .await;
    let first = app.versions(&alice, &one).await[0].id;

    let operation = OperationId::generate();
    let restored = page_of(
        app.restore_version_raw(&alice, one.id, first, operation, two.revision)
            .await,
    )
    .await;
    assert_eq!(
        (
            restored.title.as_str(),
            restored.body.as_str(),
            restored.revision
        ),
        ("First title", "one", 3)
    );

    // The answer was lost; the same restore sent again changes nothing.
    let again = page_of(
        app.restore_version_raw(&alice, one.id, first, operation, two.revision)
            .await,
    )
    .await;
    assert_eq!(again, restored);
    assert_eq!(app.version_rows(one.id).await, 2, "and keeps nothing more");

    // What the restore replaced was kept first, so it can itself be undone.
    let versions = app.versions(&alice, &one).await;
    assert_eq!(versions[0].reason, PageVersionReason::PreRestore);
    let undo = page_version(&app, &alice, one.id, versions[0].id).await;
    assert_eq!(
        (undo.summary.title.as_str(), undo.body.as_str()),
        ("Second", "two")
    );
    let back = page_of(
        app.restore_version_raw(
            &alice,
            one.id,
            undo.summary.id,
            OperationId::generate(),
            restored.revision,
        )
        .await,
    )
    .await;
    assert_eq!((back.title.as_str(), back.body.as_str()), ("Second", "two"));

    // Only the latest operation repeats safely: the first restore, sent again now, is stale.
    denied(
        app.restore_version_raw(&alice, one.id, first, operation, two.revision)
            .await,
        ErrorCode::StaleRevision,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_restore_is_checked_like_a_save(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "T", "one").await;
    let two = app.save(&alice, &page, json!({ "body": "two" })).await;
    let version = app.versions(&alice, &page).await[0].id;

    denied(
        app.restore_version_raw(&alice, page.id, version, OperationId::generate(), 1)
            .await,
        ErrorCode::StaleRevision,
    )
    .await;
    assert_eq!(
        page_of(app.get_page_raw(&alice, page.id).await).await,
        two,
        "nothing changed"
    );
    assert_eq!(app.version_rows(page.id).await, 1, "and nothing was kept");

    // A version of another page is not found.
    let other = app.create_page(&alice, general, "Other", "x").await;
    app.save(&alice, &other, json!({ "body": "y" })).await;
    let theirs = app.versions(&alice, &other).await[0].id;
    denied(
        app.restore_version_raw(
            &alice,
            page.id,
            theirs,
            OperationId::generate(),
            two.revision,
        )
        .await,
        ErrorCode::NotFound,
    )
    .await;
    denied(
        app.version_raw(&alice, page.id, theirs).await,
        ErrorCode::NotFound,
    )
    .await;

    // Restoring what the page already says makes no revision.
    app.save(&alice, &two, json!({ "body": "one" })).await;
    let current = page_of(app.get_page_raw(&alice, page.id).await).await;
    let same = page_of(
        app.restore_version_raw(
            &alice,
            page.id,
            version,
            OperationId::generate(),
            current.revision,
        )
        .await,
    )
    .await;
    assert_eq!(same.revision, current.revision);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn versions_follow_the_space(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let public = app.space(&owner, "notes", "visible").await;
    let page = app.create_page(&owner, public.id, "Notes", "one").await;
    let two = app.save(&owner, &page, json!({ "body": "two" })).await;
    let version = app.versions(&owner, &page).await[0].id;

    // Alice reads a visible space without being a member: she sees the history, but cannot restore.
    assert_eq!(app.versions(&alice, &page).await.len(), 1);
    page_version(&app, &alice, page.id, version).await;
    denied(
        app.restore_version_raw(
            &alice,
            page.id,
            version,
            OperationId::generate(),
            two.revision,
        )
        .await,
        ErrorCode::Forbidden,
    )
    .await;

    // A private space's history is hidden from outsiders.
    let private = app.space(&owner, "secret", "private").await;
    let secret = app.create_page(&owner, private.id, "S", "a").await;
    app.save(&owner, &secret, json!({ "body": "b" })).await;
    denied(
        app.call(
            reqwest::Method::GET,
            &paths::page_versions(secret.id),
            &alice,
            None,
        )
        .await,
        ErrorCode::NotFound,
    )
    .await;

    // A trashed page cannot be restored into.
    app.trash_raw(&owner, page.id).await;
    denied(
        app.restore_version_raw(
            &owner,
            page.id,
            version,
            OperationId::generate(),
            two.revision,
        )
        .await,
        ErrorCode::Forbidden,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn purging_a_page_removes_its_history(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "T", "one").await;
    app.save(&alice, &page, json!({ "body": "two" })).await;
    assert_eq!(app.version_rows(page.id).await, 1);
    app.trash_raw(&alice, page.id).await;
    assert_eq!(app.purge_raw(&alice, page.id).await.status(), 204);
    assert_eq!(app.version_rows(page.id).await, 0);
    app.server.shutdown().await.unwrap();
}

// --- Notes -------------------------------------------------------------------------------------

async fn note_of(response: reqwest::Response) -> PageNote {
    let status = response.status();
    assert!(status.is_success(), "expected success, got {status}");
    response
        .json::<PageNoteResponse>()
        .await
        .expect("json")
        .note
}

impl App {
    async fn pn_raw(
        &self,
        who: &Account,
        page: PageId,
        id: PageNoteId,
        body: &str,
        assignee: Option<UserId>,
    ) -> reqwest::Response {
        let mut request = json!({
            "note_id": id, "quote": "Ship it", "from": 9, "to": 16, "body": body,
        });
        if let Some(assignee) = assignee {
            request["assignee"] = json!(assignee);
        }
        self.call(
            reqwest::Method::POST,
            &paths::page_notes(page),
            who,
            Some(request),
        )
        .await
    }

    async fn pn(
        &self,
        who: &Account,
        page: PageId,
        body: &str,
        assignee: Option<UserId>,
    ) -> PageNote {
        note_of(
            self.pn_raw(who, page, PageNoteId::generate(), body, assignee)
                .await,
        )
        .await
    }

    async fn pns(&self, who: &Account, page: PageId) -> Vec<PageNote> {
        let response = self
            .call(reqwest::Method::GET, &paths::page_notes(page), who, None)
            .await;
        assert!(
            response.status().is_success(),
            "notes: {}",
            response.status()
        );
        response.json::<PageNoteList>().await.expect("json").notes
    }

    async fn pn_patch(
        &self,
        who: &Account,
        id: PageNoteId,
        body: serde_json::Value,
    ) -> reqwest::Response {
        self.call(reqwest::Method::PATCH, &paths::note(id), who, Some(body))
            .await
    }

    async fn delete_pn_raw(&self, who: &Account, id: PageNoteId) -> reqwest::Response {
        self.call(reqwest::Method::DELETE, &paths::note(id), who, None)
            .await
    }

    async fn pn_reply(
        &self,
        who: &Account,
        note: PageNoteId,
        id: PageNoteReplyId,
        body: &str,
    ) -> reqwest::Response {
        self.call(
            reqwest::Method::POST,
            &paths::note_replies(note),
            who,
            Some(json!({ "reply_id": id, "body": body })),
        )
        .await
    }

    async fn pn_complete(&self, who: &Account, id: PageNoteId, done: bool) -> reqwest::Response {
        self.call(
            if done {
                reqwest::Method::PUT
            } else {
                reqwest::Method::DELETE
            },
            &paths::note_completion(id),
            who,
            None,
        )
        .await
    }

    async fn pn_inbox(&self, who: &Account, done: bool) -> PageNoteInbox {
        let response = self
            .call(
                reqwest::Method::GET,
                &format!("{}?done={done}", paths::workspace_notes(self.workspace_id)),
                who,
                None,
            )
            .await;
        assert!(
            response.status().is_success(),
            "inbox: {}",
            response.status()
        );
        response.json().await.expect("json")
    }
}

#[sqlx::test]
async fn a_note_is_made_on_a_quote_and_listed_with_its_replies(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let bob = app.register("bob").await;
    let page = app
        .create_page(&alice, general, "Plan", "# Plan\n\nShip it.")
        .await;

    let note = app
        .pn(&alice, page.id, "  Is this the right date?  ", None)
        .await;
    assert_eq!(note.body, "Is this the right date?");
    assert_eq!(
        (note.quote.as_str(), note.from, note.to),
        ("Ship it", 9, 16)
    );
    assert_eq!(
        (note.author_id, note.assignee_id),
        (alice.user.id, alice.user.id)
    );
    assert!(note.completed_at.is_none() && note.replies.is_empty());

    let for_bob = app
        .pn(&alice, page.id, "Bob, please check", Some(bob.user.id))
        .await;
    assert_eq!(for_bob.assignee_id, bob.user.id);
    let answered = note_of(
        app.pn_reply(&bob, note.id, PageNoteReplyId::generate(), "Yes")
            .await,
    )
    .await;
    assert_eq!(answered.replies.len(), 1);

    // Oldest first, replies inside.
    let listed = app.pns(&bob, page.id).await;
    assert_eq!(
        listed.iter().map(|n| n.id).collect::<Vec<_>>(),
        [note.id, for_bob.id]
    );
    assert_eq!(listed[0].replies[0].body, "Yes");
    assert_eq!(listed[0].replies[0].author_id, bob.user.id);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_retried_note_is_the_same_note_and_a_reused_id_is_a_conflict(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let bob = app.register("bob").await;
    let page = app.create_page(&alice, general, "T", "Ship it").await;

    let id = PageNoteId::generate();
    let first = note_of(app.pn_raw(&alice, page.id, id, "words", None).await).await;
    let again = note_of(app.pn_raw(&alice, page.id, id, "words", None).await).await;
    assert_eq!(first, again);
    assert_eq!(app.pns(&alice, page.id).await.len(), 1);
    denied(
        app.pn_raw(&alice, page.id, id, "other words", None).await,
        ErrorCode::Conflict,
    )
    .await;
    denied(
        app.pn_raw(&bob, page.id, id, "words", None).await,
        ErrorCode::Conflict,
    )
    .await;
    // The same id on another page is not the same note either.
    let other = app.create_page(&alice, general, "O", "x").await;
    denied(
        app.pn_raw(&alice, other.id, id, "words", None).await,
        ErrorCode::Conflict,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn notes_are_checked_for_words_quote_and_range(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "T", "Ship it").await;
    let bad = |body: serde_json::Value| {
        let app = &app;
        let alice = &alice;
        let page = page.id;
        async move {
            denied(
                app.call(
                    reqwest::Method::POST,
                    &paths::page_notes(page),
                    alice,
                    Some(body),
                )
                .await,
                ErrorCode::InvalidRequest,
            )
            .await
        }
    };
    let id = || PageNoteId::generate();
    bad(json!({ "note_id": id(), "quote": "q", "from": 0, "to": 1, "body": "   " })).await;
    bad(json!({ "note_id": id(), "quote": " ", "from": 0, "to": 1, "body": "b" })).await;
    bad(json!({ "note_id": id(), "quote": "q", "from": 5, "to": 1, "body": "b" })).await;
    bad(json!({ "note_id": id(), "quote": "q".repeat(2001), "from": 0, "to": 1, "body": "b" }))
        .await;
    bad(json!({ "note_id": id(), "quote": "q", "from": 0, "to": 1, "body": "b".repeat(5001) }))
        .await;
    assert!(app.pns(&alice, page.id).await.is_empty());
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn notes_follow_the_space_and_assignees_must_be_able_to_read_it(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;

    // A visible space alice is not a member of: she reads notes but cannot add one.
    let public = app.space(&owner, "notes", "visible").await;
    let page = app.create_page(&owner, public.id, "N", "Ship it").await;
    let note = app.pn(&owner, page.id, "hello", None).await;
    assert_eq!(app.pns(&alice, page.id).await.len(), 1);
    denied(
        app.pn_raw(&alice, page.id, PageNoteId::generate(), "x", None)
            .await,
        ErrorCode::Forbidden,
    )
    .await;
    denied(
        app.pn_reply(&alice, note.id, PageNoteReplyId::generate(), "x")
            .await,
        ErrorCode::Forbidden,
    )
    .await;

    // A private space: outsiders cannot see the page's notes at all, and a note cannot be for them.
    let private = app.space(&owner, "secret", "private").await;
    app.add_to_space(private.id, &alice).await;
    let secret = app.create_page(&owner, private.id, "S", "Ship it").await;
    let hidden = app.pn(&owner, secret.id, "shh", None).await;
    denied(
        app.call(
            reqwest::Method::GET,
            &paths::page_notes(secret.id),
            &bob,
            None,
        )
        .await,
        ErrorCode::NotFound,
    )
    .await;
    denied(
        app.pn_patch(&bob, hidden.id, json!({ "body": "x" })).await,
        ErrorCode::NotFound,
    )
    .await;
    denied(
        app.pn_raw(
            &owner,
            secret.id,
            PageNoteId::generate(),
            "for bob",
            Some(bob.user.id),
        )
        .await,
        ErrorCode::InvalidRequest,
    )
    .await;
    // ...but it can be for a member.
    let for_alice = app
        .pn(&owner, secret.id, "for alice", Some(alice.user.id))
        .await;
    assert_eq!(for_alice.assignee_id, alice.user.id);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn the_author_and_the_assignee_change_a_note_and_nobody_else_does(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let bob = app.register("bob").await;
    let carol = app.register("carol").await;
    let page = app.create_page(&alice, general, "T", "Ship it").await;
    let note = app.pn(&alice, page.id, "first", Some(bob.user.id)).await;

    let edited = note_of(
        app.pn_patch(&alice, note.id, json!({ "body": " second " }))
            .await,
    )
    .await;
    assert_eq!(edited.body, "second");
    // The assignee may hand it on.
    let moved = note_of(
        app.pn_patch(&bob, note.id, json!({ "assignee": carol.user.id }))
            .await,
    )
    .await;
    assert_eq!(
        (moved.assignee_id, moved.body.as_str()),
        (carol.user.id, "second")
    );
    // Someone it was never for may not (bob no longer holds it).
    denied(
        app.pn_patch(&bob, note.id, json!({ "body": "x" })).await,
        ErrorCode::Forbidden,
    )
    .await;
    denied(
        app.pn_patch(&alice, note.id, json!({ "body": "  " })).await,
        ErrorCode::InvalidRequest,
    )
    .await;
    // An empty change is allowed and changes nothing.
    let same = note_of(app.pn_patch(&carol, note.id, json!({})).await).await;
    assert_eq!(same.updated_at, moved.updated_at);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn completing_a_note_records_who_and_is_idempotent(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let bob = app.register("bob").await;
    let carol = app.register("carol").await;
    let page = app.create_page(&alice, general, "T", "Ship it").await;
    let note = app.pn(&alice, page.id, "do it", Some(bob.user.id)).await;

    denied(
        app.pn_complete(&carol, note.id, true).await,
        ErrorCode::Forbidden,
    )
    .await;
    let done = note_of(app.pn_complete(&bob, note.id, true).await).await;
    assert!(done.completed_at.is_some());
    assert_eq!(done.resolved_by, Some(bob.user.id));
    // The author finishing it again changes nothing: it keeps who finished it first.
    let again = note_of(app.pn_complete(&alice, note.id, true).await).await;
    assert_eq!(
        (again.completed_at, again.resolved_by),
        (done.completed_at, Some(bob.user.id))
    );

    let open = note_of(app.pn_complete(&alice, note.id, false).await).await;
    assert!(open.completed_at.is_none() && open.resolved_by.is_none());
    assert!(
        note_of(app.pn_complete(&alice, note.id, false).await)
            .await
            .completed_at
            .is_none()
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn replies_are_retried_safely_and_stop_when_the_note_is_done(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let bob = app.register("bob").await;
    let page = app.create_page(&alice, general, "T", "Ship it").await;
    let note = app.pn(&alice, page.id, "q", None).await;

    let id = PageNoteReplyId::generate();
    let first = note_of(app.pn_reply(&bob, note.id, id, "answer").await).await;
    let again = note_of(app.pn_reply(&bob, note.id, id, "answer").await).await;
    assert_eq!(first.replies, again.replies);
    assert_eq!(again.replies.len(), 1);
    denied(
        app.pn_reply(&bob, note.id, id, "different").await,
        ErrorCode::Conflict,
    )
    .await;
    denied(
        app.pn_reply(&alice, note.id, id, "answer").await,
        ErrorCode::Conflict,
    )
    .await;
    denied(
        app.pn_reply(&bob, note.id, PageNoteReplyId::generate(), "  ")
            .await,
        ErrorCode::InvalidRequest,
    )
    .await;

    app.pn_complete(&alice, note.id, true).await;
    denied(
        app.pn_reply(&bob, note.id, PageNoteReplyId::generate(), "too late")
            .await,
        ErrorCode::Conflict,
    )
    .await;
    // A retry of a reply that was already made still answers once the note is done.
    assert_eq!(
        note_of(app.pn_reply(&bob, note.id, id, "answer").await)
            .await
            .replies
            .len(),
        1
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn removing_notes_and_replies_follows_who_wrote_them(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let general = app.space(&owner, "General", "open").await.id;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;
    let boss = app.register("boss").await;
    app.set_role(&boss, "admin").await;
    let page = app.create_page(&alice, general, "T", "Ship it").await;
    let note = app.pn(&alice, page.id, "q", Some(bob.user.id)).await;
    let reply_id = PageNoteReplyId::generate();
    app.pn_reply(&bob, note.id, reply_id, "a").await;

    // A reply: its author or an admin, not the note's author.
    denied(
        app.call(
            reqwest::Method::DELETE,
            &paths::note_reply(reply_id),
            &alice,
            None,
        )
        .await,
        ErrorCode::Forbidden,
    )
    .await;
    assert_eq!(
        app.call(
            reqwest::Method::DELETE,
            &paths::note_reply(reply_id),
            &bob,
            None
        )
        .await
        .status(),
        204
    );
    denied(
        app.call(
            reqwest::Method::DELETE,
            &paths::note_reply(reply_id),
            &bob,
            None,
        )
        .await,
        ErrorCode::NotFound,
    )
    .await;

    // A note: its author or an admin, not its assignee.
    denied(app.delete_pn_raw(&bob, note.id).await, ErrorCode::Forbidden).await;
    app.pn_reply(&bob, note.id, PageNoteReplyId::generate(), "again")
        .await;
    assert_eq!(app.delete_pn_raw(&boss, note.id).await.status(), 204);
    assert!(app.pns(&alice, page.id).await.is_empty());
    let replies: i64 = sqlx::query_scalar("SELECT count(*) FROM page_note_replies")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(replies, 0, "the replies went with it");
    denied(
        app.delete_pn_raw(&alice, note.id).await,
        ErrorCode::NotFound,
    )
    .await;

    let mine = app.pn(&alice, page.id, "mine", None).await;
    assert_eq!(app.delete_pn_raw(&alice, mine.id).await.status(), 204);
    let _ = owner;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn the_inbox_lists_what_is_assigned_to_me_and_counts_the_open_ones(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let bob = app.register("bob").await;
    let page = app.create_page(&alice, general, "Launch", "Ship it").await;
    let first = app.pn(&alice, page.id, "first", Some(bob.user.id)).await;
    let second = app.pn(&alice, page.id, "second", Some(bob.user.id)).await;
    app.pn(&alice, page.id, "for alice", None).await;

    let open = app.pn_inbox(&bob, false).await;
    assert_eq!(open.open_count, 2);
    assert_eq!(
        open.notes.iter().map(|n| n.note.id).collect::<Vec<_>>(),
        [second.id, first.id],
        "newest first"
    );
    assert_eq!(open.notes[0].page_title, "Launch");
    assert_eq!(open.notes[0].space_id, general);
    assert!(app.pn_inbox(&bob, true).await.notes.is_empty());

    app.pn_complete(&bob, first.id, true).await;
    let done = app.pn_inbox(&bob, true).await;
    assert_eq!(
        done.notes.iter().map(|n| n.note.id).collect::<Vec<_>>(),
        [first.id]
    );
    assert_eq!(
        done.open_count, 1,
        "the count is of open notes whatever was asked for"
    );
    assert_eq!(app.pn_inbox(&alice, false).await.open_count, 1);

    // A page in the trash leaves the inbox, and a workspace the person is not in is not found.
    app.trash_raw(&alice, page.id).await;
    assert_eq!(app.pn_inbox(&bob, false).await.open_count, 0);
    denied(
        app.call(
            reqwest::Method::GET,
            &paths::workspace_notes(lazy_domain::WorkspaceId::generate()),
            &bob,
            None,
        )
        .await,
        ErrorCode::NotFound,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn the_inbox_skips_spaces_the_person_can_no_longer_read(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let private = app.space(&owner, "team", "private").await;
    app.add_to_space(private.id, &alice).await;
    let page = app.create_page(&owner, private.id, "P", "Ship it").await;
    app.pn(&owner, page.id, "for alice", Some(alice.user.id))
        .await;
    assert_eq!(app.pn_inbox(&alice, false).await.notes.len(), 1);

    app.remove_from_space(private.id, &alice).await;
    let after = app.pn_inbox(&alice, false).await;
    assert!(after.notes.is_empty());
    assert_eq!(after.open_count, 0);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn removing_a_page_for_good_removes_its_notes(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "T", "Ship it").await;
    let note = app.pn(&alice, page.id, "q", None).await;
    app.pn_reply(&alice, note.id, PageNoteReplyId::generate(), "a")
        .await;
    app.trash_raw(&alice, page.id).await;
    assert_eq!(app.purge_raw(&alice, page.id).await.status(), 204);
    let rows: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM page_notes) + (SELECT count(*) FROM page_note_replies)",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(rows, 0);
    app.server.shutdown().await.unwrap();
}

// --- Moving and searching ----------------------------------------------------------------------

impl App {
    async fn pg_move_raw(
        &self,
        who: &Account,
        page: PageId,
        to: SpaceId,
        operation: OperationId,
        base_revision: u32,
    ) -> reqwest::Response {
        self.call(
            reqwest::Method::POST,
            &paths::page_move(page),
            who,
            Some(json!({
                "operation_id": operation, "base_revision": base_revision, "space_id": to,
            })),
        )
        .await
    }

    async fn pg_search(&self, who: &Account, q: &str) -> Vec<lazy_protocol::PageSummary> {
        let response = self
            .call(
                reqwest::Method::GET,
                &format!(
                    "{}?q={}",
                    paths::workspace_page_search(self.workspace_id),
                    q.replace('%', "%25")
                        .replace(' ', "%20")
                        .replace('_', "%5F")
                ),
                who,
                None,
            )
            .await;
        assert!(
            response.status().is_success(),
            "search: {}",
            response.status()
        );
        response
            .json::<PageSearchResponse>()
            .await
            .expect("json")
            .pages
    }
}

#[sqlx::test]
async fn a_page_moves_to_another_space_with_its_notes_and_history(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let general = app.space(&owner, "General", "open").await.id;
    let alice = app.register("alice").await;
    let design = app.space(&owner, "design", "visible").await;
    app.add_to_space(design.id, &alice).await;
    let page = app.create_page(&alice, general, "Plan", "Ship it").await;
    let edited = app
        .save(&alice, &page, json!({ "body": "Ship it soon" }))
        .await;
    let note = app.pn(&alice, page.id, "q", None).await;

    let operation = OperationId::generate();
    let moved = page_of(
        app.pg_move_raw(&alice, page.id, design.id, operation, edited.revision)
            .await,
    )
    .await;
    assert_eq!(moved.space_id, design.id);
    assert_eq!(moved.revision, edited.revision + 1);
    assert_eq!(
        (moved.title.as_str(), moved.body.as_str()),
        ("Plan", "Ship it soon")
    );
    assert!(
        app.list_pages(&alice, general, false)
            .await
            .pages
            .is_empty()
    );
    assert_eq!(
        app.list_pages(&alice, design.id, false).await.pages.len(),
        1
    );
    // The notes and history came along.
    assert_eq!(app.pns(&alice, page.id).await[0].id, note.id);
    assert_eq!(app.versions(&alice, &page).await.len(), 1);

    // The answer was lost; the same move sent again changes nothing.
    let again = page_of(
        app.pg_move_raw(&alice, page.id, design.id, operation, edited.revision)
            .await,
    )
    .await;
    assert_eq!(again, moved);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_move_is_checked_like_a_save_and_needs_both_spaces(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let general = app.space(&owner, "General", "open").await.id;
    let alice = app.register("alice").await;
    let public = app.space(&owner, "open", "visible").await; // alice has not joined
    let private = app.space(&owner, "secret", "private").await;
    let page = app.create_page(&alice, general, "T", "x").await;
    let op = OperationId::generate;

    denied(
        app.pg_move_raw(&alice, page.id, general, op(), 7).await,
        ErrorCode::StaleRevision,
    )
    .await;
    // To the space it is in: no revision.
    let same = page_of(app.pg_move_raw(&alice, page.id, general, op(), 1).await).await;
    assert_eq!(same.revision, 1);
    // Reading a space without editing in it is not enough to move a page there.
    denied(
        app.pg_move_raw(&alice, page.id, public.id, op(), 1).await,
        ErrorCode::Forbidden,
    )
    .await;
    // A private space alice cannot see does not exist for her, nor does one that is not there.
    denied(
        app.pg_move_raw(&alice, page.id, private.id, op(), 1).await,
        ErrorCode::NotFound,
    )
    .await;
    denied(
        app.pg_move_raw(&alice, page.id, SpaceId::generate(), op(), 1)
            .await,
        ErrorCode::NotFound,
    )
    .await;
    // Someone who cannot write the page cannot move it.
    let in_open = app.create_page(&owner, public.id, "Notes", "x").await;
    denied(
        app.pg_move_raw(&alice, in_open.id, general, op(), 1).await,
        ErrorCode::Forbidden,
    )
    .await;
    // A trashed page stays where it is.
    app.trash_raw(&alice, page.id).await;
    denied(
        app.pg_move_raw(&alice, page.id, general, op(), 1).await,
        ErrorCode::Forbidden,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn pages_are_found_by_their_words_and_by_part_of_a_title(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let launch = app
        .create_page(&alice, general, "Launch plan", "Steps for the rollout")
        .await;
    let notes = app
        .create_page(&alice, general, "Meeting notes", "We discussed the launch")
        .await;
    app.create_page(&alice, general, "Unrelated", "nothing to see")
        .await;

    // A title match comes before a body match.
    let found = app.pg_search(&alice, "launch").await;
    assert_eq!(
        found.iter().map(|p| p.id).collect::<Vec<_>>(),
        [launch.id, notes.id]
    );
    // Part of a title.
    let partial = app.pg_search(&alice, "lau").await;
    assert_eq!(
        partial.iter().map(|p| p.id).collect::<Vec<_>>(),
        [launch.id]
    );
    // Words from the body, more than one.
    let body = app.pg_search(&alice, "rollout steps").await;
    assert_eq!(body.iter().map(|p| p.id).collect::<Vec<_>>(), [launch.id]);
    assert!(app.pg_search(&alice, "zebra").await.is_empty());
    assert!(app.pg_search(&alice, "   ").await.is_empty());
    // A hit has what a list row has.
    assert_eq!(found[0].title, "Launch plan");
    assert!(found[0].excerpt.starts_with("Steps"));
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn search_leaves_out_trash_unreadable_spaces_and_wildcards(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let general = app.space(&owner, "General", "open").await.id;
    let alice = app.register("alice").await;
    let private = app.space(&owner, "secret", "private").await;
    let hidden = app
        .create_page(&owner, private.id, "Secret launch", "x")
        .await;
    let shown = app.create_page(&owner, general, "Launch", "x").await;
    let gone = app.create_page(&owner, general, "Launch retro", "x").await;
    app.trash_raw(&owner, gone.id).await;

    let for_alice = app.pg_search(&alice, "launch").await;
    assert_eq!(
        for_alice.iter().map(|p| p.id).collect::<Vec<_>>(),
        [shown.id]
    );
    let for_owner = app.pg_search(&owner, "launch").await;
    assert!(
        for_owner.iter().any(|p| p.id == hidden.id),
        "the owner manages the space"
    );
    assert!(
        for_owner.iter().all(|p| p.id != gone.id),
        "the trash is not searched"
    );

    // Characters LIKE reads as its own are only characters.
    app.create_page(&owner, general, "100% done", "x").await;
    app.create_page(&owner, general, "plain", "x").await;
    assert_eq!(app.pg_search(&owner, "100%").await.len(), 1);
    assert!(
        app.pg_search(&owner, "%").await.len() <= 1,
        "a lone % is not a wildcard"
    );
    assert!(app.pg_search(&owner, "pl_in").await.is_empty(), "nor is _");

    // Not a member of the workspace: not found.
    let response = app
        .call(
            reqwest::Method::GET,
            &format!(
                "{}?q=x",
                paths::workspace_page_search(lazy_domain::WorkspaceId::generate())
            ),
            &alice,
            None,
        )
        .await;
    denied(response, ErrorCode::NotFound).await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn the_search_returns_at_most_the_limit(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    for n in 0..30 {
        app.create_page(&alice, general, &format!("Plan {n}"), "x")
            .await;
    }
    assert_eq!(app.pg_search(&alice, "plan").await.len(), 25, "the default");
    let response = app
        .call(
            reqwest::Method::GET,
            &format!(
                "{}?q=plan&limit=3",
                paths::workspace_page_search(app.workspace_id)
            ),
            &alice,
            None,
        )
        .await;
    assert_eq!(
        response
            .json::<PageSearchResponse>()
            .await
            .unwrap()
            .pages
            .len(),
        3
    );
    app.server.shutdown().await.unwrap();
}

// --- Files on pages ----------------------------------------------------------------------------

impl App {
    async fn pf_upload_raw(
        &self,
        who: &Account,
        page: PageId,
        id: AttachmentId,
        bytes: Vec<u8>,
        name: &str,
    ) -> reqwest::Response {
        self.http
            .put(self.url(&paths::page_file_upload(page, id)))
            .bearer_auth(&who.token)
            .header("content-type", "application/octet-stream")
            .header(paths::ATTACHMENT_NAME_HEADER, name)
            .body(bytes)
            .send()
            .await
            .expect("request")
    }

    async fn pf_upload(
        &self,
        who: &Account,
        page: PageId,
        bytes: Vec<u8>,
        name: &str,
    ) -> lazy_protocol::Attachment {
        let response = self
            .pf_upload_raw(who, page, AttachmentId::generate(), bytes, name)
            .await;
        let status = response.status();
        assert!(status.is_success(), "upload: {status}");
        response
            .json::<lazy_protocol::AttachmentResponse>()
            .await
            .expect("json")
            .attachment
    }

    async fn pf_download(&self, who: &Account, id: AttachmentId) -> reqwest::Response {
        self.download_raw(who, id, false, false, &[]).await
    }

    async fn pf_list(&self, who: &Account, query: &str) -> Vec<lazy_protocol::PageFile> {
        let response = self
            .call(
                reqwest::Method::GET,
                &format!("{}?{query}", paths::workspace_page_files(self.workspace_id)),
                who,
                None,
            )
            .await;
        assert!(
            response.status().is_success(),
            "files: {}",
            response.status()
        );
        response.json::<PageFileList>().await.expect("json").files
    }

    async fn pf_delete_raw(&self, who: &Account, id: AttachmentId) -> reqwest::Response {
        self.call(reqwest::Method::DELETE, &paths::page_file(id), who, None)
            .await
    }
}

#[sqlx::test]
async fn a_file_on_a_page_is_stored_and_read_by_anyone_who_can_read_the_space(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;
    let private = app.space(&owner, "team", "private").await;
    app.add_to_space(private.id, &alice).await;
    let page = app.create_page(&owner, private.id, "Docs", "x").await;

    let attachment = app
        .pf_upload(&alice, page.id, b"the plan, in words".to_vec(), "plan.txt")
        .await;
    assert_eq!(
        (attachment.name.as_str(), attachment.size),
        ("plan.txt", 18)
    );
    let got = app.pf_download(&owner, attachment.id).await;
    assert_eq!(got.status(), 200);
    assert_eq!(got.bytes().await.unwrap().as_ref(), b"the plan, in words");
    // Someone outside the private space cannot read it, or tell it exists.
    denied(
        app.pf_download(&bob, attachment.id).await,
        ErrorCode::NotFound,
    )
    .await;
    // A picture gets its size and a thumbnail like any other upload.
    let picture = app
        .pf_upload(&owner, page.id, png_bytes(40, 30, 255), "chart.png")
        .await;
    assert_eq!(
        (picture.width, picture.height, picture.has_thumbnail),
        (Some(40), Some(30), true)
    );
    assert_eq!(
        app.download_raw(&alice, picture.id, true, false, &[])
            .await
            .status(),
        200
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn page_files_are_not_waiting_to_be_sent(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "Docs", "x").await;

    // Far more than a person may have waiting to be sent: none of them is waiting.
    let mut first = None;
    for n in 0..60 {
        let a = app
            .pf_upload(
                &alice,
                page.id,
                format!("file {n}").into_bytes(),
                &format!("f{n}.txt"),
            )
            .await;
        first.get_or_insert(a.id);
    }
    // A message cannot take one for its own.
    let first = first.unwrap();
    let response = app
        .send_with_files_raw(
            &alice,
            app.general,
            OperationId::generate(),
            "with a stranger",
            &[first],
            None,
            false,
        )
        .await;
    denied(response, ErrorCode::NotFound).await;
    // And the sweep that removes unsent files leaves them alone.
    sqlx::query("UPDATE attachments SET created_at = created_at - interval '3 days'")
        .execute(&app.pool)
        .await
        .unwrap();
    let store =
        lazy_server::attachments::store::FileStore::open_dir(app.server.attachments_dir()).unwrap();
    lazy_server::attachments::cleanup(&app.pool, &store, std::time::Duration::from_secs(60))
        .await
        .unwrap();
    assert_eq!(app.pf_download(&alice, first).await.status(), 200);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn an_upload_to_a_page_is_checked_like_writing_the_page(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;
    let public = app.space(&owner, "open", "visible").await; // alice has not joined
    let private = app.space(&owner, "secret", "private").await;
    let page = app.create_page(&owner, public.id, "Docs", "x").await;
    let secret = app.create_page(&owner, private.id, "S", "x").await;
    let id = AttachmentId::generate;

    // Reading a visible space is not writing in it.
    denied(
        app.pf_upload_raw(&alice, page.id, id(), b"x".to_vec(), "a")
            .await,
        ErrorCode::Forbidden,
    )
    .await;
    // A private space is not there for an outsider; neither is a page that does not exist.
    denied(
        app.pf_upload_raw(&bob, secret.id, id(), b"x".to_vec(), "a")
            .await,
        ErrorCode::NotFound,
    )
    .await;
    denied(
        app.pf_upload_raw(&owner, PageId::generate(), id(), b"x".to_vec(), "a")
            .await,
        ErrorCode::NotFound,
    )
    .await;
    // A page in the trash takes no more files.
    let trashed = app.create_page(&owner, public.id, "Old", "x").await;
    app.trash_raw(&owner, trashed.id).await;
    denied(
        app.pf_upload_raw(&owner, trashed.id, id(), b"x".to_vec(), "a")
            .await,
        ErrorCode::Forbidden,
    )
    .await;
    // Once an editor, alice can.
    app.add_to_space(public.id, &alice).await;
    assert_eq!(
        app.pf_upload_raw(&alice, page.id, id(), b"x".to_vec(), "a")
            .await
            .status(),
        200
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_retried_page_upload_is_the_same_upload_and_an_id_is_not_shared(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let bob = app.register("bob").await;
    let page = app.create_page(&alice, general, "A", "x").await;
    let other = app.create_page(&alice, general, "B", "x").await;
    let id = AttachmentId::generate();

    let first = app
        .pf_upload_raw(&alice, page.id, id, b"same".to_vec(), "a.txt")
        .await;
    assert_eq!(first.status(), 200);
    assert_eq!(
        app.pf_upload_raw(&alice, page.id, id, b"same".to_vec(), "a.txt")
            .await
            .status(),
        200
    );
    assert_eq!(app.pf_list(&alice, "").await.len(), 1, "one file, not two");
    // The same id with other bytes, from another person, or for another page is something else.
    denied(
        app.pf_upload_raw(&alice, page.id, id, b"other".to_vec(), "a.txt")
            .await,
        ErrorCode::Conflict,
    )
    .await;
    denied(
        app.pf_upload_raw(&bob, page.id, id, b"same".to_vec(), "a.txt")
            .await,
        ErrorCode::Conflict,
    )
    .await;
    denied(
        app.pf_upload_raw(&alice, other.id, id, b"same".to_vec(), "a.txt")
            .await,
        ErrorCode::Conflict,
    )
    .await;
    // A message's upload of that id is something else too.
    let response = app
        .upload_raw(
            &alice,
            app.general,
            id,
            b"same".to_vec(),
            "text/plain",
            "a.txt",
        )
        .await;
    denied(response, ErrorCode::Conflict).await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn the_library_lists_files_by_name_and_kind_newest_first(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let page = app.create_page(&alice, general, "Launch", "x").await;
    let doc = app
        .pf_upload(&alice, page.id, b"report".to_vec(), "Quarterly report.pdf")
        .await;
    let notes = app
        .pf_upload(&alice, page.id, b"notes".to_vec(), "meeting notes.txt")
        .await;
    let picture = app
        .pf_upload(&alice, page.id, png_bytes(8, 8, 255), "logo.png")
        .await;

    let all = app.pf_list(&alice, "").await;
    assert_eq!(
        all.iter().map(|f| f.attachment.id).collect::<Vec<_>>(),
        [picture.id, notes.id, doc.id],
        "newest first"
    );
    assert_eq!(
        (all[0].page_id, all[0].page_title.as_str(), all[0].space_id),
        (page.id, "Launch", general)
    );
    assert_eq!(app.pf_list(&alice, "kind=image").await.len(), 1);
    assert_eq!(app.pf_list(&alice, "kind=document").await.len(), 2);
    assert_eq!(
        app.pf_list(&alice, "q=REPORT")
            .await
            .iter()
            .map(|f| f.attachment.id)
            .collect::<Vec<_>>(),
        [doc.id],
        "by part of the name, in any case"
    );
    assert_eq!(
        app.pf_list(&alice, "q=%25").await.len(),
        0,
        "a percent sign is only a character"
    );
    assert!(app.pf_list(&alice, "q=zebra").await.is_empty());
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn the_library_leaves_out_the_trash_and_what_cannot_be_read(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let general = app.space(&owner, "General", "open").await.id;
    let alice = app.register("alice").await;
    let private = app.space(&owner, "secret", "private").await;
    let hidden = app.create_page(&owner, private.id, "S", "x").await;
    let shown = app.create_page(&owner, general, "G", "x").await;
    let gone = app.create_page(&owner, general, "Old", "x").await;
    app.pf_upload(&owner, hidden.id, b"h".to_vec(), "hidden.txt")
        .await;
    let visible = app
        .pf_upload(&owner, shown.id, b"v".to_vec(), "visible.txt")
        .await;
    app.pf_upload(&owner, gone.id, b"g".to_vec(), "gone.txt")
        .await;
    app.trash_raw(&owner, gone.id).await;

    let for_alice = app.pf_list(&alice, "").await;
    assert_eq!(
        for_alice
            .iter()
            .map(|f| f.attachment.id)
            .collect::<Vec<_>>(),
        [visible.id]
    );
    assert_eq!(
        app.pf_list(&owner, "").await.len(),
        2,
        "the owner manages the private space too"
    );
    // Not a member of the workspace: not found.
    let response = app
        .call(
            reqwest::Method::GET,
            &paths::workspace_page_files(lazy_domain::WorkspaceId::generate()),
            &alice,
            None,
        )
        .await;
    denied(response, ErrorCode::NotFound).await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_file_is_removed_by_whoever_can_edit_the_page(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;
    let public = app.space(&owner, "open", "visible").await;
    app.add_to_space(public.id, &alice).await;
    let page = app.create_page(&owner, public.id, "Docs", "x").await;
    let file = app
        .pf_upload(&owner, page.id, b"data".to_vec(), "a.txt")
        .await;

    // bob reads the space without being a member: he can see the file but not remove it.
    assert_eq!(app.pf_download(&bob, file.id).await.status(), 200);
    denied(app.pf_delete_raw(&bob, file.id).await, ErrorCode::Forbidden).await;
    // alice is an editor, so she may.
    assert_eq!(app.pf_delete_raw(&alice, file.id).await.status(), 204);
    denied(app.pf_download(&owner, file.id).await, ErrorCode::NotFound).await;
    denied(
        app.pf_delete_raw(&alice, file.id).await,
        ErrorCode::NotFound,
    )
    .await;
    assert!(app.pf_list(&owner, "").await.is_empty());
    // Its bytes are removed by the cleanup, not kept.
    let store =
        lazy_server::attachments::store::FileStore::open_dir(app.server.attachments_dir()).unwrap();
    lazy_server::attachments::cleanup(&app.pool, &store, std::time::Duration::from_secs(3600))
        .await
        .unwrap();
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM attachments WHERE id = $1")
        .bind(file.id.as_uuid())
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);

    // A file on a message is not a page file.
    let message_file = app
        .upload(
            &owner,
            app.general,
            b"m".to_vec(),
            "application/octet-stream",
            "m.bin",
        )
        .await;
    denied(
        app.pf_delete_raw(&owner, message_file.id).await,
        ErrorCode::NotFound,
    )
    .await;
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn files_follow_their_page_when_it_moves(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let general = app.space(&owner, "General", "open").await.id;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;
    let team = app.space(&owner, "team", "private").await;
    app.add_to_space(team.id, &alice).await;
    let page = app.create_page(&alice, general, "Docs", "x").await;
    let file = app
        .pf_upload(&alice, page.id, b"data".to_vec(), "a.txt")
        .await;
    assert_eq!(
        app.pf_download(&bob, file.id).await.status(),
        200,
        "#general is open to bob"
    );

    let op = OperationId::generate();
    page_of(app.pg_move_raw(&alice, page.id, team.id, op, 1).await).await;
    denied(app.pf_download(&bob, file.id).await, ErrorCode::NotFound).await;
    assert_eq!(app.pf_download(&owner, file.id).await.status(), 200);
    assert!(app.pf_list(&bob, "").await.is_empty());
    assert_eq!(app.pf_list(&alice, "").await[0].space_id, team.id);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn removing_a_page_for_good_removes_its_files(pool: PgPool) {
    let app = App::start(pool).await;
    let alice = app.register("alice").await;
    let general = app.space(&alice, "General", "open").await.id;
    let a = app.create_page(&alice, general, "A", "x").await;
    let b = app.create_page(&alice, general, "B", "x").await;
    let on_a = app.pf_upload(&alice, a.id, b"a".to_vec(), "a.txt").await;
    let on_b = app.pf_upload(&alice, b.id, b"b".to_vec(), "b.txt").await;
    app.trash_raw(&alice, a.id).await;
    assert_eq!(app.purge_raw(&alice, a.id).await.status(), 204);
    denied(app.pf_download(&alice, on_a.id).await, ErrorCode::NotFound).await;
    assert_eq!(
        app.pf_download(&alice, on_b.id).await.status(),
        200,
        "the other page keeps its file"
    );

    // The same when the trash is emptied by age.
    app.trash_raw(&alice, b.id).await;
    sqlx::query("UPDATE pages SET trashed_at = trashed_at - interval '31 days' WHERE id = $1")
        .bind(b.id.as_uuid())
        .execute(&app.pool)
        .await
        .unwrap();
    assert_eq!(lazy_server::pages::prune_trash(&app.pool).await.unwrap(), 1);
    denied(app.pf_download(&alice, on_b.id).await, ErrorCode::NotFound).await;
    app.server.shutdown().await.unwrap();
}

// --- The audit log -----------------------------------------------------------------------------

impl App {
    async fn pa_list(&self, who: &Account, query: &str) -> reqwest::Response {
        self.call(
            reqwest::Method::GET,
            &format!("{}?{query}", paths::workspace_page_audit(self.workspace_id)),
            who,
            None,
        )
        .await
    }

    /// The entries about pages (not the spaces' own: `tests/spaces.rs` reads those).
    async fn pa_entries(&self, who: &Account, query: &str) -> Vec<lazy_protocol::PageAuditEntry> {
        let response = self.pa_list(who, query).await;
        assert!(response.status().is_success(), "{}", response.status());
        response
            .json::<lazy_protocol::PageAuditList>()
            .await
            .unwrap()
            .entries
            .into_iter()
            .filter(|entry| entry.page_id.is_some())
            .collect()
    }
}

#[sqlx::test]
async fn the_audit_log_records_what_happens_to_a_page_oldest_last(pool: PgPool) {
    use lazy_protocol::PageAuditAction as A;
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let general = app.space(&owner, "General", "open").await.id;
    let alice = app.register("alice").await;
    let other = app.space(&owner, "other", "visible").await;
    app.add_to_space(other.id, &alice).await;

    let page = app.create_page(&alice, general, "Plans", "one").await;
    let page = app.save(&alice, &page, json!({ "body": "two" })).await;
    let page = app.save(&alice, &page, json!({ "title": "Plans 2" })).await;
    let moved = page_of(
        app.call(
            reqwest::Method::POST,
            &paths::page_move(page.id),
            &alice,
            Some(json!({
                "operation_id": OperationId::generate(),
                "base_revision": page.revision,
                "space_id": other.id,
            })),
        )
        .await,
    )
    .await;
    app.pf_upload(&alice, moved.id, b"data".to_vec(), "a.txt")
        .await;
    app.trash_raw(&alice, moved.id).await;
    app.restore_raw(&alice, moved.id).await;
    app.trash_raw(&alice, moved.id).await;
    app.purge_raw(&owner, moved.id).await;

    let entries = app.pa_entries(&owner, "").await;
    let actions: Vec<A> = entries.iter().map(|entry| entry.action).collect();
    assert_eq!(
        actions,
        [
            A::Purged,
            A::Trashed,
            A::Restored,
            A::Trashed,
            A::FileAdded,
            A::Moved,
            A::Updated, // the two saves in a row are one entry
            A::Created,
        ]
    );
    assert_eq!(entries[0].actor_id, owner.user.id);
    assert_eq!(entries[1].actor_id, alice.user.id);
    // The newest title is kept, and a purged page is still named.
    assert!(
        entries
            .iter()
            .all(|entry| entry.page_title.as_deref() == Some("Plans 2")
                || entry.action == A::Created)
    );
    assert!(entries.iter().all(|entry| entry.page_id == Some(page.id)));
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn edits_are_one_entry_only_for_one_person_within_ten_minutes(pool: PgPool) {
    use lazy_protocol::PageAuditAction as A;
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let general = app.space(&owner, "General", "open").await.id;
    let alice = app.register("alice").await;
    let page = app.create_page(&owner, general, "Notes", "0").await;
    let page = app.save(&owner, &page, json!({ "body": "1" })).await;
    let page = app.save(&alice, &page, json!({ "body": "2" })).await;
    let page = app.save(&alice, &page, json!({ "body": "3" })).await;
    let actors: Vec<_> = app
        .pa_entries(&owner, "")
        .await
        .into_iter()
        .filter(|entry| entry.action == A::Updated)
        .map(|entry| entry.actor_id)
        .collect();
    assert_eq!(
        actors,
        [alice.user.id, owner.user.id],
        "another person is another entry"
    );

    sqlx::query("UPDATE page_audit SET created_at = created_at - interval '11 minutes'")
        .execute(&app.pool)
        .await
        .unwrap();
    app.save(&alice, &page, json!({ "body": "4" })).await;
    let updates = app
        .pa_entries(&owner, "")
        .await
        .into_iter()
        .filter(|entry| entry.action == A::Updated)
        .count();
    assert_eq!(updates, 3, "an edit after the pause is a new entry");
    // A save that changes nothing records nothing.
    let latest = app.get_page_raw(&alice, page.id).await;
    let latest = page_of(latest).await;
    app.save(&alice, &latest, json!({ "body": latest.body }))
        .await;
    assert_eq!(app.pa_entries(&owner, "").await.len(), 4);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn only_admins_read_the_log_and_it_pages_and_filters(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let general = app.space(&owner, "General", "open").await.id;
    let alice = app.register("alice").await;
    let boss = app.register("boss").await;
    app.set_role(&boss, "admin").await;
    let one = app.create_page(&alice, general, "One", "").await;
    for n in 0..4 {
        app.create_page(&alice, general, &format!("More {n}"), "")
            .await;
    }
    denied(app.pa_list(&alice, "").await, ErrorCode::Forbidden).await;
    assert_eq!(app.pa_entries(&boss, "").await.len(), 5);

    // Two at a time, newest first, by cursor.
    let first = app
        .pa_list(&owner, "limit=2")
        .await
        .json::<lazy_protocol::PageAuditList>()
        .await
        .unwrap();
    assert_eq!(first.entries.len(), 2);
    let next = first.next.expect("more to read");
    let rest = app
        .pa_entries(&owner, &format!("before={next}&limit=10"))
        .await;
    assert_eq!(rest.len(), 3, "the space's own entry is not a page's");
    assert!(rest.iter().all(|entry| entry.id < next));
    assert_eq!(
        app.pa_entries(&owner, &format!("page={}", one.id))
            .await
            .len(),
        1
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn old_entries_are_pruned_and_a_file_removed_is_recorded(pool: PgPool) {
    use lazy_protocol::PageAuditAction as A;
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let general = app.space(&owner, "General", "open").await.id;
    let page = app.create_page(&owner, general, "Docs", "").await;
    let file = app.pf_upload(&owner, page.id, b"x".to_vec(), "x.txt").await;
    app.pf_delete_raw(&owner, file.id).await;
    let actions: Vec<A> = app
        .pa_entries(&owner, "")
        .await
        .iter()
        .map(|entry| entry.action)
        .collect();
    assert_eq!(actions, [A::FileRemoved, A::FileAdded, A::Created]);

    sqlx::query(
        "UPDATE page_audit SET created_at = created_at - interval '400 days' WHERE action = 'created'",
    )
    .execute(&app.pool)
    .await
    .unwrap();
    assert_eq!(lazy_server::page_audit::prune(&app.pool).await.unwrap(), 1);
    assert_eq!(app.pa_entries(&owner, "").await.len(), 2);
    app.server.shutdown().await.unwrap();
}
