//! Quota + share-links domain: the `/b/cloudstorage/` page showing a
//! user's storage quota and their active public share links, as two cards.

use maud::{html, Markup};
use wafer_run::{context::Context, Message, OutputStream};

use crate::{
    blocks::files::{
        repo::{self, shares::ShareState},
        share,
    },
    ui::{
        self,
        components::{self, BadgeVariant, Card, DataTable, TableCol, TableRow},
        icons,
    },
    util::format_bytes,
};

#[derive(Clone, Debug)]
pub struct QuotaInfo {
    pub used_bytes: i64,
    pub limit_bytes: i64,
}

/// A share as the owner sees it on `/b/cloudstorage/`.
///
/// A render-side projection of [`repo::shares::ShareRow`] and its
/// [`ShareState`] — the columns the table renders, with no decoding of its
/// own.
#[derive(Clone, Debug)]
pub struct ShareRow {
    /// The share row's primary key — what `DELETE /b/cloudstorage/shares/{id}`
    /// is keyed on, and therefore what the revoke button has to carry. The
    /// token is the public credential, not the resource's name.
    pub id: String,
    /// The public link's path (`share::link_path`); the script puts the
    /// page's own origin in front of it.
    pub link: String,
    pub bucket: String,
    pub key: String,
    pub created_at: String,
    pub expires_at: Option<String>,
    pub access_count: i64,
    pub max_access_count: Option<i64>,
    pub state: ShareState,
}

impl From<&(repo::shares::ShareRow, ShareState)> for ShareRow {
    fn from((row, state): &(repo::shares::ShareRow, ShareState)) -> Self {
        Self {
            id: row.id.clone(),
            link: share::link_path(&row.token),
            bucket: row.bucket.clone(),
            key: row.key.clone(),
            created_at: row.created_at.clone(),
            expires_at: row.expires_at.clone(),
            access_count: row.access_count,
            max_access_count: row.max_access_count,
            state: *state,
        }
    }
}

/// A share link's state as both share tables show it. Only a link that opens
/// is green; the ones that ended as they were set to are neutral, one that
/// ended because its file was deleted is a warning, and a broken one stands
/// out.
pub(crate) fn share_state_badge(state: ShareState) -> Markup {
    let (variant, label) = match state {
        ShareState::Active => (BadgeVariant::Success, "Active"),
        ShareState::UsedUp => (BadgeVariant::Secondary, "Used up"),
        ShareState::Expired => (BadgeVariant::Secondary, "Expired"),
        ShareState::FileDeleted => (BadgeVariant::Warning, "File deleted"),
        ShareState::Unavailable => (BadgeVariant::Danger, "Unavailable"),
    };
    components::badge(variant, label)
}

/// How often a link was opened, against how often it may be: "1 of 5", or
/// "3 (no limit)".
pub(crate) fn share_accesses(count: i64, max: Option<i64>) -> String {
    match max {
        Some(max) => format!("{count} of {max}"),
        None => format!("{count} (no limit)"),
    }
}

/// The expiry and the accesses as the end of a row's `.share-table__meta`
/// line, shown where the table has no room for their columns.
pub(crate) fn share_rest(expires_at: Option<&str>, count: i64, max: Option<i64>) -> Markup {
    html! {
        span .share-table__rest {
            " · Expires " (share_expiry(expires_at))
            " · Accesses " (share_accesses(count, max))
        }
    }
}

/// When a link ends. Every link does; a row that records no end is one the
/// public link refuses ([`ShareState::Unavailable`]), not one that lives on.
pub(crate) fn share_expiry(expires_at: Option<&str>) -> Markup {
    match expires_at {
        Some(at) => components::timestamp(at),
        None => html! { "Not recorded" },
    }
}

/// The share of `limit` that `used` is, in whole percent (0 when there is no
/// limit to measure against).
fn quota_pct(used: i64, limit: i64) -> i64 {
    if limit <= 0 {
        return 0;
    }
    ((used.max(0) as f64 / limit as f64) * 100.0).round() as i64
}

