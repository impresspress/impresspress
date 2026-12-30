//! Page templates — the standard layouts used by every block, plus a tiny
//! status template. Each template returns the body markup that goes inside
//! the shell (or the standalone `auth_split` / `status_page`). Pages
//! declare their template inputs and call one function — no bespoke
//! page HTML outside this module.
//!
//! None of these templates renders a page header. The shell's topbar owns the
//! page's `h1` (`ui::shell::Topbar::render`); a body-level heading is an `h2`
//! (a `components::Card` title or a `components::section_header`), rendered
//! by the page into the template's body.

use maud::{html, Markup, PreEscaped, DOCTYPE};

use super::{
    assets,
    components::{stat_row, Action, ActionTarget, Stat},
    SiteConfig,
};

/// `list_page` template.
///
/// Sections (each rendered when present):
///   - Filter row: free-form markup the page provides (search input, facets)
///   - Table: `components::data_table` already handled by caller
///   - Pagination: `components::pagination` already handled by caller
pub fn list_page(filters: Option<Markup>, table: Markup, pagination: Option<Markup>) -> Markup {
    html! {
        div .page .page--list {
            @if let Some(f) = filters { div .page-filters { (f) } }
            div .page-body { (table) }
            @if let Some(p) = pagination { div .page-pagination { (p) } }
        }
    }
}

/// A detail page's hero: what the resource IS, as distinct from the page's
/// title — a ticket's subject under its "TKT-1" title — with the state that
/// changes with it (status badges), so a swap of the page body carries them.
/// Never the page title again: the topbar owns that `h1`, and a hero that
/// only repeats it is a second heading for the same thing (a page whose
/// resource IS its title passes no hero).
pub struct DetailHero<'a> {
    pub icon: Option<Markup>, // typically `components::avatar(...)` or an icon
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub badges: Vec<Markup>, // typically `components::badge(...)` calls
    pub action_menu: Option<Markup>, // dropdown / button group
}

/// One key/value row in the right-rail metadata panel.
pub struct DetailMeta<'a> {
    pub key: &'a str,
    pub value: Markup,
}

