//! Server-side rendered UI components for impresspress blocks.
//!
//! Uses maud for compile-time HTML generation and htmx for interactivity.
//! CSS, htmx JS, logos, and the favicon are embedded in the binary; their
//! URLs can be overridden via environment variables (`WAFER_RUN_SHARED__LOGO_URL`,
//! `WAFER_RUN_SHARED__LOGO_ICON_URL`, `WAFER_RUN_SHARED__FAVICON_URL`).

pub mod assets;
pub mod components;
pub mod icons;
pub mod layout;
pub mod nav_groups;
pub mod palette;
pub mod settings_form;
pub mod shell;
pub mod sidebar;
pub mod templates;

/// Scanning helpers shared by this module's guards and `components::badge`'s.
/// Private to `ui`, which is enough: every user is a descendant of `ui`.
#[cfg(test)]
mod test_support;

use crate::{
    blocks::page_policy::without_page_policy,
    config_vars::{
        APP_NAME_KEY, AUTH_HEADLINE_KEY, AUTH_LOGO_URL_KEY, AUTH_TAGLINE_KEY, DEFAULT_APP_NAME,
        EMBEDDED_SCRIPTS_KEY, FAVICON_URL_KEY, LOGO_ICON_URL_KEY, PRIMARY_COLOR_KEY,
    },
};

/// The page-side scripts of the runtime's own services, as one comma-separated
/// list of module-script URLs, rendered into every page drawn with
/// [`SiteConfig::load`], before `WAFER_RUN_SHARED__EMBEDDED_SCRIPTS`.
///
/// The browser boot funnel (`impresspress_browser::boot`) publishes it, from the engines the
/// bundle shipped (`initialize({ pageEngines })`): its LLM, image and
/// embedding services run their models in a window, so the pages the runtime
/// renders carry the engine scripts that answer them. That is a fact of
/// the build, not configuration — the services are wired unconditionally, so
/// an admin cannot opt a page out of the scripts they need. Double-underscore
/// brackets make the key runtime-owned (`config_vars::is_internal_key`): never
/// set from env or the variables table, and read here off the synchronous
/// `config_get` snapshot, where the adapter puts it. Servers leave it unset.
pub const PAGE_ENGINE_SCRIPTS_CONFIG_KEY: &str = "__IMPRESSPRESS_PAGE_ENGINE_SCRIPTS__";

/// Branding/site config loaded from environment variables.
/// Passed through to layout and sidebar so every page renders consistently.
pub struct SiteConfig {
    pub app_name: String,
    pub logo_url: String,
    pub logo_icon_url: String,
    pub favicon_url: String,
    /// Optional brand accent (`--primary-color`) override. Empty = keep the
    /// bundled default. Lets an app built on impresspress-core (e.g. a site)
    /// theme the chrome to its own brand instead of inheriting ours.
    pub primary_color: String,
    /// Module-type script URLs appended to every rendered page, each once:
    /// the runtime's own page engines ([`PAGE_ENGINE_SCRIPTS_CONFIG_KEY`],
    /// browser only), then the operator's
    /// `WAFER_RUN_SHARED__EMBEDDED_SCRIPTS`.
    pub embedded_scripts: Vec<String>,
    /// Whether the runtime has the list of tools that the WebMCP script of a
    /// page asks for ([`crate::routing::META_NO_TOOLS`]).
    pub has_tools: bool,
    /// Headline on the auth-split brand panel (login/signup/reset/etc. left
    /// navy column) — see `ui::components::auth_panel`. Defaults to
    /// marketing copy (`config_vars::DEFAULT_AUTH_HEADLINE`); a white-label
    /// deployment overrides via `WAFER_RUN_SHARED__AUTH_HEADLINE` so the
    /// stock copy never ships under someone else's brand.
    pub auth_headline: String,
    /// Sub-line under `auth_headline`, shown when a page doesn't supply its
    /// own (see `auth_panel`'s `tagline` param). Empty hides it entirely.
    pub auth_tagline: String,
}

impl SiteConfig {
    /// Load site config from the WAFER config system (env vars / variables table).
    ///
    /// A failed read is returned: a page drawn with a default brand because
    /// the config block refused the read would pass for an unbranded site.
    pub async fn load(
        ctx: &dyn wafer_run::context::Context,
        msg: &wafer_run::Message,
    ) -> Result<Self, wafer_run::WaferError> {
        use wafer_core::clients::config;
        let operator_scripts = config::get_default(ctx, EMBEDDED_SCRIPTS_KEY, "").await?;
        let mut embedded_scripts: Vec<String> = Vec::new();
        for src in ctx
            .config_get(PAGE_ENGINE_SCRIPTS_CONFIG_KEY)
            .unwrap_or_default()
            .split(',')
            .chain(operator_scripts.split(','))
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !embedded_scripts.iter().any(|seen| seen == src) {
                embedded_scripts.push(src.to_string());
            }
        }
        Ok(Self {
            app_name: config::get_default(ctx, APP_NAME_KEY, DEFAULT_APP_NAME).await?,
            // Blank = no wordmark image: templates render the app name as
            // text next to the square icon. Set to white-label with a
            // wordmark of your own.
            logo_url: config::get_default(ctx, crate::config_vars::LOGO_URL_KEY, "").await?,
            logo_icon_url: config::get_default(ctx, LOGO_ICON_URL_KEY, &assets::logo_icon_url())
                .await?,
            favicon_url: config::get_default(ctx, FAVICON_URL_KEY, &assets::favicon_url()).await?,
            primary_color: config::get_default(ctx, PRIMARY_COLOR_KEY, "").await?,
            embedded_scripts,
            has_tools: has_tools(msg),
            auth_headline: config::get_default(
                ctx,
                AUTH_HEADLINE_KEY,
                crate::config_vars::DEFAULT_AUTH_HEADLINE,
            )
            .await?,
            auth_tagline: config::get_default(
                ctx,
                AUTH_TAGLINE_KEY,
                crate::config_vars::DEFAULT_AUTH_TAGLINE,
            )
            .await?,
        })
    }

    /// [`Self::load`] with the auth pages' one difference: they prefer
    /// `WAFER_RUN_SHARED__AUTH_LOGO_URL` when it is set, so a deployment can
    /// show a different wordmark on login/signup than in the app chrome, and
    /// fall back to the ordinary logo when it is not.
    ///
    /// This replaces `blocks::auth_ui::pages::site_config`, a synchronous
    /// near-copy of `load` that read the boot-time `ctx.config_get` snapshot.
    /// That snapshot is frozen at startup, so every branding value an admin
    /// saved was invisible to the login page until the process restarted —
    /// and on Cloudflare it never arrived at all, because no D1 variables row
    /// reaches that surface. One async loader means the auth pages cannot
    /// drift from the rest of the site again.
    pub async fn load_for_auth(
        ctx: &dyn wafer_run::context::Context,
        msg: &wafer_run::Message,
    ) -> Result<Self, wafer_run::WaferError> {
        use wafer_core::clients::config;
        let mut config = Self::load(ctx, msg).await?;
        let auth_logo = config::get_default(ctx, AUTH_LOGO_URL_KEY, "").await?;
        if !auth_logo.is_empty() {
            config.logo_url = auth_logo;
        }
        Ok(config)
    }
}

/// [`SiteConfig::has_tools`] for the page that `msg` asks for.
fn has_tools(msg: &wafer_run::Message) -> bool {
    msg.get_meta(crate::routing::META_NO_TOOLS).is_empty()
}

/// User info available during rendering (extracted from auth metadata).
pub struct UserInfo {
    pub id: String,
    pub email: String,
    pub roles: Vec<String>,
}

impl UserInfo {
    /// Create from message auth metadata.
    pub fn from_message(msg: &wafer_run::Message) -> Option<Self> {
        let id = msg.get_meta("auth.user_id");
        if id.is_empty() {
            return None;
        }
        let email = msg.get_meta("auth.user_email").to_string();
        let roles: Vec<String> = msg
            .get_meta("auth.user_roles")
            .split(',')
            .filter(|r| !r.trim().is_empty())
            .map(|r| r.trim().to_string())
            .collect();
        Some(Self {
            id: id.to_string(),
            email,
            roles,
        })
    }

    pub fn is_admin(&self) -> bool {
        self.roles.iter().any(|r| r == "admin")
    }

    /// The account's role as the chrome shows it — the sidebar's user row
    /// and the profile menu header use this one label, so the two can never
    /// describe the same account differently.
    pub fn role_label(&self) -> &'static str {
        if self.is_admin() {
            "Admin"
        } else {
            "User"
        }
    }

    /// First letter of email, uppercased, for avatar.
    pub fn avatar_initial(&self) -> char {
        self.email
            .chars()
            .next()
            .unwrap_or('?')
            .to_ascii_uppercase()
    }
}

/// A navigation item for the sidebar.
pub struct NavItem {
    pub label: String,
    pub href: String,
    /// The icon renderer, referenced directly (e.g. `icons::users`). Typed as
    /// a function pointer rather than a name string so the compiler rejects a
    /// missing or misspelled icon instead of silently falling back to a
    /// default glyph (the bug the old `nav_icon` string match hid).
    pub icon: fn() -> maud::Markup,
    /// When true, render as `target="_blank"` and open in a new tab from
    /// both the sidebar and the ⌘K palette. Used for cross-block links
    /// that have their own chrome (e.g. Inspector).
    pub external: bool,
    /// The optional blocks (`{org}/{block}`) this item's page needs: the one
    /// that serves it, when that is feature-gated per target (e.g.
    /// `impresspress/llm` isn't on Cloudflare), and one the page can do
    /// nothing without (`wafer-run/vector` behind `impresspress/vector`).
    /// [`shell_page`] drops an item when one of them isn't in
    /// `ctx.registered_blocks()`, so the nav never links to a route that
    /// would 404 or to a page that only says what is missing. Empty = always
    /// shown.
    pub blocks: &'static [&'static str],
    /// The path prefix of the pages this item stands for, when that is more
    /// than its own `href` and the paths below it: the Settings item links to
    /// `/b/admin/settings/email` but stands for every page under
    /// `/b/admin/settings`. `None` = the item stands for its `href` alone
    /// (plus the paths below it, for an `href` without a trailing slash).
    /// [`sidebar::active_item`] reads it to pick the highlighted item.
    pub section: Option<&'static str>,
}

impl NavItem {
    /// Declare the path prefix this item stands for — see [`NavItem::section`].
    /// Written without a trailing slash; it covers the prefix itself and every
    /// path below it.
    pub fn in_section(self, section: &'static str) -> Self {
        NavItem {
            section: Some(section),
            ..self
        }
    }
}

pub use sidebar::NavGroup;

/// Check if the current request is an htmx partial request.
pub fn is_htmx(msg: &wafer_run::Message) -> bool {
    !msg.get_meta("http.header.hx-request").is_empty()
}

/// Respond with full HTML page or htmx fragment depending on request type.
pub fn html_response(markup: maud::Markup) -> wafer_run::OutputStream {
    crate::http::ResponseBuilder::new().body(
        markup.into_string().into_bytes(),
        "text/html; charset=utf-8",
    )
}

/// Declarative description of a shelled SSR page.
///
/// Built with named fields (rather than the former 8-positional-arg
/// `shelled_response`) so the two `&str` fields `title` and `current_path`
/// can't be transposed, and so the compiler enforces every field is supplied.
/// Render it with [`Page::render`] (full `Markup`) or [`Page::response`]
/// (htmx-aware `OutputStream`).
pub struct Page<'a> {
    pub config: &'a SiteConfig,
    pub title: &'a str,
    /// Whose sidebar this is — rendered as the sidebar's `data-nav`.
    pub nav_kind: NavKind,
    /// The audience's sidebar groups (admin or portal), already filtered to
    /// what this viewer can reach.
    pub nav: &'a [NavGroup],
    /// The signed-in viewer and their profile menu; `None` renders no user
    /// row.
    pub signed_in: Option<sidebar::SignedIn<'a>>,
    pub current_path: &'a str,
    pub topbar: shell::Topbar<'a>,
    pub body: PageBody,
}

/// A shelled page's body, with the block's own section links if it has
/// any. Any plain `Markup` converts to one; the shell draws no frame around
/// it, so a template that needs one (the chat panes) draws its own.
pub struct PageBody {
    subnav: Option<maud::Markup>,
    markup: maud::Markup,
}

impl PageBody {
    /// The same body under a block's own section links
    /// ([`components::subnav`]) — Tickets' Inbox / Types / Settings /
    /// Endpoints, say. The shell renders them between the page header and
    /// the body, outside the body, so an htmx swap of `#content` keeps them.
    pub fn with_subnav(self, subnav: maud::Markup) -> Self {
        Self {
            subnav: Some(subnav),
            ..self
        }
    }
}

impl From<maud::Markup> for PageBody {
    fn from(markup: maud::Markup) -> Self {
        Self {
            subnav: None,
            markup,
        }
    }
}

impl<'a> Page<'a> {
    /// Render the full page: `page()` wrapping `shell()` + the ⌘K palette
    /// modal (mounted only when `topbar.show_palette` is true).
    pub fn render(self) -> maud::Markup {
        use maud::html;
        let palette_markup = if self.topbar.show_palette {
            palette::palette(nav_groups::palette_entries_from_groups(self.nav))
        } else {
            html! {}
        };
        layout::page(
            self.title,
            self.config,
            html! {
                (shell::shell(
                    self.nav_kind,
                    self.nav,
                    self.signed_in,
                    self.current_path,
                    &self.config.logo_url,
                    &self.config.logo_icon_url,
                    &self.config.app_name,
                    self.topbar,
                    self.body.subnav,
                    self.body.markup,
                ))
                (palette_markup)
            },
        )
    }

    /// htmx-aware markup: the raw `body` (no chrome) for an htmx partial,
    /// else the full [`render`](Self::render) document.
    ///
    /// Split out of [`response`](Self::response) because an `OutputStream`'s
    /// response meta is fixed when the stream is built — a page that needs
    /// headers of its own (`/b/dev` and its COOP/COEP/`no-store`) cannot
    /// amend a response after the fact and must build one around this markup
    /// instead. See [`shell_document`].
    pub fn document(self, msg: &wafer_run::Message) -> maud::Markup {
        if is_htmx(msg) {
            return self.body.markup;
        }
        self.render()
    }

    /// htmx-aware response: [`document`](Self::document) as `text/html`.
    pub fn response(self, msg: &wafer_run::Message) -> wafer_run::OutputStream {
        html_response(self.document(msg))
    }
}

/// Which audience's sidebar a shelled page should render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavKind {
    /// End-user portal sidebar (Account / Apps).
    Portal,
    /// Admin sidebar (Workspace / Data / System).
    Admin,
}

impl NavKind {
    /// The name the sidebar carries in its `data-nav` attribute.
    pub fn as_str(self) -> &'static str {
        match self {
            NavKind::Portal => "portal",
            NavKind::Admin => "admin",
        }
    }

    fn groups(self) -> Vec<NavGroup> {
        match self {
            NavKind::Portal => nav_groups::portal(),
            NavKind::Admin => nav_groups::admin(),
        }
    }
}

/// Declarative inputs for [`shell_page`] — everything a block page needs to
/// render the standard chrome, minus the body and the data ([`SiteConfig`] /
/// [`UserInfo`] are loaded internally).
///
/// Built only through [`Shell::admin`] or [`Shell::portal`]: the audience —
/// and so the sidebar — is the first thing a page says, explicitly, at the
/// one place it builds its chrome. There is no route-to-nav mapping and no
/// default; the fields are private so a struct literal cannot skip the
/// choice. `htmx_guard::every_admin_page_renders_the_admin_sidebar` holds
/// every admin route to `admin`.
pub struct Shell<'a> {
    /// `<title>` text.
    title: &'a str,
    /// Which sidebar to render.
    nav: NavKind,
    /// Breadcrumb trail; the LAST crumb is the page title (the page's only
    /// `h1`). See [`shell::Topbar`].
    crumbs: Vec<shell::Crumb<'a>>,
    /// One-line page description, on its own line under the title.
    subtitle: Option<&'a str>,
    /// The topbar's status badges. See [`shell::Topbar::status`].
    status: Vec<components::HeaderStatus>,
    /// The topbar's secondary actions, left to right.
    secondary_actions: Vec<components::HeaderAction<'a>>,
    /// The topbar's one primary action, rendered last.
    primary_action: Option<components::HeaderAction<'a>>,
}

impl<'a> Shell<'a> {
    /// An admin page: the admin sidebar, `title` as the `<title>` and a
    /// single crumb `crumb_label` as the page heading.
    pub fn admin(title: &'a str, crumb_label: &'a str) -> Self {
        Self::new(NavKind::Admin, title, crumb_label)
    }

    /// A signed-in end user's page: the portal sidebar, `title` as the
    /// `<title>` and a single crumb `crumb_label` as the page heading.
    pub fn portal(title: &'a str, crumb_label: &'a str) -> Self {
        Self::new(NavKind::Portal, title, crumb_label)
    }

    fn new(nav: NavKind, title: &'a str, crumb_label: &'a str) -> Self {
        Self {
            title,
            nav,
            crumbs: vec![shell::Crumb {
                label: crumb_label,
                href: None,
            }],
            subtitle: None,
            status: Vec::new(),
            secondary_actions: Vec::new(),
            primary_action: None,
        }
    }

    /// Replace the single crumb with a full trail — ancestors first, the
    /// page itself last (a detail page: `[Products → /b/…, Widget]`).
    pub fn trail(self, crumbs: Vec<shell::Crumb<'a>>) -> Self {
        Self { crumbs, ..self }
    }

    /// The one-line description under the title.
    pub fn subtitle(self, subtitle: &'a str) -> Self {
        Self {
            subtitle: Some(subtitle),
            ..self
        }
    }

    /// A status badge in the topbar, after any added before it.
    pub fn status(mut self, status: components::HeaderStatus) -> Self {
        self.status.push(status);
        self
    }

    /// A secondary action in the topbar, after any added before it.
    pub fn secondary_action(mut self, action: components::HeaderAction<'a>) -> Self {
        self.secondary_actions.push(action);
        self
    }

    /// The page's one primary action, rendered last in the topbar. A page
    /// has one: a second call panics rather than replace the first.
    pub fn primary_action(self, action: components::HeaderAction<'a>) -> Self {
        assert!(
            self.primary_action.is_none(),
            "Shell::primary_action: a page has one primary action"
        );
        Self {
            primary_action: Some(action),
            ..self
        }
    }
}

/// Render `body` inside the standard page chrome (sidebar + topbar + ⌘K
/// palette), loading [`SiteConfig`] and [`UserInfo`] internally and returning
/// an htmx-aware [`OutputStream`]. This is the single shell constructor that
/// replaced the six per-block `*_page` wrapper functions (`render_page`,
/// `legalpages_page`, `messages_page`, `products_page`, `llm_page`,
/// `files_page*`) and the inline `Page { .. }.response(msg)` reconstructions.
///
/// `current_path` is taken from the request path so the active sidebar item
/// highlights correctly.
pub async fn shell_page(
    ctx: &dyn wafer_run::context::Context,
    msg: &wafer_run::Message,
    shell: Shell<'_>,
    body: impl Into<PageBody>,
) -> wafer_run::OutputStream {
    match shell_document(ctx, msg, shell, body).await {
        Ok(document) => html_response(document),
        Err(e) => {
            crate::blocks::crud::db_error_page(msg, e, "page chrome: site config read failed")
        }
    }
}

/// [`shell_page`]'s markup, before it becomes a response.
///
/// Every page that only needs `text/html` should call [`shell_page`]. This
/// exists for the one that needs more: `/b/dev` must carry
/// `Cross-Origin-Opener-Policy` / `Cross-Origin-Embedder-Policy` (cross-origin
/// isolation, without which the in-browser compiler has no `SharedArrayBuffer`)
/// and `Cache-Control: no-store`, and an `OutputStream`'s meta is fixed when
/// the stream is built — so the headers have to be on the response as it is
/// constructed, not bolted onto one that already exists. For the same
/// reason a failed site-config read is returned for the caller to answer.
pub async fn shell_document(
    ctx: &dyn wafer_run::context::Context,
    msg: &wafer_run::Message,
    shell: Shell<'_>,
    body: impl Into<PageBody>,
) -> Result<maud::Markup, wafer_run::WaferError> {
    let config = SiteConfig::load(ctx, msg).await?;
    let user = UserInfo::from_message(msg);
    let mut groups = shell.nav.groups();
    // Hide nav items whose backing block won't serve on this target: either
    // it isn't registered (feature-gated blocks vary per deployment — see
    // NavItem::block), or it is registered and disabled, which the router
    // answers with "endpoint not found".
    //
    // Enablement is the gate decision the ROUTER published for this request
    // (`routing::gate_from_request`), not the boot config snapshot and not a
    // read of our own. The snapshot is frozen at `build()`, so once the admin
    // toggle moves the router's live gate a snapshot-backed sidebar renders
    // links the router has already begun 404ing; and a database read here
    // would put one in the shared chrome path of every SSR page, which
    // `llm::pages`' boundary test rightly forbids ("the page must issue no
    // database call of its own").
    //
    // Reading the router's own answer makes agreement structural rather than
    // argued: the sidebar cannot show a link this request's router would
    // refuse, on any target.
    let registered: std::collections::HashSet<&str> = ctx
        .registered_blocks()
        .iter()
        .map(|b| b.name.as_str())
        .collect();
    let features = crate::routing::gate_from_request(ctx, msg);
    // ... and the links this viewer's role would be refused: the router's
    // own access decision for the item's page, asked with this request's
    // identity, so a non-admin is never shown an admin-only link.
    let admits = |href: &str| crate::routing::admits_page(ctx.registered_blocks(), msg, href);
    nav_groups::retain_reachable(&mut groups, &registered, &features, &admits);
    // The profile menu's account links go through the same filter: a link
    // the router would refuse is no way to change a password.
    let mut account_menu = nav_groups::account_menu();
    nav_groups::retain_reachable(&mut account_menu, &registered, &features, &admits);
    let account_links: Vec<NavItem> = account_menu.into_iter().flat_map(|g| g.items).collect();
    let path = msg.path().to_string();
    Ok(Page {
        config: &config,
        title: shell.title,
        nav_kind: shell.nav,
        nav: &groups,
        signed_in: user.as_ref().map(|user| sidebar::SignedIn {
            user,
            account_links: &account_links,
        }),
        current_path: &path,
        topbar: shell::Topbar {
            crumbs: shell.crumbs,
            subtitle: shell.subtitle,
            status: shell.status,
            secondary_actions: shell.secondary_actions,
            primary_action: shell.primary_action,
            show_palette: true,
        },
        body: body.into(),
    }
    .document(msg))
}

/// Minimal `SiteConfig` for the bare status page ([`status_response`]). That
/// page is also the answer when the site config cannot be read, so it reads
/// none: fixed branding and no embedded scripts.
fn minimal_config(msg: &wafer_run::Message) -> SiteConfig {
    SiteConfig {
        app_name: DEFAULT_APP_NAME.to_string(),
        logo_url: String::new(),
        logo_icon_url: String::new(),
        favicon_url: assets::favicon_url(),
        primary_color: String::new(),
        embedded_scripts: Vec::new(),
        has_tools: has_tools(msg),
        auth_headline: crate::config_vars::DEFAULT_AUTH_HEADLINE.to_string(),
        auth_tagline: crate::config_vars::DEFAULT_AUTH_TAGLINE.to_string(),
    }
}

/// Render the styled `status_page` body wrapped in `layout::page` and
/// return it with the requested HTTP status, in place of whatever page `msg`
/// asked for. Used by 403/404/500 helpers.
fn status_response(
    msg: &wafer_run::Message,
    status: u16,
    page_title: &str,
    code: &str,
    title: &str,
    body_text: &str,
    primary_action: (&str, &str),
) -> wafer_run::OutputStream {
    let config = minimal_config(msg);
    let body = templates::status_page(
        code,
        title,
        body_text,
        Some((primary_action.0.to_string(), primary_action.1.to_string())),
    );
    let markup = layout::page(page_title, &config, body);
    without_page_policy(msg, crate::http::ResponseBuilder::new())
        .status(status)
        .body(
            markup.into_string().into_bytes(),
            "text/html; charset=utf-8",
        )
}

