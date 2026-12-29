mod contracts;
mod database;
#[cfg(test)]
mod error_mapping_tests;
/// Variable keys the admin tests store ad hoc: well-formed (they pass
/// `config_vars::check_variable_key`, as every key a writer accepts must) and
/// declared by no block, so each test is about an UNDECLARED key, which is
/// what these fixtures were before the key rule existed. Spelled once here
/// for every admin test module and the other modules' tests that need the
/// same kind of key, as `tests/config_key_door.rs` requires.
#[cfg(test)]
pub(crate) mod fixture_keys {
    pub(crate) const SITE_NAME: &str = "WAFER_RUN_SHARED__SITE_NAME";
    pub(crate) const SITE_MOTTO: &str = "WAFER_RUN_SHARED__SITE_MOTTO";
    pub(crate) const SITE_TAGLINE: &str = "WAFER_RUN_SHARED__SITE_TAGLINE";
    pub(crate) const NEW_SITE_TAGLINE: &str = "WAFER_RUN_SHARED__NEW_SITE_TAGLINE";
    pub(crate) const SITE_NOTES: &str = "WAFER_RUN_SHARED__SITE_NOTES";
    pub(crate) const MY_SETTING: &str = "WAFER_RUN_SHARED__MY_SETTING";
    pub(crate) const OTHER_SETTING: &str = "WAFER_RUN_SHARED__OTHER_SETTING";
    pub(crate) const PROBE_TYPED_SETTING: &str = "WAFER_RUN_SHARED__PROBE_TYPED_SETTING";
    pub(crate) const NOT_STORED_YET: &str = "WAFER_RUN_SHARED__NOT_STORED_YET";
    pub(crate) const PASSWORD_PLACEHOLDER_TEXT: &str =
        "WAFER_RUN_SHARED__PASSWORD_PLACEHOLDER_TEXT";
    pub(crate) const LEGACY_THING: &str = "WAFER_RUN_SHARED__LEGACY_THING";
    pub(crate) const MY_LEGACY_THING: &str = "WAFER_RUN_SHARED__MY_LEGACY_THING";
    pub(crate) const MY_SERVICE_HANDLE: &str = "WAFER_RUN_SHARED__MY_SERVICE_HANDLE";
    pub(crate) const WEBHOOK_URL: &str = "WAFER_RUN_SHARED__WEBHOOK_URL";
    /// Sensitive by suffix (`_SECRET`/`_KEY`), not by declaration.
    pub(crate) const STRIPE_SECRET: &str = "WAFER_RUN_SHARED__STRIPE_SECRET";
    pub(crate) const JWT_SECRET: &str = "WAFER_RUN_SHARED__JWT_SECRET";
    pub(crate) const MAILER_API_KEY: &str = "WAFER_RUN_SHARED__MAILER_API_KEY";
    pub(crate) const MAILGUN_API_KEY: &str = "WAFER_RUN_SHARED__MAILGUN_API_KEY";
    /// Neither suffix nor declaration: sensitive only by the stored flag.
    pub(crate) const BOOTSTRAP_ADMIN_PASSWORD: &str = "WAFER_RUN_SHARED__BOOTSTRAP_ADMIN_PASSWORD";
    pub(crate) const MAILER_TOKEN: &str = "WAFER_RUN_SHARED__MAILER_TOKEN";
    pub(crate) const MY_SERVICE_TOKEN: &str = "WAFER_RUN_SHARED__MY_SERVICE_TOKEN";
}
mod iam;
pub(crate) mod logs;
pub mod masked_config;
pub mod migrations;
mod ops;
mod pages;
#[cfg(any(feature = "block-llm", feature = "block-tickets"))]
pub(crate) use pages::variables::variables_search_href;
mod settings;
mod sql_code_view;
#[cfg(any(test, feature = "test-support"))]
pub mod sql_explorer_proof;
mod users;

pub(crate) use iam::{PERMISSIONS_TABLE, ROLES_TABLE};
pub(crate) use logs::{AUDIT_LOGS_TABLE, STORAGE_ACCESS_LOGS_TABLE};

/// Registered name of the admin block.
///
/// Mirror of [`crate::blocks::auth::AUTH_BLOCK_ID`] for callers that need to
/// reference the admin block by name without hardcoding the string (e.g.
/// `impresspress-cloudflare` initialises the admin block first so its migrations
/// have run before the runner seeds `auto_generate` secrets).
pub const ADMIN_BLOCK_ID: &str = "impresspress/admin";

use std::sync::{Arc, RwLock};

use wafer_run::{
    context::Context, BlockInfo, HttpMethod, InputStream, InstanceMode, Message, OutputStream,
};

use crate::{
    endpoint_match::{self, request_schema_of, response_schema_of, EndpointRoute},
    features::BlockSettings,
    http::{err_bad_request, ok_json},
    platform_state::{
        applied_migrations, block_settings, request_logs, user_roles, variables, wrap_grants,
    },
};

/// Path-parameter schema for the `/iam/roles/{id}` routes.
///
/// Hand-written rather than derived: the handlers read the id through
/// `msg.var("id")` as the table bound it, so a struct declared only to feed
/// `.path_params::<T>()` would have no runtime user — the same reasoning
/// `tickets` records.
fn role_id_path_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["id"],
        "properties": {
            "id": {
                "type": "string",
                "description": "Role id, as returned by the list endpoint (not the role name)."
            }
        }
    })
}

/// Handler for one row of [`ROUTES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    // ── JSON API, `/b/admin/api/...` ──
    ListUsersApi,
    GetUserApi,
    UpdateUserApi,
    DeleteUserApi,
    DatabaseInfoApi,
    DatabaseTablesApi,
    DatabaseColumnsApi,
    DatabaseQueryApi,
    ListRolesApi,
    CreateRoleApi,
    UpdateRoleApi,
    DeleteRoleApi,
    ListPermissionsApi,
    CreatePermissionApi,
    DeletePermissionApi,
    ListUserRolesApi,
    AssignRoleApi,
    RemoveRoleApi,
    AuditLogsApi,
    ListSettingsApi,
    ListSettingsFullApi,
    GetSettingApi,
    SetSettingApi,
    CreateSettingApi,
    DeleteSettingApi,
    ResetSettingToEnvironmentApi,
    ExtensionsApi,
    // ── Consolidated settings pages, `/b/admin/settings/...` ──
    SettingsRedirect,
    SettingsEmailPage,
    SettingsAuthenticationPage,
    SaveAuthenticationSettings,
    SettingsBrandingPage,
    SaveBrandingSettings,
    /// The products settings page's save: it shows shared keys, so it saves
    /// through this block (see `pages::products_settings`).
    #[cfg(feature = "block-products")]
    SaveProductsSettings,
    /// The legal pages settings page's save (see `pages::legal_settings`).
    #[cfg(feature = "block-legalpages")]
    SaveLegalSettings,
    SettingsNetworkPage,
    SettingsVariablesPage,
    SettingsPermissionsPage,
    // ── htmx mutations and fragments, `/b/admin/...` ──
    UserDisable,
    UserEnable,
    UserDelete,
    CreateRole,
    DeleteRole,
    RevokeApiKey,
    BlockDetail,
    BlockToggle,
    CreateVariable,
    EditVariableForm,
    UpdateVariable,
    DeleteVariable,
    ResetVariableToEnvironment,
    ResetVariablesPinnedAtUpgrade,
    NetworkInboundDetail,
    CreateWrapGrant,
    DeleteWrapGrant,
    SaveEmailSettings,
    DatabaseQuery,
    // ── SSR pages, `/b/admin/...` ──
    Dashboard,
    UsersPage,
    StorageRedirect,
    BlocksPage,
    DatabasePage,
    LogsPage,
    EmailRedirect,
    NetworkRedirect,
    VariablesRedirect,
    PermissionsRedirect,
    GrantsRedirect,
}

