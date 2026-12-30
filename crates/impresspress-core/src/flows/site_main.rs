/// The top-level flow that wafer-run/http-listener dispatches all requests to.
///
/// API requests are routed to impresspress/router, which delegates to the
/// shared impresspress-core pipeline (JWT validation, feature gates, admin checks,
/// block dispatch). Non-API requests fall through to wafer-run/web for SPA serving.
///
/// Infrastructure blocks (security headers, the policy of single pages, CORS,
/// readonly guard, the request-body limit) are applied inline before routing.
/// `page-policy` adds to the policy security-headers leaves on the message, so
/// it follows it ([`crate::blocks::page_policy`]). `body-limit` is
/// ahead of the router on purpose: a request whose body the transport refused
/// must be answered 413 whichever route it would have matched, and the `/**`
/// fallback below hands unclaimed paths to `wafer-run/web`, which would serve
/// `index.html` and a 200 for one (see [`crate::blocks::body_limit`]).
pub const JSON: &str = r#"{
    "id": "site-main",
    "name": "Site Main",
    "version": "0.1.0",
    "description": "Top-level HTTP dispatch — API router + frontend SPA",
    "steps": [
        { "id": "security-headers", "block": "wafer-run/security-headers" },
        { "id": "page-policy", "block": "impresspress/page-policy" },
        { "id": "cors", "block": "wafer-run/cors" },
        { "id": "readonly-guard", "block": "wafer-run/readonly-guard" },
        { "id": "body-limit", "block": "impresspress/body-limit" },
        { "id": "router", "block": "wafer-run/router" }
    ],
    "config": { "on_error": "stop" },
    "config_map": {
        "routes": { "target": "wafer-run/router", "key": "routes" }
    }
}"#;

/// Default routes for the site-main flow.
///
/// Block SSR pages + API go through `impresspress/router`.
/// Static assets are embedded and served by the system block via `/static/`.
/// User's own site content is served by `wafer-run/web` as fallback.
///
/// `/` is routed explicitly to `impresspress/router` (not the `/**` fallback)
/// so the root redirect handler in `routing::route_to_block` fires:
/// anonymous → `/b/auth/login`, authenticated → `/b/userportal/`.
///
/// `/.well-known/agent.json`, the address where the agent card was, is routed
/// there to be a 404: `wafer-run/web` answers an address without a file with
/// the site's start page and a 200. The row also hides a file of that name in
/// the site's own folder.
pub fn default_routes() -> serde_json::Value {
    serde_json::json!([
        { "path": "/",                        "block": "impresspress/router" },
        { "path": "/b/**",                    "block": "impresspress/router" },
        { "path": "/health",                  "block": "impresspress/router" },
        { "path": "/openapi.json",            "block": "impresspress/router" },
        { "path": "/.well-known/agent.json",  "block": "impresspress/router" },
        { "path": "/**",            "block": "wafer-run/web", "config": { "web_root": super::SITE_WEB_ROOT, "web_spa": "true", "web_index": "index.html" } }
    ])
}

/// [`default_routes`] with `block` wherever the site answers: at `/`, which is
/// then the site's own start page, and in the place of `wafer-run/web`.
pub fn routes_with_site_at(block: &str) -> serde_json::Value {
    let mut routes = default_routes();
    for row in routes.as_array_mut().into_iter().flatten() {
        if row["path"] == "/" || row["block"] == "wafer-run/web" {
            row["block"] = block.into();
        }
    }
    routes
}
