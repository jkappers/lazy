-- Invitations sent by email (llm-docs/DECISIONS.md, D52). Additive.

-- Who an invitation was emailed to, for the admin's list. It is not a check: whoever holds the
-- code can use it (the invitation is single-use). NULL for an invitation made as a link.
ALTER TABLE workspace_invitations ADD COLUMN invitee_email text;