/// The percentage as it reads: a usage that rounds to 0% but is not nothing
/// says "<1%", so a few files never read as an empty account.
fn quota_pct_text(used: i64, limit: i64) -> String {
    match quota_pct(used, limit) {
        0 if used > 0 && limit > 0 => "<1%".to_string(),
        pct => format!("{pct}%"),
    }
}

/// The storage quota card, titled "Storage": "8.3 KB of 1.0 GB used · <1%"
/// over a meter. The meter
/// is `role="meter"` with its value in bytes and the same sentence as its
/// value text, so a screen reader hears what the eye reads; any use at all
/// fills a visible sliver (the stylesheet's minimum width), and at 90% or
/// more the bar and the text turn to the warning colour and say so.
pub fn render_quota_card(q: &QuotaInfo) -> Markup {
    let pct = quota_pct(q.used_bytes, q.limit_bytes);
    let warn = pct >= 90;
    let used = format_bytes(q.used_bytes.max(0));
    let limit = format_bytes(q.limit_bytes);
    let pct_text = quota_pct_text(q.used_bytes, q.limit_bytes);
    let summary = format!("{used} of {limit} used · {pct_text}");
    Card::titled(
        "Storage",
        html! {
            p .quota__summary {
                (summary)
                @if warn { span .quota__warning { " · Almost full" } }
            }
            div class={ "quota-bar" @if warn { " quota-bar--warning" } }
                role="meter"
                aria-label="Storage used"
                aria-valuemin="0"
                aria-valuemax=(q.limit_bytes.max(0))
                aria-valuenow=(q.used_bytes.clamp(0, q.limit_bytes.max(0)))
                aria-valuetext=(summary)
            {
                @if q.used_bytes > 0 {
                    div .quota-bar__fill style={"--fill-pct:" (pct.min(100)) "%"} {}
                }
            }
        },
    )
    .render()
}

/// table.css `.share-table--owner` hides headers and cells by their label, so a
/// column renamed here is renamed there.
const SHARE_COLUMNS: [TableCol<'static>; 6] = [
    TableCol::new("File").primary(),
    TableCol::new("Status"),
    TableCol::new("Created"),
    TableCol::new("Expires"),
    TableCol::new("Accesses"),
    TableCol::new("Actions").actions(),
];

/// The owner's share links. The table narrows by its own width (table.css
/// `.share-table`): where it is too narrow for six columns, the created date
/// drops out of the row for one line under the file (`.share-table__meta`),
/// and where it is narrower still the expiry and the accesses follow it
/// ([`share_rest`]), so the row's controls stay in view. With no links it is a
/// note with the way to make one.
///
/// "Copy link" carries the link's path; `files-browser.js` puts the page's
/// origin in front and copies the whole URL (`window.impresspressCopy`, which
/// shows it to be copied by hand where the browser will not let it).
pub fn render_shares_table(rows: &[ShareRow]) -> Markup {
    let table = DataTable::new(&SHARE_COLUMNS)
        .rows(
            rows.iter()
                .map(|r| {
                    let file = format!("{}/{}", r.bucket, r.key);
                    TableRow::new(vec![
                        html! {
                            (components::breakable_id(&file))
                            span .share-table__meta {
                                "Created " (components::timestamp(&r.created_at))
                                (share_rest(r.expires_at.as_deref(), r.access_count, r.max_access_count))
                            }
                        },
                        share_state_badge(r.state),
                        components::timestamp(&r.created_at),
                        share_expiry(r.expires_at.as_deref()),
                        html! { (share_accesses(r.access_count, r.max_access_count)) },
                        // Revoke carries `data-share-id`, not the token: its
                        // only action is `DELETE
                        // /b/cloudstorage/shares/{id}`, which is keyed on the
                        // row id.
                        html! {
                            button .btn .btn--quiet .btn--sm
                                type="button"
                                data-action="copy-share-link"
                                data-share-link=(r.link)
                                data-file=(file)
                                aria-label={"Copy link for " (file)}
                            { "Copy link" }
                            button .btn .btn--quiet-danger .btn--icon
                                type="button"
                                data-action="revoke-share"
                                data-share-id=(r.id)
                                data-file=(file)
                                aria-label={"Revoke the share link for " (file)}
                            { (icons::trash()) }
                        },
                    ])
                })
                .collect(),
        )
        .empty(components::empty_note(
            "No share links yet. Share a file from its menu in Files to create one.",
            Some(("Go to files", "/b/storage/")),
        ))
        .render();
    html! { div .share-table .share-table--owner { (table) } }
}

