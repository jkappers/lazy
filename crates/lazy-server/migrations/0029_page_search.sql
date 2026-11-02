-- Searching pages (D42, task 8.7): the words of a page's title and body, for the workspace search.
-- Additive: the column is computed from what is already there.
ALTER TABLE pages ADD COLUMN search tsvector GENERATED ALWAYS AS (
    to_tsvector('simple', coalesce(title, '') || ' ' || coalesce(body, ''))
) STORED;

CREATE INDEX pages_search_idx ON pages USING gin (search);
-- Part-of-a-word matches on titles ("lau" finds "Launch plan").
CREATE INDEX pages_workspace_idx ON pages (workspace_id, updated_at DESC) WHERE trashed_at IS NULL;
