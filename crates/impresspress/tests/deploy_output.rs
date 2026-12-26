//! What `impresspress deploy` says when it stops part-way: what it had
//! already changed by then, which version is live, and what to do.
//!
//! The binary deploys a project with stand-ins for `wrangler`, `cargo` and
//! `worker-build` (`support/cloudflare_cli.rs`), and both versions it uploads
//! are previewed at a small server here, which answers the deploy's requests
//! the way a Worker does.
//!
//! Without `embed-assets` the CLI has no assets of its own to publish, and
//! refuses such a deploy before it asks for anything to be migrated.

#![cfg(all(unix, feature = "embed-assets"))]

#[path = "support/cloudflare_cli.rs"]
mod cloudflare_cli;

use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::Arc,
    thread,
};

use impresspress::cli::helpers::cloudflare::{
    assets::{release_manifest_from_staged_dir, ReleaseManifest},
    prepared::{
        canonical_sha256, VerifiedReleaseAsset, VerifyResponse, PREPARE_ENDPOINT, VERIFY_ENDPOINT,
    },
};
use impresspress_core::{
    blocks::auth::bootstrap::NoAdministrator,
    builder::{BlockInitOutcome, BootReport, StepOutcome, DEPLOY_RESPONSE_SCHEMA_VERSION},
    flows::SITE_STORAGE_FOLDER,
    PreparedRuntimePlan, PreparedRuntimeStructure, WaferLockIdentity,
};

const DEPLOY_TOKEN: &str = "the-deploy-token";

/// The release assets of the project: the page of its site.
fn release() -> ReleaseManifest {
    let staged = tempfile::tempdir().unwrap();
    let site = staged.path().join(SITE_STORAGE_FOLDER);
    fs::create_dir_all(&site).unwrap();
    fs::write(site.join("index.html"), cloudflare_cli::PAGE).unwrap();
    release_manifest_from_staged_dir(staged.path()).unwrap()
}

/// The plan a Worker built from the stand-in's wasm exports for the project,
/// which has no `wafer.lock`.
fn plan() -> PreparedRuntimePlan {
    let wasm = impresspress_core::util::sha256_hex(cloudflare_cli::WORKER_WASM);
    PreparedRuntimePlan::new_with_config_generation(
        "site",
        canonical_sha256(&wasm).unwrap(),
        "1".repeat(32),
        WaferLockIdentity::absent(),
        release().prepared_identity().unwrap(),
        PreparedRuntimeStructure {
            application_blocks: Vec::new(),
            routes: Vec::new(),
            built_in_route_count: 0,
            block_settings: Default::default(),
            block_configs: Default::default(),
            final_block_configs: Default::default(),
            wrap_grants: Vec::new(),
            deployment_wrap_grants: Vec::new(),
        },
    )
    .unwrap()
}

/// The answer to a prepare request that did everything, on a site that has an
/// administrator: the status and body.
fn prepared() -> (u16, String) {
    prepared_with(None)
}

/// [`prepared`], on a site that has no administrator for the reason given.
fn prepared_with(no_administrator: Option<NoAdministrator>) -> (u16, String) {
    let report = BootReport {
        sealed: true,
        grants: StepOutcome::succeeded(),
        seed: StepOutcome::succeeded(),
        blocks: vec![BlockInitOutcome::succeeded("impresspress/admin")],
        degraded: Vec::new(),
        no_administrator,
        ok: true,
    };
    let body = serde_json::json!({
        "schema_version": DEPLOY_RESPONSE_SCHEMA_VERSION,
        "init_report": report,
        "plan": plan(),
    });
    (200, body.to_string())
}

/// The answer to a verify request that found everything in place.
fn verified() -> (u16, String) {
    let release = release();
    let page = &release.files[0];
    let body = serde_json::to_string(&VerifyResponse {
        schema_version: DEPLOY_RESPONSE_SCHEMA_VERSION,
        ok: true,
        summary: plan().summary().unwrap(),
        release_asset_verified: true,
        release_asset: Some(VerifiedReleaseAsset {
            logical_key: page.logical_key.clone(),
            immutable_key: release.immutable_key(&page.logical_key),
            sha256: page.sha256.clone(),
        }),
        password_hasher: impresspress_password::probe::Report {
            protocol: impresspress_password::protocol::PROTOCOL_VERSION,
            answer: impresspress_password::probe::Answer::MalformedHash,
        },
    });
    (200, body.unwrap())
}

