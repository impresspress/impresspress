//! The `impresspress` binary run against stand-ins for the programs a
//! Cloudflare deploy starts: the shell scripts in `stand_ins/`, which answer
//! the way the real ones do and append what they were asked to `calls`. The
//! tests read from it which commands the CLI sent, and need no Cloudflare
//! account and no wasm build.
//!
//! Included with `#[path]` by the test files that use it.

use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
};

use impresspress::cli::helpers::cloudflare::build::WORKER_BUILD_VERSION;

/// The Worker module the stand-in `worker-build` writes: an empty one.
pub const WORKER_WASM: &[u8] = b"\0asm\x01\0\0\0";

/// Place the stand-in `name` in `dir`, as a link to its script in
/// `stand_ins/`. The script reads and writes its files in the folder of the
/// link, so each test has its own.
///
/// No test writes a program that it starts. A program cannot be started while
/// its file is open for writing, and a child that another test thread forks
/// in that moment has the file open until it starts its own program.
fn program(dir: &Path, name: &str) -> PathBuf {
    let link = dir.join(name);
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support/stand_ins")
        .join(name);
    symlink(script, &link).unwrap();
    link
}

/// A stand-in `wrangler` in `dir`. It appends each invocation's arguments,
/// and for `secret put` the value it read on stdin, to `dir/calls`.
///
/// Files in `dir` decide its answers, and are read each time:
///
/// * `status`: what `deployments status` finds. `exists` is a Worker with one
///   version, `absent` fails with Cloudflare's 10007, anything else fails with
///   an authentication error. `deploy` flips it to `exists`.
/// * `secrets`: the names `secret list` answers, one a line. `secret put`
///   adds one.
/// * `preview`: the address at which each uploaded version is previewed. The
///   versions are `candidate-1`, then `final-1`.
/// * `fails`, when it is there: every command whose line contains its text
///   fails.
///
/// The account in the config each invocation is given (`none` without a
/// config), then its first three arguments and the fifth, go to
/// `dir/accounts`.
///
/// The R2 objects it is given are files under `dir/r2`, read back by
/// `r2 object get`. `auth token` fails, as when nobody is logged in.
pub fn fake_wrangler(dir: &Path, status: &str) -> PathBuf {
    fs::write(dir.join("status"), status).unwrap();
    program(dir, "wrangler")
}

/// What the stand-ins in `dir` were asked, in order.
pub fn calls(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// A folder with a stand-in for each program a deploy starts: a
/// [`fake_wrangler`] whose account has the site's Worker, a `cargo` that finds
/// the project's manifest, and a `worker-build` that writes [`WORKER_WASM`].
pub fn stand_ins() -> tempfile::TempDir {
    let programs = tempfile::tempdir().unwrap();
    let dir = programs.path();
    fake_wrangler(dir, "exists");
    program(dir, "cargo");
    program(dir, "worker-build");
    fs::write(dir.join("worker-build-version"), WORKER_BUILD_VERSION).unwrap();
    fs::write(dir.join("worker.wasm"), WORKER_WASM).unwrap();
    programs
}

/// [`run_in`] a new [`project`] with these wrangler overrides.
pub fn run_cli(
    programs: &Path,
    overrides: &str,
    arguments: &[&str],
    exports: &[(&str, &str)],
) -> (bool, String, Vec<String>) {
    run_in(project(overrides).path(), programs, arguments, exports)
}

/// The one page of a [`project`]'s site.
pub const PAGE: &str = "<title>The site</title>";

/// A project that has been built, has a site of one [`PAGE`], and has these
/// wrangler overrides.
pub fn project(overrides: &str) -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    let built = project.path().join("target/impresspress-cloudflare");
    fs::create_dir_all(&built).unwrap();
    fs::create_dir(project.path().join("public")).unwrap();
    for (file, text) in [
        (
            project.path().join("Cargo.toml"),
            "[package]\nname = \"site\"\nversion = \"0.0.0\"\n",
        ),
        (
            project.path().join("impresspress.toml"),
            r#"[cloudflare]
account_id = "acct"
worker_name = "site"
compatibility_date = "2026-05-01"
wrangler_overrides_path = "wrangler.overrides.toml"

[cloudflare.d1]
binding = "DB"
database_name = "site-db"
database_id = "00000000-0000-0000-0000-000000000000"

[cloudflare.r2]
binding = "STORAGE"
bucket_name = "site-assets"
"#,
        ),
        (project.path().join("wrangler.overrides.toml"), overrides),
        (project.path().join("public/index.html"), PAGE),
        (
            built.join("wrangler.toml"),
            "name = \"site\"\naccount_id = \"acct\"\n",
        ),
    ] {
        fs::write(file, text).unwrap();
    }
    project
}

/// Run the CLI's binary in the folder `project`, with `exports` in its
/// environment. Returns whether it succeeded, what it said (on stdout, then on
/// stderr), and the commands it ran: the only programs it finds are the
/// [`stand_ins`] in `programs`.
pub fn run_in(
    project: &Path,
    programs: &Path,
    arguments: &[&str],
    exports: &[(&str, &str)],
) -> (bool, String, Vec<String>) {
    let ran = Command::new(env!("CARGO_BIN_EXE_impresspress"))
        .args(arguments)
        .current_dir(project)
        .env_clear()
        .env("PATH", programs)
        .envs(exports.iter().copied())
        .output()
        .unwrap();
    (
        ran.status.success(),
        String::from_utf8_lossy(&[ran.stdout, ran.stderr].concat()).into_owned(),
        calls(programs),
    )
}
