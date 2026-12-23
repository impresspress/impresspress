-- When a start of this instance first looked for a seed to import.
--
-- Written once, before anything is fetched, and never moved
-- (`seed::on_boot`). Until a seed is in, every later start looks again, and
-- an account created after this moment was made on this instance by someone
-- who uses it, so nothing is imported over it any more.
--
-- In the format of `wafer_run__auth__users.created_at`, which it is compared
-- with. NULL until a start has looked, which every instance older than this
-- column reads as, too.
ALTER TABLE impresspress__dev__runtime_state
    ADD COLUMN first_seed_check_at TEXT;
