//! Publish/archive business logic for the legalpages block.
//!
//! Plain async functions — no HTTP awareness (mirrors the messages block's
//! service layering), and no database awareness either: every statement runs
//! in `repo::documents`. Both publish surfaces route through
//! [`publish_document`]:
//!
//! - the JSON API handler (`PATCH /b/legalpages/api/documents/{id}/publish`)
//! - the admin-UI editor handler (`POST /b/legalpages/admin/publish`)
//!
//! so version numbering and archiving exist exactly once. They are also the
//! *only* way a document's `status` or `version` changes: the repo writes both
//! from one function, [`documents::publish`], and this file is its sole
//! caller.
//!
//! What a draft is, kept by every write here: **a draft holds a difference
//! from the live text**. A text the live version already shows
//! ([`already_shows`]) is neither saved as a draft nor published, and a draft
//! found to show it is removed. A type with nothing live has nothing to
//! differ from, so its drafts all stand.

use wafer_run::{context::Context, WaferError};

use super::{
    contracts::{DocumentStatus, DocumentType, SaveOutcome},
    repo::documents::{self, DocumentRow, NewDraft, PublishOutcome, PublishSource},
};

/// Inputs for [`publish_document`]. There is no version: the server numbers
/// every publish, one past the highest version of the type.
pub(super) struct PublishRequest<'a> {
    /// Which document this publishes: the type a new row is created as, and
    /// the type an existing `doc_id` must be.
    pub doc_type: DocumentType,
    /// Existing document to publish; empty string = create a new one, as is
    /// an id whose row is gone when the request brings the whole text.
    pub doc_id: &'a str,
    /// New title from the editor; `None` keeps the stored value
    /// (JSON API publish path).
    pub title: Option<&'a str>,
    /// New content from the editor; `None` keeps the stored value.
    pub content: Option<&'a str>,
    /// Recorded as `created_by` when a new row is created.
    pub created_by: &'a str,
}

/// Outcome of a successful [`publish_document`] call.
pub(super) struct Published {
    /// The published document as stored.
    pub row: DocumentRow,
    /// The version it was published as.
    pub version: i64,
}

/// The part of a document that was blank in a text the block refuses to store.
/// The public page is a heading and a body, so a version missing either is not
/// a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlankField {
    Title,
    Content,
}

impl BlankField {
    /// The refusal, as the editor shows it at the field.
    pub(super) const fn message(self) -> &'static str {
        match self {
            Self::Title => "Enter a title",
            Self::Content => "Enter the content",
        }
    }

    /// The error's `code`: how a client tells which field was refused.
    pub(super) const fn code(self) -> &'static str {
        match self {
            Self::Title => "legalpages.title_required",
            Self::Content => "legalpages.content_required",
        }
    }
}

/// The rule every stored text meets: neither the title nor the content is
/// blank once trimmed.
fn require_text(title: &str, content: &str) -> Result<(), BlankField> {
    if title.trim().is_empty() {
        return Err(BlankField::Title);
    }
    if content.trim().is_empty() {
        return Err(BlankField::Content);
    }
    Ok(())
}

/// Whether `live` already shows this title and content.
///
/// Compared as the page renders them rather than byte for byte: a text that
/// went through the editor's form comes back with its line endings
/// normalised and its first newline dropped, which is not an edit.
fn already_shows(live: &DocumentRow, title: &str, content: &str) -> bool {
    fn lines(text: &str) -> std::str::Lines<'_> {
        text.trim_start_matches(['\r', '\n']).trim_end().lines()
    }
    live.title.trim() == title.trim() && lines(&live.content).eq(lines(content))
}

/// What a save did. Each variant holds the row the text is in afterwards.
#[derive(Debug)]
pub(super) enum Saved {
    /// The draft now holding the text.
    Draft(DocumentRow),
    /// The live version, which already shows the text. Nothing was written.
    Unchanged(DocumentRow),
    /// The live version, which already shows the text; the draft that was
    /// saved over held nothing else and is removed.
    DraftRemoved(DocumentRow),
}

