//! Workspace branding (D53): the look an admin sets, the logos, who sees what, and what a stranger
//! at the sign-in screen may learn.

mod common;

use common::*;
use lazy_domain::branding::{LogoKind, PRESETS, Rgb, WorkspaceBranding};
use lazy_protocol::{ErrorCode, ServerInfoResponse, WorkspaceResponse, paths};
use serde_json::json;
use sqlx::PgPool;

async fn denied(response: reqwest::Response, code: ErrorCode) {
    let (status, error) = api_error(response).await;
    assert_error(status, &error, code);
}

fn decode(png: &[u8]) -> image::RgbaImage {
    image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .expect("a png")
        .to_rgba8()
}

async fn put_logo(app: &App, who: &Account, kind: &str, bytes: Vec<u8>) -> reqwest::Response {
    app.http
        .put(app.url(&format!("/v1/workspaces/{}/logo/{kind}", app.workspace_id)))
        .bearer_auth(&who.token)
        .body(bytes)
        .send()
        .await
        .expect("request")
}

async fn get_logo(app: &App, who: &Account, kind: LogoKind, version: u32) -> reqwest::Response {
    app.http
        .get(app.url(&paths::workspace_logo(app.workspace_id, kind, version)))
        .bearer_auth(&who.token)
        .send()
        .await
        .expect("request")
}

async fn set_branding(app: &App, who: &Account, branding: WorkspaceBranding) -> reqwest::Response {
    app.patch_workspace_raw(
        who,
        app.workspace_id,
        json!({ "branding": serde_json::to_value(branding).unwrap() }),
    )
    .await
}

async fn branding_of(app: &App, who: &Account) -> WorkspaceBranding {
    app.bootstrap_ok(who).await.workspaces[0].workspace.branding
}

async fn server_info(app: &App) -> ServerInfoResponse {
    app.http
        .get(app.url(paths::SERVER_INFO))
        .send()
        .await
        .expect("request")
        .json()
        .await
        .expect("server info json")
}

