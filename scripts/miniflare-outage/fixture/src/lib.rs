//! The Worker the Miniflare D1-outage harness (`scripts/miniflare-outage/`)
//! deploys and drives.
//!
//! It is impresspress, or in the last of the shapes below its D1 adapter
//! alone. The [`SHAPE_VAR`] Worker var picks the shape, so that one wasm build
//! serves every scenario:
//!
//! - **`wafer-site`** — shaped as the wafer.run site deploys on Cloudflare
//!   (`site/src/lib.rs`, `register_post_build_for_site`): a content block
//!   serving the release's `dist/` folder straight from the platform storage
//!   service, with no config read, and the router's route table replaced so
//!   `/b/**` and `/health` reach impresspress and everything else reaches the
//!   content block. During a D1 outage its pages keep serving.
//! - **`impresspress-site`** — impresspress as an ordinary site deploys it, its
//!   landing switch a stored-config read that fails closed during an outage.
//! - **`wafer-site-init-reader`** — `wafer-site` plus one block,
//!   [`InitReader`], whose `Init` sends D1 a statement of its own. No block
//!   impresspress ships does: each reads its config from the one variables
//!   snapshot the runtime build takes. A consumer's block can (D1 outage plan
//!   I2g: a block whose own `Init` makes D1 reset), and this one stands for it,
//!   so the harness can fail that block's statement alone.
//! - **`network-limits`** — impresspress with the network block's five limits
//!   set, plus one block, [`LimitsProbe`], which fetches an upstream through
//!   the network block and reports how much of the body reached it.
//! - **`d1-conformance`** — no runtime: every request runs wafer-run's shared
//!   database suite on the D1 adapter ([`SuiteDatabase`]) and is answered 200
//!   once each of its checks has passed.
//!
//! The var is read here, before `run_with_config`, and is not part of the
//! runtime's identity: a harness scenario deploys one shape for its whole
//! life, onto its own local D1, KV and R2.

#[cfg(feature = "target-cloudflare")]
mod worker_entry {
    use std::{
        collections::HashMap,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
    };

    use impresspress_cloudflare::{
        conformance::D1_DIFFERENCES,
        database::{D1CallCount, D1DatabaseService},
    };
    use impresspress_core::builder::ImpresspressBuilder;
    use wafer_block::{codec, wire::network::Request, ServiceOp, StreamEvent};
    use wafer_core::{
        clients::database as db,
        interfaces::{
            database::{
                conformance::run_conformance_with,
                exec::DbExec,
                service::{Column, DatabaseError, DatabaseService, Table},
            },
            storage::service::StorageService,
        },
    };
    use wafer_run::{
        Block, BlockInfo, Context, ErrorCode, InputStream, LifecycleEvent, LifecycleType, Message,
        MetaEntry, OutputStream, ResourceGrant, ResourceType, Wafer, WaferError,
        META_RESP_CONTENT_TYPE,
    };
    use wafer_sql_utils::ddl;

    /// The Worker var naming the shape: `wafer-site`, `wafer-site-init-reader`,
    /// `impresspress-site`, `network-limits` or `d1-conformance`.
    pub const SHAPE_VAR: &str = "MINIFLARE_FIXTURE_SHAPE";

    /// The release folder the content block serves, as wafer-site's
    /// Cloudflare target does: `impresspress deploy` stages `dist/` under
    /// that name.
    const CONTENT_FOLDER: &str = "dist";

    /// The site's static content block, as wafer-site's `wafer-site/content`
    /// is on Cloudflare: every path read straight from the platform storage
    /// service, `/` as `index.html`, no config read.
    struct SiteContent(Arc<dyn StorageService>);

    impl SiteContent {
        const NAME: &'static str = "wafer-site/content";
    }

    #[wafer_block::wafer_async_trait]
    impl Block for SiteContent {
        fn info(&self) -> BlockInfo {
            BlockInfo::new(Self::NAME, "0.0.1", "http-handler@v1", "site content")
        }

        async fn handle(
            &self,
            _ctx: &dyn Context,
            msg: Message,
            _input: InputStream,
        ) -> OutputStream {
            let path = msg.path().trim_start_matches('/');
            let key = if path.is_empty() { "index.html" } else { path };
            match self.0.get(CONTENT_FOLDER, key).await {
                Ok((data, _)) => OutputStream::respond_with_meta(
                    data,
                    vec![MetaEntry {
                        key: META_RESP_CONTENT_TYPE.to_string(),
                        value: wafer_core::mime::mime_for_ext(std::path::Path::new(key))
                            .to_string(),
                    }],
                ),
                Err(_) => OutputStream::error(WaferError::new(ErrorCode::NotFound, "Not found")),
            }
        }

