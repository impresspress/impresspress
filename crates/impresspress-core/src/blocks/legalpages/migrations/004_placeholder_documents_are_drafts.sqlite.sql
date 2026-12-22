-- The default legal documents are drafts, not published (SQLite / D1).
-- Mirrored to 004_placeholder_documents_are_drafts.postgres.sql.
--
-- 003 publishes its two documents, so every fresh install served "This is the
-- default privacy policy. Please update it in the admin panel." to visitors
-- as the site's policy. This file takes that text off the public pages: the
-- document becomes the draft the admin editor opens on, and the public page
-- says it has not been published yet. 003 itself cannot change (a database
-- refuses a build whose shipped file differs from the one it recorded), so a
-- fresh install runs both.
--
-- The text decides, not the row's id or author: an older release seeded the
-- same text under generated ids, and an admin who pressed Publish on it
-- without writing anything made a version of their own that is still the
-- placeholder. The second spelling of each text is the one with the seed's
-- final newline. A document with any other text is left as it is.
--
-- A draft is unnumbered and has no publication time, which is what `version`
-- and `published_at` become. `updated_at` stays, so a draft an admin has
-- written since is still the newest one, the one the editor shows.
UPDATE impresspress__legalpages__documents
    SET status = 'draft', version = 0, published_at = NULL
    WHERE status = 'published'
      AND ((doc_type = 'terms' AND content IN (
                'These are the default terms of service. Please update them in the admin panel.',
                'These are the default terms of service. Please update them in the admin panel.
'))
        OR (doc_type = 'privacy' AND content IN (
                'This is the default privacy policy. Please update it in the admin panel.',
                'This is the default privacy policy. Please update it in the admin panel.
')));
