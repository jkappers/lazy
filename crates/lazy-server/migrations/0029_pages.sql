-- Pages (D55): long-form markdown documents that live in one channel. Additive: existing
-- databases upgrade in place and simply have no pages.
CREATE TABLE pages (
    id                uuid PRIMARY KEY,
    workspace_id      uuid        NOT NULL REFERENCES workspaces (id),
    conversation_id   uuid        NOT NULL REFERENCES conversations (id),
    creator_id        uuid        NOT NULL REFERENCES users (id),
    title             text        NOT NULL CHECK (char_length(title) BETWEEN 1 AND 255),
    body              text        NOT NULL DEFAULT '' CHECK (char_length(body) <= 1000000),
    -- Starts at 1; rises by one with every change to the title or body. A save names the revision
    -- it started from, and a different current revision is `stale_revision`.
    revision          integer     NOT NULL DEFAULT 1 CHECK (revision >= 1),
    -- The operation of the latest update. A repeat of it (a save whose answer was lost) changes
    -- nothing. Saves of one page go out one at a time, so the latest is the one that can repeat.
    last_operation_id uuid,
    -- Fingerprint of the create request, so a retried create is recognized and a reused id is not.
    create_hash       bytea       NOT NULL,
    created_at        timestamptz NOT NULL,
    updated_at        timestamptz NOT NULL,
    trashed_at        timestamptz
);

-- A channel's pages, most recently changed first.
CREATE INDEX pages_by_conversation_idx ON pages (conversation_id, updated_at DESC, id DESC)
    WHERE trashed_at IS NULL;
-- A channel's trash, most recently trashed first; also what the 30-day purge scans.
CREATE INDEX pages_trash_idx ON pages (conversation_id, trashed_at DESC, id DESC)
    WHERE trashed_at IS NOT NULL;
