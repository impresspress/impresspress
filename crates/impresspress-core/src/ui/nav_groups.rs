//! Canonical sidebar groups per audience. Single source of truth for
//! both `sidebar_grouped()` callers and the ⌘K palette entries.

use maud::Markup;

use super::{icons, sidebar::NavGroup, NavItem};

fn item(label: &str, href: &str, icon: fn() -> Markup) -> NavItem {
    NavItem {
        label: label.to_string(),
        href: href.to_string(),
        icon,
        external: false,
        blocks: &[],
        section: None,
    }
}

/// A nav item whose page needs optional (feature-gated) blocks. The item only
/// renders when each of them is registered AND enabled — see
/// [`retain_reachable`].
fn block_item(
    label: &str,
    href: &str,
    icon: fn() -> Markup,
    blocks: &'static [&'static str],
) -> NavItem {
    NavItem {
        blocks,
        ..item(label, href, icon)
    }
}

/// Drop nav items whose backing block won't serve in this deployment, then
/// drop groups left empty.
///
/// Two separate reasons a link would land on "block not found", and the
/// router applies both:
///
/// - NOT REGISTERED. Which blocks exist varies per target
///   (`impresspress/vector` isn't compiled into every wasm build; Cloudflare
///   ships without `impresspress/llm`).
/// - REGISTERED BUT DISABLED. `routing::route_to_block` feature-gates every
///   route on `FeatureConfig::is_block_enabled` and answers
///   `ui::not_found_response` when it is off. Filtering on
///   registration alone left a live link to every such block —
///   `impresspress/tickets` ships `default_enabled(false)`, so its sidebar
///   entry 404'd on a default install.
///
/// Enablement is read through [`crate::routing::feature_gate_name`] so this
/// asks exactly what the router asks: the router gates on `route.block`,
/// which for the inspector is `impresspress/inspector` even though its
/// `BlockInfo` is named `wafer-run/inspector`. (It does not make an inspector
/// toggle work — every writer keys rows by `BlockInfo::name` — but the
/// inspector declares no `can_disable`, so it has neither a row nor a
/// toggle.)
///
/// A third reason applies to every item, gated block or not: the VIEWER'S
/// ROLE. `admits` answers whether the router would let this request's caller
/// open an item's `href` ([`crate::routing::admits_page`]: the route's tier,
/// raised by the page's declared `AuthLevel`, against the caller's identity),
/// so a non-admin is never offered a link that answers 403.
///
/// Called by [`super::shell_document`] with `ctx.registered_blocks()`, the
/// gate decision the router published for this request, and the router's
/// access check for this request's caller.
pub fn retain_reachable(
    groups: &mut Vec<NavGroup>,
    registered: &std::collections::HashSet<&str>,
    features: &dyn crate::features::FeatureConfig,
    admits: &dyn Fn(&str) -> bool,
) {
    for g in groups.iter_mut() {
        g.items.retain(|i| {
            admits(&i.href)
                && i.blocks.iter().all(|b| {
                    registered.contains(b)
                        && features.is_block_enabled(crate::routing::feature_gate_name(b))
                })
        });
    }
    groups.retain(|g| !g.items.is_empty());
}