impl Saved {
    /// The row that holds the text.
    pub(super) const fn row(&self) -> &DocumentRow {
        match self {
            Self::Draft(row) | Self::Unchanged(row) | Self::DraftRemoved(row) => row,
        }
    }

    pub(super) const fn outcome(&self) -> SaveOutcome {
        match self {
            Self::Draft(_) => SaveOutcome::DraftSaved,
            Self::Unchanged(_) => SaveOutcome::Unchanged,
            Self::DraftRemoved(_) => SaveOutcome::DraftRemoved,
        }
    }

    /// The sentence the editor shows.
    pub(super) fn message(&self) -> String {
        match self {
            Self::Draft(_) => "Draft saved".to_string(),
            Self::Unchanged(live) => format!(
                "No changes to save: this is the text live as v{}.",
                live.version
            ),
            Self::DraftRemoved(live) => format!(
                "This is the text already live as v{}, so the draft was removed.",
                live.version
            ),
        }
    }
}

/// Why a save was refused or failed.
#[derive(Debug)]
pub(super) enum SaveError {
    /// The text has a blank title or content.
    Blank(BlankField),
    /// A database failure.
    Db(WaferError),
}

impl From<BlankField> for SaveError {
    fn from(field: BlankField) -> Self {
        Self::Blank(field)
    }
}

impl From<WaferError> for SaveError {
    fn from(e: WaferError) -> Self {
        Self::Db(e)
    }
}

/// Why a publish did not happen.
#[derive(Debug)]
pub(super) enum PublishError {
    /// The text to publish has a blank title or content.
    Blank(BlankField),
    /// `doc_id` names no document (any more), and the request does not bring
    /// the text to publish instead.
    Removed,
    /// `doc_id` is a document of another type than the request's.
    WrongType,
    /// The draft was published by someone else between the read and the
    /// write; reloading shows what is live now.
    AlreadyPublished,
    /// The text to publish is the text `live` already shows, so the publish
    /// would only renumber it.
    AlreadyLive {
        live: Box<DocumentRow>,
        /// The document named was a draft, which this removed.
        draft_removed: bool,
        /// The type's newest remaining draft: what a request naming the live
        /// version usually meant to publish.
        draft: Option<String>,
    },
    /// The number kept being taken by concurrent publishes
    /// ([`PUBLISH_ATTEMPTS`] times in a row).
    Contended,
    /// A database failure.
    Db(WaferError),
}

impl From<BlankField> for PublishError {
    fn from(field: BlankField) -> Self {
        Self::Blank(field)
    }
}

impl From<WaferError> for PublishError {
    fn from(e: WaferError) -> Self {
        Self::Db(e)
    }
}

/// The live version of `doc_type`, when it already shows this text.
async fn live_showing(
    ctx: &dyn Context,
    doc_type: DocumentType,
    title: &str,
    content: &str,
) -> Result<Option<DocumentRow>, WaferError> {
    Ok(documents::find_published(ctx, doc_type)
        .await?
        .filter(|live| already_shows(live, title, content)))
}

/// Remove `draft`, which shows the live text and so holds nothing: `true` when
/// this removed it, `false` when it is no longer that draft.
///
/// For a publish whose answer is already settled, so it cannot fail one: a
/// draft the database would not remove is logged and left, and the next save
/// or publish of it removes it.
async fn clear_empty_draft(ctx: &dyn Context, draft: &DocumentRow) -> bool {
    match documents::delete_draft(ctx, draft).await {
        Ok(removed) => removed,
        Err(e) => {
            tracing::warn!(
                doc_type = ?draft.doc_type,
                draft_id = %draft.id,
                error = %e,
                "a legal-page draft that shows the live text was not removed"
            );
            false
        }
    }
}

