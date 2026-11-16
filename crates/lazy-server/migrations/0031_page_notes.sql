-- Notes on pages (D55, task 8.5): comments anchored to a quote, assigned to someone, with replies.
-- Additive: existing pages simply have no notes.

CREATE TABLE page_notes (
    id             uuid PRIMARY KEY,
    page_id        uuid        NOT NULL REFERENCES pages (id) ON DELETE CASCADE,
    author_id      uuid        NOT NULL REFERENCES users (id),
    -- Who the note is for. Defaults to the author.
    assignee_id    uuid        NOT NULL REFERENCES users (id),
    -- The words the note is about, and where they were when it was made. The page's text can
    -- change, so a view finds the quote again and trusts the range only while it still matches.
    quote          text        NOT NULL CHECK (char_length(quote) BETWEEN 1 AND 2000),
    range_from     integer     NOT NULL CHECK (range_from >= 0),
    range_to       integer     NOT NULL CHECK (range_to >= range_from),
    body           text        NOT NULL CHECK (char_length(body) BETWEEN 1 AND 5000),
    -- Fingerprint of the create request, so a retried create is recognized and a reused id is not.
    create_hash    bytea       NOT NULL,
    created_at     timestamptz NOT NULL,
    updated_at     timestamptz NOT NULL,
    completed_at   timestamptz,
    resolved_by_id uuid REFERENCES users (id),
    CHECK ((completed_at IS NULL) = (resolved_by_id IS NULL))
);

CREATE INDEX page_notes_by_page_idx ON page_notes (page_id, created_at, id);
-- What is assigned to a person, open ones first.
CREATE INDEX page_notes_by_assignee_idx ON page_notes (assignee_id, completed_at, created_at DESC);

CREATE TABLE page_note_replies (
    id          uuid PRIMARY KEY,
    note_id     uuid        NOT NULL REFERENCES page_notes (id) ON DELETE CASCADE,
    author_id   uuid        NOT NULL REFERENCES users (id),
    body        text        NOT NULL CHECK (char_length(body) BETWEEN 1 AND 5000),
    create_hash bytea       NOT NULL,
    created_at  timestamptz NOT NULL
);

CREATE INDEX page_note_replies_by_note_idx ON page_note_replies (note_id, created_at, id);
