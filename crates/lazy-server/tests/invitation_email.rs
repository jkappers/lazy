//! Inviting by email (D52): the link goes to the address, the invitation is single-use, a failed
//! send leaves the invitation (and the code to share by hand), and sending is limited.

mod common;

use std::time::Duration;

use common::*;
use lazy_domain::workspace::{RegistrationPolicy, WorkspaceSettings};
use lazy_protocol::ErrorCode;
use lazy_server::db;
use lazy_server::mail::{Mailer, Outbox};
use lazy_server::testing;
use lazy_server::{
    AuthLimits, IntegrationOptions, PasswordCost, Rate, RetentionPolicy, ServerOptions,
};
use serde_json::json;
use sqlx::PgPool;

fn options() -> ServerOptions {
    ServerOptions {
        open_registration: true,
        open_workspace_creation: true,
        password_cost: PasswordCost::FAST_FOR_TESTS,
        retention: RetentionPolicy::disabled(),
    }
}

async fn start(pool: PgPool, mailer: Mailer, limits: AuthLimits) -> App {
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
            mailer,
            auth_limits: limits,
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

async fn invitation_count(app: &App) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM workspace_invitations")
        .fetch_one(&app.pool)
        .await
        .unwrap()
}

async fn outcome(app: &App, who: &Account, body: serde_json::Value) -> (u16, ErrorOrCreated) {
    let response = app.create_invitation_raw(who, app.workspace_id, body).await;
    let status = response.status().as_u16();
    if response.status().is_success() {
        (status, ErrorOrCreated::Created)
    } else {
        let (_, error) = api_error(response).await;
        (status, ErrorOrCreated::Error(error))
    }
}

enum ErrorOrCreated {
    Created,
    Error(lazy_protocol::ApiError),
}

#[sqlx::test]
async fn the_link_is_emailed_and_the_invitation_is_single_use(pool: PgPool) {
    let (mailer, outbox) = Mailer::capture();
    let app = start(pool, mailer, AuthLimits::OFF).await;
    let owner = app.register("owner").await;

    let created = app
        .create_invitation(&owner, json!({ "email": "  Dee@Example.com " }))
        .await;
    assert!(created.emailed);
    assert_eq!(created.invitation.max_uses, Some(1));
    assert_eq!(
        created.invitation.invitee_email.as_deref(),
        Some("Dee@Example.com")
    );

    let sent = outbox.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to.to_string(), "Dee@Example.com");
    let link = format!("/web/?invite={}", created.code.expose());
    assert!(sent[0].text.contains(&link), "{}", sent[0].text);
    assert!(sent[0].html.contains(&link));
    assert!(sent[0].subject.contains("invited you"));

    let listed = app.list_invitations(&owner).await;
    assert_eq!(listed[0].invitee_email.as_deref(), Some("Dee@Example.com"));

    // The code works once, for whoever holds it.
    let first = app
        .try_register_with("dee", PASSWORD, Some(created.code.expose()))
        .await;
    assert!(first.status().is_success(), "{}", first.status());
    let second = app
        .try_register_with("eve", PASSWORD, Some(created.code.expose()))
        .await;
    assert!(!second.status().is_success());
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_link_without_email_is_unchanged(pool: PgPool) {
    let (mailer, outbox) = Mailer::capture();
    let app = start(pool, mailer, AuthLimits::OFF).await;
    let owner = app.register("owner").await;
    let created = app
        .create_invitation(&owner, json!({ "max_uses": 5 }))
        .await;
    assert!(!created.emailed);
    assert_eq!(created.invitation.max_uses, Some(5));
    assert!(created.invitation.invitee_email.is_none());
    assert!(outbox.sent().is_empty());
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn bad_addresses_and_shared_use_counts_are_refused_and_make_nothing(pool: PgPool) {
    let (mailer, outbox) = Mailer::capture();
    let app = start(pool, mailer, AuthLimits::OFF).await;
    let owner = app.register("owner").await;
    for body in [
        json!({ "email": "" }),
        json!({ "email": "not an address" }),
        json!({ "email": "a@example.com, b@example.com" }),
        json!({ "email": "Dee <dee@example.com>" }),
        json!({ "email": format!("{}@example.com", "a".repeat(260)) }),
        json!({ "email": "dee@example.com", "max_uses": 5 }),
    ] {
        let (status, result) = outcome(&app, &owner, body.clone()).await;
        let ErrorOrCreated::Error(error) = result else {
            panic!("{body} was accepted");
        };
        assert_error(status, &error, ErrorCode::InvalidRequest);
    }
    assert_eq!(invitation_count(&app).await, 0);
    assert!(outbox.sent().is_empty());
    app.server.shutdown().await.unwrap();
}

async fn failed_send_keeps_the_invitation(pool: PgPool, mailer: Mailer) {
    let app = start(pool, mailer, AuthLimits::OFF).await;
    let owner = app.register("owner").await;
    let created = app
        .create_invitation(&owner, json!({ "email": "dee@example.com" }))
        .await;
    assert!(!created.emailed);
    assert_eq!(
        created.invitation.invitee_email.as_deref(),
        Some("dee@example.com")
    );
    // The code still works, to be shared by hand.
    let joined = app
        .try_register_with("dee", PASSWORD, Some(created.code.expose()))
        .await;
    assert!(joined.status().is_success());
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_failing_mailer_keeps_the_invitation_and_says_so(pool: PgPool) {
    failed_send_keeps_the_invitation(pool, Mailer::failing()).await;
}

#[sqlx::test]
async fn without_mail_set_up_the_invitation_is_made_and_not_emailed(pool: PgPool) {
    failed_send_keeps_the_invitation(pool, Mailer::Disabled).await;
}

#[sqlx::test]
async fn only_admins_can_send_and_nothing_goes_out_for_others(pool: PgPool) {
    let (mailer, outbox) = Mailer::capture();
    let app = start(pool, mailer, AuthLimits::OFF).await;
    let _owner = app.register("owner").await;
    let bob = app.register("bob").await;
    let (status, result) = outcome(&app, &bob, json!({ "email": "dee@example.com" })).await;
    let ErrorOrCreated::Error(error) = result else {
        panic!("a member made an invitation");
    };
    assert_error(status, &error, ErrorCode::Forbidden);
    assert!(outbox.sent().is_empty());
    assert_eq!(invitation_count(&app).await, 0);
    app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn sending_is_limited_per_person_and_a_refused_send_makes_no_invitation(pool: PgPool) {
    let (mailer, outbox): (Mailer, Outbox) = Mailer::capture();
    let limits = AuthLimits {
        invite_email_per_user: Some(Rate {
            burst: 2,
            refill_every: Duration::from_secs(3600),
        }),
        ..AuthLimits::OFF
    };
    let app = start(pool, mailer, limits).await;
    let owner = app.register("owner").await;
    for n in 0..2 {
        let (_, result) = outcome(
            &app,
            &owner,
            json!({ "email": format!("p{n}@example.com") }),
        )
        .await;
        assert!(matches!(result, ErrorOrCreated::Created));
    }
    let (status, result) = outcome(&app, &owner, json!({ "email": "p3@example.com" })).await;
    let ErrorOrCreated::Error(error) = result else {
        panic!("a third email was sent");
    };
    assert_error(status, &error, ErrorCode::RateLimited);
    assert_eq!(outbox.sent().len(), 2);
    assert_eq!(invitation_count(&app).await, 2);
    // A link needs no email, so it is not limited.
    let link = app.create_invitation(&owner, json!({})).await;
    assert!(!link.emailed);
    app.server.shutdown().await.unwrap();
}
