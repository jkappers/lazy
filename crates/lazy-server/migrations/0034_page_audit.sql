-- What happened to pages and spaces (D55, D56, task 8.8). Additive. A row outlives its page or
-- space (purging a page keeps the record that it was purged), so there is no foreign key to
-- either; rows go with their workspace and are pruned after a year.
CREATE TABLE page_audit (
    id           bigserial   PRIMARY KEY,
    workspace_id uuid        NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    -- The space it happened in (for a page, its space at the time), and its name then.
    space_id     uuid        NOT NULL,
    space_name   text        NOT NULL,
    -- Set when it happened to a page; a space's own changes have none.
    page_id      uuid,
    -- The title when it happened, so a purged page can still be named.
    page_title   text,
    actor_id     uuid        NOT NULL REFERENCES users (id),
    action       text        NOT NULL CHECK (action IN
        ('created', 'updated', 'moved', 'trashed', 'restored', 'purged',
         'version_restored', 'file_added', 'file_removed',
         'space_created', 'space_updated', 'space_member_set', 'space_deleted')),
    created_at   timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK ((page_id IS NULL) = (page_title IS NULL)),
    CHECK ((page_id IS NULL) = (action LIKE 'space\_%'))
);
CREATE INDEX page_audit_by_workspace_idx ON page_audit (workspace_id, id DESC);
CREATE INDEX page_audit_by_page_idx ON page_audit (page_id, id DESC) WHERE page_id IS NOT NULL;
