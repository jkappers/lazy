-- What happened to pages (D42, task 8.8). Additive. A row outlives its page (purging a page keeps
-- the record that it was purged), so there is no foreign key to `pages`; rows go with their
-- workspace and are pruned after a year.
CREATE TABLE page_audit (
    id           bigserial   PRIMARY KEY,
    workspace_id uuid        NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    page_id      uuid        NOT NULL,
    -- The title when it happened, so a purged page can still be named.
    page_title   text        NOT NULL,
    actor_id     uuid        NOT NULL REFERENCES users (id),
    action       text        NOT NULL CHECK (action IN
        ('created', 'updated', 'moved', 'trashed', 'restored', 'purged',
         'version_restored', 'file_added', 'file_removed')),
    created_at   timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX page_audit_by_workspace_idx ON page_audit (workspace_id, id DESC);
CREATE INDEX page_audit_by_page_idx ON page_audit (page_id, id DESC);
