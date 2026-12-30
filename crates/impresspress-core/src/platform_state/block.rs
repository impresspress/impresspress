//! What the owner of the platform's tables declares and does at its start,
//! and [`PlatformTables`], that owner where there are no admin pages.
//!
//! The tables carry the name of `impresspress/admin`, so WRAP takes a grant
//! on them only from a block registered under that name, and `builder::boot`
//! starts that block first. Two blocks can hold it, one per runtime:
//! [`AdminBlock`](crate::blocks::admin::AdminBlock), which adds its pages,
//! its API and the grants to the blocks it names, and [`PlatformTables`],
//! which adds nothing. Both are built from the functions here.

use wafer_run::{
    context::Context, BlockInfo, CollectionSchema, InstanceMode, LifecycleEvent, ResourceGrant,
    WaferError,
};

use crate::{
    blocks::admin::{
        self, AUDIT_LOGS_TABLE, PERMISSIONS_TABLE, ROLES_TABLE, STORAGE_ACCESS_LOGS_TABLE,
    },
    http::err_not_found,
    platform_state::{
        applied_migrations, block_settings, request_logs, user_roles, variables, wrap_grants,
    },
};

/// The platform's tables.
///
/// Advisory table list — admin "Database tables" discovery + the
/// WRAP grant-UI read only `CollectionSchema::name`. The schema
/// itself (columns, indexes, FKs) lives solely in the admin block's
/// hand-authored `migrations/*.sqlite.sql` files (the single
/// source for both runtime `migrations::apply()` and the
/// Cloudflare D1 build).
pub fn collections() -> Vec<CollectionSchema> {
    vec![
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
    ]
}

/// The grants every block has, whichever blocks a runtime runs: the two
/// parts below, in this order.
pub fn grants_for_every_block() -> Vec<ResourceGrant> {
    let mut grants = table_grants_for_every_block();
    grants.extend(service_grants_for_every_block());
    grants
}

/// The platform's tables every block reaches. Apart from
/// [`service_grants_for_every_block`] because the permissions pages list
/// grants in declared order, and admin declares its audit grants between the
/// two.
pub(crate) fn table_grants_for_every_block() -> Vec<ResourceGrant> {
    vec![
        // Every block may upsert its own migration state into block_settings.
        ResourceGrant::read_write("*", block_settings::TABLE),
        // Every block's migration runner reads its own rows of the
        // ledger. Nothing writes it through a grant: a row is written
        // only inside its migration file's transaction, on the
        // `__ddl__` channel that file runs on
        // (`platform_state::applied_migrations`).
        ResourceGrant::read("*", applied_migrations::TABLE),
        // Infrastructure logging: storage wrapper + pipeline write logs
        ResourceGrant::read_write("*", STORAGE_ACCESS_LOGS_TABLE),
        ResourceGrant::read_write("*", request_logs::TABLE),
    ]
}

/// The services every block may use: network and crypto. These are defaults
/// declared in code: the permissions pages list them and cannot change them,
/// and a grant an operator adds there only ever adds access. Restricting one
/// means changing this function.
pub(crate) fn service_grants_for_every_block() -> Vec<ResourceGrant> {
    vec![
        // Default: allow all blocks to make outbound network requests.
        ResourceGrant::read("*", "*").typed(wafer_run::ResourceType::Network),
        // Default: allow all blocks to perform any crypto operation
        // (hash/compare_hash/sign/verify/random_bytes). The runtime
        // already isolates JWT signing keys per caller via HKDF
        // (SEC-016), so this wildcard does not let a block forge
        // another block's tokens.
        ResourceGrant::read_write("*", "*").typed(wafer_run::ResourceType::Crypto),
    ]
}

/// The `lifecycle` of the tables' owner: at `Init`, the migrations, then the
/// shared settings.
pub async fn start(ctx: &dyn Context, event: &LifecycleEvent) -> Result<(), WaferError> {
    // Migration 010 seeds the two system roles once per database, so
    // Init reads nothing from the roles table.
    let outcome =
        crate::migration_helper::lifecycle_init(ctx, event, &admin::migrations::MIGRATIONS).await?;
    // Seed the shared variables after the schema is in place, on a
    // provisioning build or when admin's own migrations ran now — never
    // on every Cloudflare cold isolate. A failed seed fails Init, so the
    // funnel's policy decides: a Cloudflare deploy fails before
    // promotion, a native server refuses to start, a browser logs.
    if let Some(outcome) = outcome {
        if crate::migration_helper::provisions(ctx, outcome) {
            admin::seed_defaults(ctx).await?;
        }
    }
    Ok(())
}

crate::impresspress_feature_block! {
    /// Owns the platform's tables where there are no admin pages. Registered
    /// under admin's name, because the tables carry it
    /// ([`ADMIN_BLOCK_ID`](crate::blocks::admin::ADMIN_BLOCK_ID)). Declares
    /// no endpoint, and needs no crypto service.
    pub struct PlatformTables;
    name: "impresspress/admin",
    info: |_this| {
        BlockInfo::new(Self::BLOCK_NAME, "0.0.1", "http-handler@v1", "The platform's tables")
            .instance_mode(InstanceMode::Singleton)
            .requires(vec!["wafer-run/database".into(), "wafer-run/config".into()])
            .collections(collections())
            .grants(grants_for_every_block())
            .category(wafer_run::BlockCategory::Infrastructure)
            .description("Creates the platform's tables and stores the shared settings' defaults.")
    },
    handle: |_this, _ctx, _msg, _input| {
        err_not_found("not found")
    },
    lifecycle: |_this, ctx, event| {
        start(ctx, &event).await
    },
}

