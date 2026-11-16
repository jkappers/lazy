-- Pages (D55) in spaces (D56): long-form markdown documents. Additive: existing databases upgrade
-- in place and simply have no spaces or pages.

-- Where pages live. A shared space (no owner) has a visibility and members with roles; a personal
-- space belongs to one person, is always private, and has no members. Who may do what is
-- `lazy_domain::SpaceFacts`.
CREATE TABLE spaces (
    id           uuid PRIMARY KEY,
    workspace_id uuid        NOT NULL REFERENCES workspaces (id),
    name         text        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 255),
    visibility   text        NOT NULL CHECK (visibility IN ('open', 'visible', 'private')),
    -- Set for a personal space: whose it is.
    owner_id     uuid REFERENCES users (id),
    created_by   uuid        NOT NULL REFERENCES users (id),
    -- Fingerprint of the create request of a shared space, so a retried create is recognized and
    -- a reused id is not. A personal space is made by the server and has none.
    create_hash  bytea,
    created_at   timestamptz NOT NULL,
    updated_at   timestamptz NOT NULL,
    CHECK (owner_id IS NULL OR visibility = 'private'),
    CHECK ((owner_id IS NULL) = (create_hash IS NOT NULL))
);

-- One personal space per person per workspace.
CREATE UNIQUE INDEX spaces_personal_idx ON spaces (workspace_id, owner_id) WHERE owner_id IS NOT NULL;
CREATE INDEX spaces_by_workspace_idx ON spaces (workspace_id, lower(name), id);

-- The members of a shared space and their roles. A shared space keeps at least one manager (the
-- server checks it under the space's row lock).
CREATE TABLE space_members (
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id),
    role       text        NOT NULL CHECK (role IN ('manager', 'editor', 'viewer')),
    created_at timestamptz NOT NULL,
    PRIMARY KEY (space_id, user_id)
);

CREATE INDEX space_members_by_user_idx ON space_members (user_id, space_id);

CREATE TABLE pages (
    id                uuid PRIMARY KEY,
    workspace_id      uuid        NOT NULL REFERENCES workspaces (id),
    -- A space with pages, trashed ones included, cannot be deleted, so no cascade.
    space_id          uuid        NOT NULL REFERENCES spaces (id),
    creator_id        uuid        NOT NULL REFERENCES users (id),
    title             text        NOT NULL CHECK (char_length(title) BETWEEN 1 AND 255),
    body              text        NOT NULL DEFAULT '' CHECK (char_length(body) <= 1000000),
    -- Starts at 1; rises by one with every change to the title, body, or space. A save names the
    -- revision it started from, and a different current revision is `stale_revision`.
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

-- A space's pages, most recently changed first.
CREATE INDEX pages_by_space_idx ON pages (space_id, updated_at DESC, id DESC)
    WHERE trashed_at IS NULL;
-- The workspace's trash, most recently trashed first; also what the 30-day purge scans.
CREATE INDEX pages_trash_idx ON pages (workspace_id, trashed_at DESC, id DESC)
    WHERE trashed_at IS NOT NULL;
-- Whether a space has any pages at all (deleting it needs none).
CREATE INDEX pages_space_any_idx ON pages (space_id);
