-- Profile pictures and email changes.

-- One picture per account: PNG, JPEG or WebP, at most 512 KiB, stored base64.
CREATE TABLE avatars (
    user_id      TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    content_type TEXT NOT NULL,
    data         TEXT NOT NULL,
    updated_at   BIGINT NOT NULL
);

-- A pending change of address: the link mailed to the new address (30 minutes, single use).
-- Only the SHA-256 of the token is kept.
CREATE TABLE email_changes (
    token_hash TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    new_email  TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL
);
CREATE INDEX email_changes_user ON email_changes(user_id);
