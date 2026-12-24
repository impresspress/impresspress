-- Drop the index on `updated_at` that 011 created for removing old counters.
-- Every count sets `updated_at`, so it wrote the index's entry as well as the
-- counter: two rows on D1, where it is one now. Old counters are removed once
-- an hour (`repo::rate_limits::clean_up_if_due`), and that reads the table.
--
-- No `IF EXISTS`: 011 created the index on every database that reaches this
-- file. The 018 note in `migrations/mod.rs` says what happens on one that was
-- edited by hand.

DROP INDEX idx_auth_rate_limits_updated_at;