/// The block's HTTP surface: what `handle()` dispatches on and what
/// `info().endpoints` is generated from. Wire paths; `{id}`, `{key}` and
/// `{name}` are bound into `req.param.*` for the handlers' `msg.var` readers.
///
/// Every row is `admin`. That restates, rather than decides, the level the
/// central router already enforces: `routing.rs` gates the whole `/b/admin/`
/// prefix at `RouteAccess::Admin`, and
/// `route_to_block` applies the stricter of the prefix tier and the declared
/// level, so no path under this prefix has ever been reachable without the
/// `admin` role. No handler re-checks `is_admin`; the block relies on the
/// router, as it always has.
///
/// The four JSON reads with an `agent_tool` and the three role writes carry
/// schemas derived from [`contracts`]. They are the block's whole agent
/// surface, and reads by policy: a tool's `execute` runs in the visitor's
/// page with their session cookie and full ambient authority, and any text
/// the agent reads can steer it. `no_admin_write_is_an_agent_tool` enforces
/// this. `GET /b/admin/api/extensions` also carries one — it is an SDK call
/// site (`extensions.service.ts`), and an endpoint the SDK reads whose
/// response nothing describes is one the type-freshness gate cannot see
/// drift on. The remaining JSON rows (users, permissions, user-roles,
/// settings) still echo raw rows and are declared without a schema until
/// they are typed; every other row answers an SSR page or fragment.
const ROUTES: &[EndpointRoute<Route>] = &[
    // ── JSON API ──
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/api/users", Route::ListUsersApi)
        .summary("List users API")
        .query_params(request_schema_of::<contracts::AdminUserListQuery>)
        .output(response_schema_of::<contracts::AdminUserListResponse>)
        .agent_tool(
            "list_users",
            "List this site's user accounts — email, roles, \
             verification and disabled state — one page at a \
             time. Use it to answer questions about who has an \
             account or who holds a role. Read-only: it cannot \
             create, change or remove a user.",
        ),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/users/{id}",
        Route::GetUserApi,
    )
    .summary("Get user API"),
    EndpointRoute::admin(
        HttpMethod::Patch,
        "/b/admin/api/users/{id}",
        Route::UpdateUserApi,
    )
    .summary("Update user API"),
    EndpointRoute::admin(
        HttpMethod::Delete,
        "/b/admin/api/users/{id}",
        Route::DeleteUserApi,
    )
    .summary("Delete user API"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/database/info",
        Route::DatabaseInfoApi,
    )
    .summary("Database info API"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/database/tables",
        Route::DatabaseTablesApi,
    )
    .summary("List tables API"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/database/tables/{name}/columns",
        Route::DatabaseColumnsApi,
    )
    .summary("Table columns API"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/api/database/query",
        Route::DatabaseQueryApi,
    )
    .summary("Run read-only SQL API")
    .input(request_schema_of::<contracts::AdminSqlQueryRequest>)
    .output(response_schema_of::<contracts::AdminSqlQueryResponse>),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/iam/roles",
        Route::ListRolesApi,
    )
    .summary("List roles API")
    .output(response_schema_of::<contracts::AdminRoleListResponse>)
    .agent_tool(
        "list_roles",
        "List the roles defined for this site and what each \
             one grants. Call it before answering what a role \
             permits, rather than assuming from its name. \
             Read-only: it cannot create or change a role.",
    ),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/api/iam/roles",
        Route::CreateRoleApi,
    )
    .summary("Create role API")
    .input(request_schema_of::<contracts::CreateRoleRequest>)
    .output(response_schema_of::<contracts::AdminRoleView>),
    // Matched on the `update` action, which both PUT and PATCH map to;
    // PATCH is what the SDK sends and what is declared.
    EndpointRoute::admin(
        HttpMethod::Patch,
        "/b/admin/api/iam/roles/{id}",
        Route::UpdateRoleApi,
    )
    .summary("Update role API")
    .path_params(role_id_path_schema)
    .input(request_schema_of::<contracts::UpdateRoleRequest>)
    .output(response_schema_of::<contracts::AdminRoleUpdateResponse>),
    EndpointRoute::admin(
        HttpMethod::Delete,
        "/b/admin/api/iam/roles/{id}",
        Route::DeleteRoleApi,
    )
    .summary("Delete role API")
    .path_params(role_id_path_schema)
    .output(response_schema_of::<contracts::AdminRoleDeleteResponse>),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/iam/permissions",
        Route::ListPermissionsApi,
    )
    .summary("List permissions API"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/api/iam/permissions",
        Route::CreatePermissionApi,
    )
    .summary("Create permission API"),
    EndpointRoute::admin(
        HttpMethod::Delete,
        "/b/admin/api/iam/permissions/{id}",
        Route::DeletePermissionApi,
    )
    .summary("Delete permission API"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/iam/user-roles",
        Route::ListUserRolesApi,
    )
    .summary("List user-role assignments API"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/api/iam/user-roles",
        Route::AssignRoleApi,
    )
    .summary("Assign role API"),
    EndpointRoute::admin(
        HttpMethod::Delete,
        "/b/admin/api/iam/user-roles/{id}",
        Route::RemoveRoleApi,
    )
    .summary("Remove role assignment API"),
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/api/logs", Route::AuditLogsApi)
        .summary("Audit logs API")
        .query_params(request_schema_of::<contracts::AdminAuditLogListQuery>)
        .output(response_schema_of::<contracts::AdminAuditLogListResponse>)
        .agent_tool(
            "list_audit_log",
            "List recorded admin actions, newest first: which \
             admin changed which user, role or setting, when, \
             and from which client IP. Use it to answer what \
             changed on this site and who changed it. Read-only: \
             it cannot alter or remove an entry.",
        ),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/settings",
        Route::ListSettingsApi,
    )
    .summary("List variables API")
    .output(response_schema_of::<contracts::AdminSettingsResponse>)
    .agent_tool(
        "get_site_settings",
        "Read this site's configuration variables as a list of \
             entries, each with its key, its value, and whether \
             that value is masked. A variable is masked when it \
             carries the sensitive flag or its key ends in \
             `_SECRET` or `_KEY`; a masked value reads \
             `********`, or empty when none is stored, and \
             is never the real one. Treat an \
             unmasked value as readable configuration, not as \
             proof it holds no secret. Read-only: it cannot \
             change a setting.",
    ),
    // Listed before `{key}`: dispatch takes the first matching row.
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/settings/all",
        Route::ListSettingsFullApi,
    )
    .summary("List variables with metadata API"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/settings/{key}",
        Route::GetSettingApi,
    )
    .summary("Get variable API"),
    EndpointRoute::admin(
        HttpMethod::Patch,
        "/b/admin/api/settings/{key}",
        Route::SetSettingApi,
    )
    .summary("Set variable API"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/api/settings",
        Route::CreateSettingApi,
    )
    .summary("Create variable API"),
    EndpointRoute::admin(
        HttpMethod::Delete,
        "/b/admin/api/settings/{key}",
        Route::DeleteSettingApi,
    )
    .summary("Delete variable API"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/api/settings/{key}/reset-to-environment",
        Route::ResetSettingToEnvironmentApi,
    )
    .summary("Hand a variable back to the process environment"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/api/extensions",
        Route::ExtensionsApi,
    )
    .summary("List registered blocks API")
    .output(response_schema_of::<Vec<contracts::AdminExtensionView>>),
    // ── Consolidated settings pages ──
    // The bare `/b/admin/settings` reaches this row through the matcher's
    // trailing-slash retry; `/b/admin/settings/email` does not, because the
    // literal empty final segment does not match `email`.
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/settings/",
        Route::SettingsRedirect,
    )
    .summary("Settings (redirects to the email tab)"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/settings/email",
        Route::SettingsEmailPage,
    )
    .summary("Email settings tab"),
    // Settings pages that show `WAFER_RUN_SHARED__*` keys save through this
    // block: WRAP lets only the admin block write them. Each page's form
    // posts to its own path.
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/settings/authentication",
        Route::SettingsAuthenticationPage,
    )
    .summary("Authentication settings tab"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/settings/authentication",
        Route::SaveAuthenticationSettings,
    )
    .summary("Save authentication settings"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/settings/branding",
        Route::SettingsBrandingPage,
    )
    .summary("Branding settings tab"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/settings/branding",
        Route::SaveBrandingSettings,
    )
    .summary("Save branding settings"),
    #[cfg(feature = "block-products")]
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/settings/products",
        Route::SaveProductsSettings,
    )
    .summary("Save products settings"),
    #[cfg(feature = "block-legalpages")]
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/settings/legal",
        Route::SaveLegalSettings,
    )
    .summary("Save legal pages settings"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/settings/network",
        Route::SettingsNetworkPage,
    )
    .summary("Network settings tab"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/settings/variables",
        Route::SettingsVariablesPage,
    )
    .summary("Variables settings tab"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/settings/permissions",
        Route::SettingsPermissionsPage,
    )
    .summary("Permissions settings tab"),
    // ── htmx mutations and fragments ──
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/users/{id}/disable",
        Route::UserDisable,
    )
    .summary("Disable user"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/users/{id}/enable",
        Route::UserEnable,
    )
    .summary("Enable user"),
    EndpointRoute::admin(HttpMethod::Delete, "/b/admin/users/{id}", Route::UserDelete)
        .summary("Delete user"),
    EndpointRoute::admin(HttpMethod::Post, "/b/admin/iam/roles", Route::CreateRole)
        .summary("Create role (form)"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/api-keys/{id}/revoke",
        Route::RevokeApiKey,
    )
    .summary("Revoke API key"),
    EndpointRoute::admin(
        HttpMethod::Delete,
        "/b/admin/iam/roles/{id}",
        Route::DeleteRole,
    )
    .summary("Delete role (form)"),
    // `{name}` is the `--`-encoded block name (`impresspress--files`), see
    // `pages::blocks::encode_block_name`.
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/blocks/{name}/detail",
        Route::BlockDetail,
    )
    .summary("Block detail fragment"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/blocks/{name}/toggle",
        Route::BlockToggle,
    )
    .summary("Toggle block"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/variables",
        Route::CreateVariable,
    )
    .summary("Create variable (form)"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/variables/{key}/edit",
        Route::EditVariableForm,
    )
    .summary("Edit variable form"),
    // The edit form sends PUT; both PUT and PATCH map to the `update`
    // action the matcher compares.
    EndpointRoute::admin(
        HttpMethod::Patch,
        "/b/admin/variables/{key}",
        Route::UpdateVariable,
    )
    .summary("Update variable (form)"),
    EndpointRoute::admin(
        HttpMethod::Delete,
        "/b/admin/variables/{key}",
        Route::DeleteVariable,
    )
    .summary("Delete variable (row control)"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/variables/{key}/reset-to-environment",
        Route::ResetVariableToEnvironment,
    )
    .summary("Reset variable to environment (row control)"),
    // A literal where the rows above carry `{key}`, and unambiguous against
    // them: the only other `POST` under `/b/admin/variables/` is
    // `{key}/reset-to-environment`, which has one more segment, and the two
    // rows of this shape — `PATCH` and `DELETE /b/admin/variables/{key}` — are
    // bound to `update` and `delete`, neither to `create`. So no template with
    // a `{key}` here can match this path.
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/variables/reset-pinned-at-upgrade",
        Route::ResetVariablesPinnedAtUpgrade,
    )
    .summary("Reset every key pinned at upgrade to environment"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/network/detail/inbound",
        Route::NetworkInboundDetail,
    )
    .summary("Inbound request detail fragment"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/grants/rules",
        Route::CreateWrapGrant,
    )
    .summary("Create WRAP grant"),
    EndpointRoute::admin(
        HttpMethod::Delete,
        "/b/admin/grants/rules/{id}",
        Route::DeleteWrapGrant,
    )
    .summary("Delete WRAP grant"),
    EndpointRoute::admin(HttpMethod::Post, "/b/admin/email", Route::SaveEmailSettings)
        .summary("Save email settings"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/admin/database/query",
        Route::DatabaseQuery,
    )
    .summary("Run read-only SQL (SSR)"),
    // ── SSR pages ──
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/", Route::Dashboard).summary("Dashboard"),
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/users", Route::UsersPage)
        .summary("User management"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/variables",
        Route::VariablesRedirect,
    )
    .summary("Config management"),
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/blocks", Route::BlocksPage)
        .summary("Block management"),
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/network", Route::NetworkRedirect)
        .summary("Network monitoring"),
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/storage", Route::StorageRedirect)
        .summary("Storage access logs (redirects to the Logs page's tab)"),
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/logs", Route::LogsPage)
        .summary("System and audit logs"),
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/email", Route::EmailRedirect)
        .summary("Email settings"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/admin/permissions",
        Route::PermissionsRedirect,
    )
    .summary("Permissions management"),
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/grants", Route::GrantsRedirect)
        .summary("WRAP grants (redirects to the Permissions settings tab)"),
    EndpointRoute::admin(HttpMethod::Get, "/b/admin/database", Route::DatabasePage)
        .summary("Database admin page"),
];