/// The newest draft of `live`'s type that differs from it. Newer drafts that
/// show the live text are removed on the way: they hold nothing, and the
/// editor would open one instead of the draft behind it.
///
/// Like [`clear_empty_draft`], for an answer already settled: a failed read is
/// logged and answered as no draft.
async fn newest_difference(ctx: &dyn Context, live: &DocumentRow) -> Option<DocumentRow> {
    loop {
        let draft = match documents::find_latest_draft(ctx, live.doc_type).await {
            Ok(draft) => draft?,
            Err(e) => {
                tracing::warn!(
                    doc_type = ?live.doc_type,
                    live_id = %live.id,
                    error = %e,
                    "the legal-page drafts behind a publish could not be read"
                );
                return None;
            }
        };
        if !already_shows(live, &draft.title, &draft.content) {
            return Some(draft);
        }
        if !clear_empty_draft(ctx, &draft).await {
            // Changed since it was read, or not removable now.
            return None;
        }
    }
}

/// Save a text that belongs to no row yet: the one way either create surface
/// (the editor's first Save, `POST /b/legalpages/api/documents`) starts a
/// document. A text the live version already shows starts none.
pub(super) async fn create_draft(ctx: &dyn Context, new: NewDraft<'_>) -> Result<Saved, SaveError> {
    require_text(new.title, new.content)?;
    if let Some(live) = live_showing(ctx, new.doc_type, new.title, new.content).await? {
        return Ok(Saved::Unchanged(live));
    }
    Ok(Saved::Draft(documents::insert_draft(ctx, new).await?))
}

/// Apply an edit to `row`, the one rule for both edit surfaces (the editor's
/// Save and `PATCH /b/legalpages/api/documents/{id}`): a draft is edited in
/// place; a published or archived version is never changed — the edit is
/// saved as a new draft of the same type, starting from that version's text
/// (a `None` field keeps it). An edit that would leave the title or the
/// content blank is refused.
///
/// An edit that arrives at the live text leaves no draft: a draft edited back
/// to it is removed, and a version whose text is the live one gets none.
///
/// A draft that another publish took between the caller's read and this
/// write is, by then, a published version, so the same rule applies to it:
/// it is not removed, and an edit that differs from what is live now lands in
/// a new draft rather than being lost.
pub(super) async fn edit_text(
    ctx: &dyn Context,
    row: &DocumentRow,
    title: Option<&str>,
    content: Option<&str>,
    created_by: &str,
) -> Result<Saved, SaveError> {
    let new_title = title.unwrap_or(&row.title);
    let new_content = content.unwrap_or(&row.content);
    require_text(new_title, new_content)?;
    if row.status == DocumentStatus::Draft {
        match live_showing(ctx, row.doc_type, new_title, new_content).await? {
            Some(live) => {
                if documents::delete_draft(ctx, row).await? {
                    return Ok(Saved::DraftRemoved(live));
                }
            }
            None => {
                if let Some(draft) =
                    documents::update_draft_text(ctx, &row.id, title, content).await?
                {
                    return Ok(Saved::Draft(draft));
                }
            }
        }
    }
    create_draft(
        ctx,
        NewDraft {
            doc_type: row.doc_type,
            title: new_title,
            content: new_content,
            created_by,
        },
    )
    .await
}

/// How many times a publish reads the next version and tries to take it
/// before reporting the clash. Each retry means another publish of the same
/// type committed in between, so a few cover any realistic contention.
const PUBLISH_ATTEMPTS: usize = 5;

