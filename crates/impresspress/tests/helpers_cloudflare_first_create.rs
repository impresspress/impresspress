//! `impresspress deploy`'s first-create step against a stand-in `wrangler`.
//!
//! [`Wrangler::at`] runs a shell script that answers the way wrangler does
//! and records its arguments and stdin, so these tests pin the command lines
//! the CLI sends and how it reads the answers — Cloudflare's "no such
//! Worker" error included — without a Cloudflare account. Then the whole
//! first-create sequence runs through that same script: plan, create,
//! secrets. A configuration the CLI refuses stops it before any of that.

#![cfg(unix)]

#[path = "support/cloudflare_cli.rs"]
mod cloudflare_cli;

use std::fs;

use cloudflare_cli::{calls, fake_wrangler, project, run_cli, run_in, stand_ins};
use impresspress::cli::helpers::cloudflare::{
    first_create::{
        create_main_worker, generate_placeholder, plan_main_worker, resolve_worker_secrets,
        MainWorkerPlan, Worker, Wrangler, PLACEHOLDER_MODULE,
    },
    wrangler::{CloudflareConfig, D1Config, PasswordHasherConfig, R2Config},
};

/// The shortest token secret there is: 32 bytes.
const SECRET: &str = "0123456789abcdef0123456789abcdef";

fn sample_cfg() -> CloudflareConfig {
    CloudflareConfig {
        account_id: "acct".into(),
        worker_name: "site".into(),
        compatibility_date: "2026-05-01".into(),
        d1: D1Config {
            binding: "DB".into(),
            database_name: "site-db".into(),
            database_id: "00000000-0000-0000-0000-000000000000".into(),
        },
        r2: R2Config {
            binding: "STORAGE".into(),
            bucket_name: "site-assets".into(),
            release_assets_dir: None,
            release_assets_prefix: Default::default(),
            release_assets_exclude: Vec::new(),
        },
        wrangler_overrides_path: None,
        head_sampling_rate: 1.0,
        d1_calls_per_invocation: 1000,
        crons: Vec::new(),
        deploy_smoke_paths: vec!["/health".into()],
        password_hasher: PasswordHasherConfig {
            worker_name: "site-password-hasher".into(),
            shards: 8,
            pepper_required: false,
        },
    }
}

fn site() -> Worker {
    Worker::main(&sample_cfg())
}

/// The existence check is `wrangler deployments status` on the placeholder
/// config, and each of its three answers reads the way it must.
#[test]
fn the_existence_check_reads_wranglers_three_answers() {
    use impresspress::cli::helpers::cloudflare::first_create::WorkerCommands;

    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("wrangler.toml");
    let wrangler = Wrangler::at(fake_wrangler(tmp.path(), "exists"));

    assert!(wrangler.worker_exists(&config).unwrap());
    fs::write(tmp.path().join("status"), "absent").unwrap();
    assert!(!wrangler.worker_exists(&config).unwrap());
    fs::write(tmp.path().join("status"), "logged-out").unwrap();
    let err = wrangler.worker_exists(&config).unwrap_err().to_string();
    assert!(
        err.contains("Not logged in") && err.contains("unknown"),
        "a failure that is not 10007 is not an absent Worker: {err}"
    );

    let expected = format!("deployments status --json --config {}", config.display());
    assert_eq!(
        calls(tmp.path()),
        [expected.clone(), expected.clone(), expected]
    );
}

