//! Embed × Cloudflare flow: cross-compile a consumer crate to wasm32,
//! generate wrangler.toml + stage assets, optionally deploy via wrangler.

use std::path::Path;

use anyhow::{bail, Result};
use impresspress_core::{
    blocks::auth::JWT_SECRET_KEY, config_vars::DEPLOY_TOKEN_KEY, flows::SITE_STORAGE_FOLDER,
};
use impresspress_server::PAGE_FOLDERS;

use crate::cli::helpers::cloudflare::{
    analytics, assets, build as cf_build, deploy as cf_deploy, env, first_create,
    password_hasher::{self, PasswordHasherMode},
    prepared::TwoStageDeploymentGate,
    profile_check, wrangler,
};

pub async fn build(repo_root: &Path) -> Result<()> {
    build_artifacts(repo_root, PasswordHasherMode::Deploy).await?;

    println!();
    println!("Next step: impresspress deploy --target cloudflare");
    Ok(())
}

/// Build what a deploy uploads. Under [`PasswordHasherMode::Keep`] the
/// password-hasher Worker is not built — nothing would deploy it — but its
/// config is still generated: the deploy reads the hasher's secret names and
/// deployment through it.
async fn build_artifacts(repo_root: &Path, password_hasher: PasswordHasherMode) -> Result<()> {
    let cfg = env::load(repo_root)?;

    let out_dir = wrangler::out_dir(repo_root);
    if out_dir.exists() {
        std::fs::remove_dir_all(&out_dir)?;
    }
    std::fs::create_dir_all(&out_dir)?;

    let wrangler_path = wrangler::generate(&cfg, repo_root, &out_dir)?;
    println!("-> {}", wrangler_path.display());
    let hasher_path = wrangler::generate_password_hasher(&cfg, &out_dir)?;
    println!("-> {}", hasher_path.display());

    // Inspect [profile.release] before we kick off the long cargo build.
    // Warns only — doesn't block — but surfaces the most common cause of
    // missing the Workers 1-second startup-CPU budget, which `wrangler
    // deploy` enforces at deploy-validation time (error code 10021), not
    // as a per-request runtime failure. After the configs, which refuse a
    // project's overrides before any command runs.
    profile_check::check_release_profile(repo_root)?;
    cf_build::run(repo_root).await?;

    // The password-hasher Worker the main Worker's crypto service calls: its
    // own crate, staged against the consumer's `impresspress-password`.
    match password_hasher {
        PasswordHasherMode::Deploy => {
            let hasher_wasm = password_hasher::build(repo_root).await?;
            if let Ok(meta) = std::fs::metadata(&hasher_wasm) {
                println!(
                    "-> password-hasher Worker {} ({:.1} KB)",
                    hasher_wasm.display(),
                    meta.len() as f64 / 1024.0
                );
            }
        }
        PasswordHasherMode::Keep => {
            println!("-> password-hasher Worker not built (--password-hasher keep)")
        }
    }

    // Post-build: measure the produced WASM. Warns if it's likely to
    // exceed the Workers startup-CPU cap on cold-start.
    profile_check::check_wasm_size(&repo_root.join("build/index_bg.wasm"))?;

    let report = assets::stage(
        repo_root,
        &out_dir,
        cfg.r2.release_assets_dir.as_deref(),
        &cfg.r2.release_assets_prefix,
        &cfg.r2.release_assets_exclude,
    )?;
    println!(
        "-> staged {} files ({:.1} KB) into {}/assets/",
        report.files_copied,
        report.bytes_copied as f64 / 1024.0,
        out_dir.display(),
    );
    match &report.site_dir {
        Some(dir) => println!(
            "  (site {} staged under {})",
            dir.display(),
            SITE_STORAGE_FOLDER,
        ),
        None => println!(
            "  (no site: neither {} exists)",
            PAGE_FOLDERS.join("/ nor ") + "/",
        ),
    }
    if !report.dirs_skipped.is_empty() {
        println!("  (skipped missing dirs: {:?})", report.dirs_skipped);
    }
    if !report.files_excluded.is_empty() {
        println!(
            "  ({} files held out of the release set by \
             cloudflare.r2.release_assets_exclude)",
            report.files_excluded.len(),
        );
    }
    Ok(())
}

