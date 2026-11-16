//! Pages as tools for AI clients (D55, task 8.8): an MCP endpoint at `POST /v1/bot/mcp`.
//!
//! Written against the MCP specification's Streamable HTTP transport (revisions 2026-07-28,
//! 2025-11-25 and 2025-06-18, read from modelcontextprotocol.io on 2026-11-02). The endpoint is
//! stateless: no session, no stream (`GET` and `DELETE` are `405`), every message is one `POST`
//! answered with one JSON object, or `202` for a notification. The 2026-07-28 revision carries its
//! version and the method in headers and `_meta` on every request and has no `initialize`; the
//! older ones start with `initialize`, which is answered here too and remembers nothing.
//!
//! A caller is an app's bot token (`lzb_...`, D35) and acts as the app's bot, so it sees and
//! changes only what the bot's channels allow, exactly as a person in them would. `pages:read`
//! allows the read tools, `pages:write` the others, and `channels:read` lists the bot's channels.
//! A tool only appears in `tools/list` when the token may call it.
//!
//! Not built: attachments (no tool reads or adds files), the audit log, moving a page, and
//! resources or prompts.

use axum::http::{HeaderMap, StatusCode};
use lazy_domain::app::AppScope;
use lazy_domain::{OperationId, PageId, PageNoteId, PageVersionId, SpaceId, UserId};
use lazy_protocol::{
    CreatePageNoteRequest, CreatePageRequest, PageBodyMode, PageSearchQuery,
    RestorePageVersionRequest, UpdatePageRequest,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::AppState;
use crate::apps::BotPrincipal;
use crate::error::AppError;

/// The most a message may be: a page body of a million characters, quoted, with room.
pub const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

const MODERN: &str = "2026-07-28";
/// Revisions that start with `initialize`, newest first.
const LEGACY: [&str; 2] = ["2025-11-25", "2025-06-18"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_VERSION: i64 = -32022;

/// What goes back: a status, and a JSON body unless it is `202`.
pub struct Reply {
    pub status: StatusCode,
    pub body: Option<Value>,
}

fn error(
    status: StatusCode,
    id: Option<Value>,
    code: i64,
    message: &str,
    data: Option<Value>,
) -> Reply {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    Reply {
        status,
        body: Some(json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "error": error })),
    }
}

fn result(id: Value, mut result: Value, modern: bool) -> Reply {
    if modern {
        result["resultType"] = json!("complete");
    }
    Reply {
        status: StatusCode::OK,
        body: Some(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn supported() -> Vec<&'static str> {
    std::iter::once(MODERN).chain(LEGACY).collect()
}

/// Answers one message.
pub async fn handle(
    state: &AppState,
    bot: &BotPrincipal,
    headers: &HeaderMap,
    bytes: &[u8],
) -> Reply {
    let Ok(message) = serde_json::from_slice::<Value>(bytes) else {
        return error(
            StatusCode::BAD_REQUEST,
            None,
            PARSE_ERROR,
            "the body is not JSON",
            None,
        );
    };
    let Some(object) = message.as_object() else {
        return error(
            StatusCode::BAD_REQUEST,
            None,
            INVALID_REQUEST,
            "send one message at a time, as a JSON object",
            None,
        );
    };
    let id = object.get("id").cloned();
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        // A response to something the server asked: it asks nothing, so there is nothing to do.
        return if object.contains_key("result") || object.contains_key("error") {
            Reply {
                status: StatusCode::ACCEPTED,
                body: None,
            }
        } else {
            error(
                StatusCode::BAD_REQUEST,
                id,
                INVALID_REQUEST,
                "the message has no method",
                None,
            )
        };
    };
    let params = object.get("params").cloned().unwrap_or(Value::Null);

    // The version: the header names it; with the newest revision the body must agree.
    let version = header(headers, "mcp-protocol-version");
    if let Some(version) = version
        && !supported().contains(&version)
    {
        return error(
            StatusCode::BAD_REQUEST,
            id,
            UNSUPPORTED_VERSION,
            "Unsupported protocol version",
            Some(json!({ "supported": supported(), "requested": version })),
        );
    }
    let modern = version == Some(MODERN);
    if modern {
        let in_body = params
            .pointer("/_meta/io.modelcontextprotocol~1protocolVersion")
            .and_then(Value::as_str);
        let named = params.get("name").and_then(Value::as_str);
        let mismatch = if header(headers, "mcp-method") != Some(method) {
            Some("the Mcp-Method header does not match the method")
        } else if in_body != Some(MODERN) {
            Some("the protocol version in _meta does not match the header")
        } else if method == "tools/call" && header(headers, "mcp-name") != named {
            Some("the Mcp-Name header does not match the tool's name")
        } else {
            None
        };
        if let Some(why) = mismatch {
            return error(
                StatusCode::BAD_REQUEST,
                id,
                HEADER_MISMATCH,
                &format!("Header mismatch: {why}"),
                None,
            );
        }
    }

    let Some(id) = id else {
        // A notification (`notifications/initialized`, a cancellation): nothing to answer.
        return Reply {
            status: StatusCode::ACCEPTED,
            body: None,
        };
    };
    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let chosen = asked.filter(|v| LEGACY.contains(v)).unwrap_or(LEGACY[0]);
            result(
                id,
                json!({
                    "protocolVersion": chosen,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": server_info(),
                    "instructions": "Pages are markdown documents in Lazy's channels. Use list_channels to find a channel, search or fetch to read, and create_page or update_page (with the page's current revision) to write.",
                }),
                false,
            )
        }
        "server/discover" => result(
            id,
            json!({
                "supportedVersions": [MODERN, LEGACY[0]],
                "capabilities": { "tools": {} },
                "_meta": { "io.modelcontextprotocol/serverInfo": server_info() },
                "ttlMs": 3_600_000,
                "cacheScope": "public",
            }),
            true,
        ),
        "ping" => result(id, json!({}), modern),
        "tools/list" => {
            let tools: Vec<Value> = TOOLS
                .iter()
                .filter(|tool| bot.scopes.contains(&tool.scope))
                .map(Tool::describe)
                .collect();
            let mut list = json!({ "tools": tools });
            if modern {
                list["ttlMs"] = json!(0);
                list["cacheScope"] = json!("private");
            }
            result(id, list, modern)
        }
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return error(
                    StatusCode::OK,
                    Some(id),
                    INVALID_PARAMS,
                    "a tool call needs a name",
                    None,
                );
            };
            let Some(tool) = TOOLS.iter().find(|tool| tool.name == name) else {
                return error(
                    StatusCode::OK,
                    Some(id),
                    INVALID_PARAMS,
                    &format!("Unknown tool: {name}"),
                    None,
                );
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let outcome = if bot.scopes.contains(&tool.scope) {
                call(state, bot, tool.name, arguments).await
            } else {
                Err(AppError::forbidden(format!(
                    "this app's token does not have the {} scope",
                    tool.scope.as_str()
                )))
            };
            result(id, tool_result(outcome), modern)
        }
        _ => error(
            if modern {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::OK
            },
            Some(id),
            METHOD_NOT_FOUND,
            "Method not found",
            None,
        ),
    }
}

