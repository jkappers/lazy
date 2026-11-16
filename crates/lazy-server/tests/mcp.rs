//! Pages as MCP tools (D55, task 8.8): the endpoint's handshakes in the newest and older
//! revisions, scopes, and the tools acting as the app's bot.

mod common;

use common::*;
use lazy_domain::app::AppScope;
use lazy_protocol::api::paths;
use lazy_protocol::{CreatedAppResponse, Page, PageResponse};
use serde_json::{Value, json};
use sqlx::PgPool;

struct Team {
    app: App,
    boss: Account,
    alice: Account,
}

async fn team(pool: PgPool) -> Team {
    let app = App::start(pool).await;
    let _owner = app.register("owner").await;
    let boss = app.register("boss").await;
    app.set_role(&boss, "admin").await;
    let alice = app.register("alice").await;
    Team { app, boss, alice }
}

/// Makes an app with the scopes, puts its bot in #general, and returns its token.
async fn token_with(t: &Team, scopes: &[AppScope]) -> String {
    let mut all = scopes.to_vec();
    all.push(AppScope::ChannelsJoin);
    let made: CreatedAppResponse = t
        .app
        .call(
            reqwest::Method::POST,
            &paths::apps(t.app.workspace_id),
            &t.boss,
            Some(json!({ "name": format!("Bot{}", scopes.len()), "scopes": all })),
        )
        .await
        .json()
        .await
        .unwrap();
    let joined = t
        .app
        .http
        .post(t.app.url(&paths::bot_join(t.app.general)))
        .bearer_auth(&made.token)
        .send()
        .await
        .unwrap();
    assert_eq!(joined.status().as_u16(), 204);
    made.token
}

const NEW: &str = "2026-07-28";

/// A request in the newest revision: headers and `_meta` on every message.
async fn modern(
    app: &App,
    token: &str,
    method: &str,
    mut params: Value,
    name: Option<&str>,
) -> reqwest::Response {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": NEW,
        "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let mut request = app
        .http
        .post(app.url(paths::BOT_MCP_ROUTE))
        .bearer_auth(token)
        .header("mcp-protocol-version", NEW)
        .header("mcp-method", method)
        .header("accept", "application/json, text/event-stream");
    if let Some(name) = name {
        request = request.header("mcp-name", name);
    }
    request
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
        .send()
        .await
        .unwrap()
}

