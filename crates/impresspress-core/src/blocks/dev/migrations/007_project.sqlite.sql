-- The site that this workspace holds, and where it last went online from here.
--
-- `started_at` tells one site from another: a workspace that starts anew has
-- another, and an answer about the earlier one changes nothing. A workspace
-- from before this table began with the oldest version it still keeps.
--
-- `address`, `version` and `published_at` are as that site said them, and NULL
-- together until something went online. One row, never inserted by code.
CREATE TABLE impresspress__dev__project (
    singleton_id INTEGER PRIMARY KEY CHECK (singleton_id = 1),
    started_at   TEXT NOT NULL,
    address      TEXT,
    version      INTEGER,
    published_at TEXT,
    updated_at   TEXT
);

INSERT INTO impresspress__dev__project (singleton_id, started_at)
SELECT 1, COALESCE(MIN(created_at), strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
  FROM impresspress__dev__generations;
