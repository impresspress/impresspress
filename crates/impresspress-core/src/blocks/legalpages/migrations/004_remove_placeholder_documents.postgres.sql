-- Remove the published placeholder legal documents (PostgreSQL). Mirrors
-- 004_remove_placeholder_documents.sqlite.sql, which explains which rows and
-- why; the statement is the same.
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
