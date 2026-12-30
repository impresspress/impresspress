//! The site's address, and what a site decides from it.
//!
//! `WAFER_RUN_SHARED__FRONTEND_URL` holds the address people open the site at.
//! This module is the only reader of that setting. Everything that depends on
//! it asks here: what a link followed from outside the site starts with
//! ([`link_origin`]), whether the site's cookies are `Secure`
//! ([`cookies_are_secure`]), which pages are its own
//! ([`is_page_of_this_site`]), and who issues its tokens
//! ([`crate::crypto::expected_issuer`]).
//!
//! | Address setting | Visitor | Cookies | Links |
//! |---|---|---|---|
//! | `https://…` | anybody | `Secure` | the setting |
//! | `http://` and not loopback | anybody | not `Secure` | the setting |
//! | `http://` and loopback | on the server's own machine | not `Secure` | the setting |
//! | not set or not usable | on the server's own machine | not `Secure` | `http://` and the `Host` |
//! | not set, not usable, or `http://` and loopback | anywhere else | `Secure` | [`NoAddress`] |
//!
//! "Loopback" is what a machine calls itself: `localhost`, a name under
//! `.localhost`, `127.0.0.0/8`, `[::1]`, and the two addresses a server that
//! listens everywhere prints, `0.0.0.0` and `[::]`; in any case, with or
//! without a port and a trailing dot. A loopback address in the setting says
//! where the site is for somebody on that machine and nothing about anybody
//! else, so for them it counts as not set.
//!
//! A visitor is on the server's own machine when the request's `Host` is
//! loopback and the page the request comes from is not elsewhere. `Host` alone
//! does not say: a proxy in front of the site often puts its own `127.0.0.1`
//! there. The page is `Origin`, else `Referer`. A request that names none
//! (`curl`, an address somebody typed) goes by its `Host`, and so does one from
//! a page that `Sec-Fetch-Site` calls another site's, because that page does
//! not say where this site is open.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::Host;
use wafer_core::clients::config as config_client;
use wafer_run::{context::Context, Message, OutputStream, WaferError};

use crate::{
    blocks::errors::{error_response, ErrorCode},
    config_vars::{FRONTEND_URL_KEY, FRONTEND_URL_NAME},
};

/// An address the links of this site can start with: `scheme://host[:port]`,
/// in lower case, without the scheme's own port and without a trailing slash.
///
/// Every value has passed [`Self::parse`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteOrigin {
    text: String,
    is_loopback: bool,
}

impl SiteOrigin {
    /// `raw` as a site's address, or why it cannot be one, as the end of a
    /// sentence that starts with the setting's name.
    ///
    /// `https://` takes any host, one in a private network included. `http://`
    /// takes a host that only a home or office network, or the machine itself,
    /// can reach: a loopback, private, link-local or shared (`100.64.0.0/10`)
    /// address, a name of one label, and a name with one of
    /// [`LOCAL_ENDINGS`]. A cloud provider's metadata endpoint is no site's
    /// address, whatever the scheme.
    ///
    /// A name is kept as browsers send it in `Host`: in lower case, and with
    /// letters outside ASCII in their `xn--` form. It then consists of letters,
    /// digits, `-`, `_` and dots, so the address can stand in a header and in
    /// the HTML of a mail as it is.
    pub fn parse(raw: &str) -> Result<Self, String> {
        const NOT_AN_ADDRESS: &str = "must be an address such as https://example.com";
        // `Url::parse` drops line breaks and tabs instead of refusing them.
        if raw.chars().any(char::is_control) {
            return Err("must not contain control characters".into());
        }
        let url = url::Url::parse(raw).map_err(|_| NOT_AN_ADDRESS)?;
        let (Some(host), "https" | "http") = (url.host(), url.scheme()) else {
            return Err(NOT_AN_ADDRESS.into());
        };
        let in_a_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        if matches!(host, Host::Domain(name) if !name.chars().all(in_a_name)) {
            return Err(NOT_AN_ADDRESS.into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("must not contain a user name or a password".into());
        }
        if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
            return Err("must end after the host and port, without a path or a query".into());
        }
        if is_metadata_endpoint(&host) {
            return Err("must not be a cloud metadata endpoint".into());
        }
        let is_loopback = is_loopback(&host);
        if url.scheme() == "http" && !is_loopback && !is_on_a_local_network(&host) {
            return Err(
                "must start with https://, because http:// is only for an IP address or a name \
                 in a home or office network, such as 192.168.1.5 or nas.lan"
                    .into(),
            );
        }
        Ok(Self {
            text: origin_of(&url),
            is_loopback,
        })
    }

