use std::convert::Infallible;

use serde::Deserialize;

/// `impresspress.toml`, as the web and native flows read it.
///
/// `deny_unknown_fields`, like every table it parses (and `[cloudflare]`,
/// which `helpers::cloudflare::env::parse` parses as strictly): a table this
/// does not know is refused by name rather than ignored. An ignored table is a setting
/// that silently does nothing — a misspelt `[sandbx]`, or the `[dev]` that
/// `[sandbox]` replaced, would build a bundle with no sandbox at all and say
/// nothing.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub app: AppConfig,
    #[serde(default)]
    pub assets: AssetsConfig,
    #[serde(default)]
    pub wasm: WasmConfig,
    #[serde(default)]
    pub impresspress: ImpresspressConfig,
    #[serde(default)]
    pub sandbox: SandboxConfig,
    /// `[cloudflare]` — the one other table this file carries, and not this
    /// parser's: `helpers::cloudflare::env::parse` reads it, with its own
    /// struct, for the `embed × cloudflare` flow (`flows::embed_cloudflare`,
    /// through `env::load`). Declared here only so that
    /// `deny_unknown_fields` above accepts it; its contents are skipped
    /// unread (`IgnoredAny`), and validated by that parser instead, which
    /// refuses an unknown key in it by name as this one refuses a table.
    #[serde(default, rename = "cloudflare")]
    _cloudflare: Option<serde::de::IgnoredAny>,
}

/// `[sandbox]` — which half of the browser sandbox the bundle's service
/// worker boots (`impresspress_bundle::bundle::SandboxShell`, whose words
/// `mode` takes):
///
/// * `mode = "site"` — the sandbox's runtime half: the bundle ships a
///   `seed/` and imports it on a cold boot (an exported sandbox);
/// * `mode = "workspace"` — the development sandbox itself (`/b/dev`, the
///   in-browser compiler, dynamic guest blocks).
///
/// No `[sandbox]` table is a plain bundle (`"none"`, the default). The mode
/// must match the wasm package the bundle is built around: the runtime's mode
/// is decided by the `impresspress-core` features its cdylib compiles
/// (neither for `"none"`, `site-runtime` for `"site"`, `block-dev` for
/// `"workspace"` — `impresspress-web`'s `browser-site-runtime` and
/// `browser-devtools` forward to them, and an application's own cdylib that
/// enables neither is `"none"`). `impresspress build` reads the runtime's mode
/// from its wasm (the `impresspress.sandbox_mode` section every runtime
/// carries through `impresspress-browser`) and refuses a mismatch before it
/// writes the bundle, naming both modes. The service worker compares the two
/// again (`compiled_sandbox_mode()`) before it calls `initialize()`, for a
/// bundle assembled some other way: it stops there with stage `build` —
/// before anything has opened the database, so the recovery erases nothing
/// — and its cause says to rebuild the bundle.
///
/// `offer` (a workspace only) is what the workspace offers whoever works in
/// it (`impresspress_bundle::bundle::SandboxOffer`, whose words it takes):
///
/// * `offer = "everything"` — the default: files of any kind, backend blocks
///   and the compiler that builds them, and an export that runs on its own;
/// * `offer = "pages"` — a site's pages, styles, pictures, fonts and
///   documents and nothing else. Its download is those files.
///
/// Unlike the mode this is not compiled into anything: the wasm package is
/// the same for both, and the service worker hands the word to
/// `initialize()`.
///
/// `export_shell = "<dir>"` (a workspace that offers everything) names a
/// finished bundle built as a site — `[sandbox] mode = "site"`, around a
/// `browser-site-runtime` wasm — for the sandbox's export to ship instead of
/// the sandbox's own shell. The directory is read relative to the one holding
/// `impresspress.toml`, like an overlay's `from`, and the web flows copy it
/// to `impresspress_bundle::bundle::EXPORT_SHELL_ROOT` after the bundler has
/// listed the sandbox's own files (`helpers::overlays::apply_export_shell`),
/// so none of its files is listed as the sandbox's.
///
/// Such a workspace needs one and nothing else may have one, so the table
/// does not parse otherwise. Without it the export would have no site runtime
/// to ship, and refuses rather than ship the sandbox's own; anywhere else —
/// another mode, or a workspace that offers pages — nothing would read it.
#[derive(Debug, Deserialize, Default)]
#[serde(try_from = "RawSandboxConfig")]
pub struct SandboxConfig {
    pub mode: impresspress_bundle::bundle::SandboxShell,
    pub offer: impresspress_bundle::bundle::SandboxOffer,
    pub export_shell: Option<String>,
}

