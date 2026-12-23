//! The `impresspress` binary run against stand-ins for the programs a
//! Cloudflare deploy starts: shell scripts that answer the way the real ones
//! do and append what they were asked to `calls`. The tests read from it which
//! commands the CLI sent, and need no Cloudflare account and no wasm build.
//!
//! Included with `#[path]` by the test files that use it.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

use impresspress::cli::helpers::cloudflare::build::WORKER_BUILD_VERSION;

/// The Worker module the stand-in `worker-build` writes: an empty one.
pub const WORKER_WASM: &[u8] = b"\0asm\x01\0\0\0";

/// How wrangler 4 prints Cloudflare's answer for a Worker the account does
/// not have (its `renderError`: message, then `[code: N]`).
const NOT_FOUND_STDERR: &str = "✘ [ERROR] A request to the Cloudflare API \
(/accounts/acct/workers/scripts/site/deployments) failed.\n\n  This Worker does not exist on \
your account. [code: 10007]\n";

/// Write `script` to `dir/name`, as a program.
fn program(dir: &Path, name: &str, script: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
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
/// The R2 objects it is given are files under `dir/r2`, read back by
/// `r2 object get`. `auth token` fails, as when nobody is logged in.
pub fn fake_wrangler(dir: &Path, status: &str) -> PathBuf {
    fs::write(dir.join("status"), status).unwrap();
    program(
        dir,
        "wrangler",
        &format!(
            r#"#!/bin/sh
PATH=/usr/bin:/bin
dir='{dir}'
if [ -f "$dir/fails" ]; then
  case "$*" in *"$(cat "$dir/fails")"*)
    echo "$*" >> "$dir/calls"
    echo 'This command was told to fail.' >&2
    exit 1 ;;
  esac
fi
case "$1 $2" in
  "deployments status")
    echo "$*" >> "$dir/calls"
    case "$(cat "$dir/status")" in
      exists) echo '{{"id":"d1","versions":[{{"version_id":"deployed-1","percentage":100}}]}}'; exit 0 ;;
      absent) printf '%s' '{not_found}' >&2; exit 1 ;;
      *) echo 'Not logged in.' >&2; exit 1 ;;
    esac ;;
  "secret put")
    echo "$* <- $(cat)" >> "$dir/calls"
    echo "$3" >> "$dir/secrets"
    exit 0 ;;
  "secret list")
    echo "$*" >> "$dir/calls"
    echo 'Fetching secrets...'
    printf '['
    sep=''
    if [ -f "$dir/secrets" ]; then
      while read -r name; do printf '%s{{"name":"%s","type":"secret_text"}}' "$sep" "$name"; sep=','; done < "$dir/secrets"
    fi
    echo ']'
    exit 0 ;;
  "versions view")
    echo "$*" >> "$dir/calls"
    echo '{{"resources":{{"bindings":[{{"type":"plain_text","name":"IMPRESSPRESS_PASSWORD_PEPPER_REQUIRED","text":"false"}}]}}}}'
    exit 0 ;;
  "versions upload")
    echo "$*" >> "$dir/calls"
    case "$*" in
      */wrangler-candidate.toml) version=candidate-1 ;;
      */wrangler-final.toml) version=final-1 ;;
      *) exit 2 ;;
    esac
    echo "Worker Version ID: $version"
    echo "Version Preview URL: $(cat "$dir/preview")"
    exit 0 ;;
  "versions deploy" | "triggers deploy")
    echo "$*" >> "$dir/calls"
    exit 0 ;;
  "r2 object")
    echo "$*" >> "$dir/calls"
    object="$dir/r2/$4"
    mkdir -p "$(dirname "$object")"
    case "$3 $5" in
      "put --file") cat "$6" > "$object" ;;
      "put --pipe") cat > "$object" ;;
      "get --pipe") cat "$object" ;;
      *) exit 2 ;;
    esac
    exit $? ;;
  "auth token")
    echo "$*" >> "$dir/calls"
    echo 'Not logged in.' >&2
    exit 1 ;;
  deploy*)
    echo "$*" >> "$dir/calls"
    echo exists > "$dir/status"
    exit 0 ;;
esac
echo "unexpected: $*" >> "$dir/calls"
exit 2
"#,
            dir = dir.display(),
            not_found = NOT_FOUND_STDERR,
        ),
    )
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
    program(
        dir,
        "cargo",
        &format!(
            r#"#!/bin/sh
echo "cargo $*" >> '{dir}/calls'
if [ "$1" = locate-project ]; then echo "$PWD/Cargo.toml"; exit 0; fi
exit 2
"#,
            dir = dir.display()
        ),
    );
    fs::write(dir.join("worker.wasm"), WORKER_WASM).unwrap();
    program(
        dir,
        "worker-build",
        &format!(
            r#"#!/bin/sh
PATH=/usr/bin:/bin
echo "worker-build $*" >> '{dir}/calls'
if [ "$1" = --version ]; then echo '{WORKER_BUILD_VERSION}'; exit 0; fi
mkdir -p build && cat '{dir}/worker.wasm' > build/index_bg.wasm
"#,
            dir = dir.display()
        ),
    );
    programs
}

/// Run the CLI's binary in a project that has been built and has these wrangler
/// overrides, with `exports` in its environment. Returns whether it succeeded,
/// what it said (on stdout, then on stderr), and the commands it ran: the only
/// programs it finds are the [`stand_ins`] in `programs`.
pub fn run_cli(
    programs: &Path,
    overrides: &str,
    arguments: &[&str],
    exports: &[(&str, &str)],
) -> (bool, String, Vec<String>) {
    let project = tempfile::tempdir().unwrap();
    let built = project.path().join("target/impresspress-cloudflare");
    fs::create_dir_all(&built).unwrap();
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
        (built.join("wrangler.toml"), "name = \"site\"\n"),
    ] {
        fs::write(file, text).unwrap();
    }

    let ran = Command::new(env!("CARGO_BIN_EXE_impresspress"))
        .args(arguments)
        .current_dir(project.path())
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
