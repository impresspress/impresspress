-- Remove the published placeholder legal documents (SQLite / D1).
-- Mirrored to 004_remove_placeholder_documents.postgres.sql.
--
-- 003 publishes its two documents, so every fresh install served "This is the
-- default privacy policy. Please update it in the admin panel." to visitors
-- as the site's policy. Nobody wrote that text for the site, so it is not a
-- document the site has: this file deletes it. Where nothing else is stored,
-- the public page says the document has not been published yet and the admin
-- editor offers to write it. 003 itself cannot change (a database refuses a
-- build whose shipped file differs from the one it recorded), so a fresh
-- install runs both.
--
-- The rows are deleted rather than turned into drafts: the editor opens on a
-- type's newest draft, so a placeholder draft would come back there once the
-- admin's own text went live, one Publish away from replacing it.
--
-- The text decides, not the row's id or author: an older release seeded the
-- same text under generated ids, and an admin who pressed Publish on it
-- without writing anything made a version of their own that is still the
-- placeholder. The second spelling of each text is the one with the seed's
-- final newline. A document with any other text is left as it is, and so is
-- every draft and every archived version: those are not on the public page.
DELETE FROM impresspress__legalpages__documents
    WHERE status = 'published'
      AND ((doc_type = 'terms' AND content IN (
                'These are the default terms of service. Please update them in the admin panel.',
                'These are the default terms of service. Please update them in the admin panel.
'))
        OR (doc_type = 'privacy' AND content IN (
                'This is the default privacy policy. Please update it in the admin panel.',
                'This is the default privacy policy. Please update it in the admin panel.
')));
