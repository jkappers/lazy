//! What the client shows of pages (D42): a channel's list and the one page that is open.

use lazy_domain::{OperationId, PageId};
use lazy_protocol::{Page, PageSummary};

/// A channel's pages, as last asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageListView {
    /// Most recently changed first. Empty until `loaded`.
    pub pages: Vec<PageSummary>,
    /// Whether the server has answered at least once.
    pub loaded: bool,
    /// Why the last request failed, in words for a person.
    pub error: Option<String>,
}

/// How far saving the open page has got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveState {
    /// Nothing is on its way. The page may still have unsaved edits (see
    /// [`OpenPage::has_unsaved`]).
    Idle,
    /// A save is on its way.
    Saving,
    /// The server refused the save, or could not be reached. The edits are kept; saving again
    /// sends them as a new save.
    Failed(String),
    /// Someone else changed the page first. The edits are kept; [`crate::Input::ReloadPage`]
    /// replaces them with the current page.
    Conflict,
}

/// Whether the open page has arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageLoad {
    Loading,
    Ready,
    Failed(String),
}

/// The page that is open, with the title and body as the person has edited them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPage {
    pub id: PageId,
    pub load: PageLoad,
    /// The page as the server last returned it. `None` until it arrives.
    pub page: Option<Page>,
    pub title: String,
    pub body: String,
    pub save: SaveState,
}

impl OpenPage {
    /// Whether the title or body differ from the server's copy.
    pub fn has_unsaved(&self) -> bool {
        self.page
            .as_ref()
            .is_some_and(|page| page.title != self.title || page.body != self.body)
    }
}

/// A save that is on its way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SaveInFlight {
    pub operation: OperationId,
    pub base_revision: u32,
    pub title: String,
    pub body: String,
    /// Times the same save was sent again after an unknown outcome.
    pub resends: u32,
}