/// `[sandbox]` as it is written, before its settings are checked against
/// each other.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSandboxConfig {
    mode: impresspress_bundle::bundle::SandboxShell,
    #[serde(default)]
    offer: Option<impresspress_bundle::bundle::SandboxOffer>,
    #[serde(default)]
    export_shell: Option<String>,
}

impl TryFrom<RawSandboxConfig> for SandboxConfig {
    type Error = String;

    /// Each refusal names the setting that is wrong and what to write
    /// instead.
    fn try_from(raw: RawSandboxConfig) -> Result<Self, Self::Error> {
        use impresspress_bundle::bundle::{SandboxOffer, SandboxShell};

        if raw.mode != SandboxShell::Workspace {
            let mode = raw.mode.as_str();
            if raw.offer.is_some() {
                return Err(format!(
                    "[sandbox] offer says what a workspace offers, but mode is \"{mode}\"; set \
                     mode = \"workspace\" or remove offer"
                ));
            }
            if raw.export_shell.is_some() {
                return Err(format!(
                    "[sandbox] export_shell is for a workspace's export to ship, but mode is \
                     \"{mode}\"; set mode = \"workspace\" or remove export_shell"
                ));
            }
        }
        let offer = raw.offer.unwrap_or_default();
        match (raw.mode, offer, &raw.export_shell) {
            (SandboxShell::Workspace, SandboxOffer::Everything, None) => {
                return Err(
                    "[sandbox] mode = \"workspace\" needs export_shell: the directory of the \
                     bundle built as a site (mode = \"site\", around a browser-site-runtime \
                     wasm) that the workspace's export ships; examples/dev-sandbox/build.sh \
                     builds one. A workspace that keeps a site's pages and nothing else ships \
                     none: offer = \"pages\""
                        .to_string(),
                );
            }
            (SandboxShell::Workspace, SandboxOffer::Pages, Some(_)) => {
                return Err(
                    "[sandbox] export_shell is for an export that runs on its own, but offer is \
                     \"pages\", whose download is the site's own files; remove export_shell or \
                     set offer = \"everything\""
                        .to_string(),
                );
            }
            _ => {}
        }
        Ok(Self {
            mode: raw.mode,
            offer,
            export_shell: raw.export_shell,
        })
    }
}

/// Points at the impresspress workspace when the consumer repo isn't part of it.
///
/// For repos that ARE inside the impresspress workspace (e.g. `impresspress-web` at
/// `crates/impresspress-web/`) this stays at the default — cargo resolves the
/// impresspress crates from the enclosing workspace. For external consumers
/// (e.g. gizza-ai that path-depends on impresspress from a sibling directory)
/// set `manifest_path = "../impresspress"` so the CLI passes
/// `--manifest-path ../impresspress/Cargo.toml` to the `cargo build` that
/// compiles the native binary (see `embed_native`).
#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ImpresspressConfig {
    /// Path (absolute or relative to `impresspress.toml`) to a directory that
    /// contains the impresspress workspace `Cargo.toml`, or to the `Cargo.toml`
    /// file itself. `None` → no `--manifest-path` flag passed.
    #[serde(default)]
    pub manifest_path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "RawAppConfig")]
pub struct AppConfig {
    /// `name = "…"`: what the build calls the app — the prefix of the console
    /// lines its scripts write. One or more ASCII letters, digits, `-`, `_`
    /// or `.`; refused when parsed otherwise — see
    /// `impresspress_bundle::bundle::AppName`. Visitors see [`Self::title`].
    pub name: impresspress_bundle::bundle::AppName,
    pub title: AppTitle,
    pub boot_redirect: String,
    /// `shell_path = "/…"`: the boot shell's own URL path — the path the
    /// static host answers with the shell document (`index.html`, or an
    /// overlay of it that loads `/loader.js`). **Default: `/`.** An app that
    /// keeps another document at `/` (a landing page on
    /// `[assets] extra_bypass_exact`) names the path its host serves the
    /// shell at instead, e.g. `"/chat"` beside a `chat.html` overlay that
    /// Cloudflare Pages serves at `/chat`.
    ///
    /// The service worker fetches the shell from here to answer a navigation
    /// once its runtime is dead, and the loader goes on to `boot_redirect`
    /// only from a shell standing here; a shell anywhere else is a page of
    /// the app and stays. So the host MUST answer this path with the shell,
    /// with a `200` and no redirect to another spelling, or a dead runtime
    /// is never recovered from.
    ///
    /// An absolute path: it starts with `/`; no scheme, host, query or
    /// fragment; no empty, `.` or `..` segment; no percent-encoding. A
    /// trailing slash is significant (`/chat` and `/chat/` are different
    /// paths); write the one the host answers. Refused when parsed
    /// otherwise, and by `impresspress build` when a bypass rule covers it —
    /// see `impresspress_bundle::bundle::ShellPath`.
    pub shell_path: impresspress_bundle::bundle::ShellPath,
    /// An HTML fragment file (relative to the directory holding
    /// `impresspress.toml`, like an overlay's `from`) that the boot shell
    /// shows under its title — what a first visitor, or a reader that runs no
    /// JavaScript, is told before the runtime exists. See
    /// `impresspress_bundle::bundle::AppConfig::boot_notice_html`.
    #[serde(default)]
    pub boot_notice: Option<String>,
    /// A file like `boot_notice`, shown below everything else on the boot
    /// shell. See `impresspress_bundle::bundle::AppConfig::boot_about_html`.
    #[serde(default)]
    pub boot_about: Option<String>,
}

