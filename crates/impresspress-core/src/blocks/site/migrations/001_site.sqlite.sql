-- The site that is online, its earlier versions, and the key of its owner.
--
-- A version is a list of files. The one with the highest number is live, so
-- one inserted row publishes a site, whole or not at all.
--
-- Mirrored to 001_site.postgres.sql.
CREATE TABLE IF NOT EXISTS impresspress__site__versions (
    id          TEXT PRIMARY KEY,
    -- One higher than the version before.
    number      INTEGER NOT NULL UNIQUE,
    -- The version that undoing this one brings back. 0 is none.
    back_to     INTEGER NOT NULL,
    -- JSON, in path order: a list of path, sha256 and size.
    files       TEXT NOT NULL,
    file_count  INTEGER NOT NULL,
    total_bytes INTEGER NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);
-- What the file store holds, so that nobody has to list it or ask it.
CREATE TABLE IF NOT EXISTS impresspress__site__files (
    -- The SHA-256 of the content, which is also its name in the store.
    id         TEXT PRIMARY KEY,
    size       INTEGER NOT NULL,
    -- When the content was last written to the store. Empty before that, and
    -- once it was found damaged or gone.
    stored_at  TEXT NOT NULL,
    -- When somebody last asked for it in a site to publish.
    wanted_at  TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS impresspress__site__files_wanted_at_idx
    ON impresspress__site__files (wanted_at);
-- The key with the highest number is the site's key.
CREATE TABLE IF NOT EXISTS impresspress__site__keys (
    id         TEXT PRIMARY KEY,
    number     INTEGER NOT NULL UNIQUE,
    key_hash   TEXT NOT NULL,
    -- The one-time code the key was made with. A code that is here is used,
    -- so rows stay.
    code_hash  TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS impresspress__site__keys_code_hash_idx
    ON impresspress__site__keys (code_hash);
-- A session is open while its key is the site's key and it has not expired.
CREATE TABLE IF NOT EXISTS impresspress__site__sessions (
    id         TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    key_number INTEGER NOT NULL,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