/// `detail_page` template: one resource's sections, with its key facts in a
/// right-hand rail (stacked under the sections below 1024px), under an
/// optional [`DetailHero`].
///
/// The resource's name, its one-line description and its page-level actions
/// are the page header, which the shell topbar owns (its `h1`, subtitle and
/// actions — `ui::Shell::trail`/`subtitle`/`actions`); a hero is only for
/// what the topbar does not already say. Each section opens with a
/// `components::section_header`.
pub fn detail_page(
    hero: Option<DetailHero<'_>>,
    sections: Vec<Markup>, // typically `section { (section_header(..)) .. }`
    meta: Vec<DetailMeta<'_>>,
) -> Markup {
    html! {
        div .page .page--detail {
            @if let Some(hero) = hero {
                header .detail-hero {
                    @if let Some(icon) = hero.icon { div .detail-hero__icon { (icon) } }
                    div .detail-hero__text {
                        // h2, not h1: the shell topbar owns the page's single h1.
                        h2 .detail-hero__title { (hero.title) }
                        @if let Some(s) = hero.subtitle { p .detail-hero__subtitle { (s) } }
                        @if !hero.badges.is_empty() {
                            div .detail-hero__badges { @for b in &hero.badges { (b.clone()) } }
                        }
                    }
                    @if let Some(a) = hero.action_menu { div .detail-hero__action { (a) } }
                }
            }
            div .detail-body {
                div .detail-body__main {
                    @for s in sections { (s) }
                }
                @if !meta.is_empty() {
                    aside .detail-meta aria-label="Details" {
                        dl {
                            @for row in &meta {
                                dt { (row.key) }
                                dd { (row.value.clone()) }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// `tabbed_page` template: the settings rail beside one tab's body.
///
/// The rail (`nav.form-tabs`) is its own card-level surface beside the body
/// from 1024px; below 1024px, where it cannot sit beside the body, it is a
/// scrolling row of underline tabs above it, with no card. The body is the tab's own markup (a `settings_form` of
/// section `Card`s, or a read-only view). The page names the open tab in its
/// topbar subtitle, so nothing here repeats it as a heading.
///
/// Form-LESS on purpose: the page wraps the body in no `<form>` and carries
/// no save bar of its own. HTML forms cannot nest, so a shell that wrapped
/// tab bodies in a `<form>` would silently break any `<form>` a tab renders —
/// the browser drops the inner form's start tag, its `action`/`hx-*`
/// attributes vanish, and its inputs (and submit button) join the outer form.
/// With this shell each tab renders its own complete `<form>` + submit
/// control (or none, for read-only tabs). Used by the admin Settings page.
pub fn tabbed_page(
    tabs: Vec<(String, String, bool)>, // (label, href, is_active)
    body: Markup,
) -> Markup {
    html! {
        div .form-grid {
            nav .form-tabs aria-label="Settings sections" {
                ul {
                    @for (label, href, active) in tabs {
                        li .(if active { "is-active" } else { "" }) {
                            a href=(href) aria-current=[active.then_some("page")] { (label) }
                        }
                    }
                }
            }
            div .form-grid__body { (body) }
        }
    }
}

/// One row of a [`dashboard_page`]: its cards, and what they hold, which
/// sets how narrow a card may get before the row stacks them (page.css).
pub struct DashboardRow {
    cards: Markup,
    holds_tables: bool,
}

impl DashboardRow {
    /// Chart cards: side by side while each gets 22rem, so two share a row
    /// from 1024px.
    pub fn charts(cards: Markup) -> Self {
        Self {
            cards,
            holds_tables: false,
        }
    }

    /// Cards holding a table: side by side while each gets 27rem, the
    /// narrowest the admin dashboard's "Recent server errors" table fits.
    pub fn tables(cards: Markup) -> Self {
        Self {
            cards,
            holds_tables: true,
        }
    }
}

/// A dashboard: the headline figures, then rows of cards.
///
/// `stats` are laid out by [`stat_row`] as the first thing on the page.
/// `rows` follow top to bottom in the order given. A row's cards share its
/// width in equal columns of one height while each gets its row's minimum
/// ([`DashboardRow`]), and stack below that. The caller decides what shares
/// a row; the page decides how a row is laid out.
pub fn dashboard_page(stats: Vec<Stat<'_>>, rows: Vec<DashboardRow>) -> Markup {
    html! {
        div .page {
            (stat_row(stats))
            @for row in rows {
                div .dashboard-row .dashboard-row--tables[row.holds_tables] { (row.cards) }
            }
        }
    }
}

/// The `id` of [`chat_page`]'s scrolling message pane, for a control that has
/// to address it — the messages composer scrolls it after a post.
pub const CHAT_MESSAGES_ID: &str = "chat-messages";

/// Which of [`chat_page`]'s panes a narrow chat shows. The chat lays itself
/// out by its own width, not the screen's (`.chat-page` is a size container,
/// layouts/page.css): narrower than 40rem — a phone, or the column beside the
/// sidebar on a small laptop — it is one pane at a time, the way a chat app
/// on a phone is: the thread list, or one conversation (with its rail above
/// it as a toolbar). Wider, every pane is shown and this changes nothing.
///
/// The way back from a conversation to the list is the page's own trail and
/// section link (the topbar crumb, the block's sub-nav), not a second scroll
/// region squeezed above the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatFocus {
    /// No conversation is open: a phone shows the thread list.
    Threads,
    /// A conversation is open: a phone shows it, and not the list.
    Conversation,
}

impl ChatFocus {
    /// The `data-chat-focus` value the stylesheet keys the phone layout on.
    /// `llm-chat.js` sets the same attribute when it opens a thread in place.
    fn as_str(self) -> &'static str {
        match self {
            ChatFocus::Threads => "threads",
            ChatFocus::Conversation => "conversation",
        }
    }
}

/// One of [`chat_page`]'s side panes: its markup and the accessible name of
/// the landmark it is drawn in. Two unnamed `aside`s on one page are two
/// complementary landmarks a screen reader cannot tell apart.
pub struct ChatPane<'a> {
    /// The landmark's name ("Threads", "Conversations", "Chat options").
    pub label: &'a str,
    /// The pane's content.
    pub body: Markup,
}

/// The chat layout: thread list, messages + composer, optional right rail.
///
/// Self-framed: `.page--chat` is one card-level surface on the page
/// background, filling the body's height, with its panes drawn edge to edge
/// inside it. The shell draws no frame, so the template owns this one.
///
/// The panes follow the chat's own width (`.chat-page`, the size container
/// around the frame): the thread list, the conversation and the rail side by
/// side from 60rem; below that the rail becomes a toolbar above the
/// conversation, so the composer is never squeezed between two fixed
/// columns; below 40rem one pane at a time. `focus` decides which pane that
/// narrowest layout shows — see [`ChatFocus`].
pub fn chat_page(
    focus: ChatFocus,
    threads: ChatPane<'_>,
    messages: Markup,
    composer: Markup,
    right_rail: Option<ChatPane<'_>>,
) -> Markup {
    html! {
        div .chat-page {
            div .page--chat data-chat-focus=(focus.as_str()) {
                aside .chat-threads aria-label=(threads.label) { (threads.body) }
                // The rail before the conversation: below 60rem it is a
                // toolbar drawn above the conversation, so Tab must reach
                // its model picker before the composer and Send it applies
                // to. The grid places each pane explicitly at every width
                // (layouts/page.css), so the source order is free to follow
                // the reading order.
                @if let Some(r) = right_rail {
                    aside .chat-rail aria-label=(r.label) { (r.body) }
                }
                section .chat-main {
                    div .chat-messages #(CHAT_MESSAGES_ID) { (messages) }
                    div .chat-composer { (composer) }
                }
            }
        }
    }
}

/// The brand icon, drawn at `size_px` CSS pixels.
///
/// The built-in mark ships at 32 and 64 px, both downscaled from one master,
/// so it gets a `2x` `srcset` candidate: a high-DPI screen draws it from the
/// 64 file instead of upscaling the 32. A white-labelled icon URL is a logo we
/// know nothing about and is rendered as given.
pub fn brand_icon(logo_icon_url: &str, class: &str, size_px: u32) -> Markup {
    let builtin = logo_icon_url == crate::ui::assets::logo_icon_url();
    html! {
        @if builtin {
            img class=(class)
                src=(logo_icon_url)
                srcset={ (crate::ui::assets::logo_icon_2x_url()) " 2x" }
                width=(size_px) height=(size_px) alt="";
        } @else {
            img class=(class) src=(logo_icon_url) width=(size_px) height=(size_px) alt="";
        }
    }
}

pub struct BrandPanel<'a> {
    pub logo_html: Option<Markup>,
    pub headline: &'a str,
    pub tagline: Option<&'a str>,
}

/// `form` is the bare form markup — no card wrapper. It sits directly on
/// `.auth-split__form`'s `#fdfdfd` surface; see `layouts/auth-split.css`.
pub fn auth_split(brand: BrandPanel<'_>, form: Markup) -> Markup {
    html! {
        div .auth-split {
            aside .auth-split__brand {
                @if let Some(l) = brand.logo_html { div .auth-split__logo { (l) } }
                // Headline + tagline are grouped in one wrapper so they can be
                // centered vertically as a single unit (see `.auth-split__text`
                // in auth-split.css) regardless of whether a tagline is
                // present -- centering the headline alone (no tagline) needs
                // the same treatment as centering the headline+tagline pair.
                div .auth-split__text {
                    h1 .auth-split__headline { (brand.headline) }
                    @if let Some(t) = brand.tagline { p .auth-split__tagline { (t) } }
                }
            }
            main .auth-split__form { (form) }
        }
    }
}

/// Tiny template for `/`, 404, 403, 500 — a full page of its own (no shell),
/// just the message and a primary action. The panel is the page's `main`
/// landmark, so a page with nothing else still has one.
pub fn status_page(
    code: &str, // "404", "403", "500", or "" for "/"
    title: &str,
    body: &str,
    primary_action: Option<(String, String)>, // (label, href)
) -> Markup {
    html! {
        main .status-page {
            div .status-page__inner {
                @if !code.is_empty() { div .status-page__code { (code) } }
                h1 .status-page__title { (title) }
                p .status-page__body { (body) }
                @if let Some((label, href)) = &primary_action {
                    (Action::primary(label, ActionTarget::Link(href)).render())
                }
            }
        }
    }
}

/// [`status_page`] inside the shell ([`crate::ui::shell_error_page`]): the
/// same panel, but its title is an `h2` — the shell's topbar holds the page's
/// one `h1` — and it sits on the page background under the header rather
/// than filling the viewport. It has no frame: it is the page's only
/// content, not a card among others. The action is required: an error
/// inside a page always says where to go back.
pub fn status_panel(code: &str, title: &str, body: &str, action: (&str, &str)) -> Markup {
    html! {
        div .status-page .status-page--in-shell {
            div .status-page__inner {
                div .status-page__code { (code) }
                h2 .status-page__title { (title) }
                p .status-page__body { (body) }
                (Action::primary(action.0, ActionTarget::Link(action.1)).render())
            }
        }
    }
}

/// Inputs for [`public_page`] — anonymous full-page chrome shared by all
/// public-facing surfaces (legal pages, marketing, etc.). No sidebar, no
/// admin chrome, no auth-aware bits. Returns the *full* HTML document
/// including DOCTYPE — unlike the other templates in this module, which
/// return body fragments wrapped by `layout::page` later.
pub struct PublicPage<'a> {
    /// Window title. Combined with `config.app_name` if non-empty.
    pub title: &'a str,
    /// Site branding (favicon, app name) and any embedded scripts.
    pub config: &'a SiteConfig,
    /// Optional `<meta name="description">` for SEO / social cards.
    pub meta_description: Option<&'a str>,
    /// Optional href for the back-arrow shown in the header. None hides
    /// the header entirely (use for true root pages).
    pub back_url: Option<&'a str>,
    /// Optional CSS color override for the page background. Set via
    /// `--public-page-bg` custom property; falls back to `--surface-2`.
    pub bg_color: Option<&'a str>,
    /// Optional CSS color override for accent (links, focus). Set via
    /// `--public-page-accent`; falls back to `--primary-color`.
    pub accent_color: Option<&'a str>,
    /// Optional pre-sanitized footer HTML. Rendered verbatim (caller is
    /// responsible for sanitization — see `ammonia::clean` upstream).
    pub footer: Option<Markup>,
}

/// `public_page` template — full HTML document for anonymous public-facing
/// pages (legal documents, marketing, etc.). Standard impresspress CSS bundle,
/// minimal header (back-arrow only), optional footer.
///
/// The body is rendered inside `<main class="public-page">` with a centered
/// card (`.public-page__card`); pages put long-form prose inside
/// `.public-page__content` to inherit the prose typography.
pub fn public_page(opts: PublicPage<'_>, body: Markup) -> Markup {
    // Build a tiny inline `:root` override only when overrides are present;
    // otherwise the defaults from styles/tokens.css apply.
    let inline_vars = match (opts.bg_color, opts.accent_color) {
        (None, None) => String::new(),
        (bg, accent) => {
            let mut s = String::from(":root{");
            if let Some(c) = bg {
                s.push_str(&format!("--public-page-bg:{c};"));
            }
            if let Some(c) = accent {
                s.push_str(&format!("--public-page-accent:{c};"));
            }
            s.push('}');
            s
        }
    };

    let full_title = if opts.config.app_name.is_empty() {
        opts.title.to_string()
    } else {
        format!("{} \u{2014} {}", opts.title, opts.config.app_name)
    };

    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width,initial-scale=1";
                title { (full_title) }
                @if let Some(desc) = opts.meta_description {
                    meta name="description" content=(desc);
                }
                link rel="stylesheet" href=(assets::css_url());
                @if !opts.config.favicon_url.is_empty() {
                    link rel="icon" href=(opts.config.favicon_url);
                }
                @if !inline_vars.is_empty() {
                    style { (PreEscaped(inline_vars)) }
                }
            }
            body .public-page-body {
                @if let Some(href) = opts.back_url {
                    header .public-page__header {
                        div .public-page__header-inner {
                            a .public-page__back href=(href) title="Go back" aria-label="Go back" {
                                (crate::ui::icons::arrow_left())
                            }
                        }
                    }
                }
                main .public-page {
                    div .public-page__card {
                        (body)
                    }
                }
                @if let Some(f) = opts.footer {
                    footer .public-page__footer { (f) }
                }
                @if opts.config.has_tools {
                    script src=(assets::webmcp_js_url()) defer {}
                }
                @for src in &opts.config.embedded_scripts {
                    script type="module" src=(src) {}
                }
            }
        }
    }
}

