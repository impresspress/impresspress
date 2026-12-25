use std::{cell::Cell, collections::HashMap, time::Duration};
#[cfg(not(target_arch = "wasm32"))]
use std::{sync::Mutex, time::Instant};

use wafer_core::clients::config;
use wafer_run::{context::Context, OutputStream, WaferError};

use crate::{blocks::auth::repo::rate_limits, IsolateCell};

/// Per-user rate limiter using fixed-window counters.
///
/// A counter belongs to an identity (a user id, a client network) in a category.
/// Separate from wafer-core's per-IP rate limiter which runs as middleware.
/// On native, uses in-memory counters (Mutex<HashMap>).
/// On wasm32 (Cloudflare Workers and the browser), uses [`SharedCounters`] in
/// the `wafer_run__auth__rate_limits` table. The block that has the limit
/// writes them itself, so it needs `wafer-run/database` in its `requires` and a
/// grant on that table in `auth_grants`.
pub struct UserRateLimiter {
    #[cfg(not(target_arch = "wasm32"))]
    buckets: Mutex<HashMap<String, RateBucket>>,
    /// Most buckets the native map holds; see [`evict_for_new_key`].
    #[cfg(not(target_arch = "wasm32"))]
    capacity: usize,
}

/// Default [`UserRateLimiter`] capacity on native.
#[cfg(not(target_arch = "wasm32"))]
const MAX_BUCKETS: usize = 50_000;

#[cfg(not(target_arch = "wasm32"))]
struct RateBucket {
    count: u32,
    window_start: Instant,
    /// The limit this bucket was last charged under. Categories differ in
    /// window and budget, so expiry and "throttled" are per bucket, never
    /// judged by whichever category's request happens to trigger eviction.
    limit: RateLimit,
}

#[cfg(not(target_arch = "wasm32"))]
impl RateBucket {
    fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.window_start) > self.limit.window
    }

    fn throttled(&self) -> bool {
        self.count >= self.limit.max_requests
    }
}

/// Make room for one new key in a map at `capacity`.
///
/// Expired buckets go first: they hold nothing. If that frees nothing, the
/// map drops live buckets down to 90% of `capacity`, cheapest first: buckets
/// still under their budget before throttled ones, lower counts before
/// higher, older windows before newer. So a flood of fresh keys (one per /64
/// of a /48 costs one request each) evicts its own one-request buckets, and a
/// client that is being throttled keeps its counter; resetting every bucket
/// at once would hand each throttled client a new budget.
#[cfg(not(target_arch = "wasm32"))]
fn evict_for_new_key(buckets: &mut HashMap<String, RateBucket>, capacity: usize, now: Instant) {
    buckets.retain(|_, b| !b.expired(now));
    if buckets.len() < capacity {
        return;
    }
    let target = capacity - capacity / 10;
    let excess = buckets.len() + 1 - target;
    let mut victims: Vec<(bool, u32, Instant, String)> = buckets
        .iter()
        .map(|(key, b)| (b.throttled(), b.count, b.window_start, key.clone()))
        .collect();
    victims.sort_unstable();
    for (_, _, _, key) in victims.into_iter().take(excess) {
        buckets.remove(&key);
    }
}

/// Rate limit configuration: max requests allowed within a time window.
///
/// Configurable via env vars using the format `RATE_LIMIT_{NAME}=requests/seconds`.
/// For example: `RATE_LIMIT_AUTH=20/60` means 20 requests per 60 seconds.
/// Set `RATE_LIMIT_{NAME}=0` to disable rate limiting for that category.
/// On wasm32 a window is a day at most (`rate_limits::windowed_increment`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    pub max_requests: u32,
    pub window: Duration,
}

impl RateLimit {
    /// Login and signup: 30 requests per 60 seconds per IP.
    pub const AUTH: Self = Self {
        max_requests: 30,
        window: Duration::from_secs(60),
    };
    /// Token refresh: 30 requests per 60 seconds per IP.
    pub const REFRESH: Self = Self {
        max_requests: 30,
        window: Duration::from_secs(60),
    };
    /// Transactional email one requester can cause to be SENT: 10 per hour
    /// per IP. Distinct from [`Self::AUTH`], which bounds requests to the
    /// auth routes; this bounds the outbound mail those requests spend.
    ///
    /// Charged at the send site (`auth_ui::api::send_template_email`), not
    /// per route, so a caller who mistypes an address or asks about an
    /// unregistered one — neither of which sends anything — keeps their
    /// budget. Without it, one requester could still empty the email block's
    /// deployment-wide ceiling simply by naming a new address each time: the
    /// per-recipient bucket caps one address's share of that ceiling, not one
    /// requester's.
    pub const AUTH_EMAIL: Self = Self {
        max_requests: 10,
        window: Duration::from_secs(3600),
    };
    /// API reads: 300 requests per 60 seconds per user.
    pub const API_READ: Self = Self {
        max_requests: 300,
        window: Duration::from_secs(60),
    };
    /// API writes (create/update/delete): 120 requests per 60 seconds per user.
    pub const API_WRITE: Self = Self {
        max_requests: 120,
        window: Duration::from_secs(60),
    };
    /// File uploads: 60 requests per 60 seconds per user.
    pub const UPLOAD: Self = Self {
        max_requests: 60,
        window: Duration::from_secs(60),
    };
    /// Anonymous configured-price previews: 120 requests per minute per IP.
    pub const PRODUCTS_PREVIEW: Self = Self {
        max_requests: 120,
        window: Duration::from_secs(60),
    };
    /// Anonymous Stripe Checkout creation: 30 requests per minute per IP.
    pub const PRODUCTS_CHECKOUT: Self = Self {
        max_requests: 30,
        window: Duration::from_secs(60),
    };
    /// Guest receipt status polling: 120 requests per minute per IP.
    pub const PRODUCTS_RECEIPT: Self = Self {
        max_requests: 120,
        window: Duration::from_secs(60),
    };

    /// The config key that overrides the limit for category `name`:
    /// `WAFER_RUN_SHARED__RATE_LIMIT_{NAME}`.
    pub fn override_key(name: &str) -> String {
        format!("WAFER_RUN_SHARED__RATE_LIMIT_{}", name.to_uppercase())
    }