    /// `scheme://host[:port]`. A path that starts with `/` goes behind it.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// `host[:port]`.
    fn host(&self) -> &str {
        self.text.split_once("://").map_or("", |(_, host)| host)
    }

    pub fn is_https(&self) -> bool {
        self.text.starts_with("https://")
    }

    /// Whether the host is loopback (the module docs say which hosts are).
    pub fn is_loopback(&self) -> bool {
        self.is_loopback
    }
}

/// `scheme://host[:port]` of `url`, as a browser writes it in `Origin`.
fn origin_of(url: &url::Url) -> String {
    url.origin().ascii_serialization()
}

/// The endings of names that no public registry gives out. RFC 6762 (Appendix
/// G) lists the ones private networks use beside its own `.local`; `.home.arpa`
/// is RFC 8375's, `.localhost` and `.test` are RFC 6761's.
const LOCAL_ENDINGS: &[&str] = &[
    ".local",
    ".internal",
    ".intranet",
    ".private",
    ".corp",
    ".home",
    ".lan",
    ".home.arpa",
    ".localhost",
    ".test",
];

/// Where a cloud machine reads its own credentials, by address. By name:
/// [`crate::ssrf::is_cloud_metadata_host`].
const METADATA_ADDRESSES: &[IpAddr] = &[
    IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
    IpAddr::V4(Ipv4Addr::new(100, 100, 100, 200)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)),
];

fn is_metadata_endpoint(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(name) => crate::ssrf::is_cloud_metadata_host(name),
        Host::Ipv4(ip) => METADATA_ADDRESSES.contains(&IpAddr::V4(*ip)),
        // `to_canonical` reads an IPv4 address that is written as an IPv6 one.
        Host::Ipv6(ip) => METADATA_ADDRESSES.contains(&ip.to_canonical()),
    }
}

fn is_loopback(host: &Host<&str>) -> bool {
    let listens_everywhere = match host {
        Host::Domain(_) => false,
        Host::Ipv4(ip) => ip.is_unspecified(),
        Host::Ipv6(ip) => ip.is_unspecified(),
    };
    listens_everywhere || keeps_secure_cookies(host)
}

/// Whether a browser keeps a `Secure` cookie from a page at `http://{host}`:
/// only from its own machine, and not from the two addresses that also lead
/// there, `0.0.0.0` and `[::]`.
///
/// Safari does so since version 27. No request says that it comes from an older
/// one, so nothing here looks for it.
fn keeps_secure_cookies(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(name) => crate::ssrf::is_loopback_host(name),
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
    }
}

fn is_on_a_local_network(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(name) => {
            let name = name.trim_end_matches('.');
            !name.contains('.') || LOCAL_ENDINGS.iter().any(|ending| name.ends_with(ending))
        }
        Host::Ipv4(ip) => {
            let is_shared = matches!(ip.octets(), [100, 64..=127, ..]);
            ip.is_private() || ip.is_link_local() || is_shared
        }
        Host::Ipv6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// What the setting holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteAddress {
    Set(SiteOrigin),
    Unset,
    /// A value no link can start with, and why. The site goes on as with
    /// [`Self::Unset`].
    Invalid(String),
}

impl SiteAddress {
    fn of(value: &str) -> Self {
        if value.is_empty() {
            return Self::Unset;
        }
        match SiteOrigin::parse(value) {
            Ok(origin) => Self::Set(origin),
            Err(why) => Self::Invalid(why),
        }
    }

    /// The address when it is one for everybody, whatever machine they are on.
    /// `http://` on loopback is not.
    fn for_everybody(&self) -> Option<&SiteOrigin> {
        match self {
            Self::Set(origin) if origin.is_https() || !origin.is_loopback() => Some(origin),
            Self::Set(_) | Self::Unset | Self::Invalid(_) => None,
        }
    }
}

/// The value rule of the setting ([`crate::config_vars::ConfigValueRule`]):
/// empty, or an address [`SiteOrigin::parse`] takes.
pub(crate) fn check_setting(value: &str) -> Result<(), String> {
    match SiteAddress::of(value) {
        SiteAddress::Set(_) | SiteAddress::Unset => Ok(()),
        SiteAddress::Invalid(why) => Err(why),
    }
}

/// The refusal where a link is needed and the site has no address to start it
/// with. It says what to set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "This site has no public address yet. Set {FRONTEND_URL_KEY} to its address, for example \
     https://example.com."
)]
pub struct NoAddress;