/// Answer one request the way an unpromoted Worker version does: 404 without
/// the deploy token, `prepare` and [`verified`] on the two `/_deploy/`
/// endpoints, and 200 on every page.
fn answer(mut socket: TcpStream, prepare: &(u16, String)) {
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|end| end == b"\r\n\r\n") {
        let read = socket.read(&mut chunk).unwrap();
        assert!(read > 0, "the request ended inside its head");
        head.extend_from_slice(&chunk[..read]);
    }
    let head = String::from_utf8(head).unwrap();
    let request = head.lines().next().unwrap();
    let has_token = head
        .lines()
        .any(|line| line.eq_ignore_ascii_case(&format!("x-deploy-token: {DEPLOY_TOKEN}")));

    let (status, body) = if !has_token {
        (404, String::new())
    } else if request.starts_with(&format!("POST {PREPARE_ENDPOINT} ")) {
        prepare.clone()
    } else if request.starts_with(&format!("POST {VERIFY_ENDPOINT} ")) {
        verified()
    } else {
        (200, String::new())
    };
    write!(
        socket,
        "HTTP/1.1 {status} Answer\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

/// The address of a server that [`answer`]s every request until the test ends.
fn spawn_preview(prepare: (u16, String)) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let prepare = Arc::new(prepare);
    thread::spawn(move || {
        for socket in listener.incoming() {
            let prepare = prepare.clone();
            thread::spawn(move || answer(socket.unwrap(), &prepare));
        }
    });
    format!("http://{address}")
}

/// Deploy to a Worker that already exists, whose prepare request is answered
/// with `prepare`. Every `wrangler` command that contains `failing` fails.
/// Returns what [`cloudflare_cli::run_cli`] does.
fn deploy(prepare: (u16, String), failing: Option<&str>) -> (bool, String, Vec<String>) {
    let programs = cloudflare_cli::stand_ins();
    deploy_with(programs.path(), prepare, failing, &[])
}

/// [`deploy`] with the stand-ins in `answers`, and `exports` in the
/// environment beside the deploy token.
fn deploy_with(
    answers: &Path,
    prepare: (u16, String),
    failing: Option<&str>,
    exports: &[(&str, &str)],
) -> (bool, String, Vec<String>) {
    fs::write(
        answers.join("secrets"),
        "IMPRESSPRESS_DEPLOY_TOKEN\nWAFER_RUN__AUTH__JWT_SECRET\n\
         IMPRESSPRESS_PASSWORD_PEPPER_KEY\n",
    )
    .unwrap();
    fs::write(answers.join("preview"), spawn_preview(prepare)).unwrap();
    if let Some(command) = failing {
        fs::write(answers.join("fails"), command).unwrap();
    }
    cloudflare_cli::run_cli(
        answers,
        "",
        &[
            "deploy",
            "--target",
            "cloudflare",
            "--password-hasher",
            "keep",
        ],
        &[&[("IMPRESSPRESS_DEPLOY_TOKEN", DEPLOY_TOKEN)], exports].concat(),
    )
}

/// The account in the config that each wrangler command in `dir` was given,
/// each with the command, in order.
fn accounts(dir: &Path) -> Vec<(String, String)> {
    fs::read_to_string(dir.join("accounts"))
        .unwrap()
        .lines()
        .map(|line| line.split_once(' ').unwrap())
        .map(|(account, command)| (account.to_string(), command.to_string()))
        .collect()
}

/// Every wrangler command of a deploy is given a config with the account that
/// the project resolved, except `auth token`, which asks for the login: the one in `impresspress.toml`, or an exported one, which wins.
/// The deploy names it before it changes anything there. The second deploy
/// stops at its first upload.
#[test]
fn every_wrangler_command_of_a_deploy_works_in_the_projects_account() {
    let exported = [("CLOUDFLARE_ACCOUNT_ID", "acct-exported")];
    for (exports, account, failing) in [
        (&[][..], "acct", None),
        (
            &exported[..],
            "acct-exported",
            Some("/wrangler-candidate.toml"),
        ),
    ] {
        let programs = cloudflare_cli::stand_ins();
        let (ok, said, _) = deploy_with(programs.path(), prepared(), failing, exports);
        assert_eq!(ok, failing.is_none(), "{said}");
        assert!(!said.contains("has no administrator"), "{said}");
        assert_says(&said, &[&format!("-> Cloudflare account {account}\n")]);

        let given = accounts(programs.path());
        for (config, command) in &given {
            let login = command.starts_with("auth token");
            assert_eq!(config, if login { "none" } else { account }, "{command}");
        }
        let everything = [
            "deployments status",
            "secret list",
            "versions upload",
            "r2 object put --file",
            "r2 object put --pipe",
            "r2 object get --pipe",
            "auth token",
            "versions deploy",
            "triggers deploy",
        ];
        for command in &everything[..if ok { everything.len() } else { 3 }] {
            assert!(
                given.iter().any(|(_, ran)| ran.starts_with(command)),
                "{command}: {given:?}"
            );
        }
    }
}

/// A site without an administrator is deployed like any other, and the last
/// words of the deploy say what to set.
#[test]
fn a_deploy_of_a_site_without_an_administrator_ends_with_how_to_get_one() {
    let (ok, said, _) = deploy(prepared_with(Some(NoAdministrator::NothingSet)), None);
    assert!(ok, "{said}");
    let (_, end) = said.split_once("deploy complete").expect("the end");
    assert_says(
        end,
        &[
            "The site has no administrator yet. Set the address and the password",
            "with the environment variable CLOUDFLARE_ACCOUNT_ID set to acct, and deploy again:\n  \
             wrangler secret put WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL --name site\n  \
             wrangler secret put WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD --name site\n",
        ],
    );
}