/// The heading every 403 page carries; the reason under it says why.
const FORBIDDEN_TITLE: &str = "Access denied";

/// The 403 panel's heading inside the shell, where the topbar already says
/// [`FORBIDDEN_TITLE`].
const FORBIDDEN_PANEL_TITLE: &str = "You don't have access to this page";

/// The way forward a [`forbidden_response`] offers a signed-out viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedOutAction {
    /// "Sign in": an account could be let in where a visitor is not.
    SignIn,
    /// "Go home": no account changes the answer (an expired share link).
    GoHome,
}

/// The 403 a request is refused with, for `reason`: one sentence the caller
/// can act on ("Seller account is suspended"). It is the JSON error message
/// for an API caller and the body of the page for a browser, decided by
/// [`wants_page`] — the same decision the 404 makes.
///
/// The page is [`viewer_status_page`]: in the viewer's own shell when signed
/// in, because the denied page's own frame is not one this viewer is entitled
/// to, and bare with the `signed_out` action otherwise — the caller knows
/// whether signing in could change the answer.
pub async fn forbidden_response(
    ctx: &dyn wafer_run::context::Context,
    msg: &wafer_run::Message,
    reason: &str,
    signed_out: SignedOutAction,
) -> wafer_run::OutputStream {
    if !wants_page(msg) {
        return crate::http::err_forbidden(reason);
    }
    viewer_status_page(
        ctx,
        msg,
        ViewerStatus {
            status: 403,
            title: FORBIDDEN_TITLE,
            panel_title: FORBIDDEN_PANEL_TITLE,
            body: reason,
            signed_out: match signed_out {
                SignedOutAction::SignIn => ("Sign in", "/b/auth/login"),
                SignedOutAction::GoHome => ("Go home", "/"),
            },
        },
    )
    .await
}

/// What [`viewer_status_page`] says.
struct ViewerStatus<'a> {
    /// The HTTP status, also the code shown large.
    status: u16,
    /// The page's title and its `h1`.
    title: &'a str,
    /// The panel's heading inside the shell, where the topbar already says
    /// `title`.
    panel_title: &'a str,
    /// One sentence under the heading.
    body: &'a str,
    /// Label and href of the bare page's action for a signed-out viewer.
    signed_out: (&'a str, &'a str),
}

/// The page a browser gets when the page it asked for is not one this viewer
/// can be shown: the 403 and the 404.
///
/// A signed-in viewer sees it inside the shell they normally work in (the
/// admin sidebar for an administrator, the portal's for anyone else) with a
/// link back to that shell's home. A signed-out viewer gets the bare status
/// page with the `signed_out` action. The bare page is also the answer when
/// the chrome cannot be drawn (its site-config read failed).
async fn viewer_status_page(
    ctx: &dyn wafer_run::context::Context,
    msg: &wafer_run::Message,
    page: ViewerStatus<'_>,
) -> wafer_run::OutputStream {
    let code = page.status.to_string();
    let bare = |action| {
        status_response(
            msg,
            page.status,
            page.title,
            &code,
            page.title,
            page.body,
            action,
        )
    };
    let Some(user) = UserInfo::from_message(msg) else {
        return bare(page.signed_out);
    };
    let (shell, back) = if user.is_admin() {
        (
            Shell::admin(page.title, page.title),
            BackLink::ADMIN_DASHBOARD,
        )
    } else {
        (Shell::portal(page.title, page.title), BackLink::PORTAL_HOME)
    };
    let panel =
        templates::status_panel(&code, page.panel_title, page.body, (back.label, back.href));
    match shell_document(ctx, msg, shell, panel).await {
        Ok(document) => without_page_policy(msg, crate::http::ResponseBuilder::new())
            .status(page.status)
            .body(
                document.into_string().into_bytes(),
                "text/html; charset=utf-8",
            ),
        Err(_) => bare(("Go home", "/")),
    }
}

/// A request with no identity on a protected route — anonymous, or carrying a
/// credential that did not verify (identical by the time enforcement runs).
/// A browser page is sent to login with a return path, so the user lands back
/// where they started after signing in. An API caller ([`wants_page`])
/// gets the JSON `401` with its `WWW-Authenticate` challenge
/// ([`crate::http::err_unauthenticated`]): the status every client reads as
/// "sign in", which the `403` of [`forbidden_response`] is not.
///
/// The return path is the address asked for, its query included, so a link that
/// says more than its path (`?download=1`) still says it after the sign-in. The
/// login page drops an address [`crate::http::is_safe_local_redirect`] refuses,
/// and a query may well hold one (`?q=https%3A%2F%2F…`), so the query is sent
/// only where the whole passes. It is form-encoded via
/// [`crate::util::urlencode`] into the `?redirect=` query param the login page
/// reads.
pub fn unauthenticated_response(msg: &wafer_run::Message) -> wafer_run::OutputStream {
    if wants_page(msg) {
        let query = msg.get_meta("http.raw_query");
        let mut asked_for = msg.path().to_string();
        if !query.is_empty() {
            let whole = format!("{asked_for}?{query}");
            if crate::http::is_safe_local_redirect(&whole) {
                asked_for = whole;
            }
        }
        let target = format!(
            "/b/auth/login?redirect={}",
            crate::util::urlencode(&asked_for)
        );
        crate::http::redirect(302, &target)
    } else {
        crate::http::err_unauthenticated("authentication required")
    }
}

/// Whether `msg` is a browser asking for a page rather than an API call: it
/// accepts HTML and not JSON, and its path is not an API address
/// ([`is_api_address`]). An API path answers JSON whatever the client accepts
/// — a browser tab opened on `/b/admin/api/nope` is still talking to the API.
///
/// The one page-or-API decision every status answer makes: here, the 401
/// redirect, the 403, the 404, the 500 and a classified refusal; and the
/// files block's page for a file or a share link that serves nothing.
pub(crate) fn wants_page(msg: &wafer_run::Message) -> bool {
    let accept = msg.get_meta("http.header.accept");
    accept.contains("text/html")
        && !accept.contains("application/json")
        && !is_api_address(msg.path())
}

/// Whether `path` is an address of a JSON API: `/b/{block}/api/…`, or
/// `/b/{block}/admin/api/…`.
///
/// Only that fixed leading part is read. What follows it may be the caller's
/// own words — a file kept in a folder named `api` is still opened as a page —
/// so an `api` further along says nothing. Every declared route keeps to these
/// two shapes, which `every_declared_api_route_is_an_api_address` checks.
fn is_api_address(path: &str) -> bool {
    let mut segments = path.split('/').skip(3);
    match segments.next() {
        Some("api") => true,
        Some("admin") => segments.next() == Some("api"),
        _ => false,
    }
}

/// The heading every 404 page carries.
const NOT_FOUND_TITLE: &str = "Not found";

/// The 404 panel's heading inside the shell, where the topbar already says
/// [`NOT_FOUND_TITLE`].
const NOT_FOUND_PANEL_TITLE: &str = "Page not found";

/// Return styled 404 for browser requests, JSON for API requests (by
/// `Accept` and path — see [`wants_page`]). The answer every block gives a
/// path its route table does not match ([`crate::endpoint_match::resolve`])
/// or a record that is not there, and the router gives a path no block owns
/// or a disabled block's path.
///
/// The page is [`viewer_status_page`]: in the viewer's own shell when signed
/// in, bare with "Go home" otherwise.
pub async fn not_found_response(
    ctx: &dyn wafer_run::context::Context,
    msg: &wafer_run::Message,
) -> wafer_run::OutputStream {
    if !wants_page(msg) {
        return crate::http::err_not_found("endpoint not found");
    }
    viewer_status_page(
        ctx,
        msg,
        ViewerStatus {
            status: 404,
            title: NOT_FOUND_TITLE,
            panel_title: NOT_FOUND_PANEL_TITLE,
            body: "We couldn't find that page.",
            signed_out: ("Go home", "/"),
        },
    )
    .await
}

/// What [`no_page_response`] says.
const NO_PAGE: &str = "There is no page at this address.";

/// The 404 of a runtime of named blocks: one sentence, as plain text for a
/// browser and as JSON for an API call. It has no accounts, so there is no
/// shell to draw it in and no page to send the visitor on to.
pub fn no_page_response(msg: &wafer_run::Message) -> wafer_run::OutputStream {
    if !wants_page(msg) {
        return crate::http::err_not_found(NO_PAGE);
    }
    without_page_policy(msg, crate::http::ResponseBuilder::new())
        .status(404)
        .body(NO_PAGE.as_bytes().to_vec(), "text/plain; charset=utf-8")
}

/// Return styled 500 for browser requests, JSON for API requests (see
/// [`wants_page`]).
///
/// This is what a full page answers when a read it renders from fails: the
/// page is never drawn from defaults, because an empty list or a blank form
/// field reads as "you have none" / "your name is empty", and a form built
/// that way writes the blank back on submit. An htmx swap uses
/// [`swap_error_response`] instead, since htmx drops a 5xx body.
///
/// It takes no cause, so it cannot tell a WRAP denial from an outage. A read
/// that failed with a service error goes through
/// [`crate::blocks::crud::db_error_page`], which answers this only for an
/// internal fault and [`refused_response`] for a denial or a quota.
pub fn server_error_response(msg: &wafer_run::Message) -> wafer_run::OutputStream {
    if wants_page(msg) {
        status_response(
            msg,
            SERVER_ERROR_COPY.status,
            "Server error",
            SERVER_ERROR_COPY.code,
            SERVER_ERROR_COPY.title,
            SERVER_ERROR_COPY.body,
            ("Go home", "/"),
        )
    } else {
        crate::http::err_internal_no_cause("internal server error")
    }
}

/// A refusal a page's read met, as [`crate::blocks::crud::db_error_page`]
/// classified it: the 403 a WRAP denial becomes, the 429 a quota keeps, the
/// database call budget's refusal (which says reloading will not help), the
/// 409 a duplicate key is and the 503 an unreachable backend is, as a styled
/// page for a browser and as the refusal itself for an API caller.
///
/// It takes a [`crate::blocks::crud::Refusal`], which only
/// [`crate::blocks::crud::classify_db_error`] builds, because the API branch
/// sends the error to the client as it stands.
pub fn refused_response(
    msg: &wafer_run::Message,
    refusal: crate::blocks::crud::Refusal,
) -> wafer_run::OutputStream {
    let error = refusal.into_error();
    if !wants_page(msg) {
        return wafer_run::OutputStream::error(error);
    }
    match refusal_copy(&error) {
        Some(copy) => status_response(
            msg,
            copy.status,
            copy.title,
            copy.code,
            copy.title,
            copy.body,
            ("Go home", "/"),
        ),
        None => wafer_run::OutputStream::error(error),
    }
}

/// What a status page says: its HTTP status, the code shown large, the
/// title and one sentence.
struct StatusCopy {
    status: u16,
    code: &'static str,
    title: &'static str,
    body: &'static str,
}

/// The 500 a page whose read failed answers.
const SERVER_ERROR_COPY: StatusCopy = StatusCopy {
    status: 500,
    code: "500",
    title: "Something went wrong",
    body: "An unexpected error occurred. Please try again.",
};

/// The page a classified refusal is shown as — [`refused_response`] standing
/// alone, [`shell_error_page`] inside the shell — or `None` for a refusal no
/// page is drawn for (it is answered as the error it is).
fn refusal_copy(error: &wafer_run::WaferError) -> Option<StatusCopy> {
    if error.code == wafer_run::ErrorCode::ResourceExhausted
        && error.detail_code() == Some(wafer_block::wire::database::CALL_BUDGET_EXHAUSTED)
    {
        // Not "try again later": the same page makes the same calls.
        return Some(StatusCopy {
            status: 429,
            code: "429",
            title: "Too much at once",
            body: "This page needs more database work than one request may do, so reloading \
                   it will not help. Please let the site administrator know.",
        });
    }
    match error.code {
        wafer_run::ErrorCode::PermissionDenied => Some(StatusCopy {
            status: 403,
            code: "403",
            title: "Forbidden",
            body: "You don't have access to this page.",
        }),
        wafer_run::ErrorCode::ResourceExhausted => Some(StatusCopy {
            status: 429,
            code: "429",
            title: "Too many requests",
            body: "This page is over its usage limit right now. Please try again later.",
        }),
        wafer_run::ErrorCode::Unavailable => Some(StatusCopy {
            status: 503,
            code: "503",
            title: "Temporarily unavailable",
            body: "A service this page depends on is not responding. Please try again in a \
                   minute.",
        }),
        wafer_run::ErrorCode::AlreadyExists => Some(StatusCopy {
            status: 409,
            code: "409",
            title: "Already exists",
            body: "This page tried to write an entry that already exists, so reloading it \
                   will not help. Please let the site administrator know.",
        }),
        _ => None,
    }
}

/// Where an error page inside the shell sends the operator: a detail page's
/// list, a section's first page, or — for a top-level page — the dashboard.
/// `label` is the link's whole text ("Back to Vector indexes").
pub struct BackLink<'a> {
    pub label: &'a str,
    pub href: &'a str,
}

impl BackLink<'static> {
    /// The admin dashboard: where a top-level admin page's error points.
    pub const ADMIN_DASHBOARD: BackLink<'static> = BackLink {
        label: "Back to the dashboard",
        href: "/b/admin/",
    };

    /// The account overview: where a signed-in end user's error points.
    pub const PORTAL_HOME: BackLink<'static> = BackLink {
        label: "Back to your account",
        href: "/b/userportal/",
    };
}

/// [`crate::blocks::crud::db_error_page`] for a signed-in page that renders
/// inside the shell: the same classification and status, but the error is
/// drawn in the page's own frame — its sidebar, its header (`shell`, the
/// crumbs the page would have shown) — with a link `back` to where the
/// operator came from, instead of a bare full-screen page whose only way out
/// is "Go home". `subnav` is the block's section links the page carries
/// ([`PageBody::with_subnav`]), if any. An API caller gets exactly what
/// `db_error_page` answers.
///
/// When the chrome itself cannot be drawn (its site-config read failed too)
/// the bare page is the answer, since there is no frame to draw it in.
pub async fn shell_error_page(
    ctx: &dyn wafer_run::context::Context,
    msg: &wafer_run::Message,
    shell: Shell<'_>,
    subnav: Option<maud::Markup>,
    back: BackLink<'_>,
    error: wafer_run::WaferError,
    context: &str,
) -> wafer_run::OutputStream {
    use crate::blocks::crud::{classify_db_error, DbFailure};
    if !wants_page(msg) {
        return crate::blocks::crud::db_error_page(msg, error, context);
    }
    let copy = match classify_db_error(error, None, context) {
        DbFailure::Refused(refusal) => {
            let error = refusal.into_error();
            match refusal_copy(&error) {
                Some(copy) => copy,
                None => return wafer_run::OutputStream::error(error),
            }
        }
        DbFailure::Internal(fault) => {
            tracing::error!(context = %context, error = %fault, "page read failed");
            SERVER_ERROR_COPY
        }
    };
    let mut body = PageBody::from(templates::status_panel(
        copy.code,
        copy.title,
        copy.body,
        (back.label, back.href),
    ));
    if let Some(subnav) = subnav {
        body = body.with_subnav(subnav);
    }
    match shell_document(ctx, msg, shell, body).await {
        Ok(document) => without_page_policy(msg, crate::http::ResponseBuilder::new())
            .status(copy.status)
            .body(
                document.into_string().into_bytes(),
                "text/html; charset=utf-8",
            ),
        Err(_) => status_response(
            msg,
            copy.status,
            copy.title,
            copy.code,
            copy.title,
            copy.body,
            ("Go home", "/"),
        ),
    }
}

/// The htmx-swap half of [`server_error_response`]: the read behind a
/// fragment failed, so the swap target is replaced by an error notice and an
/// error toast fires.
///
/// The notice is a `div` carrying `target_id` as its own `id`, so the caller's
/// control must swap a block-level target with `hx-swap="outerHTML"`: the
/// target is then still there for the next request to swap into. An
/// `innerHTML` swap would nest a second element with the same id, and a
/// table-part target (`<tr>`, `<tbody>`) would get a `div` where the parser
/// only allows rows — a `<tr>` target uses [`swap_error_row_response`].
///
/// The status is 200 because htmx 2's default `responseHandling` swaps only
/// 2xx: a 5xx body would be dropped and the stale fragment left on screen,
/// which is the stale state this exists to replace. `message` is shown in
/// both places and should say what the operator can do (usually: reload the
/// page).
pub fn swap_error_response(target_id: &str, message: &str) -> wafer_run::OutputStream {
    let markup = maud::html! {
        div id=(target_id) {
            (components::alert_message(components::AlertVariant::Error, message))
        }
    };
    html_response_with_toast(markup, message, "error")
}

/// [`swap_error_response`] for a table row: the control swaps one `<tr>`
/// (`hx-target="#<target_id>"`, `hx-swap="outerHTML"`), so the notice is a
/// `<tr>` carrying `target_id`, with one cell spanning the table's `colspan`
/// columns. A `div` there would be moved out of the table by the HTML parser,
/// leaving the target gone and the notice outside the table.
///
/// Same status and toast as [`swap_error_response`], for the same reason.
pub fn swap_error_row_response(
    target_id: &str,
    colspan: usize,
    message: &str,
) -> wafer_run::OutputStream {
    let markup = maud::html! {
        tr id=(target_id) {
            td colspan=(colspan) {
                (components::alert_message(components::AlertVariant::Error, message))
            }
        }
    };
    html_response_with_toast(markup, message, "error")
}

/// [`swap_error_response`] for a control that swaps its target's CONTENTS
/// (`innerHTML`, htmx's default): the notice is the alert alone, with no id of
/// its own, so the target stays the one element carrying its id.
///
/// Same status and toast as [`swap_error_response`], for the same reason.
pub fn swap_notice_response(message: &str) -> wafer_run::OutputStream {
    let markup = components::alert_message(components::AlertVariant::Error, message);
    html_response_with_toast(markup, message, "error")
}

