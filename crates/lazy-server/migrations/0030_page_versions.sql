-- Page history (D55, task 8.4). Additive: existing pages simply have no versions yet.

-- Who last changed a page's title or body, so a version can say who wrote what it holds. Pages
-- that exist already were last changed, as far as anyone knows, by their creator.
ALTER TABLE pages ADD COLUMN updated_by uuid REFERENCES users (id);
UPDATE pages SET updated_by = creator_id;
ALTER TABLE pages ALTER COLUMN updated_by SET NOT NULL;

-- Earlier states of a page. One is kept before an update when none was kept in the last five
-- minutes and the page differs from the latest one kept ('autosave'), and one is always kept
-- before a restore replaces the page ('pre_restore'). At most 100 are kept per page.
CREATE TABLE page_versions (
    id         uuid PRIMARY KEY,
    page_id    uuid        NOT NULL REFERENCES pages (id) ON DELETE CASCADE,
    -- Who wrote the title and body this version holds.
    user_id    uuid        NOT NULL REFERENCES users (id),
    title      text        NOT NULL,
    body       text        NOT NULL,
    -- The page's revision when this was its current state.
    revision   integer     NOT NULL CHECK (revision >= 1),
    reason     text        NOT NULL CHECK (reason IN ('autosave', 'pre_restore')),
    created_at timestamptz NOT NULL
);

CREATE INDEX page_versions_by_page_idx ON page_versions (page_id, created_at DESC, id DESC);
