//! Files on pages (D55, task 8.6): adding a file to the open page, and the library of the files on
//! the workspace's pages.
//!
//! An upload names the id it makes, so a send whose outcome is unknown is sent again unchanged. What
//! the page then says about the file (a link or a picture) is the person's to write: the view puts
//! it at the caret once the server has the file.

use lazy_domain::{AttachmentId, PageId, WorkspaceId};
use lazy_protocol::{Attachment, ErrorCode, PageFileKind, PageFileList};

use super::*;
use crate::attachments::{FileSource, TransferError};
use crate::pages::{FilesView, NotesLoad, PageUpload, PageUploadState};

impl ClientCore {
    /// The files being added to the open page, in the order they were chosen.
    pub fn page_uploads(&self) -> &[PageUpload] {
        &self.pages.uploads
    }

    /// The library of files on the workspace's pages, while it is showing.
    pub fn page_files(&self) -> Option<&FilesView> {
        self.pages.library.as_ref()
    }

    // ----- Adding a file to the open page -----

    pub(super) fn attach_file(&mut self, name: String, source: FileSource, out: &mut Output) {
        if !self.ready() {
            return;
        }
        let Some(page) = self
            .pages
            .open
            .as_ref()
            .filter(|open| open.page.as_ref().is_some_and(|p| p.trashed_at.is_none()))
            .map(|open| open.id)
        else {
            return;
        };
        let attachment = AttachmentId::generate();
        self.pages.uploads.push(PageUpload {
            attachment,
            name: name.clone(),
            state: PageUploadState::Uploading,
        });
        let effect = Effect::UploadPageFile {
            page,
            attachment,
            name,
            source,
        };
        self.pages
            .upload_sends
            .insert(attachment, (effect.clone(), 0));
        out.effects.push(effect);
        out.changes.push(Change::PageUploadsChanged);
    }

    pub(super) fn page_file_uploaded(
        &mut self,
        page: PageId,
        attachment: AttachmentId,
        result: Result<Attachment, TransferError>,
        out: &mut Output,
    ) {
        let Some((effect, resends)) = self.pages.upload_sends.remove(&attachment) else {
            return;
        };
        // An answer for a page that is no longer open changes nothing.
        if self.pages.open.as_ref().is_none_or(|open| open.id != page) {
            return;
        }
        match result {
            Ok(done) => self.set_upload(attachment, PageUploadState::Done(done), out),
            Err(TransferError::Request(RequestError::Unknown(_))) if resends < MAX_RESENDS => {
                self.pages
                    .upload_sends
                    .insert(attachment, (effect.clone(), resends + 1));
                out.effects.push(effect);
            }
            Err(error) => {
                let text = match &error {
                    TransferError::Request(request) => request.message(),
                    TransferError::TooLarge { size } => format!(
                        "That file is {} MB; at most {} MB can be added.",
                        size.div_ceil(1_048_576),
                        lazy_domain::attachment::MAX_ATTACHMENT_BYTES / 1_048_576
                    ),
                    TransferError::Unreadable(why) => format!("The file could not be read. {why}"),
                    other => format!("The file could not be added ({}).", other.code()),
                };
                self.set_upload(attachment, PageUploadState::Failed(text), out);
            }
        }
    }

    fn set_upload(&mut self, attachment: AttachmentId, state: PageUploadState, out: &mut Output) {
        if let Some(upload) = self
            .pages
            .uploads
            .iter_mut()
            .find(|upload| upload.attachment == attachment)
        {
            upload.state = state;
            out.changes.push(Change::PageUploadsChanged);
        }
    }

    /// Forgets a finished or failed upload (its line is dismissed).
    pub(super) fn dismiss_page_upload(&mut self, attachment: AttachmentId, out: &mut Output) {
        let before = self.pages.uploads.len();
        self.pages.uploads.retain(|upload| {
            upload.attachment != attachment || upload.state == PageUploadState::Uploading
        });
        if self.pages.uploads.len() != before {
            out.changes.push(Change::PageUploadsChanged);
        }
    }

