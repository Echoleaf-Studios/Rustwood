CREATE TABLE invites (
    id TEXT PRIMARY KEY NOT NULL,
    domain_id TEXT NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
    email TEXT,
    note TEXT,
    quota_bytes INTEGER CHECK (quota_bytes IS NULL OR quota_bytes > 0),
    token_hash TEXT NOT NULL UNIQUE,
    token_prefix TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    used_at TEXT,
    revoked_at TEXT,
    used_by_email TEXT,
    created_by TEXT NOT NULL REFERENCES admins(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX invites_domain_id_idx ON invites(domain_id);
CREATE INDEX invites_expires_at_idx ON invites(expires_at);
CREATE INDEX invites_created_at_idx ON invites(created_at);
