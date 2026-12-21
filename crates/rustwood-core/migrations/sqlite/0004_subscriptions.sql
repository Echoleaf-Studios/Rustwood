CREATE TABLE subscriptions (
    mailbox_id TEXT NOT NULL REFERENCES mailboxes(id) ON DELETE CASCADE,
    folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    PRIMARY KEY (mailbox_id, folder_id)
);

CREATE INDEX subscriptions_folder_id_idx ON subscriptions(folder_id);

INSERT INTO subscriptions (mailbox_id, folder_id, created_at)
SELECT mailbox_id, id, created_at FROM folders;