pub async fn serve(repo_root: &Path, port: Option<u16>) -> Result<()> {
    let wrangler = first_create::Wrangler::default();
    build_artifacts(repo_root, PasswordHasherMode::Deploy).await?;

    let out_dir = wrangler::out_dir(repo_root);
    run_wrangler_dev(&wrangler, &out_dir, port.unwrap_or(8787)).await
}

/// Run `wrangler dev` over the configs [`build_artifacts`] wrote to `out_dir`,
/// prepare the local database, and wait until it ends. The local Worker's
/// deploy token and token secret are new for each run, given with a `--var`
/// each.
async fn run_wrangler_dev(
    wrangler: &first_create::Wrangler,
    out_dir: &Path,
    local_port: u16,
) -> Result<()> {
    let wrangler_toml = out_dir.join("wrangler.toml");
    let hasher_toml = out_dir.join(wrangler::PASSWORD_HASHER_CONFIG_FILE);

    // Ephemeral deploy token for this serve session: lets us drive the same
    // /_deploy/init funnel a production deploy uses (migrations + seeds,
    // auto_generate vars included) against the local D1. `wrangler dev`
    // resolves `--var` bindings through `env.secret()`.
    let dev_token = impresspress_core::util::hex_encode(&random_secret_bytes()?);
    // An ephemeral token secret, without which the Worker answers every
    // request with a 503. Every `serve` starts with an empty local database,
    // so no sign-in outlives its session anyway. An exported one is not used:
    // `deploy` reads the deployed Worker's from there, and a `--var` stands in
    // the process table.
    let token_secret = impresspress_core::util::hex_encode(&random_secret_bytes()?);

    // `wrangler dev` is a long-running child: spawn (not status) so we can
    // POST the init funnel once it is up, then wait for it.
    let mut dev = tokio::process::Command::from(wrangler.command());
    // Both Workers in one session, the main one first (it serves the port):
    // the main Worker's Durable Object binding names the hasher's script,
    // which `wrangler dev` resolves to the second config.
    dev.args(["dev", "--config"])
        .arg(&wrangler_toml)
        .arg("--config")
        .arg(&hasher_toml);
    dev.args(["--port", &local_port.to_string()]);
    dev.args(["--var", &format!("{DEPLOY_TOKEN_KEY}:{dev_token}")]);
    dev.args(["--var", &format!("{JWT_SECRET_KEY}:{token_secret}")]);
    let mut child = dev.spawn()?;

    let local_url = format!("http://localhost:{local_port}");
    match wait_and_run_local_init(&mut child, &local_url, &dev_token).await {
        Ok((ok, report)) => {
            if ok {
                println!("-> local /_deploy/init ok (migrations + seeds applied)");
            } else {
                eprintln!("-> local /_deploy/init reported failures:\n{report}");
                eprintln!(
                    "-> retry manually: {}",
                    manual_seed_hint(&local_url, &dev_token)
                );
            }
        }
        // Child already exited: nothing is listening at `local_url`, so
        // there's nothing to "serve anyway" and no worker to receive a
        // manual POST. `child.wait()` below re-observes the same exit and
        // `bail!`s with the real status.
        Err(LocalInitError::ChildExited(msg)) => eprintln!("-> {msg}"),
        // Still probing when the retry budget ran out, but the child is
        // still alive — it may just be slow to start. Serving anyway and
        // suggesting a manual retry remains reasonable.
        Err(LocalInitError::Unreachable(e)) => eprintln!(
            "-> local /_deploy/init not reachable ({e}); serving anyway — {}",
            manual_seed_hint(&local_url, &dev_token)
        ),
    }

    let status = child.wait().await?;
    if !status.success() {
        bail!("wrangler dev failed (exit {:?})", status.code());
    }
    Ok(())
}