/// Publish a document as the next version of its type and archive the
/// version it replaces.
///
/// A draft is published in place. Anything else — no `doc_id` (a type's
/// first version), or an archived row — is published as a new row carrying
/// that row's text (or the request's), so a published version is never
/// rewritten: the version it replaces stays, archived, as it was.
///
/// Two texts are never published: one with a blank title or content
/// ([`PublishError::Blank`]), and the one already live
/// ([`PublishError::AlreadyLive`]), which would only be renumbered. A draft
/// refused for that is removed, so the refusal leaves nothing to publish; so
/// is a draft a successful publish leaves showing the new live text.
///
/// The number is `latest_version + 1`, taken by the write itself
/// ([`documents::publish`]); when a concurrent publish took it first, this
/// reads the next number and tries again.
///
/// Once the new version is live the answer is [`Published`]: the drafts it
/// leaves behind are cleared as far as the database allows
/// ([`clear_empty_draft`]).
pub(super) async fn publish_document(
    ctx: &dyn Context,
    req: PublishRequest<'_>,
) -> Result<Published, PublishError> {
    publish_numbered(ctx, req, None).await
}

/// [`publish_document`], with the first attempt's number given rather than
/// read when `first_number` is `Some` — the seam a test uses to stand in for
/// a concurrent publish having taken the number between the read and the
/// write. Every later attempt reads.
async fn publish_numbered(
    ctx: &dyn Context,
    req: PublishRequest<'_>,
    first_number: Option<i64>,
) -> Result<Published, PublishError> {
    let mut named = named_row(ctx, &req).await?;
    let mut first_number = first_number;
    loop {
        if let Some(published) =
            publish_named(ctx, &req, named.as_ref(), first_number.take()).await?
        {
            return Ok(published);
        }
        // The draft named was no longer one when the write ran. With no draft
        // named there is nothing to lose, so a second round is the last.
        named = named_row(ctx, &req).await?;
        if named.is_some() {
            return Err(PublishError::AlreadyPublished);
        }
    }
}

/// Publish `req` over `named`, the row it names as [`named_row`] read it.
/// `None`, having published nothing, when that row was a draft and is not one
/// any more.
async fn publish_named(
    ctx: &dyn Context,
    req: &PublishRequest<'_>,
    named: Option<&DocumentRow>,
    first_number: Option<i64>,
) -> Result<Option<Published>, PublishError> {
    let stored = named.map_or(("", ""), |row| (row.title.as_str(), row.content.as_str()));
    let title = req.title.unwrap_or(stored.0);
    let content = req.content.unwrap_or(stored.1);
    require_text(title, content)?;
    let draft = named.filter(|row| row.status == DocumentStatus::Draft);
    if let Some(live) = live_showing(ctx, req.doc_type, title, content).await? {
        let draft_removed = match draft {
            Some(draft) => clear_empty_draft(ctx, draft).await,
            None => false,
        };
        let draft = newest_difference(ctx, &live).await.map(|draft| draft.id);
        return Err(PublishError::AlreadyLive {
            live: Box::new(live),
            draft_removed,
            draft,
        });
    }

    let mut next = first_number;
    for _ in 0..PUBLISH_ATTEMPTS {
        let version = match next.take() {
            Some(number) => number,
            None => documents::latest_version(ctx, req.doc_type).await? + 1,
        };
        let source = match draft {
            Some(draft) => PublishSource::Draft {
                id: &draft.id,
                title: req.title,
                content: req.content,
            },
            None => PublishSource::New {
                title,
                content,
                created_by: req.created_by,
            },
        };
        match documents::publish(ctx, req.doc_type, version, source).await? {
            PublishOutcome::Published(row) => {
                // The new version is live, so the answer is settled.
                newest_difference(ctx, &row).await;
                return Ok(Some(Published { row, version }));
            }
            PublishOutcome::NotADraft => return Ok(None),
            PublishOutcome::NumberTaken => continue,
        }
    }
    Err(PublishError::Contended)
}

