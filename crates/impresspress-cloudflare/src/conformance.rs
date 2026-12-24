//! Shared `DatabaseService` conformance wiring for the Cloudflare adapters.
//!
//! wafer-run ships a backend-agnostic conformance suite
//! ([`run_conformance_with`]) that drives every [`DatabaseService`] op against
//! a live service and asserts the concrete observable behavior — CRUD
//! round-trips, the full `FilterOp` surface, sorted / paginated / projected /
//! OR-grouped `list`, atomic `increment_field_where`, insert-then-update and
//! windowed-counter `upsert`, grouped aggregates, raw SQL, and schema
//! management. It is the anti-drift mechanism: an impl that silently no-ops or
//! fails-open on any single op fails an assertion instead of passing silently
//! (the failure mode that matters most here — a rate-limit `upsert` that never
//! increments limits *fails open*). wafer-run runs it on native SQLite and on
//! PostgreSQL, and `impresspress-browser` on sql.js.
//!
//! # The D1 adapter: the suite runs, in the Miniflare harness
//!
//! A D1 binding exists only inside the Workers runtime, so this crate's own
//! tests drive the adapter over fakes. The harness in
//! `scripts/miniflare-outage/` has a real one: its Worker runs the suite
//! through [`D1DatabaseService`] on Miniflare's local D1, as the scenario
//! `d1-conformance`, and CI runs that with the harness's other scenarios in
//! the `miniflare-outage` job.
//!
//! It declares what D1 does differently from the other backends
//! ([`D1_DIFFERENCES`]). The suite asserts those answers too, so it fails on
//! the day D1 gives others.
//!
//! Three operations are the harness's own: `ensure_schema_table`,
//! `schema_drop_table` and `schema_add_column`. This adapter refuses them,
//! because D1's schema belongs to the migrations, and the suite needs them to
//! set up its `conf_*` tables.
//!
//! # Only typechecked: the existence probe on D1, and the KV-cached wrapper
//!
//! Each `_*_is_conformable` fn below typechecks — for the real, shipping
//! `wasm32-unknown-unknown` target — the exact call a run would make: the
//! `&Adapter -> &dyn DatabaseService` coercion the suite requires, plus the
//! `.await`. If the trait surface drifts (a new required op, or a changed
//! signature) or a suite entry is removed/renamed/re-gated, this stops
//! compiling. Nothing more than that is checked for:
//!
//! - The strict existence-probe suite ([`run_existence_probe_conformance`]) on
//!   [`D1DatabaseService`]. It checks that a malformed answer to the
//!   table-exists probe (no row, `NULL`, text, a number other than 0 and 1) is
//!   an error and never reads as "no such table". It creates and drops a table
//!   through the same type whose `DbExec` it probes. This adapter has the
//!   `DbExec` but refuses both schema operations; the harness's Worker has
//!   those, but no `DbExec` of its own.
//! - [`KvCachedD1DatabaseService`]. It wraps `Arc<dyn DatabaseService>` (the
//!   inner D1 adapter) plus `Arc<dyn KvBackend>`. Its cache-specific logic
//!   (`classify_table`, `read_key`, `invalidate_keys`, the version-bump
//!   coalescing) is deliberately extracted to `impresspress-core` and unit-
//!   tested there natively (`impresspress_core::cache_key`,
//!   `impresspress_core::kv`). The conformance suite is orthogonal to that: it
//!   uses `conf_*` tables, which `classify_table` returns `None` for, so the
//!   wrapper is a pure pass-through to `inner` for every suite op — the suite
//!   would validate that forwarding is faithful. Smallest change that would
//!   run it: in the harness's Worker, wrap the live D1 adapter and a real (or
//!   in-memory) `KvBackend` and run the suite on the wrapper, with the same
//!   differences and the same three operations written out.
//!
//! This whole module is gated behind the off-by-default `conformance-check`
//! crate feature (which pulls in `wafer-core/conformance`), so the suite never
//! enters the production Worker wasm; the harness's Worker turns it on. CI
//! also checks it by itself, with `cargo check -p impresspress-cloudflare
//! --features conformance-check --target wasm32-unknown-unknown`. The functions
//! are never called.

use wafer_core::interfaces::database::{
    conformance::{
        run_conformance_with, run_existence_probe_conformance, DeclaredDifferences, WholeNumbers,
    },
    service::DatabaseService,
};

use crate::{database::D1DatabaseService, kv_cached_db::KvCachedD1DatabaseService};

/// What D1 does differently from the other backends, for the suite. Both are
/// D1's own: `batch()` gives one error for all of its statements, and a Worker
/// has no number but a floating-point one to bind.
pub const D1_DIFFERENCES: DeclaredDifferences = DeclaredDifferences {
    names_no_failed_statement: true,
    binds_as_floating_point: WholeNumbers::All,
};

/// Compile-time proof (never executed) that the D1 adapter is a valid argument
/// to the shared conformance suite and to the strict existence-probe suite,
/// which needs its `DbExec` as well. The first also runs, in the Miniflare
/// harness; the second is only typechecked. See the module doc.
async fn _d1_adapter_is_conformable(svc: &D1DatabaseService) {
    run_conformance_with(svc as &dyn DatabaseService, D1_DIFFERENCES).await;
    run_existence_probe_conformance(svc).await;
}

/// Compile-time proof (never executed) that the KV-cached wrapper is a valid
/// argument to the shared conformance suite. See the module doc.
async fn _kv_cached_adapter_is_conformable(svc: &KvCachedD1DatabaseService) {
    run_conformance_with(svc as &dyn DatabaseService, D1_DIFFERENCES).await;
}
