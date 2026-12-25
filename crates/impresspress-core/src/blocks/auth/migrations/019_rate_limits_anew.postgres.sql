-- Give the rate-limit counters a new table, with the columns of 008 and without
-- the index on `updated_at` that 011 created. Every count sets `updated_at`, so
-- it wrote the entry in the index as well as the counter: two rows on D1, where
-- it is one now.
--
-- It is a new table and not a deletion, because D1 counts one written row for
-- each old counter that is deleted, and none for a table that is dropped. A
-- counter is worth nothing once its window is over. A window that is open while
-- this runs starts anew, once.

DROP TABLE IF EXISTS wafer_run__auth__rate_limits;
CREATE TABLE wafer_run__auth__rate_limits (
    id           TEXT PRIMARY KEY,
    key          TEXT NOT NULL UNIQUE,
    count        BIGINT NOT NULL,
    window_start BIGINT NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL,
    updated_at   TIMESTAMPTZ NOT NULL
);
