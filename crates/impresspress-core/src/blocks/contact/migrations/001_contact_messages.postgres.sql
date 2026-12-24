-- One row per message a visitor sent with the contact form. A row stays until
-- somebody deletes it.
--
-- `content_hash` (`MessageRequest::content_hash`) is what two posts of the same
-- message share: the same hash within a day is the same message sent again,
-- which is stored once.
--
-- Mirrored from 001_contact_messages.sqlite.sql.
CREATE TABLE IF NOT EXISTS impresspress__contact__messages (
    id           TEXT PRIMARY KEY,
    name         TEXT NOT NULL,
    email        TEXT NOT NULL,
    message      TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL
);
-- The list is read newest first.
CREATE INDEX IF NOT EXISTS impresspress__contact__messages_created_at_idx
    ON impresspress__contact__messages (created_at);
-- Each post looks for the same message among the last day's.
CREATE INDEX IF NOT EXISTS impresspress__contact__messages_content_hash_idx
    ON impresspress__contact__messages (content_hash);