/// Both Workers of these deploys hold a password pepper, which only the
/// password hasher reads. The deploy goes on, and says how to delete the main
/// Worker's.
#[test]
fn a_deploy_names_the_command_that_deletes_a_pepper_nothing_reads() {
    let (_, said, _) = deploy(prepared(), Some("/wrangler-candidate.toml"));
    let command = "with the environment variable CLOUDFLARE_ACCOUNT_ID set to acct:\n     \
                   wrangler secret delete IMPRESSPRESS_PASSWORD_PEPPER_KEY --name site\n";
    assert_says(
        &said,
        &["once this deploy is live. Delete it there then", command],
    );
}

/// Every one of `parts` is in `said`.
fn assert_says(said: &str, parts: &[&str]) {
    for part in parts {
        assert!(said.contains(part), "{part:?} missing from:\n{said}");
    }
}

/// The final version could not be uploaded, after the prepare request had
/// migrated the database: nothing was promoted.
#[test]
fn a_deploy_stopped_after_prepare_says_the_database_is_migrated_and_what_is_live() {
    let (ok, said, commands) = deploy(prepared(), Some("/wrangler-final.toml"));
    assert!(!ok, "{said}");
    assert_says(
        &said,
        &[
            "the database is already migrated for this release",
            "the previous version is still live",
            "run the deploy again",
            "wrangler versions upload failed",
        ],
    );
    assert!(
        !commands
            .iter()
            .any(|run| run.starts_with("versions deploy")),
        "{commands:?}"
    );
}

/// The prepare request itself failed, and may have migrated part of the
/// database before it did.
#[test]
fn a_deploy_stopped_by_prepare_says_the_database_may_be_migrated() {
    let failed = (500, "deploy_init: boot: seal failed".to_string());
    let (ok, said, commands) = deploy(failed, None);
    assert!(!ok, "{said}");
    assert_says(
        &said,
        &[
            "may already be migrated",
            "the previous version is still live",
            "run the deploy again",
            "deploy_init: boot: seal failed",
        ],
    );
    assert!(
        !commands
            .iter()
            .any(|run| run.contains("wrangler-final.toml")),
        "{commands:?}"
    );
}

/// The promotion failed, which wrangler can also report after it has made the
/// version live: the deploy does not guess, and names the command that says
/// which one is. It waits 30 s before its concurrency smoke, as every deploy
/// that gets this far.
#[test]
fn a_deploy_whose_promotion_failed_names_the_command_that_says_what_is_live() {
    let (ok, said, commands) = deploy(prepared(), Some("versions deploy"));
    assert!(!ok, "{said}");
    let promotion = commands.last().unwrap();
    assert!(
        promotion.starts_with("versions deploy final-1@100% --yes --config "),
        "{commands:?}\n{said}"
    );
    assert_says(
        &said,
        &[
            "the database is already migrated for this release",
            "either version final-1 or the previous version is live",
            "CLOUDFLARE_ACCOUNT_ID set to acct:\n  wrangler deployments status --name site\n",
            "run the deploy again",
        ],
    );
}

/// Only the command that applies the cron schedule failed, after the
/// promotion: the new version is live, and that one command is left to run.
#[test]
fn a_deploy_that_only_missed_its_schedule_says_the_new_version_is_live() {
    let (ok, said, commands) = deploy(prepared(), Some("triggers deploy"));
    assert!(!ok, "{said}");
    let promoted = "versions deploy final-1@100% --yes --config ";
    assert!(
        commands.iter().any(|run| run.starts_with(promoted)),
        "{commands:?}\n{said}"
    );
    let missed = commands.last().unwrap();
    assert!(missed.starts_with("triggers deploy --config "), "{missed}");
    assert_says(
        &said,
        &[
            "version final-1 is live",
            "only the cron schedule was not applied",
            &format!("wrangler {missed}"),
        ],
    );
    assert!(!said.contains("the previous version"), "{said}");
}

/// A Worker is always a release build, so every deploy says how its release
/// profile could make it smaller and how large the module is, with or without
/// `--release`. This one stops at its first upload, before anything is
/// migrated or promoted, and has nothing to add to that command's error.
#[test]
fn every_deploy_checks_the_release_profile_and_the_wasm_size() {
    let (ok, said, _) = deploy(prepared(), Some("/wrangler-candidate.toml"));
    assert!(!ok, "{said}");
    assert_says(
        &said,
        &[
            "Suggested [profile.release]",
            "-> WASM:",
            "wrangler versions upload failed",
        ],
    );
    assert!(!said.contains("migrated"), "{said}");
    // What `impresspress build` names as the next step is this deploy.
    assert!(!said.contains("Next step"), "{said}");
}
