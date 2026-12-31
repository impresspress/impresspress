-- When whoever reads the messages has seen each. NULL while it is new, which
-- only one from the form is. Empty for one that never was new: it came from
-- another site, or was here before this column, when nobody kept whether it had
-- been read.
--
-- Mirrored to 002_messages_seen.postgres.sql.
ALTER TABLE impresspress__contact__messages ADD COLUMN seen_at TEXT DEFAULT '';
-- The new ones are counted, and marked up to the newest that was shown.
CREATE INDEX IF NOT EXISTS impresspress__contact__messages_seen_at_idx
    ON impresspress__contact__messages (seen_at, created_at);