/// Admin sidebar groups.
pub fn admin() -> Vec<NavGroup> {
    vec![
        NavGroup {
            label: Some("Workspace".to_string()),
            items: vec![
                item("Dashboard", "/b/admin/", icons::layout_dashboard),
                item("Users", "/b/admin/users", icons::users),
            ],
        },
        NavGroup {
            label: Some("Data".to_string()),
            items: vec![
                // `/b/storage/` is gated on `impresspress/files`, which is
                // `can_disable(true)` — a bare `item` here stayed visible and
                // 404'd once an operator turned Files off.
                block_item(
                    "Storage",
                    "/b/storage/admin/",
                    icons::hard_drive,
                    &["impresspress/files"],
                )
                .in_section("/b/storage/admin"),
                item("Database", "/b/admin/database", icons::server),
                block_item(
                    "Vector indexes",
                    "/b/vector/",
                    icons::network,
                    // The page can only list and create where a vector
                    // store is registered.
                    &["impresspress/vector", "wafer-run/vector"],
                )
                .in_section("/b/vector"),
            ],
        },
        NavGroup {
            label: Some("Communication".to_string()),
            items: vec![
                block_item(
                    "Messages",
                    "/b/messages/",
                    icons::file_text,
                    &["impresspress/messages"],
                )
                .in_section("/b/messages"),
                block_item(
                    "Tickets",
                    "/b/tickets/admin/tickets",
                    icons::file_text,
                    &["impresspress/tickets"],
                )
                .in_section("/b/tickets/admin"),
                block_item("LLM", "/b/llm/", icons::robot, &["impresspress/llm"])
                    .in_section("/b/llm"),
                // The privacy and terms editors: admin-only pages, so they
                // sit here and not in the portal's Apps.
                block_item(
                    "Legal",
                    "/b/legalpages/admin/privacy",
                    icons::file_text,
                    &["impresspress/legalpages"],
                )
                .in_section("/b/legalpages/admin"),
            ],
        },
        NavGroup {
            label: Some("Commerce".to_string()),
            items: vec![block_item(
                "Products",
                "/b/products/admin/",
                icons::shopping_cart,
                &["impresspress/products"],
            )
            .in_section("/b/products/admin")],
        },
        NavGroup {
            label: Some("System".to_string()),
            items: vec![
                item("Blocks", "/b/admin/blocks", icons::package),
                item("Logs", "/b/admin/logs", icons::file_text),
                // The item links to the first settings page but stands for
                // all of them (Email, Network, Variables, Permissions).
                item("Settings", "/b/admin/settings/email", icons::settings)
                    .in_section("/b/admin/settings"),
            ],
        },
    ]
}

/// Portal sidebar groups (end-user account + apps).
pub fn portal() -> Vec<NavGroup> {
    vec![
        NavGroup {
            label: Some("Account".to_string()),
            items: vec![
                // `/b/userportal` is served by `impresspress/userportal`.
                // It cannot be disabled (it is the account surface: the
                // change-password form lives there), but it is a feature-gated
                // build, so its items still name the block for
                // `retain_reachable`'s registration check. Organizations
                // lives under `/b/auth/`, served by the always-built
                // `impresspress/auth-ui`.
                //
                // Overview is `/b/userportal/` — with its trailing slash it
                // stands for that page alone, so it is not highlighted on the
                // pages below it (`sidebar::active_item`).
                block_item(
                    "Overview",
                    "/b/userportal/",
                    icons::house,
                    &["impresspress/userportal"],
                ),
                block_item(
                    "Profile",
                    "/b/userportal/profile",
                    icons::user,
                    &["impresspress/userportal"],
                ),
                item("Organizations", "/b/auth/orgs", icons::users),
                block_item(
                    "Sessions",
                    "/b/userportal/sessions",
                    icons::shield,
                    &["impresspress/userportal"],
                ),
                block_item(
                    "Security",
                    "/b/userportal/security",
                    icons::lock,
                    &["impresspress/userportal"],
                ),
            ],
        },
        NavGroup {
            label: Some("Apps".to_string()),
            items: vec![
                block_item(
                    "Products",
                    "/b/products/",
                    icons::package,
                    &["impresspress/products"],
                )
                .in_section("/b/products"),
                // Same gate as "Shares" below — both are `/b/storage`-family
                // paths served by `impresspress/files`.
                block_item(
                    "Files",
                    "/b/storage/",
                    icons::folder,
                    &["impresspress/files"],
                )
                .in_section("/b/storage"),
                // `/b/cloudstorage/` routes to the files block (see routing.rs).
                block_item(
                    "Shares",
                    "/b/cloudstorage/",
                    icons::link,
                    &["impresspress/files"],
                )
                .in_section("/b/cloudstorage"),
            ],
        },
    ]
}

