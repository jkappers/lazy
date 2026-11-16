//! Demo data: a demo account, a demo organization ("Acme Robotics"), and a few days of
//! believable conversation in it.
//!
//! It runs against a live server over HTTP, as a client would, so every event position, mention,
//! thread, and search row is made by the server's own code (D3). Running it again changes
//! nothing: operation ids are UUID v5 of a stable label, and people who exist are signed in
//! instead of registered. Messages carry the server's clock, so they all read as recent.

use std::collections::HashMap;
use std::time::Duration;

use lazy_domain::mention::{MapDirectory, MentionTarget};
use lazy_domain::{
    ChannelName, ConversationId, DisplayName, MessageDocument, MessageId, OperationId, UserId,
    Username, WorkspaceId,
};
use lazy_protocol::api::paths;
use lazy_protocol::{
    ConversationResponse, CreatedInvitation, InviteCode, JoinedWorkspace, LoginRequest, Password,
    RegisterRequest, SendMessageRequest, SendMessageResponse, SessionResponse,
};
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

/// The demo account's username.
pub const DEMO_USERNAME: &str = "demo";
/// Everyone seeded signs in with this password.
pub const DEMO_PASSWORD: &str = "demo-account-pass";
const ORG_NAME: &str = "Acme Robotics";
/// Namespace of every id the seed derives, so a rerun derives the same ones.
const NAMESPACE: Uuid = Uuid::from_u128(0x6c61_7a79_2d64_656d_6f2d_7365_6564_0001);

/// (username, display name, role, status text, status emoji)
const PEOPLE: &[(&str, &str, &str, &str, &str)] = &[
    (
        "maya",
        "Maya Okafor",
        "admin",
        "Reviewing the launch plan",
        "👀",
    ),
    ("sam", "Sam Lindqvist", "member", "Heads down until 3", "🔥"),
    ("priya", "Priya Raman", "member", "At the test track", "🚀"),
    ("diego", "Diego Alvarez", "member", "Out Friday", "😄"),
    ("june", "June Whitaker", "member", "Shipping icons", "✅"),
];

/// (name, visibility, topic, who besides the demo account is in it)
const CHANNELS: &[(&str, &str, &str, &[&str])] = &[
    (
        "engineering",
        "public",
        "Firmware, controls, and the build",
        &["maya", "sam", "priya", "diego", "june"],
    ),
    (
        "design",
        "public",
        "Look, feel, and the docs",
        &["maya", "june", "diego"],
    ),
    (
        "launch",
        "public",
        "Rover 2 launch, March 12",
        &["maya", "sam", "priya", "june"],
    ),
    (
        "random",
        "public",
        "Everything else",
        &["sam", "priya", "diego", "june"],
    ),
    ("leadership", "private", "Hiring, budget, plans", &["maya"]),
];

/// One top-level message with what follows it.
struct Post {
    channel: &'static str,
    who: &'static str,
    text: &'static str,
    reacts: &'static [(&'static str, &'static str)],
    replies: &'static [(&'static str, &'static str)],
    save: bool,
}

const fn post(channel: &'static str, who: &'static str, text: &'static str) -> Post {
    Post {
        channel,
        who,
        text,
        reacts: &[],
        replies: &[],
        save: false,
    }
}

