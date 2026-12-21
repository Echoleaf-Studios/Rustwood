CREATE TABLE folders (
    id TEXT PRIMARY KEY NOT NULL,
    mailbox_id TEXT NOT NULL REFERENCES mailboxes(id) ON DELETE CASCADE,
    parent_id TEXT REFERENCES folders(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    special_use TEXT,
    uid_validity BIGINT NOT NULL CHECK (uid_validity > 0),
    uid_next BIGINT NOT NULL DEFAULT 1 CHECK (uid_next > 0),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (mailbox_id, name)
);

CREATE INDEX folders_mailbox_id_idx ON folders(mailbox_id);
CREATE UNIQUE INDEX folders_special_use_idx
    ON folders(mailbox_id, special_use)
    WHERE special_use IS NOT NULL;

CREATE TABLE messages (
    id TEXT PRIMARY KEY NOT NULL,
    mailbox_id TEXT NOT NULL REFERENCES mailboxes(id) ON DELETE CASCADE,
    folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    uid BIGINT NOT NULL CHECK (uid > 0),
    blob_path TEXT NOT NULL,
    size_bytes BIGINT NOT NULL CHECK (size_bytes >= 0),
    internal_date TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (folder_id, uid)
);

CREATE INDEX messages_mailbox_id_idx ON messages(mailbox_id);

CREATE TABLE message_flags (
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    flag TEXT NOT NULL,
    PRIMARY KEY (message_id, flag)
);
