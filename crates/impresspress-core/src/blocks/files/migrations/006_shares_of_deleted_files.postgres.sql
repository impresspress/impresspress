-- Remove every share link whose file is gone, and index the shares by the
-- file they name. The reasoning lives beside the constant that embeds this
-- file, in `migrations/mod.rs`; a shipped migration is hash-addressed over
-- its whole text, so prose here cannot be corrected.

DELETE FROM impresspress__files__cloud_shares
    WHERE NOT EXISTS (
        SELECT 1 FROM impresspress__files__objects AS stored
        WHERE stored.bucket = impresspress__files__cloud_shares.bucket
          AND stored.key = impresspress__files__cloud_shares.key
          AND NOT CASE
                WHEN stored.created_at ~ '^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}'
                 AND impresspress__files__cloud_shares.created_at
                        ~ '^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}'
                THEN stored.created_at::timestamptz
                        > impresspress__files__cloud_shares.created_at::timestamptz
                ELSE FALSE
              END
    );

CREATE INDEX IF NOT EXISTS idx_cloud_shares_bucket_key
    ON impresspress__files__cloud_shares (bucket, key);