/// The share links as a flush card: the table is the card's one card-level
/// surface, and with no links the card holds an `empty_note` instead (a
/// framed empty state there would be a card inside a card). The card is
/// `#share-listing`, the region `files-browser.js` re-fetches and swaps after
/// a revoke, and its `h2` is where that script puts focus once the revoked
/// row is gone. The links to the other pages of the list are in it too.
pub fn render_share_links_card(shares: &repo::shares::Listing) -> Markup {
    let rows: Vec<ShareRow> = shares.shares.iter().map(ShareRow::from).collect();
    Card::titled(
        "Share links",
        html! {
            (render_shares_table(&rows))
            (share_pagination(shares, "/b/cloudstorage/"))
        },
    )
    .flush()
    .id("share-listing")
    .render()
}

/// The links between the pages of the share table at `href`. Both share tables
/// page alike.
pub(crate) fn share_pagination(shares: &repo::shares::Listing, href: &str) -> Markup {
    const PER_PAGE: std::num::NonZeroU32 =
        std::num::NonZeroU32::new(repo::shares::SHARES_PER_PAGE).expect("a page has rows");
    let total = u32::try_from(shares.total).unwrap_or(u32::MAX);
    components::pagination(shares.page, PER_PAGE, total, href)
}

/// The page of a share table that `msg` asks for (`?page=`).
pub(crate) fn share_page_of(msg: &Message) -> u32 {
    msg.query("page").parse().unwrap_or(1)
}

