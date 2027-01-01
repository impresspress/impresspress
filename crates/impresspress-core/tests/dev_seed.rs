//! Seed-on-boot: importing generation 0 from a bundle the origin serves.
//!
//! Gated on `block-dev` for the same reason `dev_activation.rs` is: these
//! tests use the workspace half of the block (the `TestContext::with_dev*`
//! fixtures, the status route, `blocks_api`), which no build without that
//! feature compiles. The seed import itself is the runtime half's;
//! `tests/site_runtime.rs` drives it on the `site-runtime` build.
//!
//! The fetch seam is what makes this host-testable at all — the real source is
//! the service worker's own `fetch`, and `MapFetch` (from `dev::test_support`)
//! is the same contract backed by a `BTreeMap`, shared with
//! `tests/dev_data_snapshot.rs`.
#![cfg(feature = "block-dev")]

use std::{collections::BTreeSet, sync::Arc};

use impresspress_core::{
    blocks::{
        auth::{
            config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
            repo::{local_credentials, users},
            service::AuthServiceImpl,
            AUTH_BLOCK_ID,
        },
        dev::{
            activation::{self, ActivationIntent},
            artifacts, blobs,
            control::{DynamicBlockSpec, DynamicRoute, RouteAccessKind},
            data_snapshot, paths, publisher,
            repo::{self, generations::GenerationCause, runtime_state, seed_info},
            seed::{self, SandboxSeed, SeedBlock, SeedManifest},
            test_support::{
                dev_post, dev_with_accounts, fake_bypass_rules, hello_info, seed_file as file,
                FakeControl, MapFetch,
            },
            validation, workspace, DevShared,
        },
    },
    platform_state::user_roles,
    test_support::{anon_msg, output_http_status, FailingDbOpContext, TestContext},
};
use wafer_block::{Allowlist, BlockCapabilities, ServiceOp};
use wafer_core::{
    clients::{config, database as db, storage},
    interfaces::auth::service::AuthService as _,
};
use wafer_run::{AuthLevel, BlockEndpoint, BlockInfo};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

const INDEX: &[u8] = b"<h1>welcome</h1>";
const APP_JS: &[u8] = b"console.log('hi');\n";
const LIB_RS: &[u8] = b"// a guest\n";
const ARTIFACT: &[u8] = b"\0asm\x01\0\0\0";

fn hello_spec() -> DynamicBlockSpec {
    DynamicBlockSpec {
        name: "site/hello".to_string(),
        artifact_sha256: blobs::sha256_hex(ARTIFACT),
        routes: vec![DynamicRoute {
            prefix: "/b/hello/".to_string(),
            access: RouteAccessKind::Public,
        }],
        capabilities: wafer_block::BlockCapabilities::none(),
        wafer_guest_version: 0,
    }
}

/// A control whose `inspect` reports the shared `hello` guest — what the
/// bundle fixture below describes.
///
/// A seed import runs the four rules that read the guest's own report (name,
/// endpoints inside the route prefix, agent tool names, capabilities against
/// `requires`), so a fixture whose control reported nothing useful would
/// refuse every bundle below for a reason none of them is about. The declared
/// spec has to be exactly what those rules produce from `hello_info`, which is
/// why the endpoint is under `/b/hello/` and the name is `site/hello`.
fn hello_control() -> Arc<FakeControl> {
    let control = FakeControl::new();
    control.set_validated_info(hello_info("site/hello"));
    control
}

/// The standard fixture: a dev context and the control it was built over.
///
/// Both halves are needed because `seed::import` takes the control
/// explicitly — it is the runtime seam, and the context has no way to hand
/// one back. Binding them here keeps a test from importing through a control
/// that is not the one the block would rebuild through.
async fn fixture() -> (TestContext, Arc<FakeControl>) {
    let control = hello_control();
    let ctx = TestContext::with_dev(control.clone()).await;
    (ctx, control)
}

/// A two-file site plus one block with one source file.
fn manifest() -> SeedManifest {
    SeedManifest {
        schema_version: seed::SCHEMA_VERSION,
        source_generation: Some("gen-from-elsewhere".to_string()),
        site: vec![file("index.html", INDEX), file("assets/app.js", APP_JS)],
        blocks: vec![SeedBlock {
            spec: hello_spec(),
            sources: vec![file("src/lib.rs", LIB_RS)],
        }],
        data: None,
        sandbox: None,
    }
}

fn bundle() -> MapFetch {
    MapFetch::default()
        .with(&seed::site_url("index.html"), INDEX)
        .with(&seed::site_url("assets/app.js"), APP_JS)
        .with(&seed::artifact_url("hello"), ARTIFACT)
        .with(&seed::source_url("hello", "src/lib.rs"), LIB_RS)
}

const GUIDE: &[u8] = b"# Building the site\n\nWrite semantic HTML.\n";

fn guide_file() -> seed::SeedFile {
    seed::SeedFile {
        path: seed::GUIDE_PATH.to_string(),
        sha256: blobs::sha256_hex(GUIDE),
        size: GUIDE.len() as u64,
    }
}

const LLMS: &[u8] = b"# The sandbox\n\nBuild a website here.\n";

fn llms_file() -> seed::SeedFile {
    seed::SeedFile {
        path: seed::LLMS_PATH.to_string(),
        sha256: blobs::sha256_hex(LLMS),
        size: LLMS.len() as u64,
    }
}

fn sandbox() -> SandboxSeed {
    SandboxSeed {
        template: "blank".to_string(),
        suggested_prompt: "Build me a shop.".to_string(),
        guide: guide_file(),
        llms: llms_file(),
    }
}

fn manifest_with(sandbox: SandboxSeed) -> SeedManifest {
    SeedManifest {
        sandbox: Some(sandbox),
        ..manifest()
    }
}

/// [`bundle`] plus the two files a sandbox block names.
fn sandbox_bundle() -> MapFetch {
    bundle()
        .with(&seed::guide_url(seed::GUIDE_PATH), GUIDE)
        .with(&seed::llms_url(seed::LLMS_PATH), LLMS)
}

/// `files` as an origin serves them: with the manifest that describes them.
fn served(manifest: &SeedManifest, files: MapFetch) -> MapFetch {
    files.with(
        seed::MANIFEST_URL,
        &serde_json::to_vec(manifest).expect("serialize the manifest"),
    )
}

/// A fresh instance after its first start, which found `manifest` and `files`
/// on its origin.
async fn seeded(manifest: &SeedManifest, files: MapFetch) -> (TestContext, Arc<FakeControl>) {
    let (ctx, control) = fixture().await;
    seed::on_boot(&ctx, &ctx.dev_shared(), &served(manifest, files))
        .await
        .expect("boot")
        .expect("a fresh instance is seeded");
    (ctx, control)
}

/// Start a fresh instance on an origin that serves `manifest` and `bundle`,
/// and expect a refusal; nothing may have been stored.
async fn refused(manifest: &SeedManifest, bundle: &MapFetch) -> String {
    let (ctx, _control) = fixture().await;
    let err = seed::on_boot(&ctx, &ctx.dev_shared(), &served(manifest, bundle.clone()))
        .await
        .expect_err("refused");
    let ws = workspace::load(&ctx).await.expect("workspace");
    assert!(ws.files.is_empty(), "stored files: {:?}", ws.files.keys());
    assert_eq!(ws.blob_count, 0);
    assert_eq!(seed_info::read(&ctx).await.expect("read"), None);
    err
}

// ---------------------------------------------------------------------------
// The sandbox block
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_sandbox_block_is_recorded_for_the_reference_and_the_page() {
    let (ctx, _control) = seeded(&manifest_with(sandbox()), sandbox_bundle()).await;
    let info = seed_info::read(&ctx).await.expect("read").expect("a row");
    assert_eq!(info.template, "blank");
    assert_eq!(info.suggested_prompt, "Build me a shop.");
    assert_eq!(info.guide_markdown, std::str::from_utf8(GUIDE).unwrap());
    assert_eq!(
        info.llms_text.as_deref(),
        Some(std::str::from_utf8(LLMS).unwrap())
    );
}

/// What the recorded text is FOR: once the seed's generation is live, the
/// runtime serves the sandbox's `llms.txt` at the site path — the seed's
/// site has no such file — and the generation's own manifest still does not
/// name it, which is what keeps it out of an export.
#[tokio::test]
async fn a_seeded_sandbox_serves_its_llms_txt_without_owning_it_as_a_site_file() {
    let (ctx, _control) = fixture().await;
    let origin = served(&manifest_with(sandbox()), sandbox_bundle());
    let outcome = seed::on_boot(&ctx, &ctx.dev_shared(), &origin)
        .await
        .expect("boot")
        .expect("a fresh instance is seeded");
    assert_eq!(outcome.generation.site_files, Some(2));
    let row = repo::generations::get(&ctx, &outcome.generation.id)
        .await
        .expect("its row");
    assert!(
        !row.site_manifest_json.contains(seed::LLMS_PATH),
        "the sandbox's llms.txt is not a site file: {}",
        row.site_manifest_json
    );
    assert_eq!(
        ctx.storage_get("wafer-run/web", "site", seed::LLMS_PATH)
            .await
            .expect("published llms.txt"),
        LLMS.to_vec()
    );
    let ws = workspace::load(&ctx).await.expect("workspace");
    assert!(
        !ws.files.contains_key("site/llms.txt"),
        "{:?}",
        ws.files.keys()
    );
}

// ---------------------------------------------------------------------------
// The boot repair: an instance seeded before the bundle had an llms.txt
// ---------------------------------------------------------------------------

/// A live sandbox in the state a browser that visited BEFORE the bundle
/// carried `sandbox.llms` is in after migration 004: a seeded, active
/// generation, a `seed_info` row with a template, and neither a recorded
/// text nor the file in the published folder.
async fn seeded_before_llms() -> TestContext {
    let (ctx, _control) = seeded(&manifest_with(sandbox()), sandbox_bundle()).await;
    // Back to what the old importer and the old publisher left.
    let mut info = seed_info::read(&ctx).await.expect("read").expect("row");
    info.llms_text = None;
    seed_info::write(&ctx, &info)
        .await
        .expect("row without a text");
    seed_info::set_llms_published(&ctx, None)
        .await
        .expect("nothing published");
    wafer_core::clients::storage::delete(&ctx, &publisher::site_folder(), seed::LLMS_PATH)
        .await
        .expect("remove the published file");
    assert!(published_llms(&ctx).await.is_none());
    ctx
}

async fn published_llms(ctx: &TestContext) -> Option<Vec<u8>> {
    ctx.storage_get("wafer-run/web", "site", seed::LLMS_PATH)
        .await
        .ok()
}

/// What the static host serves an already-seeded instance: the manifest and
/// the one file the repair reads. Nothing else of the bundle is in it, so a
/// repair that fetched anything more would fail here.
fn repair_bundle() -> MapFetch {
    MapFetch::default()
        .with(
            seed::MANIFEST_URL,
            &serde_json::to_vec(&manifest_with(sandbox())).expect("manifest"),
        )
        .with(&seed::llms_url(seed::LLMS_PATH), LLMS)
}

/// The bug this exists for: a browser seeded before the deploy gets the file
/// on its next boot — recorded AND in the published folder, although no site
/// file changed and no generation was published.
#[tokio::test]
async fn a_sandbox_seeded_before_llms_txt_gets_it_on_the_next_boot() {
    let ctx = seeded_before_llms().await;
    let generations = repo::generations::list_recent(&ctx, 10)
        .await
        .expect("ledger")
        .len();

    assert_eq!(
        seed::repair_llms(&ctx, &repair_bundle()).await,
        Ok(seed::LlmsRepair::Recorded)
    );
    assert_eq!(published_llms(&ctx).await.as_deref(), Some(LLMS));
    let info = seed_info::read(&ctx).await.expect("read").expect("row");
    assert_eq!(
        info.llms_text.as_deref(),
        Some(std::str::from_utf8(LLMS).unwrap())
    );
    // The site itself is untouched: same generation, same entrypoint.
    assert_eq!(
        repo::generations::list_recent(&ctx, 10)
            .await
            .expect("ledger")
            .len(),
        generations
    );
    assert_eq!(
        ctx.storage_get("wafer-run/web", "site", "index.html")
            .await
            .expect("index"),
        INDEX.to_vec()
    );

    // Every boot after that reads one row and fetches nothing: a bundle with
    // nothing in it would fail any fetch.
    assert_eq!(
        seed::repair_llms(&ctx, &MapFetch::default()).await,
        Ok(seed::LlmsRepair::InPlace)
    );
}