    /// Read config override for this rate limit category.
    ///
    /// Looks up [`Self::override_key`] in config. Format: `requests/seconds` (e.g. `50/60`).
    /// Set to `0` to disable rate limiting for this category.
    /// Returns `None` if disabled, otherwise the resolved limit. A failed
    /// read is returned: a limit nobody could read is neither the default nor
    /// off.
    pub async fn resolve(self, ctx: &dyn Context, name: &str) -> Result<Option<Self>, WaferError> {
        let key = Self::override_key(name);
        let default = format!("{}/{}", self.max_requests, self.window.as_secs());
        let value = config::get_default(ctx, &key, &default).await?;
        Ok(self.parse_override(&value))
    }

    /// [`Self::resolve`] once the override is read.
    fn parse_override(self, value: &str) -> Option<Self> {
        // "0" disables this category
        if value.trim() == "0" {
            return None;
        }

        if let Some((req_str, sec_str)) = value.split_once('/') {
            let max = req_str.trim().parse::<u32>().unwrap_or(self.max_requests);
            if max == 0 {
                return None;
            }
            let secs = sec_str
                .trim()
                .parse::<u64>()
                .unwrap_or(self.window.as_secs());
            Some(Self {
                max_requests: max,
                window: Duration::from_secs(secs),
            })
        } else {
            // Just a number = override max requests, keep default window
            let max = value.trim().parse::<u32>().unwrap_or(self.max_requests);
            if max == 0 {
                return None;
            }
            Some(Self {
                max_requests: max,
                window: self.window,
            })
        }
    }
}

impl Default for UserRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl UserRateLimiter {
    pub fn new() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            buckets: Mutex::new(HashMap::new()),
            #[cfg(not(target_arch = "wasm32"))]
            capacity: MAX_BUCKETS,
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn with_capacity(capacity: usize) -> Self {
        Self {
            buckets: Mutex::new(HashMap::new()),
            capacity,
        }
    }

    /// Count a request of `identity` in `category`, and say how it stands
    /// against `limit`.
    ///
    /// On native, uses in-memory counters (Mutex<HashMap>).
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn count(
        &self,
        _ctx: &dyn Context,
        identity: &str,
        category: &str,
        limit: RateLimit,
    ) -> CountOutcome {
        let key = counter_key(identity, category);
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();

        if !buckets.contains_key(&key) && buckets.len() >= self.capacity {
            evict_for_new_key(&mut buckets, self.capacity, now);
        }

        let bucket = buckets.entry(key).or_insert(RateBucket {
            count: 0,
            window_start: now,
            limit,
        });
        bucket.limit = limit;

        // Reset window if expired
        if bucket.expired(now) {
            bucket.count = 0;
            bucket.window_start = now;
        }

        bucket.count += 1;

        if bucket.count > limit.max_requests {
            let remaining = limit
                .window
                .checked_sub(now.duration_since(bucket.window_start))
                .unwrap_or(Duration::ZERO);
            CountOutcome::Limited(remaining.as_secs().max(1))
        } else {
            CountOutcome::Allowed(limit.max_requests - bucket.count)
        }
    }

    /// Count a request of `identity` in `category`, and say how it stands
    /// against `limit`.
    ///
    /// On wasm32 (Cloudflare Workers and the browser), uses the counters in
    /// the database, through what this isolate knows of them.
    #[cfg(target_arch = "wasm32")]
    pub async fn count(
        &self,
        ctx: &dyn Context,
        identity: &str,
        category: &str,
        limit: RateLimit,
    ) -> CountOutcome {
        thread_local! {
            static COUNTERS: std::rc::Rc<SharedCounters> = std::rc::Rc::default();
        }
        let now = (crate::util::now_millis() / 1_000) as i64;
        COUNTERS
            .with(std::rc::Rc::clone)
            .count(ctx, identity, category, limit, now)
            .await
    }

    /// [`Self::count`], for a limit that lets a request through when it cannot
    /// be counted: `Ok(remaining)` if allowed, `Err(retry_after_secs)` if the
    /// limit is exceeded.
    pub async fn check(
        &self,
        ctx: &dyn Context,
        identity: &str,
        category: &str,
        limit: RateLimit,
    ) -> Result<u32, u64> {
        match self.count(ctx, identity, category, limit).await {
            CountOutcome::Allowed(remaining) => Ok(remaining),
            CountOutcome::Limited(retry_after) => Err(retry_after),
            CountOutcome::NotCounted => Ok(limit.max_requests),
        }
    }
}

/// The key of a counter. For unauthenticated endpoints (login/signup), the
/// identity is the IP.
fn counter_key(identity: &str, category: &str) -> String {
    format!("{identity}:{category}")
}

/// What [`UserRateLimiter::count`] says of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountOutcome {
    /// Within the limit, with this many requests left in the window.
    Allowed(u32),
    /// Over the limit. The window ends in this many seconds.
    Limited(u64),
    /// The counters did not answer, and a warning in the log says so. Whether
    /// the request goes through is the caller's decision.
    NotCounted,
}

/// The counters in the `wafer_run__auth__rate_limits` table, and what one
/// isolate knows of them without asking.
///
/// A count is a statement and a written row. A client that is over its limit
/// is over it until its window ends, whatever it sends: once the table has said
/// so, its requests are refused from memory until then. Another isolate asks
/// the table once itself.
#[derive(Default)]
pub struct SharedCounters {
    /// The map hashes a key between `take` and `set`, which the rule in
    /// `isolate_cell.rs` rules out: a hard stop there only empties this memory, and the
    /// table is asked again.
    refused: IsolateCell<HashMap<String, Refused>>,
    /// When this isolate last asked for old counters to be removed.
    clean_up_asked: Cell<Option<i64>>,
}

/// A counter that the table found over its limit.
struct Refused {
    /// The limit it was judged by. Once the setting is another one, this is
    /// forgotten and the table is asked again.
    limit: RateLimit,
    window_ends: i64,
}

/// The most counters [`SharedCounters`] remembers. One that finds no room costs
/// its statement again, and nothing else.
const MAX_REFUSED: usize = 1_000;