/// A tool call; returns the result object (not the JSON-RPC envelope).
async fn tool(app: &App, token: &str, name: &str, arguments: Value) -> Value {
    let response = modern(
        app,
        token,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
        Some(name),
    )
    .await;
    assert_eq!(response.status().as_u16(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["result"]["resultType"], "complete", "{body}");
    body["result"].clone()
}

fn data(result: &Value) -> &Value {
    assert_eq!(result["isError"], false, "{result}");
    &result["structuredContent"]
}

fn error_text(result: &Value) -> &str {
    assert_eq!(result["isError"], true, "{result}");
    result["content"][0]["text"].as_str().unwrap()
}

#[sqlx::test]
async fn the_newest_revision_needs_matching_headers_and_a_known_version(pool: PgPool) {
    let t = team(pool).await;
    let token = token_with(&t, &[AppScope::PagesRead]).await;
    let app = &t.app;

    let discover = modern(app, &token, "server/discover", json!({}), None).await;
    let body: Value = discover.json().await.unwrap();
    assert_eq!(body["result"]["supportedVersions"][0], NEW);
    assert!(body["result"]["capabilities"]["tools"].is_object());

    // Method header and body disagree.
    let response = app
        .http
        .post(app.url(paths::BOT_MCP_ROUTE))
        .bearer_auth(&token)
        .header("mcp-protocol-version", NEW)
        .header("mcp-method", "ping")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":NEW}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 400);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        -32020
    );

    // The version in _meta differs from the header.
    let response = app
        .http
        .post(app.url(paths::BOT_MCP_ROUTE))
        .bearer_auth(&token)
        .header("mcp-protocol-version", NEW)
        .header("mcp-method", "tools/list")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2025-11-25"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 400);

    // An unknown version is refused, naming the ones that work.
    let response = app
        .http
        .post(app.url(paths::BOT_MCP_ROUTE))
        .bearer_auth(&token)
        .header("mcp-protocol-version", "1900-01-01")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"ping"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 400);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["error"]["code"], -32022);
    assert_eq!(body["error"]["data"]["requested"], "1900-01-01");
    assert!(body["error"]["data"]["supported"].as_array().unwrap().len() >= 2);

    // A method the server does not have is 404 with -32601 in the newest revision.
    let response = modern(app, &token, "resources/list", json!({}), None).await;
    assert_eq!(response.status().as_u16(), 404);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        -32601
    );
    t.app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn older_revisions_start_with_initialize_and_keep_no_session(pool: PgPool) {
    let t = team(pool).await;
    let token = token_with(&t, &[AppScope::PagesRead]).await;
    let app = &t.app;
    let post = |body: Value| {
        app.http
            .post(app.url(paths::BOT_MCP_ROUTE))
            .bearer_auth(&token)
            .json(&body)
            .send()
    };
    let init: Value = post(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"old","version":"1"}}}))
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "lazy");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert!(init["result"].get("resultType").is_none());

    // Asking for a revision it does not have is answered with the newest it does.
    let other: Value = post(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2031-01-01"}}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(other["result"]["protocolVersion"], "2025-11-25");

    // A notification is accepted with no body.
    let note = post(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await
        .unwrap();
    assert_eq!(note.status().as_u16(), 202);
    assert!(note.bytes().await.unwrap().is_empty());

    let list: Value = post(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(list["result"]["tools"].as_array().unwrap().len() > 3);

    // No stream and no session to end; a batch and junk are refused.
    let get = app
        .http
        .get(app.url(paths::BOT_MCP_ROUTE))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(get.status().as_u16(), 405);
    let delete = app
        .http
        .delete(app.url(paths::BOT_MCP_ROUTE))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(delete.status().as_u16(), 405);
    assert_eq!(
        post(json!([{"jsonrpc":"2.0","id":1,"method":"ping"}]))
            .await
            .unwrap()
            .status()
            .as_u16(),
        400
    );
    let junk = app
        .http
        .post(app.url(paths::BOT_MCP_ROUTE))
        .bearer_auth(&token)
        .body("{")
        .send()
        .await
        .unwrap();
    assert_eq!(junk.status().as_u16(), 400);
    t.app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn the_endpoint_wants_a_bot_token_and_lists_only_what_the_scopes_allow(pool: PgPool) {
    let t = team(pool).await;
    let app = &t.app;
    // No token, a session, and a made-up token are all refused.
    let none = app
        .http
        .post(app.url(paths::BOT_MCP_ROUTE))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(none.status().as_u16(), 401);
    let session = app
        .http
        .post(app.url(paths::BOT_MCP_ROUTE))
        .bearer_auth(&t.alice.token)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(session.status().as_u16(), 401);

    let read = token_with(&t, &[AppScope::PagesRead]).await;
    let names = |list: Value| -> Vec<String> {
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let list: Value = modern(app, &read, "tools/list", json!({}), None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(list["result"]["ttlMs"], 0);
    let read_tools = names(list);
    assert!(read_tools.contains(&"fetch".to_owned()) && read_tools.contains(&"search".to_owned()));
    assert!(
        !read_tools.contains(&"create_page".to_owned()),
        "{read_tools:?}"
    );
    assert!(
        !read_tools.contains(&"list_channels".to_owned()),
        "needs channels:read"
    );

    let write = token_with(
        &t,
        &[
            AppScope::PagesRead,
            AppScope::PagesWrite,
            AppScope::ChannelsRead,
        ],
    )
    .await;
    let all = names(
        modern(app, &write, "tools/list", json!({}), None)
            .await
            .json()
            .await
            .unwrap(),
    );
    assert_eq!(all.len(), 13, "{all:?}");

    // Calling what the scopes do not allow is a tool error saying which scope, not a crash.
    let denied = tool(
        app,
        &read,
        "create_page",
        json!({"space_id": lazy_domain::SpaceId::generate(), "title": "No"}),
    )
    .await;
    assert!(error_text(&denied).contains("pages:write"), "{denied}");
    // An unknown tool is a protocol error.
    let unknown = modern(
        app,
        &read,
        "tools/call",
        json!({"name": "nope"}),
        Some("nope"),
    )
    .await;
    assert_eq!(
        unknown.json::<Value>().await.unwrap()["error"]["code"],
        -32602
    );
    t.app.server.shutdown().await.unwrap();
}

#[sqlx::test]
async fn a_bot_writes_and_reads_pages_like_a_member_of_the_workspace(pool: PgPool) {
    let t = team(pool).await;
    let app = &t.app;
    let token = token_with(
        &t,
        &[
            AppScope::PagesRead,
            AppScope::PagesWrite,
            AppScope::ChannelsRead,
        ],
    )
    .await;

    let channels = tool(app, &token, "list_channels", json!({})).await;
    assert!(
        !data(&channels)["conversations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // An open space anyone in the workspace writes in, the bot included; it lists it, and never its
    // own personal space.
    let space = app.space_as(&t.alice, "Runbooks", "open").await;
    let spaces = tool(app, &token, "list_spaces", json!({})).await;
    let listed: Vec<Value> = data(&spaces).as_array().unwrap().clone();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["id"], json!(space));
    assert_eq!(listed[0]["can_edit"], json!(true));

    let made = tool(
        app,
        &token,
        "create_page",
        json!({"space_id": space, "title": "Runbook", "body": "step one"}),
    )
    .await;
    let page: Page = serde_json::from_value(data(&made).clone()).unwrap();
    assert_eq!((page.title.as_str(), page.revision), ("Runbook", 1));
    // The same create again is the same page.
    let again = tool(
        app,
        &token,
        "create_page",
        json!({"space_id": space, "title": "Runbook", "body": "step one", "page_id": page.id}),
    )
    .await;
    assert_eq!(data(&again)["id"], json!(page.id));
    // A person in the channel sees it, written by the bot.
    let seen = app.get_page_raw_as(&t.alice, page.id).await;
    assert_eq!(seen.creator_id, page.creator_id);

    // Appending needs the current revision; a stale one says so.
    let appended = tool(
        app,
        &token,
        "update_page",
        json!({"page_id": page.id, "base_revision": 1, "body": "step two", "mode": "append"}),
    )
    .await;
    assert_eq!(data(&appended)["body"], "step one\n\nstep two");
    assert_eq!(data(&appended)["revision"], 2);
    let stale = tool(
        app,
        &token,
        "update_page",
        json!({"page_id": page.id, "base_revision": 1, "title": "Late"}),
    )
    .await;
    assert!(error_text(&stale).starts_with("stale_revision"), "{stale}");

    let fetched = tool(app, &token, "fetch", json!({"page_id": page.id})).await;
    assert_eq!(data(&fetched)["revision"], 2);
    let found = tool(app, &token, "search", json!({"query": "runbook"})).await;
    assert_eq!(data(&found)["pages"][0]["id"], json!(page.id));
    let listed = tool(app, &token, "list_pages", json!({"space_id": space})).await;
    assert_eq!(data(&listed)["pages"].as_array().unwrap().len(), 1);

    // Versions: the first text was kept, and restoring it makes a new revision.
    let versions = tool(app, &token, "list_versions", json!({"page_id": page.id})).await;
    let first = data(&versions)["versions"][0]["id"].clone();
    let restored = tool(
        app,
        &token,
        "restore_version",
        json!({"page_id": page.id, "version_id": first, "base_revision": 2}),
    )
    .await;
    assert_eq!(data(&restored)["body"], "step one");

    // Notes: a note on a quote, listed, then done.
    let note = tool(
        app,
        &token,
        "add_note",
        json!({"page_id": page.id, "quote": "step", "from": 0, "to": 4, "text": "Number these"}),
    )
    .await;
    let note_id = data(&note)["id"].clone();
    let notes = tool(app, &token, "list_notes", json!({"page_id": page.id})).await;
    assert_eq!(data(&notes)["notes"][0]["body"], "Number these");
    let done = tool(app, &token, "complete_note", json!({"note_id": note_id})).await;
    assert!(data(&done)["completed_at"].is_string());

    // Trashing, and the trash listing.
    tool(app, &token, "trash_page", json!({"page_id": page.id})).await;
    let trash = tool(
        app,
        &token,
        "list_pages",
        json!({"space_id": space, "trashed": true}),
    )
    .await;
    assert_eq!(data(&trash)["pages"].as_array().unwrap().len(), 1);

    // What the bot is not in, it cannot see: a private space's page is not found.
    let secret = app.space_as(&t.boss, "Secret", "private").await;
    let hidden = app.create_page_as(&t.boss, secret, "Hidden").await;
    let miss = tool(app, &token, "fetch", json!({"page_id": hidden.id})).await;
    assert!(error_text(&miss).starts_with("not_found"), "{miss}");
    let none = tool(app, &token, "search", json!({"query": "hidden"})).await;
    assert!(data(&none)["pages"].as_array().unwrap().is_empty());
    // Bad arguments are said, not guessed.
    let bad = tool(app, &token, "fetch", json!({"page_id": "not-a-uuid"})).await;
    assert!(error_text(&bad).starts_with("invalid_request"), "{bad}");
    t.app.server.shutdown().await.unwrap();
}

impl App {
    async fn get_page_raw_as(&self, who: &Account, id: lazy_domain::PageId) -> Page {
        let response = self
            .call(reqwest::Method::GET, &paths::page(id), who, None)
            .await;
        assert!(response.status().is_success());
        response.json::<PageResponse>().await.unwrap().page
    }

    async fn space_as(&self, who: &Account, name: &str, visibility: &str) -> lazy_domain::SpaceId {
        let response = self
            .call(
                reqwest::Method::POST,
                &paths::spaces(self.workspace_id),
                who,
                Some(json!({
                    "space_id": lazy_domain::SpaceId::generate(),
                    "name": name,
                    "visibility": visibility,
                })),
            )
            .await;
        assert!(response.status().is_success());
        response
            .json::<lazy_protocol::SpaceResponse>()
            .await
            .unwrap()
            .space
            .id
    }

    async fn create_page_as(
        &self,
        who: &Account,
        space: lazy_domain::SpaceId,
        title: &str,
    ) -> Page {
        let response = self
            .call(
                reqwest::Method::POST,
                &paths::pages(self.workspace_id),
                who,
                Some(json!({
                    "page_id": lazy_domain::PageId::generate(),
                    "space_id": space,
                    "title": title,
                    "body": "",
                })),
            )
            .await;
        assert!(response.status().is_success());
        response.json::<PageResponse>().await.unwrap().page
    }
}
