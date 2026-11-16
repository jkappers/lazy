//! The addresses of the web client (D51): what the page shows, as a path under `/web/`.
//!
//! Pure: no DOM, so it is tested natively. `parse` never fails: a path it does not know is
//! [`Route::Home`], and the page shows its default. A feature adds a variant, one arm in `parse`
//! and `to_path`, and one arm where `app.rs` applies a route, as the wiki ([`Wiki`]) did.

use lazy_domain::{ConversationId, MessageId, PageId, SpaceId, WorkspaceId};

/// The path prefix the server serves the page under.
pub(crate) const BASE: &str = "/web";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    /// `/web/`: the default place (the person's last or first workspace).
    Home,
    /// `/web/w/{ws}`
    Workspace(WorkspaceId),
    /// `/web/w/{ws}/c/{conv}`
    Conversation(WorkspaceId, ConversationId),
    /// `/web/w/{ws}/c/{conv}/m/{msg}`: a message, scrolled to (a shared link).
    Message(WorkspaceId, ConversationId, MessageId),
    /// `/web/w/{ws}/c/{conv}/t/{root}`: a thread, open beside its conversation.
    Thread(WorkspaceId, ConversationId, MessageId),
    /// The wiki's places (D55, D56); see [`Wiki`].
    Wiki(WorkspaceId, Wiki),
}

/// What the wiki shows in place of a conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wiki {
    /// `/web/w/{ws}/wiki`, or `…/wiki/s/{space}` for one space's pages.
    Pages(Option<SpaceId>),
    /// `…/wiki/files`: the files on the pages.
    Files,
    /// `…/wiki/trash`
    Trash,
    /// `…/wiki/activity`: what happened to pages and spaces (admins and owners).
    Activity,
    /// `…/wiki/inbox`: the notes assigned to the person.
    Inbox,
    /// `…/wiki/spaces`
    Spaces,
    /// `…/wiki/spaces/{space}`: a space's settings and members.
    Space(SpaceId),
    /// `/web/w/{ws}/p/{page}`
    Page(PageId),
}

impl Wiki {
    fn parse(rest: &[&str]) -> Option<Wiki> {
        Some(match rest {
            ["wiki"] => Wiki::Pages(None),
            ["wiki", "s", space] => Wiki::Pages(Some(space.parse().ok()?)),
            ["wiki", "files"] => Wiki::Files,
            ["wiki", "trash"] => Wiki::Trash,
            ["wiki", "activity"] => Wiki::Activity,
            ["wiki", "inbox"] => Wiki::Inbox,
            ["wiki", "spaces"] => Wiki::Spaces,
            ["wiki", "spaces", space] => Wiki::Space(space.parse().ok()?),
            ["p", page] => Wiki::Page(page.parse().ok()?),
            _ => return None,
        })
    }

    fn path(self) -> String {
        match self {
            Wiki::Pages(None) => "wiki".to_owned(),
            Wiki::Pages(Some(space)) => format!("wiki/s/{space}"),
            Wiki::Files => "wiki/files".to_owned(),
            Wiki::Trash => "wiki/trash".to_owned(),
            Wiki::Activity => "wiki/activity".to_owned(),
            Wiki::Inbox => "wiki/inbox".to_owned(),
            Wiki::Spaces => "wiki/spaces".to_owned(),
            Wiki::Space(space) => format!("wiki/spaces/{space}"),
            Wiki::Page(page) => format!("p/{page}"),
        }
    }
}

impl Route {
    /// The route of a location's path (with or without the `/web` prefix).
    pub(crate) fn parse(path: &str) -> Route {
        let path = path.strip_prefix(BASE).unwrap_or(path);
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        Self::from_parts(&parts).unwrap_or(Route::Home)
    }

