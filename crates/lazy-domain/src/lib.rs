//! Typed identities, message documents, and the pure rules shared by Lazy's server and clients.
//!
//! Nothing here performs I/O or depends on a UI toolkit, so the same code runs on the server,
//! on every desktop client, and on future phone clients.

pub mod app;
pub mod attachment;
pub mod authz;
pub mod branding;
pub mod connector;
pub mod conversation;
pub mod document;
pub mod emoji;
pub mod fuzzy;
pub mod github;
pub mod ids;
pub mod markdown;
pub mod mention;
pub mod message;
pub mod names;
pub mod notice;
pub mod notification;
pub mod page;
pub mod page_markdown;
pub mod rich;
pub mod search;
pub mod space;
pub mod time_stamp;
pub mod workspace;

pub use authz::{
    ChannelAccess, ChannelVisibility, MAX_GROUP_MEMBERS, MAX_GROUPS_PER_WORKSPACE,
    MAX_WEBHOOK_BODY_BYTES, MAX_WEBHOOK_DELIVERIES_KEPT, MAX_WEBHOOKS_PER_CONVERSATION,
    WorkspaceRole,
};
pub use conversation::{ConversationFacts, ConversationKind, ParticipantError, ParticipantSet};
pub use document::{Block, DocumentError, Inline, Marks, MessageDocument};
pub use emoji::{MAX_CUSTOM_EMOJI, MAX_REACTION_KINDS, ReactionEmoji};
pub use ids::{
    AppCommandId, AppId, AttachmentId, ConnectorSubscriptionId, ConversationId, EmojiId, EventSeq,
    GithubSubscriptionId, GroupId, InvitationId, MessageId, OperationId, PageId, PageNoteId,
    PageNoteReplyId, PageVersionId, SpaceId, UserId, WebhookId, WorkspaceId,
};
pub use mention::{MapDirectory, MentionDirectory, MentionTarget, NoMentions};
pub use message::{MAX_THREAD_REPLIERS_LISTED, MessageFacts, Permalink};
pub use names::{
    ChannelName, DisplayName, EmojiName, GroupHandle, NameError, Username, WorkspaceName,
};
pub use notice::{DropInNotice, Notice};
pub use page::{NoteFacts, PageError, PageFacts};
pub use rich::{Button, ButtonStyle, RichBlock, RichContent, RichError};
pub use search::{FileKind, SearchError, SearchQuery};
pub use space::{SpaceError, SpaceFacts, SpaceKind, SpaceRole, SpaceVisibility};
pub use time_stamp::Timestamp;