crate::impresspress_feature_block! {
    /// Admin panel: users, database, IAM, logs, settings (`impresspress/admin`).
    pub struct AdminBlock;
    fields: { block_settings_handle: Arc<RwLock<BlockSettings>> },
    name: "impresspress/admin",
    info: |_this| {
        use wafer_run::CollectionSchema;

        BlockInfo::new("impresspress/admin", "0.0.1", "http-handler@v1", "Admin panel: users, database, IAM, logs, settings")
            .instance_mode(InstanceMode::Singleton)
            .requires(vec![
                "wafer-run/database".into(),
                "wafer-run/config".into(),
                "wafer-run/crypto".into(),
            ])
            // Advisory table list — admin "Database tables" discovery + the
            // WRAP grant-UI read only `CollectionSchema::name`. The schema
            // itself (columns, indexes, FKs) lives solely in the block's
            // hand-authored `migrations/*.sqlite.sql` files (the single
            // source for both runtime `migrations::apply()` and the
            // Cloudflare D1 build).
            .collections(vec![
                CollectionSchema::new(ROLES_TABLE),
                CollectionSchema::new(PERMISSIONS_TABLE),
                CollectionSchema::new(user_roles::TABLE),
                CollectionSchema::new(variables::TABLE),
                CollectionSchema::new(AUDIT_LOGS_TABLE),
                CollectionSchema::new(request_logs::TABLE),
                CollectionSchema::new(STORAGE_ACCESS_LOGS_TABLE),
                CollectionSchema::new(block_settings::TABLE),
                CollectionSchema::new(applied_migrations::TABLE),
                CollectionSchema::new(wrap_grants::TABLE),
            ])
            .grants(vec![
                // Read and append, for both auth blocks, and nothing else.
                //
                // Read: they read an account's role grants (`require_role`, a
                // token mint). auth-ui's signup/login/refresh/OAuth-callback
                // handlers call the shared `TokenGrant::resolve` helper
                // directly (not via the framework `wafer-run/auth` service),
                // so WRAP authorizes on their own node_id
                // ("impresspress/auth-ui"); without the read every sign-in in
                // the native server hits PermissionDenied on user_roles
                // (surfaced as a real error by SB-3).
                //
                // Append: an account is created holding its first grant, in
                // the account's own batch (`repo::users::insert_with_ops`) —
                // `user` at signup (auth-ui, password and OAuth), `admin` for
                // a bootstrapped admin (auth's `Init`, auth-ui's token
                // redemption). An append-only insert cannot pick the row's
                // id or timestamps, and they may not update, delete or
                // re-point a grant: every change to an existing account's
                // roles is admin's IAM endpoints', running as this block.
                wafer_run::ResourceGrant::read(super::auth::AUTH_BLOCK_ID, user_roles::TABLE),
                wafer_run::ResourceGrant::append(super::auth::AUTH_BLOCK_ID, user_roles::TABLE),
                wafer_run::ResourceGrant::read(super::auth_ui::AUTH_UI_BLOCK_ID, user_roles::TABLE),
                wafer_run::ResourceGrant::append(
                    super::auth_ui::AUTH_UI_BLOCK_ID,
                    user_roles::TABLE,
                ),
                // The pipeline router authenticates an API key by reading its
                // user's roles (`blocks::auth::authenticate_api_key`), in the
                // router's own context, on every request that carries one.
                wafer_run::ResourceGrant::read(
                    crate::blocks::router::ROUTER_BLOCK_ID,
                    user_roles::TABLE,
                ),
                // Every block may upsert its own migration state into block_settings.
                wafer_run::ResourceGrant::read_write("*", block_settings::TABLE),
                // Every block's migration runner reads its own rows of the
                // ledger. Nothing writes it through a grant: a row is written
                // only inside its migration file's transaction, on the
                // `__ddl__` channel that file runs on
                // (`platform_state::applied_migrations`).
                wafer_run::ResourceGrant::read("*", applied_migrations::TABLE),
                // Infrastructure logging: storage wrapper + pipeline write logs
                wafer_run::ResourceGrant::read_write("*", STORAGE_ACCESS_LOGS_TABLE),
                wafer_run::ResourceGrant::read_write("*", request_logs::TABLE),
                // The admin audit trail is one table, so an admin mutation
                // served by another block writes its row here rather than
                // into a second log nobody reads. `logs::audit_log` runs
                // under the CALLING block's WRAP identity, so each such block
                // is named. The four below reach it through
                // `ui::settings_form::save_settings`, which audits the
                // settings page it served; userportal also audits its portal
                // buttons. Named rather than `"*"`: the two wildcard grants
                // above are for logs every block writes by construction,
                // where this list is the set of admin surfaces that happen
                // not to live in the admin block.
                //
                // Append-only: each grantee may insert audit rows and do
                // nothing else to the table — not read, update, delete,
                // upsert, reshape it, or pick a row's `id`, `created_at` or
                // `updated_at` (the database assigns those, so an entry
                // cannot be forged over another or back-dated). The
                // database handler classifies every op
                // (`wafer_block::wrap::DATABASE_OP_ACCESS`) and admits only
                // `database.create` / `create_many` / a batch of `Create`s
                // under an append grant. Their only access is
                // `logs::audit_log` → `db::create`. The grant is still
                // block-scoped, not route-scoped: it covers every code path
                // in that block, not just the settings-save and portal-button
                // handlers that need it.
                //
                // `ResourceGrant::append` is typed `Db` by construction — an
                // append grant of any other type is refused at registration.
                wafer_run::ResourceGrant::append("impresspress/userportal", AUDIT_LOGS_TABLE),
                wafer_run::ResourceGrant::append("impresspress/products", AUDIT_LOGS_TABLE),
                wafer_run::ResourceGrant::append("impresspress/legalpages", AUDIT_LOGS_TABLE),
                wafer_run::ResourceGrant::append(
                    super::auth_ui::AUTH_UI_BLOCK_ID,
                    AUDIT_LOGS_TABLE,
                ),
                // Default: allow all blocks to make outbound network requests.
                // Remove this grant via the admin UI to restrict network access.
                wafer_run::ResourceGrant::read("*", "*")
                    .typed(wafer_run::ResourceType::Network),
                // Default: allow all blocks to perform any crypto operation
                // (hash/compare_hash/sign/verify/random_bytes). The runtime
                // already isolates JWT signing keys per caller via HKDF
                // (SEC-016), so this wildcard does not let a block forge
                // another block's tokens. Tighten via the admin UI (e.g.
                // restrict sign/verify to specific blocks) if a deployment
                // wants per-op control.
                wafer_run::ResourceGrant::read_write("*", "*")
                    .typed(wafer_run::ResourceType::Crypto),
                // Wave 26 (c18) made Storage WRAP namespace-aware: every
                // block self-admits its own `{org}/{block}/*` namespace
                // via Rule 3 without any grant. The previous
                // `read_write("impresspress/files", "*")` grant the admin
                // block used to declare on behalf of the files block was
                // removed because the files block now reaches its own
                // storage namespace under the new self-admit rule.
                // Cross-block Storage grants are declared by the owning
                // block, the same way Db grants are.
            ])
            .category(wafer_run::BlockCategory::Feature)
            .description("Administration panel for managing users, roles, variables, blocks, and logs. Provides SSR dashboard with stats, user management with role assignment, IAM (roles and API keys), environment variables editor, block management with feature toggles, and system/audit log viewer.")
            .endpoints(endpoint_match::declare(ROUTES))
    },
    handle: |this, ctx, mut msg, input| {
        // A block reading its own settings, masked (`masked_config`): a call
        // from another block, never a routed request.
        if msg.kind == masked_config::KIND {
            return masked_config::answer(ctx).await;
        }
        // Auth is enforced centrally by `route_to_block` from the `Admin`
        // prefix tier and each row's declared level (both `Admin`). The
        // matcher binds `{id}`, `{key}` and `{name}` into `req.param.*` for
        // the handlers' `msg.var` readers; nothing else in this block reads
        // a path.
        let route = match endpoint_match::resolve(ctx, &mut msg, ROUTES).await {
            Ok(route) => route,
            Err(not_found) => return not_found,
        };
        match route {
            // ── JSON API ──
            Route::ListUsersApi => users::handle_list(ctx, &msg).await,
            Route::GetUserApi => users::handle_get(ctx, &msg).await,
            Route::UpdateUserApi => users::handle_update(ctx, &msg, input).await,
            Route::DeleteUserApi => users::handle_delete(ctx, &msg).await,
            Route::DatabaseInfoApi => database::handle_info(ctx).await,
            Route::DatabaseTablesApi => database::handle_tables(ctx).await,
            Route::DatabaseColumnsApi => database::handle_columns(ctx, &msg).await,
            Route::DatabaseQueryApi => database::handle_query(ctx, input).await,
            Route::ListRolesApi => iam::handle_list_roles(ctx).await,
            Route::CreateRoleApi => iam::handle_create_role(ctx, &msg, input).await,
            Route::UpdateRoleApi => iam::handle_update_role(ctx, &msg, input).await,
            Route::DeleteRoleApi => iam::handle_delete_role(ctx, &msg).await,
            Route::ListPermissionsApi => iam::handle_list_permissions(ctx).await,
            Route::CreatePermissionApi => iam::handle_create_permission(ctx, &msg, input).await,
            Route::DeletePermissionApi => iam::handle_delete_permission(ctx, &msg).await,
            Route::ListUserRolesApi => iam::handle_list_user_roles(ctx, &msg).await,
            Route::AssignRoleApi => iam::handle_assign_role(ctx, &msg, input).await,
            Route::RemoveRoleApi => iam::handle_remove_role(ctx, &msg).await,
            Route::AuditLogsApi => logs::handle_list(ctx, &msg).await,
            Route::ListSettingsApi => settings::handle_list(ctx).await,
            Route::ListSettingsFullApi => settings::handle_list_full(ctx).await,
            Route::GetSettingApi => settings::handle_get(ctx, &msg).await,
            Route::SetSettingApi => settings::handle_set(ctx, &msg, input).await,
            Route::CreateSettingApi => settings::handle_create(ctx, &msg, input).await,
            Route::DeleteSettingApi => settings::handle_delete(ctx, &msg).await,
            Route::ResetSettingToEnvironmentApi => {
                settings::handle_reset_to_environment(ctx, &msg).await
            }
            Route::ExtensionsApi => handle_extensions(ctx, &this.block_settings_handle),

            // ── Consolidated settings pages ──
            Route::SettingsRedirect => redirect_308("/b/admin/settings/email"),
            Route::SettingsEmailPage => pages::settings_page(ctx, &msg, "email").await,
            Route::SettingsAuthenticationPage => {
                pages::settings_page(ctx, &msg, "authentication").await
            }
            Route::SaveAuthenticationSettings => {
                pages::handle_save_authentication_settings(ctx, &msg, input).await
            }
            Route::SettingsBrandingPage => pages::settings_page(ctx, &msg, "branding").await,
            Route::SaveBrandingSettings => {
                pages::handle_save_branding_settings(ctx, &msg, input).await
            }
            #[cfg(feature = "block-products")]
            Route::SaveProductsSettings => {
                pages::handle_save_products_settings(ctx, &msg, input).await
            }
            #[cfg(feature = "block-legalpages")]
            Route::SaveLegalSettings => pages::handle_save_legal_settings(ctx, &msg, input).await,
            Route::SettingsNetworkPage => pages::settings_page(ctx, &msg, "network").await,
            Route::SettingsVariablesPage => pages::settings_page(ctx, &msg, "variables").await,
            Route::SettingsPermissionsPage => {
                pages::settings_page(ctx, &msg, "permissions").await
            }

            // ── htmx mutations and fragments ──
            Route::UserDisable => pages::handle_user_disable(ctx, &msg).await,
            Route::UserEnable => pages::handle_user_enable(ctx, &msg).await,
            Route::UserDelete => pages::handle_user_delete(ctx, &msg).await,
            Route::CreateRole => pages::handle_create_role(ctx, &msg, input).await,
            Route::DeleteRole => pages::handle_delete_role(ctx, &msg).await,
            Route::RevokeApiKey => pages::handle_revoke_api_key(ctx, &msg).await,
            Route::BlockDetail => pages::handle_block_detail(ctx, &msg).await,
            Route::BlockToggle => {
                pages::handle_toggle_feature(ctx, &msg, &this.block_settings_handle).await
            }
            Route::CreateVariable => pages::handle_create_variable(ctx, &msg, input).await,
            Route::EditVariableForm => pages::handle_edit_variable_form(ctx, &msg).await,
            Route::UpdateVariable => pages::handle_update_variable(ctx, &msg, input).await,
            Route::DeleteVariable => pages::handle_delete_variable(ctx, &msg).await,
            Route::ResetVariableToEnvironment => {
                pages::handle_reset_variable_to_environment(ctx, &msg).await
            }
            Route::ResetVariablesPinnedAtUpgrade => {
                pages::handle_reset_variables_pinned_at_upgrade(ctx, &msg).await
            }
            Route::NetworkInboundDetail => pages::network_inbound_detail(ctx, &msg).await,
            Route::CreateWrapGrant => handle_create_wrap_grant(ctx, msg, input).await,
            Route::DeleteWrapGrant => handle_delete_wrap_grant(ctx, msg).await,
            Route::SaveEmailSettings => pages::handle_save_email_settings(ctx, &msg, input).await,
            Route::DatabaseQuery => pages::handle_database_query(ctx, &msg, input).await,

            // ── SSR pages ──
            Route::Dashboard => pages::dashboard(ctx, &msg).await,
            Route::UsersPage => pages::users_page(ctx, &msg).await,
            Route::StorageRedirect => redirect_308(pages::STORAGE_LOGS_HREF),
            Route::BlocksPage => pages::blocks_page(ctx, &msg).await,
            Route::DatabasePage => pages::database_page(ctx, &msg).await,
            Route::LogsPage => pages::logs_page(ctx, &msg).await,
            Route::EmailRedirect => redirect_308("/b/admin/settings/email"),
            Route::NetworkRedirect => redirect_308("/b/admin/settings/network"),
            Route::VariablesRedirect => redirect_308("/b/admin/settings/variables"),
            Route::PermissionsRedirect => {
                // Carry ?tab= as ?subtab= to preserve deep-links.
                let old_tab = msg.query("tab");
                if old_tab.is_empty() {
                    redirect_308("/b/admin/settings/permissions")
                } else {
                    // Encoded: the value is the decoded query, and a
                    // `Location` header carries ASCII only.
                    redirect_308(&format!(
                        "/b/admin/settings/permissions?subtab={}",
                        crate::util::urlencode(old_tab)
                    ))
                }
            }
            Route::GrantsRedirect => redirect_308("/b/admin/settings/permissions"),
        }
    },
    lifecycle: |_this, ctx, event| {
        // Migration 010 seeds the two system roles once per database, so
        // Init reads nothing from the roles table.
        let outcome = crate::migration_helper::lifecycle_init(
            ctx,
            &event,
            &migrations::MIGRATIONS)
        .await?;
        // Seed the shared variables after the schema is in place, on a
        // provisioning build or when admin's own migrations ran now — never
        // on every Cloudflare cold isolate. A failed seed fails Init, so the
        // funnel's policy decides: a Cloudflare deploy fails before
        // promotion, a native server refuses to start, a browser logs.
        if let Some(outcome) = outcome {
            if crate::migration_helper::provisions(ctx, outcome) {
                settings::seed_defaults(ctx).await?;
            }
        }
        Ok(())
    },
}

/// `GET /b/admin/api/extensions`: every registered block, as the SDK's
/// extensions service lists them.
///
/// `enabled` comes from the boot block-settings snapshot, the same source
/// `routing::route_to_block`'s feature gate reads, so this listing and the
/// router agree about which blocks will actually serve. It was a hardcoded
/// `true` before, which advertised `impresspress/tickets` — shipped
/// `default_enabled(false)` — as enabled on every default install while the
/// router 404'd all of its routes.
fn handle_extensions(ctx: &dyn Context, features: &Arc<RwLock<BlockSettings>>) -> OutputStream {
    // Straight off the router's own handle — this block holds the same `Arc`
    // the router gates on, so no snapshot, no request meta and no read stand
    // between this answer and the one the router will give. Other blocks need
    // `routing::gate_from_request` precisely because they cannot reach this.
    let features = features
        .read()
        .map(|settings| settings.clone())
        .unwrap_or_default();
    let registered = ctx.registered_blocks();
    let blocks: Vec<contracts::AdminExtensionView> = registered
        .iter()
        .map(|b| contracts::AdminExtensionView {
            name: b.name.clone(),
            version: b.version.clone(),
            interface: b.interface.clone(),
            summary: b.summary.clone(),
            // Through `feature_gate_name` so this answers the question the
            // router answers: it gates on `route.block`, which for the
            // inspector is `impresspress/inspector` even though its
            // `BlockInfo` is named `wafer-run/inspector`.
            //
            // It does NOT make an admin toggle for the inspector work: every
            // writer keys rows by `BlockInfo::name` (`set_enabled` from the
            // blocks page, `block_enabled_defaults` from the seed), so a row
            // would be keyed `wafer-run/inspector` and this read would miss
            // it. Moot in practice — `can_disable` defaults to false and the
            // inspector never declares otherwise, so it is seeded no row and
            // rendered no toggle.
            enabled: crate::features::is_enabled(
                &features,
                registered,
                crate::routing::feature_gate_name(&b.name),
            ),
        })
        .collect();
    ok_json(&blocks)
}