/// A site's first deploy, end to end through the stand-in: the Worker is
/// absent, so no token is needed up front; creation deploys the placeholder
/// config and then puts both secrets on stdin; the token handed back is the
/// one put. A second deploy then finds the Worker and wants that token.
#[test]
fn a_first_deploy_creates_the_worker_and_the_next_one_needs_its_token() {
    let tmp = tempfile::tempdir().unwrap();
    let wrangler = Wrangler::at(fake_wrangler(tmp.path(), "absent"));
    let placeholder =
        generate_placeholder(&sample_cfg(), &tmp.path().join("first-create")).unwrap();

    let secrets = resolve_worker_secrets(|_| None, || Ok([0x5a; 32])).unwrap();
    assert_eq!(
        plan_main_worker(&wrangler, &placeholder, &site(), &secrets, None).unwrap(),
        MainWorkerPlan::Create
    );

    let token = create_main_worker(&wrangler, &placeholder, &site(), &secrets).unwrap();
    assert_eq!(token, "5a".repeat(32));

    let config = placeholder.display();
    assert_eq!(
        calls(tmp.path()),
        [
            format!("deployments status --json --config {config}"),
            format!("deployments status --json --config {config}"),
            format!("deploy --config {config}"),
            format!(
                "secret put IMPRESSPRESS_DEPLOY_TOKEN --config {config} <- {}",
                "5a".repeat(32)
            ),
            format!(
                "secret put WAFER_RUN__AUTH__JWT_SECRET --config {config} <- {}",
                "5a".repeat(32)
            ),
        ]
    );

    let next = resolve_worker_secrets(|_| None, || Ok([0x77; 32])).unwrap();
    let err = plan_main_worker(&wrangler, &placeholder, &site(), &next, None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("IMPRESSPRESS_DEPLOY_TOKEN is not set"),
        "{err}"
    );
    assert_eq!(
        plan_main_worker(&wrangler, &placeholder, &site(), &next, Some(token.clone())).unwrap(),
        MainWorkerPlan::Existing {
            deploy_token: token
        }
    );
    let status = format!("deployments status --json --config {config}");
    let list = format!("secret list --format json --config {config}");
    assert_eq!(
        calls(tmp.path()).split_off(5),
        [status.clone(), list.clone(), status, list],
        "a Worker that holds both secrets is given neither again"
    );
}

/// A secret that the wrangler overrides set under `[vars]` stops `deploy` and
/// `serve` before they run anything: nothing is asked of the account or set on
/// it, and nothing is built.
#[test]
fn a_secret_in_the_vars_stops_deploy_and_serve_before_they_run_anything() {
    for name in ["WAFER_RUN__AUTH__JWT_SECRET", "IMPRESSPRESS_DEPLOY_TOKEN"] {
        for command in ["deploy", "serve"] {
            let (ok, said, commands) = run_cli(
                stand_ins().path(),
                &format!("[vars]\n{name} = \"{SECRET}\"\n"),
                &[command, "--target", "cloudflare"],
                &[],
            );
            assert!(!ok, "{command}: {said}");
            assert_eq!(commands, [] as [&str; 0], "{command}: {said}");
            assert!(
                said.contains(&format!("{name} is set under [vars]")),
                "{command}: {said}"
            );
            assert!(!said.contains(SECRET), "{command} echoed it: {said}");
        }
    }
}

/// An exported token secret is measured before `deploy` or `deploy secret`
/// asks the account anything or sets anything on it. One of 32 bytes is what
/// `deploy secret` sets.
#[test]
fn a_short_exported_token_secret_stops_both_deploy_commands_before_they_run_anything() {
    const KEY: &str = "WAFER_RUN__AUTH__JWT_SECRET";
    let deploy = ["deploy", "--target", "cloudflare"];
    let deploy_secret = ["deploy", "--target", "cloudflare", "secret"];

    let short = &SECRET[1..];
    for command in [&deploy[..], &deploy_secret[..]] {
        let (ok, said, commands) = run_cli(stand_ins().path(), "", command, &[(KEY, short)]);
        assert!(!ok, "{command:?}: {said}");
        assert_eq!(commands, [] as [&str; 0], "{command:?}: {said}");
        assert!(
            said.contains(&format!("{KEY} is missing or too short (31 bytes")),
            "{command:?}: {said}"
        );
        assert!(!said.contains(short), "{command:?} echoed it: {said}");
    }

    let (ok, said, commands) = run_cli(stand_ins().path(), "", &deploy_secret, &[(KEY, SECRET)]);
    assert!(ok, "{said}");
    assert_eq!(commands.len(), 2, "{commands:?}");
    assert!(
        commands[1].starts_with(&format!("secret put {KEY} "))
            && commands[1].ends_with(&format!(" <- {SECRET}")),
        "{commands:?}"
    );
}

