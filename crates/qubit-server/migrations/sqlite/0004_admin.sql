-- First-run setup, server administrators, email sign-in links and web-only sessions.

-- The server's administrators: whoever ran first-run setup, plus `qubit-server make-admin`.
ALTER TABLE users ADD COLUMN is_admin BIGINT NOT NULL DEFAULT 0;
-- On a server that's already in use, its first account is the administrator.
UPDATE users SET is_admin = 1 WHERE id = (SELECT id FROM users ORDER BY created_at, id LIMIT 1);

-- 'full' (master password or setup) or 'web' (email link: manage only, no keys, no SSH certs).
ALTER TABLE sessions ADD COLUMN scope TEXT NOT NULL DEFAULT 'full';

-- One-time email sign-in links (15 minutes, single use). Only the SHA-256 of the token is kept.
CREATE TABLE magic_links (
    token_hash TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    ip         TEXT
);
CREATE INDEX magic_links_user ON magic_links(user_id);
