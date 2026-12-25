#![cfg(feature = "block-tickets")]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use impresspress_core::{
    blocks::tickets::{abuse, config, models::TicketTypeInput, repo, service, TicketsBlock},
    test_support::{anon_msg, collect_or_panic, TestContext},
};
use serde_json::{json, Value};
use wafer_core::{
    clients::database as db,
    interfaces::network::service::{NetworkError, NetworkService, Request, Response},
};
use wafer_run::{Block, ErrorCode, InputStream, Message, WaferError};

#[derive(Clone)]
struct TurnstileNetwork {
    hostname: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

#[async_trait]
impl NetworkService for TurnstileNetwork {
    async fn do_request(&self, request: &Request) -> Result<Response, NetworkError> {
        self.requests.lock().unwrap().push(request.clone());
        Ok(Response {
            status_code: 200,
            headers: Default::default(),
            body: serde_json::to_vec(&json!({
                "success": true,
                "action": "ticket_submit",
                "hostname": self.hostname,
            }))
            .unwrap(),
        })
    }
}

struct HttpResponse {
    status: u16,
    headers: std::collections::HashMap<String, String>,
    body: Vec<u8>,
}

async fn call(
    block: &TicketsBlock,
    ctx: &dyn wafer_run::context::Context,
    msg: Message,
    body: Vec<u8>,
) -> HttpResponse {
    let response =
        collect_or_panic(block.handle(ctx, msg, InputStream::from_bytes(body)).await).await;
    let mut status = 200;
    let mut headers = std::collections::HashMap::new();
    for meta in response.meta {
        if meta.key == "resp.status" {
            status = meta.value.parse().unwrap_or(200);
        } else if let Some(name) = meta.key.strip_prefix("resp.header.") {
            headers.insert(name.to_ascii_lowercase(), meta.value);
        }
    }
    HttpResponse {
        status,
        headers,
        body: response.body,
    }
}

fn public_post(body: &Value) -> (Message, Vec<u8>) {
    let bytes = serde_json::to_vec(body).unwrap();
    let mut msg = anon_msg("create", "/b/tickets/api/submissions");
    msg.set_meta("http.header.content-type", "application/json");
    msg.set_meta("http.header.accept", "application/json");
    msg.set_meta("http.header.host", "example.test");
    msg.set_meta("http.header.origin", "https://example.test");
    msg.set_meta("http.header.sec-fetch-site", "same-origin");
    msg.set_meta("http.header.content-length", bytes.len().to_string());
    msg.set_meta("req.client.ip", "203.0.113.42");
    (msg, bytes)
}

async fn ready_context(
    hostname: &str,
    title: &str,
) -> (TestContext, db::Record, Arc<Mutex<Vec<Request>>>) {
    let mut ctx = TestContext::with_tickets().await;
    for (key, value) in [
        (config::PUBLIC_ENABLED, "true"),
        (config::TURNSTILE_SITE_KEY, "site-key"),
        (config::TURNSTILE_SECRET_KEY, "turnstile-secret"),
        (config::IDENTITY_SECRET, "independent-identity-secret"),
        (config::IDENTITY_MAX, "3"),
        (config::IDENTITY_WINDOW, "3600"),
        (config::GLOBAL_MAX, "100"),
        (config::GLOBAL_WINDOW, "3600"),
    ] {
        ctx.set_config(key, value);
    }
    let kind = service::create_type(
        &ctx,
        TicketTypeInput {
            key: "incorrect-information".into(),
            title: title.into(),
            description: "Report information that appears wrong.".into(),
            guidance: "Include the page and reliable supporting evidence.".into(),
            default_priority: "normal".into(),
            escalation_kind: "none".into(),
            public_visible: true,
            requires_contact: false,
            requests_evidence: true,
            active: true,
            sort_order: 10,
        },
    )
    .await
    .unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let network: Arc<dyn Block> = Arc::new(wafer_core::service_blocks::network::NetworkBlock::new(
        Arc::new(TurnstileNetwork {
            hostname: hostname.into(),
            requests: requests.clone(),
        }),
    ));
    ctx.register_block("wafer-run/network", network);
    (ctx, kind, requests)
}

fn valid_submission(type_id: &str) -> Value {
    json!({
        "type_id": type_id,
        "subject": "Opening hours appear to be incorrect",
        "description": "The listing says 8am but the official venue page currently says 9am.",
        "source_path": "/activities/example",
        "subject_type": "activity",
        "subject_id": "example-1",
        "evidence_url": "https://venue.example/hours",
        "reporter_email": "",
        "reporter_wants_reply": false,
        "form_token": abuse::issue_form_token(
            "independent-identity-secret",
            abuse::now_secs(),
        ),
        "turnstile_token": "single-use-test-token",
    })
}

#[tokio::test]
async fn public_submission_is_protected_deduplicated_and_contains_no_network_identity() {
    let (ctx, kind, requests) = ready_context("example.test", "Incorrect information").await;
    let block = TicketsBlock::new();
    let payload = valid_submission(&kind.id);

    let (msg, body) = public_post(&payload);
    let first = call(&block, &ctx, msg, body).await;
    assert_eq!(
        first.status,
        201,
        "{}",
        String::from_utf8_lossy(&first.body)
    );
    assert_eq!(
        first.headers.get("cache-control").map(String::as_str),
        Some("no-store")
    );
    assert_eq!(
        first.headers.get("x-robots-tag").map(String::as_str),
        Some("noindex, nofollow")
    );
    let first_json: Value = serde_json::from_slice(&first.body).unwrap();

    let (msg, body) = public_post(&payload);
    let duplicate = call(&block, &ctx, msg, body).await;
    assert_eq!(duplicate.status, 201);
    let duplicate_json: Value = serde_json::from_slice(&duplicate.body).unwrap();
    assert_eq!(duplicate_json["reference"], first_json["reference"]);
    assert_eq!(db::count(&ctx, repo::TICKETS, &[]).await.unwrap(), 1);
    assert_eq!(db::count(&ctx, repo::EVENTS, &[]).await.unwrap(), 1);

    let ticket = db::list_all(&ctx, repo::TICKETS, vec![])
        .await
        .unwrap()
        .pop()
        .unwrap();
    let stored = serde_json::to_string(&ticket).unwrap();
    assert!(!stored.contains("203.0.113.42"));
    assert!(!stored.contains("single-use-test-token"));
    assert!(!stored.contains("turnstile-secret"));

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let turnstile_body = String::from_utf8_lossy(requests[0].body.as_deref().unwrap_or_default());
    assert!(turnstile_body.contains("response=single-use-test-token"));
    assert!(turnstile_body.contains("remoteip=203.0.113.42"));
}

#[tokio::test]
async fn form_escapes_type_copy_and_is_unavailable_without_readiness() {
    let default_ctx = TestContext::with_tickets().await;
    let block = TicketsBlock::new();
    let mut msg = anon_msg("retrieve", "/b/tickets/submit");
    msg.set_meta("http.header.accept", "text/html");
    let unavailable = call(&block, &default_ctx, msg, Vec::new()).await;
    assert_eq!(unavailable.status, 200);
    let unavailable_html = String::from_utf8(unavailable.body).unwrap();
    assert!(unavailable_html.contains("Reporting is temporarily unavailable"));
    assert!(!unavailable_html.contains("challenges.cloudflare.com/turnstile"));

    let (ctx, _, _) = ready_context("example.test", "<script>alert(1)</script>").await;
    service::create_type(
        &ctx,
        TicketTypeInput {
            key: "legal-contact".into(),
            title: "Copyright or trademark concern".into(),
            description: "Report a rights concern.".into(),
            guidance: "Include the affected material and your relationship to it.".into(),
            default_priority: "urgent".into(),
            escalation_kind: "legal".into(),
            public_visible: true,
            requires_contact: true,
            requests_evidence: true,
            active: true,
            sort_order: 20,
        },
    )
    .await
    .unwrap();
    let mut msg = anon_msg("retrieve", "/b/tickets/submit");
    msg.set_meta("http.header.accept", "text/html");
    let ready = call(&block, &ctx, msg, Vec::new()).await;
    let html = String::from_utf8(ready.body).unwrap();
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<script>alert(1)</script>"));
    assert!(html.contains("challenges.cloudflare.com/turnstile/v0/api.js"));
    assert!(html.contains(r#"data-requires-contact="true""#));
    assert!(html.contains("email.required = requiresContact"));
    assert!(html.contains("consent.required = requiresContact"));
    assert!(html.contains("Evidence URL (recommended)"));
    assert!(!html.contains("turnstile-secret"));
    assert!(!html.contains("independent-identity-secret"));
}

#[tokio::test]
async fn origin_body_limit_and_turnstile_hostname_fail_closed_without_writes() {
    let (ctx, kind, requests) = ready_context("wrong.example", "Incorrect information").await;
    let block = TicketsBlock::new();
    let payload = valid_submission(&kind.id);

    let (mut cross_site, body) = public_post(&payload);
    cross_site.set_meta("http.header.sec-fetch-site", "cross-site");
    assert_eq!(call(&block, &ctx, cross_site, body).await.status, 403);
    assert!(requests.lock().unwrap().is_empty());

    let (mut oversized, _) = public_post(&payload);
    oversized.set_meta("http.header.content-length", (16 * 1024 + 1).to_string());
    assert_eq!(
        call(&block, &ctx, oversized, b"{}".to_vec()).await.status,
        413
    );
    assert!(requests.lock().unwrap().is_empty());

    let (msg, body) = public_post(&payload);
    assert_eq!(call(&block, &ctx, msg, body).await.status, 400);
    assert_eq!(requests.lock().unwrap().len(), 1);
    assert_eq!(db::count(&ctx, repo::TICKETS, &[]).await.unwrap(), 0);
}

/// Behind a proxy that puts a name of its own in `Host`, a browser on plain
/// http says only which page the form is on. The page at the site's address is
/// the form's own, and only its post gets as far as the challenge, which was
/// solved at that address. While the address cannot be read, no post does.
#[tokio::test]
async fn behind_a_proxy_the_form_at_the_sites_address_is_the_sites_own() {
    const ADDRESS_KEY: &str = "WAFER_RUN_SHARED__FRONTEND_URL";
    let (mut ctx, kind, requests) = ready_context("nas.lan", "Incorrect information").await;
    ctx.set_config(ADDRESS_KEY, "http://nas.lan");
    let block = TicketsBlock::new();
    let payload = valid_submission(&kind.id);
    let post_from = |page: &str| {
        let (mut msg, body) = public_post(&payload);
        msg.set_meta("http.header.host", "127.0.0.1:8090");
        msg.set_meta("http.header.origin", page);
        // Empty is what a header that was not sent reads as.
        msg.set_meta("http.header.sec-fetch-site", "");
        (msg, body)
    };

    for page in ["http://evil.example", ""] {
        let (msg, body) = post_from(page);
        let answer = call(&block, &ctx, msg, body).await;
        assert_eq!(answer.status, 403, "{page:?}");
        assert!(requests.lock().unwrap().is_empty(), "{page:?}");
    }

    let (msg, body) = post_from("http://nas.lan");
    let answer = call(&block, &ctx, msg, body).await;
    assert_eq!(
        answer.status,
        201,
        "{}",
        String::from_utf8_lossy(&answer.body)
    );
    assert_eq!(requests.lock().unwrap().len(), 1);

    let unreadable = WaferError::new(ErrorCode::Unavailable, "no settings now");
    ctx.refuse_config_reads_of(ADDRESS_KEY, unreadable);
    let (msg, body) = post_from("http://nas.lan");
    let answer = call(&block, &ctx, msg, body).await;
    assert_eq!(answer.status, 503);
    assert_eq!(requests.lock().unwrap().len(), 1);
}

/// A challenge is solved on a page of this site: at the site's address, or
/// under the name the request asks for.
#[tokio::test]
async fn a_challenge_is_solved_at_the_sites_address_or_under_the_requests_name() {
    for (solved_at, status) in [
        ("example.test", 201),
        ("www.example.test", 201),
        ("elsewhere.example", 400),
    ] {
        let (mut ctx, kind, _) = ready_context(solved_at, "Incorrect information").await;
        ctx.set_config("WAFER_RUN_SHARED__FRONTEND_URL", "https://example.test");
        let (mut msg, body) = public_post(&valid_submission(&kind.id));
        msg.set_meta("http.header.host", "www.example.test");
        let answer = call(&TicketsBlock::new(), &ctx, msg, body).await;
        assert_eq!(answer.status, status, "{solved_at}");
        assert_eq!(
            db::count(&ctx, repo::TICKETS, &[]).await.unwrap(),
            i64::from(status == 201),
            "{solved_at}"
        );
    }
}

/// The value of the field `name` in the form on `page`.
fn value_in(page: &str, name: &str) -> String {
    let field = format!(r#"name="{name}" value=""#);
    let (_, rest) = page.split_once(&field).expect("the field");
    rest.split('"').next().unwrap().to_string()
}

/// Opens the form in a browser at `http://nas.lan` and posts it with
/// `more` fields.
///
/// On plain http the browser sends no `Sec-Fetch-Site`. It names the page's
/// origin, or `null` when the page's own policy forbids it to.
async fn send_plain_form(ctx: &TestContext, type_id: &str, more: &[(&str, &str)]) -> HttpResponse {
    let block = TicketsBlock::new();
    let mut msg = anon_msg("retrieve", "/b/tickets/submit");
    msg.set_meta("http.header.host", "nas.lan");
    let page = call(&block, ctx, msg, Vec::new()).await;
    let policy = page.headers.get("referrer-policy").map(String::as_str);
    let origin = match policy {
        Some("no-referrer") => "null",
        _ => "http://nas.lan",
    };
    let page = String::from_utf8(page.body).unwrap();

    let form_token = value_in(&page, "form_token");
    let mut fields = vec![
        ("form_token", form_token.as_str()),
        ("type_id", type_id),
        ("subject", "Opening hours appear to be incorrect"),
        (
            "description",
            "The page says 8am but the venue's own says 9am.",
        ),
        ("cf-turnstile-response", "single-use-test-token"),
    ];
    fields.extend(more);
    let body: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    let mut msg = anon_msg("create", "/b/tickets/api/submissions");
    msg.set_meta(
        "http.header.content-type",
        "application/x-www-form-urlencoded",
    );
    msg.set_meta("http.header.accept", "text/html");
    msg.set_meta("http.header.host", "nas.lan");
    msg.set_meta("http.header.origin", origin);
    msg.set_meta("req.client.ip", "203.0.113.42");
    call(&block, ctx, msg, body.into_bytes()).await
}

#[tokio::test]
async fn the_plain_form_is_taken_on_plain_http() {
    let (ctx, kind, _) = ready_context("nas.lan", "Incorrect information").await;
    let answer = send_plain_form(&ctx, &kind.id, &[]).await;
    assert_eq!(
        answer.status,
        303,
        "{}",
        String::from_utf8_lossy(&answer.body)
    );
    let thanks = &answer.headers["location"];
    assert!(
        thanks.starts_with("/b/tickets/submitted?reference=TKT-"),
        "{thanks}"
    );
    assert_eq!(db::count(&ctx, repo::TICKETS, &[]).await.unwrap(), 1);
}

/// The address of the page that thanks holds the report's reference, and that
/// page has no form.
#[tokio::test]
async fn the_page_that_thanks_does_not_pass_its_address_on() {
    let ctx = TestContext::with_tickets().await;
    let msg = anon_msg("retrieve", "/b/tickets/submitted");
    let page = call(&TicketsBlock::new(), &ctx, msg, Vec::new()).await;
    assert_eq!(page.status, 200);
    assert_eq!(page.headers["referrer-policy"], "no-referrer");
}

/// Only a program fills in the field of the plain form that nobody sees. It is
/// thanked like a person, and nothing is stored. A password manager fills in a
/// field called `website`, and that report is stored.
#[tokio::test]
async fn only_the_hidden_field_of_the_plain_form_is_a_trap() {
    let (ctx, kind, _) = ready_context("nas.lan", "Incorrect information").await;
    let mut msg = anon_msg("retrieve", "/b/tickets/submit");
    msg.set_meta("http.header.host", "nas.lan");
    let page = call(&TicketsBlock::new(), &ctx, msg, Vec::new()).await;
    let page = String::from_utf8(page.body).unwrap();
    assert!(page.contains(r#"name="leave_empty""#), "{page}");
    assert!(!page.contains(r#"name="website""#), "{page}");

    for (field, stored) in [("leave_empty", 0), ("website", 1)] {
        let answer = send_plain_form(&ctx, &kind.id, &[(field, "https://example.test")]).await;
        assert_eq!(answer.status, 303, "{field}");
        assert_eq!(
            db::count(&ctx, repo::TICKETS, &[]).await.unwrap(),
            stored,
            "{field}"
        );
    }
}

/// In JSON no field is hidden, so what was sent there is taken.
#[tokio::test]
async fn a_json_report_with_a_field_too_many_is_stored() {
    let (ctx, kind, _) = ready_context("example.test", "Incorrect information").await;
    let block = TicketsBlock::new();
    for (stored, field) in ["website", "leave_empty"].into_iter().enumerate() {
        let mut report = valid_submission(&kind.id);
        report["subject"] = json!(format!("A report with {field}"));
        report[field] = json!("https://example.test");
        let (msg, body) = public_post(&report);
        assert_eq!(call(&block, &ctx, msg, body).await.status, 201, "{field}");
        assert_eq!(
            db::count(&ctx, repo::TICKETS, &[]).await.unwrap(),
            stored as i64 + 1,
            "{field}"
        );
    }
}

/// One reporter sends so many reports, and all of them together so many.
#[tokio::test]
async fn reports_are_limited_per_reporter_and_per_site() {
    let (mut ctx, kind, _) = ready_context("example.test", "Incorrect information").await;
    ctx.set_config(config::IDENTITY_MAX, "1");
    ctx.set_config(config::GLOBAL_MAX, "2");
    let block = TicketsBlock::new();
    for (n, (from, status)) in [
        ("203.0.113.1", 201),
        ("203.0.113.1", 429),
        ("203.0.113.2", 201),
        ("203.0.113.3", 429),
    ]
    .into_iter()
    .enumerate()
    {
        let mut report = valid_submission(&kind.id);
        report["subject"] = json!(format!("Report number {n}"));
        let (mut msg, body) = public_post(&report);
        msg.set_meta("req.client.ip", from);
        let answer = call(&block, &ctx, msg, body).await;
        assert_eq!(answer.status, status, "report {n} from {from}");
        if status == 429 {
            let wait: u64 = answer.headers["retry-after"].parse().unwrap();
            assert!((1..=3_600).contains(&wait), "report {n}: {wait}");
        }
    }
    assert_eq!(db::count(&ctx, repo::TICKETS, &[]).await.unwrap(), 2);
}