impl SharedCounters {
    /// [`UserRateLimiter::count`] at `now`, in seconds since 1970.
    pub async fn count(
        &self,
        ctx: &dyn Context,
        identity: &str,
        category: &str,
        limit: RateLimit,
        now: i64,
    ) -> CountOutcome {
        let key = counter_key(identity, category);
        if let Some(retry_after) = self.refused_for(&key, limit, now) {
            return CountOutcome::Limited(retry_after);
        }
        let counter = match rate_limits::windowed_increment(ctx, &key, now, limit.window).await {
            Ok(counter) => counter,
            Err(error) => {
                tracing::warn!(%error, category, "a request was not counted against its rate limit");
                return CountOutcome::NotCounted;
            }
        };
        self.clean_up(ctx, now).await;
        match u32::try_from(i64::from(limit.max_requests) - counter.count) {
            Ok(remaining) => CountOutcome::Allowed(remaining),
            Err(_) => {
                self.remember(key, limit, counter.window_ends, now);
                CountOutcome::Limited((counter.window_ends - now) as u64)
            }
        }
    }

    /// The seconds until `key` may try again, if it is known to be over
    /// `limit` at `now`.
    fn refused_for(&self, key: &str, limit: RateLimit, now: i64) -> Option<u64> {
        let mut refused = self.refused.take()?;
        let known = refused
            .get(key)
            .map(|known| (known.limit, known.window_ends));
        if known.is_some_and(|(judged_by, _)| judged_by != limit) {
            refused.remove(key);
        }
        self.refused.set(refused);
        known
            .filter(|(judged_by, ends)| *judged_by == limit && *ends > now)
            .map(|(_, ends)| (ends - now) as u64)
    }

    /// Remember that `key` is over `limit` until `window_ends`.
    fn remember(&self, key: String, limit: RateLimit, window_ends: i64, now: i64) {
        let mut refused = self.refused.take().unwrap_or_default();
        if refused.len() >= MAX_REFUSED {
            refused.retain(|_, known| known.window_ends > now);
        }
        if refused.len() < MAX_REFUSED {
            refused.insert(key, Refused { limit, window_ends });
        }
        self.refused.set(refused);
    }

    /// Have old counters removed, after the response. This isolate asks for it
    /// as often as it can be due, and the table knows whether it is.
    async fn clean_up(&self, ctx: &dyn Context, now: i64) {
        let last = self.clean_up_asked.get();
        if last.is_some_and(|last| now - last < rate_limits::CLEAN_UP_EVERY.as_secs() as i64) {
            return;
        }
        self.clean_up_asked.set(Some(now));
        let ctx = ctx.clone_arc();
        // The mail block counts in a task that is deferred itself.
        crate::deferred::defer_or_run(async move {
            if let Err(error) = rate_limits::clean_up_if_due(&*ctx, now).await {
                tracing::warn!(%error, "old rate-limit counters were not removed");
            }
        })
        .await;
    }
}

/// Rate limit headers to attach to a successful response.
#[derive(Debug, Clone, Copy)]
pub struct RateLimitHeaders {
    pub limit: u32,
    pub remaining: u32,
}

impl RateLimitHeaders {
    /// Apply these headers to a `ResponseBuilder`.
    pub fn apply(self, builder: crate::http::ResponseBuilder) -> crate::http::ResponseBuilder {
        builder
            .set_header("X-RateLimit-Limit", &self.limit.to_string())
            .set_header("X-RateLimit-Remaining", &self.remaining.to_string())
    }
}

/// Return a 429 Too Many Requests response with a `Retry-After` header.
///
/// The one refusal in this repo that hand-builds its `WaferError`, because it
/// has to attach `Retry-After` as response meta. That is why it carried the
/// `"[rate_limit_exceeded] "` message prefix long after `errors.rs`'s doc
/// comment declared the prefix gone: without a detail code, the prefix was
/// this response's only machine-readable identity, and the SDK reads
/// `body.code` (`packages/impresspress-js/src/http-client.ts`). It now sets
/// the detail code the same way [`super::errors::error_response`] does, so
/// the message is human-only and the code travels as `error.code` meta.
pub fn rate_limited_response(retry_after: u64) -> OutputStream {
    use super::errors::ErrorCode;
    let code = ErrorCode::RateLimitExceeded;
    let mut error = wafer_run::WaferError::new(
        super::errors::impresspress_error_code_to_wafer(code),
        code.default_message(),
    )
    .with_detail_code(code.as_str());
    error.meta.push(wafer_run::MetaEntry {
        key: "resp.header.Retry-After".to_string(),
        value: retry_after.to_string(),
    });
    OutputStream::error(error)
}

/// Outcome of a rate-limit check.
pub enum RateLimitOutcome {
    /// Allowed — caller should attach these headers to the success response.
    Allowed(RateLimitHeaders),
    /// Disabled — no rate limiting applied for this category.
    Disabled,
    /// Rate-limited, or the limit could not be read — caller should return
    /// this `OutputStream` immediately.
    Limited(OutputStream),
}

/// Check a per-user/identity rate limit and return an `OutputStream` if blocked,
/// or rate-limit headers to attach to the success response.
pub async fn check_rate_limit(
    limiter: &UserRateLimiter,
    ctx: &dyn wafer_run::context::Context,
    identity: &str,
    category: &str,
    default: RateLimit,
) -> RateLimitOutcome {
    let limit = match default.resolve(ctx, category).await {
        Ok(Some(limit)) => limit,
        Ok(None) => return RateLimitOutcome::Disabled,
        Err(e) => {
            return RateLimitOutcome::Limited(super::crud::db_error_internal(
                e,
                "Could not read the rate limit",
            ))
        }
    };
    match limiter.check(ctx, identity, category, limit).await {
        Ok(remaining) => RateLimitOutcome::Allowed(RateLimitHeaders {
            limit: limit.max_requests,
            remaining,
        }),
        Err(retry_after) => RateLimitOutcome::Limited(rate_limited_response(retry_after)),
    }
}

/// Check the per-user read/write rate limit using the request's user_id.
///
/// Determines the category from the message action: `retrieve` spends
/// `api_read`, everything else `api_write`, unless `create_override` names
/// another bucket for the `create` action (`Some((RateLimit::UPLOAD,
/// "upload"))` makes uploads count against their own bucket). Returns
/// `RateLimitOutcome::Disabled` for unauthenticated requests (empty user_id).
pub async fn check_user_rate_limit_with(
    limiter: &UserRateLimiter,
    ctx: &dyn wafer_run::context::Context,
    msg: &wafer_run::Message,
    create_override: Option<(RateLimit, &str)>,
) -> RateLimitOutcome {
    let user_id = msg.user_id().to_string();
    if user_id.is_empty() {
        return RateLimitOutcome::Disabled;
    }
    let action = msg.action();
    let (default, category) = match action {
        "retrieve" => (RateLimit::API_READ, "api_read"),
        "create" => create_override.unwrap_or((RateLimit::API_WRITE, "api_write")),
        _ => (RateLimit::API_WRITE, "api_write"),
    };
    check_rate_limit(limiter, ctx, &user_id, category, default).await
}