/// Offline, or a host that fails: the boot goes on with the sandbox as it
/// was, nothing half-recorded, and the next boot tries again.
#[tokio::test]
async fn a_failed_repair_changes_nothing_and_the_next_boot_retries() {
    let ctx = seeded_before_llms().await;

    let err = seed::repair_llms(&ctx, &MapFetch::default())
        .await
        .expect_err("nothing can be fetched");
    assert!(err.contains(seed::MANIFEST_URL), "{err}");
    // A file that is not the one the manifest declares is not recorded either.
    let tampered = repair_bundle().with(&seed::llms_url(seed::LLMS_PATH), b"# Something else\n");
    let err = seed::repair_llms(&ctx, &tampered)
        .await
        .expect_err("the hash does not match");
    assert!(err.contains("/seed/llms.txt"), "{err}");

    let info = seed_info::read(&ctx).await.expect("read").expect("row");
    assert_eq!(info.llms_text, None);
    assert_eq!(info.template, "blank");
    assert!(published_llms(&ctx).await.is_none());
    assert_eq!(
        ctx.storage_get("wafer-run/web", "site", "index.html")
            .await
            .expect("the site is still served"),
        INDEX.to_vec()
    );

    assert_eq!(
        seed::repair_llms(&ctx, &repair_bundle()).await,
        Ok(seed::LlmsRepair::Recorded)
    );
    assert_eq!(published_llms(&ctx).await.as_deref(), Some(LLMS));
}

/// An origin redeployed with ANOTHER seed must not hand its `llms.txt` —
/// another framework's guide — to a browser seeded from the old one: once
/// recorded it would never be fetched again. Nothing is recorded, and a
/// later deploy of the right seed still repairs the instance.
#[tokio::test]
async fn a_bundle_for_another_template_records_nothing() {
    let ctx = seeded_before_llms().await;
    let mut other = sandbox();
    other.template = "bootstrap".to_string();
    let other_llms: &[u8] = b"# The bootstrap sandbox\n";
    other.llms = seed::SeedFile {
        path: seed::LLMS_PATH.to_string(),
        sha256: blobs::sha256_hex(other_llms),
        size: other_llms.len() as u64,
    };
    let redeployed = MapFetch::default()
        .with(
            seed::MANIFEST_URL,
            &serde_json::to_vec(&manifest_with(other)).expect("manifest"),
        )
        .with(&seed::llms_url(seed::LLMS_PATH), other_llms);

    let err = seed::repair_llms(&ctx, &redeployed)
        .await
        .expect_err("another seed's text");
    assert!(
        err.contains("\"bootstrap\"") && err.contains("\"blank\""),
        "{err}"
    );
    let info = seed_info::read(&ctx).await.expect("read").expect("row");
    assert_eq!(info.llms_text, None);
    assert!(published_llms(&ctx).await.is_none());

    assert_eq!(
        seed::repair_llms(&ctx, &repair_bundle()).await,
        Ok(seed::LlmsRepair::Recorded)
    );
    assert_eq!(published_llms(&ctx).await.as_deref(), Some(LLMS));
}

/// A boot that recorded the text and died before publishing it is finished
/// by the next one — without fetching again.
#[tokio::test]
async fn a_text_recorded_but_never_published_is_published_by_the_next_boot() {
    let ctx = seeded_before_llms().await;
    seed_info::record_llms_text(&ctx, std::str::from_utf8(LLMS).unwrap())
        .await
        .expect("record");
    assert_eq!(
        seed::repair_llms(&ctx, &MapFetch::default()).await,
        Ok(seed::LlmsRepair::Published)
    );
    assert_eq!(published_llms(&ctx).await.as_deref(), Some(LLMS));
}

/// An instance whose seed had no sandbox block — an exported site — is owed
/// no sandbox text, and its boot fetches nothing to find that out.
#[tokio::test]
async fn an_instance_that_is_not_a_sandbox_fetches_nothing() {
    let (ctx, _control) = seeded(&manifest(), bundle()).await;
    // `MapFetch::default()` fails every fetch, so `Ok` means none was made —
    // and a bundle that DOES carry one is not read either.
    assert_eq!(
        seed::repair_llms(&ctx, &MapFetch::default()).await,
        Ok(seed::LlmsRepair::NotASandbox)
    );
    assert_eq!(
        seed::repair_llms(&ctx, &repair_bundle()).await,
        Ok(seed::LlmsRepair::NotASandbox)
    );
    assert!(published_llms(&ctx).await.is_none());
    assert_eq!(seed_info::read(&ctx).await.expect("read"), None);
}

#[tokio::test]
async fn an_llms_txt_not_in_the_bundle_is_refused() {
    let bundle = bundle().with(&seed::guide_url(seed::GUIDE_PATH), GUIDE);
    let err = refused(&manifest_with(sandbox()), &bundle).await;
    assert!(err.contains("/seed/llms.txt"), "{err}");
}

#[tokio::test]
async fn an_llms_txt_that_is_not_the_declared_bytes_is_refused() {
    let bundle = bundle()
        .with(&seed::guide_url(seed::GUIDE_PATH), GUIDE)
        .with(
            &seed::llms_url(seed::LLMS_PATH),
            b"# Another sandbox\n\nBuild a website.\n\n",
        );
    let err = refused(&manifest_with(sandbox()), &bundle).await;
    assert!(err.contains("/seed/llms.txt"), "{err}");
}

#[tokio::test]
async fn an_llms_txt_under_another_name_is_refused() {
    let mut declared = sandbox();
    declared.llms.path = "site/llms.txt".to_string();
    let err = refused(&manifest_with(declared), &sandbox_bundle()).await;
    assert!(err.contains("sandbox.llms"), "{err}");
}

#[tokio::test]
async fn a_bundle_without_a_sandbox_block_records_nothing() {
    let (ctx, _control) = seeded(&manifest(), bundle()).await;
    assert_eq!(seed_info::read(&ctx).await.expect("read"), None);
}

/// A bundle whose sandbox block is fine but whose data snapshot is refused
/// leaves no `seed_info` row ([`refused`] looks for one), or the page would
/// offer a template's prompt and the reference its guide for a seed that never
/// imported.
#[tokio::test]
async fn a_refusal_after_the_sandbox_block_checks_out_records_no_row() {
    let data: &[u8] = b"{\"tables\":[]}";
    let declared = seed::SeedFile {
        path: "data.json".to_string(),
        sha256: blobs::sha256_hex(b"some other snapshot"),
        size: data.len() as u64,
    };
    let manifest = SeedManifest {
        data: Some(declared),
        ..manifest_with(sandbox())
    };
    let bundle = sandbox_bundle().with(&seed::data_url("data.json"), data);
    let err = refused(&manifest, &bundle).await;
    assert!(err.contains("hashes to"), "{err}");
}

#[tokio::test]
async fn a_guide_over_the_limit_is_refused_before_anything_is_stored() {
    let mut declared = sandbox();
    declared.guide.size = (seed::MAX_GUIDE_BYTES + 1) as u64;
    let err = refused(&manifest_with(declared), &sandbox_bundle()).await;
    assert!(
        err.contains("/seed/guide.md") && err.contains("limit"),
        "{err}"
    );
}

#[tokio::test]
async fn a_guide_not_in_the_bundle_is_refused() {
    let err = refused(&manifest_with(sandbox()), &bundle()).await;
    assert!(err.contains("/seed/guide.md"), "{err}");
}

#[tokio::test]
async fn a_guide_that_is_not_utf8_is_refused() {
    let bytes: &[u8] = b"# Guide\n\xff\xfe";
    let mut declared = sandbox();
    declared.guide.sha256 = blobs::sha256_hex(bytes);
    declared.guide.size = bytes.len() as u64;
    let bundle = bundle().with(&seed::guide_url(seed::GUIDE_PATH), bytes);
    let err = refused(&manifest_with(declared), &bundle).await;
    assert!(err.contains("UTF-8"), "{err}");
}

#[tokio::test]
async fn a_template_name_that_is_not_a_block_name_is_refused() {
    let mut declared = sandbox();
    declared.template = "Boot strap".to_string();
    let err = refused(&manifest_with(declared), &sandbox_bundle()).await;
    assert!(err.contains("sandbox.template"), "{err}");
}

#[tokio::test]
async fn a_prompt_over_the_limit_is_refused() {
    let mut declared = sandbox();
    declared.suggested_prompt = "x".repeat(seed::MAX_PROMPT_BYTES + 1);
    let err = refused(&manifest_with(declared), &sandbox_bundle()).await;
    assert!(err.contains("suggested_prompt"), "{err}");
}

#[tokio::test]
async fn a_guide_not_named_guide_md_is_refused() {
    let mut declared = sandbox();
    declared.guide.path = "README.md".to_string();
    let bundle = bundle().with(&seed::guide_url("README.md"), GUIDE);
    let err = refused(&manifest_with(declared), &bundle).await;
    assert!(err.contains("guide.md"), "{err}");
}

/// The field is additive: a manifest written before it existed parses, and
/// a manifest without it serializes `null` (what every export writes).
#[test]
fn the_sandbox_field_is_optional_in_both_directions() {
    let value = serde_json::to_value(manifest()).expect("serialize");
    assert!(value["sandbox"].is_null());
    let mut without = value;
    without.as_object_mut().unwrap().remove("sandbox");
    let parsed: SeedManifest = serde_json::from_value(without).expect("parse without the field");
    assert!(parsed.sandbox.is_none());
    let round: SeedManifest =
        serde_json::from_value(serde_json::to_value(manifest_with(sandbox())).unwrap())
            .expect("round trip");
    assert_eq!(round.sandbox.expect("sandbox").template, "blank");
}

// ---------------------------------------------------------------------------
// The happy path
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_seed_bundle_becomes_the_workspace_and_generation_zero() {
    let (ctx, control) = fixture().await;

    let intent = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &bundle(),
    )
    .await
    .expect("import")
    .expect("a fresh instance imports");

    // The workspace holds every file, at its workspace-relative path.
    let ws = workspace::load(&ctx).await.expect("workspace");
    let paths: Vec<&str> = ws.files.keys().map(String::as_str).collect();
    assert_eq!(
        paths,
        vec![
            "blocks/hello/src/lib.rs",
            "site/assets/app.js",
            "site/index.html",
        ]
    );
    assert_eq!(ws.blob_count, 3);
    assert_eq!(
        ws.blob_bytes,
        (INDEX.len() + APP_JS.len() + LIB_RS.len()) as u64
    );

    // Every blob and the artifact are stored under the hash the manifest named.
    assert_eq!(
        blobs::get(&ctx, &blobs::sha256_hex(INDEX))
            .await
            .expect("blob"),
        INDEX.to_vec()
    );
    assert_eq!(
        artifacts::get(&ctx, &blobs::sha256_hex(ARTIFACT))
            .await
            .expect("artifact"),
        ARTIFACT.to_vec()
    );

    // The returned manifest is staged — the site half is the workspace's
    // `site/` entries with the prefix stripped, the block half is the spec.
    let ActivationIntent::Seed {
        manifest: generation,
        ..
    } = &intent
    else {
        panic!("a seed is activated as one: {intent:?}");
    };
    assert_eq!(generation.generation_id, "");
    assert_eq!(generation.parent_id, None);
    let site: Vec<&str> = generation
        .site
        .files
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    assert_eq!(site, vec!["assets/app.js", "index.html"]);
    assert_eq!(generation.blocks.len(), 1);
    assert_eq!(generation.blocks[0].name, "site/hello");

    // Once the generation is staged, a seeded artifact is recorded in the
    // builds table like a compiled one. That table is the index `dev_status`
    // reports the artifact store from and the one the collector deletes a row
    // from when it reclaims the bytes, so an artifact missing from it is an
    // artifact the sandbox cannot see.
    activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::Seed,
        intent,
        activation::Maintenance::Inline,
    )
    .await
    .expect("activate the seed");
    let build = repo::builds::latest_valid_for_artifact(&ctx, &blobs::sha256_hex(ARTIFACT))
        .await
        .expect("lookup")
        .expect("the seeded artifact has an accepted build row");
    assert_eq!(build.block_name, "site/hello");
    assert_eq!(build.artifact_bytes, ARTIFACT.len() as u64);
    // Never left staged: `staged` is the collector's "a compile is still
    // coming" marker, and none is.
    assert!(repo::builds::list_in_flight(&ctx)
        .await
        .expect("list")
        .is_empty());
}

