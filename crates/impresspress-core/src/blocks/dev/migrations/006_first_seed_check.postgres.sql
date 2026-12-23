-- When a start of this instance first looked for a seed to import. See the
-- SQLite variant.
ALTER TABLE impresspress__dev__runtime_state
    ADD COLUMN IF NOT EXISTS first_seed_check_at TEXT;