#[sqlx::test]
async fn an_admin_sets_the_look_and_everyone_gets_it(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let bob = app.register("bob").await;
    assert_eq!(branding_of(&app, &bob).await, WorkspaceBranding::default());

    let before = app.head().await;
    let midnight = PRESETS[2].branding;
    let response = set_branding(&app, &owner, midnight).await;
    assert!(response.status().is_success(), "{}", response.status());
    let answered = response
        .json::<WorkspaceResponse>()
        .await
        .unwrap()
        .workspace;
    assert_eq!(answered.branding, midnight);
    assert_eq!(app.head().await.get(), before.get() + 1);
    assert_eq!(branding_of(&app, &bob).await, midnight);

    // The same look again commits and announces nothing.
    assert!(
        set_branding(&app, &owner, midnight)
            .await
            .status()
            .is_success()
    );
    assert_eq!(app.head().await.get(), before.get() + 1);

    // A request that leaves branding out leaves it alone; a request for the default resets it.
    let rename = app
        .patch_workspace_raw(
            &owner,
            app.workspace_id,
            json!({"name": "Mortgage Automator"}),
        )
        .await;
    assert!(rename.status().is_success());
    assert_eq!(branding_of(&app, &bob).await, midnight);
    assert!(
        set_branding(&app, &owner, WorkspaceBranding::default())
            .await
            .status()
            .is_success()
    );
    assert_eq!(branding_of(&app, &bob).await, WorkspaceBranding::default());
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn only_managers_set_the_look_and_unreadable_palettes_are_refused(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let bob = app.register("bob").await;
    let head = app.head().await;

    denied(
        set_branding(&app, &bob, PRESETS[1].branding).await,
        ErrorCode::Forbidden,
    )
    .await;

    // Text nearly the color of the surface.
    let mut faint = WorkspaceBranding::default();
    faint.light.text = Rgb(0xfa, 0xfa, 0xfa);
    denied(
        set_branding(&app, &owner, faint).await,
        ErrorCode::InvalidRequest,
    )
    .await;
    // Not a color at all.
    let bad = app
        .patch_workspace_raw(
            &owner,
            app.workspace_id,
            json!({"branding": {"light": {"accent": "red", "sidebar": "#000000", "surface": "#ffffff", "text": "#000000"}}}),
        )
        .await;
    assert!(bad.status().is_client_error(), "{}", bad.status());
    assert_eq!(app.head().await, head);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_logo_is_cut_to_size_versioned_served_to_members_and_removed(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let bob = app.register("bob").await;

    // A mark is a 256 px square; a wordmark fits 512 x 64 and keeps its shape.
    let mark = put_logo(&app, &owner, "mark", png_bytes(600, 400, 255)).await;
    assert!(mark.status().is_success(), "{}", mark.status());
    let wordmark = put_logo(&app, &owner, "wordmark", png_bytes(2000, 200, 255)).await;
    assert!(wordmark.status().is_success(), "{}", wordmark.status());
    let branding = branding_of(&app, &bob).await;
    assert_eq!((branding.mark_version, branding.wordmark_version), (1, 1));

    let served = get_logo(&app, &bob, LogoKind::Mark, 1).await;
    assert_eq!(served.status(), 200);
    assert!(
        served.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let image = decode(&served.bytes().await.unwrap());
    assert_eq!(image.dimensions(), (256, 256));
    let image = decode(
        &get_logo(&app, &bob, LogoKind::Wordmark, 1)
            .await
            .bytes()
            .await
            .unwrap(),
    );
    assert_eq!(image.dimensions(), (512, 51));

    // A stale version revalidates instead of being cached for good.
    let stale = get_logo(&app, &bob, LogoKind::Mark, 0).await;
    assert!(
        stale.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("no-cache")
    );

    // Another image bumps the version; the same one again does not.
    let head = app.head().await;
    assert!(
        put_logo(&app, &owner, "mark", png_bytes(64, 64, 200))
            .await
            .status()
            .is_success()
    );
    assert_eq!(branding_of(&app, &bob).await.mark_version, 2);
    assert_eq!(app.head().await.get(), head.get() + 1);

    // Setting a logo leaves the look alone, and setting the look leaves the logo alone.
    assert!(
        set_branding(&app, &owner, PRESETS[1].branding)
            .await
            .status()
            .is_success()
    );
    let now = branding_of(&app, &bob).await;
    assert_eq!(
        (now.mark_version, now.light),
        (2, PRESETS[1].branding.light)
    );

    // Removing is idempotent and the old address stops working.
    let delete = |kind: &str| {
        app.http
            .delete(app.url(&format!("/v1/workspaces/{}/logo/{kind}", app.workspace_id)))
            .bearer_auth(&owner.token)
            .send()
    };
    assert!(delete("mark").await.unwrap().status().is_success());
    let head = app.head().await;
    assert!(delete("mark").await.unwrap().status().is_success());
    assert_eq!(app.head().await, head);
    assert_eq!(branding_of(&app, &bob).await.mark_version, 0);
    assert_eq!(get_logo(&app, &bob, LogoKind::Mark, 2).await.status(), 404);
    // The next one never reuses a number.
    assert!(
        put_logo(&app, &owner, "mark", png_bytes(64, 64, 100))
            .await
            .status()
            .is_success()
    );
    assert_eq!(branding_of(&app, &bob).await.mark_version, 3);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn logo_uploads_are_checked(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let bob = app.register("bob").await;
    let stranger = app.register("stranger").await;
    sqlx::query("DELETE FROM workspace_members WHERE user_id = $1")
        .bind(stranger.user.id.as_uuid())
        .execute(&app.pool)
        .await
        .unwrap();

    denied(
        put_logo(&app, &bob, "mark", png_bytes(64, 64, 255)).await,
        ErrorCode::Forbidden,
    )
    .await;
    denied(
        put_logo(&app, &owner, "mark", b"not an image at all".to_vec()).await,
        ErrorCode::UnsupportedMedia,
    )
    .await;
    denied(
        put_logo(&app, &owner, "mark", vec![0u8; 3 * 1024 * 1024]).await,
        ErrorCode::PayloadTooLarge,
    )
    .await;
    denied(
        put_logo(&app, &owner, "banner", png_bytes(64, 64, 255)).await,
        ErrorCode::NotFound,
    )
    .await;
    assert!(
        put_logo(&app, &owner, "mark", png_bytes(64, 64, 255))
            .await
            .status()
            .is_success()
    );
    // Someone outside the workspace learns nothing, not even that there is a logo.
    assert_eq!(
        get_logo(&app, &stranger, LogoKind::Mark, 1).await.status(),
        404
    );
    assert_eq!(
        app.http
            .get(app.url(&paths::workspace_logo(app.workspace_id, LogoKind::Mark, 1)))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_stranger_sees_branding_only_when_the_owners_show_it(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let mut branding = PRESETS[2].branding;
    assert!(
        set_branding(&app, &owner, branding)
            .await
            .status()
            .is_success()
    );
    assert!(
        put_logo(&app, &owner, "mark", png_bytes(64, 64, 255))
            .await
            .status()
            .is_success()
    );

    // Off by default: nothing, and the logo is as absent as one that was never set.
    assert_eq!(server_info(&app).await.branding, None);
    let anonymous = |kind: &str| {
        app.http
            .get(app.url(&format!("/v1/server/logo/{kind}?v=1")))
            .send()
    };
    assert_eq!(anonymous("mark").await.unwrap().status(), 404);

    branding.show_on_sign_in = true;
    assert!(
        set_branding(&app, &owner, branding)
            .await
            .status()
            .is_success()
    );
    let shown = server_info(&app).await.branding.expect("branding shown");
    assert_eq!(shown.light, branding.light);
    assert_eq!(shown.mark_version, 1);
    let logo = anonymous("mark").await.unwrap();
    assert_eq!(logo.status(), 200);
    assert!(
        logo.headers()["cache-control"]
            .to_str()
            .unwrap()
            .starts_with("public")
    );
    assert_eq!(anonymous("wordmark").await.unwrap().status(), 404);

    branding.show_on_sign_in = false;
    assert!(
        set_branding(&app, &owner, branding)
            .await
            .status()
            .is_success()
    );
    assert_eq!(server_info(&app).await.branding, None);
    assert_eq!(anonymous("mark").await.unwrap().status(), 404);
    app.server.shutdown().await.unwrap();
}

// --- D54: the deployment's seed, and what the sign-in screen may keep ----------------------------

fn brand_dir(branding: WorkspaceBranding) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("branding.json"),
        serde_json::to_vec(&branding).unwrap(),
    )
    .unwrap();
    std::fs::write(dir.path().join("mark.png"), png_bytes(64, 64, 255)).unwrap();
    dir
}

#[sqlx::test]
async fn a_brand_directory_brands_the_workspace_once(pool: PgPool) {
    let app = App::start(pool.clone()).await;
    let mut seed = PRESETS[2].branding;
    seed.show_on_sign_in = true;
    // A client-style value in the file is not trusted: versions come from the stored images.
    seed.wordmark_version = 9;
    let dir = brand_dir(seed);

    let before = app.head().await;
    assert!(
        lazy_server::branding::seed_from_dir(&pool, dir.path())
            .await
            .unwrap()
    );
    let owner = app.register("owner").await;
    let shown = branding_of(&app, &owner).await;
    assert_eq!(shown.light, seed.light);
    assert!(shown.show_on_sign_in);
    assert_eq!((shown.mark_version, shown.wordmark_version), (1, 0));
    assert!(app.head().await > before, "the change is an event");
    // The stranger at the sign-in screen sees it, because the file said so.
    assert!(server_info(&app).await.branding.is_some());
    assert_eq!(
        app.http
            .get(app.url("/v1/server/logo/mark?v=1"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );

    // Again: nothing changes. After an owner's edit: still nothing, and the edit stays.
    assert!(
        !lazy_server::branding::seed_from_dir(&pool, dir.path())
            .await
            .unwrap()
    );
    let mut edited = PRESETS[1].branding;
    edited.mark_version = shown.mark_version;
    assert!(
        set_branding(&app, &owner, edited)
            .await
            .status()
            .is_success()
    );
    assert!(
        !lazy_server::branding::seed_from_dir(&pool, dir.path())
            .await
            .unwrap()
    );
    assert_eq!(branding_of(&app, &owner).await.light, edited.light);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_bad_brand_directory_stops_the_server_and_changes_nothing(pool: PgPool) {
    let app = App::start(pool.clone()).await;
    let owner = app.register("owner").await;

    // Unreadable text on its page.
    let mut unreadable = WorkspaceBranding::default();
    unreadable.light.text = unreadable.light.surface;
    let dir = brand_dir(unreadable);
    let error = lazy_server::branding::seed_from_dir(&pool, dir.path())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("LAZY_BRAND_DIR"), "{error}");

    // An image that is not one.
    let dir = brand_dir(PRESETS[2].branding);
    std::fs::write(dir.path().join("mark.png"), b"not an image").unwrap();
    assert!(
        lazy_server::branding::seed_from_dir(&pool, dir.path())
            .await
            .is_err()
    );
    // Not a branding file.
    std::fs::write(dir.path().join("branding.json"), b"{\"scheme\": 7}").unwrap();
    assert!(
        lazy_server::branding::seed_from_dir(&pool, dir.path())
            .await
            .is_err()
    );
    assert_eq!(
        branding_of(&app, &owner).await,
        WorkspaceBranding::default()
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn what_the_sign_in_screen_gets_is_never_kept_and_never_indexed(pool: PgPool) {
    let app = App::start(pool).await;
    let owner = app.register("owner").await;
    let mut branding = PRESETS[2].branding;
    branding.show_on_sign_in = true;
    assert!(
        set_branding(&app, &owner, branding)
            .await
            .status()
            .is_success()
    );
    assert!(
        put_logo(&app, &owner, "mark", png_bytes(64, 64, 255))
            .await
            .status()
            .is_success()
    );

    let info = app
        .http
        .get(app.url(paths::SERVER_INFO))
        .send()
        .await
        .unwrap();
    assert_eq!(info.headers()["x-robots-tag"], "noindex, nofollow");
    assert_eq!(info.headers()["cache-control"], "no-store");

    // Even for the current version the answer is revalidated, so turning the box off is felt at
    // once; a member's copy of the same image is still kept for good.
    let public = app
        .http
        .get(app.url("/v1/server/logo/mark?v=1"))
        .send()
        .await
        .unwrap();
    assert_eq!(public.headers()["cache-control"], "public, no-cache");
    assert_eq!(public.headers()["x-robots-tag"], "noindex, nofollow");
    let member = get_logo(&app, &owner, LogoKind::Mark, 1).await;
    assert!(
        member.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    app.server.shutdown().await.unwrap();
}
