-- Record on every share the id of the object row it was made for, and delete
-- the shares that have none. The reasoning lives beside the constant that
-- embeds this file, in `migrations/mod.rs`; a shipped migration is
-- hash-addressed over its whole text, so prose here cannot be corrected.

ALTER TABLE impresspress__files__cloud_shares
    ADD COLUMN IF NOT EXISTS object_id TEXT;

UPDATE impresspress__files__cloud_shares
    SET object_id = (
        SELECT stored.id FROM impresspress__files__objects AS stored
        WHERE stored.bucket = impresspress__files__cloud_shares.bucket
          AND stored.key = impresspress__files__cloud_shares.key
          AND CASE
                WHEN stored.created_at ~ '^[12][0-9]{3}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])T([01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](\.[0-9]+)?(Z|[-+](0[0-9]|1[0-4]):[0-5][0-9])$'
                 AND substr(stored.created_at, 6, 5) !~ '^((0[469]|11)-31|02-3)'
                 AND (substr(stored.created_at, 6, 5) <> '02-29'
                      OR substr(stored.created_at, 1, 4) ~ '^([0-9]{2}(0[48]|[2468][048]|[13579][26])|([2468][048]|[13579][26])00)$')
                 AND impresspress__files__cloud_shares.created_at ~ '^[12][0-9]{3}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])T([01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](\.[0-9]+)?(Z|[-+](0[0-9]|1[0-4]):[0-5][0-9])$'
                 AND substr(impresspress__files__cloud_shares.created_at, 6, 5) !~ '^((0[469]|11)-31|02-3)'
                 AND (substr(impresspress__files__cloud_shares.created_at, 6, 5) <> '02-29'
                      OR substr(impresspress__files__cloud_shares.created_at, 1, 4) ~ '^([0-9]{2}(0[48]|[2468][048]|[13579][26])|([2468][048]|[13579][26])00)$')
                THEN stored.created_at::timestamptz
                        <= impresspress__files__cloud_shares.created_at::timestamptz
                ELSE FALSE
              END
    );

DELETE FROM impresspress__files__cloud_shares WHERE object_id IS NULL;

CREATE INDEX IF NOT EXISTS idx_cloud_shares_object_id
    ON impresspress__files__cloud_shares (object_id);