impl NoAddress {
    /// The refusal as the answer to a request.
    pub fn response(self) -> OutputStream {
        error_response(ErrorCode::ConfigurationError, &self.to_string())
    }
}

/// The site's address as it is configured.
///
/// The value is checked here too, not only where it is saved: one from the
/// process environment, or one the consumer of a Worker forwards, comes here
/// without having been saved.
pub async fn configured(ctx: &dyn Context) -> Result<SiteAddress, WaferError> {
    Ok(SiteAddress::of(&setting(ctx).await?))
}

/// `host[:port]` of the site's address, when that is one for everybody.
pub async fn host_for_everybody(ctx: &dyn Context) -> Result<Option<String>, WaferError> {
    let address = configured(ctx).await?;
    Ok(address
        .for_everybody()
        .map(|origin| origin.host().to_string()))
}

async fn setting(ctx: &dyn Context) -> Result<String, WaferError> {
    config_client::get_default(ctx, FRONTEND_URL_KEY, "").await
}

/// What a link starts with that somebody follows from outside the site: from
/// a mail, a payment page or a sign-in provider.
///
/// The outer error is a setting that could not be read.
pub async fn link_origin(
    ctx: &dyn Context,
    msg: &Message,
) -> Result<Result<SiteOrigin, NoAddress>, WaferError> {
    let address = configured(ctx).await?;
    if let Some(origin) = address.for_everybody() {
        return Ok(Ok(origin.clone()));
    }
    Ok(match (own_machine(msg), address) {
        (Some(_), SiteAddress::Set(origin)) => Ok(origin),
        (Some(host), SiteAddress::Unset | SiteAddress::Invalid(_)) => Ok(host),
        (None, _) => Err(NoAddress),
    })
}

/// Whether the cookies this request is answered with are `Secure`.
pub async fn cookies_are_secure(ctx: &dyn Context, msg: &Message) -> Result<bool, WaferError> {
    Ok(are_secure(&configured(ctx).await?, msg))
}

fn are_secure(address: &SiteAddress, msg: &Message) -> bool {
    is_https(address, own_machine(msg))
}

/// Whether this site is on https, as far as its address and the request's
/// `Host` say.
///
/// For an answer that pages of other origins may ask for. The page such a
/// request comes from says nothing about this site, and not every browser says
/// that it is another site's, so it has no say here.
pub async fn is_on_https(ctx: &dyn Context, msg: &Message) -> Result<bool, WaferError> {
    Ok(is_https(&configured(ctx).await?, loopback_host(msg)))
}

/// The meta key an adapter sets to the scheme of the URL it was called with,
/// `https` or `http`. A Worker and the browser runtime have that URL. The
/// native server does not: its listener speaks http, and a proxy in front of
/// it may speak https. No header becomes this key, so no client can send it.
pub const META_REQ_SCHEME: &str = "req.scheme";

/// Where a document that describes this site says that the site is.
pub struct DescribedAt {
    /// `scheme://host[:port]`, or `None` when nothing says which scheme is in
    /// use. An address relative to the document's own is right then.
    pub known: Option<String>,
    /// The same for an address that may not be relative: where the scheme is
    /// not known, the one the native listener speaks.
    pub absolute: String,
}

/// Where the site is, for a document that `msg` asks for: at its address when
/// that is one for everybody, and otherwise at the request's `Host`.
///
/// The scheme beside `Host` is the one of the URL that the adapter was called
/// with, else what a proxy says in `X-Forwarded-Proto`, else http for a
/// loopback `Host`. Whoever sends that header himself changes only the answer
/// that he gets, so that answer must not be cached for others.
pub async fn described_at(ctx: &dyn Context, msg: &Message) -> Result<DescribedAt, WaferError> {
    let address = configured(ctx).await?;
    let known = match address.for_everybody() {
        Some(origin) => Some(origin.as_str().to_string()),
        None => scheme_in_use(msg)
            .and_then(|scheme| origin_at_host(scheme, msg))
            .or_else(|| loopback_host(msg).map(|origin| origin.text)),
    };
    let absolute = known
        .clone()
        .or_else(|| origin_at_host("http", msg))
        .unwrap_or_default();
    Ok(DescribedAt { known, absolute })
}

/// The scheme the request came with, as far as somebody says so.
fn scheme_in_use(msg: &Message) -> Option<&'static str> {
    let said = match msg.get_meta(META_REQ_SCHEME) {
        "" => msg.header("x-forwarded-proto"),
        scheme => scheme,
    };
    // Each proxy adds its own to the list: the first is the visitor's.
    let first = said.split(',').next().unwrap_or_default().trim();
    ["https", "http"]
        .into_iter()
        .find(|scheme| first.eq_ignore_ascii_case(scheme))
}