/// Only a Cloudflare site is deployed. For another target, both deploy commands
/// say the whole command that does it.
#[test]
fn a_deploy_to_another_target_names_the_command_for_cloudflare() {
    for (action, whole) in [
        (&[][..], "impresspress deploy --target cloudflare\n"),
        (
            &["secret"][..],
            "impresspress deploy --target cloudflare secret\n",
        ),
    ] {
        let command = [&["deploy", "--target", "native"][..], action].concat();
        let (ok, said, commands) = run_cli(stand_ins().path(), "", &command, &[]);
        assert!(!ok, "{said}");
        assert!(said.contains(whole), "{whole} missing from: {said}");
        assert_eq!(commands, [] as [&str; 0]);
    }
}

/// `deploy secret` sets the secrets in the account the project was built for,
/// and needs none of the project's other settings.
#[test]
fn deploy_secret_needs_only_the_account_of_the_built_config() {
    let programs = stand_ins();
    let project = project("");
    fs::write(
        project.path().join("impresspress.toml"),
        "[cloudflare]\nd1.binding = \"DB\"\nr2.binding = \"STORAGE\"\n",
    )
    .unwrap();
    let command = ["deploy", "--target", "cloudflare", "secret"];
    let (ok, said, commands) = run_in(project.path(), programs.path(), &command, &[]);
    assert!(ok, "{said}");
    assert_eq!(commands.len(), 2, "{commands:?}");
    let accounts = fs::read_to_string(programs.path().join("accounts")).unwrap();
    assert!(
        accounts.lines().all(|line| line.starts_with("acct ")),
        "{accounts}"
    );
    assert!(said.contains("-> Cloudflare account acct\n"), "{said}");
    let again = "\n     wrangler secret put IMPRESSPRESS_DEPLOY_TOKEN --name site\n";
    assert!(said.contains(again), "{said}");
}

/// `deploy secret` works in the account of the built config. An exported other
/// account stops it before it sets anything, and it names both; the same one,
/// and an empty value, do not.
#[test]
fn deploy_secret_stops_when_another_account_is_exported() {
    let command = ["deploy", "--target", "cloudflare", "secret"];
    for (exported, stops) in [("acct-other", true), ("acct", false), ("", false)] {
        let exports = [("CLOUDFLARE_ACCOUNT_ID", exported)];
        let (ok, said, commands) = run_cli(stand_ins().path(), "", &command, &exports);
        assert_eq!(ok, !stops, "{exported:?}: {said}");
        assert_eq!(commands.len(), if stops { 0 } else { 2 }, "{commands:?}");
        if stops {
            for part in ["is acct-other,", "account acct.", "impresspress build"] {
                assert!(said.contains(part), "{part} missing from: {said}");
            }
        }
    }
}

/// Wrangler overrides that name another account than the project stop a deploy
/// before it asks either anything. The same account may stand in both places.
#[test]
fn overrides_for_another_account_stop_the_deploy_before_it_runs_anything() {
    let deploy = ["deploy", "--target", "cloudflare"];
    let other = "account_id = \"acct-other\"\n";
    let (ok, said, commands) = run_cli(stand_ins().path(), other, &deploy, &[]);
    assert!(!ok, "{said}");
    assert_eq!(commands, [] as [&str; 0], "{said}");
    for part in ["\"acct-other\"", "\"acct\"", "wrangler.overrides.toml"] {
        assert!(said.contains(part), "{part} missing from: {said}");
    }

    let exported = [("CLOUDFLARE_ACCOUNT_ID", "acct-other")];
    let (_, said, commands) = run_cli(stand_ins().path(), other, &deploy, &exported);
    assert!(!commands.is_empty(), "{said}");
}

/// The placeholder names the main Worker and its account, serves the module
/// written beside it, and binds nothing the application needs: it has
/// nothing migrated to serve.
#[test]
fn the_placeholder_names_the_worker_and_binds_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let path = generate_placeholder(&sample_cfg(), tmp.path()).unwrap();
    let value: toml::Value = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let table = value.as_table().unwrap();
    let mut keys: Vec<&str> = table.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "account_id",
            "compatibility_date",
            "main",
            "name",
            "preview_urls"
        ]
    );
    assert_eq!(table["name"].as_str(), Some("site"));
    assert_eq!(table["account_id"].as_str(), Some("acct"));
    assert_eq!(table["main"].as_str(), Some(PLACEHOLDER_MODULE));
    let module = fs::read_to_string(tmp.path().join(PLACEHOLDER_MODULE)).unwrap();
    assert!(module.contains("status: 503"), "{module}");
}
