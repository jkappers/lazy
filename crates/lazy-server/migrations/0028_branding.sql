-- Workspace branding (llm-docs/DECISIONS.md, D53). Additive.

-- The workspace's colors, corner radius, color scheme, and logo versions, as
-- `lazy_domain::branding::WorkspaceBranding`. '{}' is the built-in look: every field has a default.
ALTER TABLE workspaces ADD COLUMN branding jsonb NOT NULL DEFAULT '{}';

-- A workspace's logos: a square `mark` and a wide `wordmark`, each a PNG made from what an admin
-- uploaded (the original is not kept). As with `user_avatars`, `version` is the highest number the
-- logo has had and stays when the image is removed (`png` is then NULL), so a cached `?v=` URL can
-- never show an image other than the one it was cached for. The number a client uses is the one in
-- `workspaces.branding` (`mark_version`, `wordmark_version`).
CREATE TABLE workspace_logos (
    workspace_id uuid        NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind         text        NOT NULL CHECK (kind IN ('mark', 'wordmark')),
    version      integer     NOT NULL CHECK (version >= 1),
    png          bytea       CHECK (png IS NULL OR octet_length(png) > 0),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, kind)
);