fn origin_at_host(scheme: &str, msg: &Message) -> Option<String> {
    let url = url::Url::parse(&format!("{scheme}://{}", msg.header("host"))).ok()?;
    url.host().is_some().then(|| origin_of(&url))
}

/// What `address` says for everybody, and otherwise https for every visitor
/// who is not `on_own_machine`.
fn is_https(address: &SiteAddress, on_own_machine: Option<SiteOrigin>) -> bool {
    match address.for_everybody() {
        Some(origin) => origin.is_https(),
        None => on_own_machine.is_none(),
    }
}

/// `http://` and the request's `Host`, where the setting would take that.
fn requested_host(msg: &Message) -> Option<SiteOrigin> {
    SiteOrigin::parse(&format!("http://{}", msg.header("host"))).ok()
}

fn loopback_host(msg: &Message) -> Option<SiteOrigin> {
    requested_host(msg).filter(SiteOrigin::is_loopback)
}

/// `http://` and the request's `Host`, when the visitor is on the server's own
/// machine.
fn own_machine(msg: &Message) -> Option<SiteOrigin> {
    let page = page_of(msg);
    let host = page.as_ref().and_then(url::Url::host);
    let page_is_elsewhere = host.is_some_and(|host| !is_loopback(&host));
    loopback_host(msg).filter(|_| !page_is_elsewhere)
}

/// The page that sent this request: `Origin`, else `Referer`. `None` when the
/// request names none, and when `Sec-Fetch-Site` calls it another site's.
fn page_of(msg: &Message) -> Option<url::Url> {
    let fetch_site = msg.header("sec-fetch-site").to_ascii_lowercase();
    if !matches!(fetch_site.as_str(), "" | "none" | "same-origin") {
        return None;
    }
    let page = ["origin", "referer"]
        .into_iter()
        .map(|name| msg.header(name))
        .find(|page| !page.is_empty())?;
    url::Url::parse(page).ok()
}

/// Whether `page`, an `Origin` or a `Referer`, is at this site's address: the
/// scheme, the host and the port are the same. [`crate::csrf::request_origin`]
/// asks where `Host` does not say so, which a proxy may have replaced.
///
/// Only an address that holds for everybody counts. One on loopback names
/// whatever runs there on the visitor's machine.
pub async fn is_page_of_this_site(ctx: &dyn Context, page: &str) -> Result<bool, WaferError> {
    let Ok(page) = url::Url::parse(page) else {
        return Ok(false);
    };
    let address = configured(ctx).await?;
    Ok(address
        .for_everybody()
        .is_some_and(|address| address.as_str() == origin_of(&page)))
}

/// Whether the key of a site may be sent from the page this request comes from:
/// that page is on https, or on plain http on the browser's own machine.
///
/// It goes by `Origin` alone, which the browser writes. A request without one
/// is refused. A proxy can have changed `Host`, and an address setting with
/// `http://` counts for signing in to an account, and not here.
#[cfg(feature = "block-site")]
pub(crate) fn key_may_travel(msg: &Message) -> bool {
    url::Url::parse(msg.header("origin")).is_ok_and(|page| match page.scheme() {
        "https" => true,
        "http" => page.host().is_some_and(|host| keeps_secure_cookies(&host)),
        _ => false,
    })
}

/// What to tell somebody whose browser would not keep the session it asks for:
/// the page is on plain http, not on the browser's own machine, and the site's
/// cookies are `Secure`. `None` when it would keep it, for a request that names
/// no page, and for another site's page.
///
/// The page's own address is proposed for the setting where the setting takes
/// it and `Host` is the same. Otherwise a proxy has replaced `Host`, or the
/// page is another site's after all.
pub async fn sign_in_needs_https(
    ctx: &dyn Context,
    msg: &Message,
) -> Result<Option<String>, WaferError> {
    let Some(page) = page_of(msg).filter(|page| page.scheme() == "http") else {
        return Ok(None);
    };
    if page.host().is_some_and(|host| keeps_secure_cookies(&host)) {
        return Ok(None);
    }
    let address = configured(ctx).await?;
    if !are_secure(&address, msg) {
        return Ok(None);
    }
    if let Some(https) = address.for_everybody() {
        return Ok(Some(format!("Open {} to sign in.", https.as_str())));
    }
    let Ok(page) = SiteOrigin::parse(&origin_of(&page)) else {
        return Ok(Some("Open this site over https to sign in.".to_string()));
    };
    let address_to_set = if requested_host(msg).as_ref() == Some(&page) {
        format!("{FRONTEND_URL_KEY}={}", page.as_str())
    } else {
        format!("{FRONTEND_URL_KEY} to it")
    };
    let mut what_to_do = format!(
        "Signing in over http needs this site's address. Set {address_to_set} in the server's \
         environment and start it again, or open the site over https."
    );
    // The environment does not replace an address that works and that an
    // administrator has saved, and this page lets nobody in to change it.
    if matches!(address, SiteAddress::Set(_)) {
        what_to_do.push_str(&format!(
            " An address that an administrator has saved in the settings stays: change it there, \
             as \"{FRONTEND_URL_NAME}\", on the server's own machine at http://localhost:<port>."
        ));
    }
    Ok(Some(what_to_do))
}