impl AdminBlock {
    /// Construct an admin block wired to the runtime's LIVE enablement
    /// snapshot — the same `Arc<RwLock<BlockSettings>>` the builder hands the
    /// router as its `Arc<dyn FeatureConfig>` (`builder::registration`), and
    /// which `routing::route_to_block` reads on every request.
    ///
    /// This is what makes a block toggle take effect without a restart. The
    /// macro-generated [`Self::new`] leaves the field at `Default`, i.e. a
    /// private snapshot nothing else reads: correct for the declarative
    /// `info()` callers (grant and endpoint assertions, `all_block_infos`),
    /// and inert for the toggle. Production therefore constructs it with this,
    /// in [`crate::blocks::application_blocks`], from the runtime's handle
    /// (`ApplicationBlockArgs::block_settings`); the test
    /// `the_registered_admin_toggles_the_handle_it_was_given` pins that the
    /// block that table registers is wired to that handle, so an unwired
    /// instance cannot reach a runtime by accident.
    pub fn with_block_settings(block_settings_handle: Arc<RwLock<BlockSettings>>) -> Self {
        Self {
            block_settings_handle,
        }
    }
}

// ---------------------------------------------------------------------------
// Redirect helper
// ---------------------------------------------------------------------------

/// Build a 308 Permanent Redirect to `target`. Preserves method + body
/// per RFC 7538, so POST/PUT htmx requests redirect correctly.
fn redirect_308(target: &str) -> OutputStream {
    crate::http::ResponseBuilder::new()
        .status(308)
        .set_header("Location", target)
        .body(Vec::new(), "text/plain")
}

// ---------------------------------------------------------------------------
// WRAP grant handlers
// ---------------------------------------------------------------------------

use crate::{blocks::crud, util::parse_form_body};

async fn handle_create_wrap_grant(
    ctx: &dyn Context,
    mut msg: Message,
    input: InputStream,
) -> OutputStream {
    let raw = match input.collect_to_bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return OutputStream::error(e),
    };
    let form = parse_form_body(&raw);
    let grantee = form.get("grantee").cloned().unwrap_or_default();
    let resource = form.get("resource").cloned().unwrap_or_default();
    // The form offers read-only and read-write; an append-only grant is
    // declared in code (`ResourceGrant::append`).
    let write = if crate::config_vars::form_bool(&form, "write") {
        wafer_block::GrantWrite::Full
    } else {
        wafer_block::GrantWrite::None
    };
    let resource_type = form.get("resource_type").cloned().unwrap_or_default();
    let description = form.get("description").cloned().unwrap_or_default();

    if grantee.is_empty() || resource.is_empty() {
        return err_bad_request("Grantee and resource are required");
    }

    // Persist first; only render the (now-updated) page and write the audit
    // event after a confirmed successful write. Previously `let _ =
    // db::create(..)` discarded the result, so a failed insert still
    // re-rendered the permissions page as if the grant had been added.
    let record = match wrap_grants::create(
        ctx,
        wrap_grants::NewWrapGrant {
            grantee,
            resource,
            write,
            resource_type,
            description,
        },
    )
    .await
    {
        Ok(record) => record,
        Err(e) => return crud::db_error_internal(e, "Database error"),
    };

    logs::audit_log(
        ctx,
        msg.user_id(),
        "wrap_grant.create",
        &format!("wrap_grants/{}", record.id),
        msg.remote_addr(),
    )
    .await;

    msg.set_meta("req.query.subtab", "database");
    pages::permissions_page(ctx, &msg).await
}

/// `DELETE /b/admin/grants/rules/{id}`. `{id}` is read only as the route
/// table bound it.
async fn handle_delete_wrap_grant(ctx: &dyn Context, mut msg: Message) -> OutputStream {
    let grant_id = match crud::path_id(&msg, "Grant") {
        Ok(value) => value.to_string(),
        Err(response) => return response,
    };
    let grant_id = grant_id.as_str();

    // Persist first; only render the page and write the audit event after a
    // confirmed successful delete. Previously `let _ = db::delete(..)`
    // discarded the result, so deleting an already-gone (or unwritable)
    // grant still re-rendered the page as a success.
    match wrap_grants::delete(ctx, grant_id).await {
        Ok(()) => {}
        Err(e) => return crud::db_error(e, "Grant not found", "Database error"),
    }

    logs::audit_log(
        ctx,
        msg.user_id(),
        "wrap_grant.delete",
        &format!("wrap_grants/{grant_id}"),
        msg.remote_addr(),
    )
    .await;

    msg.set_meta("req.query.subtab", "database");
    pages::permissions_page(ctx, &msg).await
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use wafer_block::Block;
    use wafer_run::HttpMethod;

    use super::*;

    /// A mistyped admin URL is the styled 404 page in a browser, inside the
    /// admin shell, and the JSON 404 to an API caller.
    #[tokio::test]
    async fn an_unknown_admin_path_is_the_html_404_page_and_json_for_the_api() {
        let ctx = crate::test_support::TestContext::with_admin()
            .await
            .running_as(ADMIN_BLOCK_ID);
        let page = test_support::browser_request(
            &ctx,
            crate::test_support::admin_msg("retrieve", "/b/admin/nope"),
        )
        .await;
        assert_eq!(page.status, 404);
        let body = String::from_utf8(page.body).unwrap();
        assert!(crate::ui::layout::is_document(&body), "{body}");
        assert!(body.contains(r#"data-nav="admin""#), "{body}");
        assert!(body.contains("Back to the dashboard"), "{body}");
        let api = test_support::browser_request(
            &ctx,
            crate::test_support::admin_msg("retrieve", "/b/admin/api/nope"),
        )
        .await;
        assert_eq!(api.status, 404);
        assert!(!crate::ui::layout::is_document(
            &String::from_utf8(api.body).unwrap()
        ));
    }

    /// `/b/admin/grants` is the Permissions settings tab and
    /// `/b/admin/storage` a tab of the Logs page; both URLs redirect there.
    #[tokio::test]
    async fn grants_and_storage_redirect_to_where_they_live_now() {
        let ctx = crate::test_support::TestContext::with_admin()
            .await
            .running_as(ADMIN_BLOCK_ID);
        for (from, to) in [
            ("/b/admin/grants", "/b/admin/settings/permissions"),
            ("/b/admin/storage", "/b/admin/logs?tab=storage"),
        ] {
            let parts = test_support::browser_request(
                &ctx,
                crate::test_support::admin_msg("retrieve", from),
            )
            .await;
            assert_eq!(parts.status, 308, "{from}");
            let location = parts
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                .map(|(_, v)| v.as_str());
            assert_eq!(location, Some(to), "{from}");
        }
    }

    #[tokio::test]
    async fn redirect_308_sets_location_and_status() {
        let out = redirect_308("/b/admin/settings/email");
        let buf = out.collect_buffered().await.unwrap();
        let status = buf
            .meta
            .iter()
            .find(|e| e.key == "resp.status")
            .map(|e| e.value.as_str())
            .unwrap_or("");
        let location = buf
            .meta
            .iter()
            .find(|e| e.key == "resp.header.Location")
            .map(|e| e.value.as_str())
            .unwrap_or("");
        assert_eq!(status, "308");
        assert_eq!(location, "/b/admin/settings/email");
    }

    /// The legacy permissions URL carries its `?tab=` over as `?subtab=` in a
    /// `Location` header, which the HTTP codec refuses with a 500 when it
    /// holds a character outside ASCII (or a control character). The query
    /// value arrives decoded, so it has to be encoded again on the way out.
    #[tokio::test]
    async fn the_permissions_redirect_encodes_the_tab_it_carries() {
        let ctx = crate::test_support::TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let mut msg = crate::test_support::admin_msg("retrieve", "/b/admin/permissions");
        msg.set_meta("req.query.tab", "r\u{f4}les\r\nX-Injected: 1");
        let out = AdminBlock::new()
            .handle(&ctx, msg, InputStream::empty())
            .await;
        let parts = wafer_block::http_codec::collect_http_response(out).await;
        assert_eq!(
            parts.status,
            308,
            "{:?}",
            String::from_utf8_lossy(&parts.body)
        );
        let location = parts
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("location"))
            .map(|(_, value)| value.as_str())
            .expect("a Location header");
        assert_eq!(
            location,
            "/b/admin/settings/permissions?subtab=r%C3%B4les%0D%0AX-Injected%3A+1"
        );
    }

    /// `enabled` must report the block's actual enablement, not a literal.
    ///
    /// The field shipped hardcoded `true` while `routing::route_to_block`
    /// feature-gates every route on that same enablement and answers
    /// `err_not_found("endpoint not found")` when it is off. So this endpoint
    /// advertised a block as enabled while the router 404'd every one of its
    /// routes — and `impresspress/tickets` ships `default_enabled(false)`,
    /// making that the state of a default install, not a corner case.
    #[tokio::test]
    async fn extensions_reports_a_disabled_block_as_disabled() {
        use crate::test_support::{output_json, TestContext};

        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        ctx.register_block_info(
            "impresspress/tickets",
            // Disableable, as the real tickets block is: a block that cannot
            // be disabled is enabled whatever its row says
            // (`features::is_enabled`).
            wafer_run::BlockInfo::new("impresspress/tickets", "1.0.0", "http.handler", "tickets")
                .can_disable(true),
        );
        // Synthetic on purpose: this entry exists only to pin the
        // "no stored row ⇒ enabled" branch, and naming a real block here
        // would imply something about that block's default state that this
        // test does not mean to assert.
        ctx.register_block_info(
            "example/widget",
            wafer_run::BlockInfo::new("example/widget", "1.0.0", "http.handler", "widget"),
        );
        // Staged in the router's own handle, which is what this endpoint
        // reads: the admin block holds the same `Arc` the router gates on, so
        // no snapshot and no table read stands between the two answers.
        let handle: Arc<RwLock<BlockSettings>> = Arc::new(RwLock::new(BlockSettings::default()));
        handle
            .write()
            .expect("stage the gate")
            .set_block_enabled("impresspress/tickets", false);

        let body = output_json(handle_extensions(&ctx, &handle)).await;
        let by_name: std::collections::HashMap<&str, bool> = body
            .as_array()
            .expect("extensions responds with a JSON array")
            .iter()
            .map(|e| {
                (
                    e["name"].as_str().expect("every entry carries a name"),
                    e["enabled"].as_bool().expect("every entry carries enabled"),
                )
            })
            .collect();

        assert_eq!(
            by_name.get("impresspress/tickets"),
            Some(&false),
            "a disabled block must not be advertised as enabled",
        );
        assert_eq!(
            by_name.get("example/widget"),
            Some(&true),
            "a block with no stored row defaults to enabled",
        );
    }

    /// A toggle must take effect without a restart.
    ///
    /// `routing::route_to_block` gates every route on the router's
    /// `Arc<dyn FeatureConfig>` — the same `Arc<RwLock<BlockSettings>>` the
    /// builder hands it (`builder::registration`) — and reads it on EVERY
    /// request. Nothing connected the admin toggle to that snapshot: the
    /// write landed in the `block_settings` table and stopped there.
    ///
    /// On native that meant the toggle did nothing until the process
    /// restarted, because `NativeBootHooks::seed_after_admin_init` is empty
    /// and nothing else re-reads the table — so the blocks page (which reads
    /// the table) said "disabled" while the router (which reads the snapshot)
    /// kept serving it. Cloudflare hid the defect: a write bumps
    /// `cfg:v1:config_version`, so the writing isolate rebuilds almost at
    /// once and the rest converge on their probe.
    #[tokio::test]
    async fn a_toggle_updates_the_live_enablement_snapshot() {
        use crate::{
            features::FeatureConfig,
            test_support::{admin_msg, TestContext},
        };

        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        // The toggle refuses a name that is neither registered nor stored,
        // and refuses a registered block that cannot be disabled — so the
        // fixture has to look like the real files block.
        ctx.register_block_info(
            "impresspress/files",
            wafer_run::BlockInfo::new("impresspress/files", "1.0.0", "http.handler", "files")
                .can_disable(true),
        );

        let handle: Arc<RwLock<BlockSettings>> = Arc::new(RwLock::new(BlockSettings::default()));
        let block = AdminBlock::with_block_settings(handle.clone());

        assert!(
            handle.is_block_enabled("impresspress/files"),
            "a block with no stored row starts enabled",
        );

        let _ = block
            .handle(
                &ctx,
                admin_msg("create", "/b/admin/blocks/impresspress--files/toggle"),
                InputStream::empty(),
            )
            .await
            .collect_buffered()
            .await
            .expect("a toggle against a healthy database must succeed");

        assert!(
            !handle.is_block_enabled("impresspress/files"),
            "the snapshot the router reads per request must show it disabled",
        );
    }

    /// The admin block production registers — the one
    /// [`crate::blocks::application_blocks`] builds — is wired to the settings
    /// handle its arguments carry: its toggle disables a block in that very
    /// handle, which is the router's. Built with `AdminBlock::new()` there, the
    /// toggle would write a private snapshot and this would fail.
    #[tokio::test]
    async fn the_registered_admin_toggles_the_handle_it_was_given() {
        use crate::{
            features::FeatureConfig,
            test_support::{admin_msg, TestContext},
        };

        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        ctx.register_block_info(
            "impresspress/files",
            wafer_run::BlockInfo::new("impresspress/files", "1.0.0", "http.handler", "files")
                .can_disable(true),
        );

        let handle: Arc<RwLock<BlockSettings>> = Arc::new(RwLock::new(BlockSettings::default()));
        let args = crate::blocks::ApplicationBlockArgs {
            block_settings: handle.clone(),
            ..crate::blocks::ApplicationBlockArgs::declarative()
        };
        let (_, admin) = crate::blocks::application_blocks(&args)
            .into_iter()
            .find(|(name, _)| *name == crate::blocks::admin::ADMIN_BLOCK_ID)
            .expect("admin is an application block");

        let _ = admin
            .handle(
                &ctx,
                admin_msg("create", "/b/admin/blocks/impresspress--files/toggle"),
                InputStream::empty(),
            )
            .await
            .collect_buffered()
            .await
            .expect("a toggle against a healthy database must succeed");

        assert!(
            !handle.is_block_enabled("impresspress/files"),
            "the registered admin block must toggle the handle it was given",
        );
    }

    /// The four admin JSON reads are the block's whole agent surface.
    ///
    /// The design spec scopes admin to read tools: a tool's `execute` runs in
    /// the visitor's page with their session cookie and full ambient
    /// authority, and any text the agent reads — including user-generated
    /// content — can steer it. Reads are recoverable; an agent-invocable
    /// admin write is not, so none exists.
    #[test]
    fn admin_json_reads_are_exposed_as_agent_tools() {
        let info = AdminBlock::default().info();
        let named: std::collections::HashMap<&str, &str> = info
            .endpoints
            .iter()
            .filter_map(|ep| {
                ep.agent_tool
                    .as_ref()
                    .map(|t| (t.name.as_str(), ep.path.as_str()))
            })
            .collect();

        assert_eq!(named.get("list_users"), Some(&"/b/admin/api/users"));
        assert_eq!(named.get("list_roles"), Some(&"/b/admin/api/iam/roles"));
        assert_eq!(
            named.get("get_site_settings"),
            Some(&"/b/admin/api/settings")
        );
        assert_eq!(named.get("list_audit_log"), Some(&"/b/admin/api/logs"));
        assert_eq!(
            named.len(),
            4,
            "admin's agent surface is exactly the four JSON reads: {named:?}"
        );
    }

    /// Every admin tool must be a read. This is the structural half of the
    /// policy above: annotating a future admin write fails here rather than
    /// being caught in review.
    #[test]
    fn no_admin_write_is_an_agent_tool() {
        let info: BlockInfo = AdminBlock::default().info();
        for ep in &info.endpoints {
            if ep.is_agent_tool() {
                assert_eq!(
                    ep.method,
                    HttpMethod::Get,
                    "{} is a {:?} and must not be an agent tool: admin tools \
                     are read-only",
                    ep.path,
                    ep.method
                );
            }
        }
    }
}

/// Regression coverage for the swallowed-failure finding: WRAP grant
/// create/delete must check the persistence result instead of discarding it
/// (`let _ = db::create(..)` / `let _ = db::delete(..)`), and must only
/// write the audit-log row after a confirmed successful write.
#[cfg(test)]
mod wrap_grant_mutation_tests {
    use wafer_run::InputStream;

    use super::{test_support::routed, *};
    use crate::test_support::{admin_msg, audit_count, output_is_error, TestContext};

    #[tokio::test]
    async fn create_wrap_grant_success_persists_and_audits() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let msg = admin_msg("create", "/b/admin/grants/rules");
        let form = "grantee=impresspress%2Ffiles&resource=impresspress__foo__bar&write=on";
        let input = InputStream::from_bytes(form.as_bytes().to_vec());

        let out = handle_create_wrap_grant(&ctx, msg, input).await;
        let _ = out
            .collect_buffered()
            .await
            .expect("a valid grant create must succeed, not error");

        let rows = wrap_grants::list(&ctx).await.expect("list wrap grants");
        assert_eq!(rows.len(), 1, "the grant must have been persisted");
        assert_eq!(rows[0].grantee, "impresspress/files");
        assert_eq!(audit_count(&ctx, "wrap_grant.create").await, 1);
    }

    /// The empty-field guard must reject before ever calling `db::create`, so
    /// it writes no row and no audit event (a real, if minor, instance of the
    /// same "failure must not look like success" contract — the previous
    /// code silently re-rendered the page as if nothing was wrong).
    #[tokio::test]
    async fn create_wrap_grant_rejects_empty_fields_without_persisting() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let msg = admin_msg("create", "/b/admin/grants/rules");
        let input = InputStream::from_bytes(b"grantee=&resource=".to_vec());

        let out = handle_create_wrap_grant(&ctx, msg, input).await;
        assert!(
            output_is_error(out, "InvalidArgument").await,
            "empty grantee/resource must be rejected as a bad request"
        );

        let rows = wrap_grants::list(&ctx).await.expect("list wrap grants");
        assert!(rows.is_empty(), "no grant row must be persisted");
        assert_eq!(audit_count(&ctx, "wrap_grant.create").await, 0);
    }

    /// The core regression: deleting a grant that was never persisted (or is
    /// already gone) must return an error — not silently re-render the
    /// permissions page as if the delete had succeeded — and must not write
    /// a success audit row. Previously `let _ = db::delete(..)` discarded
    /// this `NotFound`.
    #[tokio::test]
    async fn delete_wrap_grant_missing_row_errors_without_audit() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let msg = routed(admin_msg("delete", "/b/admin/grants/rules/does-not-exist"));

        let out = handle_delete_wrap_grant(&ctx, msg).await;
        assert!(
            output_is_error(out, "NotFound").await,
            "deleting a nonexistent grant must surface NotFound, not a fabricated success"
        );
        assert_eq!(audit_count(&ctx, "wrap_grant.delete").await, 0);
    }

    #[tokio::test]
    async fn delete_wrap_grant_success_removes_row_and_audits() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);

        let record = wrap_grants::create(
            &ctx,
            wrap_grants::NewWrapGrant {
                grantee: "impresspress/files".to_string(),
                resource: "some_table".to_string(),
                write: wafer_block::GrantWrite::None,
                resource_type: String::new(),
                description: String::new(),
            },
        )
        .await
        .expect("seed grant row");

        let msg = routed(admin_msg(
            "delete",
            &format!("/b/admin/grants/rules/{}", record.id),
        ));
        let out = handle_delete_wrap_grant(&ctx, msg).await;
        let _ = out
            .collect_buffered()
            .await
            .expect("delete of an existing grant must succeed");

        let rows = wrap_grants::list(&ctx).await.expect("list wrap grants");
        assert!(rows.is_empty(), "the grant row must have been removed");
        assert_eq!(audit_count(&ctx, "wrap_grant.delete").await, 1);
    }
}