/// The whole point of the import: what it returns activates through the
/// ordinary queue as generation 0, publishing the site.
#[tokio::test]
async fn the_imported_generation_activates_as_generation_zero() {
    let (ctx, control) = fixture().await;
    let shared = ctx.dev_shared();

    let intent = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &bundle(),
    )
    .await
    .expect("import")
    .expect("fresh");
    let outcome = activation::request(
        &ctx,
        &shared,
        GenerationCause::Seed,
        intent,
        activation::Maintenance::Inline,
    )
    .await
    .expect("activate the seed");

    assert_eq!(
        outcome.generation.parent_id, None,
        "generation 0 has no parent"
    );
    assert_eq!(outcome.generation.site_files, Some(2));
    assert_eq!(outcome.generation.blocks, Some(1));
    assert_eq!(
        ctx.storage_get("wafer-run/web", "site", "index.html")
            .await
            .expect("published index"),
        INDEX.to_vec()
    );
    // The block set reached the host exactly once, as the runtime rebuild.
    let rebuilds = control.rebuilds();
    assert_eq!(rebuilds.len(), 1);
    assert_eq!(rebuilds[0].len(), 1);
    assert_eq!(rebuilds[0][0].name, "site/hello");

    // And the instance is no longer fresh, so a re-import is a no-op.
    assert_eq!(
        seed::readiness(&ctx).await.expect("readiness"),
        seed::Readiness::Seeded
    );
    assert!(seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &bundle()
    )
    .await
    .expect("second import")
    .is_none());
}

// ---------------------------------------------------------------------------
// Freshness
// ---------------------------------------------------------------------------

/// A seed must never overwrite a workspace someone has edited. An instance
/// that has published anything is not fresh, and the import is a no-op — not
/// an error, because this runs on every boot.
#[tokio::test]
async fn a_second_import_on_a_non_fresh_instance_is_a_no_op() {
    let (ctx, control) = fixture().await;
    seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &bundle(),
    )
    .await
    .expect("first import")
    .expect("fresh");
    // The first import wrote the workspace but staged nothing, so freshness
    // is still decided by the ledger — publish, then re-check.
    activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::SiteWrite,
        ActivationIntent::SiteOnly,
        activation::Maintenance::Inline,
    )
    .await
    .expect("publish");

    assert!(seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &bundle()
    )
    .await
    .expect("second import")
    .is_none());
}

/// A generation that only ever *failed* still means "something has been staged
/// here", so the instance is not fresh — re-seeding over a workspace whose
/// first publish failed would delete whatever the user wrote next.
#[tokio::test]
async fn a_failed_generation_still_makes_an_instance_non_fresh() {
    let (ctx, control) = fixture().await;
    repo::generations::insert(
        &ctx,
        &repo::generations::NewGeneration {
            id: repo::new_id(),
            parent_id: None,
            cause: GenerationCause::SiteWrite,
            brought_by: None,
            site_manifest_json: r#"{"files":[]}"#.to_string(),
            block_manifest_json: "[]".to_string(),
            manifest_sha256: "aa".to_string(),
        },
    )
    .await
    .expect("stage");

    assert_eq!(
        runtime_state::read(&ctx)
            .await
            .expect("journal")
            .active_generation_id,
        None,
        "nothing is active — freshness must not rest on that alone"
    );
    assert_eq!(
        seed::readiness(&ctx).await.expect("readiness"),
        seed::Readiness::Seeded
    );
    assert!(seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &bundle()
    )
    .await
    .expect("import")
    .is_none());
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

#[tokio::test]
async fn content_that_does_not_match_its_declared_hash_is_refused() {
    let (ctx, control) = fixture().await;
    let tampered = bundle().with(&seed::site_url("assets/app.js"), b"alert('gotcha')");

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &tampered,
    )
    .await
    .expect_err("a hash mismatch must refuse the import");
    assert!(
        error.contains("assets/app.js") && error.contains("hashes to"),
        "{error}"
    );
    assert!(
        workspace::load(&ctx)
            .await
            .expect("workspace")
            .files
            .is_empty(),
        "a refused import leaves no workspace behind"
    );
}

#[tokio::test]
async fn an_artifact_that_does_not_match_its_declared_hash_is_refused() {
    let (ctx, control) = fixture().await;
    let tampered = bundle().with(&seed::artifact_url("hello"), b"\0asm\x01\0\0\0different");

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &tampered,
    )
    .await
    .expect_err("a hash mismatch must refuse the import");
    assert!(
        error.contains("/seed/blocks/hello.wasm") && error.contains("site/hello"),
        "{error}"
    );
}

/// The artifact size limit exists to bound what the artifact store holds, and
/// a bundle that arrived over the network is no more entitled to exceed it
/// than one that arrived over `POST /b/dev/api/builds/stage`.
#[tokio::test]
async fn an_oversized_artifact_is_refused_and_never_stored() {
    let (ctx, control) = fixture().await;
    let huge = vec![0u8; validation::MAX_ARTIFACT_BYTES + 1];
    let mut manifest = manifest();
    manifest.blocks[0].spec.artifact_sha256 = blobs::sha256_hex(&huge);
    let bundle = bundle().with(&seed::artifact_url("hello"), &huge);

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle,
    )
    .await
    .expect_err("an oversized artifact must refuse the import");
    assert!(
        error.contains("artifact is at least") && error.contains("/seed/blocks/hello.wasm"),
        "{error}"
    );
    // Refused beside the hash check and before the `put`: the store never saw
    // it, and neither did the workspace.
    assert!(!artifacts::exists(&ctx, &blobs::sha256_hex(&huge))
        .await
        .expect("exists"));
    assert!(workspace::load(&ctx)
        .await
        .expect("workspace")
        .files
        .is_empty());
}

#[tokio::test]
async fn a_size_that_does_not_match_the_content_is_refused() {
    let (ctx, control) = fixture().await;
    let mut manifest = manifest();
    manifest.site[0].size += 1;

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle(),
    )
    .await
    .expect_err("a size mismatch must refuse the import");
    assert!(
        error.contains("index.html") && error.contains("bytes"),
        "{error}"
    );
}

/// A manifest declares no content type: what a file is served as is a
/// function of its path. A bundle exported before that change declares one
/// on every entry; it is read and dropped, so the bundle imports, and the
/// files land with the types their paths derive whatever it declared.
#[tokio::test]
async fn a_declared_content_type_is_ignored() {
    let (ctx, control) = fixture().await;
    let mut value = serde_json::to_value(manifest()).expect("serialize");
    for entry in value["site"].as_array_mut().expect("site") {
        entry["content_type"] = serde_json::json!("image/png");
    }
    let manifest: SeedManifest = serde_json::from_value(value).expect("a legacy manifest reads");
    seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle(),
    )
    .await
    .expect("import")
    .expect("fresh");
    let ws = workspace::load(&ctx).await.expect("workspace");
    assert_eq!(
        ws.get("site/index.html").expect("entry").content_type(),
        "text/html; charset=utf-8"
    );
}

/// The path check runs before the fetch, so a traversing entry is refused for
/// *being* a traversal rather than merely for being unfetchable — the bundle
/// here carries the file, so the only thing that can refuse it is the rule.
#[tokio::test]
async fn a_path_that_escapes_the_workspace_is_refused() {
    let (ctx, control) = fixture().await;
    let mut manifest = manifest();
    manifest.site[0].path = "../../elsewhere.html".to_string();
    let bundle = bundle().with(&seed::site_url("../../elsewhere.html"), INDEX);

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle,
    )
    .await
    .expect_err("a traversing path must refuse the import");
    assert!(
        error.contains("site/../../elsewhere.html") && error.contains(r#"segment "..""#),
        "{error}"
    );
}

#[tokio::test]
async fn a_file_the_bundle_does_not_carry_is_refused() {
    let (ctx, control) = fixture().await;
    // Everything the manifest names except one site file. Built up rather
    // than derived from `bundle()` because the point is precisely which entry
    // is missing: the artifacts are fetched and inspected before any site
    // file is stored, so a bundle missing the artifact would be refused for
    // the artifact and this test would no longer be about a site file at all.
    let incomplete = MapFetch::default()
        .with(&seed::site_url("index.html"), INDEX)
        .with(&seed::artifact_url("hello"), ARTIFACT)
        .with(&seed::source_url("hello", "src/lib.rs"), LIB_RS);

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &incomplete,
    )
    .await
    .expect_err("a missing file must refuse the import");
    assert!(error.contains("assets/app.js"), "{error}");
}

/// The other half of the same rule, now that the artifact is fetched first: a
/// bundle whose manifest names a block but does not carry its module is
/// refused for the module, by name.
#[tokio::test]
async fn a_block_artifact_the_bundle_does_not_carry_is_refused() {
    let (ctx, control) = fixture().await;
    let incomplete = MapFetch::default()
        .with(&seed::site_url("index.html"), INDEX)
        .with(&seed::site_url("assets/app.js"), APP_JS);

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &incomplete,
    )
    .await
    .expect_err("a missing artifact must refuse the import");
    assert!(error.contains("/seed/blocks/hello.wasm"), "{error}");
    // And nothing was stored: the artifacts are fetched before the first
    // site file lands in the workspace.
    assert!(workspace::load(&ctx)
        .await
        .expect("workspace")
        .files
        .is_empty());
}

#[tokio::test]
async fn a_bundle_from_another_schema_version_is_refused() {
    let (ctx, control) = fixture().await;
    let mut manifest = manifest();
    manifest.schema_version = seed::SCHEMA_VERSION + 1;

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle(),
    )
    .await
    .expect_err("an unknown schema version must refuse the import");
    assert!(error.contains("schema_version"), "{error}");
}

/// wafer-run refuses `_` in a block-name segment, so a bundle carrying one
/// describes a block this runtime could never register. The bundle here is
/// complete under the offending name, so the *only* thing that can refuse it
/// is the name rule.
#[tokio::test]
async fn a_block_name_that_cannot_be_registered_is_refused() {
    let (ctx, control) = fixture().await;
    let mut manifest = manifest();
    manifest.blocks[0].spec.name = "site/my_shop".to_string();
    let bundle = bundle()
        .with(&seed::artifact_url("my_shop"), ARTIFACT)
        .with(&seed::source_url("my_shop", "src/lib.rs"), LIB_RS);

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle,
    )
    .await
    .expect_err("an unregisterable block name must refuse the import");
    assert!(
        error.contains("site/my_shop") && error.contains("cannot be registered"),
        "{error}"
    );
    assert!(error.contains("name-format"), "{error}");
}

