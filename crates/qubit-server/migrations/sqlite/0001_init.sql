-- Qubit server schema v1 (SQLite). Binary values are stored as base64 text, times as Unix ms.

CREATE TABLE users (
    id                        TEXT PRIMARY KEY,
    email                     TEXT NOT NULL UNIQUE,
    name                      TEXT NOT NULL,
    kdf_salt                  TEXT NOT NULL,
    kdf_params                TEXT NOT NULL,
    auth_hash                 TEXT NOT NULL,
    recovery_auth_hash        TEXT NOT NULL,
    wrapped_user_key          TEXT NOT NULL,
    recovery_wrapped_user_key TEXT NOT NULL,
    public_keys               TEXT NOT NULL,
    encrypted_private_keys    TEXT NOT NULL,
    key_fingerprint           TEXT NOT NULL,
    totp_secret               TEXT,
    totp_pending              TEXT,
    totp_last_step            INTEGER NOT NULL DEFAULT 0,
    personal_vault_id         TEXT NOT NULL,
    created_at                INTEGER NOT NULL
);

CREATE TABLE sessions (
    token_hash TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    ip         TEXT,
    device     TEXT
);
CREATE INDEX sessions_user ON sessions(user_id);

CREATE TABLE orgs (
    id             TEXT PRIMARY KEY,
    name           TEXT NOT NULL,
    ca_private_key TEXT NOT NULL,
    ca_public_key  TEXT NOT NULL,
    created_by     TEXT NOT NULL,
    created_at     INTEGER NOT NULL
);

CREATE TABLE org_members (
    org_id    TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
    user_id   TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role      TEXT NOT NULL,
    status    TEXT NOT NULL,
    joined_at INTEGER NOT NULL,
    PRIMARY KEY (org_id, user_id)
);
CREATE INDEX org_members_user ON org_members(user_id);

CREATE TABLE vaults (
    id             TEXT PRIMARY KEY,
    org_id         TEXT REFERENCES orgs(id) ON DELETE CASCADE,
    owner_user_id  TEXT REFERENCES users(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    key_generation INTEGER NOT NULL,
    created_at     INTEGER NOT NULL
);
CREATE INDEX vaults_org ON vaults(org_id);

CREATE TABLE key_grants (
    vault_id       TEXT NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    user_id        TEXT NOT NULL,
    key_generation INTEGER NOT NULL,
    granted_by     TEXT NOT NULL,
    grant_json     TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    PRIMARY KEY (vault_id, user_id, key_generation)
);
CREATE INDEX key_grants_user ON key_grants(user_id);

CREATE TABLE items (
    id             TEXT PRIMARY KEY,
    vault_id       TEXT NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    kind           TEXT NOT NULL,
    revision       INTEGER NOT NULL,
    key_generation INTEGER NOT NULL,
    ciphertext     TEXT NOT NULL,
    deleted        INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    updated_by     TEXT NOT NULL,
    seq            INTEGER NOT NULL
);
CREATE INDEX items_vault_seq ON items(vault_id, seq);

CREATE TABLE counters (
    name  TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
INSERT INTO counters (name, value) VALUES ('item_seq', 0);

CREATE TABLE invites (
    id           TEXT PRIMARY KEY,
    org_id       TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
    email        TEXT NOT NULL,
    role         TEXT NOT NULL,
    token_hash   TEXT NOT NULL UNIQUE,
    token_sealed TEXT NOT NULL,
    created_by   TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    expires_at   INTEGER NOT NULL,
    accepted_by  TEXT,
    accepted_at  INTEGER,
    revoked      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX invites_org ON invites(org_id);

CREATE TABLE audit_events (
    id            TEXT PRIMARY KEY,
    org_id        TEXT,
    actor_user_id TEXT,
    actor_email   TEXT NOT NULL,
    action        TEXT NOT NULL,
    target        TEXT NOT NULL,
    ip            TEXT,
    at            INTEGER NOT NULL
);
CREATE INDEX audit_org_at ON audit_events(org_id, at);

CREATE TABLE access_policies (
    id            TEXT PRIMARY KEY,
    org_id        TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    roles         TEXT NOT NULL,
    principals    TEXT NOT NULL,
    host_patterns TEXT NOT NULL,
    max_ttl_secs  INTEGER NOT NULL,
    created_at    INTEGER NOT NULL
);
CREATE INDEX access_policies_org ON access_policies(org_id);