        async fn lifecycle(
            &self,
            _ctx: &dyn Context,
            _event: LifecycleEvent,
        ) -> Result<(), WaferError> {
            Ok(())
        }
    }

    /// A block whose `Init` sends D1 one statement of its own: whether its own
    /// table exists (a read under its `{org}__{block}__` prefix, which WRAP
    /// admits without a grant). Its `Init` succeeds whatever the answer, and
    /// fails when the statement does, classified as the platform classifies
    /// the statement's error. It serves nothing: every request is `NotFound`.
    struct InitReader;

    impl InitReader {
        const NAME: &'static str = "miniflare/init-reader";
        /// The harness's D1 wrapper fails the statements that name this
        /// (`workers/d1-control.mjs`, mode `init-reset`).
        const TABLE: &'static str = "miniflare__init_reader__state";
    }

    #[wafer_block::wafer_async_trait]
    impl Block for InitReader {
        fn info(&self) -> BlockInfo {
            BlockInfo::new(Self::NAME, "0.0.1", "http-handler@v1", "reads D1 at Init")
        }

        async fn handle(
            &self,
            _ctx: &dyn Context,
            _msg: Message,
            _input: InputStream,
        ) -> OutputStream {
            OutputStream::error(WaferError::new(ErrorCode::NotFound, "Not found"))
        }

        async fn lifecycle(
            &self,
            ctx: &dyn Context,
            event: LifecycleEvent,
        ) -> Result<(), WaferError> {
            if event.event_type == LifecycleType::Init {
                db::table_exists(ctx, Self::TABLE).await?;
            }
            Ok(())
        }
    }

    /// Add [`InitReader`] to the runtime, before `build()`.
    fn with_init_reader(
        builder: ImpresspressBuilder,
    ) -> Result<ImpresspressBuilder, Box<dyn std::error::Error>> {
        Ok(builder.extra_block(InitReader::NAME, Arc::new(InitReader)))
    }