/// A seed's capabilities are granted verbatim by `load_guest`, so §6.5 has to
/// hold on this entry point exactly as it does on staging. `/seed/` is a
/// service-worker *bypass* prefix and §10.1 makes exports deliberately
/// re-importable, so the bundle is not necessarily one this instance wrote.
#[tokio::test]
async fn a_seeded_block_reaching_outside_its_namespace_is_refused() {
    for (label, capabilities, code) in [
        (
            "a collection in someone else's namespace",
            BlockCapabilities {
                collections: Allowlist::Only(BTreeSet::from([
                    "impresspress__auth__users".to_string()
                ])),
                ..BlockCapabilities::none()
            },
            "cap-collection",
        ),
        (
            "raw SQL",
            BlockCapabilities {
                raw_sql: true,
                ..BlockCapabilities::none()
            },
            "cap-raw-sql",
        ),
        (
            "an unrestricted storage allowlist",
            BlockCapabilities {
                storage_folders: Allowlist::Any,
                ..BlockCapabilities::none()
            },
            "cap-folder",
        ),
        (
            "network access",
            BlockCapabilities {
                network: Allowlist::Only(BTreeSet::from(["evil.example".to_string()])),
                ..BlockCapabilities::none()
            },
            "cap-network",
        ),
    ] {
        let (ctx, control) = fixture().await;
        let mut manifest = manifest();
        manifest.blocks[0].spec.capabilities = capabilities;

        let Err(error) = seed::import(
            &ctx,
            control.as_ref(),
            &fake_bypass_rules(),
            paths::MAX_BLOCKS,
            &manifest,
            &bundle(),
        )
        .await
        else {
            panic!("{label} must refuse the import");
        };
        assert!(error.contains("site/hello"), "{label}: {error}");
        assert!(error.contains(code), "{label}: {error}");

        // Refused before anything was fetched: the workspace must not carry
        // half a bundle whose block was never going to be admitted.
        assert!(
            workspace::load(&ctx)
                .await
                .expect("workspace")
                .files
                .is_empty(),
            "{label}: nothing may be stored by a refused import"
        );
    }
}

/// The route half of the same gate: a seeded spec may not claim a prefix its
/// name does not produce, and two seeded blocks may not claim one prefix.
#[tokio::test]
async fn a_seeded_block_claiming_someone_elses_route_is_refused() {
    let (ctx, control) = fixture().await;
    let mut manifest = manifest();
    manifest.blocks[0].spec.routes = vec![DynamicRoute {
        prefix: "/admin/".to_string(),
        access: RouteAccessKind::Public,
    }];

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle(),
    )
    .await
    .expect_err("a route claim outside the block's own prefix must refuse the import");
    assert!(error.contains("route-prefix"), "{error}");
}

/// Two paths carrying the same asset cost one blob and are charged once — the
/// same rule the files API follows, and the one the workspace quota rests on.
#[tokio::test]
async fn identical_content_at_two_paths_is_stored_once() {
    let (ctx, control) = fixture().await;
    let mut manifest = manifest();
    manifest.site.push(file("copy.html", INDEX));
    let bundle = bundle().with(&seed::site_url("copy.html"), INDEX);

    seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle,
    )
    .await
    .expect("import")
    .expect("fresh");

    let ws = workspace::load(&ctx).await.expect("workspace");
    assert_eq!(ws.files.len(), 4);
    assert_eq!(ws.blob_count, 3, "the duplicate is not a second blob");
    assert_eq!(
        ws.blob_bytes,
        (INDEX.len() + APP_JS.len() + LIB_RS.len()) as u64
    );
}

/// The URL layout is design §10.1's, and both halves of the bundle read it
/// from here — a layout spelled at two sites is one that can be spelled two
/// different ways.
#[test]
fn the_bundle_layout_is_stated_once() {
    assert_eq!(seed::MANIFEST_URL, "/seed/manifest.json");
    assert_eq!(seed::site_url("assets/app.js"), "/seed/site/assets/app.js");
    assert_eq!(seed::artifact_url("hello"), "/seed/blocks/hello.wasm");
    assert_eq!(
        seed::source_url("hello", "src/lib.rs"),
        "/seed/blocks/hello/src/lib.rs"
    );
    assert_eq!(seed::short_name("site/hello"), "hello");
    assert_eq!(seed::short_name("hello"), "hello");
    assert_eq!(seed::guide_url(seed::GUIDE_PATH), "/seed/guide.md");
    assert_eq!(seed::llms_url(seed::LLMS_PATH), "/seed/llms.txt");
}

// ---------------------------------------------------------------------------
// The rules that need the guest's own report
// ---------------------------------------------------------------------------

/// A seeded artifact is INSPECTED, and the four rules that read the guest's
/// own `BlockInfo` are applied to what it reports.
///
/// The bundle here is otherwise perfect — the manifest declares `site/hello`,
/// the artifact hashes as declared, every file is carried — and the only
/// thing wrong is that the module calls itself something else. Nothing in
/// `validate_spec` can see that: the declared spec is self-consistent, and
/// the mismatch exists only between the manifest and the module. Before the
/// importer had a `RuntimeControl` this bundle imported cleanly and the
/// runtime then registered a guest under a name it does not answer to.
#[tokio::test]
async fn a_seeded_block_whose_module_reports_another_name_is_refused() {
    let control = FakeControl::new();
    control.set_validated_info(BlockInfo::new(
        "site/imposter",
        "0.1.0",
        "http-handler@v1",
        "not hello",
    ));
    let ctx = TestContext::with_dev(control.clone()).await;

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &bundle(),
    )
    .await
    .expect_err("a guest that reports another name must refuse the import");
    assert!(error.contains("name-mismatch"), "{error}");
    assert!(error.contains("site/imposter"), "{error}");
    // Refused before anything was stored: the artifacts are fetched and
    // inspected ahead of the first workspace write.
    assert!(workspace::load(&ctx)
        .await
        .expect("workspace")
        .files
        .is_empty());
    assert!(!artifacts::exists(&ctx, &blobs::sha256_hex(ARTIFACT))
        .await
        .expect("exists"));
}

/// The endpoint rule, from the same report: a guest may only declare
/// endpoints under the one prefix its name produces.
#[tokio::test]
async fn a_seeded_block_declaring_an_endpoint_outside_its_prefix_is_refused() {
    let control = FakeControl::new();
    control.set_validated_info(
        BlockInfo::new("site/hello", "0.1.0", "http-handler@v1", "hello").endpoints(vec![
            BlockEndpoint::get("/b/admin/api/users")
                .auth(AuthLevel::Public)
                .summary("not mine"),
        ]),
    );
    let ctx = TestContext::with_dev(control.clone()).await;

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &bundle(),
    )
    .await
    .expect_err("an endpoint outside the block's prefix must refuse the import");
    assert!(error.contains("endpoint-outside-routes"), "{error}");
}

/// The manifest is a description of its own artifact, not a second, separate
/// grant. A bundle whose spec asks for capabilities the module does not
/// declare is refused even though BOTH halves would pass their own rules in
/// isolation — `collections: Only(["site__hello__notes"])` is inside the
/// block's own namespace, so `validate_spec` accepts it; the module simply
/// never asked for it.
#[tokio::test]
async fn a_seeded_spec_that_grants_more_than_the_module_asks_for_is_refused() {
    let (ctx, control) = fixture().await;
    let mut manifest = manifest();
    manifest.blocks[0].spec.capabilities = BlockCapabilities {
        collections: Allowlist::Only(BTreeSet::from(["site__hello__notes".to_string()])),
        ..BlockCapabilities::none()
    };

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle(),
    )
    .await
    .expect_err("a spec the module does not report must refuse the import");
    assert!(
        error.contains("does not report") && error.contains("site/hello"),
        "{error}"
    );
    assert!(error.contains("site__hello__notes"), "{error}");
}

/// The other direction of the same equality: the module declares a
/// capability the manifest does not carry. Refused too — the check is that
/// the two describe one block, not only that the manifest asks for no more.
#[tokio::test]
async fn a_module_that_asks_for_more_than_the_seeded_spec_is_refused() {
    let mut info = hello_info("site/hello");
    info.capabilities = Some(BlockCapabilities {
        collections: Allowlist::Only(BTreeSet::from(["site__hello__notes".to_string()])),
        ..BlockCapabilities::none()
    });
    let control = FakeControl::new();
    control.set_validated_info(info);
    let ctx = TestContext::with_dev(control.clone()).await;

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &bundle(),
    )
    .await
    .expect_err("a module declaring more than its spec must refuse the import");
    assert!(
        error.contains("does not report") && error.contains("site/hello"),
        "{error}"
    );
    assert!(error.contains("site__hello__notes"), "{error}");
}

/// A bundle exported with a hyphenated block that still claims the hyphen
/// spelling (`site__my-shop__*`) is refused on import: that spelling is read
/// and written as `site__myshop__*`, another block's tables.
#[tokio::test]
async fn a_seeded_hyphenated_block_claiming_the_hyphen_spelling_is_refused() {
    let (ctx, control) = fixture().await;
    let mut manifest = manifest();
    let spec = &mut manifest.blocks[0].spec;
    spec.name = "site/my-shop".to_string();
    spec.routes[0].prefix = "/b/my-shop/".to_string();
    spec.capabilities = BlockCapabilities {
        collections: Allowlist::Only(BTreeSet::from(["site__my-shop__notes".to_string()])),
        ..BlockCapabilities::none()
    };
    let bundle = bundle()
        .with(&seed::artifact_url("my-shop"), ARTIFACT)
        .with(&seed::source_url("my-shop", "src/lib.rs"), LIB_RS);

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle,
    )
    .await
    .expect_err("the hyphen spelling must refuse the import");
    assert!(error.contains("cap-collection"), "{error}");
    assert!(error.contains("site__my-shop__notes"), "{error}");
}

/// The seeded build row records the guest's own `BlockInfo`, exactly as
/// `blocks_api::stage` does.
///
/// Not bookkeeping: `blocks_api::claimed_tool_names` reads the stored
/// `BlockInfo` of every block in the active generation and refuses the whole
/// stage when one cannot be read. A `"null"` here — which is what a seed
/// wrote before the importer had a control — meant a seeded instance could
/// never compile a block of its own. `tests/dev_blocks.rs` drives that end to
/// end; this pins the row the rule reads.
#[tokio::test]
async fn a_seeded_build_row_records_the_block_info_the_guest_reported() {
    let (ctx, control) = seeded(&manifest(), bundle()).await;

    let build = repo::builds::latest_valid_for_artifact(&ctx, &blobs::sha256_hex(ARTIFACT))
        .await
        .expect("lookup")
        .expect("row");
    let stored: BlockInfo =
        serde_json::from_str(&build.block_info_json).expect("the row carries a readable BlockInfo");
    assert_eq!(stored.name, "site/hello");
    assert_eq!(stored.endpoints.len(), 1);
    assert_eq!(stored.endpoints[0].path, "/b/hello/");
    // And it was read out of the module rather than invented: the fixture's
    // control was asked once per seeded block.
    assert_eq!(control.inspections(), 1);
}

/// The staging path refuses a module built against a different guest SDK
/// version before it executes it (`blocks_api::handle_stage`), and a
/// seed is the other way a module reaches this runtime. The failure the gate
/// prevents is a trap inside wasmi during the boot activation — the one boot
/// that can least explain itself — and §10.1 makes exports deliberately
/// re-importable by someone who did not write them, so the two paths have to
/// apply the same rule.
#[tokio::test]
async fn a_block_built_against_a_different_guest_version_is_refused() {
    let (ctx, control) = fixture().await;
    let mut manifest = manifest();
    manifest.blocks[0].spec.wafer_guest_version = 99;

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle(),
    )
    .await
    .expect_err("a stale guest module must refuse the import");
    // The staging path's code, with the import's own remedy: there is no
    // compiler session or workspace page to reload here.
    assert!(error.contains("wafer-guest-version"), "{error}");
    assert!(error.contains("version 99"), "{error}");
    assert!(error.contains("site/hello"), "{error}");
    assert!(!error.contains("reload"), "{error}");
    // Refused before anything was fetched, let alone stored: the version is
    // knowable from the manifest.
    assert_eq!(control.inspections(), 0);
    assert!(workspace::load(&ctx)
        .await
        .expect("workspace")
        .files
        .is_empty());
}