fn server_info() -> Value {
    json!({ "name": "lazy", "version": env!("CARGO_PKG_VERSION") })
}

/// A tool's outcome as MCP wants it: failures are results with `isError`, so a model can read why.
fn tool_result(outcome: Result<Value, AppError>) -> Value {
    match outcome {
        Ok(value) => json!({
            "content": [{ "type": "text", "text": value.to_string() }],
            "structuredContent": value,
            "isError": false,
        }),
        Err(error) => {
            let api = error.to_api_error();
            let code = serde_json::to_value(api.code)
                .ok()
                .and_then(|code| code.as_str().map(str::to_owned))
                .unwrap_or_default();
            json!({
                "content": [{ "type": "text", "text": format!("{code}: {}", api.message) }],
                "isError": true,
            })
        }
    }
}

// ----- The tools --------------------------------------------------------------------------------

struct Tool {
    name: &'static str,
    description: &'static str,
    scope: AppScope,
    read_only: bool,
    schema: fn() -> Value,
}

impl Tool {
    fn describe(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": (self.schema)(),
            "annotations": { "readOnlyHint": self.read_only },
        })
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

const ID: &str = "A UUID.";

static TOOLS: [Tool; 13] = [
    Tool {
        name: "list_channels",
        description: "The channels this app is in.",
        scope: AppScope::ChannelsRead,
        read_only: true,
        schema: || object(json!({}), &[]),
    },
    Tool {
        name: "list_spaces",
        description: "The spaces whose pages this app can read. Pages live in spaces; can_edit says where it may create and change them.",
        scope: AppScope::PagesRead,
        read_only: true,
        schema: || object(json!({}), &[]),
    },
    Tool {
        name: "search",
        description: "Find pages in the workspace by words in the title or body. Returns titles, ids and excerpts.",
        scope: AppScope::PagesRead,
        read_only: true,
        schema: || {
            object(
                json!({
                    "query": { "type": "string", "description": "What to look for." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 },
                }),
                &["query"],
            )
        },
    },
    Tool {
        name: "list_pages",
        description: "Pages, most recently changed first (or the trash): of one space, or of every space this app can read.",
        scope: AppScope::PagesRead,
        read_only: true,
        schema: || {
            object(
                json!({
                    "space_id": { "type": "string", "description": "Optional; one space's pages." },
                    "trashed": { "type": "boolean", "description": "List the trash instead." },
                }),
                &[],
            )
        },
    },
    Tool {
        name: "fetch",
        description: "A page: its title, markdown body and revision. Keep the revision to update it.",
        scope: AppScope::PagesRead,
        read_only: true,
        schema: || {
            object(
                json!({ "page_id": { "type": "string", "description": ID } }),
                &["page_id"],
            )
        },
    },
    Tool {
        name: "create_page",
        description: "Make a page in a space (see list_spaces). The body is markdown. Pass the same page_id to retry safely.",
        scope: AppScope::PagesWrite,
        read_only: false,
        schema: || {
            object(
                json!({
                    "space_id": { "type": "string", "description": ID },
                    "title": { "type": "string", "maxLength": 255 },
                    "body": { "type": "string", "description": "Markdown." },
                    "page_id": { "type": "string", "description": "Optional; makes a retry the same create." },
                }),
                &["space_id", "title"],
            )
        },
    },
    Tool {
        name: "update_page",
        description: "Change a page's title and/or body. base_revision is the revision you read; if the page has changed since, the call fails with stale_revision and you should fetch it again. mode append adds the body after the existing text.",
        scope: AppScope::PagesWrite,
        read_only: false,
        schema: || {
            object(
                json!({
                    "page_id": { "type": "string", "description": ID },
                    "base_revision": { "type": "integer", "minimum": 1 },
                    "title": { "type": "string" },
                    "body": { "type": "string", "description": "Markdown." },
                    "mode": { "type": "string", "enum": ["replace", "append"] },
                    "operation_id": { "type": "string", "description": "Optional; the same id repeats a lost save safely." },
                }),
                &["page_id", "base_revision"],
            )
        },
    },
    Tool {
        name: "trash_page",
        description: "Move a page to the trash, where it stays for 30 days.",
        scope: AppScope::PagesWrite,
        read_only: false,
        schema: || {
            object(
                json!({ "page_id": { "type": "string", "description": ID } }),
                &["page_id"],
            )
        },
    },
    Tool {
        name: "list_versions",
        description: "The earlier versions kept of a page, newest first.",
        scope: AppScope::PagesRead,
        read_only: true,
        schema: || {
            object(
                json!({ "page_id": { "type": "string", "description": ID } }),
                &["page_id"],
            )
        },
    },
    Tool {
        name: "restore_version",
        description: "Make an earlier version the page's current text. The text it replaces is kept as a version.",
        scope: AppScope::PagesWrite,
        read_only: false,
        schema: || {
            object(
                json!({
                    "page_id": { "type": "string", "description": ID },
                    "version_id": { "type": "string", "description": ID },
                    "base_revision": { "type": "integer", "minimum": 1 },
                }),
                &["page_id", "version_id", "base_revision"],
            )
        },
    },
    Tool {
        name: "list_notes",
        description: "The notes on a page, each on a quote of the text, with replies and whether it is done.",
        scope: AppScope::PagesRead,
        read_only: true,
        schema: || {
            object(
                json!({ "page_id": { "type": "string", "description": ID } }),
                &["page_id"],
            )
        },
    },
    Tool {
        name: "add_note",
        description: "Leave a note on a quote of the page. from and to are character offsets of the quote in the body (to is exclusive). The note is for the assignee, or for the bot itself.",
        scope: AppScope::PagesWrite,
        read_only: false,
        schema: || {
            object(
                json!({
                    "page_id": { "type": "string", "description": ID },
                    "quote": { "type": "string" },
                    "from": { "type": "integer", "minimum": 0 },
                    "to": { "type": "integer", "minimum": 0 },
                    "text": { "type": "string", "description": "What the note says." },
                    "assignee_id": { "type": "string", "description": "A user id; optional." },
                    "note_id": { "type": "string", "description": "Optional; makes a retry the same note." },
                }),
                &["page_id", "quote", "from", "to", "text"],
            )
        },
    },
    Tool {
        name: "complete_note",
        description: "Mark a note done (or open again with done false).",
        scope: AppScope::PagesWrite,
        read_only: false,
        schema: || {
            object(
                json!({
                    "note_id": { "type": "string", "description": ID },
                    "done": { "type": "boolean" },
                }),
                &["note_id"],
            )
        },
    },
];

