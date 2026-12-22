-- Record on every share the id of the object row it was made for, and delete
-- the shares that have none. The reasoning lives beside the constant that
-- embeds this file, in `migrations/mod.rs`; a shipped migration is
-- hash-addressed over its whole text, so prose here cannot be corrected.

ALTER TABLE impresspress__files__cloud_shares ADD COLUMN object_id TEXT;

UPDATE impresspress__files__cloud_shares
    SET object_id = (
        SELECT stored.id FROM impresspress__files__objects AS stored
        WHERE stored.bucket = impresspress__files__cloud_shares.bucket
          AND stored.key = impresspress__files__cloud_shares.key
          AND COALESCE(
                julianday(stored.created_at)
                    > julianday(impresspress__files__cloud_shares.created_at),
                0
              ) = 0
    );

DELETE FROM impresspress__files__cloud_shares WHERE object_id IS NULL;

CREATE INDEX IF NOT EXISTS idx_cloud_shares_object_id
    ON impresspress__files__cloud_shares (object_id);