fn script() -> Vec<Post> {
    vec![
        Post {
            reacts: &[
                ("maya", "🎉"),
                ("sam", "🎉"),
                ("priya", "🔥"),
                ("june", "🎉"),
            ],
            ..post(
                "general",
                "demo",
                "Welcome to Acme Robotics on Lazy. @channel this is where the whole company talks; the rest is split by topic.",
            )
        },
        post(
            "general",
            "maya",
            "Standup notes are in #engineering from now on. Keep this one for announcements.",
        ),
        Post {
            reacts: &[("demo", "😄"), ("diego", "😄")],
            ..post(
                "general",
                "diego",
                "Reminder: the office is closed Friday. The rovers are not.",
            )
        },
        Post {
            reacts: &[("demo", "👍"), ("sam", "👍")],
            replies: &[
                (
                    "priya",
                    "Pass 3 was the one with the new gyro filter. Logs are in the shared drive.",
                ),
                (
                    "sam",
                    "Drift is down to 0.4° over a 200 m run. That's inside spec.",
                ),
                (
                    "demo",
                    "Great. Can we get that into the launch deck, @june?",
                ),
                (
                    "june",
                    "On it. Send me the plot and I'll make it presentable.",
                ),
            ],
            ..post(
                "engineering",
                "priya",
                "Field test results are in for Rover 2: pass 3 hit every target. @sam can you sanity check the drift numbers?",
            )
        },
        post(
            "engineering",
            "sam",
            "Firmware 2.4.1 is tagged. Changelog: gyro filter, faster boot, and the battery gauge no longer lies below 10%.",
        ),
        Post {
            reacts: &[("priya", "🚀"), ("maya", "👍")],
            save: true,
            ..post(
                "engineering",
                "maya",
                "Build times dropped from 14 minutes to 6 after the cache change. Thanks @diego.",
            )
        },
        Post {
            replies: &[
                (
                    "diego",
                    "It's the charger board. Rev C has the fix, we have 12 in stock.",
                ),
                (
                    "priya",
                    "I'll swap them tomorrow morning and rerun the thermal test.",
                ),
            ],
            ..post(
                "engineering",
                "sam",
                "Anyone seen the brownout on unit 7 when the arm and drive spin up together?",
            )
        },
        post(
            "engineering",
            "diego",
            "PSA: main is protected now. Open a PR, even for one line.",
        ),
        post(
            "design",
            "june",
            "New app icon options are up. I like B, but A tests better with the founders.",
        ),
        Post {
            reacts: &[("maya", "👍"), ("demo", "👍")],
            replies: &[
                ("maya", "B. It still reads at 16px."),
                ("demo", "B for me too."),
                ("june", "B it is. Exporting the full set today."),
            ],
            ..post(
                "design",
                "june",
                "Vote: icon A (bold) or B (simple)? Reply here so it's all in one place.",
            )
        },
        post(
            "design",
            "diego",
            "Docs site now has dark mode. The code blocks finally have enough contrast.",
        ),
        Post {
            reacts: &[("june", "🔥")],
            ..post(
                "design",
                "maya",
                "Reminder: designs for the setup flow are due Wednesday. Use the shared kit so we don't fork it.",
            )
        },
        Post {
            replies: &[
                (
                    "sam",
                    "Firmware freeze is Friday. Anything after goes in 2.5.",
                ),
                (
                    "priya",
                    "Test track is booked Monday and Tuesday for the last two passes.",
                ),
                ("june", "Landing page copy is with Maya for review."),
            ],
            ..post(
                "launch",
                "maya",
                "Launch checklist for Rover 2. Please reply with the status of your item. @channel",
            )
        },
        Post {
            reacts: &[("sam", "🎉"), ("june", "🎉"), ("demo", "🎉")],
            ..post(
                "launch",
                "priya",
                "Press kit photos came back from the shoot. They look great.",
            )
        },
        post(
            "launch",
            "demo",
            "Ship date stays March 12. If anything puts that at risk, I want to hear about it the same day.",
        ),
        post(
            "random",
            "sam",
            "Who's up for lunch at the taco place? Leaving at 12:15.",
        ),
        Post {
            reacts: &[("priya", "😄"), ("june", "😄"), ("sam", "😄")],
            ..post(
                "random",
                "diego",
                "The office plant has a name now. It's Kernel.",
            )
        },
        Post {
            replies: &[
                ("priya", "Chicago, then Austin."),
                ("june", "Lisbon, and I'm not taking questions."),
            ],
            ..post(
                "random",
                "june",
                "Friend asked where I'd go if I could work from anywhere for a month. Your picks?",
            )
        },
        Post {
            reacts: &[("demo", "👍")],
            ..post(
                "leadership",
                "maya",
                "Two engineering offers out. One accepted, one pending. Budget holds for Q2.",
            )
        },
        post(
            "leadership",
            "demo",
            "Good. Let's talk about the support hire on Thursday.",
        ),
    ]
}

/// (who, other people, [(author, text)])
type Dm = (
    &'static str,
    &'static [&'static str],
    &'static [(&'static str, &'static str)],
);

const DMS: &[Dm] = &[
    (
        "demo",
        &["maya"],
        &[
            ("maya", "Do you have 10 minutes before the board call?"),
            ("demo", "Yes. Come by at 2."),
            ("maya", "Perfect. I'll bring the numbers."),
        ],
    ),
    (
        "demo",
        &["priya", "sam"],
        &[
            (
                "priya",
                "Test track is free Tuesday if we want a third pass.",
            ),
            (
                "sam",
                "Yes please. I'll have the new build ready Monday night.",
            ),
            ("demo", "Do it."),
        ],
    ),
];

/// What the seed made, for the final report.
pub struct Summary {
    pub people: usize,
    pub channels: usize,
    pub messages: usize,
}

