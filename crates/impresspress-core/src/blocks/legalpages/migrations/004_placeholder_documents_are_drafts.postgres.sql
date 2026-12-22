-- The default legal documents are drafts, not published (PostgreSQL). Mirrors
-- 004_placeholder_documents_are_drafts.sqlite.sql, which explains which rows
-- and why; the statement is the same.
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