/// The storage and cloud-storage JSON APIs used to be reached through this
/// block: `/b/admin/api/storage/...` and `/b/admin/api/cloudstorage/...` had
/// `req.resource` rewritten to a synthetic path and were forwarded to
/// `impresspress/files` via `call_block`. The files block declares them itself
/// now (`/b/storage/admin/api/...`, `/b/cloudstorage/admin/...`), so the old
/// wire paths must answer 404 from this block rather than reach files.
#[cfg(test)]
mod delegation_tests {
    use std::sync::Arc;

    use wafer_run::{Block, InputStream};

    use super::*;
    use crate::test_support::{admin_msg, output_is_error, TestContext};

    // Registered as `impresspress/files` and answers 200 to anything, so a
    // request this block still forwarded would come back a success and fail
    // the assertion for the right reason. (`TestContext::call_block` answers
    // `Unimplemented` for an unregistered block, and the real files block
    // 404s the synthetic paths itself, so neither would tell forwarding apart
    // from refusing.)
    crate::impresspress_feature_block! {
        struct ProbeFilesBlock;
        name: "impresspress/files",
        info: |_this| BlockInfo::new("impresspress/files", "0.0.1", "http-handler@v1", "probe"),
        handle: |_this, _ctx, _msg, _input| ok_json(&serde_json::json!({ "forwarded": true })),
    }

    async fn ctx_with_probe_files_block() -> TestContext {
        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        ctx.register_block(
            ProbeFilesBlock::BLOCK_NAME,
            Arc::new(ProbeFilesBlock::new()),
        );
        ctx
    }

    #[tokio::test]
    async fn old_delegated_paths_are_not_found_here() {
        let ctx = ctx_with_probe_files_block().await;
        for (action, path) in [
            ("retrieve", "/b/admin/api/cloudstorage/shares"),
            ("retrieve", "/b/admin/api/cloudstorage/access-logs"),
            ("retrieve", "/b/admin/api/cloudstorage/quotas"),
            ("update", "/b/admin/api/cloudstorage/quotas/u-1"),
            ("retrieve", "/b/admin/api/storage/buckets"),
            ("retrieve", "/b/admin/api/storage/stats"),
        ] {
            let out = AdminBlock::new()
                .handle(&ctx, admin_msg(action, path), InputStream::empty())
                .await;
            assert!(
                output_is_error(out, "NotFound").await,
                "{action} {path} must be NotFound from the admin block"
            );
        }
    }
}

#[cfg(test)]
mod grant_tests {
    use wafer_run::{Block, ResourceType};

    use super::AdminBlock;

    /// What the block declares about the platform's tables, written out: the
    /// tables, the blocks it calls, and every grant with its access and type,
    /// in the order the permissions pages list them. Table names stand
    /// without their `impresspress__admin__` prefix.
    #[test]
    fn the_admin_block_declares_what_it_declared() {
        use wafer_block::GrantWrite::{self, Append, Full, None as Read};

        const PREFIX: &str = "impresspress__admin__";
        let info = AdminBlock::new().info();

        assert_eq!(info.name, "impresspress/admin");
        assert_eq!(
            info.requires,
            ["wafer-run/database", "wafer-run/config", "wafer-run/crypto"]
        );

        let collections: Vec<&str> = info
            .collections
            .iter()
            .map(|c| c.name.strip_prefix(PREFIX).expect("a table of the block"))
            .collect();
        assert_eq!(
            collections,
            [
                "roles",
                "permissions",
                "user_roles",
                "variables",
                "audit_logs",
                "request_logs",
                "storage_access_logs",
                "block_settings",
                "applied_migrations",
                "wrap_grants",
            ]
        );
        assert!(info
            .collections
            .iter()
            .all(|c| c.fields.is_empty() && c.indexes.is_empty()));

        let grants: Vec<(&str, &str, GrantWrite, Option<ResourceType>)> = info
            .grants
            .iter()
            .map(|g| {
                (
                    g.grantee.as_str(),
                    g.resource.strip_prefix(PREFIX).unwrap_or(&g.resource),
                    g.write,
                    g.resource_type.clone(),
                )
            })
            .collect();
        let db = Some(ResourceType::Db);
        assert_eq!(
            grants,
            [
                ("wafer-run/auth", "user_roles", Read, None),
                ("wafer-run/auth", "user_roles", Append, db.clone()),
                ("impresspress/auth-ui", "user_roles", Read, None),
                ("impresspress/auth-ui", "user_roles", Append, db.clone()),
                ("impresspress/router", "user_roles", Read, None),
                ("*", "block_settings", Full, None),
                ("*", "applied_migrations", Read, None),
                ("*", "storage_access_logs", Full, None),
                ("*", "request_logs", Full, None),
                ("impresspress/userportal", "audit_logs", Append, db.clone()),
                ("impresspress/products", "audit_logs", Append, db.clone()),
                ("impresspress/legalpages", "audit_logs", Append, db.clone()),
                ("impresspress/auth-ui", "audit_logs", Append, db),
                ("*", "*", Read, Some(ResourceType::Network)),
                ("*", "*", Full, Some(ResourceType::Crypto)),
            ]
        );
    }

    #[test]
    fn admin_block_no_longer_declares_storage_grant_for_files() {
        // Wave 26 (c18): Storage WRAP became namespace-aware. The files
        // block self-admits its own `impresspress/files/*` namespace via
        // Rule 3, so the admin block no longer needs to declare a typed
        // Storage grant on its behalf. This test pins the absence — if a
        // future change re-introduces the grant it's almost certainly a
        // regression from the c18 model.
        let admin = AdminBlock::new();
        let grants = admin.info().grants;

        let storage_grant_for_files = grants.iter().find(|g| {
            g.resource_type == Some(ResourceType::Storage) && g.grantee == "impresspress/files"
        });

        assert!(
            storage_grant_for_files.is_none(),
            "admin block must not declare a typed Storage grant for impresspress/files \
             — the files block self-admits its own namespace via WRAP Rule 3 (Wave 26 \
             / c18). Found: {storage_grant_for_files:?}"
        );
    }