/// The signed-in viewer's account links, in the sidebar's profile menu:
/// the account overview and the Security page, whose Password section is the
/// account's one change-password form. Rendered only after
/// [`retain_reachable`], like the nav (see [`crate::ui::sidebar::SignedIn`]).
pub fn account_menu() -> Vec<NavGroup> {
    vec![NavGroup {
        label: None,
        items: vec![
            block_item(
                "My Account",
                "/b/userportal/",
                icons::user,
                &["impresspress/userportal"],
            ),
            block_item(
                "Change Password",
                "/b/userportal/security",
                icons::lock,
                &["impresspress/userportal"],
            ),
        ],
    }]
}

/// Flatten a slice of `NavGroup`s into palette entries. Same items the
/// sidebar shows; ⌘K uses the same source of truth so the two can never
/// drift out of sync.
pub fn palette_entries_from_groups(groups: &[NavGroup]) -> Vec<crate::ui::palette::PaletteEntry> {
    use crate::ui::palette::PaletteEntry;
    groups
        .iter()
        .flat_map(|g| g.items.iter())
        .map(|item| PaletteEntry {
            keywords: format!("{} {}", item.label.to_lowercase(), item.href),
            label: item.label.clone(),
            href: item.href.clone(),
            external: item.external,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_has_five_labeled_groups_in_spec_order() {
        let groups = admin();
        let labels: Vec<&str> = groups
            .iter()
            .map(|g| g.label.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(
            labels,
            vec!["Workspace", "Data", "Communication", "Commerce", "System"]
        );
    }

    #[test]
    fn admin_commerce_links_to_products_admin_when_registered() {
        let groups = admin();
        let commerce = groups
            .iter()
            .find(|g| g.label.as_deref() == Some("Commerce"))
            .expect("Commerce group exists");
        let products = commerce
            .items
            .iter()
            .find(|i| i.label == "Products")
            .expect("Products entry exists");
        assert_eq!(products.href, "/b/products/admin/");
        assert_eq!(products.blocks, ["impresspress/products"]);
    }

    #[test]
    fn admin_workspace_has_dashboard_and_users() {
        let groups = admin();
        let workspace = &groups[0];
        let labels: Vec<&str> = workspace.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["Dashboard", "Users"]);
    }

    #[test]
    fn admin_data_group_has_database_not_sql() {
        let groups = admin();
        let data = groups
            .iter()
            .find(|g| g.label.as_deref() == Some("Data"))
            .unwrap();
        let database = data.items.iter().find(|i| i.label == "Database").unwrap();
        assert_eq!(database.href, "/b/admin/database");
        assert!(
            data.items.iter().all(|i| i.label != "SQL"),
            "SQL should be renamed to Database"
        );
    }

    #[test]
    fn admin_storage_entry_points_at_actual_route() {
        let groups = admin();
        let storage = groups
            .iter()
            .flat_map(|g| g.items.iter())
            .find(|i| i.label == "Storage")
            .expect("Storage entry exists in admin nav");
        assert_eq!(storage.href, "/b/storage/admin/");
    }

    #[test]
    fn admin_settings_points_at_email_tab_for_phase_3_route() {
        let groups = admin();
        let system = groups
            .iter()
            .find(|g| g.label.as_deref() == Some("System"))
            .unwrap();
        let settings = system.items.iter().find(|i| i.label == "Settings").unwrap();
        assert_eq!(settings.href, "/b/admin/settings/email");
    }

    #[test]
    fn portal_has_account_and_apps() {
        let groups = portal();
        let labels: Vec<&str> = groups
            .iter()
            .map(|g| g.label.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(labels, vec!["Account", "Apps"]);
    }

    #[test]
    fn portal_account_includes_overview_profile_orgs_sessions_security() {
        let groups = portal();
        let account = &groups[0];
        let hrefs: Vec<&str> = account.items.iter().map(|i| i.href.as_str()).collect();
        assert_eq!(
            hrefs,
            vec![
                "/b/userportal/",
                "/b/userportal/profile",
                "/b/auth/orgs",
                "/b/userportal/sessions",
                "/b/userportal/security"
            ]
        );
    }

    /// Overview stands for `/b/userportal/` alone: every account page
    /// highlights its own item, and the overview highlights Overview.
    #[test]
    fn portal_overview_is_active_only_on_the_overview() {
        let groups = portal();
        let active =
            |path: &str| crate::ui::sidebar::active_item(&groups, path).map(|i| i.label.as_str());
        assert_eq!(active("/b/userportal/"), Some("Overview"));
        assert_eq!(active("/b/userportal/profile"), Some("Profile"));
        assert_eq!(active("/b/userportal/security"), Some("Security"));
        assert_eq!(active("/b/userportal/sessions"), Some("Sessions"));
        assert_eq!(active("/b/auth/orgs"), Some("Organizations"));
    }

    #[test]
    fn portal_apps_includes_products_files_shares() {
        let groups = portal();
        let apps = &groups[1];
        let labels: Vec<&str> = apps.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["Products", "Files", "Shares"]);
    }

    /// The legal editors are admin pages: they belong to the admin sidebar.
    #[test]
    fn legal_is_an_admin_item_not_a_portal_one() {
        let in_groups = |groups: Vec<NavGroup>| {
            groups
                .iter()
                .flat_map(|g| g.items.iter())
                .any(|i| i.href.starts_with("/b/legalpages/admin"))
        };
        assert!(in_groups(admin()));
        assert!(!in_groups(portal()));
    }

    #[test]
    fn portal_apps_includes_shares() {
        let groups = portal();
        let apps = groups
            .iter()
            .find(|g| g.label.as_deref() == Some("Apps"))
            .expect("Apps group exists");
        let shares = apps
            .items
            .iter()
            .find(|i| i.label == "Shares")
            .expect("Shares entry exists");
        assert_eq!(shares.href, "/b/cloudstorage/");
    }

    /// Every block enabled — the state an untouched deployment is in, and
    /// what `BlockSettings` reports for any block with no row.
    fn all_enabled() -> crate::features::BlockSettings {
        crate::features::BlockSettings::default()
    }

    /// One block explicitly disabled; every other name defaults to enabled.
    fn with_disabled(name: &str) -> crate::features::BlockSettings {
        crate::features::BlockSettings::from_map(std::collections::HashMap::from([(
            name.to_string(),
            false,
        )]))
    }

    /// A registered block whose enablement is off still fails the router's
    /// feature gate, which answers `err_not_found("endpoint not found")` —
    /// so its sidebar entry is a link to a 404. `impresspress/tickets` is
    /// the shipped instance: it declares `default_enabled(false)`, so a
    /// default install seeds it disabled and the Communication group offered
    /// a dead "Tickets" link on every admin page.
    /// The same dead-link failure reached items that never declared a block
    /// at all. `/b/storage/` is served by `impresspress/files` and
    /// `/b/userportal` by `impresspress/userportal` — both `can_disable(true)`
    /// — yet "Storage", "Files", "Profile", "Sessions" and "Security" were
    /// plain `item(..)` entries, so disabling either block left them pointing
    /// at "endpoint not found" while the correctly-gated "Shares" vanished.
    #[test]
    fn retain_reachable_drops_items_whose_gating_block_is_disabled() {
        let registered: std::collections::HashSet<&str> =
            ["impresspress/files", "impresspress/userportal"].into();

        let mut admin_groups = admin();
        retain_reachable(
            &mut admin_groups,
            &registered,
            &with_disabled("impresspress/files"),
            &|_| true,
        );
        let admin_labels: Vec<&str> = admin_groups
            .iter()
            .flat_map(|g| g.items.iter())
            .map(|i| i.label.as_str())
            .collect();
        assert!(
            !admin_labels.contains(&"Storage"),
            "/b/storage/ is gated on impresspress/files; its link must go too",
        );
        assert!(
            admin_labels.contains(&"Database"),
            "an admin-served page stays: impresspress/admin cannot be disabled",
        );

        let mut portal_groups = portal();
        retain_reachable(
            &mut portal_groups,
            &registered,
            &with_disabled("impresspress/files"),
            &|_| true,
        );
        let portal_labels: Vec<&str> = portal_groups
            .iter()
            .flat_map(|g| g.items.iter())
            .map(|i| i.label.as_str())
            .collect();
        for dead in ["Files", "Shares"] {
            assert!(
                !portal_labels.contains(&dead),
                "/b/storage and /b/cloudstorage are served by impresspress/files; {dead} must go",
            );
        }
        for live in [
            "Overview",
            "Profile",
            "Organizations",
            "Sessions",
            "Security",
        ] {
            assert!(portal_labels.contains(&live), "{live} stays");
        }
    }

    /// A build without the userportal block has no account pages: the
    /// portal's Account items and the profile menu's links go, leaving
    /// Organizations (auth-ui). With it, the profile menu keeps both links —
    /// they are the account's way to its change-password form.
    #[test]
    fn account_links_follow_the_userportal_block() {
        let labels = |groups: &[NavGroup]| -> Vec<String> {
            groups
                .iter()
                .flat_map(|g| g.items.iter())
                .map(|i| i.label.clone())
                .collect()
        };
        let without: std::collections::HashSet<&str> = ["impresspress/files"].into();
        let with: std::collections::HashSet<&str> =
            ["impresspress/files", "impresspress/userportal"].into();

        let mut portal_groups = portal();
        retain_reachable(&mut portal_groups, &without, &all_enabled(), &|_| true);
        let portal_labels = labels(&portal_groups);
        for dead in ["Overview", "Profile", "Sessions", "Security"] {
            assert!(!portal_labels.iter().any(|l| l == dead), "{dead} must go");
        }
        assert!(portal_labels.iter().any(|l| l == "Organizations"));

        let mut menu = account_menu();
        retain_reachable(&mut menu, &without, &all_enabled(), &|_| true);
        assert!(menu.is_empty(), "no userportal, no account links");

        let mut menu = account_menu();
        retain_reachable(&mut menu, &with, &all_enabled(), &|_| true);
        assert_eq!(labels(&menu), vec!["My Account", "Change Password"]);
        assert_eq!(menu[0].items[1].href, "/b/userportal/security");
    }

    #[test]
    fn retain_reachable_drops_a_registered_but_disabled_block() {
        let mut groups = admin();
        let registered: std::collections::HashSet<&str> =
            ["impresspress/tickets", "impresspress/messages"].into();
        retain_reachable(
            &mut groups,
            &registered,
            &with_disabled("impresspress/tickets"),
            &|_| true,
        );

        let labels: Vec<&str> = groups
            .iter()
            .flat_map(|g| g.items.iter())
            .map(|i| i.label.as_str())
            .collect();
        assert!(
            !labels.contains(&"Tickets"),
            "a disabled block's route 404s — its nav link must not render",
        );
        assert!(
            labels.contains(&"Messages"),
            "a registered, enabled block keeps its link",
        );
    }

    #[test]
    fn retain_reachable_drops_unregistered_blocks_and_empty_groups() {
        // A deployment without vector/llm/messages (e.g. Cloudflare) must not
        // show nav links into "block not found" — and the Communication group,
        // left empty, must disappear entirely.
        let mut groups = admin();
        let registered: std::collections::HashSet<&str> =
            ["impresspress/admin", "impresspress/files"].into();
        retain_reachable(&mut groups, &registered, &all_enabled(), &|_| true);

        let labels: Vec<&str> = groups
            .iter()
            .flat_map(|g| g.items.iter())
            .map(|i| i.label.as_str())
            .collect();
        assert!(!labels.contains(&"Vector indexes"), "vector not registered");
        assert!(!labels.contains(&"LLM"), "llm not registered");
        assert!(!labels.contains(&"Messages"), "messages not registered");
        // Ungated items survive regardless.
        assert!(labels.contains(&"Dashboard"));
        assert!(labels.contains(&"Storage"));
        assert!(
            !groups
                .iter()
                .any(|g| g.label.as_deref() == Some("Communication")),
            "emptied group must be dropped"
        );
    }

    /// The vector pages are there in every default build, the store behind
    /// them is not: without it the page has nothing to list or create, and
    /// the menu does not offer it.
    #[test]
    fn vector_indexes_are_offered_where_a_vector_store_is() {
        for (registered, offered) in [
            (&["impresspress/vector"][..], false),
            (&["impresspress/vector", "wafer-run/vector"][..], true),
        ] {
            let mut groups = admin();
            let registered = registered.iter().copied().collect();
            retain_reachable(&mut groups, &registered, &all_enabled(), &|_| true);
            let found = groups
                .iter()
                .flat_map(|g| g.items.iter())
                .any(|i| i.label == "Vector indexes");
            assert_eq!(found, offered, "{registered:?}");
        }
    }

    #[test]
    fn retain_reachable_keeps_everything_when_all_blocks_present() {
        let mut groups = admin();
        let registered: std::collections::HashSet<&str> = [
            "impresspress/vector",
            "wafer-run/vector",
            "impresspress/messages",
            "impresspress/llm",
            "impresspress/products",
            "impresspress/tickets",
            "impresspress/files",
            "impresspress/legalpages",
        ]
        .into();
        let before: usize = groups.iter().map(|g| g.items.len()).sum();
        retain_reachable(&mut groups, &registered, &all_enabled(), &|_| true);
        let after: usize = groups.iter().map(|g| g.items.len()).sum();
        assert_eq!(before, after, "fully-featured deployment keeps every item");
    }

    /// The viewer's role filters the links, through the router's own access
    /// decision over the real blocks' declared endpoints: a signed-in
    /// non-admin keeps every portal link and is offered no admin page.
    #[test]
    fn retain_reachable_drops_links_the_viewers_role_is_refused() {
        let infos = crate::blocks::all_block_infos();
        let mut registered: std::collections::HashSet<&str> =
            infos.iter().map(|b| b.name.as_str()).collect();
        // The one block a link needs that is a deployment's to register.
        registered.insert("wafer-run/vector");
        let labels = |groups: Vec<NavGroup>, msg: &wafer_run::Message| -> Vec<String> {
            let mut groups = groups;
            let admits = |href: &str| crate::routing::admits_page(&infos, msg, href);
            retain_reachable(&mut groups, &registered, &all_enabled(), &admits);
            groups
                .iter()
                .flat_map(|g| g.items.iter())
                .map(|i| i.label.clone())
                .collect()
        };
        let user = crate::test_support::auth_msg("retrieve", "/b/userportal/", "user-1");
        let operator = crate::test_support::admin_msg("retrieve", "/b/admin/");

        let every_portal_link: Vec<String> = portal()
            .iter()
            .flat_map(|g| g.items.iter())
            .map(|i| i.label.clone())
            .collect();
        assert_eq!(labels(portal(), &user), every_portal_link);
        assert!(
            labels(admin(), &user).is_empty(),
            "a non-admin is offered no admin page: {:?}",
            labels(admin(), &user)
        );
        let every_admin_link: Vec<String> = admin()
            .iter()
            .flat_map(|g| g.items.iter())
            .map(|i| i.label.clone())
            .collect();
        assert_eq!(labels(admin(), &operator), every_admin_link);
    }

    #[test]
    fn palette_entries_for_admin_groups_includes_admin_pages() {
        let entries = palette_entries_from_groups(&admin());
        let labels: Vec<&str> = entries.iter().map(|e| e.label.as_str()).collect();
        assert!(labels.contains(&"Dashboard"));
        assert!(labels.contains(&"Users"));
        assert!(labels.contains(&"Settings"));
    }

    #[test]
    fn palette_entries_for_portal_groups_includes_portal_pages() {
        let entries = palette_entries_from_groups(&portal());
        let labels: Vec<&str> = entries.iter().map(|e| e.label.as_str()).collect();
        assert!(labels.contains(&"Profile"));
        assert!(labels.contains(&"Products"));
    }

    #[test]
    fn palette_entry_keywords_lowercase_label_plus_href() {
        let entries = palette_entries_from_groups(&admin());
        let users = entries.iter().find(|e| e.label == "Users").unwrap();
        assert!(users.keywords.contains("users"));
        assert!(users.keywords.contains("/b/admin/users"));
    }
}