/// The bucket identity a request with no client IP falls back to.
///
/// Every such request shares this one bucket — fail-closed, so a platform
/// that stops populating `remote_addr` cannot turn an IP-keyed limit off.
/// The cost is that the limit then applies to the whole deployment at once,
/// which is why a caller whose refusal was charged against this identity
/// should say so rather than report an ordinary per-IP refusal (see
/// `auth_ui::api::send_template_email`).
pub const UNKNOWN_IP: &str = "unknown";

/// The identity an IP-keyed rate-limit bucket uses for a request: the client
/// network [`ip_bucket`] derives from the remote address.
pub fn ip_identity(msg: &wafer_run::Message) -> String {
    ip_bucket(msg.remote_addr())
}

/// The prefix length one IPv6 client is charged under.
///
/// A /64 is the smallest network an ISP assigns one subscriber, and a host
/// picks any of its 2^64 interface ids itself (SLAAC privacy addresses rotate
/// them routinely), so a bucket per /128 is a bucket per request to anyone
/// who chooses so.
const IPV6_CLIENT_PREFIX: u32 = 64;

/// The client network a remote address is rate-limited as, in the one
/// spelling every IP-keyed bucket uses: an IPv4 address as itself, an IPv6
/// address as its /64 (`2001:db8:1:2::/64`), and an IPv4-mapped IPv6 address
/// (`::ffff:a.b.c.d`, what a dual-stack socket reports for an IPv4 peer) as
/// the IPv4 address it carries. A `host:port` form is accepted and the port
/// dropped. An empty or unparseable address is [`UNKNOWN_IP`].
pub fn ip_bucket(remote_addr: &str) -> String {
    use std::net::{IpAddr, Ipv6Addr, SocketAddr};

    let value = remote_addr.trim();
    let Some(ip) = value
        .parse::<IpAddr>()
        .ok()
        .or_else(|| value.parse::<SocketAddr>().ok().map(|addr| addr.ip()))
    else {
        return UNKNOWN_IP.to_string();
    };
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let mask = u128::MAX << (128 - IPV6_CLIENT_PREFIX);
                let network = Ipv6Addr::from(u128::from(v6) & mask);
                format!("{network}/{IPV6_CLIENT_PREFIX}")
            }
        },
    }
}

/// Whether a route's rate-limit bucket is keyed by client IP or by user id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitKey {
    /// Key the bucket by [`ip_identity`] — for unauthenticated endpoints.
    Ip,
    /// Key the bucket by `msg.user_id()` — for authenticated endpoints. A
    /// request with an empty user_id is skipped (no limit applied).
    User,
}

