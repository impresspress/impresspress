-- The fingerprint of the site that went online last, so that a change which is
-- not online yet is told from one that is. NULL until something went online, and
-- for what went online before this column was there.
ALTER TABLE impresspress__dev__project ADD COLUMN site_sha256 TEXT;