/// Zero is "no version reported" on both paths — a compile from a compiler
/// session with no guest crate records `0`, and an export carries it forward.
/// It is not a mismatch, and refusing it would make every such bundle
/// unimportable.
#[tokio::test]
async fn a_block_that_reports_no_guest_version_still_imports() {
    let (ctx, control) = fixture().await;
    let mut manifest = manifest();
    manifest.blocks[0].spec.wafer_guest_version = 0;

    seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest,
        &bundle(),
    )
    .await
    .expect("a bundle that reports no version must still import")
    .expect("fresh");
}

// ---------------------------------------------------------------------------
// A refused import, where the site's own admin can see it
// ---------------------------------------------------------------------------

/// The variables row the refusal wrote, if there is one.
async fn recorded_seed_error_row(
    ctx: &TestContext,
) -> Option<wafer_core::clients::database::Record> {
    let rows = db::list_all(ctx, "impresspress__admin__variables", vec![])
        .await
        .expect("list variables");
    rows.into_iter()
        .find(|row| row.data.get("key").and_then(|v| v.as_str()) == Some(seed::SEED_ERROR_KEY))
}

/// The message the variables row carries, if there is one.
async fn recorded_seed_error(ctx: &TestContext) -> Option<String> {
    recorded_seed_error_row(ctx).await.map(|row| {
        row.data
            .get("value")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    })
}

/// A refused seed leaves an empty site and, until this, nothing but a console
/// line to say why — which an EXPORTED bundle's owner cannot reach at all:
/// there is no `/b/dev` there. Every instance has variables that its admin can
/// read, so the refusal is written to one.
#[tokio::test]
async fn a_refused_import_records_its_reason_for_the_admin() {
    let (ctx, control) = fixture().await;
    let tampered = bundle().with(&seed::site_url("assets/app.js"), b"alert('gotcha')");

    let error = seed::import(
        &ctx,
        control.as_ref(),
        &fake_bypass_rules(),
        paths::MAX_BLOCKS,
        &manifest(),
        &tampered,
    )
    .await
    .expect_err("a hash mismatch must refuse the import");

    let row = recorded_seed_error_row(&ctx)
        .await
        .expect("the refusal is recorded in the variables table");
    assert_eq!(
        row.data.get("value").and_then(|v| v.as_str()),
        Some(error.as_str()),
        "the row carries the refusal verbatim"
    );
    // Addressable, or nobody could edit or delete it: `id` is the table's
    // PRIMARY KEY and `db::upsert` writes `data` verbatim, so the caller has
    // to supply one. SQLite takes a NULL there without complaint, which is
    // exactly why this is asserted rather than left to the backend.
    assert!(
        row.data
            .get("id")
            .and_then(|v| v.as_str())
            .is_some_and(|id| !id.is_empty()),
        "the recorded refusal must carry a primary key: {:?}",
        row.data.get("id")
    );
    // …and the status endpoint reads the same row, so the workspace half sees
    // it without an admin having to go looking.
    assert_eq!(
        seed::last_failure(&ctx).await.expect("read"),
        Some(error.clone())
    );
    // Never exportable: the key is `IMPRESSPRESS_`-prefixed, so one instance's
    // seed failure can never travel into another instance's bundle.
    assert!(
        !impresspress_core::blocks::dev::data_snapshot::variable_is_exportable(
            &serde_json::json!({ "key": seed::SEED_ERROR_KEY, "sensitive": 0 })
                .as_object()
                .expect("object")
                .clone()
        )
    );
}

/// An import that works clears what an earlier refusal left, or a fixed bundle
/// would boot into a stale complaint.
#[tokio::test]
async fn an_import_that_works_clears_an_earlier_refusal() {
    let (ctx, _control) = fixture().await;
    let shared = ctx.dev_shared();
    seed::on_boot(&ctx, &shared, &changed_bundle())
        .await
        .expect_err("the tampered bundle is refused");
    assert!(recorded_seed_error(&ctx).await.is_some());

    seed::on_boot(&ctx, &shared, &served(&manifest(), bundle()))
        .await
        .expect("the intact bundle imports")
        .expect("still fresh — the refusal stored nothing");

    assert_eq!(recorded_seed_error(&ctx).await, None);
    assert_eq!(seed::last_failure(&ctx).await.expect("read"), None);
}

/// A seeded site file at a path the service worker hands to the static host
/// would import, publish and never be shown — the same reason a site write
/// there is refused. The whole bundle is refused, by the path and the rule,
/// before anything is stored.
#[tokio::test]
async fn a_site_file_the_service_worker_would_shadow_is_refused() {
    const PWA: &[u8] = b"{\"name\":\"shop\"}";
    let mut manifest = manifest();
    manifest.site.push(file("manifest.json", PWA));
    let bundle = bundle().with(&seed::site_url("manifest.json"), PWA);

    let error = refused(&manifest, &bundle).await;
    assert!(error.contains("\"site/manifest.json\""), "{error}");
    assert!(error.contains("\"/manifest.json\""), "{error}");
    assert!(error.contains("never be shown"), "{error}");
}

// ---------------------------------------------------------------------------
// The next start after a first import that was not made
// ---------------------------------------------------------------------------

/// [`bundle`] with one site file that is not the one the manifest declares,
/// which refuses the whole bundle.
fn changed_bundle() -> MapFetch {
    served(
        &manifest(),
        bundle().with(&seed::site_url("assets/app.js"), b"alert('gotcha')"),
    )
}

/// An origin that answers every request with an error.
struct UnreachableOrigin;

impl seed::SeedFetch for UnreachableOrigin {
    fn try_get<'a>(&'a self, url: &'a str) -> seed::FetchFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move { Err(format!("fetching {url}: HTTP 503")) })
    }
}

/// A `data.json` with one account, the owner's, and one product.
fn shop_data(product_id: &str, product_name: &str) -> Vec<u8> {
    const STAMP: &str = "2026-01-01T00:00:00Z";
    serde_json::to_vec(&serde_json::json!({
        "schema_version": data_snapshot::SCHEMA_VERSION,
        "tables": {
            users::TABLE: [{
                "id": "owner",
                "email": "owner@shop.example",
                "display_name": "Owner",
                "email_verified": 1,
                "created_at": STAMP,
                "updated_at": STAMP,
            }],
            PRODUCTS_TABLE: [{
                "id": product_id,
                "name": product_name,
                "slug": "mug",
                "owner_kind": "user",
                "owner_id": "owner",
                "status": "active",
                "created_at": STAMP,
                "updated_at": STAMP,
            }],
        },
    }))
    .expect("serialize the snapshot")
}

/// The products table, which its block keeps private.
const PRODUCTS_TABLE: &str = "impresspress__products__products";

/// A bundle with everything one can bring: [`manifest`]'s site and block, a
/// `data.json` and a sandbox.
fn with_data(data: &[u8]) -> (SeedManifest, MapFetch) {
    let manifest = SeedManifest {
        data: Some(file("data.json", data)),
        ..manifest_with(sandbox())
    };
    let files = sandbox_bundle().with(&seed::data_url("data.json"), data);
    (manifest, files)
}

/// Every key one of the block's two content stores holds.
async fn stored(ctx: &TestContext, folder: &str) -> BTreeSet<String> {
    storage::list(ctx, folder, &storage::ListOptions::default())
        .await
        .expect("list the store")
        .objects
        .into_iter()
        .map(|object| object.key)
        .collect()
}