/// Name an address the site cannot use in the log. For the start of the site
/// (`blocks::auth::service`), so the line comes once.
///
/// A value of this process's environment has been named by then, by the seeder
/// that would have stored it (`platform_state::variables::seed_and_load`).
/// This is for a stored value, and for one that a Worker's consumer forwards.
pub(crate) async fn log_unusable_address(ctx: &dyn Context) -> Result<(), WaferError> {
    let value = setting(ctx).await?;
    let SiteAddress::Invalid(why) = SiteAddress::of(&value) else {
        return Ok(());
    };
    if std::env::var(FRONTEND_URL_KEY).is_ok_and(|exported| exported == value) {
        return Ok(());
    }
    tracing::error!(
        key = FRONTEND_URL_KEY,
        reason = %why,
        "the site cannot use the address in this setting, and goes on as if none were set"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{MessageCapture, TestContext};

    /// The server's own machine, as browsers and tools spell it.
    const OWN_MACHINE: [&str; 10] = [
        "localhost",
        "localhost:8090",
        "LOCALHOST:8090",
        "localhost.:8090",
        "shop.localhost:8090",
        "127.0.0.1:8090",
        "127.8.8.8",
        "[::1]:8090",
        "0.0.0.0:8090",
        "[::]:8090",
    ];

    /// Every other `Host`, a missing one and ones no browser sends included.
    const ELSEWHERE: [&str; 9] = [
        "app.example",
        "192.168.1.5:8090",
        "localhost.example.com",
        "notlocalhost:8090",
        "localhost:8090@app.example",
        "app.example#@localhost",
        "localhost:8090/app.example",
        "a\"b.localhost:8090",
        "",
    ];

    /// Values that are no address for a site.
    const UNUSABLE: [&str; 2] = ["https://app.example/shop", "http://app.example"];

    /// What a request from a page of this site says about it when the page is
    /// open on another machine.
    const PAGES_ELSEWHERE: [&[(&str, &str)]; 5] = [
        &[("origin", "https://app.example")],
        &[("origin", "http://192.168.1.5:8090")],
        &[("referer", "https://app.example/b/auth/login?next=/")],
        &[
            ("origin", "https://app.example"),
            ("referer", "http://localhost:8090/"),
        ],
        &[
            ("sec-fetch-site", "same-origin"),
            ("referer", "https://app.example/"),
        ],
    ];

    async fn site(address: Option<&str>) -> TestContext {
        let mut site = TestContext::new()
            .await
            .running_as(crate::blocks::auth_ui::AUTH_UI_BLOCK_ID);
        if let Some(address) = address {
            site.set_config(FRONTEND_URL_KEY, address);
        }
        site
    }

    /// A request with these headers, those with an empty value left out.
    fn request(headers: &[(&str, &str)]) -> Message {
        let mut msg = Message::new("http.request");
        for (name, value) in headers.iter().filter(|(_, value)| !value.is_empty()) {
            msg.set_meta(format!("http.header.{name}"), *value);
        }
        msg
    }

    /// What the site decides for a request to `host` that names no page:
    /// whether its cookies are `Secure`, and what its links start with.
    async fn decide(site: &TestContext, host: &str) -> (bool, Result<String, NoAddress>) {
        decide_for(site, host, &[]).await
    }

    /// [`decide`] for a request with the headers `page` as well.
    async fn decide_for(
        site: &TestContext,
        host: &str,
        page: &[(&str, &str)],
    ) -> (bool, Result<String, NoAddress>) {
        let msg = request(&[&[("host", host)], page].concat());
        (
            cookies_are_secure(site, &msg).await.expect("the setting"),
            link_origin(site, &msg)
                .await
                .expect("the setting")
                .map(|origin| origin.as_str().to_string()),
        )
    }

    // -- One test per line of the table in the module docs -----------------

    #[tokio::test]
    async fn an_https_address_holds_at_every_host() {
        let site = site(Some("https://app.example")).await;
        for host in OWN_MACHINE.into_iter().chain(ELSEWHERE) {
            let decided = decide(&site, host).await;
            assert_eq!(decided, (true, Ok("https://app.example".into())), "{host}");
        }
    }

    #[tokio::test]
    async fn an_http_address_in_a_network_holds_at_every_host() {
        let site = site(Some("http://192.168.1.5:8090")).await;
        for host in OWN_MACHINE.into_iter().chain(ELSEWHERE) {
            let decided = decide(&site, host).await;
            let expected = (false, Ok("http://192.168.1.5:8090".into()));
            assert_eq!(decided, expected, "{host}");
        }
    }

    #[tokio::test]
    async fn an_http_address_on_loopback_holds_on_the_own_machine() {
        for address in [
            "http://localhost:5173",
            "http://[::1]:8090",
            "http://0.0.0.0:8090",
        ] {
            let site = site(Some(address)).await;
            for host in OWN_MACHINE {
                let decided = decide(&site, host).await;
                assert_eq!(decided, (false, Ok(address.into())), "{address}, {host}");
            }
        }
    }

    #[tokio::test]
    async fn without_an_address_the_own_machine_is_the_address() {
        for address in [None].into_iter().chain(UNUSABLE.map(Some)) {
            let site = site(address).await;
            for host in OWN_MACHINE {
                let decided = decide(&site, host).await;
                let expected = (false, Ok(format!("http://{}", host.to_lowercase())));
                assert_eq!(decided, expected, "{address:?}, {host}");
            }
        }
    }

    #[tokio::test]
    async fn elsewhere_the_host_is_never_the_address() {
        let loopback = [
            None,
            Some("http://localhost:5173"),
            Some("http://[::1]:8090"),
            Some("http://[::]:8090"),
        ];
        for address in loopback.into_iter().chain(UNUSABLE.map(Some)) {
            let site = site(address).await;
            for host in ELSEWHERE {
                let decided = decide(&site, host).await;
                assert_eq!(decided, (true, Err(NoAddress)), "{address:?}, {host:?}");
            }
        }
    }

    // -- Who is on the server's own machine --------------------------------

    /// A proxy in front of the site often puts its own address in `Host`. The
    /// page a visitor is on says where they are, and an address that holds for
    /// everybody holds for them too.
    #[tokio::test]
    async fn a_visitor_whose_page_is_elsewhere_is_not_on_the_own_machine() {
        let not_for_them = [None, Some("http://localhost:5173")];
        for address in not_for_them.into_iter().chain(UNUSABLE.map(Some)) {
            let site = site(address).await;
            for host in OWN_MACHINE {
                for page in PAGES_ELSEWHERE {
                    let decided = decide_for(&site, host, page).await;
                    let case = format!("{address:?}, {host}, {page:?}");
                    assert_eq!(decided, (true, Err(NoAddress)), "{case}");
                }
            }
        }
        for (address, secure) in [
            ("https://app.example", true),
            ("http://192.168.1.5:8090", false),
        ] {
            let site = site(Some(address)).await;
            for page in PAGES_ELSEWHERE {
                let decided = decide_for(&site, "127.0.0.1:8090", page).await;
                assert_eq!(decided, (secure, Ok(address.into())), "{address}, {page:?}");
            }
        }
    }

    /// A request goes by its `Host` where no page of this site says otherwise.
    #[tokio::test]
    async fn the_host_decides_where_no_page_is_elsewhere() {
        let site = site(None).await;
        for page in [
            // `curl`, and an address somebody typed.
            &[][..],
            &[("sec-fetch-site", "none")],
            // Another port of the own machine, as a frontend has it.
            &[("origin", "http://localhost:5173")],
            &[
                ("sec-fetch-site", "same-origin"),
                ("origin", "http://0.0.0.0:5173"),
            ],
            // A page that says nothing about where it is.
            &[("origin", "null")],
            // Another site's page, such as the one of a sign-in provider.
            &[
                ("sec-fetch-site", "cross-site"),
                ("referer", "https://provider.example/"),
            ],
            &[
                ("sec-fetch-site", "same-site"),
                ("origin", "https://app.example"),
            ],
        ] {
            let decided = decide_for(&site, "localhost:8090", page).await;
            let expected = (false, Ok("http://localhost:8090".into()));
            assert_eq!(decided, expected, "{page:?}");
        }
    }

    // -- What an address is ------------------------------------------------

    /// What the setting takes, and what links start with then.
    #[test]
    fn an_address_is_kept_as_scheme_host_and_port() {
        for (raw, origin) in [
            ("https://app.example", "https://app.example"),
            ("https://app.example/", "https://app.example"),
            ("https://APP.example:443/", "https://app.example"),
            ("https://app.example:8443", "https://app.example:8443"),
            ("https://münchen.example", "https://xn--mnchen-3ya.example"),
            ("https://MÜNCHEN.example/", "https://xn--mnchen-3ya.example"),
            ("https://10.0.0.5", "https://10.0.0.5"),
            ("https://nas.lan", "https://nas.lan"),
            ("http://192.168.1.5:8090/", "http://192.168.1.5:8090"),
            ("http://10.0.0.5:80", "http://10.0.0.5"),
            ("http://172.31.0.1", "http://172.31.0.1"),
            ("http://169.254.7.7", "http://169.254.7.7"),
            ("http://100.64.0.1", "http://100.64.0.1"),
            ("http://100.127.255.254", "http://100.127.255.254"),
            ("http://[fd12::5]:8090", "http://[fd12::5]:8090"),
            ("http://[fe80::5]", "http://[fe80::5]"),
            ("http://web:5173", "http://web:5173"),
            ("http://nas.local", "http://nas.local"),
            ("http://NAS.local.:8090", "http://nas.local.:8090"),
            ("http://müller.local", "http://xn--mller-kva.local"),
            ("http://app.internal", "http://app.internal"),
            ("http://app.intranet", "http://app.intranet"),
            ("http://app.private", "http://app.private"),
            ("http://app.corp", "http://app.corp"),
            ("http://nas.home", "http://nas.home"),
            ("http://nas.lan:8090", "http://nas.lan:8090"),
            ("http://nas.home.arpa", "http://nas.home.arpa"),
            ("http://app.test", "http://app.test"),
            ("http://shop.localhost:8090", "http://shop.localhost:8090"),
            ("http://[::1]:8090", "http://[::1]:8090"),
        ] {
            let parsed = SiteOrigin::parse(raw).map(|origin| origin.as_str().to_string());
            assert_eq!(parsed, Ok(origin.to_string()), "{raw}");
        }
    }

    /// What it refuses, and a word of the reason it gives.
    #[test]
    fn a_value_that_is_no_address_is_refused_with_the_reason() {
        for (raw, reason) in [
            (" ", "such as https://example.com"),
            ("/relative", "such as https://example.com"),
            ("app.example", "such as https://example.com"),
            ("//app.example", "such as https://example.com"),
            ("https://", "such as https://example.com"),
            ("ftp://app.example", "such as https://example.com"),
            ("file:///etc/passwd", "such as https://example.com"),
            ("javascript:alert(1)", "such as https://example.com"),
            ("https://app\".example", "such as https://example.com"),
            ("https://app.example/shop", "without a path"),
            ("https://app.example?shop", "without a path"),
            ("https://app.example/#shop", "without a path"),
            ("https://user@app.example", "user name"),
            ("https://user:password@app.example", "user name"),
            ("https://app.example\r\nLocation: /", "control characters"),
            ("https://app\t.example", "control characters"),
            ("http://app.example", "must start with https://"),
            ("http://app.example.", "must start with https://"),
            ("http://nas.fritz.box", "must start with https://"),
            ("http://nas.tail1234.ts.net", "must start with https://"),
            ("http://lan.example.com", "must start with https://"),
            ("http://8.8.8.8", "must start with https://"),
            ("http://100.63.255.255", "must start with https://"),
            ("http://100.128.0.0", "must start with https://"),
            ("http://[2001:db8::5]", "must start with https://"),
            ("https://169.254.169.254", "metadata"),
            ("http://169.254.169.254", "metadata"),
            ("https://[::ffff:169.254.169.254]", "metadata"),
            ("https://100.100.100.200", "metadata"),
            ("https://[fd00:ec2::254]", "metadata"),
            ("https://metadata.google.internal", "metadata"),
            ("http://metadata", "metadata"),
        ] {
            let refused = SiteOrigin::parse(raw).expect_err(raw);
            assert!(refused.contains(reason), "{raw:?}: {refused}");
        }
    }

    // -- What people and the log are told ----------------------------------

    #[tokio::test]
    async fn a_page_on_http_is_told_where_to_sign_in() {
        const NOTHING_SET: Option<&str> = None;
        const HTTPS: Option<&str> = Some("https://app.example");
        const NAS: (&str, &str) = ("192.168.1.5:8090", "http://192.168.1.5:8090");
        let set = |address: &str| {
            format!(
                "Signing in over http needs this site's address. Set {address} in the server's \
                 environment and start it again, or open the site over https."
            )
        };
        let set_the_pages = set("WAFER_RUN_SHARED__FRONTEND_URL=http://192.168.1.5:8090");
        let set_it = set("WAFER_RUN_SHARED__FRONTEND_URL to it");
        let or_change_the_saved_one = format!(
            "{set_the_pages} An address that an administrator has saved in the settings stays: \
             change it there, as \"Site address\", on the server's own machine at \
             http://localhost:<port>."
        );
        let use_https = "Open this site over https to sign in.";
        let open_the_address = "Open https://app.example to sign in.";

        for (address, (host, page), told) in [
            (NOTHING_SET, NAS, Some(set_the_pages.as_str())),
            // One the site cannot use gives way to the environment. One that
            // is for somebody else does not, where an administrator saved it.
            (Some("https://app.example/shop"), NAS, Some(&set_the_pages)),
            (
                Some("http://localhost:5173"),
                NAS,
                Some(&or_change_the_saved_one),
            ),
            // A proxy has replaced `Host`, or the page is another site's.
            (
                NOTHING_SET,
                ("127.0.0.1:8090", "http://nas.lan"),
                Some(&set_it),
            ),
            (NOTHING_SET, ("app:8090", "http://nas.lan"), Some(&set_it)),
            // The setting takes no public name on http.
            (
                NOTHING_SET,
                ("app.example", "http://app.example"),
                Some(use_https),
            ),
            (
                NOTHING_SET,
                ("127.0.0.1:8090", "http://app.example"),
                Some(use_https),
            ),
            (HTTPS, NAS, Some(open_the_address)),
            // The own machine, where a browser keeps no `Secure` cookie.
            (
                HTTPS,
                ("0.0.0.0:8090", "http://0.0.0.0:8090"),
                Some(open_the_address),
            ),
            (
                HTTPS,
                ("[::]:8090", "http://[::]:8090"),
                Some(open_the_address),
            ),
            // The browser keeps the session in each of these.
            (HTTPS, ("localhost:8090", "http://localhost:8090"), None),
            (HTTPS, ("shop.localhost", "http://shop.localhost"), None),
            (HTTPS, ("127.0.0.1:8090", "http://127.0.0.1:8090"), None),
            (HTTPS, ("[::1]:8090", "http://[::1]:8090"), None),
            (HTTPS, ("app.example", "https://app.example"), None),
            (NOTHING_SET, ("app.example", "https://app.example"), None),
            (NOTHING_SET, ("0.0.0.0:8090", "http://0.0.0.0:8090"), None),
            (
                Some("http://nas.lan:8090"),
                ("nas.lan:8090", "http://nas.lan:8090"),
                None,
            ),
            // No browser: nothing says that this came over http.
            (NOTHING_SET, ("app.example", ""), None),
        ] {
            let site = site(address).await;
            let msg = request(&[("host", host), ("origin", page)]);
            let answer = sign_in_needs_https(&site, &msg).await.expect("the setting");
            assert_eq!(answer.as_deref(), told, "{address:?}, {host}, {page}");
        }

        // What another site's page is told is the origin policy's to say.
        let msg = request(&[
            ("host", "192.168.1.5:8090"),
            ("origin", "http://nas.lan"),
            ("sec-fetch-site", "cross-site"),
        ]);
        let answer = sign_in_needs_https(&site(NOTHING_SET).await, &msg).await;
        assert_eq!(answer.expect("the setting"), None);
    }

    #[tokio::test]
    async fn an_unusable_address_is_named_in_the_log() {
        for (address, lines) in [
            (None, 0),
            (Some("https://app.example"), 0),
            (Some("https://app.example/shop"), 1),
        ] {
            let site = site(address).await;
            let log = MessageCapture::default();
            let guard = tracing::subscriber::set_default(log.clone());
            log_unusable_address(&site).await.expect("the setting");
            drop(guard);
            assert_eq!(
                log.count_containing("cannot use the address"),
                lines,
                "{address:?}"
            );
            assert_eq!(
                log.count_fields_containing(FRONTEND_URL_KEY),
                lines,
                "{address:?}"
            );
            assert_eq!(
                log.count_fields_containing("without a path"),
                lines,
                "{address:?}"
            );
        }
    }
}