/// Spend the `(key, category, limit)` bucket a block's route table assigned
/// to this request. `Some(response)` is the 429 to return; `None` means
/// proceed: the bucket is disabled by config, a user-keyed bucket has no user
/// to charge, or the request is under the limit.
///
/// `RateLimitOutcome::Allowed(headers)` is discarded for every caller:
/// injecting `X-RateLimit-*` response headers needs a streaming-middleware
/// shape we don't have yet. Tracked as a single follow-up, not a per-route
/// TODO.
pub async fn apply_route_limit(
    limiter: &UserRateLimiter,
    ctx: &dyn wafer_run::context::Context,
    msg: &wafer_run::Message,
    key: LimitKey,
    category: &str,
    limit: RateLimit,
) -> Option<OutputStream> {
    let identity = match key {
        LimitKey::Ip => ip_identity(msg),
        LimitKey::User => {
            let user_id = msg.user_id();
            if user_id.is_empty() {
                return None;
            }
            user_id.to_string()
        }
    };
    match check_rate_limit(limiter, ctx, &identity, category, limit).await {
        RateLimitOutcome::Limited(response) => Some(response),
        RateLimitOutcome::Allowed(_) | RateLimitOutcome::Disabled => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use wafer_run::{context::Context, InputStream, Message, OutputStream};

    use super::*;
    use crate::{
        blocks::auth::AUTH_BLOCK_ID,
        db_read,
        deferred::{queue_for_test, set_mode, take_for_test, DeferMode},
        test_support::{
            source_scan::{code_before_comment, production_rust_sources},
            CapturedEvents, CountingDbContext, FailingDbOpContext, TestContext,
        },
    };

    /// The blocks that count against a limit: each one whose production code
    /// names the limiter or the counter table's increment.
    ///
    /// The sources hold every block and `all_block_infos` the compiled ones, so
    /// this needs the default features. The checks that build fewer run other
    /// tests.
    fn blocks_that_count() -> BTreeSet<String> {
        // Where the two are defined.
        const DEFINITIONS: [&str; 2] = ["blocks/rate_limit.rs", "blocks/auth/repo/rate_limits.rs"];
        let infos = crate::blocks::all_block_infos();
        production_rust_sources()
            .iter()
            .filter(|file| !DEFINITIONS.contains(&file.rel.as_str()))
            .filter(|file| {
                file.text.lines().map(code_before_comment).any(|code| {
                    code.contains("UserRateLimiter") || code.contains("windowed_increment")
                })
            })
            .map(|file| {
                // `blocks/auth_ui/api/mod.rs` belongs to `impresspress/auth-ui`,
                // `blocks/email.rs` to `impresspress/email`.
                let module = file.rel.strip_prefix("blocks/").unwrap_or(&file.rel);
                let module = module.split(['/', '.']).next().unwrap_or_default();
                let id = format!("impresspress/{}", module.replace('_', "-"));
                assert!(
                    infos.iter().any(|info| info.name == id),
                    "{} counts against a limit, and there is no block {id}",
                    file.rel
                );
                id
            })
            .collect()
    }

    /// Counts as each block with a limit, and removes old counters as that
    /// block, through the runtime's own two gates: the block's `requires` and
    /// the grants (see [`UserRateLimiter`]).
    #[tokio::test]
    async fn every_block_with_a_limit_can_count_in_the_shared_table() {
        let blocks = blocks_that_count();
        // A lower bound: another spelling in the sources must not empty it.
        for name in [
            "auth-ui", "contact", "email", "files", "products", "signal", "tickets",
        ] {
            assert!(
                blocks.contains(&format!("impresspress/{name}")),
                "{name} is not among the blocks found: {blocks:?}"
            );
        }

        let ctx = TestContext::with_auth().await;
        let mut refused = Vec::new();
        // An hour apart, so each block's clean-up is due.
        for (block, now) in blocks.iter().zip((BEGIN..).step_by(3_600)) {
            let own = ctx.clone().running_as(block);
            for expected in 1..=2 {
                match rate_limits::windowed_increment(&own, block, now, ONE_A_MINUTE.window).await {
                    Ok(counter) => assert_eq!(counter.count, expected, "{block}"),
                    Err(e) => {
                        refused.push(format!("{block}: {e}"));
                        break;
                    }
                }
            }
            match rate_limits::clean_up_if_due(&own, now).await {
                Ok(removed) => assert!(removed.is_some(), "{block}"),
                Err(e) => refused.push(format!("{block}, cleaning up: {e}")),
            }
        }
        assert!(
            refused.is_empty(),
            "these blocks cannot count:\n{}",
            refused.join("\n")
        );
    }

    #[derive(Clone)]
    struct TestCtx;

    #[async_trait::async_trait]
    impl Context for TestCtx {
        async fn call_block(
            &self,
            block_name: &str,
            _msg: Message,
            _input: InputStream,
        ) -> OutputStream {
            // No override is configured: the config block answers an unset
            // key with `NotFound`, which the limit reads as its default.
            if block_name == "wafer-run/config" {
                return OutputStream::error(WaferError::new(
                    wafer_run::ErrorCode::NotFound,
                    "config key not set",
                ));
            }
            OutputStream::respond(vec![])
        }
        /// Admits nothing, as the fail-closed `check_resource_access` default
        /// this context keeps does.
        fn resource_access_admitted(
            &self,
            _resource: &str,
            _resource_type: wafer_run::ResourceType,
            _access: wafer_block::ResourceAccess,
        ) -> bool {
            false
        }
        fn is_cancelled(&self) -> bool {
            false
        }
        fn config_get(&self, _key: &str) -> Option<&str> {
            None
        }
        fn clone_arc(&self) -> std::sync::Arc<dyn Context> {
            std::sync::Arc::new(self.clone())
        }
    }

    /// Filling the map with fresh keys (a /48 holder has 65,536 /64s) must
    /// not reset a client that is being throttled, and the map stays bounded.
    #[tokio::test]
    async fn filling_the_map_keeps_a_throttled_bucket() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::with_capacity(10);
        let limit = RateLimit {
            max_requests: 2,
            window: Duration::from_secs(60),
        };
        for _ in 0..2 {
            assert!(limiter.check(&ctx, "victim", "auth", limit).await.is_ok());
        }
        assert!(limiter.check(&ctx, "victim", "auth", limit).await.is_err());

        for i in 0..100 {
            let client = format!("2001:db8:0:{i:x}::/64");
            assert!(limiter.check(&ctx, &client, "auth", limit).await.is_ok());
        }
        assert!(
            limiter.check(&ctx, "victim", "auth", limit).await.is_err(),
            "a flood of new keys reset a throttled client's counter"
        );
        let len = limiter
            .buckets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        assert!(len <= 10, "the map grew past its capacity: {len}");
    }

    /// An expired bucket is evicted before any live one, whatever category
    /// triggered the eviction: here a short-window request makes room while
    /// a long-window throttled bucket keeps its count.
    #[tokio::test]
    async fn eviction_judges_expiry_by_each_buckets_own_window() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::with_capacity(2);
        let hourly = RateLimit {
            max_requests: 1,
            window: Duration::from_secs(3600),
        };
        let brief = RateLimit {
            max_requests: 5,
            window: Duration::from_millis(50),
        };
        assert!(limiter
            .check(&ctx, "mailer", "auth_email", hourly)
            .await
            .is_ok());
        assert!(limiter
            .check(&ctx, "mailer", "auth_email", hourly)
            .await
            .is_err());
        assert!(limiter.check(&ctx, "old", "signal", brief).await.is_ok());
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(limiter.check(&ctx, "new", "signal", brief).await.is_ok());
        {
            let buckets = limiter.buckets.lock().unwrap_or_else(|e| e.into_inner());
            assert!(!buckets.contains_key("old:signal"));
        }
        assert!(limiter
            .check(&ctx, "mailer", "auth_email", hourly)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn test_rate_limit_allows_within_window() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::new();
        let limit = RateLimit {
            max_requests: 5,
            window: Duration::from_secs(60),
        };

        // First 5 requests should succeed
        for i in (0..5).rev() {
            let result = limiter.check(&ctx, "user1", "test", limit).await;
            assert_eq!(result, Ok(i));
        }
    }

    #[tokio::test]
    async fn test_rate_limit_blocks_excess() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::new();
        let limit = RateLimit {
            max_requests: 3,
            window: Duration::from_secs(60),
        };

        // Use up the limit
        assert!(limiter.check(&ctx, "user1", "test", limit).await.is_ok());
        assert!(limiter.check(&ctx, "user1", "test", limit).await.is_ok());
        assert!(limiter.check(&ctx, "user1", "test", limit).await.is_ok());

        // 4th request should be denied
        let result = limiter.check(&ctx, "user1", "test", limit).await;
        assert!(result.is_err());
        let retry_after = result.unwrap_err();
        assert!(retry_after >= 1);
    }

    #[tokio::test]
    async fn test_rate_limit_separate_keys() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::new();
        let limit = RateLimit {
            max_requests: 2,
            window: Duration::from_secs(60),
        };

        // Different keys have independent limits
        assert!(limiter.check(&ctx, "user1", "auth", limit).await.is_ok());
        assert!(limiter.check(&ctx, "user1", "auth", limit).await.is_ok());
        assert!(limiter.check(&ctx, "user1", "auth", limit).await.is_err());

        // user2 should still be allowed
        assert!(limiter.check(&ctx, "user2", "auth", limit).await.is_ok());
    }

    #[test]
    fn test_rate_limit_key_format() {
        assert_eq!(counter_key("user123", "auth"), "user123:auth");
        assert_eq!(counter_key("192.168.1.1", "login"), "192.168.1.1:login");
    }

    #[tokio::test]
    async fn test_rate_limit_window_reset() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::new();
        let limit = RateLimit {
            max_requests: 2,
            window: Duration::from_millis(1),
        };

        // Use up the limit
        assert!(limiter.check(&ctx, "user", "test", limit).await.is_ok());
        assert!(limiter.check(&ctx, "user", "test", limit).await.is_ok());
        assert!(limiter.check(&ctx, "user", "test", limit).await.is_err());

        // Wait for window to expire
        tokio::time::sleep(Duration::from_millis(5)).await;

        // Should be allowed again
        assert!(limiter.check(&ctx, "user", "test", limit).await.is_ok());
    }

    #[test]
    fn test_rate_limit_constants() {
        assert_eq!(RateLimit::AUTH.max_requests, 30);
        assert_eq!(RateLimit::AUTH.window, Duration::from_secs(60));
        assert_eq!(RateLimit::REFRESH.max_requests, 30);
        assert_eq!(RateLimit::API_READ.max_requests, 300);
        assert_eq!(RateLimit::API_WRITE.max_requests, 120);
        assert_eq!(RateLimit::UPLOAD.max_requests, 60);
        assert_eq!(RateLimit::PRODUCTS_PREVIEW.max_requests, 120);
        assert_eq!(RateLimit::PRODUCTS_CHECKOUT.max_requests, 30);
        assert_eq!(RateLimit::PRODUCTS_RECEIPT.max_requests, 120);
    }

    #[tokio::test]
    async fn test_default_impl() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::default();
        let limit = RateLimit {
            max_requests: 1,
            window: Duration::from_secs(60),
        };
        assert!(limiter.check(&ctx, "user", "test", limit).await.is_ok());
    }

    fn msg_with(action: &str, user_id: &str, remote: &str) -> Message {
        let mut m = Message::new("test");
        m.set_meta("req.action", action);
        if !user_id.is_empty() {
            m.set_meta("auth.user_id", user_id);
        }
        if !remote.is_empty() {
            m.set_meta("req.client.ip", remote);
        }
        m
    }

    #[test]
    fn ip_identity_falls_back_to_unknown() {
        assert_eq!(ip_identity(&msg_with("create", "", "1.2.3.4")), "1.2.3.4");
        assert_eq!(ip_identity(&msg_with("create", "", "")), "unknown");
        assert_eq!(ip_identity(&msg_with("create", "", "not-an-ip")), "unknown");
    }

    #[test]
    fn ip_bucket_spells_each_client_network_once() {
        // One /64, any interface id, any spelling: one bucket.
        assert_eq!(ip_bucket("2001:db8:1:2::1"), "2001:db8:1:2::/64");
        assert_eq!(
            ip_bucket("2001:0db8:0001:0002:ffff:ffff:ffff:ffff"),
            "2001:db8:1:2::/64"
        );
        assert_eq!(ip_bucket("[2001:db8:1:2::9]:443"), "2001:db8:1:2::/64");
        // The neighbouring /64 is another subscriber.
        assert_eq!(ip_bucket("2001:db8:1:3::1"), "2001:db8:1:3::/64");
        // IPv4, bare or with a port, and IPv4-mapped IPv6 are the IPv4 /32.
        assert_eq!(ip_bucket("203.0.113.9"), "203.0.113.9");
        assert_eq!(ip_bucket("203.0.113.9:8080"), "203.0.113.9");
        assert_eq!(ip_bucket("::ffff:203.0.113.9"), "203.0.113.9");
        assert_eq!(ip_bucket("[::ffff:203.0.113.9]:8080"), "203.0.113.9");
        assert_eq!(ip_bucket(" "), UNKNOWN_IP);
    }

    /// Drives the real route limiter: a client rotating interface ids
    /// within its /64 spends one budget, and a client in the next /64 has
    /// its own.
    #[tokio::test]
    async fn apply_route_limit_charges_an_ipv6_client_per_64() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::new();
        for suffix in ["1", "2"] {
            let msg = msg_with("create", "", &format!("2001:db8:1:2::{suffix}"));
            assert!(
                apply_route_limit(&limiter, &ctx, &msg, LimitKey::Ip, "auth", TWO_PER_MINUTE)
                    .await
                    .is_none()
            );
        }
        let rotated = msg_with("create", "", "2001:db8:1:2:dead:beef:0:3");
        assert!(
            apply_route_limit(
                &limiter,
                &ctx,
                &rotated,
                LimitKey::Ip,
                "auth",
                TWO_PER_MINUTE
            )
            .await
            .is_some(),
            "a third address in the same /64 must hit the /64's limit"
        );
        let neighbour = msg_with("create", "", "2001:db8:1:3::1");
        assert!(
            apply_route_limit(
                &limiter,
                &ctx,
                &neighbour,
                LimitKey::Ip,
                "auth",
                TWO_PER_MINUTE
            )
            .await
            .is_none(),
            "a different /64 has its own bucket"
        );
    }

    /// A dual-stack listener reports an IPv4 peer as `::ffff:a.b.c.d`; that
    /// peer must spend the same budget as when it arrives as plain IPv4.
    #[tokio::test]
    async fn apply_route_limit_charges_ipv4_mapped_as_ipv4() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::new();
        for remote in ["198.51.100.7", "::ffff:198.51.100.7"] {
            let msg = msg_with("create", "", remote);
            assert!(
                apply_route_limit(&limiter, &ctx, &msg, LimitKey::Ip, "auth", TWO_PER_MINUTE)
                    .await
                    .is_none()
            );
        }
        let again = msg_with("create", "", "198.51.100.7");
        assert!(
            apply_route_limit(&limiter, &ctx, &again, LimitKey::Ip, "auth", TWO_PER_MINUTE)
                .await
                .is_some()
        );
    }

    const TWO_PER_MINUTE: RateLimit = RateLimit {
        max_requests: 2,
        window: Duration::from_secs(60),
    };

    #[tokio::test]
    async fn apply_route_limit_limits_an_ip_bucket() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::new();
        let msg = msg_with("create", "", "9.9.9.9");
        // First two proceed, the third is the 429.
        for _ in 0..2 {
            assert!(
                apply_route_limit(&limiter, &ctx, &msg, LimitKey::Ip, "auth", TWO_PER_MINUTE)
                    .await
                    .is_none()
            );
        }
        assert!(
            apply_route_limit(&limiter, &ctx, &msg, LimitKey::Ip, "auth", TWO_PER_MINUTE)
                .await
                .is_some()
        );
    }

    /// A user-keyed bucket has nothing to charge for an anonymous caller, so
    /// the request proceeds and spends nothing; a caller with a user is
    /// charged.
    #[tokio::test]
    async fn apply_route_limit_skips_a_user_bucket_for_an_anonymous_caller() {
        let ctx = TestCtx;
        let limiter = UserRateLimiter::new();
        let anon = msg_with("update", "", "");
        for _ in 0..3 {
            assert!(apply_route_limit(
                &limiter,
                &ctx,
                &anon,
                LimitKey::User,
                "auth_write",
                TWO_PER_MINUTE
            )
            .await
            .is_none());
        }
        let user = msg_with("update", "u1", "");
        for _ in 0..2 {
            assert!(apply_route_limit(
                &limiter,
                &ctx,
                &user,
                LimitKey::User,
                "auth_write",
                TWO_PER_MINUTE
            )
            .await
            .is_none());
        }
        assert!(apply_route_limit(
            &limiter,
            &ctx,
            &user,
            LimitKey::User,
            "auth_write",
            TWO_PER_MINUTE
        )
        .await
        .is_some());
    }

    // -- SharedCounters ----------------------------------------------------
    //
    // `UserRateLimiter::count` uses them on wasm32 only. They take the time as
    // an argument, so these tests need no clock and run on every target.

    const BEGIN: i64 = 1_000_000;

    const ONE_A_MINUTE: RateLimit = RateLimit {
        max_requests: 1,
        window: Duration::from_secs(60),
    };

    /// The auth tables, seen as a block that may write them. What is deferred
    /// waits for [`take_for_test`].
    async fn counting_ctx() -> TestContext {
        queue_for_test();
        TestContext::with_auth().await.running_as(AUTH_BLOCK_ID)
    }

    /// The keys in the table, in order.
    async fn stored_keys(ctx: &TestContext) -> Vec<String> {
        let mut keys: Vec<String> = db_read::list_every(ctx, rate_limits::TABLE, vec![])
            .await
            .expect("read the counters")
            .into_iter()
            .map(|row| row.data["key"].as_str().expect("a key").to_string())
            .collect();
        keys.sort();
        keys
    }

    /// The first request over the limit is the last one the database hears of.
    /// From then on the client is refused from memory, is told each time how
    /// long it still has to wait, and is counted again in the first second
    /// after its window.
    #[tokio::test]
    async fn a_client_over_its_limit_costs_no_statement_until_its_window_ends() {
        let ctx = CountingDbContext::new(counting_ctx().await);
        let counters = SharedCounters::default();

        for (after, outcome, statements) in [
            (0, CountOutcome::Allowed(0), 1),
            (10, CountOutcome::Limited(50), 1),
            (10, CountOutcome::Limited(50), 0),
            (11, CountOutcome::Limited(49), 0),
            (59, CountOutcome::Limited(1), 0),
            (60, CountOutcome::Allowed(0), 1),
            (61, CountOutcome::Limited(59), 1),
        ] {
            let before = ctx.calls();
            assert_eq!(
                counters
                    .count(&ctx, "client", "test", ONE_A_MINUTE, BEGIN + after)
                    .await,
                outcome,
                "after {after} seconds"
            );
            assert_eq!(ctx.calls() - before, statements, "after {after} seconds");
        }
        set_mode(DeferMode::Spawn);
    }

    /// Being over one limit says nothing about another client, about another
    /// category, or about a limit that has been changed since.
    #[tokio::test]
    async fn a_refusal_holds_for_one_client_one_category_and_one_limit() {
        let ctx = counting_ctx().await;
        let counters = SharedCounters::default();
        let ask = |identity: &'static str, category: &'static str, limit: RateLimit| {
            counters.count(&ctx, identity, category, limit, BEGIN)
        };

        assert_eq!(
            ask("client", "test", ONE_A_MINUTE).await,
            CountOutcome::Allowed(0)
        );
        assert_eq!(
            ask("client", "test", ONE_A_MINUTE).await,
            CountOutcome::Limited(60)
        );
        assert_eq!(
            ask("other", "test", ONE_A_MINUTE).await,
            CountOutcome::Allowed(0)
        );
        assert_eq!(
            ask("client", "other", ONE_A_MINUTE).await,
            CountOutcome::Allowed(0)
        );
        let raised = RateLimit {
            max_requests: 5,
            ..ONE_A_MINUTE
        };
        // The third request of the window that is still open.
        assert_eq!(
            ask("client", "test", raised).await,
            CountOutcome::Allowed(2)
        );
        set_mode(DeferMode::Spawn);
    }

    /// A limit that was changed and changed back is a new one: the table is
    /// asked, and not what was remembered before.
    #[tokio::test]
    async fn a_changed_limit_ends_what_was_remembered() {
        let ctx = CountingDbContext::new(counting_ctx().await);
        let counters = SharedCounters::default();
        let raised = RateLimit {
            max_requests: 5,
            ..ONE_A_MINUTE
        };
        for (limit, outcome, statements) in [
            (ONE_A_MINUTE, CountOutcome::Allowed(0), 1),
            (ONE_A_MINUTE, CountOutcome::Limited(60), 1),
            (ONE_A_MINUTE, CountOutcome::Limited(60), 0),
            (raised, CountOutcome::Allowed(2), 1),
            (ONE_A_MINUTE, CountOutcome::Limited(60), 1),
        ] {
            let before = ctx.calls();
            assert_eq!(
                counters.count(&ctx, "client", "test", limit, BEGIN).await,
                outcome
            );
            assert_eq!(ctx.calls() - before, statements, "{limit:?}");
        }
        set_mode(DeferMode::Spawn);
    }

    /// An isolate remembers a bounded number of clients. One it has no room
    /// for is refused by the table each time, until the windows of others have
    /// ended.
    #[tokio::test]
    async fn a_client_the_memory_has_no_room_for_is_refused_by_the_table() {
        let ctx = CountingDbContext::new(counting_ctx().await);
        let counters = SharedCounters::default();
        for i in 0..MAX_REFUSED {
            counters.remember(format!("{i}:test"), ONE_A_MINUTE, BEGIN + 60, BEGIN);
        }

        for (after, outcome, statements) in [
            (30, CountOutcome::Allowed(0), 1),
            (30, CountOutcome::Limited(60), 1),
            (59, CountOutcome::Limited(31), 1),
            (60, CountOutcome::Limited(30), 1),
            (61, CountOutcome::Limited(29), 0),
        ] {
            let before = ctx.calls();
            assert_eq!(
                counters
                    .count(&ctx, "client", "test", ONE_A_MINUTE, BEGIN + after)
                    .await,
                outcome,
                "after {after} seconds"
            );
            assert_eq!(ctx.calls() - before, statements, "after {after} seconds");
        }
        set_mode(DeferMode::Spawn);
    }

    /// A count that fails is neither an allowance nor a refusal, and the log
    /// says which limit it was, not who asked.
    #[tokio::test]
    async fn a_request_that_cannot_be_counted_is_reported() {
        let ctx = FailingDbOpContext::new(
            counting_ctx().await,
            vec![("database.upsert", rate_limits::TABLE)],
        );
        let log = CapturedEvents::install();
        assert_eq!(
            SharedCounters::default()
                .count(&ctx, "192.0.2.7", "test", ONE_A_MINUTE, BEGIN)
                .await,
            CountOutcome::NotCounted
        );

        let warnings: Vec<_> = log
            .events()
            .into_iter()
            .filter(|event| event.level == tracing::Level::WARN)
            .collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].fields["category"], "test");
        assert!(
            !format!("{warnings:?}").contains("192.0.2.7"),
            "{warnings:?}"
        );
        assert!(take_for_test().is_empty(), "a clean-up would fail as well");
        set_mode(DeferMode::Spawn);
    }

    /// The first count of an hour has old counters removed once the response
    /// is out; until then, and for the rest of the hour, nothing is.
    #[tokio::test]
    async fn an_isolate_removes_old_counters_after_a_response_once_an_hour() {
        let ctx = counting_ctx().await;
        rate_limits::windowed_increment(&ctx, "old:test", BEGIN - 86_401, ONE_A_MINUTE.window)
            .await
            .expect("an old counter");
        let counters = SharedCounters::default();
        let count_after =
            |seconds: i64| counters.count(&ctx, "client", "test", ONE_A_MINUTE, BEGIN + seconds);

        assert_eq!(count_after(0).await, CountOutcome::Allowed(0));
        assert_eq!(stored_keys(&ctx).await, ["client:test", "old:test"]);
        let tasks = take_for_test();
        assert_eq!(tasks.len(), 1);
        for task in tasks {
            task.await;
        }
        assert_eq!(stored_keys(&ctx).await, ["clean-up", "client:test"]);

        assert_eq!(count_after(3_599).await, CountOutcome::Allowed(0));
        assert!(take_for_test().is_empty(), "asked twice within the hour");
        assert_eq!(count_after(3_600).await, CountOutcome::Limited(59));
        assert_eq!(take_for_test().len(), 1);
        set_mode(DeferMode::Spawn);
    }

    /// The mail block counts in a task that runs after the response itself,
    /// with no request left to defer to: the clean-up runs there. One that
    /// fails is a line in the log, and the request is answered as counted.
    #[tokio::test]
    async fn a_count_after_the_response_removes_old_counters_itself() {
        let ctx = TestContext::with_auth().await.running_as(AUTH_BLOCK_ID);
        set_mode(DeferMode::Queued);
        rate_limits::windowed_increment(&ctx, "old:test", BEGIN - 86_401, ONE_A_MINUTE.window)
            .await
            .expect("an old counter");

        let failing = FailingDbOpContext::new(
            ctx.clone(),
            vec![("database.delete_where_count", rate_limits::TABLE)],
        );
        let log = CapturedEvents::install();
        assert_eq!(
            SharedCounters::default()
                .count(&failing, "client", "test", ONE_A_MINUTE, BEGIN - 3_600)
                .await,
            CountOutcome::Allowed(0)
        );
        let warnings = log
            .events()
            .iter()
            .filter(|event| event.level == tracing::Level::WARN)
            .count();
        assert_eq!(warnings, 1, "{:?}", log.events());
        assert_eq!(
            stored_keys(&ctx).await,
            ["clean-up", "client:test", "old:test"]
        );

        assert_eq!(
            SharedCounters::default()
                .count(&ctx, "client", "test", ONE_A_MINUTE, BEGIN)
                .await,
            CountOutcome::Allowed(0)
        );
        assert_eq!(stored_keys(&ctx).await, ["clean-up", "client:test"]);
        set_mode(DeferMode::Spawn);
    }
}