    fn from_parts(parts: &[&str]) -> Option<Route> {
        let ["w", ws, rest @ ..] = parts else {
            return None;
        };
        let ws: WorkspaceId = ws.parse().ok()?;
        match rest {
            [] => Some(Route::Workspace(ws)),
            ["c", conv] => Some(Route::Conversation(ws, conv.parse().ok()?)),
            ["c", conv, "m", msg] => {
                Some(Route::Message(ws, conv.parse().ok()?, msg.parse().ok()?))
            }
            ["c", conv, "t", root] => {
                Some(Route::Thread(ws, conv.parse().ok()?, root.parse().ok()?))
            }
            rest => Wiki::parse(rest).map(|wiki| Route::Wiki(ws, wiki)),
        }
    }

    /// The path, always starting with `/web/`.
    pub(crate) fn to_path(self) -> String {
        match self {
            Route::Home => format!("{BASE}/"),
            Route::Workspace(ws) => format!("{BASE}/w/{ws}"),
            Route::Conversation(ws, conv) => format!("{BASE}/w/{ws}/c/{conv}"),
            Route::Message(ws, conv, msg) => format!("{BASE}/w/{ws}/c/{conv}/m/{msg}"),
            Route::Thread(ws, conv, root) => format!("{BASE}/w/{ws}/c/{conv}/t/{root}"),
            Route::Wiki(ws, wiki) => format!("{BASE}/w/{ws}/{}", wiki.path()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> (WorkspaceId, ConversationId, MessageId) {
        (
            WorkspaceId::generate(),
            ConversationId::generate(),
            MessageId::generate(),
        )
    }

    #[test]
    fn every_route_round_trips() {
        let (ws, conv, msg) = ids();
        for route in [
            Route::Home,
            Route::Workspace(ws),
            Route::Conversation(ws, conv),
            Route::Message(ws, conv, msg),
            Route::Thread(ws, conv, msg),
            Route::Wiki(ws, Wiki::Pages(None)),
            Route::Wiki(ws, Wiki::Pages(Some(SpaceId::generate()))),
            Route::Wiki(ws, Wiki::Files),
            Route::Wiki(ws, Wiki::Trash),
            Route::Wiki(ws, Wiki::Activity),
            Route::Wiki(ws, Wiki::Inbox),
            Route::Wiki(ws, Wiki::Spaces),
            Route::Wiki(ws, Wiki::Space(SpaceId::generate())),
            Route::Wiki(ws, Wiki::Page(PageId::generate())),
        ] {
            assert_eq!(Route::parse(&route.to_path()), route);
        }
    }

    #[test]
    fn slashes_and_the_prefix_are_forgiving() {
        let (ws, conv, _) = ids();
        let want = Route::Conversation(ws, conv);
        assert_eq!(Route::parse(&format!("/web/w/{ws}/c/{conv}/")), want);
        assert_eq!(Route::parse(&format!("w/{ws}/c/{conv}")), want);
        assert_eq!(
            Route::parse(&format!("//web//w/{ws}//c/{conv}")),
            Route::Home
        );
    }

    #[test]
    fn what_is_not_a_route_is_home() {
        let (ws, conv, msg) = ids();
        for path in [
            "",
            "/",
            "/web",
            "/web/",
            "/web/w",
            "/web/w/not-an-id",
            "/web/x/1/2",
            &format!("/web/w/{ws}/c"),
            &format!("/web/w/{ws}/c/nope"),
            &format!("/web/w/{ws}/c/{conv}/m"),
            &format!("/web/w/{ws}/c/{conv}/m/nope"),
            &format!("/web/w/{ws}/c/{conv}/q/{msg}"),
            &format!("/web/w/{ws}/c/{conv}/m/{msg}/extra"),
            &format!("/web/w/{ws}/wiki/nope"),
            &format!("/web/w/{ws}/wiki/s/nope"),
            &format!("/web/w/{ws}/p"),
            &format!("/web/w/{ws}/p/{msg}/x"),
        ] {
            assert_eq!(Route::parse(path), Route::Home, "{path}");
        }
    }
}