/// Seeds the server at `server_url`. `setup_code` is the server's `LAZY_SETUP_CODE`, needed only
/// when the demo account would be the first account on a server that has one.
pub async fn run(server_url: &str, setup_code: Option<&str>) -> Result<Summary, String> {
    let mut seed = Seeder {
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| error.to_string())?,
        base: server_url.trim_end_matches('/').to_owned(),
        tokens: HashMap::new(),
        users: HashMap::new(),
        workspace: WorkspaceId::from_uuid(Uuid::new_v5(&NAMESPACE, b"workspace")),
        messages: 0,
    };
    seed.wait_until_healthy().await?;

    // The demo account. On a fresh server it is also the first account, so it is the owner of the
    // default workspace; the demo organization is a separate workspace it creates.
    seed.sign_in(DEMO_USERNAME, "Demo User", setup_code.map(InviteCode::new))
        .await?;
    let joined: JoinedWorkspace = seed
        .call(
            Method::PUT,
            &paths::workspace(seed.workspace),
            Some("demo"),
            Some(json!({ "name": ORG_NAME })),
        )
        .await?;
    let org = joined.workspace;
    let general = org
        .conversations
        .iter()
        .find(|conversation| conversation.is_default)
        .map(|conversation| conversation.id)
        .ok_or("the new organization has no default channel")?;

    for (username, display, role, ..) in PEOPLE {
        seed.add_person(
            username,
            display,
            org.members.iter().any(|m| m.username.as_str() == *username),
        )
        .await?;
        if *role != "member" {
            let id = seed.users[*username];
            seed.call::<Value>(
                Method::PUT,
                &paths::person_role(seed.workspace, id),
                Some("demo"),
                Some(json!({ "role": role })),
            )
            .await?;
        }
    }

    let mut channels: HashMap<&str, ConversationId> = HashMap::new();
    channels.insert("general", general);
    for (name, visibility, topic, members) in CHANNELS {
        let created: ConversationResponse = seed
            .call(
                Method::POST,
                &paths::channels(seed.workspace),
                Some("demo"),
                Some(json!({
                    "operation_id": op(&format!("channel/{name}")),
                    "name": ChannelName::parse(name).map_err(|e| e.to_string())?,
                    "visibility": visibility,
                    "topic": topic,
                    "description": null,
                })),
            )
            .await?;
        let id = created.conversation.id;
        channels.insert(name, id);
        if *visibility == "public" {
            for member in *members {
                seed.call::<Value>(
                    Method::POST,
                    &paths::conversation_action(id, "join"),
                    Some(member),
                    None,
                )
                .await?;
            }
        } else {
            let user_ids: Vec<UserId> = members.iter().map(|m| seed.users[*m]).collect();
            seed.call::<Value>(
                Method::POST,
                &paths::conversation_action(id, "members"),
                Some("demo"),
                Some(json!({ "user_ids": user_ids })),
            )
            .await?;
        }
    }

    for (username, _, _, status, emoji) in PEOPLE {
        seed.call::<Value>(
            Method::PUT,
            &paths::status(seed.workspace),
            Some(username),
            Some(json!({ "status": { "text": status, "emoji": emoji } })),
        )
        .await?;
    }

    let mut directory = MapDirectory::new();
    directory.insert("channel", MentionTarget::Channel);
    for (username, id) in &seed.users {
        directory.insert(username, MentionTarget::User { id: *id });
    }

    for (index, entry) in script().iter().enumerate() {
        let conversation = *channels
            .get(entry.channel)
            .ok_or_else(|| format!("unknown channel {}", entry.channel))?;
        let root = seed
            .send(
                entry.who,
                conversation,
                &format!("post/{index}"),
                entry.text,
                None,
                &directory,
            )
            .await?;
        for (reply_index, (who, text)) in entry.replies.iter().enumerate() {
            seed.send(
                who,
                conversation,
                &format!("post/{index}/reply/{reply_index}"),
                text,
                Some(root),
                &directory,
            )
            .await?;
        }
        for (who, emoji) in entry.reacts {
            seed.call::<Value>(
                Method::PUT,
                &paths::reactions(root),
                Some(who),
                Some(json!({ "emoji": emoji, "present": true })),
            )
            .await?;
        }
        if entry.save {
            seed.call::<Value>(
                Method::PUT,
                &paths::message_saved(root),
                Some("demo"),
                Some(json!({ "saved": true })),
            )
            .await?;
        }
    }

    for (index, (opener, others, lines)) in DMS.iter().enumerate() {
        let participants: Vec<UserId> = others.iter().map(|o| seed.users[*o]).collect();
        let opened: ConversationResponse = seed
            .call(
                Method::POST,
                &paths::open_conversation(seed.workspace),
                Some(opener),
                Some(json!({
                    "operation_id": op(&format!("dm/{index}")),
                    "participants": participants,
                })),
            )
            .await?;
        for (line, (who, text)) in lines.iter().enumerate() {
            seed.send(
                who,
                opened.conversation.id,
                &format!("dm/{index}/{line}"),
                text,
                None,
                &directory,
            )
            .await?;
        }
    }

    Ok(Summary {
        people: PEOPLE.len() + 1,
        channels: channels.len(),
        messages: seed.messages,
    })
}