/// `value` as JSON that an HTTP header can carry: every character outside
/// ASCII is written as a `\uXXXX` escape (a surrogate pair above the BMP).
///
/// `serde_json` escapes control characters but leaves the rest of Unicode as
/// it is, and the HTTP codec answers a header value holding a non-ASCII
/// character with a 500 rather than send it. Non-ASCII can only appear inside
/// a JSON string, where the escape is equivalent, so htmx parses the same
/// value.
fn header_json(value: &serde_json::Value) -> String {
    let json = value.to_string();
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

/// Respond with HTML + an HX-Trigger header for toast notifications.
///
/// The trigger payload lands in an HTTP response header and is parsed by
/// htmx as JSON. Building it with `format!` would let a toast message
/// containing `"` or `\` produce malformed JSON (and a possible header-
/// injection vector via embedded `\r\n`). Route through `serde_json` so
/// the message text is properly escaped, and through [`header_json`] so a
/// message outside ASCII (an em dash, an accented name) stays sendable.
pub fn html_response_with_toast(
    markup: maud::Markup,
    toast_message: &str,
    toast_type: &str,
) -> wafer_run::OutputStream {
    let trigger = header_json(&serde_json::json!({
        "showToast": {
            "message": toast_message,
            "type": toast_type,
        }
    }));
    crate::http::ResponseBuilder::new()
        .set_header("HX-Trigger", &trigger)
        .body(
            markup.into_string().into_bytes(),
            "text/html; charset=utf-8",
        )
}

/// Serialize a value for a `<script>` body that maud will not escape.
///
/// Inside a `<script>` element the HTML parser is looking for exactly one
/// thing: the byte sequence `</script`. It does not care that the `<` is
/// inside a JSON string, and `type="application/json"` does not change that.
/// So a payload that ever carries operator- or user-supplied text — a product
/// name, a seller's display name, a chat message — can close the element early
/// and have everything after it parsed as markup.
///
/// Escaping every `<` as its JSON escape sequence (backslash, u, 0, 0, 3, c)
/// closes that off completely: `<` can only appear inside a JSON *string*
/// (the structural characters are `{}[]:,` and the literals are alphanumeric),
/// the escape denotes the same character to any JSON or JavaScript parser, and
/// the text `</script` can no longer be spelled in the output at all.
///
/// Every site that interpolates a serialized value into a script goes through
/// this. None of the current payloads can carry `<` — they are ids, URLs and
/// enum wire strings — so this is closing a hazard, not a live hole; the
/// `blocks/llm/pages.rs` bootstrap carrier had already done it by hand
/// (its payload IS user text) and now shares the helper.
pub fn script_json(value: &serde_json::Value) -> String {
    script_json_escape(&value.to_string())
}

/// [`script_json`] for a payload that is already serialized.
pub fn script_json_escape(json: &str) -> String {
    json.replace('<', "\\u003c")
}

/// An htmx fragment that is a modal, plus the instruction to open that modal
/// once it has been swapped in.
///
/// The four handlers that answer with modal contents used to append a
/// `<script>` to the fragment that reached back out and cleared the overlay's
/// `hidden` attribute — three byte-identical copies plus one built with
/// `format!`, interpolating a record id into JavaScript source. The
/// `HX-Trigger-After-Swap` channel says the same thing without a script: the
/// modal section of `ui/assets/chrome.js` listens for `openModal`, the mirror
/// of the `closeModal` event handlers already emit through `HX-Trigger`.
///
/// *After-swap* rather than plain `HX-Trigger` because the fragment IS the
/// `<dialog>` (`components::modal`): before the swap there is nothing with
/// that id to open. As in [`html_response_with_toast`], the payload goes
/// through [`header_json`] so an id can neither malform the JSON nor inject a
/// header.
pub fn html_response_opening_modal(
    markup: maud::Markup,
    modal_id: &str,
) -> wafer_run::OutputStream {
    let trigger = header_json(&serde_json::json!({ "openModal": { "id": modal_id } }));
    crate::http::ResponseBuilder::new()
        .set_header("HX-Trigger-After-Swap", &trigger)
        .body(
            markup.into_string().into_bytes(),
            "text/html; charset=utf-8",
        )
}

/// The answer to a form a modal submitted and the write landed: `markup` for
/// the form's swap target, the modal `modal_id` closed, and a toast.
///
/// Plain `HX-Trigger`, so the modal closes BEFORE the swap. The dialog's
/// `close` event is a queued task, so it arrives once the swap has landed, and
/// chrome.js hands focus back then, once — to the control that opened the
/// modal, or to its replacement when the swap re-rendered it
/// (`ui/assets/chrome.js`, section 4).
pub fn html_response_closing_modal(
    markup: maud::Markup,
    modal_id: &str,
    toast_message: &str,
    toast_type: &str,
) -> wafer_run::OutputStream {
    let trigger = header_json(&serde_json::json!({
        "showToast": {
            "message": toast_message,
            "type": toast_type,
        },
        "closeModal": { "id": modal_id },
    }));
    crate::http::ResponseBuilder::new()
        .set_header("HX-Trigger", &trigger)
        .body(
            markup.into_string().into_bytes(),
            "text/html; charset=utf-8",
        )
}

#[cfg(test)]
mod tests {
    use maud::{html, Markup};
    use wafer_run::Message;

    use super::{
        test_support::{collect_css_classes, mask_rust_comments, strip_css_comments},
        *,
    };
    use crate::{
        config_vars::{AUTH_HEADLINE_KEY, AUTH_TAGLINE_KEY},
        ui::shell::{Crumb, Topbar},
    };

    fn site_config() -> SiteConfig {
        SiteConfig {
            app_name: "TestApp".to_string(),
            logo_url: String::new(),
            logo_icon_url: String::new(),
            favicon_url: String::new(),
            primary_color: String::new(),
            embedded_scripts: Vec::new(),
            has_tools: true,
            auth_headline: String::new(),
            auth_tagline: String::new(),
        }
    }

    /// A duplicate key a page's read met is the styled 409 page for a
    /// browser, in the same shape as the 403 and 429 refusal pages, and the
    /// sanitized 409 JSON for an API caller. Neither carries the driver's
    /// text, which names the table and the column.
    #[tokio::test]
    async fn a_duplicate_on_a_page_is_the_styled_409() {
        let driver = || {
            wafer_run::WaferError::new(
                wafer_run::ErrorCode::AlreadyExists,
                "UNIQUE constraint failed: impresspress__admin__roles.name",
            )
        };
        let request = |accept: &str| {
            let mut msg = Message::new("http.request");
            msg.set_meta("http.header.accept", accept);
            msg
        };

        let page = wafer_block::http_codec::collect_http_response(
            crate::blocks::crud::db_error_page(&request("text/html"), driver(), "test page"),
        )
        .await;
        let html = String::from_utf8_lossy(&page.body);
        assert_eq!(page.status, 409, "{html}");
        let content_type = page
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map(|(_, value)| value.as_str())
            .unwrap_or_default();
        assert!(content_type.starts_with("text/html"), "{content_type}");
        assert!(
            html.contains("Already exists") && html.contains("Go home"),
            "{html}"
        );
        // The tab names the same thing the heading does, as on the 403 and
        // 429 pages.
        assert!(html.contains("<title>Already exists — "), "{html}");
        assert!(
            !html.contains("impresspress__admin"),
            "schema leaked: {html}"
        );

        let api = wafer_block::http_codec::collect_http_response(
            crate::blocks::crud::db_error_page(&request("application/json"), driver(), "test page"),
        )
        .await;
        let json: serde_json::Value = serde_json::from_slice(&api.body).unwrap_or_default();
        assert_eq!(api.status, 409, "{json}");
        assert_eq!(
            json["message"],
            serde_json::json!(crate::blocks::crud::DUPLICATE_KEY),
            "{json}"
        );
    }

    /// An unreachable backend on a page is the styled 503 for a browser and
    /// the sanitized 503 JSON for an API caller — the status a client
    /// retries — and neither carries the backend's text (a D1 error). An
    /// `Internal` failure stays the 500 (D1 outage plan I4b).
    #[tokio::test]
    async fn an_unavailable_backend_on_a_page_is_the_503_and_a_fault_the_500() {
        let request = |accept: &str| {
            let mut msg = Message::new("http.request");
            msg.set_meta("http.header.accept", accept);
            msg
        };
        let outage = || {
            wafer_run::WaferError::new(
                wafer_run::ErrorCode::Unavailable,
                "the variables table could not be read: D1_ERROR: Network connection lost.",
            )
        };

        let page = wafer_block::http_codec::collect_http_response(
            crate::blocks::crud::db_error_page(&request("text/html"), outage(), "test page"),
        )
        .await;
        let html = String::from_utf8_lossy(&page.body);
        assert_eq!(page.status, 503, "{html}");
        assert!(html.contains("Temporarily unavailable"), "{html}");
        assert!(
            !html.contains("D1_ERROR"),
            "the backend's text leaked: {html}"
        );

        let api = wafer_block::http_codec::collect_http_response(
            crate::blocks::crud::db_error_page(&request("application/json"), outage(), "test page"),
        )
        .await;
        let json: serde_json::Value = serde_json::from_slice(&api.body).unwrap_or_default();
        assert_eq!(api.status, 503, "{json}");
        assert_eq!(
            json["message"],
            serde_json::json!(crate::blocks::crud::UNAVAILABLE),
            "{json}"
        );

        let fault =
            wafer_block::http_codec::collect_http_response(crate::blocks::crud::db_error_page(
                &request("text/html"),
                wafer_run::WaferError::new(wafer_run::ErrorCode::Internal, "corrupt row"),
                "test page",
            ))
            .await;
        assert_eq!(fault.status, 500);
    }

    /// A toast travels in the `HX-Trigger` header, and the HTTP codec answers
    /// a header value holding a character outside ASCII with a 500 instead of
    /// sending it. The admin's bulk release toast carries an em dash, so the
    /// action itself answered 500. The escaped JSON is sent, and parses back
    /// to the same message.
    #[tokio::test]
    async fn a_toast_outside_ascii_is_sent_and_parses_back() {
        let message = "Handed 2 keys back \u{2014} caf\u{e9} \u{1f600}";
        let parts = wafer_block::http_codec::collect_http_response(html_response_with_toast(
            maud::html! {},
            message,
            "success",
        ))
        .await;
        assert_eq!(parts.status, 200, "the toast response must be sendable");
        let trigger = parts
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("hx-trigger"))
            .map(|(_, value)| value.clone())
            .expect("an HX-Trigger header");
        assert!(trigger.is_ascii(), "{trigger}");
        let parsed: serde_json::Value = serde_json::from_str(&trigger).expect("valid JSON");
        assert_eq!(parsed["showToast"]["message"], message);
    }

    /// `SiteConfig::load` defaults the auth-panel headline/tagline to the
    /// requested marketing copy when no config var is set.
    #[tokio::test]
    async fn site_config_load_defaults_auth_headline_and_tagline() {
        // Read as auth-ui, the block that renders the auth panel.
        let ctx = crate::test_support::TestContext::new()
            .await
            .running_as(crate::blocks::auth_ui::AUTH_UI_BLOCK_ID);
        let config = SiteConfig::load(&ctx, &wafer_run::Message::new(""))
            .await
            .expect("site config");
        assert_eq!(
            config.auth_headline,
            crate::config_vars::DEFAULT_AUTH_HEADLINE
        );
        assert_eq!(
            config.auth_tagline,
            crate::config_vars::DEFAULT_AUTH_TAGLINE
        );
    }

    /// A white-label deployment overrides both via
    /// `WAFER_RUN_SHARED__AUTH_HEADLINE` / `WAFER_RUN_SHARED__AUTH_TAGLINE`,
    /// same as `WAFER_RUN_SHARED__APP_NAME` overrides `app_name` — the
    /// stock marketing copy must never be baked in unconditionally.
    #[tokio::test]
    async fn site_config_load_honors_auth_headline_and_tagline_overrides() {
        let mut ctx = crate::test_support::TestContext::new().await;
        ctx.set_config(AUTH_HEADLINE_KEY, "Acme Cloud");
        ctx.set_config(AUTH_TAGLINE_KEY, "Built for Acme.");
        let ctx = ctx.running_as(crate::blocks::auth_ui::AUTH_UI_BLOCK_ID);
        let config = SiteConfig::load(&ctx, &wafer_run::Message::new(""))
            .await
            .expect("site config");
        assert_eq!(config.auth_headline, "Acme Cloud");
        assert_eq!(config.auth_tagline, "Built for Acme.");
    }

    fn dashboard_page<'a>(
        config: &'a SiteConfig,
        groups: &'a [NavGroup],
        body: Markup,
    ) -> Page<'a> {
        Page {
            config,
            title: "Dashboard",
            nav_kind: NavKind::Admin,
            nav: groups,
            signed_in: None,
            current_path: "/b/admin/",
            topbar: Topbar {
                crumbs: vec![Crumb {
                    label: "Dashboard",
                    href: None,
                }],
                subtitle: None,
                ..Topbar::default()
            },
            body: body.into(),
        }
    }

    /// The header has one primary: a second `primary_action` is refused,
    /// not quietly swapped for the first.
    #[test]
    #[should_panic(expected = "a page has one primary action")]
    fn a_shell_refuses_a_second_primary_action() {
        use components::{ActionTarget, HeaderAction};
        let _ = Shell::admin("X", "X")
            .primary_action(HeaderAction::new("One", ActionTarget::Link("/1")))
            .primary_action(HeaderAction::new("Two", ActionTarget::Link("/2")));
    }

    #[test]
    fn page_full_render_includes_html_doctype_shell_and_body() {
        let config = site_config();
        let groups = nav_groups::admin();
        let s = dashboard_page(&config, &groups, html! { p { "hello" } })
            .render()
            .into_string();
        assert!(s.contains("<!DOCTYPE html>"));
        assert!(s.contains(r#"class="shell""#));
        assert!(s.contains(r#"id="cmdk""#)); // palette mounted
        assert!(s.contains("hello"));
    }

    /// The shell frames no body: a chat page and a plain page get the same
    /// bare `main`, and the chat (its size container, then its frame) is the
    /// first thing inside it — the
    /// chat template draws its own frame (`.page--chat`, pinned by
    /// `assets::tests::the_shell_paints_no_frame_and_the_chat_draws_its_own`).
    #[test]
    fn chat_page_draws_its_own_frame_inside_a_bare_main() {
        let config = site_config();
        let groups = nav_groups::admin();
        let chat = templates::chat_page(
            templates::ChatFocus::Threads,
            templates::ChatPane {
                label: "Threads",
                body: html! {},
            },
            html! {},
            html! {},
            None,
        );
        let chat = dashboard_page(&config, &groups, chat)
            .render()
            .into_string();
        assert!(
            chat.contains(
                r#"<main class="shell__body" id="content" tabindex="0"><div class="chat-page"><div class="page--chat" data-chat-focus="threads">"#
            ),
            "{chat}"
        );
        let plain = dashboard_page(&config, &groups, html! { p { "x" } })
            .render()
            .into_string();
        assert!(
            plain.contains(r#"<main class="shell__body" id="content" tabindex="0"><p>x</p>"#),
            "{plain}"
        );
    }

    #[tokio::test]
    async fn page_response_returns_raw_body_for_htmx_and_full_doc_otherwise() {
        let config = site_config();
        let groups = nav_groups::admin();

        // Non-htmx → full document with chrome.
        let full = dashboard_page(&config, &groups, html! { p { "hello" } })
            .response(&Message::new("http.request"))
            .collect_buffered()
            .await
            .unwrap();
        let full_body = String::from_utf8(full.body).unwrap_or_default();
        assert!(full_body.contains("<!DOCTYPE html>"));
        assert!(full_body.contains(r#"class="shell""#));

        // htmx partial → raw body, no chrome.
        let mut htmx = Message::new("http.request");
        htmx.set_meta("http.header.hx-request", "true");
        let partial = dashboard_page(&config, &groups, html! { p { "hello" } })
            .response(&htmx)
            .collect_buffered()
            .await
            .unwrap();
        let partial_body = String::from_utf8(partial.body).unwrap_or_default();
        assert!(partial_body.contains("hello"));
        assert!(!partial_body.contains("<!DOCTYPE html>"));
        assert!(!partial_body.contains(r#"class="shell""#));
    }

    /// [`forbidden_response`] for `msg`: its status and body.
    async fn forbidden_page(
        msg: wafer_run::Message,
        reason: &str,
        signed_out: SignedOutAction,
    ) -> (u16, String) {
        // Run as a block that draws pages, as every caller does: the chrome
        // reads the site config under the caller's grants.
        let ctx = crate::test_support::TestContext::new()
            .await
            .running_as(crate::blocks::router::ROUTER_BLOCK_ID);
        page_parts(forbidden_response(&ctx, &msg, reason, signed_out).await).await
    }

    /// [`not_found_response`] for `msg`, run as [`forbidden_page`] runs: its
    /// status and body.
    async fn not_found_page(msg: wafer_run::Message) -> (u16, String) {
        let ctx = crate::test_support::TestContext::new()
            .await
            .running_as(crate::blocks::router::ROUTER_BLOCK_ID);
        page_parts(not_found_response(&ctx, &msg).await).await
    }

    /// A status page's HTTP status and body.
    async fn page_parts(out: wafer_run::OutputStream) -> (u16, String) {
        let buf = out
            .collect_buffered()
            .await
            .expect("a status page is a response");
        let status = buf
            .meta
            .iter()
            .find(|e| e.key == "resp.status")
            .map_or(0, |e| e.value.parse().unwrap_or(0));
        (status, String::from_utf8(buf.body).unwrap_or_default())
    }

    fn browser(mut msg: wafer_run::Message) -> wafer_run::Message {
        msg.set_meta("http.header.accept", "text/html,application/xhtml+xml");
        msg
    }

    const REASON: &str = "Seller account is suspended";

    /// An API caller gets the JSON 403 carrying the reason, by `Accept` and,
    /// for a browser `Accept`, by an `/api/` path — the decision the 404
    /// makes.
    #[tokio::test]
    async fn forbidden_response_is_json_for_an_api_request() {
        let ctx = crate::test_support::TestContext::new().await;
        let mut json = crate::test_support::auth_msg("retrieve", "/b/products/my", "u1");
        json.set_meta("http.header.accept", "application/json");
        let api_path = browser(crate::test_support::auth_msg(
            "retrieve",
            "/b/products/api/own/products",
            "u1",
        ));
        for msg in [json, api_path] {
            let out = forbidden_response(&ctx, &msg, REASON, SignedOutAction::SignIn).await;
            match out.collect_buffered().await {
                Err(wafer_run::streams::output::TerminalNotResponse::Error(error)) => {
                    assert_eq!(error.code, wafer_run::ErrorCode::PermissionDenied);
                    assert_eq!(error.message, REASON, "{}", msg.path());
                }
                _ => panic!("{} must answer the JSON error, not a page", msg.path()),
            }
        }
    }

    /// A signed-out browser gets the bare status page: the reason, and a way
    /// to sign in.
    #[tokio::test]
    async fn forbidden_response_offers_sign_in_to_a_signed_out_browser() {
        let msg = browser(crate::test_support::anon_msg(
            "retrieve",
            "/b/storage/direct/tok",
        ));
        let (status, body) = forbidden_page(msg, REASON, SignedOutAction::SignIn).await;
        assert_eq!(status, 403);
        assert!(body.contains(">403<"), "{body}");
        assert!(body.contains(REASON), "the reason must be shown: {body}");
        assert!(body.contains(r#"href="/b/auth/login""#), "{body}");
        assert!(body.contains("Sign in"), "{body}");
        assert!(
            !body.contains(r#"class="shell""#),
            "no shell when signed out: {body}"
        );
    }

    /// A refusal no account could change (an expired share link) offers a
    /// signed-out visitor the way home, not a sign-in that cannot help.
    #[tokio::test]
    async fn forbidden_response_offers_the_callers_signed_out_action() {
        let msg = browser(crate::test_support::anon_msg(
            "retrieve",
            "/b/storage/direct/tok",
        ));
        let (status, body) =
            forbidden_page(msg, "Share link has expired", SignedOutAction::GoHome).await;
        assert_eq!(status, 403);
        assert!(body.contains("Share link has expired"), "{body}");
        assert!(body.contains(r#"href="/""#), "{body}");
        assert!(body.contains("Go home"), "{body}");
        assert!(!body.contains("Sign in"), "{body}");
    }

    /// A signed-in end user gets the page inside the portal shell, with the
    /// reason and a way back to their account — never "Sign in".
    #[tokio::test]
    async fn forbidden_response_renders_in_the_portal_shell_for_a_signed_in_user() {
        let msg = browser(crate::test_support::auth_msg(
            "retrieve",
            "/b/products/my",
            "u1",
        ));
        let (status, body) = forbidden_page(msg, REASON, SignedOutAction::SignIn).await;
        assert_eq!(status, 403);
        assert!(body.contains(r#"data-nav="portal""#), "{body}");
        assert!(body.contains("status-page--in-shell"), "{body}");
        assert!(body.contains(REASON), "the reason must be shown: {body}");
        assert!(body.contains(r#"href="/b/userportal/""#), "{body}");
        assert!(body.contains("Back to your account"), "{body}");
        assert!(!body.contains("Sign in"), "{body}");
    }

    /// An administrator's 403 is drawn in the admin shell, pointing back to
    /// the dashboard.
    #[tokio::test]
    async fn forbidden_response_renders_in_the_admin_shell_for_an_admin() {
        let msg = browser(crate::test_support::admin_msg(
            "retrieve",
            "/b/products/selling/orders/x",
        ));
        let (status, body) = forbidden_page(msg, REASON, SignedOutAction::SignIn).await;
        assert_eq!(status, 403);
        assert!(body.contains(r#"data-nav="admin""#), "{body}");
        assert!(body.contains(REASON), "{body}");
        assert!(body.contains("Back to the dashboard"), "{body}");
        assert!(!body.contains("Sign in"), "{body}");
    }

    /// A signed-in viewer's 404 keeps the shell they work in: the admin's
    /// for an administrator, the portal's for anyone else, with one `h1`, a
    /// link back to that shell's home and no sidebar item claiming a path
    /// that no item covers.
    #[tokio::test]
    async fn not_found_response_renders_in_the_viewers_shell_when_signed_in() {
        let admin = crate::test_support::admin_msg("retrieve", "/b/admin/zzz-nope");
        let user = crate::test_support::auth_msg("retrieve", "/b/userportal/zzz-nope", "u1");
        for (msg, nav, back) in [
            (
                admin,
                "admin",
                r#"<a class="btn btn--primary" href="/b/admin/">Back to the dashboard</a>"#,
            ),
            (
                user,
                "portal",
                r#"<a class="btn btn--primary" href="/b/userportal/">Back to your account</a>"#,
            ),
        ] {
            let (status, body) = not_found_page(browser(msg)).await;
            assert_eq!(status, 404, "{nav}");
            assert!(body.contains(&format!(r#"data-nav="{nav}""#)), "{body}");
            assert!(body.contains("status-page--in-shell"), "{body}");
            assert!(body.contains(">404<"), "{body}");
            assert!(body.contains("We couldn't find that page."), "{body}");
            assert!(body.contains(back), "{body}");
            assert!(!body.contains("Go home"), "{body}");
            assert_eq!(body.matches("<h1").count(), 1, "{body}");
            assert!(!body.contains(r#"aria-current="page""#), "{body}");
        }
    }

    /// A signed-out browser gets the bare status page and the way home.
    #[tokio::test]
    async fn not_found_response_is_the_bare_page_when_signed_out() {
        let msg = browser(crate::test_support::anon_msg("retrieve", "/zzz-nope"));
        let (status, body) = not_found_page(msg).await;
        assert_eq!(status, 404);
        assert!(body.contains(r#"class="status-page""#), "{body}");
        assert!(body.contains(">404<"), "{body}");
        assert!(
            body.contains(r#"<a class="btn btn--primary" href="/">Go home</a>"#),
            "{body}"
        );
        assert!(!body.contains(r#"class="shell""#), "{body}");
    }

    /// When the site config cannot be read there is no chrome to draw, and a
    /// signed-in viewer gets the bare page, still a 404.
    #[tokio::test]
    async fn not_found_response_is_the_bare_page_when_the_chrome_cannot_be_drawn() {
        // An unframed context is refused every guarded resource, the site
        // config among them.
        let ctx = crate::test_support::TestContext::new().await;
        let msg = browser(crate::test_support::admin_msg("retrieve", "/b/admin/nope"));
        assert!(
            SiteConfig::load(&ctx, &msg).await.is_err(),
            "the site-config read must fail for this test to mean anything"
        );
        let (status, body) = page_parts(not_found_response(&ctx, &msg).await).await;
        assert_eq!(status, 404);
        assert!(body.contains(r#"class="status-page""#), "{body}");
        assert!(body.contains("Go home"), "{body}");
    }

    /// An API caller gets the JSON 404, signed in or not, by `Accept` and by
    /// an `/api/` path.
    #[tokio::test]
    async fn not_found_response_is_json_for_an_api_request() {
        let ctx = crate::test_support::TestContext::new().await;
        let mut json = crate::test_support::admin_msg("retrieve", "/b/admin/nope");
        json.set_meta("http.header.accept", "application/json");
        let api_path = browser(crate::test_support::admin_msg(
            "retrieve",
            "/b/admin/api/nope",
        ));
        for msg in [json, api_path] {
            let out = not_found_response(&ctx, &msg).await;
            match out.collect_buffered().await {
                Err(wafer_run::streams::output::TerminalNotResponse::Error(error)) => {
                    assert_eq!(error.code, wafer_run::ErrorCode::NotFound);
                }
                _ => panic!("{} must answer the JSON error, not a page", msg.path()),
            }
        }
    }

    /// The bare page loads the WebMCP script where there are tools, and only
    /// there.
    #[tokio::test]
    async fn the_bare_page_asks_for_tools_only_where_there_are_some() {
        for (no_tools, loads) in [("", true), ("1", false)] {
            let mut msg = browser(crate::test_support::anon_msg("retrieve", "/b/contact/form"));
            msg.set_meta(crate::routing::META_NO_TOOLS, no_tools);
            let (status, body) = page_parts(server_error_response(&msg)).await;
            assert_eq!(status, 500);
            assert_eq!(body.contains(&assets::webmcp_js_url()), loads, "{body}");
        }
    }

    #[tokio::test]
    async fn unauthenticated_response_redirects_html_to_login() {
        // Browser (HTML) request with an empty identity → 302 to the login page
        // carrying a form-encoded `?redirect=` return path the login page
        // consumes via `is_safe_local_redirect`.
        let mut msg = Message::new("http.request");
        msg.set_meta("req.resource", "/b/chat/hello");
        msg.set_meta("http.header.accept", "text/html,application/xhtml+xml");
        let buf = unauthenticated_response(&msg)
            .collect_buffered()
            .await
            .expect("redirect is a Response terminal");
        let status = buf
            .meta
            .iter()
            .find(|e| e.key == "resp.status")
            .map(|e| e.value.as_str());
        let location = buf
            .meta
            .iter()
            .find(|e| e.key == "resp.header.Location")
            .map(|e| e.value.as_str());
        assert_eq!(status, Some("302"));
        assert_eq!(location, Some("/b/auth/login?redirect=%2Fb%2Fchat%2Fhello"));

        // The query is part of what was asked for.
        msg.set_meta("http.raw_query", "page=2&q=a%20b");
        let location =
            crate::test_support::output_http_header(unauthenticated_response(&msg), "Location")
                .await;
        assert_eq!(
            location.as_deref(),
            Some("/b/auth/login?redirect=%2Fb%2Fchat%2Fhello%3Fpage%3D2%26q%3Da%2520b")
        );
    }

    /// The login page returns to the address it is given or, refusing it, to
    /// its default. So a query it would refuse is left out, and the reader still
    /// lands on the page; a path it refuses is sent as it is, for it to refuse.
    #[tokio::test]
    async fn the_return_path_is_one_the_login_page_accepts_where_there_is_one() {
        use crate::http::is_safe_local_redirect;
        for (path, query, returns_to) in [
            ("/b/storage/", "download=1", "/b/storage/?download=1"),
            ("/b/storage/", "q=https%3A%2F%2Fexample.com", "/b/storage/"),
            ("/b/storage/", "q=a%5Cb", "/b/storage/"),
            ("/b/storage/", "q=caf\u{e9}", "/b/storage/"),
            ("/b/storage/a%2F%2Fb/", "page=2", "/b/storage/a%2F%2Fb/"),
        ] {
            let mut msg = Message::new("http.request");
            msg.set_meta("req.resource", path);
            msg.set_meta("http.header.accept", "text/html");
            msg.set_meta("http.raw_query", query);
            let location =
                crate::test_support::output_http_header(unauthenticated_response(&msg), "Location")
                    .await
                    .expect("a redirect");
            let expected = format!(
                "/b/auth/login?redirect={}",
                crate::util::urlencode(returns_to)
            );
            assert_eq!(location, expected, "{path}?{query}");
            assert_eq!(
                is_safe_local_redirect(returns_to),
                !path.contains("%2F%2F"),
                "{returns_to}"
            );
        }
    }

    /// Only the fixed leading part of an address says it is the API's.
    #[test]
    fn a_segment_the_caller_chose_does_not_make_an_address_the_apis() {
        for api in [
            "/b/storage/api/buckets",
            "/b/storage/api/nope",
            "/b/storage/admin/api/stats",
            "/b/admin/api/users",
        ] {
            assert!(is_api_address(api), "{api}");
        }
        for page in [
            "/b/storage/photos/api/",
            "/b/storage/files/photos/api/spec.json",
            "/b/storage/files/photos/docs/api/spec.json",
            "/b/storage/admin/buckets",
            "/b/admin/api-keys",
            "/api",
            "/",
            "",
        ] {
            assert!(!is_api_address(page), "{page}");
        }
    }

    /// Every block's declared routes, judged as the router's answers judge
    /// them: a route with a literal `api` segment is an API address, and no
    /// other is. One declared with `api` anywhere else fails here, rather than
    /// answer a browser pages where its callers read JSON.
    #[cfg(all(
        feature = "block-files",
        feature = "block-messages",
        feature = "block-products",
        feature = "block-tickets",
        feature = "block-llm",
        feature = "block-vector"
    ))]
    #[test]
    fn every_declared_api_route_is_an_api_address() {
        let infos = crate::test_support::real_block_infos();
        let routes: Vec<&str> = infos
            .iter()
            .flat_map(|info| info.endpoints.iter().map(|ep| ep.path.as_str()))
            .collect();
        assert!(
            routes.iter().filter(|path| is_api_address(path)).count() > 100,
            "the declared routes are read"
        );
        let misjudged: Vec<&&str> = routes
            .iter()
            .filter(|path| is_api_address(path) != path.split('/').any(|s| s == "api"))
            .collect();
        assert!(misjudged.is_empty(), "{misjudged:?}");
    }

    #[tokio::test]
    async fn unauthenticated_response_answers_an_api_caller_401_with_a_challenge() {
        // An API caller (non-HTML Accept) is told to sign in: 401 and the
        // WWW-Authenticate challenge RFC 9110 requires on one, not the 403
        // that means "signed in, but not allowed".
        let mut msg = Message::new("http.request");
        msg.set_meta("req.resource", "/b/chat/hello");
        msg.set_meta("http.header.accept", "application/json");
        let parts =
            wafer_block::http_codec::collect_http_response(unauthenticated_response(&msg)).await;
        assert_eq!(parts.status, 401);
        let challenge = parts
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("www-authenticate"))
            .map(|(_, value)| value.as_str());
        assert_eq!(challenge, Some(crate::http::WWW_AUTHENTICATE));
        let body = String::from_utf8_lossy(&parts.body);
        assert!(body.contains("authentication required"), "{body}");
    }

    #[tokio::test]
    async fn server_error_response_uses_status_template() {
        let mut msg = Message::new("http.request");
        msg.set_meta("http.header.accept", "text/html");
        let out = server_error_response(&msg);
        let buf = out.collect_buffered().await.unwrap();
        let body = String::from_utf8(buf.body).unwrap_or_default();
        assert!(body.contains(">500<"), "body should contain 500 code");
        assert!(
            body.contains("Something went wrong"),
            "body should contain 'Something went wrong' title"
        );
    }

    /// Icons are Lucide SVGs from `ui::icons`, never text characters. A glyph
    /// icon renders in the body font (or, for emoji, the platform's colour
    /// emoji font), so it ignores `currentColor`, ignores the icon set's
    /// stroke weight, and sits on the text baseline instead of the icon grid
    /// -- it cannot be made to match the icons beside it.
    ///
    /// This scans BOTH spellings, because they are equally invisible in a
    /// rendered page but not equally visible in source: a literal `\u{26a0}`
    /// character, and the `\u{...}` Rust escape. Every glyph icon this guard
    /// was written for was in the escaped form -- a grep for emoji characters
    /// over this same tree reported zero hits while six escaped glyph icons
    /// (a speech balloon, a gear, two warning signs, a tick/cross pair and two
    /// back-arrows) were live on real pages. Checking only the literal form
    /// would reproduce exactly that false all-clear.
    ///
    /// General Punctuation (U+2000-U+206F) is deliberately NOT flagged: em
    /// dashes, ellipses and curly quotes are typography, not icons, and this
    /// tree uses them heavily as text.
    ///
    /// Only STRING LITERALS are scanned. Prose comments in this tree use `→`
    /// constantly ("Non-htmx → full document with chrome", "status→color
    /// policy") and none of it reaches a page; scanning whole lines made this
    /// guard fail on 15 comments and 1 real string, which is a guard that gets
    /// deleted rather than obeyed.
    #[test]
    fn pages_use_lucide_icons_not_text_glyphs() {
        /// Pictographs, dingbats, arrows and symbol blocks -- the ranges a
        /// glyph icon is drawn from. Excludes General Punctuation.
        fn is_glyph_icon(c: u32) -> bool {
            matches!(c,
                0x1F300..=0x1FAFF   // emoji / pictographs
                | 0x2190..=0x21FF   // arrows
                | 0x2600..=0x27BF   // misc symbols + dingbats (checkmarks, gear, warning)
                | 0x2B00..=0x2BFF   // misc symbols and arrows
                | 0xFE0F            // variation selector-16 (emoji presentation)
            )
        }

        /// Glyphs that stand for a physical KEY in a keyboard-shortcut hint,
        /// not for an action. The command palette's footer reads
        /// "\u{2191}\u{2193} navigate \u{b7} \u{21b5} open \u{b7} Esc close":
        /// those arrows are what is printed on the arrow keys, the same
        /// convention as \u{2318} for Cmd. Substituting Lucide arrows there
        /// would read as "go up"/"go back" -- an instruction rather than a key
        /// name -- and would not sit inline in a compact hint string.
        const KEYBOARD_HINT_GLYPHS: &[(&str, u32)] = &[
            ("src/ui/palette.rs", 0x2191), // UP ARROW
            ("src/ui/palette.rs", 0x2193), // DOWN ARROW
            ("src/ui/palette.rs", 0x21B5), // RETURN SYMBOL
        ];

        /// The spans of `line` that are inside a double-quoted literal.
        /// Deliberately simple: it tracks `\"` escapes and nothing else, which
        /// is enough because the alternative it must exclude -- comment prose
        /// -- never contains a quote-delimited glyph.
        fn string_spans(line: &str) -> Vec<String> {
            let mut spans = Vec::new();
            let mut cur = String::new();
            let mut in_str = false;
            let mut escaped = false;
            for c in line.chars() {
                if in_str {
                    if escaped {
                        cur.push(c);
                        escaped = false;
                    } else if c == '\\' {
                        cur.push(c);
                        escaped = true;
                    } else if c == '"' {
                        spans.push(std::mem::take(&mut cur));
                        in_str = false;
                    } else {
                        cur.push(c);
                    }
                } else if c == '"' {
                    in_str = true;
                }
            }
            if !cur.is_empty() {
                spans.push(cur);
            }
            spans
        }

        let roots = [
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/blocks"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui"),
        ];
        let mut offenders: Vec<String> = Vec::new();
        for root in roots {
            for entry in walkdir::WalkDir::new(root)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
                // `blocks/email.rs` builds HTML email bodies. Inline SVG is
                // unreliable across mail clients (Gmail strips it outright),
                // so a text glyph is the working mechanism there -- the same
                // carve-out, for the same reason, as the inline-style guard.
                .filter(|e| !e.path().ends_with("blocks/email.rs"))
                // `ui/icons.rs` IS the icon set; its doc comments name the
                // glyphs each icon replaced.
                .filter(|e| !e.path().ends_with("ui/icons.rs"))
            {
                let src = std::fs::read_to_string(entry.path()).unwrap();
                let file = entry
                    .path()
                    .strip_prefix(env!("CARGO_MANIFEST_DIR"))
                    .unwrap_or(entry.path())
                    .display()
                    .to_string();
                let allowed = |cp: u32| {
                    KEYBOARD_HINT_GLYPHS
                        .iter()
                        .any(|(f, c)| *c == cp && file.replace('\\', "/").ends_with(f))
                };
                // Skip `#[cfg(test)]` modules: assertion messages are not
                // rendered markup, and they legitimately use symbols as prose
                // ("no row yet \u{21d2} defaults enabled"). Tracked by brace
                // depth from the `mod ... {` that follows the attribute.
                let mut test_mod_depth: Option<i32> = None;
                let mut pending_cfg_test = false;
                for (n, line) in src.lines().enumerate() {
                    let trimmed = line.trim_start();
                    if let Some(depth) = test_mod_depth.as_mut() {
                        *depth += line.matches('{').count() as i32;
                        *depth -= line.matches('}').count() as i32;
                        if *depth <= 0 {
                            test_mod_depth = None;
                        }
                        continue;
                    }
                    if trimmed.starts_with("#[cfg(test)]") {
                        pending_cfg_test = true;
                        continue;
                    }
                    if pending_cfg_test && trimmed.starts_with("mod ") && line.contains('{') {
                        pending_cfg_test = false;
                        let depth =
                            line.matches('{').count() as i32 - line.matches('}').count() as i32;
                        if depth > 0 {
                            test_mod_depth = Some(depth);
                        }
                        continue;
                    }
                    if trimmed.starts_with("//") {
                        continue; // comment line -- prose, never rendered
                    }
                    for span in string_spans(line) {
                        for c in span.chars() {
                            if is_glyph_icon(c as u32) && !allowed(c as u32) {
                                offenders.push(format!(
                                    "{file}:{}: literal glyph {c:?} (U+{:04X})",
                                    n + 1,
                                    c as u32
                                ));
                            }
                        }
                        // The escaped spelling: `\u{26a0}`.
                        let mut rest = span.as_str();
                        while let Some(i) = rest.find("\\u{") {
                            rest = &rest[i + 3..];
                            let Some(end) = rest.find('}') else { break };
                            if let Ok(cp) = u32::from_str_radix(&rest[..end], 16) {
                                if is_glyph_icon(cp) && !allowed(cp) {
                                    offenders.push(format!(
                                        "{file}:{}: escaped glyph \\u{{{:x}}} (U+{cp:04X})",
                                        n + 1,
                                        cp
                                    ));
                                }
                            }
                            rest = &rest[end..];
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "text glyphs used as icons -- use a `ui::icons::*` Lucide SVG instead \
             (add one if it is missing): {offenders:#?}"
        );
    }

    /// Inline styles bypass the shared style layer, so pages drift out of the
    /// design system one hardcoded colour at a time. The only legitimate use is
    /// handing a runtime value to CSS as a custom property.
    #[test]
    fn pages_carry_no_static_inline_styles() {
        // Both trees: `src/blocks` holds the page code, but `ui/settings_form.rs`
        // carries 28 of its own and is just as much a drift source.
        let roots = [
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/blocks"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui"),
        ];
        let mut offenders = Vec::new();
        for root in roots {
            for entry in walkdir::WalkDir::new(root)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
                .filter(|e| !e.path().ends_with("blocks/email.rs"))
            {
                let src = std::fs::read_to_string(entry.path()).unwrap();
                for (n, line) in src.lines().enumerate() {
                    // `blocks/email.rs` is exempt entirely: it builds HTML email
                    // bodies, and email clients strip `<style>` blocks and do not
                    // load external stylesheets, so inline styles are the only
                    // mechanism that works there. This is the same reason
                    // `assets::BRAND_ACCENT_HEX` exists. Removing them would break
                    // email rendering, not improve it.

                    // `style=(…)`/`style={…}` -- a Rust expression spliced into
                    // the attribute (maud's dynamic-attribute syntax) -- hands a
                    // runtime value to CSS, most often as a custom property
                    // (--size, --chart-color). That is the correct, deliberately
                    // allowed mechanism; skip it outright rather than trying to
                    // parse Rust expressions as CSS.
                    if line.contains("style=(") || line.contains("style={") {
                        continue;
                    }
                    // A *static* `style="…"` attribute is scanned per
                    // declaration, not as a whole line: a declaration is exempt
                    // only when it assigns a custom property itself
                    // (`--foo: …`), not merely because some *other* declaration
                    // on the same line/attribute happens to reference one via
                    // `var(--foo)`. `var(--foo)` as a *value* is exactly as
                    // static/hardcoded as any other literal -- only *setting* a
                    // custom property is the deferred-to-CSS mechanism this
                    // guard exists to preserve. (A line that merely contains
                    // the substring `style="` by coincidence -- e.g. this very
                    // check's own `"style="` string literal, self-scanned
                    // because this guard also walks `src/ui` -- never yields a
                    // colon-bearing declaration below, so it produces no
                    // offenders, same as a real absence.)
                    if let Some(value) = line
                        .split_once("style=\"")
                        .and_then(|(_, rest)| rest.split_once('"'))
                        .map(|(value, _)| value)
                    {
                        for decl in value.split(';').map(str::trim).filter(|d| !d.is_empty()) {
                            let Some((prop, _)) = decl.split_once(':') else {
                                continue;
                            };
                            if !prop.trim().starts_with("--") {
                                offenders.push(format!(
                                    "{}:{} ({decl})",
                                    entry.path().display(),
                                    n + 1
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "static inline styles remain:\n{}",
            offenders.join("\n")
        );
    }

    /// Every first-party source tree the two handler gates below walk.
    ///
    /// The markup lives in `src/blocks` and `src/ui`, but a handler attribute
    /// is a handler attribute wherever it is written, and a gate whose roots
    /// stop short of a directory that can emit HTML is a gate with a hole in
    /// it. So this is every first-party `src` tree in the workspace plus the
    /// one first-party JavaScript directory that is not under a `src`. What is
    /// deliberately outside: vendored and generated trees — `node_modules`,
    /// `pkg`, anything under a `vendor/`, and `*.min.js` — which are not ours
    /// to fix.
    const HANDLER_SCAN_ROOTS: [&str; 8] = [
        concat!(env!("CARGO_MANIFEST_DIR"), "/src"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../impresspress/src"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../impresspress-browser/src"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../impresspress-browser/js"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../impresspress-bundle/src"),
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../impresspress-cloudflare/src"
        ),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../impresspress-native/src"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../impresspress-web/src"),
    ];

    /// Blank every comment in `src` to spaces, keeping the newlines.
    ///
    /// Prose about the rule is not a violation of the rule, and both gates
    /// below scan the whole file rather than line by line — a handler split
    /// across two lines is still a handler — so a comment has to be neutralised
    /// in place rather than skipped. Blanking keeps every line number correct.
    ///
    /// A comment has to OPEN its line to be treated as one, for `/*` exactly as
    /// for `//`. Mid-line, those two characters are far more likely to be part
    /// of a string: `crates/impresspress-web/src/lib.rs` carries a
    /// content-security-policy line reading `https://*.huggingface.co`, and
    /// treating that `/*` as a comment opener blanked every remaining line of
    /// the file — a hole big enough to hide a whole crate behind. A block
    /// comment that opens a line and closes on the same one is blanked only up
    /// to its `*/`, so a handler written after it is still seen.
    fn blank_comments(src: &str) -> String {
        fn blanked(s: &str) -> String {
            " ".repeat(s.chars().count())
        }
        let mut out: Vec<String> = Vec::new();
        let mut in_block = false;
        for line in src.split('\n') {
            let opens = !in_block && line.trim_start().starts_with("/*");
            if in_block || opens {
                match line.find("*/") {
                    Some(i) => {
                        in_block = false;
                        let cut = i + 2;
                        out.push(format!("{}{}", blanked(&line[..cut]), &line[cut..]));
                    }
                    None => {
                        in_block = true;
                        out.push(blanked(line));
                    }
                }
            } else if line.trim_start().starts_with("//") {
                out.push(blanked(line));
            } else {
                out.push(line.to_string());
            }
        }
        out.join("\n")
    }

    /// Every `.rs`/`.js` file under [`HANDLER_SCAN_ROOTS`], as
    /// `(display path, comment-blanked source)`.
    fn handler_scan_sources() -> Vec<(String, String)> {
        let mut out = Vec::new();
        for root in HANDLER_SCAN_ROOTS {
            assert!(
                std::path::Path::new(root).is_dir(),
                "{root} is not a directory — a root that quietly stops existing \
                 is a gate that quietly stops running"
            );
            for entry in walkdir::WalkDir::new(root)
                .into_iter()
                .filter_map(Result::ok)
            {
                let path = entry.path().to_string_lossy().into_owned();
                let ext = entry.path().extension().and_then(|x| x.to_str());
                if !(ext == Some("rs") || ext == Some("js"))
                    || path.ends_with(".min.js")
                    || path.contains("/vendor/")
                {
                    continue;
                }
                let src = std::fs::read_to_string(entry.path()).unwrap();
                out.push((path, blank_comments(&src)));
            }
        }
        out
    }

    /// Every event-handler attribute in `src`, as `(line number, snippet)`.
    ///
    /// Shapes matched: maud's `on…="…"`, `on…='…'`, `on…=(expr)` and
    /// `on…={…}`, and the same in a raw HTML string, with any whitespace —
    /// newlines included — on either side of the `=`, and with the event name
    /// in any case. Those are the four ways a violation has actually been
    /// spelled in this tree plus the ones it could be spelled in next.
    ///
    /// Deliberately not matched:
    ///
    /// - `el.onload = () => …` — a property assignment on an element a script
    ///   built itself. It is not an attribute, the value is a function rather
    ///   than source text, and there is nothing for the escaping rule to bite
    ///   on. The `.` is what tells the two apart.
    /// - an identifier that merely begins with `on` (`once`, `online`), because
    ///   the run of letters has to be followed by `=` and a value opener.
    /// - htmx's `hx-on--…` / `hx-on:…`, whose event name is empty at that
    ///   point. That channel is refused by
    ///   [`pages_carry_no_htmx_eval_attributes`] instead of being silently
    ///   ignored.
    fn handler_attributes(src: &str) -> Vec<(usize, String)> {
        let bytes = src.as_bytes();
        let mut found = Vec::new();
        for (i, _) in src.match_indices("on") {
            if i > 0 {
                let prev = bytes[i - 1] as char;
                if prev.is_ascii_alphanumeric() || prev == '_' || prev == '.' {
                    continue;
                }
            }
            let rest = &src[i + 2..];
            let name_len = rest.chars().take_while(char::is_ascii_alphabetic).count();
            if name_len == 0 {
                continue;
            }
            let Some(value) = rest[name_len..].trim_start().strip_prefix('=') else {
                continue;
            };
            if !value.trim_start().starts_with(['"', '\'', '(', '{']) {
                continue;
            }
            let snippet = src[i..]
                .chars()
                .take(48)
                .map(|c| if c == '\n' { ' ' } else { c })
                .collect();
            found.push((src[..i].matches('\n').count() + 1, snippet));
        }
        found
    }

    /// The detector sees every shape a handler can be written in, and none of
    /// the shapes that only look like one.
    ///
    /// Without this the gate's own coverage is unfalsifiable: it passes on a
    /// clean tree whether it can see anything or not, and four of these cases
    /// were false negatives it used to have — a single-quoted value, whitespace
    /// after the `=`, a capitalised event name, and an attribute split across
    /// lines.
    #[test]
    fn handler_attribute_detector_sees_every_shape() {
        // Every fixture spells the handler prefix `{on}` and substitutes it,
        // because a literal one written out here would be a real violation in
        // a real scanned file — this one — and the gate below would fail on its
        // own test data.
        let fixture = |s: &str| blank_comments(&s.replace("{on}", "on"));

        for spelling in [
            r#"button {on}click="doThing()" { }"#,
            r#"<button {on}click='doThing()'>"#,
            r#"a {on}click = "doThing()""#,
            r#"<button {on}Click="doThing()">"#,
            "button\n    {on}mouseover=\"doThing()\"",
            "button {on}click\n  =\"doThing()\"",
            r#"select {on}change={"go('" (id) "')"}"#,
            r#"button {on}click=(format!("go('{id}')"))"#,
        ] {
            assert!(
                !handler_attributes(&fixture(spelling)).is_empty(),
                "the gate must see `{spelling}`"
            );
        }
        for innocent in [
            "script.{on}load = () => resolve(window.Stripe);",
            r#"el.textC{on}tent = "hello";"#,
            r#"form hx-{on}--after-request="location.reload()""#,
            r#"// {on}click="doThing()""#,
            r#"/// {on}click="doThing()""#,
            "/*\n * {on}click=\"doThing()\"\n */",
        ] {
            assert!(
                handler_attributes(&fixture(innocent)).is_empty(),
                "the gate must not flag `{innocent}`"
            );
        }

        // The one accepted over-match, pinned so it is a decision rather than a
        // surprise. An identifier that happens to start with `on` and is
        // assigned a string or a parenthesised expression is indistinguishable
        // from an attribute by shape alone — `let once = "first";` and
        // `onclick = "doThing()"` differ only in what the letters spell. The
        // gate errs toward flagging, because it is loud when it is wrong and
        // silent when it is too narrow, and a security-hygiene door should fail
        // the noisy way. Nothing in the workspace trips it today; if something
        // does, rename the binding.
        for over_match in [r#"let {on}ce = "first";"#, r#"{on}going = (a + b);"#] {
            assert!(
                !handler_attributes(&fixture(over_match)).is_empty(),
                "this over-match is documented as accepted: `{over_match}`"
            );
        }
    }

    /// No page emits an event-handler attribute. Behaviour is declared with
    /// `data-action` and read by a delegated listener — the rule and the shared
    /// vocabulary are written out in `ui/assets/chrome.js`, and the reason it
    /// exists is at `blocks/admin/pages/network.rs`: maud escapes an attribute
    /// value as HTML, but an `onclick` value is not HTML, it is JavaScript
    /// source, so nothing stands between interpolated text and script
    /// execution. None of the 104 occurrences this replaced was a live sink —
    /// every interpolating one was traced to a closed set — but there was no
    /// door keeping the next one safe, and this is that door.
    #[test]
    fn pages_carry_no_event_handler_attributes() {
        let mut offenders = Vec::new();
        for (path, src) in handler_scan_sources() {
            for (line, snippet) in handler_attributes(&src) {
                offenders.push(format!("{path}:{line} ({snippet})"));
            }
        }
        assert!(
            offenders.is_empty(),
            "event-handler attributes remain — declare a `data-action` verb and \
             read it from a delegated listener instead:\n{}",
            offenders.join("\n")
        );
    }

    /// Every htmx attribute in `src` whose value htmx would compile with
    /// `new Function`, or whose value this scan cannot rule out as one, as
    /// `(line number, snippet)`.
    ///
    /// Four shapes, and they are every place htmx 2 evaluates attribute text:
    ///
    /// - `hx-on…` in any spelling (`hx-on:click`, `hx-on--after-request`,
    ///   `hx-on::load`) — the handler body is compiled as a function;
    /// - `hx-vars` — its whole value is evaluated, always;
    /// - `hx-vals` / `hx-headers` whose value opens with `js:` or
    ///   `javascript:` — the rest is evaluated;
    /// - `hx-trigger` whose value holds a `[` — the bracketed filter is
    ///   evaluated.
    ///
    /// The attribute name is matched with its `data-` twin (`data-hx-on…`),
    /// which htmx reads identically. The first two are flagged whatever the
    /// value. The last two turn on the value's text, which is only known as
    /// far as it is literal — see [`htmx_value`] for how a value is read and
    /// where a splice begins — so the rule for them is: flag unless the
    /// literal text PROVES the value safe.
    ///
    /// - `hx-vals` / `hx-headers`: htmx trims the value and tests its prefix.
    ///   Flagged when the literal text before the first splice, trimmed,
    ///   starts with `js:`/`javascript:`, or when a splice follows a literal
    ///   prefix that is still the start of one of them — the empty prefix
    ///   included, so `hx-vals=(expr)` is flagged and
    ///   `hx-vals={"{\"id\": " (id) "}"}` is not.
    /// - `hx-trigger`: flagged when the literal text holds a `[` or the value
    ///   has any splice at all, because a `[` can arrive anywhere in it.
    fn htmx_eval_attributes(src: &str) -> Vec<(usize, String)> {
        let mut found = Vec::new();
        let mut flag = |i: usize| {
            let snippet = src[i..]
                .chars()
                .take(48)
                .map(|c| if c == '\n' { ' ' } else { c })
                .collect();
            found.push((src[..i].matches('\n').count() + 1, snippet));
        };
        for (i, _) in src.match_indices("hx-") {
            let before = src[..i].strip_suffix("data-").unwrap_or(&src[..i]);
            if before
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                continue;
            }
            let rest = &src[i + 3..];
            let name_len = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':'))
                .count();
            let name = &rest[..name_len];
            let after = i + 3 + name_len;
            let hit = match name {
                "vars" => true,
                "vals" | "headers" => htmx_value(&src[after..]).is_some_and(|v| {
                    let known = v.literal.trim_start();
                    ["js:", "javascript:"].iter().any(|eval| {
                        known.starts_with(eval) || (v.spliced && eval.starts_with(known))
                    })
                }),
                "trigger" => {
                    htmx_value(&src[after..]).is_some_and(|v| v.spliced || v.literal.contains('['))
                }
                _ => name == "on" || name.starts_with("on-") || name.starts_with("on:"),
            };
            if hit {
                flag(i);
            }
        }
        found
    }

    /// An attribute value as far as its source text shows it.
    #[derive(Debug)]
    struct HtmxValue {
        /// The value's literal text, unescaped, up to its first splice.
        literal: String,
        /// Whether a splice — text only known at run time — follows
        /// `literal`. What comes after the first splice is not read: neither
        /// rule in [`htmx_eval_attributes`] could clear a value on it.
        spliced: bool,
    }

    /// The value of the attribute whose name `rest` follows, or `None` for a
    /// bare attribute or one not followed by `=`.
    ///
    /// The value's opener decides how it is read:
    ///
    /// - `"…"` / `'…'`, and `\"…\"` / `\'…\'` inside a Rust string holding
    ///   raw HTML — literal text, with a backslash escaping the next
    ///   character, decoded. A Rust raw string (`r"…"`, `r#"…"#`, any
    ///   number of `#`s) reads the same, with no escapes. A placeholder
    ///   inside either is a splice: `${…}` in a JS
    ///   template literal, and `{name}` / `{}` / `{:…}` in a Rust format
    ///   string, where `{{` is one literal `{`. A JSON object never opens
    ///   like a placeholder (`{"` or `{{`), and a
    ///   literal that only looks like a placeholder is over-matched rather
    ///   than guessed at.
    /// - maud's `(expr)` and `[option]` — a splice from the first character.
    /// - maud's `{…}` — its string literals are literal text and anything
    ///   else (a `(expr)` splice, an `@if`) is a splice.
    /// - anything else — an unquoted HTML value, literal up to whitespace,
    ///   `>` or a quote.
    fn htmx_value(rest: &str) -> Option<HtmxValue> {
        let value = rest.trim_start().strip_prefix('=')?.trim_start();
        let mut out = HtmxValue {
            literal: String::new(),
            spliced: false,
        };
        if let Some((body, close)) = raw_string_opener(value) {
            htmx_quoted(&mut out, body, &close, true, false);
            return Some(out);
        }
        match value.chars().next()? {
            q @ ('"' | '\'') => {
                htmx_quoted(&mut out, &value[1..], &q.to_string(), true, true);
            }
            '\\' if value[1..].starts_with(['"', '\'']) => {
                let close = &value[..2];
                htmx_quoted(&mut out, &value[2..], close, true, true);
            }
            '(' | '[' => out.spliced = true,
            '{' => {
                let mut body = &value[1..];
                loop {
                    body = body.trim_start();
                    if let Some((s, close)) = raw_string_opener(body) {
                        body = htmx_quoted(&mut out, s, &close, false, false);
                        if out.spliced {
                            break;
                        }
                    } else if let Some(s) = body.strip_prefix('"') {
                        body = htmx_quoted(&mut out, s, "\"", false, true);
                        if out.spliced {
                            break;
                        }
                    } else if body.starts_with('}') || body.is_empty() {
                        break;
                    } else {
                        out.spliced = true;
                        break;
                    }
                }
            }
            _ => {
                out.literal = value
                    .chars()
                    .take_while(|c| !c.is_whitespace() && !matches!(c, '>' | '"' | '\''))
                    .collect();
            }
        }
        Some(out)
    }

    /// When `src` opens a Rust raw string — `r"`, `r#"`, `r##"`, … — the
    /// text after the opener and the closer that ends it (`"` and as many
    /// `#`s).
    fn raw_string_opener(src: &str) -> Option<(&str, String)> {
        let rest = src.strip_prefix('r')?;
        let hashes = rest.chars().take_while(|&c| c == '#').count();
        let body = rest[hashes..].strip_prefix('"')?;
        Some((body, format!("\"{}", "#".repeat(hashes))))
    }

    /// Read one quoted literal of an [`HtmxValue`] into `out`, from just
    /// after its opener up to `close`, and return what follows the closer —
    /// or `""` once a placeholder splice is met, when `placeholders` says the
    /// literal is one that can hold them. With `escapes`, a backslash escape
    /// is decoded to the character it stands for (`\t` is a tab, which htmx's
    /// trim removes before it tests for `js:`); a raw string has none.
    fn htmx_quoted<'a>(
        out: &mut HtmxValue,
        body: &'a str,
        close: &str,
        placeholders: bool,
        escapes: bool,
    ) -> &'a str {
        let mut chars = body.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            if body[at..].starts_with(close) {
                return &body[at + close.len()..];
            }
            if escapes && c == '\\' {
                let Some((_, escaped)) = chars.next() else {
                    break;
                };
                match escaped {
                    'n' => out.literal.push('\n'),
                    't' => out.literal.push('\t'),
                    'r' => out.literal.push('\r'),
                    '0' => out.literal.push('\0'),
                    'x' | 'u' => {
                        // `\x41` or `\u{41}`: the hex digits, braces aside.
                        let mut hex = String::new();
                        while let Some(&(_, h)) = chars.peek() {
                            let braced = escaped == 'u' && matches!(h, '{' | '}');
                            if !(h.is_ascii_hexdigit() || braced)
                                || (escaped == 'x' && hex.len() == 2)
                            {
                                break;
                            }
                            chars.next();
                            if h == '}' {
                                break;
                            }
                            if h != '{' {
                                hex.push(h);
                            }
                        }
                        if let Some(ch) =
                            u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                        {
                            out.literal.push(ch);
                        }
                    }
                    // A line continuation: the newline and the indentation
                    // after it are not part of the string.
                    '\n' => {
                        while chars.peek().is_some_and(|&(_, w)| w.is_whitespace()) {
                            chars.next();
                        }
                    }
                    other => out.literal.push(other),
                }
                continue;
            }
            let next = body[at + c.len_utf8()..].chars().next();
            if placeholders && c == '{' && next == Some('{') {
                // A format string's escaped brace: one literal `{`.
                chars.next();
                out.literal.push(c);
                continue;
            }
            let placeholder = (c == '$' && next == Some('{'))
                || (c == '{'
                    && next.is_some_and(|n| {
                        n.is_ascii_alphanumeric() || matches!(n, '_' | '}' | ':')
                    }));
            if placeholders && placeholder {
                out.spliced = true;
                return "";
            }
            out.literal.push(c);
        }
        ""
    }

    /// The detector sees every eval-shaped htmx attribute, and none of the
    /// htmx attributes that only resemble one.
    #[test]
    fn htmx_eval_attribute_detector_sees_every_shape() {
        // Spelled `{hx}` and substituted, because this file is scanned and a
        // literal here would be a violation in its own test data.
        let fixture = |s: &str| blank_comments(&s.replace("{hx}", "hx-"));

        for spelling in [
            r#"form {hx}on--after-request="location.reload()""#,
            r#"<button {hx}on:click="go()">"#,
            r#"div {hx}on::load="go()""#,
            r#"div data-{hx}on:click="go()""#,
            r#"div {hx}vars="a:1""#,
            r#"div {hx}vals="js:{a: 1}""#,
            r#"div {hx}vals='javascript:{a: 1}'"#,
            r#"div {hx}headers={"js:" (expr)}"#,
            r#"div {hx}trigger="click[ctrlKey]""#,
            r#"div {hx}trigger = "every 2s [ready()]""#,
            "div\n    {hx}on--after-request=(body)",
            // Values built by an expression: what they hold is only known at
            // run time, so the literal text has to prove them safe or they
            // are flagged.
            r#"div {hx}trigger=(trigger)"#,
            r#"div {hx}trigger=[maybe_trigger]"#,
            r#"div {hx}trigger={"every " (secs) "s"}"#,
            r#"div {hx}vals=(format!("js:{{a: {n}}}"))"#,
            r#"div {hx}vals=(vals)"#,
            r#"div {hx}headers={(prefix) "{}"}"#,
            r#"div {hx}vals={"  j" (rest)}"#,
            r#"format!("<div {hx}vals='{vals}'>")"#,
            r#"`<div {hx}trigger="${trigger}">`"#,
            r#""<div {hx}vals=\"js:{a: 1}\">""#,
            r#"<div {hx}trigger=click[ctrlKey]>"#,
            r##"div {hx}trigger=r#"click[ctrlKey]"#"##,
            r##"div {hx}vals=r#"js:{a:1}"#"##,
            r###"div {hx}vals=r##"js:{"a": "#"}"##"###,
            r#"div {hx}vals=r"javascript:{a:1}""#,
            r##"div {hx}headers={r#"js:"# (expr)}"##,
            r#"div {hx}vals="\tjs:{a:1}""#,
            r#"div {hx}vals="\n  js:{a:1}""#,
            r#"div {hx}vals="\u{20}js:{a:1}""#,
            r#"div {hx}vals={"\x20" "js:{a:1}"}"#,
        ] {
            assert!(
                !htmx_eval_attributes(&fixture(spelling)).is_empty(),
                "the gate must see `{spelling}`"
            );
        }
        for innocent in [
            r#"form {hx}post="/b/x" {hx}swap="none""#,
            r#"div {hx}vals='{"a": 1}'"#,
            r#"div {hx}headers={"{\"a\": 1}"}"#,
            r#"div {hx}trigger="load""#,
            r#"input {hx}trigger="input changed delay:300ms""#,
            r##"div {hx}target="#list" {hx}confirm="Sure?""##,
            r#"div data-reload-on-success"#,
            r#"// {hx}on--after-request="x()""#,
            r#"/// {hx}vars="a:1""#,
            // A splice after a literal prefix that already decides the value.
            r#"div {hx}vals={"{\"id\": " (id) "}"}"#,
            r#"format!("<div {hx}vals='{{\"id\": {id}}}'>")"#,
            r#""<div {hx}trigger=\"load\">""#,
            r#"<div {hx}trigger=load>"#,
            r##"div {hx}vals=r#"{"a": 1}"#"##,
            r##"div {hx}trigger=r#"load"#"##,
            r#"div {hx}vals="\tjsx""#,
        ] {
            assert!(
                htmx_eval_attributes(&fixture(innocent)).is_empty(),
                "the gate must not flag `{innocent}`"
            );
        }
    }

    /// No page carries an htmx attribute that htmx would evaluate.
    ///
    /// Every page is served under a content-security policy with no
    /// `'unsafe-eval'` (`wafer-run/security-headers` refuses to add one), and
    /// `ui::layout::page` sets htmx's `allowEval` to false, so any such
    /// attribute is dead on arrival: the control renders, and the behaviour
    /// it declares never runs. What a control does after its request succeeds
    /// is declared with the `data-*-on-success` attributes that
    /// `ui/assets/chrome.js` section 5 applies; the Playwright spec
    /// `crates/impresspress-web/tests/e2e/htmx-success-effects.spec.ts` proves
    /// they run under the real header.
    #[test]
    fn pages_carry_no_htmx_eval_attributes() {
        let mut offenders = Vec::new();
        for (path, src) in handler_scan_sources() {
            for (line, snippet) in htmx_eval_attributes(&src) {
                offenders.push(format!("{path}:{line} ({snippet})"));
            }
        }
        assert!(
            offenders.is_empty(),
            "htmx attributes that need eval remain — they never run under the \
             served CSP. Declare the effect with a `data-*-on-success` \
             attribute (ui/assets/chrome.js, section 5) or a delegated \
             listener instead:\n{}",
            offenders.join("\n")
        );
    }

    /// `pages_carry_no_static_inline_styles` above only sees a static
    /// `style` attribute. Two other ways of hardcoding presentation are
    /// invisible to it *by construction*, not merely by directory scope
    /// (task 12e):
    ///
    /// 1. A page-local `const FOO_CSS: &str = "…"` rendered into an inline
    ///    `<style>` block -- real CSS, but outside `ui/styles/` where no
    ///    central audit sees it.
    /// 2. A JS `.style.<prop>` assignment carrying a literal value (e.g.
    ///    `row.style.cssText` or `el.style.display` set to a quoted
    ///    constant) -- per-element hardcoded styling that evades the first
    ///    guard because the attribute it scans for never appears; only a
    ///    JS property access does.
    ///
    /// A *template-interpolated* `.style.` assignment (a Rust `format!`
    /// value threaded into the JS, visible on the line as a `{…}`
    /// placeholder) is the legitimate dynamic case and is deliberately
    /// allowed -- e.g. a runtime-computed percentage or pixel offset.
    ///
    /// Deliberately a second, separately-scoped test rather than folded
    /// into `pages_carry_no_static_inline_styles`: broadening that guard's
    /// own pattern would immediately re-fail every file 12a-12d already
    /// cleared, destroying the invariant that a cleared file stays clear.
    #[test]
    fn pages_carry_no_page_local_style_drift() {
        // Scopes the dynamic-value check (below) to the assigned expression
        // only, not the rest of the physical line. This codebase's JS is
        // written as single minified lines, so a `{` from an unrelated
        // later callback/object literal in the same statement chain (e.g.
        // `.forEach(function(x){...})`, `JSON.stringify(y||{})`) must not
        // suppress a real offender -- exactly the false negative that let
        // two `row.style.cssText='...'` sites in `productManagerLoadPresets`/
        // `productManagerLoadLinks` survive an earlier version of this
        // guard undetected. A quoted string literal (the common case for a
        // style value) is scoped to its own contents; an unquoted
        // expression (e.g. a ternary of two literals) is scoped to the next
        // top-level `;` that ends the statement.
        fn assigned_expr(value: &str) -> &str {
            if let Some(quote @ ('\'' | '"')) = value.chars().next() {
                let rest = &value[1..];
                let mut escaped = false;
                for (i, c) in rest.char_indices() {
                    if escaped {
                        escaped = false;
                        continue;
                    }
                    if c == '\\' {
                        escaped = true;
                        continue;
                    }
                    if c == quote {
                        return &rest[..i];
                    }
                }
                return rest;
            }
            match value.find(';') {
                Some(end) => &value[..end],
                None => value,
            }
        }

        let roots = [
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/blocks"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui"),
        ];
        let mut css_const_offenders = Vec::new();
        let mut style_assignment_offenders = Vec::new();
        for root in roots {
            for entry in walkdir::WalkDir::new(root)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
                // This file's own detection code below necessarily contains
                // the patterns it searches for, in code form (not just the
                // doc comments the `//` skip above handles) -- e.g. the
                // literal `"_CSS:"` needle. Same shape as guard 1's
                // `blocks/email.rs` exemption: a legitimate, load-bearing
                // reason, not scope-narrowing.
                .filter(|e| !e.path().ends_with("ui/mod.rs"))
            {
                let src = std::fs::read_to_string(entry.path()).unwrap();
                for (n, line) in src.lines().enumerate() {
                    let loc = || format!("{}:{}", entry.path().display(), n + 1);

                    // Skip comments entirely for both vectors below (doc/
                    // inline notes quoting the pattern aren't drift).
                    let trimmed = line.trim_start();
                    if trimmed.starts_with("//") {
                        continue;
                    }

                    // Vector 1: `const SOMETHING_CSS: &str = …` outside
                    // ui/styles/ (every file this test walks IS outside
                    // ui/styles/, since that directory holds only .css
                    // files, not .rs -- so any hit here is an offender).
                    if line.contains("_CSS:") && line.contains("&str") {
                        // A const bound to `include_str!` of a real `.css`
                        // file is not drift. What this vector exists to catch
                        // is CSS written as a Rust string literal, where no
                        // stylesheet tooling -- and no central audit, and not
                        // the class guard below -- can ever see it. A `.css`
                        // file is visible to all three; it just belongs to a
                        // block instead of the shared bundle.
                        //
                        // A block owning its stylesheet is deliberate, not a
                        // shortcut: `blocks::dev`'s assets are served from its
                        // own `/b/dev/static/` tier at the block's `Admin`
                        // access, and must be absent entirely from a build
                        // without `block-dev`. Folding them into `ui/styles/`
                        // would ship sandbox CSS to every deployment,
                        // including the Cloudflare build that deliberately
                        // carries no block-dev at all.
                        let from_stylesheet_file =
                            line.contains("include_str!") && line.contains(".css");
                        if !from_stylesheet_file {
                            css_const_offenders.push(loc());
                        }
                    }

                    // Vector 2: a literal-value `.style.<prop> = …`
                    // assignment.
                    let mut search_from = 0;
                    while let Some(rel) = line[search_from..].find(".style.") {
                        let prop_start = search_from + rel + ".style.".len();
                        let rest = &line[prop_start..];
                        // Property name: identifier chars only.
                        let prop_len = rest
                            .find(|c: char| !c.is_alphanumeric())
                            .unwrap_or(rest.len());
                        let after_prop = rest[prop_len..].trim_start();
                        // An assignment is a single `=` not immediately
                        // followed (or, since we trimmed whitespace-only
                        // before it, preceded) by another `=` -- so `===`/
                        // `==` (a comparison, e.g. `m.style.display ===
                        // 'none'`) is excluded.
                        if let Some(stripped) = after_prop.strip_prefix('=') {
                            if !stripped.starts_with('=') {
                                let value = stripped.trim_start();
                                // Dynamic case: a Rust `format!` placeholder
                                // threaded into this JS, inside the assigned
                                // expression itself (see `assigned_expr`
                                // above for why this isn't just "the rest of
                                // the line").
                                if !assigned_expr(value).contains('{') {
                                    style_assignment_offenders.push(loc());
                                }
                            }
                        }
                        search_from = prop_start + prop_len;
                    }
                }
            }
        }
        // Both asserted together (rather than the first short-circuiting
        // before the second runs) so a single failing run always reports
        // the full picture of both vectors.
        assert!(
            css_const_offenders.is_empty() && style_assignment_offenders.is_empty(),
            "page-local *_CSS stylesheet constants remain (migrate into ui/styles/components/*.css):\n{}\n\
             literal-value `.style.` JS assignments remain (convert to a class or the `hidden` IDL property):\n{}",
            css_const_offenders.join("\n"),
            style_assignment_offenders.join("\n"),
        );
    }

    /// From `chars[open]` (which must be `{`), scan forward tracking brace
    /// depth, skipping over string/char literals (plain and raw) and
    /// comments so their contents never perturb brace counting or get
    /// misread as markup. Returns the index one past the matching closing
    /// `}`, plus a "masked" copy of `chars[open..end]` where every
    /// string/char-literal character and every comment character has been
    /// replaced with a space (newlines are kept as newlines, so
    /// line-number arithmetic on the masked copy still lines up with the
    /// real source).
    fn scan_delimited_block(chars: &[char], open: usize) -> (usize, Vec<char>) {
        enum St {
            Code,
            Str,
            Char,
            RawStr(usize),
            LineComment,
            BlockComment,
        }
        let n = chars.len();
        let mut depth = 0i32;
        let mut j = open;
        let mut masked = Vec::with_capacity(n - open);
        let mut state = St::Code;
        while j < n {
            let c = chars[j];
            match state {
                St::LineComment => {
                    masked.push(if c == '\n' { '\n' } else { ' ' });
                    if c == '\n' {
                        state = St::Code;
                    }
                    j += 1;
                }
                St::BlockComment => {
                    if c == '*' && chars.get(j + 1) == Some(&'/') {
                        masked.push(' ');
                        masked.push(' ');
                        j += 2;
                        state = St::Code;
                        continue;
                    }
                    masked.push(if c == '\n' { '\n' } else { ' ' });
                    j += 1;
                }
                St::Str => {
                    if c == '\\' && j + 1 < n {
                        masked.push(' ');
                        masked.push(' ');
                        j += 2;
                        continue;
                    }
                    masked.push(if c == '\n' { '\n' } else { ' ' });
                    j += 1;
                    if c == '"' {
                        state = St::Code;
                    }
                }
                St::RawStr(hashes) => {
                    if c == '"' {
                        let mut k = j + 1;
                        let mut cnt = 0;
                        while k < n && chars[k] == '#' && cnt < hashes {
                            k += 1;
                            cnt += 1;
                        }
                        if cnt == hashes {
                            masked.resize(masked.len() + (k - j), ' ');
                            j = k;
                            state = St::Code;
                            continue;
                        }
                    }
                    masked.push(if c == '\n' { '\n' } else { ' ' });
                    j += 1;
                }
                St::Char => {
                    if c == '\\' && j + 1 < n {
                        masked.push(' ');
                        masked.push(' ');
                        j += 2;
                        continue;
                    }
                    masked.push(if c == '\n' { '\n' } else { ' ' });
                    j += 1;
                    if c == '\'' {
                        state = St::Code;
                    }
                }
                St::Code => {
                    if c == '/' && chars.get(j + 1) == Some(&'/') {
                        state = St::LineComment;
                        masked.push(' ');
                        masked.push(' ');
                        j += 2;
                        continue;
                    }
                    if c == '/' && chars.get(j + 1) == Some(&'*') {
                        state = St::BlockComment;
                        masked.push(' ');
                        masked.push(' ');
                        j += 2;
                        continue;
                    }
                    if c == 'r' {
                        let mut k = j + 1;
                        let mut hashes = 0usize;
                        while k < n && chars[k] == '#' {
                            hashes += 1;
                            k += 1;
                        }
                        if k < n && chars[k] == '"' {
                            masked.resize(masked.len() + (k + 1 - j), ' ');
                            j = k + 1;
                            state = St::RawStr(hashes);
                            continue;
                        }
                    }
                    if c == '"' {
                        state = St::Str;
                        masked.push(' ');
                        j += 1;
                        continue;
                    }
                    if c == '\'' {
                        // Distinguish a char literal ('x' or '\x' followed
                        // by a closing quote) from a lifetime ('a, 'static)
                        // -- a lifetime is not a string, so it must not
                        // suppress brace-counting or get masked.
                        let is_char_lit = (chars.get(j + 1) != Some(&'\\')
                            && chars.get(j + 2) == Some(&'\''))
                            || (chars.get(j + 1) == Some(&'\\') && chars.get(j + 3) == Some(&'\''));
                        if is_char_lit {
                            state = St::Char;
                            masked.push(' ');
                            j += 1;
                            continue;
                        }
                        masked.push(c);
                        j += 1;
                        continue;
                    }
                    if c == '{' {
                        depth += 1;
                        masked.push(c);
                        j += 1;
                        continue;
                    }
                    if c == '}' {
                        depth -= 1;
                        masked.push(c);
                        j += 1;
                        if depth == 0 {
                            break;
                        }
                        continue;
                    }
                    masked.push(c);
                    j += 1;
                }
            }
        }
        (j, masked)
    }

    /// Every `#[cfg(test)] mod ident { ... }` span in the file, as
    /// `(attribute_start, block_end)` char indices. `html!` invocations
    /// inside these spans are unit-test fixtures, not real pages -- a
    /// throwaway `html! { span .av {} }` built to exercise a template
    /// function's slot handling was never meant as a real design-system
    /// class, and scanning it produces exactly that false positive (this
    /// guard's own development tripped on `.av`/`.logo`/`.probe-icon`/
    /// `.probe-primary`/`.probe-spark`/`.probe-icon-users`/
    /// `.probe-icon-storage`, all test-only, none ever rendered on a real
    /// page). Only the `#[cfg(test)] mod ...` shape is recognized -- the
    /// only shape this codebase actually uses for gating a whole test
    /// module (154 of 164 `#[cfg(test)]` occurrences in `src/blocks` +
    /// `src/ui`; the other 10 gate individual non-html!-bearing seed-data
    /// helper functions, which this scan simply won't find a `mod` after,
    /// so they're harmlessly skipped).
    fn find_test_mod_spans(chars: &[char]) -> Vec<(usize, usize)> {
        let attr: Vec<char> = "#[cfg(test)]".chars().collect();
        let mut spans = Vec::new();
        let mut i = 0;
        'outer: while i + attr.len() <= chars.len() {
            if chars[i..i + attr.len()] != attr[..] {
                i += 1;
                continue;
            }
            let attr_start = i;
            let search_end = (i + attr.len() + 400).min(chars.len());
            let mut k = i + attr.len();
            while k + 3 < search_end {
                let is_mod_kw = chars[k] == 'm'
                    && chars[k + 1] == 'o'
                    && chars[k + 2] == 'd'
                    && chars.get(k + 3).is_some_and(|c| c.is_whitespace());
                if is_mod_kw {
                    let mut p = k + 3;
                    while p < search_end && chars[p].is_whitespace() {
                        p += 1;
                    }
                    while p < search_end && (chars[p].is_alphanumeric() || chars[p] == '_') {
                        p += 1;
                    }
                    while p < search_end && chars[p].is_whitespace() {
                        p += 1;
                    }
                    if p < search_end && chars[p] == '{' {
                        let (end, _masked) = scan_delimited_block(chars, p);
                        spans.push((attr_start, end));
                        i = end;
                        continue 'outer;
                    }
                }
                k += 1;
            }
            i += 1;
        }
        spans
    }

    /// Maud's dot-shorthand class syntax, in each of its spellings:
    /// `div .card__body { ... }`, `.alert .alert--success .mb-4`, a chain on
    /// one element (`button .btn.btn--primary`, `span.badge.badge-info`) and
    /// a class straight after its tag or id (`section.card`,
    /// `div#main.card`).
    ///
    /// A `.` opens a class at a maud "new selector position": the very start
    /// of the block, or after whitespace, `{`, `}` or `;`. It continues a
    /// chain right after a class just read, or right after a class splice
    /// (`div.(variant).card`, whose spliced class is a Rust expression and
    /// is not read). And it follows an element name or id (`section`,
    /// `div#main`) that itself starts at such a position.
    ///
    /// What is not markup is skipped by where it sits. A Rust expression is
    /// inside a splice (`(item.card)`, `[cond]`), so nothing is read inside
    /// parentheses or brackets. A control line is Rust, not markup:
    /// `@if offer.card {` to its `{`, and `@let x = if a { b.c } else { d };`
    /// to its `;`. That is what tells `section.card` (a tag and a class) from
    /// `offer.card` (a field), and `.card` from `readiness.reasons`.
    ///
    /// Runs against the *masked* body (string/char-literal contents and
    /// comments already blanked by `scan_delimited_block`), so a raw CSS
    /// blob embedded via `style { (PreEscaped("...")) }` never gets read
    /// as if it were maud markup.
    ///
    /// A token immediately followed by `(` is a method call
    /// (`.into_iter()`), not a class. It is skipped *without* backtracking to
    /// a shorter match: the full identifier is consumed once and only then is
    /// the next character checked. An earlier greedy-regex version retried
    /// one character shorter and reported garbage like `.as_st` for
    /// `.as_str()`.
    fn find_shorthand_classes(masked: &[char]) -> Vec<(usize, String)> {
        let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        let boundary = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '{' | '}' | ';');
        let mut out = Vec::new();
        let mut depth = 0usize;
        // A control line: `@if`/`@for`/`@while`/`@match` up to its `{`, or
        // `@let` up to its `;` (its value may hold braces of its own:
        // `@let x = if a { b.c } else { d };`).
        enum Control {
            No,
            Head,
            Let { braces: usize },
        }
        let mut control = Control::No;
        // Where the last class read ended, so a `.` there continues a chain.
        let mut chain_end: Option<usize> = None;
        // The depth a class splice (`div.(x).card`) opened at: the chain
        // carries on after its closing paren.
        let mut class_splice: Option<usize> = None;
        let mut i = 0;
        while i < masked.len() {
            let c = masked[i];
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => {
                    depth = depth.saturating_sub(1);
                    if c == ')' && class_splice == Some(depth) {
                        class_splice = None;
                        chain_end = Some(i + 1);
                    }
                }
                '@' if depth == 0 => {
                    let word: String = masked[i + 1..]
                        .iter()
                        .take_while(|c| c.is_ascii_alphabetic())
                        .collect();
                    control = if word == "let" {
                        Control::Let { braces: 0 }
                    } else {
                        Control::Head
                    };
                }
                '{' if depth == 0 => match &mut control {
                    Control::Let { braces } => *braces += 1,
                    _ => control = Control::No,
                },
                '}' if depth == 0 => {
                    if let Control::Let { braces } = &mut control {
                        *braces = braces.saturating_sub(1);
                    }
                }
                ';' if depth == 0 => match control {
                    Control::Let { braces: 0 } | Control::Head => control = Control::No,
                    _ => {}
                },
                _ => {}
            }
            if c != '.' || depth > 0 || !matches!(control, Control::No) {
                i += 1;
                continue;
            }
            let opens = i == 0 || boundary(masked[i - 1]) || chain_end == Some(i) || {
                // `section.card`, `div#main.card`: a tag (and id) that
                // itself starts at a selector position.
                let mut k = i;
                while k > 0 && (is_name(masked[k - 1]) || masked[k - 1] == '#') {
                    k -= 1;
                }
                k < i
                    && masked[k].is_ascii_lowercase()
                    && (k == 0 || boundary(masked[k - 1]))
                    && masked[k..i]
                        .iter()
                        .all(|ch| !ch.is_ascii_uppercase() && *ch != '_')
            };
            if opens && masked.get(i + 1) == Some(&'(') {
                // A class whose name is a Rust expression (`.(x)`): nothing
                // to read inside it, but a `.` after it continues the chain.
                class_splice = Some(depth);
                i += 1;
                continue;
            }
            if !opens || !masked.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic()) {
                i += 1;
                continue;
            }
            let start = i + 1;
            let mut j = start;
            while j < masked.len() && is_name(masked[j]) {
                j += 1;
            }
            if masked.get(j) == Some(&'(') {
                // A method call, not a class: record nothing, and resume
                // right after the identifier (not a shorter prefix of it).
                chain_end = None;
                i = j;
                continue;
            }
            out.push((start, masked[start..j].iter().collect()));
            chain_end = Some(j);
            i = j;
        }
        out
    }

    /// Maud's static `class="foo bar"` attribute form -- a plain
    /// space-separated literal, never dynamic. No escape handling: every
    /// instance of this attribute in `src/blocks`/`src/ui` (verified by
    /// grep before writing this) is a plain token list with no embedded
    /// quote, so a naive scan-to-next-`"` is exact here, not just a
    /// heuristic approximation.
    fn find_class_attr_literals(body: &[char]) -> Vec<(usize, String)> {
        let needle: Vec<char> = "class=\"".chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i + needle.len() <= body.len() {
            if body[i..i + needle.len()] == needle[..] {
                let val_start = i + needle.len();
                let mut j = val_start;
                while j < body.len() && body[j] != '"' {
                    j += 1;
                }
                out.push((i, body[val_start..j].iter().collect()));
                i = j + 1;
                continue;
            }
            i += 1;
        }
        out
    }

    /// Utility classes handed to a component builder as a string literal --
    /// `Badge::new(..).classes("mr-1 nowrap")`. They land in the rendered
    /// `class` attribute exactly like a maud shorthand does, so this guard has
    /// to see them; without this pass, moving a pill onto `components::Badge`
    /// would quietly drop its utility classes out of the scan.
    ///
    /// Scanned over the whole file rather than inside an `html!` body, because
    /// a component can be built outside one -- `admin::pages::database`'s
    /// `backend_badge` returns a `Badge` with no surrounding `html!` at all.
    /// The caller passes the *comment-masked* source (see
    /// `test_support::mask_rust_comments`), so this call spelled out in running
    /// prose -- as it is three lines above -- is not read as a real class list;
    /// masking string literals as the `html!`-scoped scans do is not an option
    /// here, since the value being read is itself a string literal.
    fn find_component_class_literals(src: &[char]) -> Vec<(usize, String)> {
        let needle: Vec<char> = ".classes(\"".chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i + needle.len() <= src.len() {
            if src[i..i + needle.len()] == needle[..] {
                let val_start = i + needle.len();
                let mut j = val_start;
                while j < src.len() && src[j] != '"' {
                    j += 1;
                }
                out.push((i, src[val_start..j].iter().collect()));
                i = j + 1;
                continue;
            }
            i += 1;
        }
        out
    }

    /// Maud's dynamic `class={ ... }` attribute -- a mix of literal string
    /// fragments and interpolated/conditional pieces, e.g.
    /// `class={ "block-card" @if !is_enabled { " block-card--disabled" } }`.
    /// Only the literal `"..."` fragments are extracted (both come back
    /// here: `"block-card"` and `" block-card--disabled"`); the `@if`
    /// keyword and any `(expr)` splice inside the block are left alone --
    /// per this guard's documented scope, a class name assembled from a
    /// Rust expression rather than written as a literal isn't something a
    /// static scan can verify, so it's silently skipped rather than
    /// guessed at.
    fn find_class_dyn_literals(body: &[char]) -> Vec<(usize, Vec<String>)> {
        let needle: Vec<char> = "class={".chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i + needle.len() <= body.len() {
            if body[i..i + needle.len()] == needle[..] {
                let open = i + needle.len() - 1;
                let (end, _masked_unused) = scan_delimited_block(body, open);
                let mut literals = Vec::new();
                let mut j = open;
                while j < end {
                    if body[j] == '"' {
                        let vs = j + 1;
                        let mut k = vs;
                        while k < end && body[k] != '"' {
                            k += 1;
                        }
                        literals.push(body[vs..k].iter().collect());
                        j = k + 1;
                        continue;
                    }
                    j += 1;
                }
                out.push((i, literals));
                i = end;
                continue;
            }
            i += 1;
        }
        out
    }

    /// Walks one `.rs` file's `html! { ... }` invocations (skipping any
    /// inside a `#[cfg(test)]` module -- see `find_test_mod_spans`) and
    /// records every class the three mechanisms above find, keyed by class
    /// name with the first `(file, line, snippet)` it was seen at.
    fn collect_markup_classes(
        src: &str,
        path: &str,
        used: &mut std::collections::BTreeMap<String, (String, usize, String)>,
    ) {
        let chars: Vec<char> = src.chars().collect();
        let test_spans = find_test_mod_spans(&chars);
        let in_test = |pos: usize| test_spans.iter().any(|&(s, e)| pos >= s && pos < e);

        let comment_masked: Vec<char> = mask_rust_comments(src).chars().collect();
        for (idx, value) in find_component_class_literals(&comment_masked) {
            if in_test(idx) {
                continue;
            }
            let line = 1 + chars[..idx].iter().filter(|&&c| c == '\n').count();
            for tok in value.split_whitespace() {
                if tok.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                    used.entry(tok.to_string()).or_insert_with(|| {
                        (path.to_string(), line, format!(".classes(\"{value}\")"))
                    });
                }
            }
        }

        let needle: Vec<char> = "html!".chars().collect();
        let mut i = 0;
        while i + needle.len() <= chars.len() {
            // Matched in the comment-masked text, so an `html! {` in a doc
            // example is not read as markup.
            if comment_masked[i..i + needle.len()] != needle[..] {
                i += 1;
                continue;
            }
            let mut p = i + needle.len();
            while p < chars.len() && chars[p].is_whitespace() {
                p += 1;
            }
            if chars.get(p) != Some(&'{') || in_test(i) {
                i += 1;
                continue;
            }
            let open = p;
            let (end, masked) = scan_delimited_block(&chars, open);
            let base_line = 1 + chars[..open].iter().filter(|&&c| c == '\n').count();
            let real_body = &chars[open..end];

            for (idx, name) in find_shorthand_classes(&masked) {
                let line = base_line + masked[..idx].iter().filter(|&&c| c == '\n').count();
                let snip_start = idx.saturating_sub(20);
                let snip_end = (idx + 30).min(masked.len());
                let snippet: String = masked[snip_start..snip_end]
                    .iter()
                    .collect::<String>()
                    .replace('\n', " ");
                used.entry(name)
                    .or_insert_with(|| (path.to_string(), line, snippet));
            }

            for (attr_idx, value) in find_class_attr_literals(real_body) {
                let line = base_line + real_body[..attr_idx].iter().filter(|&&c| c == '\n').count();
                for tok in value.split_whitespace() {
                    if tok.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                        used.entry(tok.to_string()).or_insert_with(|| {
                            (path.to_string(), line, format!("class=\"{value}\""))
                        });
                    }
                }
            }

            for (blk_idx, literals) in find_class_dyn_literals(real_body) {
                let line = base_line + real_body[..blk_idx].iter().filter(|&&c| c == '\n').count();
                for value in &literals {
                    for tok in value.split_whitespace() {
                        if tok.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                            used.entry(tok.to_string()).or_insert_with(|| {
                                (path.to_string(), line, format!("class={{\"{value}\"}}"))
                            });
                        }
                    }
                }
            }

            i = end;
        }
    }

    /// Nothing in this codebase checked that a class used in maud markup
    /// actually has a matching rule in `ui/styles/` -- exactly how
    /// `.card-body` (a typo for `.card__body`), `.alert-success`/
    /// `.alert-warning` (stragglers from a superseded single-dash naming
    /// scheme; the BEM family is `.alert--success`/`.alert--warning`),
    /// `.breadcrumbs`/`.breadcrumbs__sep`, and `.row--folder` all shipped
    /// rendering with silent no-op styling (admin-redesign task,
    /// 2026-09-01/02 -- see `.superpowers/sdd/2026-09-01-admin-redesign/
    /// undefined-classes-report.md`). This guard closes that hole: it
    /// extracts every class maud markup in `src/blocks`/`src/ui` actually
    /// renders, extracts every class `ui/styles/**/*.css` actually
    /// defines, and asserts the former is a subset of the latter.
    ///
    /// Three extraction mechanisms, each a real maud class-authoring
    /// syntax used in this codebase (see the three `find_*` helpers above
    /// for how each works):
    ///   1. Shorthand `.foo` tokens -- the overwhelming majority of usage,
    ///      and the syntax all five original bugs used.
    ///   2. A static `class="foo bar"` attribute.
    ///   3. The *literal string* fragments of a dynamic
    ///      `class={ "foo" @if c { " bar" } }` attribute.
    ///
    /// What this deliberately cannot see -- skipped outright, not silently
    /// assumed fine:
    ///   - `class=(expr)` -- a single fully-dynamic Rust expression (e.g.
    ///     `img class=(class) ...` in `templates.rs`). The class name
    ///     isn't a literal anywhere in the markup to check.
    ///   - `.(expr)` -- maud's dynamic-class shorthand. This never even
    ///     reaches the skip logic: `find_shorthand_classes` requires a
    ///     *letter* immediately after the `.`, so `.(` fails on the very
    ///     first character, by construction.
    ///   - Any interpolated `(expr)` piece inside a `class={ ... }` block
    ///     (e.g. `(variant.class())`, `(size_class)`) -- only the literal
    ///     string fragments around it are read.
    ///   - A class name that only ever exists inside a big JS
    ///     template-literal string spliced into a `<script>` (e.g. the
    ///     wizard-row `innerHTML` templates in `blocks/products/pages.rs`,
    ///     which build raw `<div class="...">` HTML as plain text). That
    ///     text lives inside a Rust string constant, not as maud attribute
    ///     syntax, so this guard's html!-scoped extraction never sees it
    ///     even though the string is spliced into an `html! {}` block
    ///     elsewhere in the same file.
    ///   - Test-fixture markup: every `#[cfg(test)] mod ... { ... }`
    ///     module is excluded outright (see `find_test_mod_spans`), not
    ///     just its assertions -- unit tests routinely stand up throwaway
    ///     `html! { span .av {} }`-style placeholders to exercise a
    ///     template function's slot handling, never meaning `.av` as a
    ///     real design-system class.
    ///
    /// Two named exceptions where a real, non-test usage has no
    /// stylesheet rule *by design*:
    ///   - `cf-turnstile` (`blocks/tickets/public.rs`) -- Cloudflare
    ///     Turnstile's own script finds and fills this element by class
    ///     name per Cloudflare's public embed contract; not this
    ///     codebase's CSS to own.
    ///   - `bulk-select` (`blocks/files/pages_user/objects.rs`) -- a pure
    ///     JS selector hook (`files-browser.js`'s
    ///     `document.querySelectorAll('.bulk-select')`, confirmed by
    ///     grep) on a native `<input type="checkbox">`; the browser's
    ///     native checkbox rendering *is* the entire visual treatment,
    ///     deliberately unstyled.
    ///
    /// Everything else this guard finds -- i.e. that this task's five-class
    /// fix didn't touch -- is real, pre-existing drift outside this task's
    /// scope, listed explicitly in `KNOWN_PRE_EXISTING_GAPS` below (each
    /// with a file:line) rather than silently passed, so this guard still
    /// catches every *new* undefined-class regression from here on, and a
    /// fixed entry has to be deleted from the list (the trailing
    /// self-check below fails loudly if a listed name stops being both
    /// used and undefined -- so the list can't silently rot into covering
    /// for a class nobody uses any more, or one that got a real rule
    /// without anyone remembering to shrink this list). Some of these are
    /// styled only in the page's own inline
    /// `style { (PreEscaped("...")) }` block rather than centrally in
    /// `ui/styles/` -- the exact drift `pages_carry_no_page_local_style_drift`
    /// exists to catch, but that guard fingerprints named `_CSS: &str`
    /// consts, not these anonymous blocks, a gap in *that* guard this one
    /// incidentally exposes. The rest have no rule anywhere at all. See
    /// the admin-redesign task report for the full inventory (38 names)
    /// and a recommended follow-up; this task's mandate was five specific
    /// classes, not an unbounded stylesheet audit.
    #[test]
    fn pages_use_only_classes_defined_in_the_stylesheet() {
        // The shared bundle, plus any stylesheet a block owns and serves
        // itself. The invariant is that a class used in markup has a rule in
        // some stylesheet that reaches the page rendering it -- NOT that every
        // class lives in the shared bundle. `blocks::dev` serves its own
        // `dev.css` from `/b/dev/static/`, so its `.dev-*` rules are as real
        // to that page as `ui/styles/` is to an admin page; requiring them in
        // the shared bundle would ship them to builds that do not have the
        // block. Scanning both is what keeps this guard honest without
        // forcing that.
        let blocks_root = concat!(env!("CARGO_MANIFEST_DIR"), "/src/blocks");

        /// The block a path under `src/blocks/` belongs to (`"dev"` for
        /// `src/blocks/dev/assets/dev.css`), or `None` for anything outside.
        fn owning_block(path: &str, blocks_root: &str) -> Option<String> {
            path.strip_prefix(blocks_root)?
                .trim_start_matches(std::path::MAIN_SEPARATOR)
                .split(std::path::MAIN_SEPARATOR)
                .next()
                .filter(|seg| !seg.is_empty() && !seg.ends_with(".rs"))
                .map(str::to_string)
        }

        // The shared bundle, which reaches every page this crate renders.
        let mut defined: std::collections::HashSet<String> = std::collections::HashSet::new();
        for entry in walkdir::WalkDir::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui/styles"))
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x == "css"))
        {
            let src = std::fs::read_to_string(entry.path()).unwrap();
            collect_css_classes(&strip_css_comments(&src), &mut defined);
        }

        // Stylesheets a block owns and serves itself, kept PER BLOCK rather
        // than merged into `defined`.
        //
        // `blocks/dev/assets/dev.css` is served from `/b/dev/static/` and
        // reaches the sandbox page and nothing else, so `.dev-workspace` used from
        // an admin page is still an offender. Merging every block's
        // stylesheet into one vocabulary would hide exactly that mistake,
        // which is the failure this guard exists to catch — a class in markup
        // with no rule on the page that renders it.
        //
        // A block owning a stylesheet is deliberate: folding these into
        // `ui/styles/` would ship sandbox CSS to every deployment, including
        // builds compiled without `block-dev` at all.
        let mut block_local: std::collections::HashMap<String, std::collections::HashSet<String>> =
            Default::default();
        for entry in walkdir::WalkDir::new(blocks_root)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x == "css"))
        {
            let path = entry.path().display().to_string();
            let Some(owner) = owning_block(&path, blocks_root) else {
                continue;
            };
            let src = std::fs::read_to_string(entry.path()).unwrap();
            collect_css_classes(
                &strip_css_comments(&src),
                block_local.entry(owner).or_default(),
            );
        }

        let roots = [
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/blocks"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui"),
        ];
        let mut used: std::collections::BTreeMap<String, (String, usize, String)> =
            Default::default();
        for root in roots {
            for entry in walkdir::WalkDir::new(root)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
            {
                let src = std::fs::read_to_string(entry.path()).unwrap();
                collect_markup_classes(&src, &entry.path().display().to_string(), &mut used);
            }
        }

        const NO_STYLESHEET_RULE_NEEDED: &[&str] = &["cf-turnstile", "bulk-select"];

        const KNOWN_PRE_EXISTING_GAPS: &[&str] = &[
            // No rule anywhere.
            "auth-form",
            "chat-form",
            "checkbox-inline",
            "detail-body__main",
            "page--detail",
            "page--list",
            "sidebar__brand--text",
        ];

        let exempt: std::collections::HashSet<&str> = NO_STYLESHEET_RULE_NEEDED
            .iter()
            .chain(KNOWN_PRE_EXISTING_GAPS.iter())
            .copied()
            .collect();

        let mut offenders = Vec::new();
        for (class, (file, line, snippet)) in &used {
            // A rule in the owning block's own stylesheet counts, because that
            // sheet is served with that block's pages. A rule in some OTHER
            // block's stylesheet does not.
            let served_locally = owning_block(file, blocks_root)
                .and_then(|owner| block_local.get(&owner))
                .is_some_and(|classes| classes.contains(class));
            if defined.contains(class) || served_locally || exempt.contains(class.as_str()) {
                continue;
            }
            offenders.push(format!("{file}:{line}: .{class}  ({snippet})"));
        }
        assert!(
            offenders.is_empty(),
            "classes used in markup with no matching rule in ui/styles/**/*.css:\n{}",
            offenders.join("\n")
        );

        // Anti-rot: every named exception must still be both actually used
        // and actually undefined, or it's either dead weight (nothing uses
        // that name any more -- delete it) or stale (something now defines
        // it -- delete it and let the main assertion above re-verify the
        // usage for real).
        let mut stale = Vec::new();
        for name in NO_STYLESHEET_RULE_NEEDED
            .iter()
            .chain(KNOWN_PRE_EXISTING_GAPS.iter())
        {
            let still_used = used.contains_key(*name);
            let still_undefined = !defined.contains(*name);
            if !(still_used && still_undefined) {
                stale.push(*name);
            }
        }
        assert!(
            stale.is_empty(),
            "exception list entries no longer both used and undefined -- remove them: {stale:?}"
        );
    }

    /// The per-button phone-width class is gone, and stays gone. A row whose
    /// buttons span a phone says so on the row (`.modal__footer`,
    /// `.form-actions`, `.account-form__actions`,
    /// `.admin-buttons-form-grid__submit`, `.change-password-done`), so a
    /// button an `Action` renders, which has no width of its own, takes the
    /// row's layout like a hand-written one. A class on the button would let
    /// the two drift apart within one footer.
    #[test]
    fn no_button_carries_its_own_phone_width_class() {
        // Spelled in two halves so this test is not its own hit.
        let class = concat!("btn--", "block");
        let mut hits = Vec::new();
        for entry in walkdir::WalkDir::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| {
                e.path()
                    .extension()
                    .is_some_and(|x| x == "rs" || x == "css" || x == "js")
            })
        {
            let src = std::fs::read_to_string(entry.path()).unwrap();
            for (n, line) in src.lines().enumerate() {
                if line.contains(class) {
                    hits.push(format!(
                        "{}:{}: {}",
                        entry.path().display(),
                        n + 1,
                        line.trim()
                    ));
                }
            }
        }
        assert!(
            hits.is_empty(),
            "`.{class}` is back; put the phone layout on the button row instead:\n{}",
            hits.join("\n")
        );
    }

    /// The classes one builder alone writes (PLAN §2, "One writer per
    /// class"), as (the builder's file, whether a class is one of its own).
    /// Every other production source, Rust or script, writes none of them:
    /// a hand-written `.card` is a card the one-level rule cannot see the
    /// shape of, a hand-written `.btn--primary` is a primary the header slot
    /// and `Action` did not place.
    type OwnsClass = fn(&str) -> bool;
    const ONE_WRITER: &[(&str, OwnsClass)] = &[
        ("ui/components/card.rs", |class| {
            class == "card" || class.starts_with("card__") || class.starts_with("card--")
        }),
        ("ui/components/empty.rs", |class| {
            class == "empty" || class.starts_with("empty__") || class == "empty-note"
        }),
        ("ui/components/action.rs", |class| class == "btn--primary"),
    ];

    /// Writes of a builder's class that are not a second writer, each with
    /// its exact count and why. The count is exact, so a new write beside a
    /// listed one fails, and an entry no source needs any more fails too.
    /// Files are named as [`core_rel`] names them.
    const NOT_A_SECOND_WRITER: &[(&str, &str, usize, &str)] = &[
        (
            "blocks/products/stripe.rs",
            "card",
            1,
            "Stripe's `payment_method_types[]` value, sent to Stripe, not a class",
        ),
        (
            "blocks/products/assets/storefront.js",
            "card",
            1,
            "the storefront's own card, inside its shadow root and styled by its own \
             stylesheet; the admin `.card` rule never reaches it",
        ),
    ];

    /// Every string literal in `src`, in order, with the line it starts on:
    /// Rust's `"…"`, `r#"…"#` and `b"…"` when `rust`, else a script's
    /// `'…'`, `"…"` and `` `…` ``. Comments are skipped, so prose is never
    /// read as a literal. Contents are raw: escapes are left as written.
    fn string_literals(src: &str, rust: bool) -> Vec<(usize, String)> {
        let chars: Vec<char> = src.chars().collect();
        let n = chars.len();
        let mut out = Vec::new();
        let mut line = 1;
        let mut i = 0;
        while i < n {
            let c = chars[i];
            if c == '\n' {
                line += 1;
                i += 1;
                continue;
            }
            // Comments: `//` to end of line, `/* .. */` (nested in Rust).
            if c == '/' && chars.get(i + 1) == Some(&'/') {
                while i < n && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if c == '/' && chars.get(i + 1) == Some(&'*') {
                let mut depth = 0;
                while i < n {
                    if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                        depth += 1;
                        i += 2;
                        continue;
                    }
                    if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                        i += 2;
                        depth -= 1;
                        if depth == 0 || !rust {
                            break;
                        }
                        continue;
                    }
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
                continue;
            }
            if rust {
                // A raw string: r"…", r#"…"#, br"…".
                let raw_at = if c == 'r'
                    && !chars[..i]
                        .last()
                        .is_some_and(|p| p.is_alphanumeric() || *p == '_')
                {
                    Some(i + 1)
                } else if c == 'b'
                    && chars.get(i + 1) == Some(&'r')
                    && !chars[..i]
                        .last()
                        .is_some_and(|p| p.is_alphanumeric() || *p == '_')
                {
                    Some(i + 2)
                } else {
                    None
                };
                if let Some(mut k) = raw_at {
                    let mut hashes = 0;
                    while chars.get(k) == Some(&'#') {
                        hashes += 1;
                        k += 1;
                    }
                    if chars.get(k) == Some(&'"') {
                        let start_line = line;
                        let body_start = k + 1;
                        let mut j = body_start;
                        loop {
                            if j >= n {
                                break;
                            }
                            if chars[j] == '"'
                                && (0..hashes).all(|h| chars.get(j + 1 + h) == Some(&'#'))
                            {
                                break;
                            }
                            if chars[j] == '\n' {
                                line += 1;
                            }
                            j += 1;
                        }
                        out.push((start_line, chars[body_start..j.min(n)].iter().collect()));
                        i = j + 1 + hashes;
                        continue;
                    }
                }
                // A char literal or a lifetime: only `'x'` / `'\…'` is a literal.
                if c == '\'' {
                    if chars.get(i + 1) == Some(&'\\') {
                        let mut j = i + 2;
                        while j < n && chars[j] != '\'' {
                            j += 1;
                        }
                        i = j + 1;
                        continue;
                    }
                    if chars.get(i + 2) == Some(&'\'') {
                        i += 3;
                        continue;
                    }
                    i += 1;
                    continue;
                }
            }
            // A script's regex literal (`/"/g`): a `/` where an expression
            // starts. Its quotes are not string delimiters.
            if !rust && c == '/' {
                let before: String = chars[..i].iter().collect();
                let before = before.trim_end();
                let starts_expression = before
                    .chars()
                    .last()
                    .is_none_or(|p| "(,=:[!&|?{};+-*%<>~^".contains(p))
                    || ["return", "typeof", "case"].iter().any(|k| {
                        before.ends_with(k)
                            && !before[..before.len() - k.len()]
                                .ends_with(|p: char| p.is_alphanumeric() || p == '_')
                    });
                if starts_expression {
                    let mut j = i + 1;
                    let mut class = false;
                    while j < n && chars[j] != '\n' {
                        match chars[j] {
                            '\\' => j += 1,
                            '[' => class = true,
                            ']' => class = false,
                            '/' if !class => break,
                            _ => {}
                        }
                        j += 1;
                    }
                    i = j + 1;
                    continue;
                }
            }
            let quote = if rust {
                (c == '"').then_some('"')
            } else {
                matches!(c, '"' | '\'' | '`').then_some(c)
            };
            if let Some(q) = quote {
                let start_line = line;
                let mut j = i + 1;
                while j < n && chars[j] != q {
                    if chars[j] == '\\' {
                        j += 1;
                    }
                    if j < n && chars[j] == '\n' {
                        line += 1;
                    }
                    j += 1;
                }
                out.push((start_line, chars[i + 1..j.min(n)].iter().collect()));
                i = j + 1;
                continue;
            }
            i += 1;
        }
        out
    }

    /// The class names a string literal writes, in each spelling a class
    /// reaches the page by:
    /// - every token of a `class` attribute it holds (`class="card"`,
    ///   `class=\"card {x}\"`, `class='card'`, and HTML's unquoted
    ///   `class=card`);
    /// - every token of a literal that is itself a class list
    ///   (`"card card--flush"`, `" empty-note"`). That is what a maud
    ///   `class="…"`, a `class={ "…" }` fragment, `.classes("…")`, a `const`
    ///   handed to `class=(…)`, and a script's `className = '…'`,
    ///   `classList.add('…')` or `setAttribute('class', '…')` all are.
    ///
    /// A placeholder is read as the unknown part of a class:
    /// - a Rust `{…}` (`format!("card {}", x)`, `format!("btn--{kind}")`);
    /// - a template literal's `${…}` (`` `card ${variant}` ``);
    /// - the end of a literal that a `+` carries on (`'btn btn--' + kind`).
    ///
    /// A token cut by one is reported as its known start plus `…`
    /// (`btn--…`), which [`could_write`] holds to the owned classes.
    ///
    /// A literal is a class list when it is made of class-shaped words and
    /// either one of them is a BEM name (`x--y`, `x__y`), which prose never
    /// holds, or every word is a class some stylesheet defines (`defined`),
    /// a placeholder or a class the guard owns. So prose ("must not be
    /// empty") is not a class list, and `"btn btn--primary is-busy"` (with a
    /// hook class no stylesheet defines) still is.
    ///
    /// Out of reach, and pinned by `the_writer_scan_reads_every_way_a_class_is_written`:
    /// - a bare `card`/`empty` beside a word that is neither a defined class
    ///   nor a BEM name (`"card is-busy"`). It reads as prose, and treating
    ///   it as a class list would flag every sentence with the word "card"
    ///   in it.
    /// - a class name built from pieces that are not themselves class-like
    ///   (`"ca" + "rd"`).
    fn literal_classes(content: &str, defined: &std::collections::HashSet<String>) -> Vec<String> {
        static ATTR: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        static PLACEHOLDER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        static WORD: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        // A placeholder becomes `\u{1}`: `${…}`, or a Rust `{…}` that is not
        // an escaped `{{`.
        let placeholder = PLACEHOLDER
            .get_or_init(|| regex::Regex::new(r"\$\{[^}]*\}|\{[A-Za-z0-9_:?.#<>]*\}").unwrap());
        let content = placeholder.replace_all(content, "\u{1}").into_owned();
        // A literal whose last token is cut off by its end (`'btn btn--'`):
        // the next part is carried by a `+`.
        let ends_open = content.ends_with("--") || content.ends_with("__");
        // Quoted (`class="card"`, `class=\"card\"`, `class='card'`) or, as
        // HTML allows, unquoted (`<div class=card>`): one token, up to a
        // space, `>` or the end.
        let attr = ATTR.get_or_init(|| {
            regex::Regex::new(
                r#"class\s*=\s*(?:\\?["']([^"'\\]*)|([a-z][a-z0-9_-]*\x01?[a-z0-9_-]*))"#,
            )
            .unwrap()
        });
        let word =
            WORD.get_or_init(|| regex::Regex::new(r"^[a-z][a-z0-9_-]*\x01?[a-z0-9_-]*$").unwrap());
        let class_name = |token: &str| -> String {
            match token.split_once('\u{1}') {
                Some((known, _)) => format!("{known}…"),
                None => token.to_string(),
            }
        };
        let mut out: Vec<String> = attr
            .captures_iter(&content)
            .flat_map(|caps| {
                caps.get(1)
                    .or_else(|| caps.get(2))
                    .map_or("", |m| m.as_str())
                    .split_whitespace()
                    .filter(|t| !t.is_empty() && *t != "\u{1}")
                    .map(&class_name)
                    .collect::<Vec<_>>()
            })
            .collect();
        let tokens: Vec<&str> = content.split_whitespace().collect();
        let listy = !tokens.is_empty() && tokens.iter().all(|t| *t == "\u{1}" || word.is_match(t));
        let class_like = |t: &str| {
            t == "\u{1}"
                || t.contains('\u{1}')
                || defined.contains(t)
                || t.contains("--")
                || t.contains("__")
                || could_write(t)
        };
        // A BEM name (`x--y`, `x__y`, or one cut at its modifier) never
        // occurs in prose, so it marks the literal as a class list whatever
        // the words beside it are.
        let bem = tokens.iter().any(|t| t.contains("--") || t.contains("__"));
        if listy && (bem || tokens.iter().all(|t| class_like(t))) {
            out.extend(
                tokens
                    .iter()
                    .filter(|t| **t != "\u{1}")
                    .map(|t| class_name(t)),
            );
            if ends_open {
                if let Some(last) = out.last_mut() {
                    last.push('…');
                }
            }
        }
        out
    }

    /// Whether a class token (`card`, or a cut one: `btn--…`) is, or could be,
    /// a class one builder alone writes ([`ONE_WRITER`]).
    fn could_write(class: &str) -> bool {
        owner_of(class).is_some()
    }

    /// The builder that alone writes `class`, if any. A cut token (`btn--…`)
    /// belongs to the builder whose class it could become.
    fn owner_of(class: &str) -> Option<&'static str> {
        match class.strip_suffix('…') {
            None => ONE_WRITER
                .iter()
                .find(|(_, owns)| owns(class))
                .map(|(owner, _)| *owner),
            Some(known) => {
                const SAMPLES: [&str; 7] = [
                    "card",
                    "card__x",
                    "card--x",
                    "empty",
                    "empty__x",
                    "empty-note",
                    "btn--primary",
                ];
                SAMPLES
                    .iter()
                    .find(|sample| !known.is_empty() && sample.starts_with(known))
                    .and_then(|sample| owner_of(sample))
            }
        }
    }

    /// Every class the shared bundle and the block stylesheets define.
    fn defined_classes() -> std::collections::HashSet<String> {
        let mut defined = std::collections::HashSet::new();
        for sheet in crate::test_support::source_scan::stylesheets() {
            collect_css_classes(&strip_css_comments(&sheet.text), &mut defined);
        }
        assert!(defined.contains("card") && defined.contains("btn--primary"));
        defined
    }

    /// The classes a production Rust source writes, with their lines: every
    /// string literal's ([`literal_classes`]) and every maud `.class`
    /// shorthand inside an `html!` body.
    fn rust_class_writes(
        src: &str,
        defined: &std::collections::HashSet<String>,
    ) -> Vec<(usize, String)> {
        // A literal is read as written, and as the script it may hold
        // (`const JS: &str = "el.className = 'card';"`).
        let mut out: Vec<(usize, String)> = string_literals(src, true)
            .into_iter()
            .flat_map(|(line, content)| {
                let embedded = string_literals(&content, false)
                    .into_iter()
                    .flat_map(|(_, inner)| literal_classes(&inner, defined));
                literal_classes(&content, defined)
                    .into_iter()
                    .chain(embedded)
                    .map(move |class| (line, class))
                    .collect::<Vec<_>>()
            })
            .collect();
        // Comments blanked first, so an `html!` named in prose is not read.
        let chars: Vec<char> = mask_rust_comments(src).chars().collect();
        let needle: Vec<char> = "html!".chars().collect();
        let mut i = 0;
        while i + needle.len() <= chars.len() {
            if chars[i..i + needle.len()] != needle[..] {
                i += 1;
                continue;
            }
            let mut p = i + needle.len();
            while p < chars.len() && chars[p].is_whitespace() {
                p += 1;
            }
            if chars.get(p) != Some(&'{') {
                i += 1;
                continue;
            }
            let (end, masked) = scan_delimited_block(&chars, p);
            let base_line = 1 + chars[..p].iter().filter(|&&c| c == '\n').count();
            let line_at =
                |idx: usize| base_line + chars[p..p + idx].iter().filter(|&&c| c == '\n').count();
            for (idx, class) in find_shorthand_classes(&masked) {
                out.push((line_at(idx), class));
            }
            // A maud `class="…"` or `class={ "…" }` literal is a class list
            // whatever its words are.
            let body = &chars[p..end];
            for (idx, value) in find_class_attr_literals(body) {
                out.extend(
                    value
                        .split_whitespace()
                        .map(|c| (line_at(idx), c.to_string())),
                );
            }
            for (idx, values) in find_class_dyn_literals(body) {
                for value in values {
                    out.extend(
                        value
                            .split_whitespace()
                            .map(|c| (line_at(idx), c.to_string())),
                    );
                }
            }
            i = end;
        }
        // So is a component's `.classes("…")`.
        for (idx, value) in find_component_class_literals(&chars) {
            let line = 1 + chars[..idx].iter().filter(|&&c| c == '\n').count();
            out.extend(value.split_whitespace().map(|c| (line, c.to_string())));
        }
        out
    }

    /// The classes a script writes, with their lines ([`literal_classes`]
    /// over every string and template literal).
    fn script_class_writes(
        src: &str,
        defined: &std::collections::HashSet<String>,
    ) -> Vec<(usize, String)> {
        string_literals(src, false)
            .into_iter()
            .flat_map(|(line, content)| {
                literal_classes(&content, defined)
                    .into_iter()
                    .map(move |class| (line, class))
            })
            .collect()
    }

    #[test]
    fn the_writer_scan_reads_every_way_a_class_is_written() {
        let defined = defined_classes();
        let rust = |src: &str| -> Vec<String> {
            rust_class_writes(src, &defined)
                .into_iter()
                .map(|(_, c)| c)
                .collect()
        };
        for (src, class) in [
            (r#"html! { section .card { } }"#, "card"),
            (
                r#"html! { div class="card card--flush" {} }"#,
                "card--flush",
            ),
            (
                r#"html! { div class={ "x" @if a { " card__body" } } {} }"#,
                "card__body",
            ),
            (r#"Badge::new(v).classes("empty-note")"#, "empty-note"),
            (
                r#"const C: &str = "btn btn--primary"; html! { a class=(C) {} }"#,
                "btn--primary",
            ),
            (r#"format!("<p class=\"empty {x}\">")"#, "empty"),
            (r##"PreEscaped(r#"<div class="card">"#)"##, "card"),
            (
                r#"const JS: &str = "el.className = 'card__head';";"#,
                "card__head",
            ),
            (r#"const JS: &str = "el.classList.add('card');";"#, "card"),
            // Chained shorthand, and a class straight after its tag or id.
            (
                r#"html! { button .btn.btn--primary { "Go" } }"#,
                "btn--primary",
            ),
            (r#"html! { section.card { } }"#, "card"),
            (r#"html! { div#main.card__body { } }"#, "card__body"),
            (r#"html! { span.badge.empty-note { } }"#, "empty-note"),
            // A class after a class splice.
            (r#"html! { div.(variant).card { } }"#, "card"),
            (r#"html! { div .x.(variant).card__body { } }"#, "card__body"),
            // An unquoted attribute value in markup a string holds.
            (r#"PreEscaped("<div class=card>")"#, "card"),
            // A Rust `format!` class string.
            (
                r#"html! { div class=(format!("card {}", extra)) {} }"#,
                "card",
            ),
            (
                r#"Badge::new(v).classes(&format!("btn--{kind}"))"#,
                "btn--…",
            ),
            (r#"format!("<a class=\"btn btn--{}\">", kind)"#, "btn--…"),
            // A hook class no stylesheet defines does not hide the list.
            (
                r#"html! { a class="btn btn--primary is-busy" {} }"#,
                "btn--primary",
            ),
            (
                r#"const C: &str = "btn btn--primary is-busy";"#,
                "btn--primary",
            ),
        ] {
            assert!(
                rust(src).iter().any(|c| c == class),
                "{src}: {:?}",
                rust(src)
            );
        }
        for src in [
            r#"// html! { section .card {} }"#,
            r#"/// a `.card` in prose"#,
            r#"let msg = "the card is empty";"#,
            r#"Err("must not be empty")"#,
            r#"html! { p { "No cards" } }"#,
            r#"html! { div #empty-card .offer-card {} }"#,
            r#"x.card.render()"#,
            // Rust inside markup is not markup: a splice, a control line, a
            // `@let` whose value has braces of its own.
            r#"html! { p { (offer.card) } }"#,
            r#"html! { @if offer.card { p {} } }"#,
            r#"html! { @let c = if a { x.card } else { y.empty }; p { (c) } }"#,
            r#"html! { @for card in cards.iter() { p { (card.title) } } }"#,
            // An `html!` in a doc example.
            "/// html! {\n/// section.card {}\n/// }",
        ] {
            let found = rust(src);
            assert!(
                !found.iter().any(|c| c == "card" || c == "empty"),
                "{src}: {found:?}"
            );
        }
        let js = |src: &str| -> Vec<String> {
            script_class_writes(src, &defined)
                .into_iter()
                .map(|(_, c)| c)
                .collect()
        };
        for (src, class) in [
            ("el.className = 'card';", "card"),
            ("el.classList.add(\"empty-note\");", "empty-note"),
            (
                "el.setAttribute('class', 'card card--flush');",
                "card--flush",
            ),
            (
                "host.innerHTML = `<section class=\"card\">${x}</section>`;",
                "card",
            ),
            ("b.className = 'btn btn--primary';", "btn--primary"),
            ("s.replace(/\"/g, '&quot;'); el.className = 'card';", "card"),
            ("var r = x / 2; el.className = 'card';", "card"),
            // Template literals and concatenation.
            ("el.className = `card ${variant}`;", "card"),
            (
                "el.setAttribute('class', `card card--flush ${x}`);",
                "card--flush",
            ),
            ("b.className = 'btn btn--' + kind;", "btn--…"),
            ("b.className = `btn btn--${kind}`;", "btn--…"),
            ("el.className = ['card', x].join(' ');", "card"),
            ("b.className = 'btn btn--primary is-busy';", "btn--primary"),
            // HTML's unquoted attribute value, in markup a script builds.
            ("host.innerHTML = '<section class=card>' + body;", "card"),
            (
                "host.innerHTML = `<p class=empty-note>${t}</p>`;",
                "empty-note",
            ),
        ] {
            assert!(js(src).iter().any(|c| c == class), "{src}: {:?}", js(src));
        }
        for src in [
            "// el.className = 'card';",
            "/* class=\"card\" */",
            "el.querySelector('.card');",
            "throw new Error('the card is empty');",
            "el.textContent = `No ${noun} yet.`;",
            "msg = 'Delete ' + name + '?';",
        ] {
            assert!(js(src).is_empty(), "{src}: {:?}", js(src));
        }
        // Out of reach, as `literal_classes` says: a bare `card` beside a word
        // that is neither a defined class nor a BEM name reads as prose, and a
        // name split into non-class pieces is not seen. Pinned, so a change
        // that reaches them updates the doc too.
        assert!(js("el.className = 'card is-busy';").is_empty());
        assert!(js("el.className = 'ca' + 'rd';").is_empty());
    }

    /// Design rules 2, 6 and 9 rest on one writer per class (PLAN §2): the
    /// builder in [`ONE_WRITER`] is the only production source, Rust or
    /// script, that writes `.card`/`.card__*`/`.card--*` (`components::Card`),
    /// `.empty`/`.empty__*`/`.empty-note` (`components::{empty_state,
    /// empty_note}`) or `.btn--primary` (`components::Action`).
    ///
    /// It reads:
    /// - maud shorthand, chained or after a tag (`find_shorthand_classes`);
    /// - maud `class="…"`, `class={ "…" }` and `.classes("…")`;
    /// - a class attribute in any string;
    /// - a class-list literal however it reaches the page, with a `format!`
    ///   or `${…}` placeholder, or a `+` after it, read as the unknown part
    ///   of a class (`btn--…` could be `btn--primary`);
    /// - a script's `className`, `classList` or markup string.
    ///
    /// [`literal_classes`] names the two spellings that stay out of reach.
    /// Tests and test-only modules are not production and are not read;
    /// [`NOT_A_SECOND_WRITER`] names, with exact counts, the two literals
    /// that spell a class name without writing that class.
    /// A script's path as the tables beside these guards name every file:
    /// from `crates/impresspress-core/src/` when it is in this crate (as the
    /// Rust and CSS walkers name theirs), else from the repository root.
    fn core_rel(rel: String) -> String {
        match rel.strip_prefix("crates/impresspress-core/src/") {
            Some(inside) => inside.to_string(),
            None => rel,
        }
    }

    #[test]
    fn only_the_builder_writes_its_classes() {
        let mut found: std::collections::BTreeMap<(String, String), Vec<usize>> =
            Default::default();
        let mut owner_writes = 0;
        let defined = defined_classes();
        let sources = crate::test_support::source_scan::production_rust_sources()
            .into_iter()
            .map(|file| (file.rel, rust_class_writes(&file.text, &defined)))
            .chain(
                crate::test_support::source_scan::shipped_scripts()
                    .into_iter()
                    .filter(|file| !crate::test_support::source_scan::is_vendored_bundle(file))
                    .map(|file| {
                        (
                            core_rel(file.rel),
                            script_class_writes(&file.text, &defined),
                        )
                    }),
            );
        for (rel, writes) in sources {
            for (line, class) in writes {
                let Some(owner) = owner_of(&class) else {
                    continue;
                };
                if rel == owner {
                    owner_writes += 1;
                    continue;
                }
                found.entry((rel.clone(), class)).or_default().push(line);
            }
        }
        let mut wrong = Vec::new();
        for ((rel, class), lines) in &found {
            let excused = NOT_A_SECOND_WRITER
                .iter()
                .find(|(file, c, _, _)| file == rel && c == class);
            match excused {
                Some((_, _, count, _)) if *count == lines.len() => {}
                _ => wrong.push(format!("{rel}:{lines:?}: .{class}")),
            }
        }
        for (file, class, _, _) in NOT_A_SECOND_WRITER {
            if !found.contains_key(&(file.to_string(), class.to_string())) {
                wrong.push(format!("NOT_A_SECOND_WRITER ({file}, {class}) is stale"));
            }
        }
        assert!(
            wrong.is_empty(),
            "a class with one writer is written somewhere else; build it with \
             components::Card, empty_state/empty_note or Action instead:\n{}",
            wrong.join("\n")
        );
        assert!(
            owner_writes >= 10,
            "the builders' own writes were not found: {owner_writes}"
        );
    }

    /// Classes a stylesheet draws as a framed surface that are not a
    /// card-level surface, each with why: a control, a popover that floats
    /// above the page rather than sitting on it, or a code sample.
    const NOT_CARD_LEVEL: &[(&str, &str)] = &[
        ("btn-oauth", "a sign-in button"),
        (
            "db-sql__input",
            "the SQL explorer's code textarea, a form control",
        ),
        ("form-input", "a form control"),
        ("form-select", "a form control"),
        ("form-textarea", "a form control"),
        (
            "products-choice",
            "a checkbox tile, a control inside the wizard's step card",
        ),
        ("topbar__palette", "the header's search button"),
        ("palette__panel", "the command palette, a popover"),
        ("profile-menu", "the sidebar's profile menu, a popover"),
        ("row-menu", "a row's action menu, a popover"),
        (
            "products-code-block",
            "a value to copy (a webhook URL), set as code the way a `code` chip is",
        ),
    ];

    /// `test_support::dom::CARD_LEVEL` is complete: every class a
    /// stylesheet draws as a framed surface is card-level, so
    /// `no_card_level_surface_inside_a_card` sees it, or is named in
    /// [`NOT_CARD_LEVEL`]. A new surface class has to be put in one of the
    /// two, and an entry in either that no stylesheet frames any more is
    /// stale.
    ///
    /// A class draws a framed surface when the rules that name it alone
    /// (`.x`, `tag.x`), taken together, give it all three of: a background
    /// of any colour (white, a grey, a tint, a `color-mix`), a solid border
    /// (the `border` shorthand, or `border-style`), and a radius. Each may
    /// come from a different rule, in any sheet or at-rule.
    #[test]
    fn card_level_covers_every_framed_surface() {
        #[derive(Default)]
        struct Frame {
            surface: bool,
            bordered: bool,
            rounded: bool,
        }
        let mut seen: std::collections::BTreeMap<String, Frame> = Default::default();
        for sheet in crate::test_support::source_scan::stylesheets() {
            for (selector, body) in super::test_support::css_rules(&strip_css_comments(&sheet.text))
            {
                let decls: Vec<(String, String)> = body
                    .split(';')
                    .filter_map(|d| d.split_once(':'))
                    .map(|(p, v)| (p.trim().to_string(), v.trim().to_ascii_lowercase()))
                    .collect();
                let decl = |prop: &str| decls.iter().rev().find(|(p, _)| p == prop).map(|(_, v)| v);
                let surface = ["background", "background-color"].iter().any(|p| {
                    decl(p).is_some_and(|v| {
                        !matches!(
                            v.as_str(),
                            "none" | "transparent" | "inherit" | "initial" | "unset"
                        )
                    })
                });
                let bordered = decl("border").is_some_and(|v| v.contains("solid"))
                    || decl("border-style").is_some_and(|v| v.contains("solid"));
                let rounded = decl("border-radius").is_some_and(|v| v != "0" && v != "0px");
                if !(surface || bordered || rounded) {
                    continue;
                }
                for part in selector.split(',').map(str::trim) {
                    // `.x` or `tag.x`: the class alone draws it.
                    let Some((tag, class)) = part.split_once('.') else {
                        continue;
                    };
                    if tag.chars().all(|c| c.is_ascii_lowercase())
                        && class
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                    {
                        let frame = seen.entry(class.to_string()).or_default();
                        frame.surface |= surface;
                        frame.bordered |= bordered;
                        frame.rounded |= rounded;
                    }
                }
            }
        }
        let framed: std::collections::BTreeSet<String> = seen
            .into_iter()
            .filter(|(_, f)| f.surface && f.bordered && f.rounded)
            .map(|(class, _)| class)
            .collect();
        assert!(
            framed.contains("card") && framed.contains("stat"),
            "{framed:?}"
        );
        let card_level = crate::test_support::dom::CARD_LEVEL;
        let mut wrong = Vec::new();
        for class in &framed {
            let named = card_level.contains(&class.as_str())
                || NOT_CARD_LEVEL.iter().any(|(c, _)| c == class);
            if !named {
                wrong.push(format!(
                    ".{class} draws a framed surface: add it to CARD_LEVEL or NOT_CARD_LEVEL"
                ));
            }
        }
        for (class, _) in NOT_CARD_LEVEL {
            if !framed.contains(*class) {
                wrong.push(format!("NOT_CARD_LEVEL .{class} is stale"));
            }
        }
        for class in card_level {
            if !framed.contains(class) {
                wrong.push(format!(
                    "CARD_LEVEL .{class} is stale: no stylesheet frames it"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// The labels a stylesheet selects table cells and headers by
    /// (`[data-label="…"]`), and the selectors that pick a header or a cell
    /// by its place (`th:nth-child(2)`), over `css`.
    fn table_selectors(css: &str) -> (Vec<String>, Vec<String>) {
        static LABEL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        static PLACE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let label = LABEL.get_or_init(|| regex::Regex::new(r#"\[data-label="([^"]*)"\]"#).unwrap());
        // A `th`/`td` compound with a `:nth-*` pseudo-class anywhere in it,
        // `:is(…)` included.
        let place = PLACE.get_or_init(|| {
            regex::Regex::new(r"(?:^|[\s>+~(,])t[hd](?:[.:\[][^\s>+~,]*)?:(?:is\([^)]*)?nth-")
                .unwrap()
        });
        let mut labels = Vec::new();
        let mut placed = Vec::new();
        for (selector, _) in super::test_support::css_rules(&strip_css_comments(css)) {
            labels.extend(label.captures_iter(&selector).map(|c| c[1].to_string()));
            for part in selector.split(',') {
                if place.is_match(part.trim()) {
                    placed.push(part.trim().to_string());
                }
            }
        }
        (labels, placed)
    }

    #[test]
    fn the_table_selector_scan_finds_labels_and_places() {
        let (labels, placed) = table_selectors(concat!(
            r#".a :is(th, td):is([data-label="Type"], [data-label="Created"]) { display: none; }"#,
            "\n.b > table > thead > tr > th:nth-child(2), .c td:nth-child(n+3) { display: none; }",
            "\n.d th:is(:nth-child(1), :nth-child(3)) { x: y; }",
            "\n.e > .stat:nth-child(3) { x: y; } .f th { x: y; }",
        ));
        assert_eq!(labels, ["Type", "Created"]);
        assert_eq!(placed.len(), 3, "{placed:?}");
    }

    /// The narrowing tables hide a column's header and its cells by the
    /// column's label (`DataTable` writes `data-label` on each `th` and
    /// `td`), never by place: a header picked by `th:nth-child(n)` hides the
    /// wrong one the day its `*_COLUMNS` list is reordered, while the cells,
    /// picked by label, follow. And every label a stylesheet selects is a
    /// column some production table declares (`TableCol::new("…")`), so a
    /// renamed column cannot leave a rule selecting nothing.
    #[test]
    fn tables_hide_columns_by_label_not_by_place() {
        let declared: std::collections::HashSet<String> =
            crate::test_support::source_scan::production_rust_sources()
                .iter()
                .map(|file| &file.text)
                .flat_map(|src| {
                    src.match_indices("TableCol::new(\"")
                        .map(|(i, _)| i)
                        .filter_map(|i| {
                            let rest = &src[i + "TableCol::new(\"".len()..];
                            rest.find('"').map(|end| rest[..end].to_string())
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
        assert!(
            declared.len() > 50,
            "only {} column labels found",
            declared.len()
        );
        let mut wrong = Vec::new();
        let mut selected = 0;
        for sheet in crate::test_support::source_scan::stylesheets() {
            let (labels, placed) = table_selectors(&sheet.text);
            let file = &sheet.rel;
            for label in labels {
                selected += 1;
                if !declared.contains(&label) {
                    wrong.push(format!(
                        "{file}: [data-label={label:?}] names no declared column"
                    ));
                }
            }
            for part in placed {
                wrong.push(format!(
                    "{file}: `{part}` picks a header or cell by its place"
                ));
            }
        }
        assert!(selected > 50, "only {selected} label selectors found");
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// The colour literals outside `ui/styles/tokens.css`, by file, with
    /// their exact count and why they are there. A ratchet (PLAN §5.3, N10):
    /// every colour is meant to come from a token, so a dark theme is a
    /// second set of token values and nothing else; the files below still
    /// spell some colours out ([`colour_literals`] says what counts). A
    /// count may only go down (lower it, or delete the entry at zero), and a
    /// file not listed may spell none. Files are named as [`core_rel`] names
    /// them.
    const COLOUR_LITERALS: &[(&str, usize, &str)] = &[
        (
            "blocks/contact/assets/form.js",
            3,
            "the contact form's focus ring, white and black so that one shows on any site's page, where no token exists",
        ),
        (
            "blocks/dev/assets/bar.js",
            4,
            "the draft bar's own look, inside its shadow root on a site's pages",
        ),
        (
            "blocks/email.rs",
            6,
            "an email's inline styles: mail clients take no stylesheet",
        ),
        (
            "blocks/products/assets/storefront.js",
            11,
            "the storefront's own stylesheet, inside its shadow root on a seller's site",
        ),
        (
            "ui/assets.rs",
            1,
            "BRAND_ACCENT_HEX, the accent where no CSS variable reaches (email)",
        ),
        (
            "ui/layout.rs",
            1,
            "the black a branded --primary-color's hover is mixed toward",
        ),
        (
            "ui/styles/components/auth.css",
            7,
            "alert tints, and the OAuth button's provider black",
        ),
        (
            "ui/styles/components/badge.css",
            10,
            "the badge tints, and the avatar initial's white",
        ),
        (
            "ui/styles/components/button.css",
            2,
            "the white text on the primary and danger fills",
        ),
        (
            "ui/styles/components/callout.css",
            1,
            "the code chip's tint",
        ),
        (
            "ui/styles/components/card.css",
            7,
            "public-page text, the warning message and variable tints, two hover shadows",
        ),
        (
            "ui/styles/components/form.css",
            11,
            "the field greys that predate the tokens, the error border's #ef4444, and the focus ring's shadow",
        ),
        (
            "ui/styles/components/modal.css",
            2,
            "the dialog's shadow and backdrop",
        ),
        (
            "ui/styles/components/nav.css",
            2,
            "the sidebar's white (out of scope) and the skip link's",
        ),
        (
            "ui/styles/components/palette.css",
            1,
            "the palette's backdrop",
        ),
        (
            "ui/styles/components/table.css",
            2,
            "the SQL editor's dark code surface",
        ),
        (
            "ui/styles/components/toast.css",
            4,
            "the white text on each toast tone",
        ),
        (
            "ui/styles/layouts/auth-split.css",
            10,
            "the sign-in page's surfaces and the brand-red shadow of its button",
        ),
        (
            "ui/styles/layouts/shell.css",
            11,
            "the sidebar's whites (out of scope), the avatar whites, the profile menu's surface and its danger hover tint, and the drawer overlay",
        ),
    ];

    /// The CSS named colours, less `transparent` and `currentcolor`, which
    /// name no colour of their own.
    const NAMED_COLOURS: &[&str] = &[
        "aliceblue",
        "antiquewhite",
        "aqua",
        "aquamarine",
        "azure",
        "beige",
        "bisque",
        "black",
        "blanchedalmond",
        "blue",
        "blueviolet",
        "brown",
        "burlywood",
        "cadetblue",
        "chartreuse",
        "chocolate",
        "coral",
        "cornflowerblue",
        "cornsilk",
        "crimson",
        "cyan",
        "darkblue",
        "darkcyan",
        "darkgoldenrod",
        "darkgray",
        "darkgreen",
        "darkgrey",
        "darkkhaki",
        "darkmagenta",
        "darkolivegreen",
        "darkorange",
        "darkorchid",
        "darkred",
        "darksalmon",
        "darkseagreen",
        "darkslateblue",
        "darkslategray",
        "darkslategrey",
        "darkturquoise",
        "darkviolet",
        "deeppink",
        "deepskyblue",
        "dimgray",
        "dimgrey",
        "dodgerblue",
        "firebrick",
        "floralwhite",
        "forestgreen",
        "fuchsia",
        "gainsboro",
        "ghostwhite",
        "gold",
        "goldenrod",
        "gray",
        "green",
        "greenyellow",
        "grey",
        "honeydew",
        "hotpink",
        "indianred",
        "indigo",
        "ivory",
        "khaki",
        "lavender",
        "lavenderblush",
        "lawngreen",
        "lemonchiffon",
        "lightblue",
        "lightcoral",
        "lightcyan",
        "lightgoldenrodyellow",
        "lightgray",
        "lightgreen",
        "lightgrey",
        "lightpink",
        "lightsalmon",
        "lightseagreen",
        "lightskyblue",
        "lightslategray",
        "lightslategrey",
        "lightsteelblue",
        "lightyellow",
        "lime",
        "limegreen",
        "linen",
        "magenta",
        "maroon",
        "mediumaquamarine",
        "mediumblue",
        "mediumorchid",
        "mediumpurple",
        "mediumseagreen",
        "mediumslateblue",
        "mediumspringgreen",
        "mediumturquoise",
        "mediumvioletred",
        "midnightblue",
        "mintcream",
        "mistyrose",
        "moccasin",
        "navajowhite",
        "navy",
        "oldlace",
        "olive",
        "olivedrab",
        "orange",
        "orangered",
        "orchid",
        "palegoldenrod",
        "palegreen",
        "paleturquoise",
        "palevioletred",
        "papayawhip",
        "peachpuff",
        "peru",
        "pink",
        "plum",
        "powderblue",
        "purple",
        "rebeccapurple",
        "red",
        "rosybrown",
        "royalblue",
        "saddlebrown",
        "salmon",
        "sandybrown",
        "seagreen",
        "seashell",
        "sienna",
        "silver",
        "skyblue",
        "slateblue",
        "slategray",
        "slategrey",
        "snow",
        "springgreen",
        "steelblue",
        "tan",
        "teal",
        "thistle",
        "tomato",
        "turquoise",
        "violet",
        "wheat",
        "white",
        "whitesmoke",
        "yellow",
        "yellowgreen",
    ];

    /// The colour literals in a CSS value, or in a string that may hold
    /// one:
    /// - a hex colour (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`), as a whole
    ///   word (`#add-grant`, an id, and `&#039;`, an entity, are not);
    /// - a colour function (`rgb(`, `rgba(`, `hsl(`, `hsla(`, `hwb(`,
    ///   `lab(`, `lch(`, `oklab(`, `oklch(`, `color(`);
    /// - a named colour (`white`, `rebeccapurple`). In a stylesheet value
    ///   any whole word counts. In a Rust or script string it counts after a
    ///   `:` (`"color:white"`, a `background: red` declaration) or as the whole
    ///   string (`fill="white"`), so prose ("a white page") is not one.
    ///
    /// `var(--x)` and `color-mix(in srgb, var(--a) 6%, var(--b))` are
    /// tokens, so not counted; a literal mixed in (`color-mix(…, white)`)
    /// is.
    fn colour_literals(text: &str, css_value: bool) -> usize {
        static FUNC: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let func = FUNC.get_or_init(|| {
            regex::Regex::new(
                r"(?i)(?:^|[^A-Za-z0-9_-])(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(",
            )
            .unwrap()
        });
        let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        let hex = text
            .match_indices('#')
            .filter(|(at, _)| !text[..*at].ends_with(|c: char| is_name(c) || c == '&'))
            .filter(|(at, _)| {
                let rest = &text[at + 1..];
                let digits = rest.chars().take_while(char::is_ascii_hexdigit).count();
                matches!(digits, 3 | 4 | 6 | 8) && !rest[digits..].starts_with(is_name)
            })
            .count();
        let functions = func.find_iter(text).count();
        let lower = text.to_ascii_lowercase();
        let named = if css_value {
            lower
                .split(|c: char| !is_name(c))
                .filter(|word| NAMED_COLOURS.contains(word))
                .count()
        } else if NAMED_COLOURS.contains(&lower.trim()) {
            1
        } else {
            lower
                .match_indices(':')
                .filter(|(at, _)| {
                    let after = lower[at + 1..].trim_start();
                    let word: String = after.chars().take_while(|c| is_name(*c)).collect();
                    NAMED_COLOURS.contains(&word.as_str())
                })
                .count()
        };
        hex + functions + named
    }

    #[test]
    fn the_colour_count_reads_each_spelling_once() {
        for (text, css, count) in [
            ("color: #fff;", true, 1),
            ("border: 1px solid #e5e7eb", true, 1),
            ("background: linear-gradient(#000,#fffa)", true, 2),
            ("#fd353480", true, 1),
            ("#add-grant #dev-log #content &#039; a#bad", true, 0),
            ("#12345", true, 0),
            ("white", true, 1),
            (
                "0 1px 2px rgba(0,0,0,.1), 0 0 0 1px RGB(217 35 32)",
                true,
                2,
            ),
            ("hsl(0 0% 100%)", true, 1),
            ("oklch(70% 0.1 30)", true, 1),
            ("color-mix(in srgb, var(--a) 6%, white)", true, 1),
            ("color-mix(in srgb, var(--a) 6%, var(--b))", true, 0),
            ("var(--surface-1)", true, 0),
            ("transparent", true, 0),
            ("currentColor", true, 0),
            ("1px solid var(--border-color)", true, 0),
            ("color:white", false, 1),
            ("background: Red; padding: 0", false, 1),
            ("white", false, 1),
            ("a white page", false, 0),
            ("the red error", false, 0),
            ("rgb(1,2,3)", false, 1),
        ] {
            assert_eq!(colour_literals(text, css), count, "{text} (css {css})");
        }
    }

    /// Every colour literal outside the token sheet ([`colour_literals`]):
    /// in a stylesheet's declarations (selectors are ids, not colours), in a
    /// shipped script's strings and in a production Rust source's strings.
    /// Pinned by file in [`COLOUR_LITERALS`]. Third-party bundles
    /// (`marked.min.js`, `purify.min.js`) are not this codebase's colours.
    #[test]
    fn colour_literals_outside_the_tokens_only_go_down() {
        use crate::test_support::source_scan as scan;
        let mut found: std::collections::BTreeMap<String, usize> = Default::default();
        for sheet in scan::stylesheets() {
            if sheet.rel == "ui/styles/tokens.css" {
                continue;
            }
            let count: usize = super::test_support::css_rules(&strip_css_comments(&sheet.text))
                .iter()
                .flat_map(|(_, body)| body.split(';'))
                .filter_map(|decl| decl.split_once(':'))
                // A custom property outside `:root` is a token by another
                // name; its value is counted like any other.
                .map(|(_, value)| colour_literals(value, true))
                .sum();
            if count > 0 {
                found.insert(sheet.rel, count);
            }
        }
        let literals = scan::production_rust_sources()
            .into_iter()
            .map(|file| (file.rel, string_literals(&file.text, true)))
            .chain(
                scan::shipped_scripts()
                    .into_iter()
                    .filter(|file| !scan::is_vendored_bundle(file))
                    .map(|file| (core_rel(file.rel), string_literals(&file.text, false))),
            );
        for (rel, strings) in literals {
            let count: usize = strings.iter().map(|(_, s)| colour_literals(s, false)).sum();
            if count > 0 {
                found.insert(rel, count);
            }
        }
        let expected: std::collections::BTreeMap<String, usize> = COLOUR_LITERALS
            .iter()
            .map(|(file, count, _)| (file.to_string(), *count))
            .collect();
        let table: Vec<String> = found
            .iter()
            .map(|(file, count)| format!("        (\"{file}\", {count}, \"…\"),"))
            .collect();
        assert_eq!(
            found,
            expected,
            "colour literals outside tokens.css moved; use a token, and only lower \
             COLOUR_LITERALS. Found:\n{}",
            table.join("\n")
        );
    }

    /// Class names this program retired, which no source may spell again:
    /// `.btn--ghost`/`.btn--ghost-danger` (renamed `.btn--quiet`/
    /// `.btn--quiet-danger`, so `Emphasis::Quiet` and its class share a
    /// name), the sub-14px size utilities `.text-xs`/`.text-13`/`.text-11`/
    /// `.text-10` (design rule 5) and `.text-capitalize` (rule 4: case is
    /// written at the source). Read as whole class tokens in the code (not
    /// the comments) of every Rust, CSS and script source under `src/`,
    /// tests included, so neither a rule nor a use nor an assertion about
    /// one comes back; `--text-xs`, the token, is a different name.
    #[test]
    fn retired_class_names_stay_retired() {
        // Spelled in halves so this test is not its own hit.
        let retired = [
            concat!("btn--", "ghost"),
            concat!("btn--", "ghost-danger"),
            concat!("text-", "xs"),
            concat!("text-", "13"),
            concat!("text-", "11"),
            concat!("text-", "10"),
            concat!("text-", "capitalize"),
        ];
        let is_name = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        let mut hits = Vec::new();
        let mut read = 0;
        // Every source under `src/`, tests included, and every shipped script
        // in the repository.
        let sources = crate::test_support::source_scan::SourceWalk::crate_src()
            .extensions(&["rs", "css", "js", "mjs"])
            .collect()
            .into_iter()
            .chain(crate::test_support::source_scan::shipped_scripts());
        for file in sources {
            read += 1;
            let src = &file.text;
            // Code only: prose may still tell the history of a name.
            let code = match file.path.extension().and_then(|x| x.to_str()) {
                Some("rs") => mask_rust_comments(src),
                Some("css") => strip_css_comments(src),
                _ => src
                    .lines()
                    .map(|line| match line.trim_start() {
                        l if l.starts_with("//") || l.starts_with('*') || l.starts_with("/*") => "",
                        _ => line,
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            for (n, line) in code.lines().enumerate() {
                for name in retired {
                    let found = line.match_indices(name).any(|(at, _)| {
                        !line[..at].ends_with(is_name)
                            && !line[at + name.len()..].starts_with(is_name)
                    });
                    if found {
                        hits.push(format!("{}:{}: .{name}", file.rel, n + 1));
                    }
                }
            }
        }
        assert!(read > 400, "only {read} sources were read");
        assert!(
            hits.is_empty(),
            "a retired class name is back:\n{}",
            hits.join("\n")
        );
    }

    /// The page header had two renderers. `templates::render_header` emitted
    /// `header.page-header > div.page-header__text > h2.page-header__title`;
    /// `components::page_header` emitted `div.flex > div > h2.page-title`.
    /// Both are gone: the topbar is the page's header, and a heading in the
    /// body is a `components::Card` title or a `components::section_header`.
    /// The first one went for free rather than by a cutover:
    /// every one of its 15 production call sites passed
    /// `PageHeader { title: "", subtitle: None, primary_action: None }`, which
    /// `render_header` answered with empty markup, so the `.page-header*`
    /// family reached no page in any deployment and its stylesheet rules
    /// styled nothing.
    ///
    /// This guard keeps it deleted from both halves. A `.page-header` or
    /// `.page-header__*` class appearing in maud markup means the second
    /// renderer is back; the same name appearing in a stylesheet means a rule
    /// is waiting for it. `pages_use_only_classes_defined_in_the_stylesheet`
    /// above cannot see either case — it only asserts that markup is a subset
    /// of the stylesheet, so a class in neither passes it, and a class in the
    /// stylesheet alone passes it too.
    ///
    /// The stylesheet half reads the shared bundle *and* every stylesheet a
    /// block owns and serves itself, for the reason that guard keeps them
    /// apart: a block-local sheet is served with that block's pages, so a
    /// `.page-header` rule in one is as live as a rule in `ui/styles/`. This
    /// half deliberately merges the two rather than keeping them per block —
    /// unlike the subset guard, it asks whether the rule exists anywhere at
    /// all, not whether it reaches the page using it.
    #[test]
    fn the_first_generation_page_header_stays_deleted() {
        fn is_gen1_header(class: &str) -> bool {
            class == "page-header" || class.starts_with("page-header__")
        }

        let mut used: std::collections::BTreeMap<String, (String, usize, String)> =
            Default::default();
        for root in [
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/blocks"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui"),
        ] {
            for entry in walkdir::WalkDir::new(root)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
            {
                let src = std::fs::read_to_string(entry.path()).unwrap();
                collect_markup_classes(&src, &entry.path().display().to_string(), &mut used);
            }
        }
        let in_markup: Vec<String> = used
            .iter()
            .filter(|(class, _)| is_gen1_header(class))
            .map(|(class, (file, line, _))| format!("{file}:{line}: .{class}"))
            .collect();
        assert!(
            in_markup.is_empty(),
            "the first-generation page header is being rendered again; \
             the topbar is the page header; a section heading is a components::Card \
             title or a components::section_header:\n{}",
            in_markup.join("\n")
        );

        let mut defined: std::collections::HashSet<String> = std::collections::HashSet::new();
        for styles_root in [
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui/styles"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/blocks"),
        ] {
            for entry in walkdir::WalkDir::new(styles_root)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|x| x == "css"))
            {
                let css = std::fs::read_to_string(entry.path()).unwrap();
                collect_css_classes(&strip_css_comments(&css), &mut defined);
            }
        }
        let mut in_styles: Vec<&String> = defined.iter().filter(|c| is_gen1_header(c)).collect();
        in_styles.sort();
        assert!(
            in_styles.is_empty(),
            "a stylesheet still carries first-generation page-header rules: {in_styles:?}"
        );
    }
}