    /// Two grants nothing reads through. The framework auth block reads its
    /// configuration through the config client
    /// (`config_client::get_default`), never the variables table; userportal
    /// reads the enablement map from the config snapshot
    /// (`features::BLOCK_SETTINGS_CONFIG_KEY`), never the block_settings
    /// table. The WRAP audit (`scripts/audit-wrap-grants.sh`), which also
    /// walks `platform_state` references, finds no such access from either
    /// block. A grant with no reader is standing permission for one to
    /// appear without review, so neither row is declared.
    #[test]
    fn admin_declares_no_grant_nothing_reads_through() {
        use crate::{
            blocks::auth::AUTH_BLOCK_ID,
            platform_state::{block_settings, variables},
        };

        let grants = AdminBlock::new().info().grants;
        let stale: Vec<_> = grants
            .iter()
            .filter(|g| {
                (g.grantee == AUTH_BLOCK_ID && g.resource == variables::TABLE)
                    || (g.grantee == "impresspress/userportal"
                        && g.resource == block_settings::TABLE)
            })
            .collect();
        assert!(
            stale.is_empty(),
            "admin must not grant a table nothing reads through: {stale:?}"
        );
    }

    #[test]
    fn admin_block_grants_the_auth_blocks_read_and_append_on_user_roles() {
        // auth-ui's sign-in handlers call the shared `TokenGrant::resolve`
        // helper directly, so WRAP authorizes on their own node_id
        // ("impresspress/auth-ui"), not the framework `wafer-run/auth`
        // service's. Without a read grant every sign-in in the native server
        // hits PermissionDenied on user_roles — previously masked because
        // `get_user_roles` swallowed the read error into an empty roles list;
        // SB-3 made it a real error (500 on login).
        //
        // Both auth blocks create accounts, each with its first grant in the
        // account's own batch, so each may append. Never a full write grant:
        // that would let auth code update, delete or re-point existing
        // grants, which only admin's IAM endpoints may.
        use super::super::{auth::AUTH_BLOCK_ID, auth_ui::AUTH_UI_BLOCK_ID};
        use crate::platform_state::user_roles;

        let admin = AdminBlock::new();
        let grants = admin.info().grants;
        let table = user_roles::TABLE;

        for grantee in [AUTH_BLOCK_ID, AUTH_UI_BLOCK_ID] {
            let mut found: Vec<_> = grants
                .iter()
                .filter(|g| g.grantee == grantee && g.resource == table)
                .map(|g| g.write)
                .collect();
            found.sort_by_key(|w| format!("{w:?}"));
            assert_eq!(
                found,
                [
                    wafer_block::GrantWrite::Append,
                    wafer_block::GrantWrite::None
                ],
                "admin block must grant {grantee} exactly read and append on {table}"
            );
        }
    }
}

#[cfg(test)]
mod test_support {
    use wafer_run::Message;

    /// Run `msg` through the block's own route table so `{id}`, `{key}` and
    /// `{name}` are bound the way they are on the wire, then hand the message
    /// to a handler directly. Panics when no row matches: a test that sends
    /// an unroutable path would otherwise exercise the handler's "missing id"
    /// branch by accident.
    pub(super) fn routed(mut msg: Message) -> Message {
        let route = crate::endpoint_match::dispatch(&mut msg, super::ROUTES);
        assert!(
            route.is_some(),
            "no admin route matches {} {}",
            msg.action(),
            msg.path()
        );
        msg
    }

    /// Send `msg` through the admin block's own `handle` as a browser does
    /// (`Accept: text/html`, the route table dispatching) and read the answer
    /// the way the HTTP adapters do.
    pub(super) async fn browser_request(
        ctx: &dyn wafer_run::context::Context,
        mut msg: Message,
    ) -> wafer_block::http_codec::HttpResponseParts {
        msg.set_meta("http.header.accept", "text/html");
        let out = wafer_run::Block::handle(
            &super::AdminBlock::new(),
            ctx,
            msg,
            wafer_run::InputStream::empty(),
        )
        .await;
        wafer_block::http_codec::collect_http_response(out).await
    }

    /// Wraps `inner` and, just before the `nth` read of the grants table
    /// (`database.list` on `user_roles::TABLE`) goes through, assigns `role`
    /// to each of `users` on the unwrapped fixture: an assign landing while a role
    /// delete is in flight. With `nth = 2` it lands after the delete's first
    /// revocation pass has read and revoked, so only the pass after the role
    /// row is gone can see it — the grant [`super::ops::RoleDeleted`]'s
    /// late-pass outcomes are about. `inner` decides which later step fails.
    ///
    /// The assign goes to the fixture directly, so its own reads of the grants
    /// table are not counted.
    #[derive(Clone)]
    pub(super) struct AssignBeforeGrantRead {
        inner: crate::test_support::FailingDbOpContext,
        fixture: crate::test_support::TestContext,
        nth: usize,
        users: &'static [&'static str],
        role: &'static str,
        reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl AssignBeforeGrantRead {
        pub(super) fn new(
            fixture: crate::test_support::TestContext,
            inner: crate::test_support::FailingDbOpContext,
            nth: usize,
            users: &'static [&'static str],
            role: &'static str,
        ) -> Self {
            Self {
                inner,
                fixture,
                nth,
                users,
                role,
                reads: std::sync::Arc::default(),
            }
        }
    }

    #[async_trait::async_trait]
    impl wafer_run::context::Context for AssignBeforeGrantRead {
        fn check_resource_access(
            &self,
            resource: &str,
            resource_type: wafer_run::ResourceType,
            access: wafer_block::ResourceAccess,
        ) -> Result<(), wafer_run::WaferError> {
            self.inner
                .check_resource_access(resource, resource_type, access)
        }

        fn resource_access_admitted(
            &self,
            resource: &str,
            resource_type: wafer_run::ResourceType,
            access: wafer_block::ResourceAccess,
        ) -> bool {
            self.inner
                .resource_access_admitted(resource, resource_type, access)
        }

        async fn call_block(
            &self,
            name: &str,
            msg: Message,
            input: wafer_run::InputStream,
        ) -> wafer_run::OutputStream {
            use crate::platform_state::user_roles;

            if name != "wafer-run/database" || msg.action() != "database.list" {
                return self.inner.call_block(name, msg, input).await;
            }
            let bytes = match input.collect_to_bytes().await {
                Ok(bytes) => bytes,
                Err(e) => return wafer_run::OutputStream::error(e),
            };
            let collection =
                wafer_block::codec::decode::<crate::test_support::CollectionPeek>(&bytes)
                    .map(|peek| peek.collection)
                    .unwrap_or_default();
            if collection == user_roles::TABLE
                && self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 == self.nth
            {
                for user in self.users {
                    user_roles::assign(&self.fixture, user, self.role, "")
                        .await
                        .expect("the in-flight assign lands");
                }
            }
            self.inner
                .call_block(name, msg, wafer_run::InputStream::from_bytes(bytes))
                .await
        }

        fn is_cancelled(&self) -> bool {
            self.inner.is_cancelled()
        }

        fn registered_blocks(&self) -> &[std::sync::Arc<wafer_run::BlockInfo>] {
            self.inner.registered_blocks()
        }

        fn config_get(&self, key: &str) -> Option<&str> {
            self.inner.config_get(key)
        }

        fn clone_arc(&self) -> std::sync::Arc<dyn wafer_run::context::Context> {
            std::sync::Arc::new(self.clone())
        }
    }
}

#[cfg(test)]
mod table_tests {
    use wafer_run::{AuthLevel, Block as _, Message};

    use super::*;
    use crate::{config_vars::APP_NAME_KEY, endpoint_match::endpoint_auth, test_support::anon_msg};

    /// `info().endpoints` is generated from `ROUTES`; nothing else declares
    /// an endpoint for this block.
    #[test]
    fn info_endpoints_come_from_the_table() {
        let declared = AdminBlock::new().info().endpoints;
        assert_eq!(declared.len(), ROUTES.len());
        for (ep, row) in declared.iter().zip(ROUTES) {
            assert_eq!(ep.method, row.method, "{}", row.template);
            assert_eq!(ep.path, row.template);
            assert_eq!(ep.auth, row.auth, "{}", row.template);
        }
    }

    fn resolve(action: &str, path: &str) -> (Option<Route>, Message) {
        let mut msg = anon_msg(action, path);
        let route = endpoint_match::dispatch(&mut msg, ROUTES);
        (route, msg)
    }

    /// `(action, path, expected route, bound variables)`.
    type Case = (
        &'static str,
        &'static str,
        Route,
        &'static [(&'static str, &'static str)],
    );

