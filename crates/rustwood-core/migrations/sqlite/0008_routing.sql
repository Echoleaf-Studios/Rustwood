ALTER TABLE domains ADD COLUMN catch_all_mailbox_id TEXT REFERENCES mailboxes(id) ON DELETE SET NULL;

CREATE TABLE aliases (
    id TEXT PRIMARY KEY NOT NULL,
    domain_id TEXT NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
    local_part TEXT NOT NULL COLLATE NOCASE,
    target_mailbox_id TEXT REFERENCES mailboxes(id) ON DELETE CASCADE,
    target_email TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    CHECK (target_mailbox_id IS NOT NULL OR target_email IS NOT NULL),
    UNIQUE (domain_id, local_part)
);

CREATE INDEX aliases_domain_id_idx ON aliases(domain_id);
CREATE INDEX aliases_target_mailbox_id_idx ON aliases(target_mailbox_id);

CREATE TABLE forwarding_rules (
    id TEXT PRIMARY KEY NOT NULL,
    mailbox_id TEXT NOT NULL REFERENCES mailboxes(id) ON DELETE CASCADE,
    target_email TEXT NOT NULL,
    keep_copy INTEGER NOT NULL DEFAULT 1 CHECK (keep_copy IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (mailbox_id, target_email)
);

CREATE INDEX forwarding_rules_mailbox_id_idx ON forwarding_rules(mailbox_id);
