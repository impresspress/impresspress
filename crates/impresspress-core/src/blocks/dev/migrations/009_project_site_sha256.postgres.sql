-- The fingerprint of the site that went online last. See the SQLite variant.
ALTER TABLE impresspress__dev__project ADD COLUMN IF NOT EXISTS site_sha256 TEXT;