/// Where the app's title, as the boot shell shows it, comes from. `[app]`
/// gives exactly one of the two keys; a file with both or neither does not
/// parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppTitle {
    /// `title = "…"`: written in the configuration.
    Inline(String),
    /// `title_file = "<file>"`: a text file (relative to the directory
    /// holding `impresspress.toml`, like an overlay's `from`) whose one line
    /// is the title — for a build whose title is decided by an earlier build
    /// step. One trailing newline is not part of the title; an empty file or
    /// a second line is refused.
    File(String),
}

/// `[app]` as it is written, before the two title keys become one value.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAppConfig {
    name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    title_file: Option<String>,
    boot_redirect: String,
    #[serde(default)]
    shell_path: Option<String>,
    #[serde(default)]
    boot_notice: Option<String>,
    #[serde(default)]
    boot_about: Option<String>,
}

impl TryFrom<RawAppConfig> for AppConfig {
    type Error = String;

    fn try_from(raw: RawAppConfig) -> Result<Self, Self::Error> {
        let title = match (raw.title, raw.title_file) {
            (Some(title), None) => AppTitle::Inline(title),
            (None, Some(file)) => AppTitle::File(file),
            (Some(_), Some(_)) => {
                return Err("[app] sets both `title` and `title_file`; give exactly one".to_string())
            }
            (None, None) => {
                return Err(
                    "[app] needs a `title` (or a `title_file` naming the file that holds it)"
                        .to_string(),
                )
            }
        };
        let name = impresspress_bundle::bundle::AppName::parse(&raw.name)
            .map_err(|error| format!("[app] {error} (visitors see `title`, not `name`)"))?;
        let shell_path = match raw.shell_path {
            Some(path) => impresspress_bundle::bundle::ShellPath::parse(&path)
                .map_err(|error| format!("[app] {error}"))?,
            None => impresspress_bundle::bundle::ShellPath::default(),
        };
        Ok(Self {
            name,
            title,
            boot_redirect: raw.boot_redirect,
            shell_path,
            boot_notice: raw.boot_notice,
            boot_about: raw.boot_about,
        })
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct AssetsConfig {
    /// Path prefixes the service worker leaves to the static host
    /// (`impresspress_bundle::bundle::AppConfig::extra_bypass_prefix`).
    #[serde(default)]
    pub extra_bypass_prefix: Vec<String>,
    /// Exact paths the service worker leaves to the static host — e.g. `/`
    /// for a landing page the worker never intercepts. Listing `/` needs
    /// `[app] shell_path` elsewhere: `impresspress build` refuses a shell path
    /// any bypass rule (exact or prefix) matches.
    #[serde(default)]
    pub extra_bypass_exact: Vec<String>,
    #[serde(default)]
    pub overlay: Vec<OverlayEntry>,
    /// A setting there is no more: a start never erases what a browser stores.
    /// A project that still has it is told so ([`refuse_opfs_wipe_on_recovery`])
    /// instead of only that the name is unknown.
    #[serde(
        default,
        rename = "opfs_wipe_on_recovery",
        deserialize_with = "refuse_opfs_wipe_on_recovery"
    )]
    _opfs_wipe_on_recovery: Option<Infallible>,
}

