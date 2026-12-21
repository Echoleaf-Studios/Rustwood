ALTER TABLE mailboxes ADD COLUMN last_login_at TEXT;

CREATE TABLE metrics_hourly (
    bucket TEXT NOT NULL,
    name TEXT NOT NULL,
    value BIGINT NOT NULL CHECK (value >= 0),
    PRIMARY KEY (bucket, name)
);