#[derive(Deserialize)]
struct SearchArgs {
    query: String,
    #[serde(default)]
    limit: Option<u32>,
}
#[derive(Deserialize)]
struct ListArgs {
    #[serde(default)]
    space_id: Option<SpaceId>,
    #[serde(default)]
    trashed: bool,
}
#[derive(Deserialize)]
struct PageArgs {
    page_id: PageId,
}
#[derive(Deserialize)]
struct CreateArgs {
    space_id: SpaceId,
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    page_id: Option<PageId>,
}
#[derive(Deserialize)]
struct UpdateArgs {
    page_id: PageId,
    base_revision: u32,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    mode: PageBodyMode,
    #[serde(default)]
    operation_id: Option<OperationId>,
}
#[derive(Deserialize)]
struct RestoreArgs {
    page_id: PageId,
    version_id: PageVersionId,
    base_revision: u32,
}
#[derive(Deserialize)]
struct AddNoteArgs {
    page_id: PageId,
    quote: String,
    from: u32,
    to: u32,
    text: String,
    #[serde(default)]
    assignee_id: Option<UserId>,
    #[serde(default)]
    note_id: Option<PageNoteId>,
}
#[derive(Deserialize)]
struct CompleteArgs {
    note_id: PageNoteId,
    #[serde(default = "yes")]
    done: bool,
}

