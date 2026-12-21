CREATE TABLE queue_messages (
    id TEXT PRIMARY KEY NOT NULL,
    mailbox_id TEXT REFERENCES mailboxes(id) ON DELETE SET NULL,
    sender TEXT NOT NULL,
    blob_path TEXT NOT NULL,
    size_bytes BIGINT NOT NULL CHECK (size_bytes >= 0),
    created_at TEXT NOT NULL
);

CREATE TABLE queue_recipients (
    id TEXT PRIMARY KEY NOT NULL,
    queue_message_id TEXT NOT NULL REFERENCES queue_messages(id) ON DELETE CASCADE,
    recipient TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'delivered', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at TEXT NOT NULL,
    last_error TEXT,
    delivered_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (queue_message_id, recipient)
);

CREATE INDEX queue_messages_created_at_idx ON queue_messages(created_at);
CREATE INDEX queue_recipients_due_idx ON queue_recipients(status, next_attempt_at);
CREATE INDEX queue_recipients_message_idx ON queue_recipients(queue_message_id);