/// A stable operation id for a label.
fn op(label: &str) -> OperationId {
    OperationId::from_uuid(Uuid::new_v5(&NAMESPACE, label.as_bytes()))
}

struct Seeder {
    http: reqwest::Client,
    base: String,
    /// Session tokens by username.
    tokens: HashMap<String, String>,
    users: HashMap<String, UserId>,
    workspace: WorkspaceId,
    messages: usize,
}

impl Seeder {
    async fn wait_until_healthy(&self) -> Result<(), String> {
        for _ in 0..20 {
            let ping = self
                .http
                .get(format!("{}{}", self.base, paths::HEALTH))
                .send()
                .await;
            if ping.is_ok_and(|response| response.status().is_success()) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(format!("no server answered at {}", self.base))
    }

    /// One request as `as_user` (or without a session). A failure carries the status and body.
    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        as_user: Option<&str>,
        body: Option<Value>,
    ) -> Result<T, String> {
        let mut request = self
            .http
            .request(method.clone(), format!("{}{path}", self.base));
        if let Some(user) = as_user {
            let token = self
                .tokens
                .get(user)
                .ok_or_else(|| format!("{user} is not signed in"))?;
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|e| format!("{method} {path}: {e}"))?;
        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!("{method} {path}: {status}: {text}"));
        }
        // Some actions answer with an empty body; those are read as `null`.
        serde_json::from_str(if text.is_empty() { "null" } else { &text })
            .map_err(|e| format!("{method} {path}: unreadable response: {e}"))
    }

    /// Signs in, or registers (with `invite`, if any) when the account does not exist yet.
    async fn sign_in(
        &mut self,
        username: &str,
        display: &str,
        invite: Option<InviteCode>,
    ) -> Result<(), String> {
        let name = Username::parse(username).map_err(|e| e.to_string())?;
        let login = self
            .http
            .post(format!("{}{}", self.base, paths::LOGIN))
            .json(&LoginRequest {
                username: name.clone(),
                password: Password::new(DEMO_PASSWORD),
            })
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let session: SessionResponse = if login.status().is_success() {
            login.json().await.map_err(|e| e.to_string())?
        } else {
            let response = self
                .http
                .post(format!("{}{}", self.base, paths::REGISTER))
                .json(&RegisterRequest {
                    username: name,
                    display_name: DisplayName::parse(display).map_err(|e| e.to_string())?,
                    password: Password::new(DEMO_PASSWORD),
                    invite_code: invite,
                })
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status();
            if !status.is_success() {
                let text = response.text().await.unwrap_or_default();
                return Err(format!("register {username}: {status}: {text}"));
            }
            response.json().await.map_err(|e| e.to_string())?
        };
        self.tokens
            .insert(username.to_owned(), session.token.expose().to_owned());
        self.users.insert(username.to_owned(), session.user.id);
        Ok(())
    }

    /// Makes `username` a member of the demo organization: registers with an invitation, or signs
    /// in and accepts one if the account exists but is not in yet.
    async fn add_person(
        &mut self,
        username: &str,
        display: &str,
        already_member: bool,
    ) -> Result<(), String> {
        if already_member {
            return self.sign_in(username, display, None).await;
        }
        let invite: CreatedInvitation = self
            .call(
                Method::POST,
                &paths::invitations(self.workspace),
                Some("demo"),
                Some(json!({ "expires_in_secs": null, "max_uses": 1 })),
            )
            .await?;
        self.sign_in(username, display, Some(invite.code.clone()))
            .await?;
        // A fresh registration used the code already; for an existing account this joins.
        let _: Value = self
            .call(
                Method::POST,
                paths::ACCEPT_INVITATION_ROUTE,
                Some(username),
                Some(json!({ "code": invite.code })),
            )
            .await
            .unwrap_or(Value::Null);
        Ok(())
    }

    async fn send(
        &mut self,
        who: &str,
        conversation: ConversationId,
        label: &str,
        text: &str,
        thread_root: Option<MessageId>,
        directory: &MapDirectory,
    ) -> Result<MessageId, String> {
        let body = SendMessageRequest {
            operation_id: op(label),
            document: MessageDocument::from_markdown_with(text, directory)
                .map_err(|e| e.to_string())?,
            thread_root,
            also_in_channel: false,
            attachment_ids: Vec::new(),
        };
        let sent: SendMessageResponse = self
            .call(
                Method::POST,
                &paths::messages(conversation),
                Some(who),
                Some(serde_json::to_value(&body).map_err(|e| e.to_string())?),
            )
            .await?;
        self.messages += 1;
        Ok(sent.message.id)
    }
}