fn yes() -> bool {
    true
}

fn args<T: serde::de::DeserializeOwned>(arguments: Value) -> Result<T, AppError> {
    serde_json::from_value(arguments)
        .map_err(|e| AppError::invalid(format!("the arguments are not right: {e}")))
}

fn json_of<T: serde::Serialize>(value: &T) -> Result<Value, AppError> {
    serde_json::to_value(value).map_err(|e| AppError::internal(format!("cannot encode: {e}")))
}

async fn call(
    state: &AppState,
    bot: &BotPrincipal,
    name: &str,
    arguments: Value,
) -> Result<Value, AppError> {
    let pool = &state.pool;
    let actor = bot.bot_user_id;
    match name {
        "list_channels" => json_of(&crate::apps::conversations_of(state, bot).await?),
        "search" => {
            let a: SearchArgs = args(arguments)?;
            let query = PageSearchQuery {
                q: a.query,
                limit: a.limit,
            };
            json_of(&crate::pages::search_pages(pool, actor, bot.workspace_id, &query).await?)
        }
        "list_spaces" => json_of(
            &crate::spaces::list_spaces(pool, actor, bot.workspace_id)
                .await?
                .spaces
                .into_iter()
                // Its own personal space would hold pages nobody else can ever see.
                .filter(|space| space.owner_id.is_none())
                .collect::<Vec<_>>(),
        ),
        "list_pages" => {
            let a: ListArgs = args(arguments)?;
            let query = lazy_protocol::PageListQuery {
                space: a.space_id,
                trashed: a.trashed,
            };
            json_of(&crate::pages::list_pages(pool, actor, bot.workspace_id, &query).await?)
        }
        "fetch" => {
            let a: PageArgs = args(arguments)?;
            json_of(&crate::pages::get_page(pool, actor, a.page_id).await?)
        }
        "create_page" => {
            let a: CreateArgs = args(arguments)?;
            let request = CreatePageRequest {
                page_id: a.page_id.unwrap_or_else(PageId::generate),
                space_id: Some(a.space_id),
                title: a.title,
                body: a.body,
            };
            json_of(&crate::pages::create_page(pool, actor, bot.workspace_id, request).await?)
        }
        "update_page" => {
            let a: UpdateArgs = args(arguments)?;
            let request = UpdatePageRequest {
                operation_id: a.operation_id.unwrap_or_else(OperationId::generate),
                base_revision: a.base_revision,
                title: a.title,
                body: a.body,
                mode: a.mode,
            };
            json_of(&crate::pages::update_page(pool, actor, a.page_id, request).await?)
        }
        "trash_page" => {
            let a: PageArgs = args(arguments)?;
            json_of(&crate::pages::trash_page(pool, actor, a.page_id).await?)
        }
        "list_versions" => {
            let a: PageArgs = args(arguments)?;
            json_of(&crate::pages::list_versions(pool, actor, a.page_id).await?)
        }
        "restore_version" => {
            let a: RestoreArgs = args(arguments)?;
            let request = RestorePageVersionRequest {
                operation_id: OperationId::generate(),
                base_revision: a.base_revision,
            };
            json_of(
                &crate::pages::restore_version(pool, actor, a.page_id, a.version_id, request)
                    .await?,
            )
        }
        "list_notes" => {
            let a: PageArgs = args(arguments)?;
            json_of(&crate::page_notes::list_notes(pool, actor, a.page_id).await?)
        }
        "add_note" => {
            let a: AddNoteArgs = args(arguments)?;
            let request = CreatePageNoteRequest {
                note_id: a.note_id.unwrap_or_else(PageNoteId::generate),
                quote: a.quote,
                from: a.from,
                to: a.to,
                body: a.text,
                assignee: a.assignee_id,
            };
            json_of(&crate::page_notes::create_note(pool, actor, a.page_id, request).await?)
        }
        "complete_note" => {
            let a: CompleteArgs = args(arguments)?;
            json_of(&crate::page_notes::set_completed(pool, actor, a.note_id, a.done).await?)
        }
        other => Err(AppError::not_found(format!("no tool named {other}"))),
    }
}