    /// Every `(action, wire path)` the block answered before the table: the
    /// arms of `route.rs`'s classifier and of the five sub-handler
    /// `match (action, path)` blocks over the normalized `/admin/...` form
    /// (plan Task 1). Kept as one list so the resolution test and the
    /// router-level test read the same inventory.
    fn served_paths() -> Vec<Case> {
        vec![
            // A. JSON API
            ("retrieve", "/b/admin/api/users", Route::ListUsersApi, &[]),
            (
                "retrieve",
                "/b/admin/api/users/u-1",
                Route::GetUserApi,
                &[("id", "u-1")],
            ),
            (
                "update",
                "/b/admin/api/users/u-1",
                Route::UpdateUserApi,
                &[("id", "u-1")],
            ),
            (
                "delete",
                "/b/admin/api/users/u-1",
                Route::DeleteUserApi,
                &[("id", "u-1")],
            ),
            (
                "retrieve",
                "/b/admin/api/database/info",
                Route::DatabaseInfoApi,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/api/database/tables",
                Route::DatabaseTablesApi,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/api/database/tables/impresspress__admin__roles/columns",
                Route::DatabaseColumnsApi,
                &[("name", "impresspress__admin__roles")],
            ),
            (
                "create",
                "/b/admin/api/database/query",
                Route::DatabaseQueryApi,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/api/iam/roles",
                Route::ListRolesApi,
                &[],
            ),
            (
                "create",
                "/b/admin/api/iam/roles",
                Route::CreateRoleApi,
                &[],
            ),
            (
                "update",
                "/b/admin/api/iam/roles/r-1",
                Route::UpdateRoleApi,
                &[("id", "r-1")],
            ),
            (
                "delete",
                "/b/admin/api/iam/roles/r-1",
                Route::DeleteRoleApi,
                &[("id", "r-1")],
            ),
            (
                "retrieve",
                "/b/admin/api/iam/permissions",
                Route::ListPermissionsApi,
                &[],
            ),
            (
                "create",
                "/b/admin/api/iam/permissions",
                Route::CreatePermissionApi,
                &[],
            ),
            (
                "delete",
                "/b/admin/api/iam/permissions/p-1",
                Route::DeletePermissionApi,
                &[("id", "p-1")],
            ),
            (
                "retrieve",
                "/b/admin/api/iam/user-roles",
                Route::ListUserRolesApi,
                &[],
            ),
            (
                "create",
                "/b/admin/api/iam/user-roles",
                Route::AssignRoleApi,
                &[],
            ),
            (
                "delete",
                "/b/admin/api/iam/user-roles/ur-1",
                Route::RemoveRoleApi,
                &[("id", "ur-1")],
            ),
            ("retrieve", "/b/admin/api/logs", Route::AuditLogsApi, &[]),
            (
                "retrieve",
                "/b/admin/api/settings",
                Route::ListSettingsApi,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/api/settings/all",
                Route::ListSettingsFullApi,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/api/settings/WAFER_RUN_SHARED__APP_NAME",
                Route::GetSettingApi,
                &[("key", APP_NAME_KEY)],
            ),
            (
                "update",
                "/b/admin/api/settings/WAFER_RUN_SHARED__APP_NAME",
                Route::SetSettingApi,
                &[("key", APP_NAME_KEY)],
            ),
            (
                "create",
                "/b/admin/api/settings",
                Route::CreateSettingApi,
                &[],
            ),
            (
                "delete",
                "/b/admin/api/settings/WAFER_RUN_SHARED__MY_SETTING",
                Route::DeleteSettingApi,
                &[("key", crate::blocks::admin::fixture_keys::MY_SETTING)],
            ),
            (
                "create",
                "/b/admin/api/settings/WAFER_RUN_SHARED__MY_SETTING/reset-to-environment",
                Route::ResetSettingToEnvironmentApi,
                &[("key", crate::blocks::admin::fixture_keys::MY_SETTING)],
            ),
            (
                "retrieve",
                "/b/admin/api/extensions",
                Route::ExtensionsApi,
                &[],
            ),
            // B. Consolidated settings pages
            (
                "retrieve",
                "/b/admin/settings",
                Route::SettingsRedirect,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/settings/",
                Route::SettingsRedirect,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/settings/email",
                Route::SettingsEmailPage,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/settings/authentication",
                Route::SettingsAuthenticationPage,
                &[],
            ),
            (
                "create",
                "/b/admin/settings/authentication",
                Route::SaveAuthenticationSettings,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/settings/branding",
                Route::SettingsBrandingPage,
                &[],
            ),
            (
                "create",
                "/b/admin/settings/branding",
                Route::SaveBrandingSettings,
                &[],
            ),
            #[cfg(feature = "block-products")]
            (
                "create",
                "/b/admin/settings/products",
                Route::SaveProductsSettings,
                &[],
            ),
            #[cfg(feature = "block-legalpages")]
            (
                "create",
                "/b/admin/settings/legal",
                Route::SaveLegalSettings,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/settings/network",
                Route::SettingsNetworkPage,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/settings/variables",
                Route::SettingsVariablesPage,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/settings/permissions",
                Route::SettingsPermissionsPage,
                &[],
            ),
            // C. htmx mutations and fragments
            (
                "create",
                "/b/admin/users/u-1/disable",
                Route::UserDisable,
                &[("id", "u-1")],
            ),
            (
                "create",
                "/b/admin/users/u-1/enable",
                Route::UserEnable,
                &[("id", "u-1")],
            ),
            (
                "delete",
                "/b/admin/users/u-1",
                Route::UserDelete,
                &[("id", "u-1")],
            ),
            ("create", "/b/admin/iam/roles", Route::CreateRole, &[]),
            (
                "delete",
                "/b/admin/iam/roles/r-1",
                Route::DeleteRole,
                &[("id", "r-1")],
            ),
            (
                "create",
                "/b/admin/api-keys/k-1/revoke",
                Route::RevokeApiKey,
                &[("id", "k-1")],
            ),
            (
                "retrieve",
                "/b/admin/blocks/wafer-run--auth/detail",
                Route::BlockDetail,
                &[("name", "wafer-run--auth")],
            ),
            (
                "create",
                "/b/admin/blocks/wafer-run--auth/toggle",
                Route::BlockToggle,
                &[("name", "wafer-run--auth")],
            ),
            ("create", "/b/admin/variables", Route::CreateVariable, &[]),
            (
                "retrieve",
                "/b/admin/variables/WAFER_RUN_SHARED__APP_NAME/edit",
                Route::EditVariableForm,
                &[("key", APP_NAME_KEY)],
            ),
            (
                "delete",
                "/b/admin/variables/WAFER_RUN_SHARED__LEGACY_THING",
                Route::DeleteVariable,
                &[("key", crate::blocks::admin::fixture_keys::LEGACY_THING)],
            ),
            (
                "create",
                "/b/admin/variables/WAFER_RUN_SHARED__APP_NAME/reset-to-environment",
                Route::ResetVariableToEnvironment,
                &[("key", APP_NAME_KEY)],
            ),
            // The bulk sibling. Its literal segment sits exactly where the
            // rows above carry `{key}`, so this case is also what proves it is
            // not swallowed by one: nothing binds `/b/admin/variables/{key}`
            // to `create` today, and this asserts it stays that way.
            (
                "create",
                "/b/admin/variables/reset-pinned-at-upgrade",
                Route::ResetVariablesPinnedAtUpgrade,
                &[],
            ),
            (
                "update",
                "/b/admin/variables/WAFER_RUN_SHARED__APP_NAME",
                Route::UpdateVariable,
                &[("key", APP_NAME_KEY)],
            ),
            (
                "retrieve",
                "/b/admin/network/detail/inbound",
                Route::NetworkInboundDetail,
                &[],
            ),
            (
                "create",
                "/b/admin/grants/rules",
                Route::CreateWrapGrant,
                &[],
            ),
            (
                "delete",
                "/b/admin/grants/rules/g-1",
                Route::DeleteWrapGrant,
                &[("id", "g-1")],
            ),
            ("create", "/b/admin/email", Route::SaveEmailSettings, &[]),
            (
                "create",
                "/b/admin/database/query",
                Route::DatabaseQuery,
                &[],
            ),
            // D. SSR pages
            ("retrieve", "/b/admin", Route::Dashboard, &[]),
            ("retrieve", "/b/admin/", Route::Dashboard, &[]),
            ("retrieve", "/b/admin/users", Route::UsersPage, &[]),
            ("retrieve", "/b/admin/storage", Route::StorageRedirect, &[]),
            ("retrieve", "/b/admin/blocks", Route::BlocksPage, &[]),
            ("retrieve", "/b/admin/database", Route::DatabasePage, &[]),
            ("retrieve", "/b/admin/logs", Route::LogsPage, &[]),
            ("retrieve", "/b/admin/email", Route::EmailRedirect, &[]),
            ("retrieve", "/b/admin/network", Route::NetworkRedirect, &[]),
            (
                "retrieve",
                "/b/admin/variables",
                Route::VariablesRedirect,
                &[],
            ),
            (
                "retrieve",
                "/b/admin/permissions",
                Route::PermissionsRedirect,
                &[],
            ),
            ("retrieve", "/b/admin/grants", Route::GrantsRedirect, &[]),
        ]
    }

    /// Every path the classifier and the sub-handlers served resolves to a
    /// row, with the variable its handler reads bound. The bare index forms
    /// (`/b/admin`, `/b/admin/settings`) reach their rows through the
    /// matcher's trailing-slash retry.
    #[test]
    fn every_path_the_block_served_resolves_to_a_row() {
        for (action, path, expected, vars) in served_paths() {
            let (route, msg) = resolve(action, path);
            assert_eq!(route, Some(expected), "{action} {path}");
            for (name, value) in vars {
                assert_eq!(msg.var(name), *value, "{action} {path} binds {name}");
            }
        }
        // Every variant is reached by at least one inventory entry, so a row
        // whose path nobody lists cannot hide in the table.
        let reached: std::collections::BTreeSet<String> = served_paths()
            .iter()
            .map(|(_, _, route, _)| format!("{route:?}"))
            .collect();
        for row in ROUTES {
            assert!(
                reached.contains(&format!("{:?}", row.handler)),
                "{} {} is a row no served path reaches",
                row.method,
                row.template
            );
        }
    }

    /// The router gates the whole `/b/admin/` prefix at `Admin`
    /// (`routing.rs`), so every row restates that level, and `endpoint_auth`
    /// resolves every served path to `Admin` from the declaration alone.
    #[test]
    fn every_row_is_admin() {
        for row in ROUTES {
            assert_eq!(
                row.auth,
                AuthLevel::Admin,
                "{} {}",
                row.method,
                row.template
            );
        }
        let eps = AdminBlock::new().info().endpoints;
        for (action, path, _, _) in served_paths() {
            assert_eq!(
                endpoint_auth(&eps, action, path),
                Some(AuthLevel::Admin),
                "{action} {path}"
            );
        }
    }

    /// Paths that stay unmatched. Most the classifier already answered 404:
    /// removed APIs, the storage delegation, unknown tabs, and the empty-id
    /// shapes the old `strip_prefix` guards refused. Two are deliberate
    /// narrowings, marked below: the classifier matched them by path alone,
    /// with no action gate, and the rows are method-specific.
    #[test]
    fn paths_the_classifier_refused_stay_unmatched() {
        for (action, path) in [
            ("retrieve", "/b/admin/api"),
            ("retrieve", "/b/admin/api/wafer"),
            ("retrieve", "/b/admin/api/custom-tables"),
            ("retrieve", "/b/admin/api/storage/buckets"),
            ("retrieve", "/b/admin/api/cloudstorage/shares"),
            ("retrieve", "/b/admin/api/cloudstorage"),
            ("retrieve", "/b/admin/api/system-logs"),
            ("retrieve", "/b/admin/api/whatever"),
            // Narrowed: the classifier served the block list for ANY method
            // on `/b/admin/api/extensions`; the row is GET-only.
            ("create", "/b/admin/api/extensions"),
            // Narrowed: the settings tier was action-agnostic (a POST rendered
            // the tab); the four tab rows and the redirect row are GET-only.
            ("create", "/b/admin/settings/email"),
            ("create", "/b/admin/settings"),
            ("retrieve", "/b/admin/settings/foobar"),
            ("create", "/b/admin/custom-blocks/install"),
            ("delete", "/b/admin/custom-blocks/impresspress--foo"),
            ("retrieve", "/b/admin/whatever"),
            ("create", "/b/admin/users//disable"),
            ("delete", "/b/admin/iam/roles/"),
            ("retrieve", "/b/other"),
            ("retrieve", "/"),
        ] {
            let (route, _) = resolve(action, path);
            assert_eq!(route, None, "{action} {path} must not resolve");
        }
    }
}

/// Every link an admin page emits must land on a declared endpoint. The
/// API-key revoke button posted to `/b/auth/api/api-keys/{id}/revoke`, a path
/// auth-ui never served, and nothing noticed: the pages spell their targets
/// by hand and no test compared them with a route table. This module renders
/// every page and fragment the block serves and resolves each `hx-*` URL (and
/// the network rows' `data-detail-url`) against the table of the block that
/// owns it, with the method the attribute implies.
#[cfg(test)]
pub(crate) mod htmx_contract_tests;

#[cfg(test)]
pub(crate) mod page_link_tests {
    use std::collections::BTreeSet;

    use wafer_core::clients::database as db;
    use wafer_run::{Block as _, BlockCategory, BlockInfo};

    use super::*;
    use crate::{
        blocks::{
            auth::repo::{api_keys, users},
            auth_ui::AuthUiBlock,
        },
        endpoint_match::endpoint_auth,
        test_support::{
            anon_msg,
            htmx::{self, crawl, Fixture},
            TestContext,
        },
    };

    /// `(URL prefix in the rendered HTML, action it implies)`. htmx maps
    /// `hx-post` to POST (`create`), `hx-get` to GET (`retrieve`),
    /// `hx-patch`/`hx-put` to PATCH/PUT (both `update`), `hx-delete` to
    /// DELETE (`delete`). `data-detail-url` is fetched with GET by the
    /// network page's script. `fetch("` is the inline script the settings
    /// form emits for its save target (`ui/settings_form.rs`), always a POST;
    /// the URL is JSON-encoded there, so the double-quote form is exact, and
    /// the served `.js` assets never appear in rendered HTML, so this cannot
    /// over-trigger. A non-POST inline `fetch` needs its own entry.
    const LINK_ATTRS: &[(&str, &str)] = &[
        ("hx-get=\"", "retrieve"),
        ("hx-post=\"", "create"),
        ("hx-patch=\"", "update"),
        ("hx-put=\"", "update"),
        ("hx-delete=\"", "delete"),
        ("data-detail-url=\"", "retrieve"),
        ("fetch(\"", "create"),
    ];