/// The column `table` has for every row, in order.
async fn column(ctx: &TestContext, table: &str, column: &str) -> Vec<String> {
    let mut values: Vec<String> = db::list_all(ctx, table, Vec::new())
        .await
        .expect("list the rows")
        .iter()
        .map(|row| {
            row.data
                .get(column)
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    values.sort();
    values
}

/// What the tables hold of a bundle: its products, accounts, builds and
/// sandbox, each by name.
async fn rows_brought(ctx: &TestContext) -> [Vec<String>; 4] {
    let sandbox = seed_info::read(ctx).await.expect("read the sandbox's row");
    [
        column(ctx, PRODUCTS_TABLE, "name").await,
        column(ctx, users::TABLE, "email").await,
        column(ctx, repo::builds::TABLE, "block_name").await,
        sandbox.into_iter().map(|info| info.template).collect(),
    ]
}

/// [`rows_brought`] before a bundle has brought any.
const NO_ROWS: [Vec<String>; 4] = [const { Vec::new() }; 4];

/// Save a file as the workspace page does, over `before` if there is one.
async fn write_file(ctx: &TestContext, path: &str, content: &str, before: Option<&[u8]>) {
    let write = dev_post(
        ctx,
        "/b/dev/api/files/write",
        serde_json::json!({
            "path": path,
            "content": content,
            "expected_sha256": before.map(blobs::sha256_hex),
        }),
    )
    .await;
    assert_eq!(output_http_status(write).await, 200, "{path}");
}

/// The first start's bundle was refused and the sandbox is empty, so someone
/// begins to work in it. The bundle that arrives later is not put over that.
#[tokio::test]
async fn work_done_after_a_refused_import_is_kept() {
    const MINE: &str = "// my own block\n";
    let (ctx, _control) = fixture().await;
    let shared = ctx.dev_shared();
    seed::on_boot(&ctx, &shared, &changed_bundle())
        .await
        .expect_err("a file that is not the declared one refuses the import");

    write_file(&ctx, "blocks/mine/src/lib.rs", MINE, None).await;

    let second = seed::on_boot(&ctx, &shared, &served(&manifest(), bundle()))
        .await
        .expect("the start goes on");
    assert!(second.is_none(), "nothing is imported");
    let ws = workspace::load(&ctx).await.expect("workspace");
    assert_eq!(
        ws.files.keys().collect::<Vec<_>>(),
        ["blocks/mine/src/lib.rs"]
    );
    assert_eq!(
        blobs::get(&ctx, &blobs::sha256_hex(MINE.as_bytes()))
            .await
            .expect("the file's content"),
        MINE.as_bytes()
    );
    let recorded = recorded_seed_error(&ctx).await.expect("the reason");
    assert!(recorded.contains("in use"), "{recorded}");
}

/// The same for an account: a bundle's `data.json` replaces every account
/// there is, and one made here since the first start is not to be replaced.
#[tokio::test]
async fn an_account_made_after_the_first_attempt_is_kept() {
    const EMAIL: &str = "visitor@example.com";
    const PASSWORD: &str = "correct-horse-battery-staple";
    let ctx = dev_with_accounts(hello_control()).await;
    let shared = ctx.dev_shared();
    seed::on_boot(&ctx, &shared, &changed_bundle())
        .await
        .expect_err("a file that is not the declared one refuses the import");

    let mut signup = anon_msg("create", "/b/auth/api/signup");
    signup.set_meta(wafer_block::meta::META_REQ_CLIENT_IP, "203.0.113.50");
    let signup = ctx
        .request_json(
            signup,
            &serde_json::json!({ "email": EMAIL, "password": PASSWORD }),
        )
        .await;
    assert_eq!(output_http_status(signup).await, 201);
    move_the_first_check_back_an_hour(&ctx).await;

    let mut shop: serde_json::Value =
        serde_json::from_slice(&shop_data("prod-1", "Mug")).expect("the snapshot");
    shop["tables"]
        .as_object_mut()
        .expect("tables")
        .remove(PRODUCTS_TABLE);
    let (manifest, files) = with_data(&serde_json::to_vec(&shop).expect("serialize"));
    let second = seed::on_boot(&ctx, &shared, &served(&manifest, files))
        .await
        .expect("the start goes on");
    assert!(second.is_none(), "nothing is imported");
    // Panics unless the login route answers 200.
    ctx.sign_in(EMAIL, PASSWORD).await;
    let recorded = recorded_seed_error(&ctx).await.expect("the reason");
    assert!(recorded.contains("in use"), "{recorded}");
}

/// The administrator an instance makes for itself while it has none, as a
/// browser build configures one.
const STARTER: (&str, &str) = ("starter@example.com", "the-starter-password");
/// The one account of the shop [`shop_with_an_owner`] exports.
const OWNER: (&str, &str) = ("owner@shop.example", "the-owners-own-password");

/// A bundle whose `data.json` is the export of a shop with one account,
/// [`OWNER`], that has `role`.
async fn shop_with_an_owner(role: users::InitialRole) -> MapFetch {
    let (shop, _control) = shop_fixture().await;
    let shop = shop.with_sign_in_added();
    shop.seed_account(OWNER.0, OWNER.1, role).await;
    let data = data_snapshot::export(&shop).await.expect("export the shop");
    let (manifest, files) = with_data(&serde_json::to_vec(&data).expect("serialize"));
    served(&manifest, files)
}

/// A new instance with a shop's tables, that can sign people in and has
/// [`STARTER`] configured. It has not started yet.
async fn new_instance() -> TestContext {
    let (ctx, _control) = shop_fixture().await;
    let mut ctx = ctx.with_sign_in_added();
    ctx.set_config(BOOTSTRAP_ADMIN_EMAIL_KEY, STARTER.0);
    ctx.set_config(BOOTSTRAP_ADMIN_PASSWORD_KEY, STARTER.1);
    ctx
}

/// Auth's `Init`, which makes the first administrator.
async fn init_auth(ctx: &TestContext) {
    AuthServiceImpl
        .init(&ctx.clone().running_as(AUTH_BLOCK_ID))
        .await
        .expect("auth's Init");
}

/// What a start does about accounts, in its order: auth's `Init`, then the
/// look for a seed.
async fn start(ctx: &TestContext, origin: &MapFetch) {
    init_auth(ctx).await;
    seed::on_boot(ctx, &ctx.dev_shared(), origin)
        .await
        .expect("the start goes on");
}

/// An account with one role, as [`accounts`] lists it.
fn account(email: &str, role: &str) -> (String, Vec<String>) {
    (email.to_string(), vec![role.to_string()])
}

/// Every account with its roles, in the order of the addresses.
async fn accounts(ctx: &TestContext) -> Vec<(String, Vec<String>)> {
    let grants = db::list_all(ctx, user_roles::TABLE, Vec::new())
        .await
        .expect("list the grants");
    let mut accounts: Vec<(String, Vec<String>)> = db::list_all(ctx, users::TABLE, Vec::new())
        .await
        .expect("list the accounts")
        .iter()
        .map(|account| {
            let text = |row: &db::Record, column: &str| {
                row.data[column].as_str().unwrap_or_default().to_string()
            };
            let roles = grants
                .iter()
                .filter(|grant| text(grant, "user_id") == account.id)
                .map(|grant| text(grant, "role"))
                .collect();
            (text(account, "email"), roles)
        })
        .collect();
    accounts.sort();
    accounts
}

/// Every row that says who can sign in and as what.
async fn account_rows(ctx: &TestContext) -> Vec<serde_json::Value> {
    let mut rows = Vec::new();
    for table in [users::TABLE, local_credentials::TABLE, user_roles::TABLE] {
        let mut found: Vec<_> = db::list_all(ctx, table, Vec::new())
            .await
            .expect("list the rows")
            .into_iter()
            .map(|row| serde_json::json!({ "table": table, "id": row.id, "data": row.data }))
            .collect();
        found.sort_by_key(|row| row["id"].to_string());
        rows.append(&mut found);
    }
    rows
}

/// What the login route answers to `email` with `password`.
async fn login(ctx: &TestContext, email: &str, password: &str) -> u16 {
    let mut login = anon_msg("create", "/b/auth/api/login");
    login.set_meta(wafer_block::meta::META_REQ_CLIENT_IP, "203.0.113.50");
    let body = serde_json::json!({ "email": email, "password": password });
    output_http_status(ctx.request_json(login, &body).await).await
}

/// A bundle's accounts replace the starter administrator. One that brings an
/// administrator replaces it for good: no later start makes it again, and
/// its password signs nobody in.
#[tokio::test]
async fn an_administrator_in_the_bundle_is_the_only_one() {
    let origin = shop_with_an_owner(users::InitialRole::Admin).await;
    let ctx = new_instance().await;
    init_auth(&ctx).await;
    assert_eq!(accounts(&ctx).await, [account(STARTER.0, "admin")]);

    start(&ctx, &origin).await;
    let imported = account_rows(&ctx).await;
    for _ in 0..2 {
        start(&ctx, &origin).await;
    }

    assert_eq!(accounts(&ctx).await, [account(OWNER.0, "admin")]);
    assert_eq!(account_rows(&ctx).await, imported, "the further starts");
    for email in [STARTER.0, OWNER.0] {
        assert_eq!(login(&ctx, email, STARTER.1).await, 401, "{email}");
    }
    assert_eq!(login(&ctx, OWNER.0, OWNER.1).await, 200);
}

/// A bundle can bring accounts and no administrator. The instance makes its
/// own then, at its next `Init`, beside the accounts it was given: whoever
/// has the instance in front of them can manage it.
#[tokio::test]
async fn an_instance_whose_bundle_has_no_administrator_makes_its_own() {
    let origin = shop_with_an_owner(users::InitialRole::User).await;
    let ctx = new_instance().await;

    start(&ctx, &origin).await;
    assert_eq!(accounts(&ctx).await, [account(OWNER.0, "user")]);

    start(&ctx, &origin).await;
    let made = account_rows(&ctx).await;
    assert_eq!(
        accounts(&ctx).await,
        [account(OWNER.0, "user"), account(STARTER.0, "admin")]
    );

    start(&ctx, &origin).await;
    assert_eq!(account_rows(&ctx).await, made, "a further start");
    for (email, password) in [STARTER, OWNER] {
        assert_eq!(login(&ctx, email, password).await, 200, "{email}");
    }
}

/// An account is stamped in whole seconds, and a test signs up within the
/// second of the first start. An hour is what lies between the two in life.
async fn move_the_first_check_back_an_hour(ctx: &TestContext) {
    let an_hour_ago = (chrono::Utc::now() - chrono::Duration::hours(1))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let moved = db::exec_raw(
        &ctx.fixture(),
        "UPDATE impresspress__dev__runtime_state SET first_seed_check_at = ? \
         WHERE first_seed_check_at IS NOT NULL",
        &[serde_json::json!(an_hour_ago)],
    )
    .await
    .expect("move the mark");
    assert_eq!(moved, 1, "the first start left its mark");
}

/// A first start that found no seed, or one it refused, is made up for by the
/// next, as long as nobody has used the instance.
#[tokio::test]
async fn an_import_that_was_missed_is_made_up_for() {
    for (missed, origin) in [
        ("an origin with no seed yet", MapFetch::default()),
        ("a refused bundle", changed_bundle()),
    ] {
        let (ctx, _control) = fixture().await;
        let shared = ctx.dev_shared();
        // Which of the two answers it gives is the other tests' subject.
        let _ = seed::on_boot(&ctx, &shared, &origin).await;

        let seeded = seed::on_boot(&ctx, &shared, &served(&manifest(), bundle()))
            .await
            .unwrap_or_else(|e| panic!("after {missed}: {e}"))
            .unwrap_or_else(|| panic!("after {missed}: the next start imports"));
        assert_eq!(seeded.generation.site_files, Some(2), "after {missed}");
        assert_eq!(
            ctx.storage_get("wafer-run/web", "site", "index.html")
                .await
                .expect("the published index"),
            INDEX.to_vec(),
            "after {missed}"
        );
        assert_eq!(recorded_seed_error(&ctx).await, None, "after {missed}");
    }
}

/// An origin that stops serving a seed is an origin without one: what was
/// wrong with the bundle it served before is no longer said.
#[tokio::test]
async fn a_start_that_finds_no_seed_drops_an_older_refusal() {
    let (ctx, _control) = fixture().await;
    let shared = ctx.dev_shared();
    let page: &[u8] = b"<!doctype html><title>every unknown path</title>";
    for (origin, no_seed) in [
        ("a 404", MapFetch::default()),
        (
            "a page for every unknown path",
            MapFetch::default().with(seed::MANIFEST_URL, page),
        ),
    ] {
        seed::on_boot(&ctx, &shared, &changed_bundle())
            .await
            .expect_err("a file that is not the declared one refuses the import");
        assert!(recorded_seed_error(&ctx).await.is_some());

        let next = seed::on_boot(&ctx, &shared, &no_seed)
            .await
            .unwrap_or_else(|e| panic!("{origin} is not a failure: {e}"));
        assert!(next.is_none(), "{origin}");
        assert_eq!(recorded_seed_error(&ctx).await, None, "{origin}");
    }
}

/// A manifest that cannot be fetched says nothing about whether there is a
/// seed, so the start says why the site is empty, and the next one asks again.
#[tokio::test]
async fn an_unreachable_manifest_is_recorded() {
    let (ctx, _control) = fixture().await;
    let shared = ctx.dev_shared();
    let error = seed::on_boot(&ctx, &shared, &UnreachableOrigin)
        .await
        .expect_err("the manifest could not be fetched");
    assert!(error.contains(seed::MANIFEST_URL), "{error}");
    assert_eq!(recorded_seed_error(&ctx).await, Some(error));

    seed::on_boot(&ctx, &shared, &served(&manifest(), bundle()))
        .await
        .expect("boot")
        .expect("the next start imports");
    assert_eq!(recorded_seed_error(&ctx).await, None);
}

/// No seed is imported over somebody's work, so there the manifest only says
/// whether there is one to speak of. A start that cannot fetch it goes on, and
/// what is recorded stays.
#[tokio::test]
async fn an_unreachable_manifest_is_no_news_to_an_instance_in_use() {
    let (ctx, _control) = fixture().await;
    let shared = ctx.dev_shared();
    write_file(&ctx, "blocks/mine/src/lib.rs", "// my own block\n", None).await;
    let offline = seed::on_boot(&ctx, &shared, &UnreachableOrigin).await;
    assert!(offline.expect("the start goes on").is_none());
    assert_eq!(recorded_seed_error(&ctx).await, None);

    let online = seed::on_boot(&ctx, &shared, &served(&manifest(), bundle())).await;
    assert!(online.expect("the start goes on").is_none());
    let reason = recorded_seed_error(&ctx).await.expect("the reason");
    assert!(reason.contains("in use"), "{reason}");

    let offline = seed::on_boot(&ctx, &shared, &UnreachableOrigin).await;
    assert!(offline.expect("the start goes on").is_none());
    assert_eq!(recorded_seed_error(&ctx).await, Some(reason));
}

/// The whole bundle is fetched and checked before the first write, so one
/// that is refused for its last file has stored nothing.
#[tokio::test]
async fn a_refused_import_leaves_nothing_behind() {
    let data = shop_data("prod-1", "Mug");
    let (with_shop, shop_files) = with_data(&data);
    let unknown_table = serde_json::to_vec(&serde_json::json!({
        "schema_version": data_snapshot::SCHEMA_VERSION,
        "tables": { "somewhere__else__rows": [] },
    }))
    .expect("serialize");
    let (with_unknown_table, unknown_table_files) = with_data(&unknown_table);
    for (what, manifest, files) in [
        (
            "the last file is not the declared one",
            manifest(),
            bundle().with(
                &seed::source_url("hello", "src/lib.rs"),
                b"// another guest\n",
            ),
        ),
        (
            "data.json is not the declared one",
            with_shop,
            shop_files.with(&seed::data_url("data.json"), b"{}"),
        ),
        (
            "data.json names a table no import writes",
            with_unknown_table,
            unknown_table_files,
        ),
    ] {
        let (ctx, _control) = shop_fixture().await;
        seed::on_boot(&ctx, &ctx.dev_shared(), &served(&manifest, files))
            .await
            .expect_err(what);

        let ws = workspace::load(&ctx).await.expect("workspace");
        assert!(ws.files.is_empty(), "{what}: {:?}", ws.files.keys());
        for folder in [blobs::FOLDER, artifacts::FOLDER] {
            let left = stored(&ctx, folder).await;
            assert!(left.is_empty(), "{what}: {folder} holds {left:?}");
        }
        assert_eq!(rows_brought(&ctx).await, NO_ROWS, "{what}");
    }
}

/// What the manifest alone rules out is refused before anything is fetched:
/// the origin here serves none of the files.
#[tokio::test]
async fn a_bundle_no_workspace_can_hold_is_refused_before_it_is_fetched() {
    /// A file of `size` bytes, as a manifest declares it.
    fn declared(path: &str, size: u64) -> seed::SeedFile {
        seed::SeedFile {
            path: path.to_string(),
            sha256: blobs::sha256_hex(path.as_bytes()),
            size,
        }
    }
    let largest = paths::MAX_FILE_BYTES as u64;
    let numbered = |count: u64, size: u64| -> Vec<seed::SeedFile> {
        (0..count)
            .map(|n| declared(&format!("{n}.bin"), size))
            .collect()
    };
    for (site, data, reason) in [
        (
            vec![declared("blog", 1), declared("blog/index.html", 1)],
            None,
            "a file in one entry and a directory in the other",
        ),
        (
            vec![declared("video.bin", largest + 1)],
            None,
            "the limit for this file is",
        ),
        (
            numbered(paths::MAX_FILES as u64 + 1, 1),
            None,
            "files a workspace holds",
        ),
        (
            numbered(paths::MAX_WORKSPACE_BYTES / largest + 1, largest),
            None,
            "workspace quota",
        ),
        (
            Vec::new(),
            Some(declared("data.json", seed::MAX_DATA_BYTES as u64 + 1)),
            "the limit for this file is",
        ),
    ] {
        let manifest = SeedManifest {
            site,
            blocks: Vec::new(),
            data,
            ..manifest()
        };
        let error = refused(&manifest, &MapFetch::default()).await;
        assert!(error.contains(reason), "{error}");
    }
}

/// Run a start until `reached`, and end it there, as a browser ends a worker.
async fn end_a_start(
    ctx: &TestContext,
    shared: &Arc<DevShared>,
    origin: &MapFetch,
    reached: impl std::future::Future<Output = ()>,
) {
    tokio::select! {
        biased;
        outcome = seed::on_boot(ctx, shared, origin) => {
            panic!("the start was not held up: {:?}", outcome.map(|seeded| seeded.is_some()))
        }
        () = reached => {}
    }
}

/// Whether a generation is in the ledger.
async fn is_staged(ctx: &TestContext) -> bool {
    !repo::generations::list_recent(ctx, 1)
        .await
        .expect("the ledger")
        .is_empty()
}

/// End a first start at the write that stages its generation, when it has
/// saved the workspace and before anything of that write is stored.
async fn end_a_start_before_its_generation_is_staged(
    ctx: &TestContext,
    shared: &Arc<DevShared>,
    origin: &MapFetch,
) {
    let (starting, staging) = ctx
        .clone()
        .hold_next_database_create(repo::generations::TABLE);
    let about_to_stage = async {
        while !staging.was_reached() {
            tokio::task::yield_now().await;
        }
    };
    end_a_start(&starting, shared, origin, about_to_stage).await;
    let ws = workspace::load(ctx).await.expect("workspace");
    assert!(!ws.files.is_empty(), "the workspace is saved before that");
    assert!(!is_staged(ctx).await, "the start ended before that");
}

/// End a first start when its generation is staged and nothing is live yet.
///
/// What an activation changes first is the runtime, when the generation has a
/// block that is not running. A start whose rebuild does not end gets exactly
/// that far.
async fn end_a_start_after_its_generation_is_staged(
    ctx: &TestContext,
    shared: &Arc<DevShared>,
    control: &FakeControl,
    origin: &MapFetch,
) {
    let _rebuilding = control.gate_next_rebuild();
    let staged = async {
        while !is_staged(ctx).await {
            tokio::task::yield_now().await;
        }
    };
    end_a_start(ctx, shared, origin, staged).await;
}

/// A sandbox with a shop's tables, and its control, which reports the `hello`
/// guest.
async fn shop_fixture() -> (TestContext, Arc<FakeControl>) {
    let control = hello_control();
    let ctx = TestContext::with_products()
        .await
        .fixture()
        .with_auth_added()
        .await
        .with_dev_added(control.clone())
        .await;
    (ctx, control)
}

/// The next version of [`with_data`]'s bundle, as its owner publishes it: one
/// page rewritten, one file gone, one added, the block as it was, another
/// template, and `data` in its `data.json`.
fn next_version(data: &[u8]) -> (SeedManifest, MapFetch) {
    const PAGE: &[u8] = b"<h1>welcome back</h1>";
    const ABOUT: &[u8] = b"<h1>about</h1>";
    let manifest = SeedManifest {
        source_generation: Some("a-later-gen".to_string()),
        site: vec![file("index.html", PAGE), file("about.html", ABOUT)],
        data: Some(file("data.json", data)),
        ..manifest_with(SandboxSeed {
            template: "shop".to_string(),
            ..sandbox()
        })
    };
    let files = sandbox_bundle()
        .with(&seed::site_url("index.html"), PAGE)
        .with(&seed::site_url("about.html"), ABOUT)
        .with(&seed::data_url("data.json"), data);
    (manifest, files)
}

/// A start can end between the import and its generation. The bundle's rows
/// are not there then, because they come with the generation, and nobody has
/// worked on the files. By the next start the origin may serve another
/// version of the site. That one takes the first one's place, and it is as if
/// the first had never been.
#[tokio::test]
async fn a_start_that_was_cut_short_is_made_up_for_with_the_version_served_now() {
    let (ctx, _control) = shop_fixture().await;
    let shared = ctx.dev_shared();
    let (first, files) = with_data(&shop_data("prod-1", "Mug"));
    end_a_start_before_its_generation_is_staged(&ctx, &shared, &served(&first, files)).await;
    assert_eq!(rows_brought(&ctx).await, NO_ROWS);

    let (second, files) = next_version(&shop_data("prod-1", "Big mug"));
    let seeded = seed::on_boot(&ctx, &shared, &served(&second, files))
        .await
        .expect("boot")
        .expect("the second start imports");
    assert_eq!(seeded.generation.site_files, Some(2));
    assert_only_the_next_version_is_here(&ctx, &second).await;
}

/// That [`next_version`]'s bundle, whose manifest is `second` and whose
/// product is the "Big mug", is live: nothing of it is there twice, and
/// nothing of the version before it is left.
async fn assert_only_the_next_version_is_here(ctx: &TestContext, second: &SeedManifest) {
    for entry in &second.site {
        let published = ctx
            .storage_get("wafer-run/web", "site", &entry.path)
            .await
            .unwrap_or_else(|e| panic!("{} is not live: {e:?}", entry.path));
        assert_eq!(blobs::sha256_hex(&published), entry.sha256);
    }
    let ws = workspace::load(ctx).await.expect("workspace");
    assert_eq!(
        ws.files.keys().collect::<Vec<_>>(),
        [
            "blocks/hello/src/lib.rs",
            "site/about.html",
            "site/index.html"
        ]
    );
    assert_eq!(
        stored(ctx, blobs::FOLDER).await,
        ws.files
            .values()
            .map(|entry| entry.sha256.clone())
            .collect::<BTreeSet<_>>()
    );
    assert_eq!(stored(ctx, artifacts::FOLDER).await.len(), 1);
    assert_eq!(
        rows_brought(ctx).await,
        [
            ["Big mug"],
            ["owner@shop.example"],
            ["site/hello"],
            ["shop"]
        ]
    );
    assert_eq!(recorded_seed_error(ctx).await, None);
}

/// End a first start of a version before this one between the import and its
/// generation, with [`shop_data`]'s `data`.
///
/// That version marked no files, wrote every row before the generation, and
/// did not record when a seed was first looked for. The bundle has no block,
/// so that no row is missing here: that version wrote a build for each, too.
async fn end_a_start_of_an_older_version(ctx: &TestContext, shared: &Arc<DevShared>, data: &[u8]) {
    let (manifest, files) = with_data(data);
    let manifest = SeedManifest {
        blocks: Vec::new(),
        ..manifest
    };
    end_a_start_before_its_generation_is_staged(ctx, shared, &served(&manifest, files)).await;
    let mut ws = workspace::load(ctx).await.expect("workspace");
    ws.untouched_import = false;
    workspace::save(ctx, &ws).await.expect("save the workspace");
    data_snapshot::import(ctx, &serde_json::from_slice(data).expect("the snapshot"))
        .await
        .expect("write the rows");
    seed_info::write(
        ctx,
        &seed_info::SeedInfo {
            template: "blank".to_string(),
            suggested_prompt: "Build me a shop.".to_string(),
            guide_markdown: String::from_utf8(GUIDE.to_vec()).expect("text"),
            llms_text: None,
        },
    )
    .await
    .expect("write the sandbox's row");
    forget_the_first_look(ctx).await;
}

/// No version before this one recorded when a seed was first looked for.
async fn forget_the_first_look(ctx: &TestContext) {
    let forgotten = db::exec_raw(
        &ctx.fixture(),
        "UPDATE impresspress__dev__runtime_state SET first_seed_check_at = NULL",
        &[],
    )
    .await
    .expect("forget the look");
    assert_eq!(forgotten, 1);
}

/// An import that a version before this one left half done is made up for as
/// well, although nothing in the workspace says that it was one. The start
/// that finds it may not reach the origin, and leaves it to the next.
#[tokio::test]
async fn an_import_an_older_version_left_half_done_is_made_up_for() {
    for offline_at_first in [false, true] {
        let (ctx, _control) = shop_fixture().await;
        let shared = ctx.dev_shared();
        end_a_start_of_an_older_version(&ctx, &shared, &shop_data("prod-1", "Mug")).await;

        if offline_at_first {
            seed::on_boot(&ctx, &shared, &UnreachableOrigin)
                .await
                .expect_err("the manifest could not be fetched");
        }
        let (second, files) = next_version(&shop_data("prod-1", "Big mug"));
        seed::on_boot(&ctx, &shared, &served(&second, files))
            .await
            .expect("boot")
            .unwrap_or_else(|| panic!("nothing imported (offline at first: {offline_at_first})"));
        assert_only_the_next_version_is_here(&ctx, &second).await;
    }
}

/// Files without a mark are taken for an import's only by the first look, and
/// only when some of them are the site's. A block is edited without publishing
/// anything, and from the first look on an import marks what it stores.
#[tokio::test]
async fn files_that_may_be_somebodys_work_are_kept() {
    let origin = served(&manifest(), bundle());
    for (whose, site_files) in [
        ("a block, on an instance of an older version", false),
        ("a site without a mark, after the first look", true),
    ] {
        let (ctx, _control) = fixture().await;
        let shared = ctx.dev_shared();
        if site_files {
            end_a_start_before_its_generation_is_staged(&ctx, &shared, &origin).await;
            let mut ws = workspace::load(&ctx).await.expect("workspace");
            ws.untouched_import = false;
            workspace::save(&ctx, &ws)
                .await
                .expect("save the workspace");
        } else {
            write_file(&ctx, "blocks/mine/src/lib.rs", "// my own block\n", None).await;
        }
        let before = workspace::load(&ctx).await.expect("workspace");

        for start in ["the first start", "the next start"] {
            let seeded = seed::on_boot(&ctx, &shared, &origin).await;
            assert!(
                seeded.expect("the start goes on").is_none(),
                "{whose}: {start}"
            );
            assert_eq!(
                workspace::load(&ctx).await.expect("workspace"),
                before,
                "{whose}: {start}"
            );
            let recorded = recorded_seed_error(&ctx).await.expect("the reason");
            assert!(recorded.contains("in use"), "{whose}: {recorded}");
        }
    }
}

/// So it does when that version has the same product under another id,
/// because the owner deleted it and made it anew.
#[tokio::test]
async fn a_start_that_was_cut_short_is_made_up_for_with_a_product_made_anew() {
    let (ctx, _control) = shop_fixture().await;
    let shared = ctx.dev_shared();
    let (first, files) = with_data(&shop_data("prod-1", "Mug"));
    end_a_start_before_its_generation_is_staged(&ctx, &shared, &served(&first, files)).await;

    let (second, files) = next_version(&shop_data("prod-2", "Mug"));
    seed::on_boot(&ctx, &shared, &served(&second, files))
        .await
        .expect("boot")
        .expect("the second start imports");
    assert_eq!(column(&ctx, PRODUCTS_TABLE, "id").await, ["prod-2"]);
}

/// Once one of those files is edited they are somebody's work, and stay.
#[tokio::test]
async fn a_file_edited_after_a_start_that_was_cut_short_is_kept() {
    const EDITED: &str = "// my version of the guest\n";
    let (ctx, _control) = fixture().await;
    let shared = ctx.dev_shared();
    let origin = served(&manifest(), bundle());
    end_a_start_before_its_generation_is_staged(&ctx, &shared, &origin).await;

    write_file(&ctx, "blocks/hello/src/lib.rs", EDITED, Some(LIB_RS)).await;

    let second = seed::on_boot(&ctx, &shared, &origin)
        .await
        .expect("the start goes on");
    assert!(second.is_none(), "nothing is imported");
    let ws = workspace::load(&ctx).await.expect("workspace");
    assert_eq!(ws.files.len(), 3);
    assert_eq!(
        ws.files["blocks/hello/src/lib.rs"].sha256,
        blobs::sha256_hex(EDITED.as_bytes())
    );
    let recorded = recorded_seed_error(&ctx).await.expect("the reason");
    assert!(recorded.contains("in use"), "{recorded}");
}

/// An account that comes with the bundle is its owner's, and does not count as
/// one made here, also when it is newer than this instance's first look for a
/// seed.
#[tokio::test]
async fn a_start_that_was_cut_short_is_made_up_for_whatever_accounts_it_brought() {
    let (ctx, _control) = shop_fixture().await;
    let shared = ctx.dev_shared();
    // The first start finds no seed. That was an hour ago.
    assert!(seed::on_boot(&ctx, &shared, &MapFetch::default())
        .await
        .expect("no seed")
        .is_none());
    move_the_first_check_back_an_hour(&ctx).await;
    // The owner signed up half an hour ago, and has published since.
    let half_an_hour_ago = (chrono::Utc::now() - chrono::Duration::minutes(30))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let data = String::from_utf8(shop_data("prod-1", "Mug"))
        .expect("text")
        .replace("2026-01-01T00:00:00Z", &half_an_hour_ago);
    let (manifest, files) = with_data(data.as_bytes());
    let origin = served(&manifest, files);
    end_a_start_before_its_generation_is_staged(&ctx, &shared, &origin).await;

    seed::on_boot(&ctx, &shared, &origin)
        .await
        .expect("boot")
        .expect("the next start imports");
    assert_eq!(
        column(&ctx, users::TABLE, "email").await,
        ["owner@shop.example"]
    );
}

/// A row the database refuses takes all the others with it. What is recorded
/// says which file they are in, and the next start tries again.
#[tokio::test]
async fn an_import_whose_rows_are_refused_leaves_none_of_them() {
    let (ctx, _control) = shop_fixture().await;
    let shared = ctx.dev_shared();
    let mut twice: serde_json::Value =
        serde_json::from_slice(&shop_data("prod-1", "Mug")).expect("the snapshot");
    let products = twice["tables"][PRODUCTS_TABLE]
        .as_array_mut()
        .expect("the products");
    let mut same_slug = products[0].clone();
    same_slug["id"] = serde_json::json!("prod-2");
    products.push(same_slug);
    let (manifest, files) = with_data(&serde_json::to_vec(&twice).expect("serialize"));

    let error = seed::on_boot(&ctx, &shared, &served(&manifest, files))
        .await
        .expect_err("two products cannot have one slug");
    assert!(
        error.contains(&seed::data_url("data.json")) && error.contains("already exists"),
        "{error}"
    );
    assert!(error.contains("was not imported"), "{error}");
    assert_eq!(recorded_seed_error(&ctx).await, Some(error));
    assert_eq!(rows_brought(&ctx).await, NO_ROWS);
    assert_eq!(seed::readiness(&ctx).await, Ok(seed::Readiness::Fresh));

    let (manifest, files) = with_data(&shop_data("prod-1", "Mug"));
    seed::on_boot(&ctx, &shared, &served(&manifest, files))
        .await
        .expect("boot")
        .expect("the next start imports");
    assert_eq!(
        rows_brought(&ctx).await,
        [["Mug"], ["owner@shop.example"], ["site/hello"], ["blank"]]
    );
    assert_eq!(recorded_seed_error(&ctx).await, None);
}

/// A start that ends when its generation is staged has brought everything. The
/// next one asks the origin for nothing and finishes that generation.
#[tokio::test]
async fn a_start_that_was_cut_short_after_staging_is_finished_by_the_next() {
    let (ctx, control) = shop_fixture().await;
    let shared = ctx.dev_shared();
    let (manifest, files) = with_data(&shop_data("prod-1", "Mug"));
    let origin = served(&manifest, files);
    end_a_start_after_its_generation_is_staged(&ctx, &shared, &control, &origin).await;

    assert_eq!(seed::readiness(&ctx).await, Ok(seed::Readiness::Seeded));
    let next = seed::on_boot(&ctx, &shared, &UnreachableOrigin)
        .await
        .expect("the start goes on");
    assert!(next.is_none(), "nothing is imported");
    let blocks = activation::converge_on_boot(&ctx, &shared)
        .await
        .expect("converge");
    assert_eq!(blocks, [hello_spec()]);
    assert_eq!(
        ctx.storage_get("wafer-run/web", "site", "index.html")
            .await
            .expect("the published index"),
        INDEX.to_vec()
    );
    assert_eq!(
        rows_brought(&ctx).await,
        [["Mug"], ["owner@shop.example"], ["site/hello"], ["blank"]]
    );
    assert_eq!(recorded_seed_error(&ctx).await, None);
}

/// What is recorded about a seed is over when it is live, whichever start gets
/// that far.
#[tokio::test]
async fn a_seed_that_takes_several_starts_ends_with_nothing_recorded() {
    let (ctx, control) = shop_fixture().await;
    let shared = ctx.dev_shared();
    let missed = seed::on_boot(&ctx, &shared, &UnreachableOrigin)
        .await
        .expect_err("the manifest could not be fetched");
    let (manifest, files) = with_data(&shop_data("prod-1", "Mug"));
    let origin = served(&manifest, files);
    end_a_start_after_its_generation_is_staged(&ctx, &shared, &control, &origin).await;
    assert_eq!(recorded_seed_error(&ctx).await, Some(missed));

    let blocks = activation::converge_on_boot(&ctx, &shared)
        .await
        .expect("converge");
    assert_eq!(blocks, [hello_spec()]);
    assert_eq!(recorded_seed_error(&ctx).await, None);
}

/// In the browser a write can be in the database and still be answered with an
/// error, because saving the database failed. A start that meets this when it
/// stages the seed says that the seed could not be started, and finishes it a
/// moment later.
#[tokio::test]
async fn a_seed_that_goes_live_after_all_ends_with_nothing_recorded() {
    let (ctx, _control) = shop_fixture().await;
    let shared = ctx.dev_shared();
    let staging = (ServiceOp::DATABASE_BATCH, repo::generations::TABLE);
    let unsaved = FailingDbOpContext::new(ctx.clone(), vec![staging])
        .once()
        .although_applied();
    let (manifest, files) = with_data(&shop_data("prod-1", "Mug"));
    let error = seed::on_boot(&unsaved, &shared, &served(&manifest, files))
        .await
        .expect_err("the write that stages the seed is answered with an error");
    assert!(error.contains("was imported"), "{error}");
    assert_eq!(recorded_seed_error(&ctx).await, Some(error));

    let blocks = activation::converge_on_boot(&ctx, &shared)
        .await
        .expect("converge");
    assert_eq!(blocks, [hello_spec()]);
    assert_eq!(
        ctx.storage_get("wafer-run/web", "site", "index.html")
            .await
            .expect("the published index"),
        INDEX.to_vec()
    );
    assert_eq!(recorded_seed_error(&ctx).await, None);
}

/// A start that cannot finish the seed an earlier one staged says why, as the
/// earlier one would have. What was recorded before that is about an import
/// that has worked since.
#[tokio::test]
async fn a_staged_seed_that_a_later_start_cannot_finish_says_why() {
    let (ctx, control) = shop_fixture().await;
    let shared = ctx.dev_shared();
    seed::on_boot(&ctx, &shared, &UnreachableOrigin)
        .await
        .expect_err("the manifest could not be fetched");
    let (manifest, files) = with_data(&shop_data("prod-1", "Mug"));
    let origin = served(&manifest, files);
    end_a_start_after_its_generation_is_staged(&ctx, &shared, &control, &origin).await;

    control.fail_next_rebuild("the block does not start");
    let blocks = activation::converge_on_boot(&ctx, &shared)
        .await
        .expect("the start goes on");
    assert!(blocks.is_empty(), "{blocks:?}");
    let recorded = recorded_seed_error(&ctx).await.expect("the reason");
    assert!(
        recorded.contains("was imported") && recorded.contains("the block does not start"),
        "{recorded}"
    );
}

/// A seed whose generation cannot be started is there all the same, with its
/// rows, and no later start imports it again.
#[tokio::test]
async fn a_seed_that_cannot_be_started_stays_and_is_not_imported_again() {
    let (ctx, control) = shop_fixture().await;
    let shared = ctx.dev_shared();
    let (manifest, files) = with_data(&shop_data("prod-1", "Mug"));
    control.fail_next_rebuild("the block does not start");
    let error = seed::on_boot(&ctx, &shared, &served(&manifest, files))
        .await
        .expect_err("the runtime cannot be built");
    assert!(
        error.contains("was imported") && error.contains("the block does not start"),
        "{error}"
    );

    for start in ["the first start", "the next start"] {
        assert_eq!(
            seed::readiness(&ctx).await,
            Ok(seed::Readiness::Seeded),
            "after {start}"
        );
        assert_eq!(
            rows_brought(&ctx).await,
            [["Mug"], ["owner@shop.example"], ["site/hello"], ["blank"]],
            "after {start}"
        );
        assert_eq!(
            recorded_seed_error(&ctx).await.as_ref(),
            Some(&error),
            "after {start}"
        );
        // The next start asks the origin for nothing, and has nothing to
        // finish.
        let next = seed::on_boot(&ctx, &shared, &UnreachableOrigin)
            .await
            .expect("the start goes on");
        assert!(next.is_none(), "nothing is imported");
        let blocks = activation::converge_on_boot(&ctx, &shared)
            .await
            .expect("converge");
        assert!(blocks.is_empty(), "{blocks:?}");
    }
}

/// A variable the bundle brings is in force when the import is over, also for
/// a reader that had read the variables before.
#[tokio::test]
async fn a_variable_a_seed_brings_is_in_force_at_once() {
    const KEY: &str = impresspress_core::config_vars::PRIMARY_COLOR_KEY;
    const COLOR: &str = "#0a7f5c";
    const STAMP: &str = "2026-01-01T00:00:00Z";
    let (ctx, _control) = fixture().await;
    let ctx = ctx.with_process_config_generation();
    assert_eq!(
        config::get_default(&ctx, KEY, "none")
            .await
            .expect("read the variables"),
        "none"
    );

    let data = serde_json::to_vec(&serde_json::json!({
        "schema_version": data_snapshot::SCHEMA_VERSION,
        "tables": {
            "impresspress__admin__variables": [{
                "id": "var-1",
                "key": KEY,
                "value": COLOR,
                "sensitive": 0,
                "created_at": STAMP,
                "updated_at": STAMP,
            }],
        },
    }))
    .expect("serialize the snapshot");
    let (manifest, files) = with_data(&data);
    seed::on_boot(&ctx, &ctx.dev_shared(), &served(&manifest, files))
        .await
        .expect("boot")
        .expect("a fresh instance is seeded");
    assert_eq!(
        config::get_default(&ctx, KEY, "none")
            .await
            .expect("read the variables"),
        COLOR
    );
}