    /// Make `wafer` wafer-site-shaped, after `build()`: the content block over
    /// the platform storage, and the router's route table replaced by the
    /// site's.
    fn make_site_shaped(
        wafer: &mut Wafer,
        storage: Arc<dyn StorageService>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        // `register_block` takes `Arc<dyn Block>`, and on wasm32 every wafer
        // block and service trait object is `!Send + !Sync` by construction
        // (`impresspress-cloudflare/src/lib.rs` says why at length).
        #[expect(
            clippy::arc_with_non_send_sync,
            reason = "the `Arc` is forced by `register_block`'s signature, not chosen over an `Rc`"
        )]
        let block = Arc::new(SiteContent(storage));
        wafer.register_block(SiteContent::NAME, block)?;
        wafer.add_block_config(
            "wafer-run/router",
            serde_json::json!({ "routes": [
                { "path": "/b/**",   "block": "impresspress/router" },
                { "path": "/health", "block": "impresspress/router" },
                { "path": "/**",     "block": SiteContent::NAME },
            ] }),
        );
        Ok(())
    }

    /// Fetches one upstream through the network block and reports what reached
    /// it: `/limits/buffered/<case>` as a buffered request,
    /// `/limits/streamed/<case>` as a streamed one. The answer is a 200 with
    /// `{"ok":bool,"bytes":n,"error":string}`: whether the response body
    /// arrived whole, how much of it arrived, and what ended it early.
    struct LimitsProbe;

    impl LimitsProbe {
        const NAME: &'static str = "miniflare/limits-probe";

        /// What the shape's deployment sets, as a site would.
        const CONFIG: [(&'static str, &'static str); 5] = [
            ("WAFER_RUN__NETWORK__MAX_RESPONSE_BYTES", "1000"),
            ("WAFER_RUN__NETWORK__CONNECT_TIMEOUT_SECS", "1"),
            ("WAFER_RUN__NETWORK__READ_TIMEOUT_SECS", "1"),
            ("WAFER_RUN__NETWORK__REQUEST_TIMEOUT_SECS", "3"),
            ("WAFER_RUN__NETWORK__STREAM_TIMEOUT_SECS", "3"),
        ];

        /// `op`, the network block's buffered or streaming request, for `url`:
        /// how many bytes of the body arrived, and the error that ended it
        /// early. Both answer alike: the response head as the first frame, the
        /// body after it.
        async fn fetch(ctx: &dyn Context, op: &str, url: String) -> (usize, Option<WaferError>) {
            let request = codec::encode(&Request {
                method: "GET".to_string(),
                url,
                headers: HashMap::new(),
                body: None,
            });
            let request = match request {
                Ok(request) => InputStream::from_bytes(request),
                Err(error) => return (0, Some(error)),
            };
            let mut response = ctx
                .call_block("wafer-run/network", Message::new(op), request)
                .await;
            // The head is read off the producer first, so that only the body
            // is counted.
            response.peek().await;
            let received = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&received);
            response.rewrite_produced(move |event| {
                if let StreamEvent::Chunk(chunk) = &event {
                    count.fetch_add(chunk.len(), Ordering::Relaxed);
                }
                Some(event)
            });
            let error = response.collect_buffered().await.err();
            (received.load(Ordering::Relaxed), error.map(Into::into))
        }
    }

    #[wafer_block::wafer_async_trait]
    impl Block for LimitsProbe {
        fn info(&self) -> BlockInfo {
            BlockInfo::new(
                Self::NAME,
                "0.0.1",
                "http-handler@v1",
                "fetches an upstream",
            )
        }

        async fn handle(
            &self,
            ctx: &dyn Context,
            msg: Message,
            _input: InputStream,
        ) -> OutputStream {
            let case = msg.path().strip_prefix("/limits/");
            let (op, case) = match case.and_then(|case| case.split_once('/')) {
                Some(("buffered", case)) => (ServiceOp::NETWORK_DO_REQUEST, case),
                Some(("streamed", case)) => (ServiceOp::NETWORK_DO_REQUEST_STREAMING, case),
                _ => return OutputStream::error(WaferError::new(ErrorCode::NotFound, "Not found")),
            };
            let (bytes, error) =
                Self::fetch(ctx, op, format!("https://upstream.example/{case}")).await;
            let report = serde_json::json!({
                "ok": error.is_none(),
                "bytes": bytes,
                "error": error.map_or_else(String::new, |error| error.message),
            });
            OutputStream::respond_with_meta(
                report.to_string().into_bytes(),
                vec![MetaEntry {
                    key: META_RESP_CONTENT_TYPE.to_string(),
                    value: "application/json".to_string(),
                }],
            )
        }

        async fn lifecycle(
            &self,
            _ctx: &dyn Context,
            _event: LifecycleEvent,
        ) -> Result<(), WaferError> {
            Ok(())
        }
    }

    /// Add [`LimitsProbe`] and the network grant for its upstream, before
    /// `build()`.
    fn with_limits_probe(
        builder: ImpresspressBuilder,
    ) -> Result<ImpresspressBuilder, Box<dyn std::error::Error>> {
        Ok(builder
            .extra_block(LimitsProbe::NAME, Arc::new(LimitsProbe))
            .wrap_grants(vec![ResourceGrant::read(
                LimitsProbe::NAME,
                "https://upstream.example/*",
            )
            .typed(ResourceType::Network)]))
    }

    /// Route `/limits/**` to [`LimitsProbe`], after `build()`.
    fn route_limits_probe(
        wafer: &mut Wafer,
        _storage: Arc<dyn StorageService>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        wafer.add_block_config(
            "wafer-run/router",
            serde_json::json!({ "routes": [
                { "path": "/b/**",      "block": "impresspress/router" },
                { "path": "/health",    "block": "impresspress/router" },
                { "path": "/limits/**", "block": LimitsProbe::NAME },
            ] }),
        );
        Ok(())
    }

    /// The D1 adapter every deployed Worker uses, for wafer-run's shared
    /// database suite: each operation goes to the adapter's own
    /// [`DatabaseService`] implementation, the one production calls, except the
    /// three that change the schema.
    ///
    /// D1's schema belongs to the migrations, so in production the adapter
    /// refuses those three. The suite needs them, to set up its own `conf_*`
    /// tables and for nothing else, so they are written out here as the other
    /// SQL backends write them. Their statements go through the adapter's
    /// `exec_raw` and primitives, as a migration's do, which also clears what
    /// its schema cache held.
    struct SuiteDatabase(D1DatabaseService);

    impl SuiteDatabase {
        fn d1(&self) -> &dyn DatabaseService {
            &self.0
        }
    }

    wafer_core::forward_database_service! {
        impl DatabaseService for SuiteDatabase {
            forward_to d1();

            ops {
                get: forward,
                list: forward,
                create: forward,
                create_many: forward,
                update: forward,
                delete: forward,
                count: forward,
                sum: forward,
                query_raw: forward,
                exec_raw: forward,
                exec_raw_transaction: forward,
                delete_where: forward,
                delete_where_count: forward,
                take_where: forward,
                update_where: forward,
                update_where_count: forward,
                increment_field_where: forward,
                upsert: forward,
                aggregate: forward,
                batch: forward,
                insert_guarded: forward,
                update_guarded: forward,
                ensure_schema_table: custom,
                ensure_schema_tables: inherit,
                schema_table_exists: forward,
                schema_columns: forward,
                schema_drop_table: custom,
                schema_add_column: custom,
                catalog_tables: forward,
                catalog_columns: forward,
                catalog_row_count: forward,
            }

            async fn ensure_schema_table(&self, table: &Table) -> Result<(), DatabaseError> {
                DbExec::ensure_schema_table(&self.0, table).await
            }

            async fn schema_drop_table(&self, name: &str) -> Result<(), DatabaseError> {
                let drop = ddl::build_drop_table(name, D1DatabaseService::BACKEND)?;
                self.d1().exec_raw(&drop.sql, &[]).await.map(|_| ())
            }

            async fn schema_add_column(
                &self,
                table: &str,
                column: &Column,
            ) -> Result<(), DatabaseError> {
                let add = ddl::build_add_column(table, column, D1DatabaseService::BACKEND)?;
                self.d1().exec_raw(&add.sql, &[]).await.map(|_| ())
            }
        }
    }

    /// Run the shared database suite on `env`'s D1 and answer 200. A check
    /// that does not hold panics, which ends the request without an answer and
    /// writes what the check found to the Worker's log.
    async fn answer_with_the_suite(env: &worker::Env) -> worker::Result<worker::Response> {
        const BINDING: &str = "DB";
        // No limit on the calls: the suite sends far more than one request may.
        let d1 = D1DatabaseService::new(env.d1(BINDING)?, BINDING, D1CallCount::new(), u64::MAX);
        run_conformance_with(&SuiteDatabase(d1), D1_DIFFERENCES).await;
        worker::Response::ok("every check of the shared database suite passed")
    }

    /// Cloudflare Worker `fetch` entrypoint: [`impresspress_cloudflare::run`]
    /// with this fixture's shape, or the shared database suite.
    #[worker::event(fetch)]
    async fn fetch_main(
        req: worker::Request,
        env: worker::Env,
        ctx: worker::Context,
    ) -> worker::Result<worker::Response> {
        let shape = env.var(SHAPE_VAR).map(|v| v.to_string()).map_err(|_| {
            worker::Error::RustError(format!("the {SHAPE_VAR} Worker var is not set"))
        })?;
        match shape.as_str() {
            "wafer-site" => impresspress_cloudflare::run(req, env, ctx, Ok, make_site_shaped).await,
            "wafer-site-init-reader" => {
                impresspress_cloudflare::run(req, env, ctx, with_init_reader, make_site_shaped)
                    .await
            }
            "impresspress-site" => {
                impresspress_cloudflare::run(req, env, ctx, Ok, |_wafer, _storage| Ok(())).await
            }
            "network-limits" => {
                let config = LimitsProbe::CONFIG.map(|(k, v)| (k.to_string(), v.to_string()));
                impresspress_cloudflare::run_with_config(
                    req,
                    env,
                    ctx,
                    config.into(),
                    with_limits_probe,
                    route_limits_probe,
                )
                .await
            }
            "d1-conformance" => answer_with_the_suite(&env).await,
            other => Err(worker::Error::RustError(format!(
                "{SHAPE_VAR} is {other:?}; expected \"wafer-site\", \"wafer-site-init-reader\", \
                 \"impresspress-site\", \"network-limits\" or \"d1-conformance\""
            ))),
        }
    }

    /// One-time isolate initialization before the first fetch event.
    /// Cloudflare Worker `scheduled` entrypoint of the `impresspress-site`
    /// shape, with the hooks its `fetch` passes. No other shape has a cron.
    #[worker::event(scheduled)]
    async fn scheduled_main(
        event: worker::ScheduledEvent,
        env: worker::Env,
        ctx: worker::ScheduleContext,
    ) {
        let shape = env.var(SHAPE_VAR).map(|v| v.to_string());
        assert_eq!(shape.ok().as_deref(), Some("impresspress-site"));
        impresspress_cloudflare::run_scheduled(event, env, ctx, Ok, |_wafer, _storage| Ok(())).await
    }

    #[worker::event(start)]
    fn start() {
        impresspress_cloudflare::init_isolate();
    }
}