/// GET `/b/cloudstorage/` — share list with quota card.
pub async fn cloudstorage_page(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let user_id = msg.user_id().to_string();
    if user_id.is_empty() {
        return crate::ui::not_found_response(ctx, msg).await;
    }

    // The quota card below refuses to render a figure it could not read; an
    // empty share table is the same lie in table form ("you have shared
    // nothing"), so a failed read fails the page the same way.
    let page = share_page_of(msg);
    let shares = match repo::shares::listing(ctx, Some(&user_id), page).await {
        Ok(shares) => shares,
        Err(e) => {
            return crate::blocks::crud::db_error_page(msg, e, "cloud storage page: share list")
        }
    };
    // Same quota source as upload enforcement (`repo::objects::reserve_upload`
    // sums the same rows, and caps them at the same `max_storage_bytes`), so
    // the card can never disagree with what the API enforces.
    //
    // A quota card showing "0 B used" during an outage misleads; the page
    // fails like the API does, and on the first read that fails.
    let used_bytes = match crate::blocks::files::quota::get_used_bytes(ctx, &user_id).await {
        Ok(used_bytes) => used_bytes,
        Err(e) => {
            return crate::blocks::crud::db_error_page(msg, e, "cloud storage page: usage lookup")
        }
    };
    let limit = match crate::blocks::files::quota::get_user_quota(ctx, &user_id).await {
        Ok(limit) => limit,
        Err(e) => {
            return crate::blocks::crud::db_error_page(msg, e, "cloud storage page: quota lookup")
        }
    };
    let quota = QuotaInfo {
        used_bytes,
        limit_bytes: limit.max_storage_bytes,
    };

    let body = html! {
        (render_quota_card(&quota))
        (render_share_links_card(&shares))
        (super::render_bootstrap_script("", ""))
    };

    ui::shell_page(
        ctx,
        msg,
        ui::Shell::portal("Shares", "Shares")
            .subtitle("Public links you've created and your storage quota."),
        body,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user share projection carries the whole link and the full
    /// timestamps — nothing is cut on this page — and reads no field itself.
    #[test]
    fn user_share_projection_carries_the_row_through_uncut() {
        let row = repo::shares::ShareRow::from_record(&wafer_core::clients::database::Record {
            id: "s1".to_string(),
            data: [
                ("token", serde_json::json!("tok12345abcdef-more")),
                ("bucket", serde_json::json!("photos")),
                ("key", serde_json::json!("a.png")),
                ("created_at", serde_json::json!("2026-05-06T10:00:00Z")),
                ("expires_at", serde_json::json!("2026-06-06T10:00:00Z")),
                ("access_count", serde_json::json!("4")),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        });
        let projected = ShareRow::from(&(row, ShareState::Active));
        assert_eq!(projected.link, "/b/storage/direct/tok12345abcdef-more");
        assert_eq!(projected.bucket, "photos");
        assert_eq!(projected.key, "a.png");
        assert_eq!(projected.created_at, "2026-05-06T10:00:00Z");
        assert_eq!(
            projected.expires_at.as_deref(),
            Some("2026-06-06T10:00:00Z")
        );
        assert_eq!(projected.access_count, 4);
    }

    #[test]
    fn render_quota_card_under_quota() {
        let q = QuotaInfo {
            used_bytes: 100_000,
            limit_bytes: 1_000_000,
        };
        let html = render_quota_card(&q).into_string();
        assert!(
            html.contains("97.7 KB of 976.6 KB used · 10%"),
            "the usage reads in bytes units: {html}"
        );
        assert!(
            html.contains(r#"role="meter""#),
            "the bar is a meter: {html}"
        );
        assert!(
            html.contains(r#"aria-valuenow="100000""#)
                && html.contains(r#"aria-valuemax="1000000""#),
            "the meter's value is in bytes: {html}"
        );
        assert!(
            !html.contains("quota-bar--warning"),
            "should not be warning class"
        );
    }

    /// A few kilobytes against a gigabyte round to 0%; the card says "<1%"
    /// and still draws the fill (the stylesheet gives it a minimum width), so
    /// an account with files never reads as empty.
    #[test]
    fn render_quota_card_shows_a_little_use_as_some() {
        let q = QuotaInfo {
            used_bytes: 8_460,
            limit_bytes: 1_073_741_824,
        };
        let html = render_quota_card(&q).into_string();
        assert!(html.contains("8.3 KB of 1.0 GB used · &lt;1%"), "{html}");
        assert!(html.contains("quota-bar__fill"), "{html}");
        assert!(
            !html.contains(" bytes"),
            "no raw byte counts on the page: {html}"
        );
        assert!(
            html.starts_with(r#"<section class="card"><header class="card__head"><div><h2 class="card__title">Storage</h2>"#),
            "the quota is a card titled Storage: {html}"
        );
    }

    #[test]
    fn render_quota_card_with_nothing_used_draws_no_fill() {
        let q = QuotaInfo {
            used_bytes: 0,
            limit_bytes: 1_073_741_824,
        };
        let html = render_quota_card(&q).into_string();
        assert!(html.contains("0 B of 1.0 GB used · 0%"), "{html}");
        assert!(!html.contains("quota-bar__fill"), "{html}");
    }

    #[test]
    fn render_quota_card_near_quota() {
        let q = QuotaInfo {
            used_bytes: 950_000,
            limit_bytes: 1_000_000,
        };
        let html = render_quota_card(&q).into_string();
        assert!(
            html.contains("quota-bar--warning") && html.contains("Almost full"),
            "should mark near-quota in colour and in words: {html}"
        );
    }

    /// With no links the table is a note inside the flush card, with the way
    /// to make one: a framed empty state there would be a card in a card.
    #[test]
    fn render_shares_table_empty() {
        let html = render_shares_table(&[]).into_string();
        assert_eq!(
            html,
            concat!(
                r#"<div class="share-table share-table--owner"><p class="empty-note">No share links yet. Share a file from its menu in Files to create one. "#,
                r#"<a href="/b/storage/">Go to files</a></p></div>"#
            )
        );
    }

    /// The share links are a flush card that is the region the revoke script
    /// swaps (`#share-listing`) and focuses (its `h2`); the table is the
    /// card's one card-level surface.
    #[test]
    fn the_share_links_are_the_swapped_flush_card() {
        let listing = |shares, total| repo::shares::Listing {
            shares,
            page: 1,
            total,
        };
        let html = render_share_links_card(&listing(Vec::new(), 0)).into_string();
        assert!(
            html.starts_with(concat!(
                r#"<section class="card card--flush" id="share-listing"><header class="card__head">"#,
                r#"<div><h2 class="card__title">Share links</h2></div></header>"#
            )),
            "{html}"
        );
        assert!(!html.contains("pagination"), "{html}");
        let row = repo::shares::ShareRow::from_record(&wafer_core::clients::database::Record {
            id: "s1".into(),
            data: Default::default(),
        });
        let html =
            render_share_links_card(&listing(vec![(row, ShareState::Active)], 101)).into_string();
        assert!(
            html.contains(r#"href="/b/cloudstorage/?page=2""#),
            "a longer list pages: {html}"
        );
        assert!(
            crate::test_support::dom::card_level_inside_card(&html).is_empty(),
            "{html}"
        );
    }

    #[test]
    fn render_shares_table_with_rows() {
        let rows = vec![ShareRow {
            id: "s1".into(),
            link: "/b/storage/direct/abc12345".into(),
            bucket: "photos".into(),
            key: "a.png".into(),
            created_at: "2026-05-06T10:00:00Z".into(),
            expires_at: Some("2026-06-06T10:00:00Z".into()),
            access_count: 4,
            max_access_count: Some(4),
            state: ShareState::UsedUp,
        }];
        let html = render_shares_table(&rows).into_string();
        assert!(
            html.starts_with(
                r#"<div class="share-table share-table--owner"><div class="data-table">"#
            ),
            "the table narrows in its own container (table.css `.share-table`): {html}"
        );
        assert!(
            html.contains(r#"<span class="share-table__meta">Created <time class="datetime" datetime="2026-05-06T10:00:00.000Z""#),
            "the created date also sits under the file, for the narrow table: {html}"
        );
        assert!(
            html.contains(" · Accesses 4 of 4</span></span>"),
            "so do the expiry and the accesses, for a narrower one: {html}"
        );
        assert!(
            html.contains(r#"data-action="copy-share-link" data-share-link="/b/storage/direct/abc12345" data-file="photos/a.png" aria-label="Copy link for photos/a.png">Copy link</button>"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<span class="badge badge-secondary">Used up</span>"#),
            "{html}"
        );
        assert!(html.contains("photos/<wbr>a.png"));
        assert!(
            html.contains(">4 of 4<"),
            "accesses against the cap: {html}"
        );
        assert!(
            html.contains(r#"aria-label="Revoke the share link for photos/a.png""#),
            "the revoke button is named after its file: {html}"
        );
        assert!(
            html.contains("2026-06-06 10:00 UTC"),
            "expiry via timestamp: {html}"
        );
    }
}

#[cfg(test)]
mod integration_tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::*;
    use crate::test_support::{admin_msg, output_html, TestContext};

    #[tokio::test]
    async fn cloudstorage_page_renders_shares_and_quota() {
        let ctx = TestContext::with_files().await;

        // Seed a share + a quota row owned by admin_1.
        let mut share: HashMap<String, serde_json::Value> = HashMap::new();
        share.insert("token".into(), json!("tok123abc"));
        share.insert("bucket".into(), json!("photos"));
        share.insert("key".into(), json!("a.png"));
        share.insert("created_by".into(), json!("admin_1"));
        share.insert("access_count".into(), json!(2));
        repo::shares::seed(&ctx, share).await.expect("seed share");

        let mut quota: HashMap<String, serde_json::Value> = HashMap::new();
        quota.insert("user_id".into(), json!("admin_1"));
        quota.insert("max_storage_bytes".into(), json!(1_073_741_824i64));
        repo::quota::seed(&ctx, quota).await.expect("seed quota");

        let msg = admin_msg("retrieve", "/b/cloudstorage/");
        let resp = cloudstorage_page(&ctx, &msg).await;
        let body = output_html(resp).await;

        assert!(body.contains("Shares"));
        assert!(body.contains("tok123abc"));
        assert!(body.contains("photos"));
        assert!(body.contains("a.png"));
        assert!(body.contains(">2 (no limit)<"), "accesses cell: {body}");
    }

    /// A link that no longer opens says why, on the owner's page and on
    /// administration's alike, and the overview's figure is how many links
    /// that table lists.
    #[tokio::test]
    async fn every_share_surface_agrees() {
        use crate::blocks::files::pages_admin;

        let ctx = TestContext::with_files().await;
        let ahead = (chrono::Utc::now() + chrono::Duration::days(7)).to_rfc3339();
        let past = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
        let object = json!({"bucket": "photos", "key": "a.png", "uploaded_by": "admin_1"});
        let stored = repo::objects::seed(&ctx, crate::util::json_map(object))
            .await
            .expect("seed object")
            .id;
        let gone = "a-deleted-object".to_string();
        for (token, object_id, expires, count, max) in [
            ("live", &stored, json!(ahead), 3, json!(null)),
            ("used", &stored, json!(ahead), 1, json!(1)),
            ("late", &stored, json!(past), 0, json!(5)),
            ("broken", &stored, json!(null), 0, json!(7)),
            // What a failed clean-up leaves of a file deleted since; another
            // file has its name.
            ("orphan", &gone, json!(ahead), 0, json!(9)),
        ] {
            let share = json!({
                "token": token, "object_id": object_id, "bucket": "photos", "key": "a.png",
                "created_by": "admin_1",
                "expires_at": expires, "access_count": count, "max_access_count": max,
            });
            repo::shares::seed(&ctx, crate::util::json_map(share))
                .await
                .expect("seed share");
        }

        let user =
            output_html(cloudstorage_page(&ctx, &admin_msg("retrieve", "/b/cloudstorage/")).await)
                .await;
        let admin = output_html(
            pages_admin::shares(&ctx, &admin_msg("retrieve", "/b/storage/admin/shares")).await,
        )
        .await;
        for html in [&user, &admin] {
            for cell in [
                r#"data-label="Status"><span class="badge badge-success">Active</span>"#,
                r#"data-label="Status"><span class="badge badge-secondary">Used up</span>"#,
                r#"data-label="Status"><span class="badge badge-secondary">Expired</span>"#,
                r#"data-label="Status"><span class="badge badge-warning">File deleted</span>"#,
                r#"data-label="Status"><span class="badge badge-danger">Unavailable</span>"#,
                ">3 (no limit)<",
                ">1 of 1<",
                ">0 of 5<",
                ">0 of 9<",
            ] {
                assert_eq!(html.matches(cell).count(), 1, "{cell}: {html}");
            }
        }

        let overview = output_html(
            pages_admin::overview(&ctx, &admin_msg("retrieve", "/b/storage/admin/")).await,
        )
        .await;
        let listed = admin.matches(r#"<td data-label="Status">"#).count();
        assert_eq!(listed, 5, "{admin}");
        assert!(
            overview.contains(&format!(
                r#"<div class="stat__label">Share links</div><div class="stat__value">{listed}</div>"#
            )),
            "{overview}"
        );

        // The leftover is removed like any other, and no longer listed.
        let orphan = repo::shares::find_by_token(&ctx, "orphan")
            .await
            .expect("the leftover");
        let path = format!("/b/cloudstorage/shares/{}", orphan.id);
        let msg = crate::blocks::files::test_support::routed(admin_msg("delete", &path));
        let out = crate::blocks::files::cloud::handle_delete_share(&ctx, &msg).await;
        assert_eq!(
            crate::test_support::output_json(out).await["deleted"],
            json!(true)
        );
        let user =
            output_html(cloudstorage_page(&ctx, &admin_msg("retrieve", "/b/cloudstorage/")).await)
                .await;
        assert!(!user.contains("File deleted"), "{user}");
    }

    /// Both share tables cost the same database calls for a full page as for
    /// one share, however many files the shares name, and page through the
    /// rest. A page past the end is the last one, so revoking the only share
    /// on it does not show an empty list.
    #[tokio::test]
    async fn a_page_of_shares_makes_the_same_database_calls_however_many_it_lists() {
        use crate::{blocks::files::pages_admin, test_support::CountingDbContext};

        async fn read(ctx: &TestContext, admin: bool, page: &str) -> (usize, String) {
            let counting = CountingDbContext::new(ctx.clone());
            let path = if admin {
                "/b/storage/admin/shares"
            } else {
                "/b/cloudstorage/"
            };
            let mut msg = admin_msg("retrieve", path);
            msg.set_meta("req.query.page", page);
            let out = if admin {
                pages_admin::shares(&counting, &msg).await
            } else {
                cloudstorage_page(&counting, &msg).await
            };
            (counting.calls(), output_html(out).await)
        }
        let ctx = TestContext::with_files().await;
        let share = |n: usize| {
            crate::util::json_map(json!({
                "token": format!("tok{n}"), "object_id": format!("o{n}"),
                "bucket": format!("bucket-{n}"), "key": "a.png", "created_by": "admin_1",
                "created_at": format!("2026-05-06T10:{:02}:{:02}Z", n / 60, n % 60),
                "expires_at": "2099-01-01T00:00:00Z",
            }))
        };
        repo::shares::seed(&ctx, share(0)).await.expect("seed");
        let one = [
            read(&ctx, false, "1").await.0,
            read(&ctx, true, "1").await.0,
        ];
        for n in 1..130 {
            repo::shares::seed(&ctx, share(n)).await.expect("seed");
        }

        for (admin, one) in [false, true].into_iter().zip(one) {
            let rows = |html: &str| html.matches(r#"<td data-label="Status">"#).count();
            let (calls, first) = read(&ctx, admin, "1").await;
            assert_eq!(rows(&first), 100);
            assert!(one > 0, "the calls are counted");
            assert_eq!(calls, one);
            assert!(first.contains("130 total"), "{first}");
            assert_eq!(rows(&read(&ctx, admin, "2").await.1), 30);
            let (_, past) = read(&ctx, admin, "9").await;
            assert_eq!(rows(&past), 30);
            assert!(past.contains("2 / 2"), "{past}");
        }
    }

    /// Regression: the quota card used to be fed by a page-local
    /// `load_quota_info` copy of the quota logic. It now reads the same
    /// `quota::get_user_quota` + `quota::get_used_bytes` the upload
    /// enforcement uses, so an override row must show up on the page.
    #[tokio::test]
    async fn cloudstorage_page_quota_card_reflects_override_and_usage() {
        let ctx = TestContext::with_files().await;

        let mut quota: HashMap<String, serde_json::Value> = HashMap::new();
        quota.insert("user_id".into(), json!("admin_1"));
        quota.insert("max_storage_bytes".into(), json!(2048));
        repo::quota::seed(&ctx, quota).await.expect("seed quota");

        let mut obj: HashMap<String, serde_json::Value> = HashMap::new();
        obj.insert("bucket".into(), json!("photos"));
        obj.insert("key".into(), json!("a.png"));
        obj.insert("size".into(), json!(1024));
        obj.insert("uploaded_by".into(), json!("admin_1"));
        repo::objects::seed(&ctx, obj).await.expect("seed obj");

        let msg = admin_msg("retrieve", "/b/cloudstorage/");
        let body = output_html(cloudstorage_page(&ctx, &msg).await).await;
        assert!(
            body.contains("1.0 KB of 2.0 KB used · 50%"),
            "quota card must show summed usage against the override limit: {body}"
        );
    }

    #[tokio::test]
    async fn cloudstorage_page_hides_other_users_shares() {
        let ctx = TestContext::with_files().await;
        // Seed admin_1's share.
        let mut mine: HashMap<String, serde_json::Value> = HashMap::new();
        mine.insert("token".into(), json!("mine"));
        mine.insert("bucket".into(), json!("photos"));
        mine.insert("key".into(), json!("a.png"));
        mine.insert("created_by".into(), json!("admin_1"));
        repo::shares::seed(&ctx, mine).await.expect("seed mine");
        // Seed another user's share.
        let mut theirs: HashMap<String, serde_json::Value> = HashMap::new();
        theirs.insert("token".into(), json!("theirs"));
        theirs.insert("bucket".into(), json!("secrets"));
        theirs.insert("key".into(), json!("k"));
        theirs.insert("created_by".into(), json!("other_user"));
        repo::shares::seed(&ctx, theirs).await.expect("seed theirs");

        let msg = admin_msg("retrieve", "/b/cloudstorage/");
        let body = output_html(cloudstorage_page(&ctx, &msg).await).await;
        assert!(body.contains("mine"), "own share missing: {body}");
        assert!(!body.contains("theirs"), "other-user share leaked: {body}");
    }

    /// The revoke button must carry what the revoke route is keyed on.
    ///
    /// Nothing here is re-typed from either side: the attribute comes from
    /// the `dataset` key `files-browser.js` reads, its value is taken out of
    /// the rendered page, and the URL is the one the bundle builds from it.
    /// That value then goes through the block's real route table into the
    /// real handler — so a page rendering the share TOKEN where the route
    /// wants the row id fails here, as a revoke that 404s in the browser.
    #[tokio::test]
    async fn the_revoke_button_carries_what_the_delete_route_is_keyed_on() {
        use crate::{
            blocks::files::{
                cloud,
                test_support::{revoke_id_attribute, revoke_url, routed},
            },
            test_support::{auth_msg, output_json},
        };

        let ctx = TestContext::with_files().await;
        let mut share: HashMap<String, serde_json::Value> = HashMap::new();
        share.insert("token".into(), json!("tok123abc"));
        share.insert("bucket".into(), json!("photos"));
        share.insert("key".into(), json!("a.png"));
        share.insert("created_by".into(), json!("admin_1"));
        let seeded = repo::shares::seed(&ctx, share).await.expect("seed share");

        let body =
            output_html(cloudstorage_page(&ctx, &admin_msg("retrieve", "/b/cloudstorage/")).await)
                .await;

        // The value the revoke button hands `revokeShare`, read off the page.
        let attr = format!("{}=\"", revoke_id_attribute());
        let at = body.find(&attr).unwrap_or_else(|| {
            panic!("the shares table renders no `{attr}` for the revoke button to read: {body}")
        }) + attr.len();
        let revoke_key = &body[at..at + body[at..].find('"').expect("attribute value ends")];

        let msg = routed(auth_msg("delete", &revoke_url(revoke_key), "admin_1"));
        let out = cloud::handle_delete_share(&ctx, &msg).await;

        assert_eq!(
            output_json(out).await["deleted"],
            json!(true),
            "the value the revoke button carries must address the share on the delete route"
        );
        assert!(
            repo::shares::find_by_id(&ctx, &seeded.id).await.is_err(),
            "the share must be gone after the button's request"
        );
    }

    #[tokio::test]
    async fn cloudstorage_page_includes_files_browser_js() {
        let ctx = TestContext::with_files().await;

        let msg = admin_msg("retrieve", "/b/cloudstorage/");
        let resp = cloudstorage_page(&ctx, &msg).await;
        let body = output_html(resp).await;

        assert!(
            body.contains(r#"id="files-browser-bootstrap""#),
            "bootstrap carrier missing: {body}"
        );
        assert!(
            body.contains("/b/static/files-browser-"),
            "files-browser.js script tag missing: {body}"
        );
    }
}

#[cfg(test)]
mod outage_tests {
    //! A share listing that FAILED is not "no share links".
    //!
    //! The quota card beside it already fails the page (Phase 2); the share
    //! table did not, so an outage rendered a page that said the user had
    //! shared nothing.

    use super::*;
    use crate::{
        blocks::files::repo,
        test_support::{admin_msg, output_http_status, FailingDbOpContext, TestContext},
    };

    #[tokio::test]
    async fn a_failing_share_list_renders_the_error_page_not_an_empty_one() {
        let ctx = TestContext::with_files().await;
        let failing =
            FailingDbOpContext::new(ctx.clone(), vec![("database.list", repo::shares::TABLE)]);

        let out = cloudstorage_page(&failing, &admin_msg("retrieve", "/b/cloudstorage/")).await;
        assert_eq!(
            output_http_status(out).await,
            500,
            "an unreadable share list must not render as no shares"
        );
    }
}