    /// `(action, path)` for every link attribute in `html`, query string
    /// stripped and `&amp;` unescaped.
    fn links_in(html: &str) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        for (attr, action) in LINK_ATTRS {
            let mut rest = html;
            while let Some(pos) = rest.find(attr) {
                let after = &rest[pos + attr.len()..];
                let end = after.find('"').expect("attribute value is terminated");
                let url = after[..end].replace("&amp;", "&");
                let path = url.split('?').next().unwrap_or("").to_string();
                out.push((*action, path));
                rest = &after[end..];
            }
        }
        out
    }

    pub(crate) struct Seeds {
        pub(crate) user_id: String,
        pub(crate) role_id: String,
        pub(crate) key_id: String,
        pub(crate) grant_id: String,
    }

    const PROBE_BLOCK: &str = "impresspress/probe";
    pub(crate) const PROBE_VARIABLE: &str = "WAFER_RUN_SHARED__PROBE_SETTING";

    /// A variables row an admin surface has PINNED, so the pages render the
    /// "Reset to environment" control for it. Separate from [`PROBE_VARIABLE`]
    /// because that one has to stay unpinned: an unpinned row is what proves
    /// the control is conditional rather than rendered for everything.
    ///
    /// A DECLARED shared var, not an ad hoc key. `key_can_be_seeded_from_env`
    /// mirrors the two refusals between the process environment and the
    /// variables table — `filter_to_declared_keys` and `seed_and_load`'s own
    /// runtime-owned guard — so the control only renders for a key the
    /// environment can actually set. An ad hoc fixture would have proved the
    /// control exists on a row where pressing it does nothing.
    const PINNED_VARIABLE: &str = crate::config_vars::APP_NAME_KEY;

    /// A variables row the one-time upgrade transition pinned, so the Variables
    /// page renders the BULK "Reset all keys pinned at upgrade" control.
    ///
    /// Separate from [`PINNED_VARIABLE`], which carries an admin pin: that one
    /// must not make the bulk control appear, so a fixture with only it would
    /// have let the markup be deleted without a failure here. Declared and
    /// shared for the same reason [`PINNED_VARIABLE`] is — the bulk selection
    /// applies `variables::key_can_be_seeded_from_env` too.
    const UPGRADE_PINNED_VARIABLE: &str = crate::config_vars::AUTH_HEADLINE_KEY;

    /// The two blocks an admin page may link to, by the router prefix each
    /// owns (`routing.rs`); a link anywhere else is a new decision.
    const ADMIN_PREFIX: &str = "/b/admin/";
    const AUTH_UI_PREFIX: &str = "/b/auth/";

    /// One row behind every per-record control the pages render: an enabled
    /// user (disable/delete) and a disabled one (enable), a custom role (delete), an active API key
    /// (revoke), a variable (edit, delete), a WRAP grant (delete), a request-log
    /// row (network detail) and a Feature block (detail, toggle).
    /// The login family of the admin's session (`admin_msg`'s user):
    /// [`seeded_ctx`] signs it in, and the htmx fixture's requests carry it as
    /// the pipeline stamps it.
    pub(crate) const ADMIN_FAMILY: &str = "admin_1-session";

    pub(crate) async fn seeded_ctx() -> (TestContext, Seeds) {
        // Crypto as well: the API-keys tab's Create form mints a key, and
        // `htmx_contract_tests` submits it. The fixture's own frame: every
        // request the tests send is routed, so it runs as the block it
        // reaches.
        let mut ctx = TestContext::with_auth_and_crypto().await.fixture();
        // The admin the requests come from (`admin_msg`'s user), as the real
        // account a signed-in admin is: a key the Create form mints is theirs,
        // and `api_keys.user_id` references the users table.
        ctx.seed_auth_user("admin_1").await;
        // ... signed in on a device, as the pipeline leaves a request it
        // authenticated: the API-keys Create form's handler checks the
        // presenting session again after it mints the key.
        crate::test_support::seed_login_family(&ctx, "admin_1", ADMIN_FAMILY).await;
        let user = crate::test_support::seed_user("member@example.com")
            .display_name("Member")
            .insert(&ctx)
            .await;
        // A second, DISABLED user, so the users tab renders the Enable
        // control as well as Disable.
        let disabled = crate::test_support::seed_user("disabled@example.com")
            .display_name("Disabled")
            .insert(&ctx)
            .await;
        users::set_disabled(&ctx, &disabled.id, true)
            .await
            .expect("disable the second user");
        let key = api_keys::insert(
            &ctx,
            api_keys::NewApiKey {
                user_id: &user.id,
                name: "ci",
                key_hash: "hash-1",
                key_prefix: "ipk_abc",
                expires_at: None,
            },
        )
        .await
        .expect("seed api key");
        let role = db::create(
            &ctx,
            ROLES_TABLE,
            crate::util::json_map(serde_json::json!({
                "name": "editor",
                "description": "",
                "is_system": 0,
                "permissions": "[]",
                "created_at": crate::util::now_rfc3339(),
                "updated_at": crate::util::now_rfc3339(),
            })),
        )
        .await
        .expect("seed role");
        variables::insert(
            &ctx,
            variables::NewVariable {
                key: PROBE_VARIABLE.to_string(),
                value: "1".to_string(),
                name: PROBE_VARIABLE.to_string(),
                description: String::new(),
                warning: String::new(),
                sensitive: false,
                updated_by: String::new(),
                block: variables::block_for_key(PROBE_VARIABLE),
            },
        )
        .await
        .expect("seed variable");
        // A PINNED variable, and a target that claims a process environment, so
        // the Variables page renders the "Reset to environment" control. Without
        // both, the control is correctly absent and the expectation below could
        // pass with the markup deleted.
        variables::insert(
            &ctx,
            variables::NewVariable {
                key: PINNED_VARIABLE.to_string(),
                value: "kept".to_string(),
                name: PINNED_VARIABLE.to_string(),
                description: String::new(),
                warning: String::new(),
                sensitive: false,
                updated_by: crate::features::USER_EDITED_SENTINEL.to_string(),
                block: variables::block_for_key(PINNED_VARIABLE),
            },
        )
        .await
        .expect("seed pinned variable");
        // And one pinned by the UPGRADE TRANSITION, which is the only state the
        // bulk control renders for.
        variables::insert(
            &ctx,
            variables::NewVariable {
                key: UPGRADE_PINNED_VARIABLE.to_string(),
                value: "kept at upgrade".to_string(),
                name: UPGRADE_PINNED_VARIABLE.to_string(),
                description: String::new(),
                warning: String::new(),
                sensitive: false,
                updated_by: variables::PRE_UPGRADE_SENTINEL.to_string(),
                block: variables::block_for_key(UPGRADE_PINNED_VARIABLE),
            },
        )
        .await
        .expect("seed upgrade-pinned variable");
        ctx.set_config(variables::HAS_PROCESS_ENV_CONFIG_KEY, "1");
        let grant = wrap_grants::create(
            &ctx,
            wrap_grants::NewWrapGrant {
                grantee: "impresspress/probe".to_string(),
                resource: "impresspress__probe__things".to_string(),
                write: wafer_block::GrantWrite::None,
                resource_type: String::new(),
                description: String::new(),
            },
        )
        .await
        .expect("seed grant");
        request_logs::insert(
            &ctx,
            &request_logs::NewRequestLog {
                method: "GET",
                path: "/probe",
                status_code: 200,
                error_message: "",
                duration_ms: 5,
                client_ip: "203.0.113.7",
                user_id: "",
            },
        )
        .await
        .expect("seed request log");
        // A failing request as well as a succeeding one: the dashboard's
        // "Recent server errors" card reads `list_recent_server_errors`, whose
        // filter is a 5xx `status_code`, so the 200 above renders that card's
        // empty state and nothing else. Without this row no render test ever
        // exercises that card's table.
        request_logs::insert(
            &ctx,
            &request_logs::NewRequestLog {
                method: "POST",
                path: "/probe/fail",
                status_code: 500,
                error_message: "probe failure",
                duration_ms: 9,
                client_ip: "203.0.113.7",
                user_id: "",
            },
        )
        .await
        .expect("seed error request log");
        // One storage access row, so the storage page renders its table
        // rather than its empty state. Written the way
        // `blocks::storage::log_storage_access` writes it.
        db::create(
            &ctx,
            STORAGE_ACCESS_LOGS_TABLE,
            crate::util::json_map(serde_json::json!({
                "source_block": PROBE_BLOCK,
                "operation": "get",
                "path": "probe/a.txt",
                "status": "OK",
            })),
        )
        .await
        .expect("seed storage access log");
        // One audit entry, for the same reason on the logs page's audit tab.
        logs::audit_log(
            &ctx,
            "admin-1",
            "user.disable",
            "users/probe",
            "203.0.113.7",
        )
        .await;
        // `can_disable` is what makes the detail fragment render the toggle.
        ctx.register_block_info(
            PROBE_BLOCK,
            BlockInfo::new(PROBE_BLOCK, "0.0.1", "http-handler@v1", "probe")
                .category(BlockCategory::Feature)
                .can_disable(true),
        );
        (
            ctx,
            Seeds {
                user_id: user.id,
                role_id: role.id,
                key_id: key.id,
                grant_id: grant.id,
            },
        )
    }

    /// `(action, path, query parameters)` of one page render.
    pub(crate) type Page = (
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
    );

    /// Every page and fragment the block serves as HTML that no other page's
    /// tab links to, with the query parameters of the filters and fragments
    /// that need them. The tabs are reached by
    /// [`crate::test_support::htmx::crawl`] from these pages' own links.
    pub(crate) const PAGES: &[Page] = &[
        ("retrieve", "/b/admin/", &[]),
        ("retrieve", "/b/admin/users", &[]),
        ("retrieve", "/b/admin/blocks", &[]),
        (
            "retrieve",
            "/b/admin/blocks/impresspress--probe/detail",
            &[],
        ),
        ("retrieve", "/b/admin/database", &[]),
        ("retrieve", "/b/admin/logs", &[]),
        ("retrieve", "/b/admin/logs", &[("errors", "1")]),
        ("retrieve", "/b/admin/settings/email", &[]),
        ("retrieve", "/b/admin/settings/authentication", &[]),
        ("retrieve", "/b/admin/settings/branding", &[]),
        ("retrieve", "/b/admin/settings/network", &[]),
        (
            "retrieve",
            "/b/admin/network/detail/inbound",
            &[("method", "GET"), ("path", "/probe")],
        ),
        ("retrieve", "/b/admin/settings/variables", &[]),
        (
            "retrieve",
            "/b/admin/variables/WAFER_RUN_SHARED__PROBE_SETTING/edit",
            &[],
        ),
        ("retrieve", "/b/admin/settings/permissions", &[]),
    ];

    #[tokio::test]
    async fn every_link_an_admin_page_emits_resolves_to_a_declared_row() {
        let (ctx, seeds) = seeded_ctx().await;
        let auth_endpoints = AuthUiBlock::new().info().endpoints;
        let fixture = Fixture {
            ctx,
            ..super::htmx_contract_tests::fixture().await
        };

        let mut collected: BTreeSet<(String, String)> = BTreeSet::new();
        for view in crawl(&fixture).await {
            let page = view.page(&fixture);
            let path = &page.path;
            let html = htmx::render(&fixture, &page).await;
            for (link_action, link_path) in links_in(&html) {
                if link_path.starts_with(ADMIN_PREFIX) {
                    assert!(
                        endpoint_match::dispatch(&mut anon_msg(link_action, &link_path), ROUTES)
                            .is_some(),
                        "{path} emits {link_action} {link_path}, which no admin row serves"
                    );
                } else if link_path.starts_with(AUTH_UI_PREFIX) {
                    assert!(
                        endpoint_auth(&auth_endpoints, link_action, &link_path).is_some(),
                        "{path} emits {link_action} {link_path}, which auth-ui does not declare"
                    );
                } else {
                    panic!("{path} emits {link_action} {link_path}: not an admin or auth-ui path");
                }
                collected.insert((link_action.to_string(), link_path));
            }
        }

        // The guard is only as good as what the pages rendered: each
        // per-record control must actually have been emitted for its seed.
        let expected = [
            (
                "create",
                format!("/b/admin/users/{}/disable", seeds.user_id),
            ),
            ("delete", format!("/b/admin/users/{}", seeds.user_id)),
            ("create", "/b/admin/iam/roles".to_string()),
            ("delete", format!("/b/admin/iam/roles/{}", seeds.role_id)),
            ("create", "/b/auth/api/api-keys".to_string()),
            (
                "create",
                format!("/b/admin/api-keys/{}/revoke", seeds.key_id),
            ),
            // The Logs page's Refresh, on every tab (storage access included).
            ("retrieve", "/b/admin/logs".to_string()),
            (
                "retrieve",
                "/b/admin/blocks/impresspress--probe/detail".to_string(),
            ),
            (
                "create",
                "/b/admin/blocks/impresspress--probe/toggle".to_string(),
            ),
            ("create", "/b/admin/database/query".to_string()),
            ("retrieve", "/b/admin/network/detail/inbound".to_string()),
            ("create", "/b/admin/variables".to_string()),
            (
                "retrieve",
                format!("/b/admin/variables/{PROBE_VARIABLE}/edit"),
            ),
            ("update", format!("/b/admin/variables/{PROBE_VARIABLE}")),
            // The delete control. `PROBE_SETTING` is declared by no block, so
            // it renders in the unowned and flat tables, both of which offer
            // one — a change that drops the button from either fails here.
            ("delete", format!("/b/admin/variables/{PROBE_VARIABLE}")),
            // The reset-to-environment control, for the PINNED row. Both the
            // boot WARN and the reset toast tell an operator to use it, and for
            // a long while nothing rendered it at all; this is what stops that
            // recurring.
            (
                "create",
                format!("/b/admin/variables/{PINNED_VARIABLE}/reset-to-environment"),
            ),
            // The bulk sibling, which renders only because
            // `UPGRADE_PINNED_VARIABLE` is seeded above: an admin pin alone
            // does not bring it out.
            (
                "create",
                "/b/admin/variables/reset-pinned-at-upgrade".to_string(),
            ),
            ("create", "/b/admin/grants/rules".to_string()),
            (
                "delete",
                format!("/b/admin/grants/rules/{}", seeds.grant_id),
            ),
        ];
        for (action, path) in expected {
            assert!(
                collected.contains(&(action.to_string(), path.clone())),
                "the pages must emit {action} {path}; collected: {collected:#?}"
            );
        }
    }
}
