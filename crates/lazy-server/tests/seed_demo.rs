//! The demo seed: it fills a server, and running it again adds nothing.

mod common;

use common::*;
use lazy_protocol::BootstrapResponse;
use sqlx::PgPool;

async fn org_messages(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM messages")
        .fetch_one(pool)
        .await
        .expect("count")
}

#[sqlx::test(migrations = "./migrations")]
async fn seeds_a_demo_organization_and_is_idempotent(pool: PgPool) {
    let app = App::start(pool.clone()).await;
    let url = app.server.base_url.clone();

    let first = lazy_server::seed_demo::run(&url, None).await.expect("seed");
    assert_eq!(first.people, 6);
    assert!(first.messages >= 30, "{} messages", first.messages);
    let messages = org_messages(&pool).await;

    let second = lazy_server::seed_demo::run(&url, None)
        .await
        .expect("seed again");
    assert_eq!(second.messages, first.messages);
    assert_eq!(org_messages(&pool).await, messages, "a rerun adds nothing");

    let response = app
        .try_login("demo", lazy_server::seed_demo::DEMO_PASSWORD)
        .await;
    assert!(response.status().is_success());
    let session: lazy_protocol::SessionResponse = response.json().await.unwrap();
    let boot: BootstrapResponse = app
        .http
        .get(app.url("/v1/bootstrap"))
        .bearer_auth(session.token.expose())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let acme = boot
        .workspaces
        .iter()
        .find(|w| w.workspace.name == "Acme Robotics")
        .expect("demo organization");
    assert_eq!(acme.members.len(), 6);
    assert!(acme.conversations.len() >= 7);
}
