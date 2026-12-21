ALTER TABLE domains ADD COLUMN retention_trash_days INTEGER;
ALTER TABLE domains ADD COLUMN retention_spam_days INTEGER;
ALTER TABLE mailboxes ADD COLUMN retention_trash_days INTEGER;
ALTER TABLE mailboxes ADD COLUMN retention_spam_days INTEGER;