// On wasm32 the counter is the database's windowed upsert, and the tests above
// cover what the limiter makes of its answer. The upsert itself is checked on
// every backend by wafer-run's shared database suite: on SQLite and PostgreSQL
// in wafer-run, on sql.js by `impresspress-browser`'s `sql_js_conformance`, and
// on D1 by the `d1-conformance` scenario of `scripts/miniflare-outage`.

#[cfg(test)]
mod rate_limited_response_tests {
    use super::*;

    /// The `"[code] message"` prefix `errors.rs`'s doc comment calls gone
    /// survived here, because this response hand-builds its `WaferError` to
    /// attach `Retry-After` and so carried no `error.code` detail meta — the
    /// prefix was its only machine-readable code. It now carries the detail
    /// code every other refusal in this repo carries, and the message is
    /// human-only.
    #[tokio::test]
    async fn the_429_carries_a_detail_code_and_no_bracket_prefix() {
        let out = rate_limited_response(42);
        match out.collect_buffered().await {
            Err(wafer_run::TerminalNotResponse::Error(e)) => {
                assert_eq!(
                    e.detail_code(),
                    Some(super::super::errors::ErrorCode::RateLimitExceeded.as_str())
                );
                assert!(
                    !e.message.starts_with('['),
                    "message must not carry the old bracket-code prefix, got {:?}",
                    e.message
                );
                assert_eq!(wafer_block::http_codec::resolve_error_status(&e), 429);
            }
            other => panic!("expected an error terminal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn the_429_still_carries_retry_after() {
        let headers = wafer_block::http_codec::collect_http_response(rate_limited_response(42))
            .await
            .headers;
        assert!(
            headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("Retry-After") && v == "42"),
            "Retry-After must survive, got {headers:?}"
        );
    }
}
