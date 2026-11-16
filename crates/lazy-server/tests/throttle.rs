//! The limits on the routes anyone can reach: signing in, registering, and asking what a code is
//! for. A guesser runs out of attempts, is told how long to wait, and a person who gets the
//! password right is not slowed by it.

mod common;

use std::time::Duration;

use common::*;
use lazy_domain::workspace::{RegistrationPolicy, WorkspaceSettings};
use lazy_protocol::ErrorCode;
use lazy_protocol::api::paths;
use lazy_server::db::{self};
use lazy_server::testing;
use lazy_server::{
    AuthLimits, IntegrationOptions, PasswordCost, Rate, RetentionPolicy, ServerOptions,
};
use sqlx::PgPool;

const SLOW: Duration = Duration::from_secs(3600);

fn options() -> ServerOptions {
    ServerOptions {
        open_registration: true,
        open_workspace_creation: true,
        password_cost: PasswordCost::FAST_FOR_TESTS,
        retention: RetentionPolicy::disabled(),
    }
}

async fn start(pool: PgPool, limits: AuthLimits, trusted_proxy: bool) -> App {
    let seeded = db::seed_default_workspace_with(
        &pool,
        WorkspaceSettings {
            registration: RegistrationPolicy::Open,
            ..WorkspaceSettings::default()
        },
    )
    .await
    .unwrap()
    .expect("a fresh database");
    let server = testing::spawn_test_server_configured(
        pool.clone(),
        options(),
        IntegrationOptions {
            auth_limits: limits,
            trusted_proxy,
            ..IntegrationOptions::default()
        },
    )
    .await;
    App {
        server,
        pool,
        http: reqwest::Client::new(),
        workspace_id: seeded.workspace_id,
        general: seeded.general_id,
    }
}

fn rate(burst: u32) -> Option<Rate> {
    Some(Rate {
        burst,
        refill_every: SLOW,
    })
}

async fn login_as(
    app: &App,
    username: &str,
    password: &str,
    from: Option<&str>,
) -> reqwest::Response {
    let mut request = app
        .http
        .post(app.url(paths::LOGIN))
        .json(&serde_json::json!({
            "username": username,
            "password": password,
        }));
    if let Some(from) = from {
        request = request.header("x-forwarded-for", from);
    }
    request.send().await.unwrap()
}