    /// Forgets the uploads of a page that closed. Sends still on their way are let go: whatever
    /// the server does with them is not shown.
    pub(super) fn end_uploads(&mut self, out: &mut Output) {
        if !self.pages.uploads.is_empty() || !self.pages.upload_sends.is_empty() {
            self.pages.uploads.clear();
            self.pages.upload_sends.clear();
            out.changes.push(Change::PageUploadsChanged);
        }
    }

    // ----- The library -----

    pub(super) fn open_files(&mut self, out: &mut Output) {
        if !self.ready() || self.pages.library.is_some() {
            return;
        }
        let Some(workspace) = self.active_workspace() else {
            return;
        };
        self.pages.library = Some(FilesView {
            workspace,
            query: String::new(),
            kind: PageFileKind::Any,
            load: NotesLoad::Loading,
            files: Vec::new(),
            error: None,
        });
        out.effects.push(Effect::LoadFiles {
            workspace,
            query: String::new(),
            kind: PageFileKind::Any,
        });
        out.changes.push(Change::FilesChanged);
    }

    pub(super) fn close_files(&mut self, out: &mut Output) {
        if self.pages.library.take().is_some() {
            out.changes.push(Change::FilesChanged);
        }
    }

    /// Looks for files by part of a name and by kind. The same search again asks for nothing.
    pub(super) fn search_files(&mut self, query: String, kind: PageFileKind, out: &mut Output) {
        let Some(view) = self.pages.library.as_mut() else {
            return;
        };
        let query = query.trim().to_owned();
        // The same search again asks for nothing, unless it failed (then it is a retry).
        if view.query == query && view.kind == kind && !matches!(view.load, NotesLoad::Failed(_)) {
            return;
        }
        view.query = query.clone();
        view.kind = kind;
        view.load = NotesLoad::Loading;
        view.error = None;
        let workspace = view.workspace;
        out.effects.push(Effect::LoadFiles {
            workspace,
            query,
            kind,
        });
        out.changes.push(Change::FilesChanged);
    }

    pub(super) fn files_loaded(
        &mut self,
        workspace: WorkspaceId,
        query: String,
        kind: PageFileKind,
        result: Result<PageFileList, RequestError>,
        out: &mut Output,
    ) {
        // An answer for a search that is no longer the one asked for is dropped.
        let Some(view) =
            self.pages.library.as_mut().filter(|view| {
                view.workspace == workspace && view.query == query && view.kind == kind
            })
        else {
            return;
        };
        match result {
            Ok(list) => {
                view.files = list.files;
                view.load = NotesLoad::Ready;
            }
            Err(error) => view.load = NotesLoad::Failed(error.message()),
        }
        out.changes.push(Change::FilesChanged);
    }

    pub(super) fn delete_page_file(&mut self, attachment: AttachmentId, out: &mut Output) {
        if !self.ready() {
            return;
        }
        if let Some(view) = self.pages.library.as_mut() {
            view.error = None;
        }
        out.effects.push(Effect::DeletePageFile { attachment });
    }

    pub(super) fn page_file_deleted(
        &mut self,
        attachment: AttachmentId,
        result: Result<(), RequestError>,
        out: &mut Output,
    ) {
        // Removing what is already gone is what was asked for.
        let gone = match &result {
            Ok(()) => true,
            Err(RequestError::Rejected(api)) => api.code == ErrorCode::NotFound,
            Err(RequestError::Unknown(_)) => false,
        };
        if let Some(view) = self.pages.library.as_mut() {
            if gone {
                view.files.retain(|file| file.attachment.id != attachment);
            } else if let Err(error) = result {
                view.error = Some(error.message());
            }
            out.changes.push(Change::FilesChanged);
        }
    }
}