/// The document a publish names, as stored now. `None` publishes the
/// request's text as a new row: the request names no document, or names one
/// that is gone (a draft goes when its text arrives back at the live one) and
/// brings the whole text, so nothing of the row is needed. Gone without that
/// is [`PublishError::Removed`], whichever moment of the publish it went.
async fn named_row(
    ctx: &dyn Context,
    req: &PublishRequest<'_>,
) -> Result<Option<DocumentRow>, PublishError> {
    if req.doc_id.is_empty() {
        return Ok(None);
    }
    match documents::get(ctx, req.doc_id).await? {
        Some(row) if row.doc_type != req.doc_type => Err(PublishError::WrongType),
        Some(row) => Ok(Some(row)),
        None if req.title.is_some() && req.content.is_some() => Ok(None),
        None => Err(PublishError::Removed),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{seed_doc, stored, test_ctx},
        *,
    };

    #[tokio::test]
    async fn publish_existing_doc_auto_increments_and_archives_previous() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Old Terms",
            DocumentStatus::Published,
            3,
        )
        .await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Terms,
            "New Terms",
            DocumentStatus::Draft,
            1,
        )
        .await;

        let published = publish_document(
            &ctx,
            PublishRequest {
                doc_type: DocumentType::Terms,
                doc_id: &draft.id,
                title: None,
                content: None,
                created_by: "admin_1",
            },
        )
        .await
        .expect("publish draft");

        // Auto-increment past the highest existing version (3 → 4).
        assert_eq!(published.version, 4);
        assert_eq!(published.row.id, draft.id);

        // The just-published doc must NOT be archived (except_id guard) and
        // keeps its stored title (JSON publish path passes None).
        let now_live = stored(&ctx, &draft.id).await;
        assert_eq!(now_live.status, DocumentStatus::Published);
        assert_eq!(now_live.version, 4);
        assert_eq!(now_live.title, "New Terms");
        assert!(now_live.published_at.is_some());

        // The previously published sibling is archived.
        assert_eq!(
            stored(&ctx, &live.id).await.status,
            DocumentStatus::Archived
        );
    }

    #[tokio::test]
    async fn publish_new_doc_creates_published_and_archives_previous() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Privacy,
            "Old Policy",
            DocumentStatus::Published,
            1,
        )
        .await;

        let published = publish_document(
            &ctx,
            PublishRequest {
                doc_type: DocumentType::Privacy,
                doc_id: "",
                title: Some("New Policy"),
                content: Some("fresh body"),
                created_by: "admin_1",
            },
        )
        .await
        .expect("publish new doc");

        assert_eq!(published.version, 2);
        assert_ne!(published.row.id, live.id);

        let created = stored(&ctx, &published.row.id).await;
        assert_eq!(created.status, DocumentStatus::Published);
        assert_eq!(created.title, "New Policy");
        assert_eq!(created.created_by, "admin_1");
        assert!(created.published_at.is_some());

        assert_eq!(
            stored(&ctx, &live.id).await.status,
            DocumentStatus::Archived
        );
    }

    /// Both create surfaces — the JSON API (`POST /b/legalpages/api/documents`)
    /// and the admin editor save (`POST /b/legalpages/admin/save`, create
    /// branch) — must produce unnumbered drafts of the identical stored shape,
    /// because both go through the one `documents::insert_draft`.
    #[tokio::test]
    async fn both_create_surfaces_produce_identical_unnumbered_drafts() {
        use wafer_run::InputStream;

        use crate::test_support::{admin_msg, output_json};

        let ctx = test_ctx().await;
        let body = serde_json::to_vec(&serde_json::json!({
            "doc_type": "terms",
            "title": "Terms",
            "content": "the terms",
        }))
        .expect("serialize create body");

        // JSON API surface.
        let block = super::super::LegalPagesBlock::new();
        let msg = admin_msg("create", "/b/legalpages/api/documents");
        let out = block
            .handle_admin_create(&ctx, &msg, InputStream::from_bytes(body.clone()))
            .await;
        let api_resp = output_json(out).await;
        let api_id = api_resp["id"]
            .as_str()
            .expect("api create returns the record")
            .to_string();

        // Admin editor save surface (create branch: no doc_id).
        let msg = admin_msg("create", "/b/legalpages/admin/save");
        let out = super::super::pages::handle_save(&ctx, &msg, InputStream::from_bytes(body)).await;
        let save_resp = output_json(out).await;
        let save_id = save_resp["doc_id"]
            .as_str()
            .expect("save returns doc_id")
            .to_string();

        let api_doc = stored(&ctx, &api_id).await;
        let save_doc = stored(&ctx, &save_id).await;
        for doc in [&api_doc, &save_doc] {
            assert_eq!(doc.status, DocumentStatus::Draft);
            assert_eq!(doc.version, 0);
            assert_eq!(doc.created_by, "admin_1");
            assert_eq!(doc.published_at, None);
        }

        // Identical stored shape apart from the identity and the clock — the
        // draft shape exists exactly once.
        assert_eq!(
            DocumentRow {
                id: String::new(),
                created_at: String::new(),
                updated_at: String::new(),
                ..api_doc
            },
            DocumentRow {
                id: String::new(),
                created_at: String::new(),
                updated_at: String::new(),
                ..save_doc
            },
        );
    }

    /// Numbering and archiving are per type: a type's first publish is v1
    /// whatever another type has reached, and leaves that type alone.
    #[tokio::test]
    async fn numbering_and_archiving_are_per_type() {
        let ctx = test_ctx().await;
        let other_type = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Terms",
            DocumentStatus::Published,
            6,
        )
        .await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Privacy,
            "Policy",
            DocumentStatus::Draft,
            1,
        )
        .await;

        let published = publish_document(
            &ctx,
            PublishRequest {
                doc_type: DocumentType::Privacy,
                doc_id: &draft.id,
                title: Some("Policy"),
                content: Some("body"),
                created_by: "admin_1",
            },
        )
        .await
        .expect("publish the first privacy version");

        assert_eq!(published.version, 1);

        // Archiving is scoped to the published doc_type.
        assert_eq!(
            stored(&ctx, &other_type.id).await.status,
            DocumentStatus::Published
        );
    }

    /// Publishing the live version (no draft) makes a new row: the version it
    /// replaces is archived exactly as it was, never rewritten in place.
    #[tokio::test]
    async fn publishing_the_live_version_archives_it_intact() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live Terms",
            DocumentStatus::Published,
            3,
        )
        .await;

        let published = publish_document(
            &ctx,
            PublishRequest {
                doc_type: DocumentType::Terms,
                doc_id: &live.id,
                title: Some("Edited Terms"),
                content: Some("edited body"),
                created_by: "admin_1",
            },
        )
        .await
        .expect("publish over the live version");

        assert_eq!(published.version, 4);
        assert_ne!(published.row.id, live.id);
        assert_eq!(published.row.content, "edited body");
        assert_eq!(published.row.status, DocumentStatus::Published);

        let archived = stored(&ctx, &live.id).await;
        assert_eq!(archived.status, DocumentStatus::Archived);
        assert_eq!(archived.version, 3);
        assert_eq!(archived.title, "Live Terms");
        assert_eq!(archived.content, live.content);
        assert_eq!(archived.published_at, live.published_at);
    }

    /// The JSON API's publish of an archived version republishes its text as
    /// the next number and leaves the archived row as it was.
    #[tokio::test]
    async fn republishing_an_archived_version_copies_it() {
        let ctx = test_ctx().await;
        let old = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Old Terms",
            DocumentStatus::Archived,
            1,
        )
        .await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live Terms",
            DocumentStatus::Published,
            2,
        )
        .await;

        let published = publish_document(
            &ctx,
            PublishRequest {
                doc_type: DocumentType::Terms,
                doc_id: &old.id,
                title: None,
                content: None,
                created_by: "admin_1",
            },
        )
        .await
        .expect("republish");

        assert_eq!(published.version, 3);
        assert_eq!(published.row.title, "Old Terms");
        assert_eq!(stored(&ctx, &old.id).await, old);
        assert_eq!(
            stored(&ctx, &live.id).await.status,
            DocumentStatus::Archived
        );
    }

    /// A draft another publish has already taken is not published again,
    /// and nothing is archived.
    #[tokio::test]
    async fn a_draft_that_is_no_longer_a_draft_publishes_nothing() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live Terms",
            DocumentStatus::Published,
            2,
        )
        .await;
        let taken = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Taken",
            DocumentStatus::Published,
            1,
        )
        .await;

        let outcome = documents::publish(
            &ctx,
            DocumentType::Terms,
            3,
            PublishSource::Draft {
                id: &taken.id,
                title: None,
                content: None,
            },
        )
        .await
        .expect("the write runs");

        assert!(matches!(outcome, PublishOutcome::NotADraft));
        assert_eq!(stored(&ctx, &taken.id).await, taken);
        assert_eq!(stored(&ctx, &live.id).await, live);
    }

    /// A number another row already holds is not taken: the write changes
    /// nothing (the live version stays live) and says so.
    #[tokio::test]
    async fn a_taken_version_number_changes_nothing() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live Terms",
            DocumentStatus::Published,
            4,
        )
        .await;
        let draft = seed_doc(&ctx, DocumentType::Terms, "Next", DocumentStatus::Draft, 0).await;

        for source in [
            PublishSource::Draft {
                id: &draft.id,
                title: None,
                content: None,
            },
            PublishSource::New {
                title: "New",
                content: "body",
                created_by: "admin_1",
            },
        ] {
            let outcome = documents::publish(&ctx, DocumentType::Terms, 4, source)
                .await
                .expect("the write runs");
            assert!(matches!(outcome, PublishOutcome::NumberTaken));
        }
        assert_eq!(stored(&ctx, &live.id).await, live);
        assert_eq!(stored(&ctx, &draft.id).await, draft);
        assert_eq!(documents::count(&ctx).await.expect("count"), 2);
    }

    /// A publish that finds its number taken by a concurrent one reads the
    /// next number and takes that: the first attempt is made at the live
    /// version's own number, as if another publish had committed it between
    /// the read and the write.
    #[tokio::test]
    async fn a_publish_that_loses_its_number_retries_with_the_next() {
        let ctx = test_ctx().await;
        seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live Terms",
            DocumentStatus::Published,
            3,
        )
        .await;
        let draft = seed_doc(&ctx, DocumentType::Terms, "Next", DocumentStatus::Draft, 0).await;

        let published = publish_numbered(
            &ctx,
            PublishRequest {
                doc_type: DocumentType::Terms,
                doc_id: &draft.id,
                title: None,
                content: None,
                created_by: "admin_1",
            },
            Some(3),
        )
        .await
        .expect("the retry publishes");

        assert_eq!(published.version, 4);
        assert_eq!(published.row.id, draft.id);
        let live = documents::list_published(&ctx, DocumentType::Terms)
            .await
            .expect("list published");
        assert_eq!(live.len(), 1, "exactly one live version");
        assert_eq!(live[0].id, draft.id);
    }

    /// Publishing the live version with no new text would only renumber what
    /// is already live — the usual meaning is "publish my draft" — so it is
    /// refused, naming the draft.
    #[tokio::test]
    async fn republishing_the_live_version_without_text_is_refused() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live Terms",
            DocumentStatus::Published,
            3,
        )
        .await;
        let draft = seed_doc(&ctx, DocumentType::Terms, "Edit", DocumentStatus::Draft, 0).await;

        let err = publish_document(
            &ctx,
            PublishRequest {
                doc_type: DocumentType::Terms,
                doc_id: &live.id,
                title: None,
                content: None,
                created_by: "admin_1",
            },
        )
        .await
        .err()
        .expect("refused");

        match err {
            PublishError::AlreadyLive {
                live: shown,
                draft_removed,
                draft: named,
            } => {
                assert_eq!(*shown, live);
                assert!(!draft_removed);
                assert_eq!(named, Some(draft.id.clone()));
            }
            other => panic!("expected AlreadyLive, got {other:?}"),
        }
        assert_eq!(stored(&ctx, &live.id).await, live);
        assert_eq!(documents::count(&ctx).await.expect("count"), 2);
    }

    /// An edit to a draft another publish took meanwhile is not lost: the
    /// row is a published version by then, so the edit lands in a new draft.
    #[tokio::test]
    async fn an_edit_to_a_draft_published_meanwhile_lands_in_a_new_draft() {
        let ctx = test_ctx().await;
        let draft = seed_doc(&ctx, DocumentType::Terms, "Draft", DocumentStatus::Draft, 0).await;
        // The caller read `draft`; another tab publishes it before the save.
        let taken = documents::set_state_for_test(&ctx, &draft.id, DocumentStatus::Published, 1)
            .await
            .expect("published elsewhere");

        let saved = edit_text(&ctx, &draft, None, Some("my edit"), "admin_1")
            .await
            .expect("the edit is kept");
        let Saved::Draft(saved) = saved else {
            panic!("expected a draft, got {saved:?}");
        };

        assert_ne!(saved.id, draft.id);
        assert_eq!(saved.status, DocumentStatus::Draft);
        assert_eq!(saved.title, "Draft");
        assert_eq!(saved.content, "my edit");
        assert_eq!(
            stored(&ctx, &draft.id).await,
            taken,
            "the published row is untouched"
        );
    }

    /// A draft edited back to the live text is removed only while it is still
    /// that draft: published meanwhile, it stays, and the edit is measured
    /// against what is live by then.
    #[tokio::test]
    async fn a_draft_published_meanwhile_is_not_removed() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live",
            DocumentStatus::Published,
            1,
        )
        .await;
        let draft = seed_doc(&ctx, DocumentType::Terms, "Draft", DocumentStatus::Draft, 0).await;
        publish_document(
            &ctx,
            PublishRequest {
                doc_type: DocumentType::Terms,
                doc_id: &draft.id,
                title: None,
                content: None,
                created_by: "someone_else",
            },
        )
        .await
        .expect("published elsewhere");
        let taken = stored(&ctx, &draft.id).await;

        // The caller read `draft` before that publish. `Live` is v1's text:
        // what was live then, a difference from v2.
        let saved = edit_text(&ctx, &draft, Some(&live.title), None, "admin_1")
            .await
            .expect("the edit is kept");
        assert!(
            matches!(&saved, Saved::Draft(row) if row.title == "Live"),
            "{saved:?}"
        );
        assert_eq!(stored(&ctx, &draft.id).await, taken);

        // The text the publish made live, from the same stale read.
        let saved = edit_text(&ctx, &draft, None, None, "admin_1")
            .await
            .expect("nothing to save");
        assert!(
            matches!(&saved, Saved::Unchanged(row) if *row == taken),
            "{saved:?}"
        );
        assert_eq!(stored(&ctx, &draft.id).await, taken);
        assert!(
            !documents::delete_draft(&ctx, &draft).await.expect("delete"),
            "the write itself refuses a row that is no longer a draft"
        );
        assert_eq!(stored(&ctx, &draft.id).await, taken);
    }

    /// A publish leaves no draft showing what it made live.
    #[tokio::test]
    async fn a_publish_removes_a_draft_of_the_same_text() {
        let ctx = test_ctx().await;
        let kept = seed_doc(&ctx, DocumentType::Terms, "Other", DocumentStatus::Draft, 0).await;
        let twin = seed_doc(&ctx, DocumentType::Terms, "New", DocumentStatus::Draft, 0).await;
        publish_document(
            &ctx,
            PublishRequest {
                doc_type: DocumentType::Terms,
                doc_id: "",
                title: Some("New"),
                content: Some("body"),
                created_by: "admin_1",
            },
        )
        .await
        .expect("publish");
        assert_eq!(documents::get(&ctx, &twin.id).await.expect("read"), None);
        assert_eq!(stored(&ctx, &kept.id).await, kept, "a difference stays");
    }
}