/// A whole page that says one sentence, `more` under it, and nothing of
/// impresspress: no name, no stylesheet, no script. For an address of somebody
/// else's site where there is nothing to show.
#[cfg(feature = "block-site")]
pub fn plain_page(sentence: &str, more: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width,initial-scale=1";
                title { (sentence) }
                style {
                    "body { max-width: 34em; margin: 15vh auto; padding: 0 1.25em; \
                     font: 1.0625em/1.6 system-ui, sans-serif } \
                     h1 { font-size: 1.5em; line-height: 1.3 }"
                }
            }
            body {
                h1 { (sentence) }
                (more)
            }
        }
    }
}

/// A whole page that its `script`, a module, fills from the `<template>`s in
/// `states`. Its `stylesheet` is its own, not the bundle of the other pages.
/// Until the script runs, `main` says that the page is opening. Its icon is
/// empty, so that a browser does not ask for one that its policy may not allow.
#[cfg(feature = "block-site")]
pub fn scripted_page(title: &str, stylesheet: &str, script: &str, states: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width,initial-scale=1";
                title { (title) }
                link rel="icon" href="data:,";
                link rel="stylesheet" href=(stylesheet);
                script type="module" src=(script) {}
            }
            body {
                main #page {
                    p { "Opening…" }
                    noscript {
                        p { "This page needs JavaScript. Please turn it on in your browser." }
                    }
                }
                (states)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_page_renders_filters_table_pagination() {
        let filters = Some(html! { form .probe-filters { "search" } });
        let table = html! { div .data-table { table {} } };
        let pagination = Some(html! { nav .pagination { "1/4" } });
        let s = list_page(filters, table, pagination).into_string();
        assert!(s.contains("page--list"));
        assert!(s.contains("page-filters"));
        assert!(s.contains("probe-filters"));
        assert!(s.contains("data-table"));
        assert!(s.contains("page-pagination"));
    }

    #[test]
    fn list_page_omits_optional_sections_when_absent() {
        let table = html! { div .empty { "none" } };
        let s = list_page(None, table, None).into_string();
        assert!(!s.contains("page-filters"));
        assert!(!s.contains("page-pagination"));
    }

    /// A hero renders the resource (an h2 — the topbar has the h1) with its
    /// badges.
    #[test]
    fn detail_page_renders_a_hero_when_given_one() {
        let hero = DetailHero {
            icon: None,
            title: "Opening hours are incorrect",
            subtitle: None,
            badges: vec![crate::ui::components::badge(
                crate::ui::components::BadgeVariant::Secondary,
                "New",
            )],
            action_menu: None,
        };
        let s = detail_page(Some(hero), vec![], vec![]).into_string();
        assert!(
            s.contains(r#"<h2 class="detail-hero__title">Opening hours are incorrect</h2>"#),
            "{s}"
        );
        assert!(s.contains(r#"<div class="detail-hero__badges"><span class="badge badge-secondary">New</span></div>"#), "{s}");
        assert!(!s.contains("<h1"), "{s}");
    }

    #[test]
    fn detail_page_renders_sections_and_meta_and_no_heading_of_its_own() {
        let sections = vec![
            html! { section .card { "Activity" } },
            html! { section .card { "Sessions" } },
        ];
        let meta = vec![
            DetailMeta {
                key: "ID",
                value: html! { code { "u_42" } },
            },
            DetailMeta {
                key: "Created",
                value: html! { "2026-01-12" },
            },
        ];
        let s = detail_page(None, sections, meta).into_string();
        // With no hero the body adds no heading: the topbar owns the name.
        assert!(!s.contains("<h1") && !s.contains("<h2"), "{s}");
        assert!(!s.contains("detail-hero"), "{s}");
        assert!(s.contains(r#"<aside class="detail-meta" aria-label="Details">"#));
        assert!(s.contains("Activity"));
        assert!(s.contains("Sessions"));
        assert!(s.contains("u_42"));
        assert!(s.contains("Created"));
    }

    #[test]
    fn detail_page_omits_meta_aside_when_empty() {
        let s = detail_page(None, vec![], vec![]).into_string();
        assert!(!s.contains("detail-meta"));
    }

    #[test]
    fn tabbed_page_marks_the_active_tab() {
        let tabs = vec![
            (
                "Email".to_string(),
                "/b/admin/settings/email".to_string(),
                false,
            ),
            (
                "Network".to_string(),
                "/b/admin/settings/network".to_string(),
                true,
            ),
        ];
        let body = html! { form action="/b/admin/settings/network" { "..." } };
        let s = tabbed_page(tabs, body).into_string();
        assert!(
            s.starts_with(
                r#"<div class="form-grid"><nav class="form-tabs" aria-label="Settings sections">"#
            ),
            "{s}"
        );
        assert!(s.contains(r#"<li class="is-active"><a href="/b/admin/settings/network" aria-current="page">Network</a></li>"#), "{s}");
        assert!(
            s.contains(r#"<div class="form-grid__body"><form action="/b/admin/settings/network">"#),
            "{s}"
        );
        // The topbar subtitle names the tab: the body adds no heading of its own.
        assert!(!s.contains("<h2"), "{s}");
        // Form-LESS by construction: the tab body owns the only <form>.
        assert_eq!(s.matches("<form").count(), 1);
    }

    #[test]
    fn dashboard_renders_the_stats_then_each_row_in_order() {
        let stats = vec![Stat::new("Users", "142"), Stat::new("Storage", "1.2 GB")];
        let s = dashboard_page(
            stats,
            vec![
                DashboardRow::charts(html! { section #charts-a {} section #charts-b {} }),
                DashboardRow::tables(html! { section #recent {} }),
            ],
        )
        .into_string();
        assert!(
            s.starts_with(r#"<div class="page"><div class="stat-row"><div class="stat-row__grid"><div class="stat"><div class="stat__label">Users</div><div class="stat__value">142</div></div>"#),
            "the stat row is the first thing on the page: {s}"
        );
        assert!(
            s.contains(r#"<div class="stat__value">1.2 GB</div>"#),
            "{s}"
        );
        assert!(
            !s.contains("<svg"),
            "a stat draws no icon and no sparkline: {s}"
        );
        assert!(
            s.ends_with(r#"</div><div class="dashboard-row"><section id="charts-a"></section><section id="charts-b"></section></div><div class="dashboard-row dashboard-row--tables"><section id="recent"></section></div></div>"#),
            "each row is one `.dashboard-row`, in the order given, after the stats; a row of tables says so: {s}"
        );
    }

    fn pane(label: &str, body: Markup) -> ChatPane<'_> {
        ChatPane { label, body }
    }

    #[test]
    fn chat_page_with_rail() {
        let s = chat_page(
            ChatFocus::Conversation,
            pane("Threads", html! { div { "threads" } }),
            html! { div { "messages" } },
            html! { textarea {} },
            Some(pane("Chat options", html! { div { "rail" } })),
        )
        .into_string();
        assert!(s.contains("chat-threads"));
        assert!(s.contains("chat-main"));
        assert!(s.contains("chat-messages"));
        assert!(s.contains("chat-composer"));
        assert!(s.contains("chat-rail"));
        assert!(s.contains(">rail<"));
    }

    /// The source order is the reading order where the rail is a toolbar
    /// above the conversation: thread list, rail, conversation. Tab reaches
    /// the model picker before the composer and Send it applies to.
    #[test]
    fn chat_page_puts_the_rail_before_the_conversation() {
        let s = chat_page(
            ChatFocus::Conversation,
            pane("Threads", html! {}),
            html! {},
            html! { textarea {} },
            Some(pane("Chat options", html! {})),
        )
        .into_string();
        let at = |class: &str| s.find(&format!(r#"class="{class}""#)).unwrap();
        assert!(
            at("chat-threads") < at("chat-rail") && at("chat-rail") < at("chat-main"),
            "{s}"
        );
    }

    /// Both side panes are complementary landmarks, and each is named by the
    /// caller — two unnamed `aside`s fail axe's `landmark-unique`.
    #[test]
    fn chat_page_names_both_side_panes() {
        let s = chat_page(
            ChatFocus::Threads,
            pane("Threads", html! {}),
            html! {},
            html! {},
            Some(pane("Chat options", html! {})),
        )
        .into_string();
        assert!(
            s.contains(r#"<aside class="chat-threads" aria-label="Threads">"#),
            "{s}"
        );
        assert!(
            s.contains(r#"<aside class="chat-rail" aria-label="Chat options">"#),
            "{s}"
        );
    }

    /// The narrow layout is keyed on which pane the page leads with, and the
    /// frame sits in the size container its layout is measured on.
    #[test]
    fn chat_page_says_which_pane_a_phone_shows() {
        for (focus, value) in [
            (ChatFocus::Threads, "threads"),
            (ChatFocus::Conversation, "conversation"),
        ] {
            let s =
                chat_page(focus, pane("Threads", html! {}), html! {}, html! {}, None).into_string();
            assert!(
                s.contains(&format!(
                    r#"<div class="chat-page"><div class="page--chat" data-chat-focus="{value}">"#
                )),
                "{s}"
            );
        }
    }

    #[test]
    fn chat_page_no_rail_omits_aside() {
        let s = chat_page(
            ChatFocus::Conversation,
            pane("Threads", html! { div { "threads" } }),
            html! { div {} },
            html! { textarea {} },
            None,
        )
        .into_string();
        assert!(!s.contains("chat-rail"));
    }

    #[test]
    fn auth_split_renders_brand_and_form() {
        let brand = BrandPanel {
            logo_html: Some(html! { div .logo {} }),
            headline: "Welcome back",
            tagline: Some("Sign in to continue."),
        };
        let form = html! { section .card { "form" } };
        let s = auth_split(brand, form).into_string();
        assert!(s.contains("auth-split__brand"));
        assert!(s.contains("auth-split__form"));
        assert!(s.contains("Welcome back"));
        assert!(s.contains("Sign in to continue."));
    }

    #[test]
    fn status_page_404_renders_code_and_action() {
        let s = status_page(
            "404",
            "Page not found",
            "We couldn't find that page.",
            Some(("Go home".to_string(), "/".to_string())),
        )
        .into_string();
        assert!(s.contains(">404<"));
        assert!(s.contains("Page not found"));
        // The one primary is an `Action`, the only writer of `.btn--primary`.
        assert!(
            s.contains(r#"<a class="btn btn--primary" href="/">Go home</a>"#),
            "{s}"
        );
    }

    /// Inside the shell the panel is an `h2` under the topbar's `h1`, with
    /// no frame of its own, and its way back is the page's one primary, an
    /// `Action`.
    #[test]
    fn status_panel_is_an_unframed_h2_panel_with_an_action_primary() {
        let s = status_panel(
            "500",
            "Something went wrong",
            "Please try again.",
            ("Back to the dashboard", "/b/admin/"),
        )
        .into_string();
        assert_eq!(
            s,
            concat!(
                r#"<div class="status-page status-page--in-shell"><div class="status-page__inner">"#,
                r#"<div class="status-page__code">500</div>"#,
                r#"<h2 class="status-page__title">Something went wrong</h2>"#,
                r#"<p class="status-page__body">Please try again.</p>"#,
                r#"<a class="btn btn--primary" href="/b/admin/">Back to the dashboard</a>"#,
                r#"</div></div>"#,
            )
        );
    }

    #[test]
    fn status_page_no_code_no_action() {
        let s = status_page("", "Hello", "Welcome.", None).into_string();
        assert!(!s.contains("status-page__code"));
        assert!(!s.contains(r#"class="btn"#));
    }

    fn public_site_config() -> SiteConfig {
        SiteConfig {
            app_name: "Acme".to_string(),
            logo_url: String::new(),
            logo_icon_url: String::new(),
            favicon_url: "/favicon.ico".to_string(),
            primary_color: String::new(),
            embedded_scripts: Vec::new(),
            has_tools: true,
            auth_headline: String::new(),
            auth_tagline: String::new(),
        }
    }

    #[test]
    fn public_page_renders_full_document_with_doctype_head_and_body() {
        let cfg = public_site_config();
        let opts = PublicPage {
            title: "Terms of Service",
            config: &cfg,
            meta_description: Some("Our terms"),
            back_url: Some("/"),
            bg_color: None,
            accent_color: None,
            footer: None,
        };
        let body = html! { div .public-page__content { p { "Hello" } } };
        let s = public_page(opts, body).into_string();

        assert!(s.contains("<!DOCTYPE html>"));
        assert!(s.contains(r#"<html lang="en">"#));
        assert!(s.contains(r#"<meta charset="utf-8">"#));
        assert!(
            s.contains(r#"<meta name="viewport" content="width=device-width,initial-scale=1">"#)
        );
        // Title combines page title + app name.
        assert!(s.contains("Terms of Service \u{2014} Acme"));
        assert!(s.contains(r#"<meta name="description" content="Our terms">"#));
        assert!(s.contains(r#"href="/favicon.ico""#));
        // Standard CSS bundle linked (hash is content-derived).
        assert!(s.contains(r#"<link rel="stylesheet" href="/b/static/app-"#));
        // Header back link present.
        assert!(s.contains(r#"class="public-page__back" href="/""#));
        // Body wrapper present.
        assert!(s.contains(r#"<main class="public-page">"#));
        assert!(s.contains(r#"class="public-page__card""#));
        assert!(s.contains("Hello"));
    }

    #[test]
    fn public_page_includes_the_webmcp_registration_script() {
        // `public_page` is the anonymous-visitor render path (legal pages,
        // marketing, the public storefront demo) — the one place a missing
        // WebMCP tag silently disables tools for exactly the audience that
        // surface targets. See `layout::tests::every_page_includes_the_webmcp_registration_script`
        // for the authenticated-chrome equivalent.
        let cfg = public_site_config();
        let opts = PublicPage {
            title: "Hi",
            config: &cfg,
            meta_description: None,
            back_url: None,
            bg_color: None,
            accent_color: None,
            footer: None,
        };
        let s = public_page(opts, html! { p { "body" } }).into_string();
        assert!(
            s.contains(&assets::webmcp_js_url()),
            "the WebMCP script must be on every public page: {s}"
        );
    }

    #[test]
    fn public_page_omits_optional_chrome() {
        let cfg = public_site_config();
        let opts = PublicPage {
            title: "Hi",
            config: &cfg,
            meta_description: None,
            back_url: None,
            bg_color: None,
            accent_color: None,
            footer: None,
        };
        let s = public_page(opts, html! { p { "x" } }).into_string();
        assert!(!s.contains("public-page__header"));
        assert!(!s.contains("public-page__footer"));
        assert!(!s.contains(r#"name="description""#));
    }

    #[test]
    fn public_page_inlines_color_overrides() {
        let cfg = public_site_config();
        let opts = PublicPage {
            title: "x",
            config: &cfg,
            meta_description: None,
            back_url: None,
            bg_color: Some("#fafafa"),
            accent_color: Some("#6366f1"),
            footer: None,
        };
        let s = public_page(opts, html! {}).into_string();
        assert!(s.contains("--public-page-bg:#fafafa"));
        assert!(s.contains("--public-page-accent:#6366f1"));
    }

    #[test]
    fn public_page_renders_footer_markup() {
        let cfg = public_site_config();
        let opts = PublicPage {
            title: "x",
            config: &cfg,
            meta_description: None,
            back_url: None,
            bg_color: None,
            accent_color: None,
            footer: Some(html! { span { "© 2026 Acme" } }),
        };
        let s = public_page(opts, html! {}).into_string();
        assert!(s.contains("public-page__footer"));
        assert!(s.contains("© 2026 Acme"));
    }

    #[test]
    fn public_page_title_omits_separator_when_app_name_empty() {
        let cfg = SiteConfig {
            app_name: String::new(),
            logo_url: String::new(),
            logo_icon_url: String::new(),
            favicon_url: String::new(),
            primary_color: String::new(),
            embedded_scripts: Vec::new(),
            has_tools: true,
            auth_headline: String::new(),
            auth_tagline: String::new(),
        };
        let opts = PublicPage {
            title: "Just Title",
            config: &cfg,
            meta_description: None,
            back_url: None,
            bg_color: None,
            accent_color: None,
            footer: None,
        };
        let s = public_page(opts, html! {}).into_string();
        assert!(s.contains("<title>Just Title</title>"));
        assert!(!s.contains(" \u{2014} "));
    }
}