#[sqlx::test]
async fn wrong_passwords_run_out_with_a_wait_and_the_right_one_still_works(pool: PgPool) {
    let app = start(
        pool,
        AuthLimits {
            login_per_address: rate(3),
            ..AuthLimits::OFF
        },
        false,
    )
    .await;
    app.register("ada").await;
    for _ in 0..3 {
        let (status, error) = api_error(login_as(&app, "ada", "wrong password!", None).await).await;
        assert_error(status, &error, ErrorCode::InvalidCredentials);
    }
    let response = login_as(&app, "ada", "wrong password!", None).await;
    assert_eq!(response.status(), 429);
    let wait: u64 = response.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(wait >= 1, "{wait}");
    let (status, error) = api_error(response).await;
    assert_error(status, &error, ErrorCode::RateLimited);
    assert!(
        error.message.contains("Too many tries"),
        "{}",
        error.message
    );
    // The right password is refused too while the address is out: the limit is checked first.
    assert_eq!(login_as(&app, "ada", PASSWORD, None).await.status(), 429);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn good_sign_ins_do_not_use_up_the_allowance(pool: PgPool) {
    let app = start(
        pool,
        AuthLimits {
            login_per_address: rate(2),
            login_per_username: rate(2),
            ..AuthLimits::OFF
        },
        false,
    )
    .await;
    app.register("ada").await;
    for _ in 0..10 {
        assert!(
            login_as(&app, "ada", PASSWORD, None)
                .await
                .status()
                .is_success()
        );
    }
    // And a miss after all those is still an ordinary wrong password, not a refusal.
    let (status, error) = api_error(login_as(&app, "ada", "wrong password!", None).await).await;
    assert_error(status, &error, ErrorCode::InvalidCredentials);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn one_username_is_limited_whatever_address_the_guesses_come_from(pool: PgPool) {
    let app = start(
        pool,
        AuthLimits {
            login_per_username: rate(2),
            ..AuthLimits::OFF
        },
        true,
    )
    .await;
    app.register("ada").await;
    for n in 0..2 {
        let from = format!("198.51.100.{n}");
        let (status, error) =
            api_error(login_as(&app, "ada", "wrong password!", Some(&from)).await).await;
        assert_error(status, &error, ErrorCode::InvalidCredentials);
    }
    // A third address, the right password: refused, because the name is out of attempts.
    assert_eq!(
        login_as(&app, "ada", PASSWORD, Some("198.51.100.9"))
            .await
            .status(),
        429
    );
    // Someone else from that address is not.
    app.register("bob").await;
    assert!(
        login_as(&app, "bob", PASSWORD, Some("198.51.100.9"))
            .await
            .status()
            .is_success()
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_proxy_added_address_separates_people_and_a_claimed_one_does_not(pool: PgPool) {
    let app = start(
        pool,
        AuthLimits {
            login_per_address: rate(1),
            ..AuthLimits::OFF
        },
        true,
    )
    .await;
    app.register("ada").await;
    // The proxy appends the real address last; what comes before it is the client's claim.
    let first = login_as(
        &app,
        "ada",
        "wrong password!",
        Some("6.6.6.6, 198.51.100.1"),
    )
    .await;
    assert_eq!(first.status(), 401);
    // Claiming another first entry changes nothing: still 198.51.100.1, and out of attempts.
    let again = login_as(
        &app,
        "ada",
        "wrong password!",
        Some("7.7.7.7, 198.51.100.1"),
    )
    .await;
    assert_eq!(again.status(), 429);
    // Another real address has its own.
    let other = login_as(
        &app,
        "ada",
        "wrong password!",
        Some("6.6.6.6, 198.51.100.2"),
    )
    .await;
    assert_eq!(other.status(), 401);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn without_a_trusted_proxy_the_header_is_ignored(pool: PgPool) {
    let app = start(
        pool,
        AuthLimits {
            login_per_address: rate(1),
            ..AuthLimits::OFF
        },
        false,
    )
    .await;
    app.register("ada").await;
    assert_eq!(
        login_as(&app, "ada", "wrong password!", Some("198.51.100.1"))
            .await
            .status(),
        401
    );
    // A new made-up address does not get a fresh allowance.
    assert_eq!(
        login_as(&app, "ada", "wrong password!", Some("198.51.100.2"))
            .await
            .status(),
        429
    );
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn registering_and_checking_codes_are_limited_per_address(pool: PgPool) {
    let app = start(
        pool,
        AuthLimits {
            register_per_address: rate(2),
            preview_per_address: rate(3),
            ..AuthLimits::OFF
        },
        false,
    )
    .await;
    app.register("one").await;
    app.register("two").await;
    assert_eq!(app.try_register("three", PASSWORD).await.status(), 429);
    for _ in 0..3 {
        let response = app
            .http
            .post(app.url(paths::PREVIEW_INVITATION))
            .json(&serde_json::json!({ "code": "ABCDEFGHJKMNPQRSTVWX" }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            400,
            "an unknown code is invalid, not limited"
        );
    }
    let response = app
        .http
        .post(app.url(paths::PREVIEW_INVITATION))
        .json(&serde_json::json!({ "code": "ABCDEFGHJKMNPQRSTVWX" }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 429);
    assert!(response.headers().contains_key("retry-after"));
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn the_sign_in_logos_run_out_with_a_wait(pool: PgPool) {
    let app = start(
        pool,
        AuthLimits {
            logo_per_address: rate(2),
            ..AuthLimits::OFF
        },
        false,
    )
    .await;
    let fetch = || app.http.get(app.url("/v1/server/logo/mark")).send();
    // Nothing is shown, so these are the same 404 a missing logo gets; the third is refused first.
    assert_eq!(fetch().await.unwrap().status(), 404);
    assert_eq!(fetch().await.unwrap().status(), 404);
    let response = fetch().await.unwrap();
    assert_eq!(response.status(), 429);
    assert!(response.headers().contains_key("retry-after"));
    app.server.shutdown().await.unwrap();
}
