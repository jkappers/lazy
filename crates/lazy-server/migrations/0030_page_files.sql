-- Files on pages (D42, task 8.6). Additive: existing attachments are untouched.
--
-- A file is on a message, waiting to be sent (no message), or, now, on a page. A page's file is not
-- waiting for anything, so it is not pending: it is kept for as long as its page is, and removed when
-- the page is removed for good or the file is deleted.
ALTER TABLE attachments ADD COLUMN page_id uuid REFERENCES pages (id) ON DELETE SET NULL;
ALTER TABLE attachments ADD CONSTRAINT attachments_page_xor_message CHECK (page_id IS NULL OR message_id IS NULL);

-- The files of a page, and the workspace's files library, newest first.
CREATE INDEX attachments_page_idx ON attachments (page_id, created_at DESC) WHERE page_id IS NOT NULL AND deleted_at IS NULL;