/// Refuses `[assets] opfs_wipe_on_recovery`, whatever its value.
fn refuse_opfs_wipe_on_recovery<'de, D>(_: D) -> Result<Option<Infallible>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Err(serde::de::Error::custom(
        "`opfs_wipe_on_recovery` is gone, take this line out: a start never erases what the app \
         stored in a browser. When the app cannot start, its page says so and offers a reset, \
         and only the person there erases",
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverlayEntry {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WasmConfig {
    #[serde(default = "default_out_dir")]
    pub out_dir: String,
}

fn default_out_dir() -> String {
    "pkg".to_string()
}

impl Default for WasmConfig {
    fn default() -> Self {
        Self {
            out_dir: default_out_dir(),
        }
    }
}

pub fn parse(toml_text: &str) -> Result<Config, toml::de::Error> {
    toml::from_str(toml_text)
}

use std::path::{Path, PathBuf};

impl Config {
    /// What this configuration asks the bundler for — the one place the two
    /// web flows (`sealed × web`, `embed × web`) turn `impresspress.toml` into
    /// an `impresspress_bundle` `AppConfig`. `repo_root` is the directory the
    /// file was found in; `[app] boot_notice` and `boot_about` are read
    /// relative to it.
    pub fn bundle_app(
        &self,
        repo_root: &Path,
    ) -> anyhow::Result<impresspress_bundle::bundle::AppConfig> {
        let fragment = |key: &str, path: &Option<String>| {
            let Some(path) = path else { return Ok(None) };
            let file = repo_root.join(path);
            std::fs::read_to_string(&file)
                .map(Some)
                .map_err(|e| anyhow::anyhow!("read [app] {key} {file:?}: {e}"))
        };
        Ok(impresspress_bundle::bundle::AppConfig {
            app_name: Some(self.app.name.clone()),
            app_title: Some(self.app_title(repo_root)?),
            boot_redirect: Some(self.app.boot_redirect.clone()),
            shell_path: self.app.shell_path.clone(),
            extra_bypass_prefix: self.assets.extra_bypass_prefix.clone(),
            extra_bypass_exact: self.assets.extra_bypass_exact.clone(),
            sandbox: self.sandbox.mode,
            offer: self.sandbox.offer,
            export_shell: self.sandbox.export_shell.is_some(),
            boot_notice_html: fragment("boot_notice", &self.app.boot_notice)?,
            boot_about_html: fragment("boot_about", &self.app.boot_about)?,
        })
    }
}

impl Config {
    /// The app's title: `[app] title`, or the one line of `[app] title_file`
    /// (read relative to `repo_root`, the directory the configuration was
    /// found in).
    pub fn app_title(&self, repo_root: &Path) -> anyhow::Result<String> {
        let path = match &self.app.title {
            AppTitle::Inline(title) => return Ok(title.clone()),
            AppTitle::File(path) => path,
        };
        let file = repo_root.join(path);
        let text = std::fs::read_to_string(&file)
            .map_err(|e| anyhow::anyhow!("read [app] title_file {file:?}: {e}"))?;
        let title = text
            .strip_suffix('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .unwrap_or(&text);
        if title.trim().is_empty() {
            anyhow::bail!("[app] title_file {file:?} is empty; it holds the app's title");
        }
        if title.contains(['\n', '\r']) {
            anyhow::bail!("[app] title_file {file:?} has more than one line; it holds the app's title and nothing else");
        }
        Ok(title.to_string())
    }
}

/// Walk up from `start` looking for `impresspress.toml`; parse and return
/// `(config, repo_root)` where `repo_root` is the directory that contains
/// the file.
///
/// `Ok(None)` means no `impresspress.toml` exists in `start` or any parent —
/// the only outcome a caller may treat as "no config". An entry that exists
/// but cannot be read or parsed (a dangling symlink included) is an `Err`:
/// falling back to defaults, or to a parent's file, would silently drop every
/// setting the operator wrote.
pub fn find_and_load(start: &Path) -> anyhow::Result<Option<(Config, PathBuf)>> {
    let start = start
        .canonicalize()
        .map_err(|e| anyhow::anyhow!("canonicalize {start:?}: {e}"))?;
    let mut cur: &Path = &start;
    loop {
        let candidate = cur.join("impresspress.toml");
        // `symlink_metadata`, not `is_file`: only "no entry at this path"
        // moves the search up. A dangling symlink, a directory or an I/O
        // error is this directory's config failing to load, and must not
        // hand the build to a parent directory's `impresspress.toml`.
        match std::fs::symlink_metadata(&candidate) {
            Ok(_) => {
                let text = std::fs::read_to_string(&candidate)
                    .map_err(|e| anyhow::anyhow!("read {candidate:?}: {e}"))?;
                let cfg = parse(&text).map_err(|e| anyhow::anyhow!("parse {candidate:?}: {e}"))?;
                return Ok(Some((cfg, cur.to_path_buf())));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(anyhow::anyhow!("stat {candidate:?}: {e}")),
        }
        match cur.parent() {
            Some(p) => cur = p,
            None => return Ok(None),
        }
    }
}

/// [`find_and_load`] for flows that cannot run without an `impresspress.toml`:
/// a missing file is an error too.
pub fn find_and_load_required(start: &Path) -> anyhow::Result<(Config, PathBuf)> {
    find_and_load(start)?.ok_or_else(|| {
        anyhow::anyhow!("no impresspress.toml found in {start:?} or any parent directory")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_minimal_config() {
        let input = r#"
[app]
name = "impresspress-web"
title = "Impresspress"
boot_redirect = "/b/system/"
"#;
        let cfg = parse(input).unwrap();
        assert_eq!(cfg.app.name.as_str(), "impresspress-web");
        assert_eq!(cfg.app.title, AppTitle::Inline("Impresspress".to_string()));
        assert_eq!(cfg.app.boot_redirect, "/b/system/");
        assert_eq!(cfg.assets.extra_bypass_prefix, Vec::<String>::new());
        assert!(cfg.assets.overlay.is_empty());
        assert_eq!(cfg.wasm.out_dir, "pkg");
    }

    /// A project from before the setting went is told what to do, whatever the
    /// setting was, and at the line it is on.
    #[test]
    fn the_setting_to_erase_on_recovery_is_refused_with_what_happens_now() {
        for value in ["true", "false", "\"yes\""] {
            let input = format!(
                "[app]\nname = \"a\"\ntitle = \"A\"\nboot_redirect = \"/\"\n\n\
                 [assets]\nopfs_wipe_on_recovery = {value}\n"
            );
            let error = parse(&input).unwrap_err().to_string();
            assert!(error.contains("line 7"), "{error}");
            assert!(
                error.contains("`opfs_wipe_on_recovery` is gone, take this line out"),
                "{error}"
            );
            assert!(error.contains("a start never erases"), "{error}");
            assert!(!error.contains("unknown field"), "{error}");
        }
    }

    #[test]
    fn parse_full_config() {
        let input = r#"
[app]
name = "gizza-ai"
title = "Gizza AI"
boot_redirect = "/"

[assets]
extra_bypass_prefix = ["/gizza-app.js", "/gizza.css"]

[[assets.overlay]]
from = "site/index.html"
to = "index.html"

[[assets.overlay]]
from = "site/gizza-app.js"
to = "gizza-app.js"

[wasm]
out_dir = "dist"
"#;
        let cfg = parse(input).unwrap();
        assert_eq!(cfg.app.name.as_str(), "gizza-ai");
        assert_eq!(
            cfg.assets.extra_bypass_prefix,
            vec!["/gizza-app.js".to_string(), "/gizza.css".to_string()]
        );
        assert_eq!(cfg.assets.overlay.len(), 2);
        assert_eq!(cfg.assets.overlay[0].from, "site/index.html");
        assert_eq!(cfg.assets.overlay[0].to, "index.html");
        assert_eq!(cfg.wasm.out_dir, "dist");
    }

    /// `[app] name` reaches the bundler as written; a name with a character
    /// outside the set `AppName` allows, or an empty one, is refused when the
    /// file is parsed, with an error that names the field and the value.
    #[test]
    fn the_app_name_is_checked_when_the_file_is_parsed() {
        let app =
            |name: &str| format!("[app]\nname = {name:?}\ntitle = \"X\"\nboot_redirect = \"/\"\n");
        let tmp = tempfile::tempdir().unwrap();

        for name in ["impresspress-web", "gizza_ai", "shop.example", "X2"] {
            let cfg = parse(&app(name)).unwrap();
            assert_eq!(cfg.app.name.as_str(), name);
            let bundled = cfg.bundle_app(tmp.path()).unwrap().app_name;
            assert_eq!(bundled.as_ref().map(|name| name.as_str()), Some(name));
        }

        for name in ["Joe's shop", "joe's", "my shop", "caf\u{e9}", ""] {
            let msg = parse(&app(name)).unwrap_err().to_string();
            assert!(
                msg.contains(&format!("[app] name {name:?} ")),
                "{name:?}: {msg}"
            );
        }
    }

    /// `[app] shell_path` defaults to `/` and reaches the bundler as
    /// written; a value that is not an absolute path is refused when the
    /// file is parsed, with an error that names the field and the value.
    #[test]
    fn the_shell_path_defaults_to_the_root_and_is_validated() {
        let app = |lines: &str| {
            format!("[app]\nname = \"x\"\ntitle = \"X\"\nboot_redirect = \"/chat\"\n{lines}")
        };
        let tmp = tempfile::tempdir().unwrap();

        let default = parse(&app("")).unwrap();
        assert_eq!(default.app.shell_path.as_str(), "/");
        assert_eq!(
            default.bundle_app(tmp.path()).unwrap().shell_path.as_str(),
            "/"
        );

        for path in ["/chat", "/chat/", "/app/shell"] {
            let cfg = parse(&app(&format!("shell_path = {path:?}\n"))).unwrap();
            assert_eq!(cfg.app.shell_path.as_str(), path);
            assert_eq!(
                cfg.bundle_app(tmp.path()).unwrap().shell_path.as_str(),
                path
            );
        }

        for (path, reason) in [
            ("chat", "is not an absolute path"),
            ("https://example.com/chat", "is not an absolute path"),
            ("//example.com/chat", "empty segment"),
            ("/chat?x=1", "query"),
            ("/chat#top", "fragment"),
            ("/a/../chat", "`..` segment"),
            ("/ch%61t", "percent-encoded"),
            ("/ch at", "does not carry"),
        ] {
            let msg = parse(&app(&format!("shell_path = {path:?}\n")))
                .unwrap_err()
                .to_string();
            assert!(
                msg.contains(&format!("[app] shell_path {path:?} ")) && msg.contains(reason),
                "{path:?}: {msg}"
            );
        }
    }

    #[test]
    fn reject_unknown_field_in_app() {
        let input = r#"
[app]
name = "x"
title = "y"
boot_redirect = "/"
color = "red"
"#;
        let err = parse(input).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("color"),
            "expected error to mention 'color', got: {msg}"
        );
    }

    /// The title is written in the configuration or read from a file an
    /// earlier build step wrote — one or the other, and always one.
    #[test]
    fn the_title_is_given_once_inline_or_as_a_file() {
        let app = |lines: &str| format!("[app]\nname = \"x\"\nboot_redirect = \"/\"\n{lines}");
        let tmp = tempfile::tempdir().unwrap();

        let inline = parse(&app("title = \"Inline\"\n")).unwrap();
        assert_eq!(inline.app_title(tmp.path()).unwrap(), "Inline");

        let from_file = parse(&app("title_file = \"t/title.txt\"\n")).unwrap();
        std::fs::create_dir(tmp.path().join("t")).unwrap();
        // One trailing newline (either spelling) is the file's, not the title's.
        for (written, title) in [
            ("From a file\n", "From a file"),
            ("From a file\r\n", "From a file"),
            ("No newline", "No newline"),
            ("  kept as written \n", "  kept as written "),
        ] {
            std::fs::write(tmp.path().join("t/title.txt"), written).unwrap();
            assert_eq!(from_file.app_title(tmp.path()).unwrap(), title);
            assert_eq!(
                from_file
                    .bundle_app(tmp.path())
                    .unwrap()
                    .app_title
                    .as_deref(),
                Some(title)
            );
        }
        for bad in ["", "\n", "   \n", "one\ntwo\n", "one\n\n"] {
            std::fs::write(tmp.path().join("t/title.txt"), bad).unwrap();
            let err = from_file.app_title(tmp.path()).unwrap_err().to_string();
            assert!(err.contains("title_file"), "{bad:?}: {err}");
        }
        std::fs::remove_file(tmp.path().join("t/title.txt")).unwrap();
        let err = from_file.app_title(tmp.path()).unwrap_err().to_string();
        assert!(
            err.contains("title_file") && err.contains("title.txt"),
            "{err}"
        );

        let both = parse(&app("title = \"A\"\ntitle_file = \"b\"\n"))
            .unwrap_err()
            .to_string();
        assert!(both.contains("both"), "{both}");
        let neither = parse(&app("")).unwrap_err().to_string();
        assert!(neither.contains("title"), "{neither}");
    }

    #[test]
    fn reject_missing_app() {
        let input = r#"
[assets]
extra_bypass_prefix = []
"#;
        let err = parse(input).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("app"),
            "expected error to mention 'app', got: {msg}"
        );
    }

    #[test]
    fn find_config_walks_up() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(
            root.join("impresspress.toml"),
            r#"
[app]
name = "x"
title = "y"
boot_redirect = "/"
"#,
        )
        .unwrap();
        let nested = root.join("sub/dir");
        fs::create_dir_all(&nested).unwrap();

        let (cfg, repo_root) = find_and_load(&nested).unwrap().unwrap();
        assert_eq!(cfg.app.name.as_str(), "x");
        assert_eq!(
            repo_root.canonicalize().unwrap(),
            root.canonicalize().unwrap()
        );
    }

    #[test]
    fn find_config_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(find_and_load(tmp.path()).unwrap().is_none());
        let err = find_and_load_required(tmp.path()).unwrap_err().to_string();
        assert!(err.contains("impresspress.toml"));
        assert!(err.contains("no"));
    }

    /// A dangling `impresspress.toml` symlink is this directory's config
    /// failing to load, not an absent file: the search must not walk up and
    /// pick the parent's valid config instead.
    #[cfg(unix)]
    #[test]
    fn find_config_dangling_symlink_is_an_error_not_a_walk_up() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("impresspress.toml"),
            "[app]\nname = \"parent\"\ntitle = \"P\"\nboot_redirect = \"/\"\n",
        )
        .unwrap();
        let child = tmp.path().join("child");
        std::fs::create_dir(&child).unwrap();
        std::os::unix::fs::symlink(child.join("missing.toml"), child.join("impresspress.toml"))
            .unwrap();

        let err = find_and_load(&child).unwrap_err().to_string();
        assert!(err.contains("impresspress.toml"), "{err}");
    }

    #[test]
    fn find_config_malformed_is_an_error_not_absent() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("impresspress.toml"), "[app\n").unwrap();
        let err = find_and_load(tmp.path()).unwrap_err().to_string();
        assert!(err.contains("parse"), "{err}");
    }

    const APP: &str = r#"