#[cfg(all(test, feature = "block-contact"))]
mod tests {
    use std::{collections::HashMap, sync::Arc};

    use wafer_block::db::ListOptions;
    use wafer_core::interfaces::database::service::DatabaseService;
    use wafer_run::{Block, ErrorCode, InputStream, Message, OutputStream, Wafer};

    use super::*;
    use crate::{
        blocks::{
            admin::ADMIN_BLOCK_ID, contact::ContactBlock, router::ROUTER_BLOCK_ID,
            system::SystemBlock,
        },
        builder::{boot, BootHooks, GrantSource, InitPolicy, SeedError},
        config_vars::{shared_config_vars, APP_NAME_KEY},
        platform_state::request_logs::NewRequestLog,
    };

    /// Stands in for the router: writes one row of the request log on its own
    /// context, as the pipeline does.
    struct RouterProbe;

    #[wafer_block::wafer_async_trait]
    impl Block for RouterProbe {
        fn info(&self) -> BlockInfo {
            BlockInfo::new(ROUTER_BLOCK_ID, "0.0.1", "http-handler@v1", "router probe")
        }

        async fn handle(
            &self,
            ctx: &dyn Context,
            _msg: Message,
            _input: InputStream,
        ) -> OutputStream {
            let row = NewRequestLog {
                method: "GET",
                path: "/b/contact/form",
                status_code: 200,
                error_message: "",
                duration_ms: 1,
                client_ip: "",
                user_id: "",
            };
            match request_logs::insert(ctx, &row).await {
                Ok(()) => OutputStream::respond(Vec::new()),
                Err(e) => OutputStream::error(e),
            }
        }
    }

    struct NothingToSeed;

    #[wafer_block::wafer_async_trait]
    impl BootHooks for NothingToSeed {
        async fn seed_after_admin_init(&self, _wafer: &mut Wafer) -> Result<(), SeedError> {
            Ok(())
        }
    }

    /// The contact block runs over an empty database with [`PlatformTables`]
    /// in admin's place: no admin pages, no accounts and no crypto service.
    #[tokio::test]
    async fn the_platforms_tables_start_without_the_admin_pages() {
        let db: Arc<dyn DatabaseService> = Arc::new(
            wafer_block_sqlite::service::SQLiteDatabaseService::open_in_memory()
                .expect("open in-memory sqlite"),
        );
        let mut wafer = Wafer::builder()
            .disable_inventory()
            .disable_lockfile()
            .build()
            .expect("build a bare runtime");
        wafer.set_admin_block(ADMIN_BLOCK_ID);
        wafer.set_config_snapshot(HashMap::from([(
            crate::migration_helper::DATABASE_TYPE_KEY.to_string(),
            "sqlite".to_string(),
        )]));
        wafer_core::service_blocks::database::register_with(&mut wafer, db.clone())
            .expect("register the database");
        wafer_core::service_blocks::config::register_with(
            &mut wafer,
            Arc::new(wafer_core::service_blocks::config::EnvConfigService::new()),
        )
        .expect("register the config block");
        let blocks: [(&str, Arc<dyn Block>); 4] = [
            (PlatformTables::BLOCK_NAME, Arc::new(PlatformTables::new())),
            (ContactBlock::BLOCK_NAME, Arc::new(ContactBlock::new())),
            // The styles of the contact pages.
            (SystemBlock::BLOCK_NAME, Arc::new(SystemBlock::new())),
            (ROUTER_BLOCK_ID, Arc::new(RouterProbe)),
        ];
        for (name, block) in blocks {
            wafer.register_block(name, block).expect("register a block");
        }

        let report = boot(
            &mut wafer,
            &NothingToSeed,
            GrantSource::PreInstalled("only what the blocks declare"),
            InitPolicy::Reported,
        )
        .await
        .expect("the runtime seals");
        assert!(report.ok, "{report:?}");
        for name in [ADMIN_BLOCK_ID, ContactBlock::BLOCK_NAME] {
            assert!(
                report.blocks.iter().any(|b| b.block == name && b.ok),
                "{name} started: {report:?}"
            );
        }

        // Every declared table is there, and the shared settings are in it.
        let tables = db.catalog_tables().await.expect("list the tables");
        for declared in collections() {
            assert!(tables.contains(&declared.name), "{}", declared.name);
        }
        let default = shared_config_vars()
            .into_iter()
            .find(|v| v.key == APP_NAME_KEY)
            .expect("the site's name is a shared setting")
            .default;
        let stored = variables::load_all(&db).await.expect("read the settings");
        assert_eq!(stored.get(APP_NAME_KEY), Some(&default));

        // The router writes the request log under the grant to every block.
        wafer
            .run_block(
                ROUTER_BLOCK_ID,
                Message::new("http.request"),
                InputStream::empty(),
            )
            .await
            .collect_buffered()
            .await
            .expect("the router writes its row");
        let logged = db
            .list(request_logs::TABLE, &ListOptions::default())
            .await
            .expect("read the request log");
        assert_eq!(logged.records.len(), 1);

        // It has no address of its own.
        assert!(PlatformTables::new().info().endpoints.is_empty());
        let answer = wafer
            .run_block(
                ADMIN_BLOCK_ID,
                Message::new("http.request"),
                InputStream::empty(),
            )
            .await
            .collect_buffered()
            .await;
        match answer {
            Err(wafer_run::TerminalNotResponse::Error(e)) => {
                assert_eq!(e.code, ErrorCode::NotFound)
            }
            other => panic!("expected not found, got {other:?}"),
        }

        let accounts: Vec<&String> = tables
            .iter()
            .filter(|t| t.starts_with("wafer_run__auth__"))
            .collect();
        assert!(accounts.is_empty(), "{accounts:?}");
    }
}
