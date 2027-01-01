-- The site that this workspace holds, and where it last went online from here.
-- See the SQLite variant.
CREATE TABLE impresspress__dev__project (
    singleton_id INTEGER PRIMARY KEY CHECK (singleton_id = 1),
    started_at   TEXT NOT NULL,
    address      TEXT,
    version      BIGINT,
    published_at TEXT,
    updated_at   TEXT
);

INSERT INTO impresspress__dev__project (singleton_id, started_at)
SELECT 1, COALESCE(MIN(created_at), to_char(now() AT TIME ZONE 'utc', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'))
  FROM impresspress__dev__generations;