[app]
name = "x"
title = "X"
boot_redirect = "/"
"#;

    #[test]
    fn sandbox_table_parses_each_mode_and_defaults_to_none() {
        use impresspress_bundle::bundle::SandboxShell;
        for (mode, expected, extra) in [
            ("none", SandboxShell::None, ""),
            ("site", SandboxShell::Site, ""),
            (
                "workspace",
                SandboxShell::Workspace,
                "export_shell = \"export-shell/dist\"\n",
            ),
        ] {
            let cfg = parse(&format!("{APP}\n[sandbox]\nmode = \"{mode}\"\n{extra}")).unwrap();
            assert_eq!(cfg.sandbox.mode, expected);
            // The word the toml takes is the word `sw.js` is rendered with.
            assert_eq!(expected.as_str(), mode);
            // What the bundler is handed is the same value, not a reading of it.
            let app = cfg.bundle_app(std::path::Path::new(".")).unwrap();
            assert_eq!(app.sandbox, expected);
        }

        // The sandbox is opt-in: a config that never mentions `[sandbox]`
        // must leave it off rather than inheriting whatever the last build
        // used.
        let cfg = parse(APP).unwrap();
        assert_eq!(cfg.sandbox.mode, SandboxShell::None);
    }

    #[test]
    fn a_sandbox_table_needs_a_known_mode() {
        let err = parse(&format!("{APP}\n[sandbox]\n"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("mode"), "expected 'mode', got: {err}");

        let err = parse(&format!("{APP}\n[sandbox]\nmode = \"dev\"\n"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("dev") && err.contains("workspace"),
            "expected the unknown mode and the known ones, got: {err}"
        );
    }

    /// `export_shell` is a workspace's, and a workspace's alone: with it the
    /// bundler is asked to name the shell to the runtime; a workspace without
    /// one is refused, naming the key and the script that builds one; any
    /// other mode with one is refused, naming the mode.
    #[test]
    fn an_export_shell_belongs_to_a_workspace() {
        let cfg = parse(&format!(
            "{APP}\n[sandbox]\nmode = \"workspace\"\nexport_shell = \"export-shell/dist\"\n"
        ))
        .unwrap();
        assert_eq!(
            cfg.sandbox.export_shell.as_deref(),
            Some("export-shell/dist")
        );
        assert!(cfg.bundle_app(Path::new(".")).unwrap().export_shell);

        let err = parse(&format!("{APP}\n[sandbox]\nmode = \"workspace\"\n"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("export_shell") && err.contains("build.sh"),
            "{err}"
        );

        for mode in ["none", "site"] {
            let cfg = parse(&format!("{APP}\n[sandbox]\nmode = \"{mode}\"\n")).unwrap();
            assert_eq!(cfg.sandbox.export_shell, None);
            assert!(!cfg.bundle_app(Path::new(".")).unwrap().export_shell);
        }

        for mode in ["none", "site"] {
            let err = parse(&format!(
                "{APP}\n[sandbox]\nmode = \"{mode}\"\nexport_shell = \"export-shell/dist\"\n"
            ))
            .unwrap_err()
            .to_string();
            assert!(
                err.contains("export_shell") && err.contains(&format!("\"{mode}\"")),
                "{mode}: {err}"
            );
        }
    }

    /// `offer = "pages"` is a workspace's, and one without an export shell:
    /// what such a sandbox downloads is the site's own files, so there is no
    /// runnable site for a shell to be of. Every other combination is refused,
    /// and each refusal names the setting that is wrong.
    #[test]
    fn pages_is_a_workspace_without_an_export_shell() {
        use impresspress_bundle::bundle::{SandboxOffer, SandboxShell};

        let sandbox =
            |lines: &str| parse(&format!("{APP}\n[sandbox]\n{lines}")).map_err(|e| e.to_string());

        let cfg = sandbox("mode = \"workspace\"\noffer = \"pages\"\n").unwrap();
        assert_eq!(cfg.sandbox.mode, SandboxShell::Workspace);
        assert_eq!(cfg.sandbox.offer, SandboxOffer::Pages);
        assert_eq!(cfg.sandbox.export_shell, None);
        // What the bundler is handed is the same value, not a reading of it.
        let app = cfg.bundle_app(Path::new(".")).unwrap();
        assert_eq!(app.offer, SandboxOffer::Pages);
        assert!(!app.export_shell);

        let shell = "export_shell = \"export-shell/dist\"\n";
        for (lines, wrong) in [
            // Only a workspace offers anything.
            (
                "mode = \"none\"\noffer = \"pages\"\n".to_string(),
                "\"none\"",
            ),
            (
                "mode = \"site\"\noffer = \"everything\"\n".to_string(),
                "\"site\"",
            ),
            // Pages have nothing to ship a shell with…
            (
                format!("mode = \"workspace\"\noffer = \"pages\"\n{shell}"),
                "export_shell",
            ),
            // …and everything else needs one.
            (
                "mode = \"workspace\"\noffer = \"everything\"\n".to_string(),
                "export_shell",
            ),
        ] {
            let err = sandbox(&lines).unwrap_err();
            assert!(err.contains("offer"), "{lines}: {err}");
            assert!(err.contains(wrong), "{lines}: {err}");
        }

        // A word nobody knows is refused with the ones there are.
        let err = sandbox("mode = \"workspace\"\noffer = \"shop\"\n").unwrap_err();
        for word in ["shop", "everything", "pages"] {
            assert!(err.contains(word), "{word}: {err}");
        }
    }

    /// A workspace that does not say what it offers offers everything.
    #[test]
    fn no_offer_is_everything() {
        use impresspress_bundle::bundle::SandboxOffer;

        let workspace = "mode = \"workspace\"\nexport_shell = \"export-shell/dist\"\n";
        for lines in [
            workspace.to_string(),
            format!("{workspace}offer = \"everything\"\n"),
        ] {
            let cfg = parse(&format!("{APP}\n[sandbox]\n{lines}")).unwrap();
            assert_eq!(cfg.sandbox.offer, SandboxOffer::Everything, "{lines}");
            let app = cfg.bundle_app(Path::new(".")).unwrap();
            assert_eq!(app.offer, SandboxOffer::Everything, "{lines}");
            assert!(app.export_shell, "{lines}");
        }
    }

    #[test]
    fn reject_unknown_field_in_sandbox() {
        let err = parse(&format!(
            "{APP}\n[sandbox]\nmode = \"workspace\"\nenabled = true\n"
        ))
        .unwrap_err()
        .to_string();
        assert!(err.contains("enabled"), "expected 'enabled', got: {err}");
    }

    /// A table this parser does not know is refused, naming it and listing
    /// the tables it does know — `[dev]`, which `[sandbox]` replaced, and a
    /// misspelling alike. Ignored, either would build a bundle with no
    /// sandbox and say nothing.
    #[test]
    fn an_unknown_table_is_refused() {
        for (table, body) in [
            ("dev", "[dev]\nenabled = true\n"),
            ("sandbx", "[sandbx]\nmode = \"workspace\"\n"),
        ] {
            let err = parse(&format!("{APP}\n{body}")).unwrap_err().to_string();
            assert!(
                err.contains(&format!("unknown field `{table}`")) && err.contains("`sandbox`"),
                "{body:?}: {err}"
            );
        }
    }

    /// …except `[cloudflare]`, which the same file carries for another
    /// parser (`helpers::cloudflare::env::parse`). It is accepted here, and
    /// whatever it holds is that parser's to validate.
    #[test]
    fn the_cloudflare_table_is_accepted() {
        let cfg = parse(&format!(
            "{APP}\n[cloudflare]\naccount_id = \"x\"\n\n[cloudflare.d1]\nbinding = \"DB\"\n"
        ))
        .unwrap();
        assert_eq!(
            cfg.sandbox.mode,
            impresspress_bundle::bundle::SandboxShell::None
        );
    }

    #[test]
    fn parses_extra_bypass_exact() {
        let toml = r#"
[app]
name = "x"
title = "y"
boot_redirect = "/"

[assets]
extra_bypass_exact = ["/", "/index.html"]
"#;
        let cfg: Config = toml::from_str(toml).unwrap();
        assert_eq!(
            cfg.assets.extra_bypass_exact,
            vec!["/".to_string(), "/index.html".to_string()]
        );
    }
}