/// Shared "you can trigger deploy-init yourself" hint text, used by both
/// the funnel-failure branch (the funnel ran but reported failures) and
/// the unreachable-but-still-alive branch (probing timed out, but wrangler
/// is still up) so their wording can't drift apart. Do NOT use this for a
/// `LocalInitError::ChildExited` — nothing is listening at `local_url` to
/// receive the POST.
fn manual_seed_hint(local_url: &str, token: &str) -> String {
    format!("POST {local_url}/_deploy/init with header x-deploy-token: {token} to seed manually")
}

/// Why the deploy-init funnel didn't run against the local `wrangler dev`
/// worker. `serve()` needs this distinction to pick an accurate message: a
/// child that already exited isn't coming back to serve a manual POST,
/// whereas a child that's merely slow to start might still answer one.
#[derive(Debug)]
enum LocalInitError {
    /// `wrangler dev` exited before `/_deploy/init` became reachable — the
    /// funnel never ran and nothing is listening to retry against.
    ChildExited(String),
    /// The worker never became reachable within the retry budget, but the
    /// child is still alive.
    Unreachable(anyhow::Error),
}

impl std::fmt::Display for LocalInitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LocalInitError::ChildExited(msg) => write!(f, "{msg}"),
            LocalInitError::Unreachable(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LocalInitError {}

impl From<std::io::Error> for LocalInitError {
    fn from(e: std::io::Error) -> Self {
        LocalInitError::Unreachable(anyhow::anyhow!(e))
    }
}

/// Poll until the local worker answers, then run the deploy-init funnel
/// against it. Bounded: ~60s of connect retries.
///
/// Checks `child` for an early exit before each retry sleep so a wrangler
/// crash surfaces as a distinct [`LocalInitError::ChildExited`] instead of
/// masquerading as 60s of generic "not reachable" connect failures — the
/// exit status is consumed on the first `Ok(Some(_))` from `try_wait()`, so
/// this is the only place that can observe it.
async fn wait_and_run_local_init(
    child: &mut tokio::process::Child,
    local_url: &str,
    token: &str,
) -> Result<(bool, String), LocalInitError> {
    const ATTEMPTS: u32 = 120;
    const INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
    let mut last_err = None;
    for _ in 0..ATTEMPTS {
        match cf_deploy::call_deploy_init(local_url, token).await {
            Ok(out) => return Ok(out),
            Err(e) => {
                last_err = Some(e);
                if let Some(status) = child.try_wait()? {
                    return Err(LocalInitError::ChildExited(format!(
                        "wrangler dev exited ({status}) before /_deploy/init became \
                         reachable — see wrangler output above"
                    )));
                }
                tokio::time::sleep(INTERVAL).await;
            }
        }
    }
    Err(LocalInitError::Unreachable(last_err.unwrap_or_else(|| {
        anyhow::anyhow!("wrangler dev never became reachable")
    })))
}

/// Build the project and make it the live version of its Worker. A deploy that
/// stops after it asked for the database to be migrated says how far it got
/// and which version is live ([`TwoStageDeploymentGate::explain`]).
pub async fn deploy(repo_root: &Path, password_hasher_mode: PasswordHasherMode) -> Result<()> {
    let mut deployment_gate = TwoStageDeploymentGate::new();
    run_deploy(repo_root, password_hasher_mode, &mut deployment_gate)
        .await
        .map_err(|error| deployment_gate.explain(error))
}

/// The steps of [`deploy`], each recorded in `deployment_gate` once it is done.
async fn run_deploy(
    repo_root: &Path,
    password_hasher_mode: PasswordHasherMode,
    deployment_gate: &mut TwoStageDeploymentGate,
) -> Result<()> {
    let cfg = env::load(repo_root)?;
    let token_key = DEPLOY_TOKEN_KEY;

    // Before anything on the account is asked for or changed: a secret that
    // the overrides set as a var stands in the way of the one set below.
    wrangler::check_overrides(&cfg, repo_root)?;
    println!("-> Cloudflare account {}", cfg.account_id);

    // Before the build: does the main Worker exist yet? A site's first deploy
    // creates it (step 0a below); any later one needs the operator's deploy
    // token, and is refused here, not after minutes of building, without it.
    // An existing Worker missing either deploy secret (a first deploy that
    // stopped part-way) is given it here.
    let wrangler_cli = first_create::Wrangler::default();
    let placeholder_toml =
        first_create::generate_placeholder(&cfg, &repo_root.join(first_create::FIRST_CREATE_DIR))?;
    let worker_secrets =
        first_create::resolve_worker_secrets(|name| std::env::var(name).ok(), random_secret_bytes)?;
    let site = first_create::Worker::main(&cfg);
    let main_worker = first_create::plan_main_worker(
        &wrangler_cli,
        &placeholder_toml,
        &site,
        &worker_secrets,
        std::env::var(token_key).ok(),
    )?;

    build_artifacts(repo_root, password_hasher_mode).await?;

    let out_dir = wrangler::out_dir(repo_root);
    let wrangler_toml = out_dir.join("wrangler.toml");
    // `build()` emits a developer config with a Wrangler build hook for
    // `wrangler dev`. A deploy consumes the artifact already produced by
    // that build through a second, upload-only config. This prevents
    // either `versions upload` from compiling the Rust worker a second time.
    let assets_root = out_dir.join("assets");
    let release_assets = assets::release_manifest_from_staged_dir(&assets_root)?;
    let wasm_path = repo_root.join("build/index_bg.wasm");
    let wasm_sha256 = cf_deploy::artifact_sha256(&wasm_path)?;
    let application_identity =
        crate::cli::helpers::cloudflare::prepared::ApplicationArtifactIdentity::from_repo(
            repo_root,
            cfg.worker_name.clone(),
            &wasm_path,
        )?;
    let prepared_release_assets = release_assets.prepared_identity()?;

    // 0. The password-hasher Worker first. Every version of the main Worker
    //    this deploy uploads — the candidate `/_deploy/prepare` runs in, the
    //    final one verified below — hashes through whichever hasher is
    //    deployed, so the one it will call has to be live before any of them
    //    runs: this build's (`deploy`, the default), or the one already
    //    deployed (`--password-hasher keep`). Either way the final version's
    //    `/_deploy/verify` probes it before promotion. The live main Worker
    //    keeps working meanwhile: the hasher answers the previous release's
    //    protocol version too.
    let hasher_toml = out_dir.join(wrangler::PASSWORD_HASHER_CONFIG_FILE);
    match password_hasher::release(
        &wrangler_cli,
        &hasher_toml,
        password_hasher_mode,
        &wrangler::password_hasher_vars(&cfg.password_hasher),
    )? {
        password_hasher::HasherRelease::Deployed => {
            deployment_gate.password_hasher_deployed()?;
            println!(
                "-> deployed password-hasher Worker {}",
                cfg.password_hasher.worker_name
            );
        }
        password_hasher::HasherRelease::Kept { version_id } => {
            deployment_gate.password_hasher_kept(&version_id)?;
            println!(
                "-> kept password-hasher Worker {} at version {version_id} (not built, not \
                 deployed)",
                cfg.password_hasher.worker_name
            );
        }
    }

    // 0a. The main Worker. `wrangler versions upload` cannot create one, so
    //     a site's first deploy creates it here as a placeholder that answers
    //     503, with the deploy token and JWT secret its `/_deploy/*`
    //     endpoints need; the final version promoted below replaces it.
    let deploy_token = match main_worker {
        first_create::MainWorkerPlan::Existing { deploy_token } => deploy_token,
        first_create::MainWorkerPlan::Create => {
            let deploy_token = first_create::create_main_worker(
                &wrangler_cli,
                &placeholder_toml,
                &site,
                &worker_secrets,
            )?;
            println!(
                "-> created Worker {} (a placeholder answering 503 until this deploy promotes)",
                cfg.worker_name
            );
            deploy_token
        }
    };
    deployment_gate.main_worker_ready()?;

    // 0b. A site that set its pepper before hashing moved still has the keys
    //     on the main Worker, which reads them no longer. Uploading on would
    //     lock out peppered accounts and write unpeppered hashes, so the
    //     deploy stops here until they are on the hasher (secret names only).
    let site_secrets = cf_deploy::wrangler_secret_names(&wrangler_cli, &wrangler_toml)?;
    let leftovers = password_hasher::check_pepper_placement(
        &site_secrets,
        &cf_deploy::wrangler_secret_names(&wrangler_cli, &hasher_toml)?,
        &first_create::Worker::password_hasher(&cfg),
    )?;
    deployment_gate.pepper_placement_checked()?;
    for name in leftovers {
        eprintln!(
            "-> note: {name} is on the password-hasher Worker and still on {} too, which no \
             longer reads it once this deploy is live. Delete it there then, or when you no longer \
             need to go back to a release that hashes in the main Worker, {}:\n     {}",
            cfg.worker_name,
            first_create::in_the_account(&cfg.account_id),
            password_hasher::delete_leftover_command(name, &site)
        );
    }

    let candidate_toml = wrangler::generate_candidate_upload(
        &cfg,
        repo_root,
        &out_dir,
        &release_assets,
        &application_identity,
    )?;
    println!(
        "-> upload artifact {} ({})",
        wasm_path.display(),
        application_identity.application_build_sha256
    );
    println!(
        "-> release assets {} files (sha256 {}, prefix {})",
        release_assets.files.len(),
        release_assets.asset_set_sha256,
        release_assets.immutable_prefix
    );

    // 1. Upload the dynamic, unpromoted preparation candidate. It has no
    //    packaged plan and is never eligible for promotion.
    let candidate = cf_deploy::wrangler_versions_upload(&wrangler_cli, &candidate_toml)?;
    cf_deploy::verify_artifact_sha256(&wasm_path, &wasm_sha256)?;
    application_identity.verify_repo(repo_root, &wasm_path)?;
    deployment_gate.candidate_uploaded(&candidate.version_id, &wasm_sha256)?;
    println!(
        "-> uploaded preparation candidate {} (preview {})",
        candidate.version_id, candidate.preview_url
    );
    cf_deploy::smoke_preview_lockdown(&candidate.preview_url).await?;
    println!("-> preparation candidate preview lockdown verified");
    // Cloudflare's own reported size for the exact bundle it received —
    // prefer this over the pre-upload `.wasm` byte heuristic in
    // `profile_check` when deciding whether size is actually a problem.
    profile_check::report_upload_size(candidate.upload_size);

    // 2. Populate and byte-verify immutable external R2 release assets before
    //    candidate initialization. Manifests bind them to this Worker version.
    //    Mutable logical keys are deliberately left untouched so the active
    //    legacy Worker and legacy rollbacks continue to see their old assets.
    let release_upload = cf_deploy::r2_upload_release(
        &wrangler_cli,
        &wrangler_toml,
        &cfg.r2.bucket_name,
        &assets_root,
        &release_assets,
        &candidate.version_id,
        &wasm_sha256,
    )?;
    println!(
        "-> uploaded {} immutable R2 files and {} metadata objects; \
         verified {} objects (deployment record {})",
        release_upload.immutable_files_uploaded,
        release_upload.metadata_objects_uploaded,
        release_upload.objects_verified,
        release_upload.deployment_record_key,
    );

    // Publish impresspress's own UI asset set (CSS/JS/fonts/logos) to R2 at
    // their hashed filenames. Independent of this app's release assets
    // above: these are the shared static assets a lean (no `embed-assets`)
    // Cloudflare build drops at compile time, and `IMPRESSPRESS_ASSET_BASE_URL`
    // (set in every generated wrangler config via
    // `assets::resolve_asset_base_url`, see `wrangler::base_toml`) points
    // `/b/static/` at wherever they land here — served back out by
    // `impresspress_cloudflare::run_with_config`'s R2 read-through
    // (`static_asset_target` / `serve_static_asset_from_r2`), not by the
    // (compiled-out) embedded byte path.
    if !cfg.r2.bucket_name.is_empty() {
        #[cfg(feature = "embed-assets")]
        {
            let ui_asset_upload =
                cf_deploy::r2_upload_ui_assets(&wrangler_cli, &wrangler_toml, &cfg.r2.bucket_name)?;
            println!(
                "-> published {} UI asset object(s) to R2",
                ui_asset_upload.uploaded
            );
        }
        // An R2 bucket is configured, so the deployed worker expects to read
        // its UI assets (CSS/JS/fonts/logos) back from R2 at
        // `/b/static/{filename}`. Without `embed-assets`, this CLI binary
        // has no asset bytes compiled in to publish there — proceeding would
        // silently leave the bucket empty and every `/b/static/` request on
        // the live site 404ing. Fail the deploy loudly instead, before any
        // candidate is promoted, rather than let this ship broken.
        #[cfg(not(feature = "embed-assets"))]
        bail!(
            "cloudflare.r2.bucket_name is configured, but this `impresspress` CLI binary was \
             built without the `embed-assets` feature, so it has no UI asset bytes to publish \
             to R2. Rebuild the CLI with default features (or explicitly with \
             `--features embed-assets`) before running `deploy cloudflare` against an \
             R2-backed target."
        );
    }
    deployment_gate.assets_verified()?;

    // 3. One authenticated request owns every mutation: migrate, seed, reload
    //    final structural state, and export the strict immutable plan.
    let prepared_response =
        cf_deploy::call_deploy_prepare(&candidate.preview_url, &deploy_token).await?;
    prepared_response
        .plan
        .verify_compatibility(
            &application_identity.application_id,
            &application_identity.application_build_sha256,
            &application_identity.dependency_lock,
            &prepared_release_assets,
        )
        .map_err(|error| anyhow::anyhow!("prepared candidate identity mismatch: {error}"))?;
    deployment_gate.prepared()?;
    println!(
        "-> prepared plan {} ({} blocks, {} routes)",
        prepared_response.plan.plan_hash,
        prepared_response.plan.structure.application_blocks.len(),
        prepared_response.plan.structure.routes.len()
    );

    // 4. Package deterministic JS/Text modules around the already-built Wasm
    //    and upload the final candidate. No Rust/Wasm build occurs here.
    let prepared_module = crate::cli::helpers::cloudflare::prepared::stage_prepared_module(
        &out_dir,
        &prepared_response.plan,
    )?;
    let final_toml = wrangler::generate_final_upload(
        &cfg,
        repo_root,
        &out_dir,
        &release_assets,
        &application_identity,
        &prepared_module,
    )?;
    // Written now, for step 7: once the version is live, only the command that
    // applies these settings is left to fail.
    let triggers_toml = wrangler::generate_triggers(&cfg, repo_root, &out_dir)?;
    let final_upload = cf_deploy::wrangler_versions_upload(&wrangler_cli, &final_toml)?;
    cf_deploy::verify_artifact_sha256(&wasm_path, &wasm_sha256)?;
    application_identity.verify_repo(repo_root, &wasm_path)?;
    crate::cli::helpers::cloudflare::prepared::verify_prepared_module(&prepared_module)?;
    deployment_gate.final_uploaded(&final_upload.version_id, &wasm_sha256)?;
    println!(
        "-> uploaded final candidate {} (preview {}, same Wasm sha256 {})",
        final_upload.version_id, final_upload.preview_url, wasm_sha256
    );
    profile_check::report_upload_size(final_upload.upload_size);

    let final_record = cf_deploy::r2_upload_final_deployment_record(
        &wrangler_cli,
        &wrangler_toml,
        &cfg.r2.bucket_name,
        &release_assets,
        &final_upload.version_id,
        &wasm_sha256,
        &prepared_response.plan.plan_hash,
    )?;
    println!("-> verified final deployment record {final_record}");

    // 5. The final version must prove it parsed/applied the packaged plan and
    //    can read an immutable representative asset, then serve a normal
    //    route. Neither request reruns migrations or seeds.
    let verified = cf_deploy::call_deploy_verify(
        &final_upload.preview_url,
        &deploy_token,
        &prepared_response.plan,
        &release_assets,
    )
    .await?;
    println!(
        "-> password-hasher Worker answered the final candidate's probe in protocol \
         version {} ({:?})",
        verified.password_hasher.protocol, verified.password_hasher.answer
    );
    cf_deploy::smoke_preview_lockdown(&final_upload.preview_url).await?;
    cf_deploy::smoke_authenticated_get(&final_upload.preview_url, &deploy_token, "/health").await?;
    // The memory report below counts the smoke's requests only, so its window
    // opens here, after verify, lockdown and `/health`.
    let smoke_since = impresspress_core::util::now_rfc3339();
    let smoke = cf_deploy::smoke_authenticated_concurrency(
        &final_upload.preview_url,
        &deploy_token,
        &cfg.deploy_smoke_paths,
        cf_deploy::KV_PROPAGATION_SETTLE,
    )
    .await;
    // How close the smoke came to the 128 MB isolate limit, read back from
    // Cloudflare's analytics — printed whether the smoke passed or not, since
    // a failed smoke is when the peak matters most.
    analytics::report_candidate_memory(
        &wrangler_cli,
        &analytics::CandidateWindow {
            account_id: &cfg.account_id,
            script_name: &cfg.worker_name,
            version_id: &final_upload.version_id,
            since: &smoke_since,
        },
        cf_deploy::CONCURRENT_SMOKE_TOTAL_REQUESTS as u64,
    )
    .await;
    smoke?;
    deployment_gate.final_verified()?;
    println!(
        "-> final candidate plan, release asset, preview lockdown, /health, and \
         mixed 160-request P32 workload verified"
    );

    // 6. Only the prepared second upload is eligible for promotion.
    deployment_gate.authorize_promotion()?;
    cf_deploy::wrangler_versions_promote(
        &wrangler_cli,
        &final_upload.version_id,
        &final_upload.wrangler_toml,
        &site,
    )?;
    deployment_gate.promoted(&final_upload.version_id)?;
    println!("-> promoted {}", final_upload.version_id);

    // 7. Worker-level settings last. Neither `wrangler versions upload` nor
    //    `wrangler versions deploy` applies them — they are not part of a
    //    Worker version — so the `[triggers] crons` schedule reaches the live
    //    Worker only here. After promotion, deliberately: the schedule points
    //    at whatever code is serving, and before the promotion that is the
    //    previous version.
    cf_deploy::wrangler_triggers_deploy(&wrangler_cli, &triggers_toml)?;
    println!(
        "-> applied worker-level settings ({})",
        if cfg.crons.is_empty() {
            "no cron schedule".to_string()
        } else {
            format!("crons {}", cfg.crons.join(", "))
        }
    );

    println!();
    match deployment_gate.kept_password_hasher() {
        Some(version_id) => println!(
            "deploy complete (password-hasher Worker {} kept at version {version_id})",
            cfg.password_hasher.worker_name
        ),
        None => println!("deploy complete"),
    }
    if prepared_response.init_report.no_administrator {
        println!("\n{}", wrangler::first_admin_advice(&site_secrets, &cfg));
    }
    Ok(())
}

/// `impresspress deploy --target cloudflare secret`: set the worker secrets the
/// deploy funnel needs (`IMPRESSPRESS_DEPLOY_TOKEN` + the auth JWT secret) via `wrangler
/// secret put`. Each value is taken from the same-named env var when set
/// (a JWT secret of fewer than 32 bytes is refused), otherwise a fresh 32-byte
/// hex token is generated — for the JWT secret that signs every user out.
/// `impresspress deploy` sets both itself when it creates a site's Worker;
/// this is for setting them again. Requires the generated `wrangler.toml` (run
/// `impresspress build --target cloudflare` first), and works in the account
/// that names; another one in the environment is refused.
pub async fn deploy_secret(repo_root: &Path) -> Result<()> {
    let out_dir = wrangler::out_dir(repo_root);
    let wrangler_toml = out_dir.join("wrangler.toml");
    if !wrangler_toml.exists() {
        bail!(
            "wrangler.toml not found at {}. Run `impresspress build --target cloudflare` first.",
            wrangler_toml.display()
        );
    }

    let secrets =
        first_create::resolve_worker_secrets(|name| std::env::var(name).ok(), random_secret_bytes)?;
    let worker = wrangler::worker_of(&wrangler_toml)?;
    let account = &worker.account_id;
    let exported = std::env::var(env::ACCOUNT_ID_VAR).ok();
    env::refuse_account_not_built_for(exported.as_deref(), account, &wrangler_toml)?;
    println!("-> Cloudflare account {account}");
    first_create::put_worker_secrets(
        &first_create::Wrangler::default(),
        &wrangler_toml,
        &worker,
        &secrets,
    )
}

/// 32 random bytes for a generated worker secret (64 hex characters).
fn random_secret_bytes() -> Result<[u8; 32]> {
    let mut buf = [0u8; 32];
    getrandom::getrandom(&mut buf).map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A child that exits immediately (no wrangler binary needed) must be
    /// detected between connect retries: `wait_and_run_local_init` should
    /// report "wrangler dev exited" rather than exhausting all ~60s of
    /// retries against a port nothing is listening on.
    #[tokio::test]
    async fn wait_and_run_local_init_detects_dead_child() {
        let mut child = tokio::process::Command::new("true")
            .spawn()
            .expect("spawn `true`");

        // Port 1 is unassigned on loopback — connections are refused near-
        // instantly rather than timing out, so a dead child is what makes
        // the loop exit quickly instead of the 60s retry budget.
        let err = wait_and_run_local_init(&mut child, "http://127.0.0.1:1", "token")
            .await
            .expect_err("dead child must surface as an error, not a 60s hang");

        assert!(
            err.to_string().contains("wrangler dev exited"),
            "expected a wrangler-death error, got: {err}"
        );
    }

    /// The child-death case must be distinguishable from a generic
    /// "unreachable" timeout — `serve()` picks its message off the enum
    /// variant, not by pattern-matching the error text, so pin the variant
    /// directly.
    #[tokio::test]
    async fn wait_and_run_local_init_dead_child_yields_child_exited_variant() {
        let mut child = tokio::process::Command::new("true")
            .spawn()
            .expect("spawn `true`");

        let err = wait_and_run_local_init(&mut child, "http://127.0.0.1:1", "token")
            .await
            .expect_err("dead child must surface as an error, not a 60s hang");

        assert!(
            matches!(err, LocalInitError::ChildExited(_)),
            "expected LocalInitError::ChildExited, got: {err:?}"
        );
    }

    /// Every session's Worker gets a deploy token and a token secret it can
    /// use, and no later session gets the same ones. A stand-in `wrangler`
    /// records its arguments and ends.
    #[cfg(unix)]
    #[tokio::test]
    async fn each_session_gets_a_new_deploy_token_and_token_secret() {
        use std::{fs, os::unix::fs::symlink};

        let dir = tempfile::tempdir().expect("a folder");
        let arguments = dir.path().join("arguments");
        let stand_in = dir.path().join("wrangler");
        // Linked, not written: `program` in `tests/support/cloudflare_cli.rs`
        // says why.
        symlink(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/stand_ins/record-arguments"
            ),
            &stand_in,
        )
        .expect("place the stand-in");

        let wrangler = first_create::Wrangler::at(&stand_in);
        let mut sessions = Vec::new();
        for _ in 0..2 {
            // Port 1, where nothing listens: see
            // `wait_and_run_local_init_detects_dead_child`.
            run_wrangler_dev(&wrangler, dir.path(), 1)
                .await
                .expect("a session");
            let given = fs::read_to_string(&arguments).expect("the arguments");
            let given: Vec<&str> = given.lines().collect();
            let vars: Vec<(String, String)> = given
                .windows(2)
                .filter(|pair| pair[0] == "--var")
                .map(|pair| pair[1].split_once(':').expect("KEY:VALUE"))
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect();
            let keys: Vec<&str> = vars.iter().map(|(key, _)| key.as_str()).collect();
            assert_eq!(keys, [DEPLOY_TOKEN_KEY, JWT_SECRET_KEY]);
            impresspress_core::crypto::JwtSecret::new(vars[1].1.clone())
                .expect("a secret the Worker can use");
            sessions.push(vars);
        }
        for (first, second) in sessions[0].iter().zip(&sessions[1]) {
            assert_ne!(first.1, second.1, "{}", first.0);
        }
    }
}
