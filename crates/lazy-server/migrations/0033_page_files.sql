-- Files on pages (D55, task 8.6). Additive: existing attachments are untouched.
--
-- A file is on a message, waiting to be sent (no message), or, now, on a page. A page's file is not
-- waiting for anything, so it is not pending: it is kept for as long as its page is, and removed when
-- the page is removed for good or the file is deleted.
--
-- A page lives in a space, not a channel (D56), so a page's file has no conversation: who may read
-- it follows the page's space. Every other file still has one.
ALTER TABLE attachments ADD COLUMN page_id uuid REFERENCES pages (id) ON DELETE SET NULL;
ALTER TABLE attachments ADD CONSTRAINT attachments_page_xor_message CHECK (page_id IS NULL OR message_id IS NULL);
ALTER TABLE attachments ALTER COLUMN conversation_id DROP NOT NULL;
-- A file without a conversation is a page's, or was one and is deleted (removing a page for good
-- marks its files deleted before the page goes, which then clears `page_id`).
ALTER TABLE attachments ADD CONSTRAINT attachments_has_a_home
    CHECK (conversation_id IS NOT NULL OR page_id IS NOT NULL OR deleted_at IS NOT NULL);

-- The files of a page, and the workspace's files library, newest first.
CREATE INDEX attachments_page_idx ON attachments (page_id, created_at DESC) WHERE page_id IS NOT NULL AND deleted_at IS NULL;
