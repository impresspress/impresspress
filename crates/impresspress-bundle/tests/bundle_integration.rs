use std::{fs, path::PathBuf};

use impresspress_bundle::bundle::{
    run,
    sandbox_mode::fixture::{custom_section, runtime_declaring},
    AppConfig, AppName, BypassRules, SandboxOffer, SandboxShell, ShellPath, APP_TITLE_CLOSE,
    APP_TITLE_OPEN, EXPORT_SHELL_ROOT,
};

/// The shell path the tests of a non-root shell render with: an app that
/// keeps a landing page of its own at `/` and has its host serve the boot
/// shell at `/chat`.
fn chat_shell() -> ShellPath {
    ShellPath::parse("/chat").unwrap()
}

/// Every mode a bundle can be built in, in `[sandbox] mode`'s order.
const SANDBOX_MODES: [SandboxShell; 3] = [
    SandboxShell::None,
    SandboxShell::Site,
    SandboxShell::Workspace,
];

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/bundle_fixtures/pkg-in")
}

/// Copy the fixture pkg into a fresh temp dir, with its runtime: a wasm
/// module that declares sandbox mode `none`, as a runtime built with no
/// sandbox feature does. Written here rather than kept as a file beside the
/// others so that every fixture runtime comes from the one encoder
/// (`sandbox_mode::fixture`), and none is bytes that only look like a module.
fn pkg_copy() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    copy_dir(&fixture_path(), tmp.path());
    declare_runtime(tmp.path(), SandboxShell::None);
    tmp
}

/// Replace the runtime in the pkg at `dir` with one compiled as `mode`:
/// `run` refuses to bundle a runtime for another mode than the bundle's.
fn declare_runtime(dir: &std::path::Path, mode: SandboxShell) {
    fs::write(dir.join("app_bg.wasm"), runtime_declaring(mode)).unwrap();
}

/// [`pkg_copy`] with the fixture's three-line `sw.js.tmpl` stub swapped for the
/// **shipped** template, and the shipped `loader.js.tmpl` beside it. Tests
/// that assert on real template content have to render the thing that
/// actually reaches a browser.
fn production_pkg_copy() -> tempfile::TempDir {
    let tmp = pkg_copy();
    let prod_tmpl = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/sw.js.tmpl"));
    fs::write(tmp.path().join("sw.js.tmpl"), prod_tmpl).unwrap();
    let loader_tmpl = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/loader.js.tmpl"
    ));
    fs::write(tmp.path().join("loader.js.tmpl"), loader_tmpl).unwrap();
    tmp
}

#[test]
fn exact_bypass_renders_into_sw() {
    let tmp = pkg_copy();

    // `/` on the bypass list is a landing page the worker never intercepts,
    // so the boot shell is served at a path of its own.
    let app = AppConfig {
        extra_bypass_exact: vec!["/".to_string(), "/index.html".to_string()],
        shell_path: chat_shell(),
        ..AppConfig::default()
    };
    run(tmp.path(), tmp.path(), app).expect("bundler ok");

    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    assert!(
        sw.contains("url.pathname === '/'"),
        "sw.js missing exact '/' bypass = {sw}"
    );
    assert!(
        sw.contains("url.pathname === '/index.html'"),
        "sw.js missing exact '/index.html' bypass"
    );
    assert!(
        !sw.contains("__BYPASS_CONDITION__"),
        "placeholder not substituted"
    );
}

#[test]
fn exact_bypass_empty_leaves_sw_unchanged() {
    let tmp = pkg_copy();
    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");
    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    assert!(!sw.contains("__BYPASS_CONDITION__"));
    assert!(!sw.contains("=== '/'"));
}

#[test]
fn end_to_end_renames_rewrites_and_templates() {
    let tmp = pkg_copy();

    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");

    let manifest_body = fs::read_to_string(tmp.path().join("asset-manifest.json")).unwrap();
    assert!(manifest_body.contains("\"buildId\""));
    assert!(manifest_body.contains("\"app.js\""));
    assert!(manifest_body.contains("\"app_bg.wasm\""));

    let entries: Vec<String> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(
        entries
            .iter()
            .any(|n| n.starts_with("app-") && n.ends_with(".js")),
        "missing hashed JS in {entries:?}"
    );
    assert!(entries
        .iter()
        .any(|n| n.starts_with("app_bg-") && n.ends_with(".wasm")));
    assert!(!entries.iter().any(|n| n == "app.js"));
    assert!(!entries.iter().any(|n| n == "app_bg.wasm"));

    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    assert!(sw.contains("from '/app-"), "sw.js = {sw}");
    assert!(!sw.contains("__WASM_JS__"));
    assert!(!sw.contains("__BUILD_ID__"));

    let glue_name = entries
        .iter()
        .find(|n| n.starts_with("app-") && n.ends_with(".js"))
        .unwrap();
    let glue = fs::read_to_string(tmp.path().join(glue_name)).unwrap();
    assert!(glue.contains("app_bg-"), "glue = {glue}");
    assert!(!glue.contains("'app_bg.wasm'"));
}

/// The glue's hashed name, as `sw.js` imports it.
fn glue_name(dir: &std::path::Path) -> String {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .find(|n| n.starts_with("app-") && n.ends_with(".js"))
        .expect("a hashed glue file")
}

/// A directory that is a git repository with one commit, so the build id of
/// anything bundled against it is that commit — the same for every build —
/// as it is for an app whose `impresspress.toml` sits at a repository root.
fn committed_repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "one",
        ][..],
    ] {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?}");
    }
    repo
}

/// A build that differs from the last one ONLY in the wasm is a different
/// deployment, and the browser has to be able to see that from `sw.js`
/// alone: it installs a new worker when the script's bytes change and never
/// otherwise.
///
/// The build id cannot be what carries the difference — here it is the
/// commit, identical for both builds, as it is whenever the app is built at
/// a repository root. What carries it is the glue: it names the hashed wasm,
/// so it is hashed AFTER that name is written into it, its own name changes
/// with the wasm's, and `sw.js` imports it by name. Hashed before, the two
/// builds shipped one glue name with two contents and a byte-identical
/// `sw.js`.
#[test]
fn a_build_that_differs_only_in_the_wasm_ships_another_glue_name_and_another_sw_js() {
    let repo = committed_repo();
    let build = |wasm: Option<&[u8]>| {
        let pkg = production_pkg_copy();
        if let Some(bytes) = wasm {
            fs::write(pkg.path().join("app_bg.wasm"), bytes).unwrap();
        }
        run(pkg.path(), repo.path(), AppConfig::default()).expect("bundler ok");
        pkg
    };
    let first = build(None);
    let again = build(None);
    // The same declaration, and one more custom section after it: a module
    // still, with other bytes.
    let mut other_bytes = runtime_declaring(SandboxShell::None);
    other_bytes.extend(custom_section(
        "impresspress-test.later-build",
        b"a later build",
    ));
    let next = build(Some(&other_bytes));

    let sw = |pkg: &tempfile::TempDir| fs::read_to_string(pkg.path().join("sw.js")).unwrap();
    let manifest = |pkg: &tempfile::TempDir| -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(pkg.path().join("asset-manifest.json")).unwrap())
            .unwrap()
    };

    // The premise: one build id for all three, and it is the commit's, not a
    // hash of the assets.
    let id = manifest(&first)["buildId"].as_str().unwrap().to_string();
    assert_eq!(manifest(&again)["buildId"], id.as_str());
    assert_eq!(manifest(&next)["buildId"], id.as_str());
    assert!(
        sw(&next).contains(&format!("build: {id} ")),
        "{}",
        sw(&next)
    );

    // Identical inputs: identical names, identical bytes.
    assert_eq!(glue_name(first.path()), glue_name(again.path()));
    assert_eq!(sw(&first), sw(&again));
    assert_eq!(manifest(&first), manifest(&again));
    assert_eq!(
        fs::read(first.path().join(glue_name(first.path()))).unwrap(),
        fs::read(again.path().join(glue_name(again.path()))).unwrap()
    );

    // Another wasm: another glue name, and so another `sw.js`.
    assert_ne!(glue_name(first.path()), glue_name(next.path()));
    assert_ne!(sw(&first), sw(&next));
    assert!(sw(&next).contains(&format!("from '/{}'", glue_name(next.path()))));
    // …and the name is the hash of the bytes under it, reference included.
    let glue = fs::read_to_string(next.path().join(glue_name(next.path()))).unwrap();
    let wasm_name = manifest(&next)["assets"]["app_bg.wasm"]
        .as_str()
        .unwrap()
        .trim_start_matches('/')
        .to_string();
    assert!(glue.contains(&format!("'{wasm_name}'")), "{glue}");
}

/// `files` is the whole shell, and it is what the development sandbox's
/// export copies into the bundle it hands the user. Three properties have to
/// hold, and each has a way of failing silently:
///
///  * the RENDERED templates are listed, not the `*.tmpl` inputs — a listing
///    taken before rendering would name three files that no longer exist and
///    omit the three a browser actually loads;
///  * the hashed wasm-pack pair is listed under the names it was RENAMED to,
///    since the un-hashed originals are gone by then;
///  * nested directories are walked, `/`-separated and sorted — the
///    wasm-bindgen `snippets/` tree lives one level down and a shell missing
///    it cannot load its own module.
#[test]
fn the_manifest_lists_every_file_of_the_rendered_shell() {
    let tmp = pkg_copy();
    std::fs::create_dir_all(tmp.path().join("snippets/inner")).unwrap();
    std::fs::write(tmp.path().join("snippets/inner/glue.js"), "export {};").unwrap();

    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");

    let body = fs::read_to_string(tmp.path().join("asset-manifest.json")).unwrap();
    let manifest: serde_json::Value = serde_json::from_str(&body).unwrap();
    let files: Vec<String> = manifest["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();

    assert!(files.contains(&"sw.js".to_string()), "{files:?}");
    assert!(files.contains(&"index.html".to_string()), "{files:?}");
    assert!(
        files.contains(&"snippets/inner/glue.js".to_string()),
        "the walk must recurse; {files:?}"
    );
    assert!(
        files.contains(&"asset-manifest.json".to_string()),
        "the manifest names itself, so copying every listed file copies the \
         whole shell; {files:?}"
    );
    // The inputs, not the outputs: `render_if_exists` deletes each template
    // it renders, and anything still ending in `.tmpl` is bundler input.
    assert!(!files.iter().any(|f| f.ends_with(".tmpl")), "{files:?}");
    // The hashed pair, under the names the rename produced.
    assert!(
        files
            .iter()
            .any(|f| f.starts_with("app-") && f.ends_with(".js")),
        "{files:?}"
    );
    assert!(
        files
            .iter()
            .any(|f| f.starts_with("app_bg-") && f.ends_with(".wasm")),
        "{files:?}"
    );
    let mut sorted = files.clone();
    sorted.sort();
    assert_eq!(files, sorted, "the listing must be sorted");
}

/// `sha256` digests every listed file as it is LEFT on disk — after the
/// rename, after the glue's rewrite, after rendering — so a reader that
/// fetches a listed file and hashes it gets the digest the manifest states.
/// The manifest itself is the one listed file with none.
#[test]
fn the_manifest_digests_every_listed_file_as_it_is_on_disk() {
    use sha2::{Digest, Sha256};
    let tmp = pkg_copy();
    std::fs::create_dir_all(tmp.path().join("snippets/inner")).unwrap();
    std::fs::write(tmp.path().join("snippets/inner/glue.js"), "export {};").unwrap();

    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");

    let manifest: impresspress_bundle::bundle::manifest::AssetManifest =
        serde_json::from_str(&fs::read_to_string(tmp.path().join("asset-manifest.json")).unwrap())
            .unwrap();
    let listed: Vec<&String> = manifest
        .files
        .iter()
        .filter(|file| *file != "asset-manifest.json")
        .collect();
    assert_eq!(
        manifest.sha256.keys().collect::<Vec<_>>(),
        listed,
        "one digest per listed file but the manifest"
    );
    for file in listed {
        let bytes = fs::read(tmp.path().join(file)).unwrap();
        assert_eq!(
            manifest.sha256[file],
            hex::encode(Sha256::digest(&bytes)),
            "{file}"
        );
    }
}

#[test]
fn deterministic_across_runs() {
    let tmp1 = pkg_copy();
    let tmp2 = pkg_copy();
    impresspress_bundle::bundle::run(tmp1.path(), tmp1.path(), AppConfig::default()).unwrap();
    impresspress_bundle::bundle::run(tmp2.path(), tmp2.path(), AppConfig::default()).unwrap();

    let m1 = fs::read_to_string(tmp1.path().join("asset-manifest.json")).unwrap();
    let m2 = fs::read_to_string(tmp2.path().join("asset-manifest.json")).unwrap();
    let v1: serde_json::Value = serde_json::from_str(&m1).unwrap();
    let v2: serde_json::Value = serde_json::from_str(&m2).unwrap();
    assert_eq!(v1.get("assets"), v2.get("assets"));
}

#[test]
fn empty_exact_leaves_production_sw_bypass_unchanged() {
    let tmp = production_pkg_copy();

    // AppConfig::default() has both extra_bypass_prefix and extra_bypass_exact empty.
    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");

    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();

    assert!(
        !sw.contains("__BYPASS_CONDITION__"),
        "placeholder not substituted in sw.js"
    );
    // The whole default condition: the base exact paths, the page engines
    // (from their one list), the shell's vendor files, then the prefixes —
    // one clause per line, each after the first leading with its `||`,
    // nothing trailing and nothing dangling.
    let engines: String = impresspress_bundle::assets::page_engine_scripts()
        .map(|path| format!("        url.pathname === '{path}' ||\n"))
        .collect();
    let expected = [
        "    if (url.pathname === '/sw.js' ||\n",
        "        url.pathname === '/loader.js' ||\n",
        "        url.pathname === '/manifest.json' ||\n",
        "        url.pathname === '/asset-manifest.json' ||\n",
        &engines,
        "        url.pathname === '/vendor/sql-wasm-esm.js' ||\n",
        "        url.pathname === '/vendor/sql-wasm.wasm' ||\n",
        "        url.pathname.startsWith('/app') ||\n",
        "        url.pathname.startsWith('/snippets/') ||\n",
        "        url.pathname.startsWith('/cdn-cgi/')) {",
    ]
    .concat();
    assert!(
        sw.contains(&expected),
        "production bypass condition changed; sw.js = {sw}"
    );
}

/// `sw.js` rendered from the shipped template for a bundle in `sandbox` mode,
/// with `app`'s other settings.
fn rendered_sw(sandbox: SandboxShell, app: AppConfig) -> String {
    let tmp = production_pkg_copy();
    declare_runtime(tmp.path(), sandbox);
    run(tmp.path(), tmp.path(), AppConfig { sandbox, ..app }).expect("bundler ok");
    fs::read_to_string(tmp.path().join("sw.js")).unwrap()
}

/// The mode is the build's: `sw.js` states the one it was built for and
/// holds the runtime binary to it (`compiled_sandbox_mode()`, compared before
/// `initialize()`), and never hands it to `initialize()` — the runtime has no
/// mode option to hand. The behaviour is driven in
/// `tests/sw/sw_sandbox_mode.test.mjs`; this pins the text.
#[test]
fn sw_checks_the_runtime_against_its_sandbox_mode() {
    for (sandbox, declaration) in [
        (SandboxShell::Site, "const SANDBOX = 'site';"),
        (SandboxShell::Workspace, "const SANDBOX = 'workspace';"),
    ] {
        let sw = rendered_sw(sandbox, AppConfig::default());
        // ONE rendered constant, read by the check and by the passthrough
        // branch alike — see `sw.js.tmpl`'s header for why the mode is
        // stated once rather than substituted at each use.
        assert_eq!(sw.matches(declaration).count(), 1, "sw.js = {sw}");
        assert_eq!(sw.matches("const SANDBOX = ").count(), 1, "sw.js = {sw}");
        assert!(
            sw.contains("if (compiled !== SANDBOX) {"),
            "the check must read the one constant; sw.js = {sw}"
        );
        assert!(
            sw.contains(
                "initialize({ exportShell: EXPORT_SHELL, bypass: BYPASS_RULES, pageEngines: PAGE_ENGINES, offer: SANDBOX_OFFER })"
            ),
            "initialize() is handed no mode; sw.js = {sw}"
        );
        assert!(!sw.contains("sandbox: SANDBOX"), "sw.js = {sw}");
    }
}

/// A workspace built with `[sandbox] export_shell` tells its runtime where the
/// shell is, as the bundler's one root; every other bundle — a site, a plain
/// one, a workspace with no shell — hands `initialize()` `null`. The
/// constant is declared once and read by the `initialize()` call.
#[test]
fn only_a_workspace_with_an_export_shell_names_it() {
    let shipped = format!(
        "const EXPORT_SHELL = {};",
        serde_json::to_string(EXPORT_SHELL_ROOT).unwrap()
    );
    assert_eq!(
        shipped,
        r#"const EXPORT_SHELL = "/__impresspress_dev/export-shell/";"#
    );
    let sw = rendered_sw(
        SandboxShell::Workspace,
        AppConfig {
            export_shell: true,
            ..AppConfig::default()
        },
    );
    assert_eq!(sw.matches(&shipped).count(), 1, "sw.js = {sw}");
    assert_eq!(
        sw.matches("const EXPORT_SHELL = ").count(),
        1,
        "sw.js = {sw}"
    );
    assert!(
        sw.contains("initialize({ exportShell: EXPORT_SHELL, "),
        "initialize() must read the one constant; sw.js = {sw}"
    );

    for sandbox in SANDBOX_MODES {
        let sw = rendered_sw(sandbox, AppConfig::default());
        assert_eq!(
            sw.matches("const EXPORT_SHELL = null;").count(),
            1,
            "{sandbox:?}: sw.js = {sw}"
        );
        assert!(!sw.contains(EXPORT_SHELL_ROOT), "{sandbox:?}: sw.js = {sw}");
    }
}

/// What a sandbox offers is a workspace's to say, and one that offers pages
/// only has no runnable export to ship a shell with. The bundler refuses
/// either combination, naming what is wrong, before it writes anything.
#[test]
fn an_offer_is_a_workspaces_and_pages_have_no_export_shell() {
    for (sandbox, export_shell, named) in [
        (SandboxShell::None, false, "'none'"),
        (SandboxShell::Site, false, "'site'"),
        (SandboxShell::Workspace, true, "export shell"),
    ] {
        let tmp = production_pkg_copy();
        declare_runtime(tmp.path(), sandbox);
        let before = snapshot(tmp.path());
        let err = run(
            tmp.path(),
            tmp.path(),
            AppConfig {
                sandbox,
                offer: SandboxOffer::Pages,
                export_shell,
                ..AppConfig::default()
            },
        )
        .expect_err("a bundle that cannot offer pages only must be refused")
        .to_string();
        assert!(
            err.contains("'pages'") && err.contains(named),
            "{sandbox:?}: {err}"
        );
        assert_eq!(snapshot(tmp.path()), before, "{sandbox:?}");
    }
}

/// The export shell is what a WORKSPACE's export ships. A site or a plain
/// bundle that claimed one would hand its runtime a shell nothing reads, so
/// the bundler refuses to build it — naming the mode — rather than render it.
#[test]
fn only_a_workspace_bundle_may_carry_an_export_shell() {
    for sandbox in [SandboxShell::None, SandboxShell::Site] {
        let tmp = production_pkg_copy();
        let err = run(
            tmp.path(),
            tmp.path(),
            AppConfig {
                sandbox,
                export_shell: true,
                ..AppConfig::default()
            },
        )
        .expect_err("an export shell outside a workspace must be refused")
        .to_string();
        assert!(
            err.contains("export shell") && err.contains(&format!("'{}'", sandbox.as_str())),
            "{sandbox:?}: {err}"
        );
        assert!(!tmp.path().join("sw.js").exists(), "{sandbox:?}");
    }
}

/// Every file under `dir`, with its bytes, for comparing a directory before
/// and after something that must not have touched it.
fn snapshot(dir: &std::path::Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(at) = pending.pop() {
        for entry in fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let bytes = fs::read(&path).unwrap();
                files.insert(path.strip_prefix(dir).unwrap().to_path_buf(), bytes);
            }
        }
    }
    files
}

/// The bundler reads the mode the runtime was compiled as (its
/// `impresspress.sandbox_mode` section) and builds only around a runtime of
/// the bundle's own mode: every other pairing would ship a service worker
/// that stops before `initialize()`. Each of the nine pairings, from a fresh
/// copy — the off-diagonal six are refused, naming both modes, and leave the
/// directory exactly as it was: no `sw.js`, no hashed copy, the un-hashed
/// pair and the templates in place.
#[test]
fn the_bundle_is_built_only_around_a_runtime_of_its_own_mode() {
    for configured in SANDBOX_MODES {
        for compiled in SANDBOX_MODES {
            let tmp = production_pkg_copy();
            declare_runtime(tmp.path(), compiled);
            let before = snapshot(tmp.path());
            let app = AppConfig {
                sandbox: configured,
                export_shell: configured == SandboxShell::Workspace,
                ..AppConfig::default()
            };
            let built = run(tmp.path(), tmp.path(), app);
            if configured == compiled {
                built.unwrap_or_else(|e| panic!("{configured:?} around {compiled:?}: {e:#}"));
                assert!(tmp.path().join("sw.js").is_file());
                continue;
            }
            let err = built.expect_err("a runtime of another mode must be refused");
            let message = err.to_string();
            assert!(
                message.contains(&format!(
                    "was compiled as sandbox mode '{}', but this bundle is built for '{}'",
                    compiled.as_str(),
                    configured.as_str()
                )),
                "{configured:?} around {compiled:?}: {message}"
            );
            assert!(message.contains("app_bg.wasm"), "{message}");
            assert!(
                err.downcast_ref::<impresspress_bundle::bundle::sandbox_mode::RuntimeModeRefusal>()
                    .is_some(),
                "the refusal is typed: {err:?}"
            );
            assert_eq!(
                snapshot(tmp.path()),
                before,
                "{configured:?} around {compiled:?} changed the directory"
            );
        }
    }
}

/// A runtime whose mode cannot be read is refused like one of the wrong
/// mode, and before anything is touched: one that declares none, one that
/// declares it twice, and one that is not a module at all.
#[test]
fn a_runtime_with_no_readable_mode_is_refused() {
    use impresspress_bundle::bundle::sandbox_mode::{fixture::module, SANDBOX_MODE_SECTION};
    let declaration = || custom_section(SANDBOX_MODE_SECTION, b"none");
    for (wasm, expected) in [
        (
            module(&[custom_section("name", b"app")]),
            "declares no sandbox mode",
        ),
        (
            module(&[declaration(), declaration()]),
            "has 2 `impresspress.sandbox_mode` custom sections",
        ),
        (vec![0xde, 0xad, 0xbe, 0xef], "is not a wasm module"),
    ] {
        let tmp = production_pkg_copy();
        fs::write(tmp.path().join("app_bg.wasm"), &wasm).unwrap();
        let before = snapshot(tmp.path());
        let message = run(tmp.path(), tmp.path(), AppConfig::default())
            .expect_err("a runtime with no readable mode must be refused")
            .to_string();
        assert!(
            message.contains(expected) && message.contains("'none'"),
            "{message}"
        );
        assert_eq!(snapshot(tmp.path()), before, "{expected}");
    }
}

/// With no runtime in the directory there is nothing to hold the mode to: a
/// template-only build renders as before, in any mode.
#[test]
fn a_directory_with_no_runtime_still_renders_its_templates() {
    for sandbox in SANDBOX_MODES {
        let tmp = production_pkg_copy();
        fs::remove_file(tmp.path().join("app_bg.wasm")).unwrap();
        let app = AppConfig {
            sandbox,
            ..AppConfig::default()
        };
        run(tmp.path(), tmp.path(), app).expect("bundler ok");
        let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
        assert!(
            sw.contains(&format!("const SANDBOX = '{}';", sandbox.as_str())),
            "{sw}"
        );
    }
}

#[test]
fn sw_defaults_the_sandbox_mode_to_none() {
    let tmp = production_pkg_copy();

    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");

    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    // The sandbox is off unless a bundle asks for it: an app with no
    // `[sandbox]` table must ship a service worker built for the mode
    // explicitly 'none', not merely absent — which is what it holds its
    // runtime to before `initialize()`.
    assert!(sw.contains("const SANDBOX = 'none';"), "sw.js = {sw}");
    assert!(
        sw.contains("if (compiled !== SANDBOX) {"),
        "the check must read the one constant; sw.js = {sw}"
    );
    assert!(
        !sw.contains("__SANDBOX__"),
        "placeholder not substituted in sw.js"
    );
}

/// The sandbox's seed bundle is fetched from the static host on a cold boot,
/// so the service worker of every bundle that runs the sandbox's runtime half
/// — a site as much as the workspace — has to let `/seed/` through. It is the
/// bundle's own mode that decides, not a second thing an app has to remember
/// to configure.
#[test]
fn a_site_or_workspace_bundle_bypasses_the_seed_prefix() {
    for sandbox in [SandboxShell::Site, SandboxShell::Workspace] {
        let sw = rendered_sw(sandbox, AppConfig::default());
        assert!(
            sw.contains("url.pathname.startsWith('/seed/')"),
            "{sandbox:?} does not bypass the seed bundle; sw.js = {sw}"
        );
        assert!(bypasses(&sw, "/seed/manifest.json"), "{sandbox:?}");
        assert!(
            !sw.contains("__BYPASS_CONDITION__"),
            "placeholder not substituted"
        );
    }
}

/// A sandbox of pages holds everything a visitor can ask it for to the site's
/// policy, so the seed's files have no address of their own there: `/seed/` is
/// the site's like any other. The worker fetches the seed itself, and what a
/// worker fetches does not come back to it.
#[test]
fn a_sandbox_of_pages_answers_for_the_seed_prefix_itself() {
    let app = AppConfig {
        offer: SandboxOffer::Pages,
        ..AppConfig::default()
    };
    let sw = rendered_sw(SandboxShell::Workspace, app);
    assert!(!bypasses(&sw, "/seed/manifest.json"), "sw.js = {sw}");
    assert!(!bypasses(&sw, "/seed/site/index.html"), "sw.js = {sw}");
    // The reader sees the rules that are there.
    assert!(bypasses(&sw, "/sw.js"), "sw.js = {sw}");
}

/// And only then: a bundle with no sandbox serves no seed, so intercepting
/// `/seed/` is the correct (and unchanged) behaviour.
#[test]
fn a_bundle_with_no_sandbox_does_not_bypass_the_seed_prefix() {
    let tmp = production_pkg_copy();

    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");

    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    assert!(!bypasses(&sw, "/seed/manifest.json"), "sw.js = {sw}");
}

/// The rendered `sw.js`'s bypass `if (…) {` expression, read back clause by
/// clause (`url.pathname === '…'` and `url.pathname.startsWith('…')`, OR'd)
/// into the rules it applies. Panics on a clause of any other shape, so a
/// template change this cannot read fails loudly instead of being read as
/// "not bypassed".
fn sw_bypass_rules(sw: &str) -> BypassRules {
    let start = sw
        .find("if (url.pathname === '/sw.js' ||")
        .expect("sw.js has its bypass expression");
    let expression = &sw[start + "if (".len()..];
    let expression = &expression[..expression.find(") {").expect("bypass expression closes")];
    let mut rules = BypassRules::default();
    for clause in expression.split("||").map(str::trim) {
        if let Some(rest) = clause.strip_prefix("url.pathname === '") {
            let path = rest.strip_suffix('\'').expect("quoted exact path");
            rules.exact.push(js_unquote(path));
        } else if let Some(rest) = clause.strip_prefix("url.pathname.startsWith('") {
            let prefix = rest.strip_suffix("')").expect("quoted prefix");
            rules.prefixes.push(js_unquote(prefix));
        } else {
            panic!("unrecognised bypass clause {clause:?} in sw.js = {sw}")
        }
    }
    rules
}

/// The value of a single-quoted JavaScript string's body: `\\` and `\'`
/// unescaped, the two escapes the bundler emits. Any other backslash sequence
/// panics, so an escape this reader does not know is not read as a path.
fn js_unquote(body: &str) -> String {
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(escaped @ ('\\' | '\'')) => out.push(escaped),
                other => panic!("unrecognised escape \\{other:?} in {body:?}"),
            }
        } else {
            assert_ne!(c, '\'', "unescaped quote in {body:?}");
            out.push(c);
        }
    }
    out
}

/// Whether the rendered `sw.js` bypasses `path`, by [`sw_bypass_rules`].
fn bypasses(sw: &str, path: &str) -> bool {
    let rules = sw_bypass_rules(sw);
    rules.exact.iter().any(|exact| exact == path)
        || rules
            .prefixes
            .iter()
            .any(|prefix| path.starts_with(prefix.as_str()))
}

/// The `BYPASS_RULES` constant the rendered `sw.js` hands `initialize()`.
fn sw_initialize_rules(sw: &str) -> BypassRules {
    let declaration = "const BYPASS_RULES = ";
    assert_eq!(sw.matches(declaration).count(), 1, "sw.js = {sw}");
    let start = sw.find(declaration).unwrap() + declaration.len();
    let value = &sw[start..start + sw[start..].find(";\n").expect("declaration ends")];
    serde_json::from_str(value).expect("BYPASS_RULES is JSON")
}

/// The rules `sw.js` hands the runtime in `initialize()` are what the running
/// runtime believes this worker leaves to the network — the development
/// sandbox refuses a site file at any path they list. They must be exactly
/// the rules the fetch handler's condition applies, for a plain bundle, a
/// site and a workspace with an app's own extras: a rule only the condition
/// had would be a site file that publishes and 404s, and a rule only the data
/// had would refuse a file the runtime could serve.
///
/// And `asset-manifest.json`'s `bypass` — the same value, for a reader that
/// has the bundle's files rather than its worker — states them too.
#[test]
fn initialize_is_handed_exactly_the_bypass_rules_the_fetch_handler_applies() {
    let configs = [
        AppConfig::default(),
        AppConfig {
            sandbox: SandboxShell::Site,
            ..AppConfig::default()
        },
        AppConfig {
            sandbox: SandboxShell::Workspace,
            // A quote and a backslash in configured paths: the condition
            // escapes them for a JavaScript string and the data for JSON, and
            // both must come back as the same path.
            extra_bypass_prefix: vec![
                "/__impresspress_dev/compiler/".to_string(),
                "/it's/".to_string(),
            ],
            extra_bypass_exact: vec![
                "/".to_string(),
                "/index.html".to_string(),
                "/back\\slash's.js".to_string(),
            ],
            shell_path: chat_shell(),
            ..AppConfig::default()
        },
    ];
    for app in configs {
        let sandbox = app.sandbox;
        let tmp = production_pkg_copy();
        declare_runtime(tmp.path(), app.sandbox);
        run(tmp.path(), tmp.path(), app).expect("bundler ok");
        let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
        let handed = sw_initialize_rules(&sw);

        assert!(
            sw.contains("await initialize({ exportShell: EXPORT_SHELL, bypass: BYPASS_RULES, pageEngines: PAGE_ENGINES, offer: SANDBOX_OFFER });"),
            "sw.js = {sw}"
        );
        // Rule for rule, in order.
        assert_eq!(handed, sw_bypass_rules(&sw), "{sandbox:?}");
        // And each handed rule, put to the rendered condition, is bypassed —
        // so the comparison above is not two readings of the same mistake.
        for path in &handed.exact {
            assert!(bypasses(&sw, path), "{path} ({sandbox:?}); sw.js = {sw}");
        }
        for prefix in &handed.prefixes {
            let under = format!("{prefix}x");
            assert!(bypasses(&sw, &under), "{under} ({sandbox:?}); sw.js = {sw}");
        }
        // The manifest's `bypass` is the same rules, rule for rule.
        let manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(tmp.path().join("asset-manifest.json")).unwrap(),
        )
        .unwrap();
        let declared: BypassRules =
            serde_json::from_value(manifest["bypass"].clone()).expect("the manifest's bypass");
        assert_eq!(declared, handed, "{sandbox:?}");
        assert!(handed.exact.contains(&"/manifest.json".to_string()));
        assert_eq!(
            handed.prefixes.contains(&"/seed/".to_string()),
            sandbox != SandboxShell::None,
            "the seed prefix is a site's and a workspace's alone"
        );
        if sandbox == SandboxShell::Workspace {
            assert!(handed
                .prefixes
                .contains(&"/__impresspress_dev/compiler/".to_string()));
            assert!(handed.exact.contains(&"/index.html".to_string()));
            assert!(handed.exact.contains(&"/back\\slash's.js".to_string()));
            assert!(handed.prefixes.contains(&"/it's/".to_string()));
        }
    }
}

/// The shell owns two files under `/vendor/`, and the service worker bypasses
/// exactly those — rendered from the asset list that ships them — not the
/// whole prefix, which would shadow every site file under `/vendor/`.
#[test]
fn sw_bypasses_exactly_the_shells_vendor_files() {
    let tmp = production_pkg_copy();
    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");
    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();

    assert!(
        !sw.contains("startsWith('/vendor/')"),
        "sw.js still bypasses the whole /vendor/ prefix; sw.js = {sw}"
    );
    let vendor: Vec<&str> = impresspress_bundle::assets::vendor_files().collect();
    assert_eq!(vendor, ["vendor/sql-wasm-esm.js", "vendor/sql-wasm.wasm"]);
    for file in vendor {
        let clause = format!(" ||\n        url.pathname === '/{file}'");
        assert_eq!(sw.matches(&clause).count(), 1, "{clause} in sw.js = {sw}");
        assert!(bypasses(&sw, &format!("/{file}")), "/{file} is bypassed");
    }
}

/// The worker asks for its database engine by a name with its hash, which the
/// manifest lists; the plain name stays for the workers earlier versions
/// installed. A rebuild leaves one hashed copy.
#[test]
fn the_database_engine_ships_under_a_hashed_name_too() {
    let tmp = production_pkg_copy();
    impresspress_bundle::assets::write_to(tmp.path()).unwrap();
    let stale = tmp.path().join("vendor/sql-wasm-00000000.wasm");
    fs::write(&stale, "an earlier build's").unwrap();
    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");

    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tmp.path().join("asset-manifest.json")).unwrap())
            .unwrap();
    let url = manifest["assets"]["vendor/sql-wasm.wasm"].as_str().unwrap();
    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    assert!(
        sw.contains(&format!("const ENGINE_URL = '{url}';")),
        "{url}"
    );
    let files = manifest["files"].as_array().unwrap();
    for file in [&url[1..], "vendor/sql-wasm.wasm"] {
        assert!(files.iter().any(|listed| listed == file), "{file}");
        assert_eq!(
            fs::read(tmp.path().join(file)).unwrap(),
            impresspress_bundle::assets::DATABASE_ENGINE.bytes
        );
    }
    assert!(!stale.exists());
}

/// A site file under `/vendor/` reaches the runtime — in a workspace too,
/// whose bypass list is the longest.
#[test]
fn a_site_file_under_vendor_is_not_bypassed() {
    let tmp = production_pkg_copy();
    let app = AppConfig {
        sandbox: SandboxShell::Workspace,
        ..AppConfig::default()
    };
    declare_runtime(tmp.path(), app.sandbox);
    run(tmp.path(), tmp.path(), app).expect("bundler ok");
    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();

    // The reader is load-bearing: it does see the bypasses that are there.
    assert!(bypasses(&sw, "/seed/manifest.json"));
    assert!(bypasses(&sw, "/vendor/sql-wasm.wasm"));
    for path in [
        "/vendor/bootstrap/bootstrap.min.css",
        "/vendor/bootstrap/bootstrap.bundle.min.js",
        "/vendor/sql-wasm.wasm.map",
    ] {
        assert!(!bypasses(&sw, path), "{path} is bypassed; sw.js = {sw}");
    }
}

/// Cloudflare reserves `/cdn-cgi/` on every proxied hostname — the RUM
/// beacon it injects into each page POSTs to `/cdn-cgi/rum` — so the service
/// worker leaves the whole prefix to the network, in every sandbox mode
/// alike, and never routes it to the runtime (which would answer 501).
#[test]
fn cloudflare_cdn_cgi_paths_are_bypassed() {
    for sandbox in SANDBOX_MODES {
        let sw = rendered_sw(sandbox, AppConfig::default());

        for path in ["/cdn-cgi/rum", "/cdn-cgi/trace"] {
            assert!(
                bypasses(&sw, path),
                "{path} reaches the runtime ({sandbox:?}); sw.js = {sw}"
            );
        }
        // The prefix, not a look-alike: a site page that merely starts with
        // the same letters is still the runtime's.
        assert!(
            !bypasses(&sw, "/cdn-cgi-notes.html"),
            "{sandbox:?}; sw.js = {sw}"
        );
    }
}

/// Nothing the shell serves starts with `/sql-` (sql.js lives under
/// `/vendor/`), so a site page whose name does is the runtime's to serve.
#[test]
fn a_site_page_named_sql_something_is_not_bypassed() {
    let tmp = production_pkg_copy();
    let app = AppConfig {
        sandbox: SandboxShell::Workspace,
        ..AppConfig::default()
    };
    declare_runtime(tmp.path(), app.sandbox);
    run(tmp.path(), tmp.path(), app).expect("bundler ok");
    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();

    assert!(!sw.contains("'/sql-"), "sw.js = {sw}");
    for path in ["/sql-tips.html", "/sql-wasm.wasm"] {
        assert!(!bypasses(&sw, path), "{path} is bypassed; sw.js = {sw}");
    }
}

/// A workspace's service worker is the deployment's header layer.
///
/// The in-browser Rust toolchain runs in a dedicated worker started from a
/// document that is COEP `credentialless`, and a browser refuses such a worker
/// unless the worker SCRIPT's own response carries a compatible COEP. That
/// script is a bypassed static file, so no runtime response can carry it and
/// no static host is guaranteed to send it — which is why `sw.js` answers
/// every bypassed same-origin request itself in a workspace and adds the
/// pair. Without this the compiler cannot start on any host, and the only
/// symptom the page gets is an empty `Worker` error event. What the rendered
/// worker DOES with each mode is driven in Node
/// (`the_rendered_worker_behaves_per_sandbox_mode`);
/// this pins the text.
#[test]
fn a_workspace_bundle_adds_the_isolation_headers_to_bypassed_responses() {
    let sw = rendered_sw(SandboxShell::Workspace, AppConfig::default());
    // Gated on the one build-time constant, not decided by the runtime — the
    // same constant the runtime's compiled mode is checked against before
    // `initialize()`, so a bundle cannot be a workspace in one half of this
    // file and not in the other.
    assert!(
        sw.contains("const SANDBOX = 'workspace';")
            && sw.contains("const SANDBOX_OFFER = 'everything';")
            && sw.contains(ISOLATED_BRANCH),
        "the workspace rendering must take the passthrough branch; sw.js = {sw}"
    );
    assert!(
        sw.contains("event.respondWith(passthrough(event.request));"),
        "sw.js = {sw}"
    );
    // Both headers, with the values `blocks/dev/page.rs` and the
    // security-headers block use for the rest of the origin.
    assert!(
        sw.contains("headers.set('Cross-Origin-Embedder-Policy', 'credentialless');"),
        "sw.js = {sw}"
    );
    assert!(
        sw.contains("headers.set('Cross-Origin-Opener-Policy', 'same-origin');"),
        "sw.js = {sw}"
    );
    // Streamed, not buffered: these are multi-megabyte wasm parts.
    assert!(
        sw.contains("return new Response(response.body, {"),
        "the passthrough must pipe the body, not read it; sw.js = {sw}"
    );
    // An opaque or error response has no readable headers and no exposed
    // body, so rebuilding it would silently replace it with an empty 200.
    assert!(
        sw.contains("response.type === 'opaque'") && sw.contains("response.type === 'error'"),
        "sw.js = {sw}"
    );
}

/// The one constant the fetch handler isolates by, and the branch that reads
/// it. The constant is made of the two the bundler renders and of nothing
/// else, so a rendering's first lines say whether it isolates.
const ISOLATED_BRANCH: &str = "if (ISOLATED && url.pathname !== '/sw.js') {";
const ISOLATED: &str =
    "const ISOLATED = SANDBOX === 'workspace' && SANDBOX_OFFER === 'everything';";

/// And the other renderings, explicitly: a bundle with no sandbox, a site —
/// what the sandbox exports — and a workspace that offers pages only have no
/// compiler worker to start and no site-wide isolation to be consistent with,
/// so their bypassed requests go to the network untouched: the behaviour
/// every bundle had before the sandbox existed, one less service-worker round
/// trip per static asset, and for a site, pages that stay free to embed a
/// third-party iframe.
#[test]
fn only_a_workspace_that_compiles_answers_bypassed_requests_itself() {
    for (sandbox, offer, declarations) in [
        (
            SandboxShell::None,
            SandboxOffer::Everything,
            [
                "const SANDBOX = 'none';",
                "const SANDBOX_OFFER = 'everything';",
            ],
        ),
        (
            SandboxShell::Site,
            SandboxOffer::Everything,
            [
                "const SANDBOX = 'site';",
                "const SANDBOX_OFFER = 'everything';",
            ],
        ),
        (
            SandboxShell::Workspace,
            SandboxOffer::Pages,
            [
                "const SANDBOX = 'workspace';",
                "const SANDBOX_OFFER = 'pages';",
            ],
        ),
    ] {
        let sw = rendered_sw(
            sandbox,
            AppConfig {
                offer,
                ..AppConfig::default()
            },
        );
        for text in declarations.into_iter().chain([ISOLATED, ISOLATED_BRANCH]) {
            assert_eq!(
                sw.matches(text).count(),
                1,
                "the {sandbox:?} rendering that offers {offer:?} must not take the passthrough \
                 branch: {text}; sw.js = {sw}"
            );
        }
        // The early return is still the last statement of the bypass branch.
        assert!(
            sw.contains(
                "        }\n        return;\n    }\n    event.respondWith(handleFetch(event));"
            ),
            "the bypass branch must still end in the plain early return; sw.js = {sw}"
        );
    }
}

/// `handle_request` resolves to `{ response, after }`, and `after` — the
/// request's audit row and deferred tasks, run once the response is out, and
/// the final writes its producers still owe — is kept alive with
/// `event.waitUntil`. Without it the browser may stop the
/// worker as soon as the response is delivered, and that work is lost; no
/// end-to-end test can see the loss, because a worker under test is rarely
/// stopped that fast. `waitUntil` needs the fetch event, so `handleFetch`
/// takes the event rather than the request.
#[test]
fn the_fetch_handler_keeps_the_worker_alive_for_after_response_work() {
    let tmp = production_pkg_copy();

    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");

    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    assert!(
        sw.contains("event.respondWith(handleFetch(event));")
            && sw.contains("async function handleFetch(event) {"),
        "handleFetch must receive the fetch event; sw.js = {sw}"
    );
    assert!(
        sw.contains(
            "        const { response, after } = await handle_request(request);\n        \
             event.waitUntil(after);\n        return response;"
        ),
        "the after-response promise must be handed to waitUntil before the response \
         is returned; sw.js = {sw}"
    );
}

/// The seed prefix joins whatever the app already asked for rather than
/// replacing it — `examples/dev-sandbox` also bypasses the compiler worker.
#[test]
fn the_seed_prefix_joins_an_apps_own_bypass_list() {
    let tmp = production_pkg_copy();

    let app = AppConfig {
        sandbox: SandboxShell::Workspace,
        extra_bypass_prefix: vec!["/__impresspress_dev/compiler/".to_string()],
        ..AppConfig::default()
    };
    declare_runtime(tmp.path(), app.sandbox);
    run(tmp.path(), tmp.path(), app).expect("bundler ok");

    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    assert!(sw.contains("url.pathname.startsWith('/__impresspress_dev/compiler/')"));
    assert!(sw.contains("url.pathname.startsWith('/seed/')"));
}

/// Run `node` with `args` and `env`, failing the test with its output if it
/// does not exit cleanly — or if there is no `node` to run. Not a skip: a
/// check that quietly does not run is a check that passes on a broken worker.
fn node(args: &[&std::ffi::OsStr], env: &[(&str, &std::path::Path)]) {
    let output = std::process::Command::new("node")
        .args(args)
        .envs(env.iter().copied())
        .output()
        .expect("`node` must be on PATH: the rendered scripts are checked by running them");
    assert!(
        output.status.success(),
        "node {args:?} failed\n--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// The shipped templates rendered into a fresh directory, for `app`.
fn rendered_shell(app: AppConfig) -> tempfile::TempDir {
    let tmp = production_pkg_copy();
    run(tmp.path(), tmp.path(), app).expect("bundler ok");
    tmp
}

/// `node --test` on one file of `tests/sw/`, against three renderings of
/// `rendered` (`sw.js` or `loader.js`): the default, in `{var}`; one whose boot shell is
/// not at `/` — `shell_path = "/chat"`, with `boot_redirect = "/b/home"`
/// (`NON_ROOT_SHELL` in `loader_harness.mjs`) and `/` on the bypass list, as
/// an app that keeps a landing page there has it — in `{var}_SHELL`; and the
/// same with `boot_redirect = "/chat"`, the shell being the boot URL too
/// (gizza.ai's shape, `SHELL_IS_BOOT`), in `{var}_SHELL_IS_BOOT`.
fn node_test(test_file: &str, rendered: &str, var: &str) {
    let plain = rendered_shell(AppConfig::default());
    let shell = rendered_shell(AppConfig {
        shell_path: chat_shell(),
        boot_redirect: Some("/b/home".to_string()),
        extra_bypass_exact: vec!["/".to_string()],
        ..AppConfig::default()
    });
    let shell_is_boot = rendered_shell(AppConfig {
        shell_path: chat_shell(),
        boot_redirect: Some("/chat".to_string()),
        extra_bypass_exact: vec!["/".to_string()],
        ..AppConfig::default()
    });
    let tests = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/sw")
        .join(test_file);
    let shell_var = format!("{var}_SHELL");
    let shell_is_boot_var = format!("{var}_SHELL_IS_BOOT");
    node(
        &["--test".as_ref(), tests.as_os_str()],
        &[
            (var, &plain.path().join(rendered)),
            (&shell_var, &shell.path().join(rendered)),
            (&shell_is_boot_var, &shell_is_boot.path().join(rendered)),
        ],
    );
}

/// A JavaScript engine accepts both scripts rendered into `dir`.
fn assert_scripts_parse(dir: &std::path::Path) {
    // `.mjs`: the worker is registered as a module (it `import`s the wasm
    // glue), and that is how it has to be parsed.
    let module = dir.join("sw-check.mjs");
    fs::copy(dir.join("sw.js"), &module).unwrap();
    node(&["--check".as_ref(), module.as_os_str()], &[]);
    // `loader.js` is a classic script, and is checked as one.
    let loader = dir.join("loader.js");
    node(&["--check".as_ref(), loader.as_os_str()], &[]);
}

/// The shipped templates, rendered, are scripts a JavaScript engine accepts.
/// Every other test in this file reads the worker as text, and text that
/// contains the right substrings can still be a file no browser will run.
#[test]
fn the_rendered_worker_parses() {
    for sandbox in SANDBOX_MODES {
        let tmp = production_pkg_copy();
        let app = AppConfig {
            sandbox,
            ..AppConfig::default()
        };
        declare_runtime(tmp.path(), app.sandbox);
        run(tmp.path(), tmp.path(), app).expect("bundler ok");
        assert_scripts_parse(tmp.path());
    }
}

/// `sw.js` leaves the cause of a dead runtime in Cache Storage and
/// `loader.js` reads it there. Two files, two declarations of the same two
/// names — a rename in one is a cause written where nothing looks. The boot
/// shell's address is the third: the worker fetches the shell from it and
/// the loader's recovery returns to it. The same holds for the other names
/// both declare — among them the worker's runtime cache, which the
/// recovery drops by name and so must name exactly.
#[test]
fn the_worker_and_the_loader_agree_on_where_the_stop_cause_is_left() {
    let tmp = production_pkg_copy();
    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");
    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    let loader = fs::read_to_string(tmp.path().join("loader.js")).unwrap();

    for declaration in [
        "const STOP_CAUSE_CACHE = '__impresspress_sw_stopped';",
        "const STOP_CAUSE_KEY = '/__impresspress_sw_stopped';",
        // The cache the worker keeps its runtime binary in, which the
        // loader's recovery drops by name.
        "const RUNTIME_CACHE = '__impresspress_runtime';",
        // Rendered into both from the bundler's one `shell_path` (see
        // `a_shell_path_is_rendered_into_both_scripts_from_one_value`).
        "const SHELL_URL = \"/\";",
        // The two stages the loader's stopped screen tells apart.
        "const STAGE_OPEN = 'open';",
        "const STAGE_CONTENT = 'content';",
        // The Web Lock the erase and the runtime's start take turns on.
        "const ERASE_LOCK = '__impresspress_erase';",
    ] {
        assert_eq!(sw.matches(declaration).count(), 1, "sw.js = {sw}");
        assert_eq!(
            loader.matches(declaration).count(),
            1,
            "loader.js = {loader}"
        );
    }
    // The worker's answer carries `cause`, `stage`, the death's stamp and
    // the version that died, which is what the loader's boot probe reads
    // back.
    for field in [
        "cause: poisonReason",
        "stage: poisonStage",
        "id: poisonId",
        "runtime: RUNTIME_URL",
    ] {
        assert!(sw.contains(field), "sw.js = {sw}");
    }
    assert!(
        loader.contains("return reported(body.cause, body.stage, body.id, body.runtime);"),
        "loader.js = {loader}"
    );
}

/// `[app] shell_path` reaches both scripts from the one value: `sw.js`
/// fetches the shell from it and `loader.js` keys `destination` on it, so the
/// two must say the same path. Rendered as a JSON string, so a quote a valid
/// path may carry (`'`) cannot end the literal: both scripts still parse. The
/// manifest records the same path, for a reader holding only the files.
#[test]
fn a_shell_path_is_rendered_into_both_scripts_from_one_value() {
    for (path, declaration) in [
        ("/", r#"const SHELL_URL = "/";"#),
        ("/chat", r#"const SHELL_URL = "/chat";"#),
        ("/chat/", r#"const SHELL_URL = "/chat/";"#),
        ("/it's", r#"const SHELL_URL = "/it's";"#),
    ] {
        let tmp = production_pkg_copy();
        let app = AppConfig {
            shell_path: ShellPath::parse(path).unwrap(),
            ..AppConfig::default()
        };
        run(tmp.path(), tmp.path(), app).expect("bundler ok");
        let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
        let loader = fs::read_to_string(tmp.path().join("loader.js")).unwrap();
        assert_eq!(sw.matches(declaration).count(), 1, "{path}: sw.js = {sw}");
        assert_eq!(
            loader.matches(declaration).count(),
            1,
            "{path}: loader.js = {loader}"
        );
        // One declaration each, and no other.
        assert_eq!(sw.matches("const SHELL_URL = ").count(), 1, "{path}");
        assert_eq!(loader.matches("const SHELL_URL = ").count(), 1, "{path}");

        assert_scripts_parse(tmp.path());

        let manifest: impresspress_bundle::bundle::manifest::AssetManifest = serde_json::from_str(
            &fs::read_to_string(tmp.path().join("asset-manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest.shell_path.as_str(), path);
    }
}

/// `[app] boot_redirect` is rendered as a JSON string, so a quote a path may
/// carry (`'`) cannot end the literal: both scripts still parse, and the
/// loader goes to the path as it was written.
#[test]
fn a_boot_redirect_is_rendered_as_a_javascript_string() {
    for (path, literal) in [
        ("/it's", r#""/it's""#),
        (r"/a\b", r#""/a\\b""#),
        ("/b/home", r#""/b/home""#),
        ("/", r#""/""#),
    ] {
        let tmp = rendered_shell(AppConfig {
            boot_redirect: Some(path.to_string()),
            ..AppConfig::default()
        });
        assert_scripts_parse(tmp.path());
        let loader = fs::read_to_string(tmp.path().join("loader.js")).unwrap();
        let boot_url: Vec<&str> = loader
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("return new URL("))
            .collect();
        let expected = format!("return new URL({literal}, window.location.href);");
        assert_eq!(boot_url, [expected.as_str()], "{path}");
    }
}

/// A bundle that is given no name takes the one its runtime's files carry,
/// and that name is checked as a configured one is: it stands in the same
/// strings of both scripts. A refusal names the file and leaves the directory
/// as it was.
#[test]
fn a_name_taken_from_the_runtimes_files_is_checked() {
    let named = |base: &str| {
        let tmp = production_pkg_copy();
        for suffix in [".js", "_bg.wasm"] {
            fs::rename(
                tmp.path().join(format!("app{suffix}")),
                tmp.path().join(format!("{base}{suffix}")),
            )
            .unwrap();
        }
        let glue = tmp.path().join(format!("{base}.js"));
        let body = fs::read_to_string(&glue).unwrap();
        let literal = format!("'{base}_bg.wasm'");
        fs::write(&glue, body.replace("'app_bg.wasm'", &literal)).unwrap();
        tmp
    };

    let tmp = named("my_shop");
    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");
    assert_scripts_parse(tmp.path());
    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    assert!(
        sw.contains("console.log('[my_shop] Runtime ready.');"),
        "{sw}"
    );

    let tmp = named("joe's");
    let before = snapshot(tmp.path());
    let error = run(tmp.path(), tmp.path(), AppConfig::default()).expect_err("joe's");
    let message = format!("{error:#}");
    assert!(
        message.contains("joe's_bg.wasm") && message.contains(r#"name "joe's" "#),
        "{message}"
    );
    assert_eq!(snapshot(tmp.path()), before, "the directory was touched");
}

/// What an app is called and where its boot goes reach the browser as they
/// were written, even where they look like a placeholder of the templates:
/// one that stands for another value (`__SANDBOX__`) or for none (`__X__`).
#[test]
fn values_that_look_like_placeholders_are_rendered_as_they_were_written() {
    let tmp = production_pkg_copy_with_index();
    let app = AppConfig {
        app_name: Some(AppName::parse("MY__APP__1").unwrap()),
        app_title: Some("About __SANDBOX__ and __X__".to_string()),
        boot_redirect: Some("/__SANDBOX__/__X__".to_string()),
        ..AppConfig::default()
    };
    run(tmp.path(), tmp.path(), app).expect("bundler ok");
    assert_scripts_parse(tmp.path());
    let heading = format!("<h1>{APP_TITLE_OPEN}About __SANDBOX__ and __X__{APP_TITLE_CLOSE}</h1>");
    for (file, text) in [
        ("sw.js", "console.log('[MY__APP__1] Runtime ready.');"),
        (
            "loader.js",
            "console.error('[MY__APP__1] OPFS wipe failed:', e);",
        ),
        (
            "loader.js",
            r#"return new URL("/__SANDBOX__/__X__", window.location.href);"#,
        ),
        ("index.html", "<title>About __SANDBOX__ and __X__</title>"),
        ("index.html", &heading),
    ] {
        let rendered = fs::read_to_string(tmp.path().join(file)).unwrap();
        assert!(rendered.contains(text), "{file} does not contain {text}");
    }
}

/// A shell path the worker bypasses is a contradiction: the worker would
/// hand the shell's own address to the static host, so the runtime could
/// never answer it, and a boot whose URL is the shell's would load the shell
/// again. `run` refuses it by any rule — the app's exact and prefix rules,
/// the bundle's own and the glue's prefix — naming the path and the rule, and
/// leaves the directory as it was. `/` on the bypass list with the default
/// shell path is the case of an app with a landing page at `/` that has not
/// said where its shell is.
#[test]
fn a_shell_path_the_worker_bypasses_is_refused() {
    let cases = [
        (
            "/",
            AppConfig {
                extra_bypass_exact: vec!["/".to_string(), "/index.html".to_string()],
                ..AppConfig::default()
            },
            r#"exact rule "/""#,
        ),
        (
            "/chat",
            AppConfig {
                extra_bypass_exact: vec!["/chat".to_string()],
                shell_path: chat_shell(),
                ..AppConfig::default()
            },
            r#"exact rule "/chat""#,
        ),
        (
            "/tools/chat",
            AppConfig {
                extra_bypass_prefix: vec!["/tools/".to_string()],
                shell_path: ShellPath::parse("/tools/chat").unwrap(),
                ..AppConfig::default()
            },
            r#"prefix rule "/tools/""#,
        ),
        (
            "/sw.js",
            AppConfig {
                shell_path: ShellPath::parse("/sw.js").unwrap(),
                ..AppConfig::default()
            },
            r#"exact rule "/sw.js""#,
        ),
        (
            "/app/",
            AppConfig {
                shell_path: ShellPath::parse("/app/").unwrap(),
                ..AppConfig::default()
            },
            // The fixture's glue is `app.js`: its prefix covers the hashed pair.
            r#"prefix rule "/app""#,
        ),
        (
            "/seed/index.html",
            AppConfig {
                sandbox: SandboxShell::Site,
                shell_path: ShellPath::parse("/seed/index.html").unwrap(),
                ..AppConfig::default()
            },
            r#"prefix rule "/seed/""#,
        ),
    ];
    for (path, app, rule) in cases {
        let tmp = production_pkg_copy();
        declare_runtime(tmp.path(), app.sandbox);
        let before = snapshot(tmp.path());
        let error = run(tmp.path(), tmp.path(), app).expect_err(path);
        let message = format!("{error:#}");
        assert!(
            message.contains(&format!(
                "shell_path {path:?} is on this bundle's service-worker bypass list ({rule})"
            )),
            "{path}: {message}"
        );
        assert_eq!(
            snapshot(tmp.path()),
            before,
            "{path}: the directory was touched"
        );
    }
    // The same `/` exact rule beside a shell elsewhere builds.
    let tmp = production_pkg_copy();
    let app = AppConfig {
        extra_bypass_exact: vec!["/".to_string()],
        shell_path: chat_shell(),
        ..AppConfig::default()
    };
    run(tmp.path(), tmp.path(), app).expect("a shell off the bypass list builds");
}

/// Once the wasm runtime is dead, a request only it could have answered gets
/// a 503 that names the cause and says what a reload will do, and a
/// navigation is answered with the boot shell. The behaviour is driven in Node
/// against the rendered file — `tests/sw/sw_runtime_stopped.test.mjs` says
/// what and why.
#[test]
fn the_rendered_worker_answers_for_a_stopped_runtime() {
    node_test("sw_runtime_stopped.test.mjs", "sw.js", "SW_JS");
}

/// A worker keeps its own runtime binary at install — only a WebAssembly
/// module, never a host's fallback page — and boots from it, so a worker the
/// browser restarts after a deploy has deleted that binary from the host
/// still starts — driven in Node against the rendered file,
/// `tests/sw/sw_runtime_kept.test.mjs`.
#[test]
fn the_rendered_worker_keeps_its_own_runtime() {
    node_test("sw_runtime_kept.test.mjs", "sw.js", "SW_JS");
}

/// What each sandbox mode's rendered worker does, driven in Node rather than
/// read as text: it checks the runtime was compiled as its mode before
/// `initialize()` and stops at stage `build` when it was not, hands
/// `initialize()` its export shell and no mode (the shell's root for a
/// workspace built with one, `null` otherwise), leaves `/seed/` to the
/// static host in a site and a workspace only, hands `initialize()` what the
/// bundle offers, and answers a bypassed request itself with the
/// cross-origin-isolation pair only in a workspace that compiles blocks — a
/// workspace that offers pages only, a site and a plain bundle leave it to
/// the network, so an exported site is not cross-origin isolated.
/// `tests/sw/sw_sandbox_mode.test.mjs`.
#[test]
fn the_rendered_worker_behaves_per_sandbox_mode() {
    let everything = SandboxOffer::Everything;
    let renderings: Vec<(&str, tempfile::TempDir)> = [
        ("SW_JS", SandboxShell::None, everything, false),
        ("SW_JS_SITE", SandboxShell::Site, everything, false),
        (
            "SW_JS_WORKSPACE",
            SandboxShell::Workspace,
            everything,
            false,
        ),
        (
            "SW_JS_PAGES",
            SandboxShell::Workspace,
            SandboxOffer::Pages,
            false,
        ),
        (
            "SW_JS_EXPORT_SHELL",
            SandboxShell::Workspace,
            everything,
            true,
        ),
    ]
    .into_iter()
    .map(|(variable, sandbox, offer, export_shell)| {
        let tmp = production_pkg_copy();
        let app = AppConfig {
            sandbox,
            offer,
            export_shell,
            ..AppConfig::default()
        };
        declare_runtime(tmp.path(), app.sandbox);
        run(tmp.path(), tmp.path(), app).expect("bundler ok");
        (variable, tmp)
    })
    .collect();
    let workers: Vec<(&str, PathBuf)> = renderings
        .iter()
        .map(|(variable, tmp)| (*variable, tmp.path().join("sw.js")))
        .collect();
    let env: Vec<(&str, &std::path::Path)> = workers
        .iter()
        .map(|(variable, path)| (*variable, path.as_path()))
        .collect();
    let tests = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/sw/sw_sandbox_mode.test.mjs");
    node(&["--test".as_ref(), tests.as_os_str()], &env);
}

/// The binary the worker keeps is the one its glue was built for: `sw.js`
/// names the hashed wasm the manifest lists, and the glue `sw.js` imports
/// names the same file. A worker that kept another binary than the one the
/// glue expects would keep nothing useful.
#[test]
fn the_worker_keeps_the_runtime_its_glue_loads() {
    let tmp = production_pkg_copy();
    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");
    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tmp.path().join("asset-manifest.json")).unwrap())
            .unwrap();
    let wasm = manifest["assets"]["app_bg.wasm"].as_str().unwrap();
    let glue = manifest["assets"]["app.js"].as_str().unwrap();

    assert_eq!(
        sw.matches(&format!("const RUNTIME_URL = '{wasm}';"))
            .count(),
        1,
        "sw.js = {sw}"
    );
    assert!(sw.contains(&format!("from '{glue}';")), "sw.js = {sw}");
    let glue_source = fs::read_to_string(tmp.path().join(glue.trim_start_matches('/'))).unwrap();
    assert!(
        glue_source.contains(&format!("'{}'", wasm.trim_start_matches('/'))),
        "the glue does not name {wasm}"
    );
}

/// The boot shell acts on a cause only when it is about this load, erases
/// local data only when a person presses the reset, never
/// restarts a boot that is merely slow, recovers automatically
/// once per failure, and does not mistake a probe the runtime died on for a
/// boot that worked — `tests/sw/loader_recovery.test.mjs`.
#[test]
fn the_rendered_loader_recovers_once_and_keeps_the_cause() {
    node_test("loader_recovery.test.mjs", "loader.js", "LOADER_JS");
}

/// In a browser that cannot run the worker, or a window that lets it store
/// nothing, the boot shell says in one sentence what to do about it, before it
/// has registered, replaced or erased anything —
/// `tests/sw/loader_preflight.test.mjs`.
#[test]
fn the_rendered_loader_says_what_a_browser_is_missing() {
    node_test("loader_preflight.test.mjs", "loader.js", "LOADER_JS");
}

/// Each shipped engine script answers the worker's `engine-probe` for one
/// engine, says which models it holds, and the engines together cover every
/// family once — `tests/sw/engine_probe.test.mjs`. It is handed the engines
/// from their one list ([`impresspress_bundle::assets::PAGE_ENGINES`]), as a
/// JSON file of the shipped scripts' paths on disk (they are not templates).
#[test]
fn the_engine_scripts_answer_the_probe_for_their_own_engine() {
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets");
    let scripts: Vec<PathBuf> = impresspress_bundle::assets::PAGE_ENGINES
        .iter()
        .map(|engine| assets.join(engine.path))
        .collect();
    let tmp = tempfile::tempdir().unwrap();
    let list = tmp.path().join("page-engines.json");
    fs::write(&list, serde_json::to_string(&scripts).unwrap()).unwrap();
    let test = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/sw/engine_probe.test.mjs");
    node(
        &["--test".as_ref(), test.as_os_str()],
        &[("PAGE_ENGINES_JSON", &list)],
    );
}

/// The boot shell loads exactly the page engines, and the worker hands the
/// runtime the same list in `initialize({ pageEngines })` — both rendered
/// from [`impresspress_bundle::assets::PAGE_ENGINES`], with no copy of the
/// names in either template.
#[test]
fn the_shell_and_the_worker_name_the_page_engines_from_their_one_list() {
    let tmp = production_pkg_copy_with_index();
    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");
    let engines: Vec<String> = impresspress_bundle::assets::page_engine_scripts().collect();
    assert!(!engines.is_empty());

    let index = fs::read_to_string(tmp.path().join("index.html")).unwrap();
    let tags: Vec<&str> = index
        .match_indices(r#"<script type="module" src=""#)
        .map(|(at, open)| {
            let rest = &index[at + open.len()..];
            &rest[..rest.find('"').unwrap()]
        })
        .collect();
    assert_eq!(tags, engines, "index.html = {index}");

    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    let declaration = format!(
        "const PAGE_ENGINES = {};",
        serde_json::to_string(&engines).unwrap()
    );
    assert_eq!(sw.matches(&declaration).count(), 1, "sw.js = {sw}");
    assert!(
        sw.contains("pageEngines: PAGE_ENGINES, offer: SANDBOX_OFFER })"),
        "sw.js = {sw}"
    );
    // …and the static host serves them: every one is an exact bypass rule.
    let rules = sw_initialize_rules(&sw);
    for engine in &engines {
        assert!(
            rules.exact.contains(engine),
            "{engine} is not bypassed: {rules:?}"
        );
    }
}

/// The word `initialize` is reserved: no stage of the worker is called so.
#[test]
fn the_stage_word_initialize_stays_reserved() {
    let tmp = rendered_shell(AppConfig::default());
    let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
    let stages: Vec<&str> = sw
        .lines()
        .filter(|line| line.starts_with("const STAGE_") && line.ends_with("';"))
        .collect();
    assert!(
        stages.contains(&"const STAGE_START = 'start';"),
        "{stages:?}"
    );
    assert!(
        stages.iter().all(|line| !line.contains("'initialize'")),
        "{stages:?}"
    );
}

/// The boot shell's erase and the worker's start speak of the same files:
/// `loader.js` names the database and the mark as `bridge.js` does.
#[test]
fn the_loader_erases_by_the_names_the_worker_starts_from() {
    let bridge = include_str!("../../impresspress-browser/js/bridge.js");
    let tmp = rendered_shell(AppConfig::default());
    let loader = fs::read_to_string(tmp.path().join("loader.js")).unwrap();
    for (in_bridge, in_loader, name) in [
        ("DB_FILENAME", "DATABASE", "impresspress.db"),
        ("ERASE_MARK", "ERASE_MARK", "impresspress.erasing"),
    ] {
        assert!(bridge.contains(&format!("const {in_bridge} = '{name}';")));
        assert!(loader.contains(&format!("const {in_loader} = '{name}';")));
    }
}

// ---------------------------------------------------------------------------
// The boot shell's text, and what the bundler does NOT put in a bundle
// ---------------------------------------------------------------------------

/// [`production_pkg_copy`] with the shipped `index.html.tmpl` as well.
fn production_pkg_copy_with_index() -> tempfile::TempDir {
    let tmp = production_pkg_copy();
    let index_tmpl = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/index.html.tmpl"
    ));
    fs::write(tmp.path().join("index.html.tmpl"), index_tmpl).unwrap();
    tmp
}

const NOTICE: &str =
    r#"<p>This is a build sandbox. Read <a href="/llms.txt">/llms.txt</a> first.</p>"#;

/// An app's boot notice is in the HTML the static host serves — readable by
/// a client that never runs `loader.js` — once, under the title and beside
/// the status line `loader.js` writes to.
#[test]
fn the_boot_shell_carries_an_apps_boot_notice() {
    let tmp = production_pkg_copy_with_index();
    let app = AppConfig {
        app_title: Some("Sandbox".to_string()),
        boot_notice_html: Some(NOTICE.to_string()),
        ..AppConfig::default()
    };
    run(tmp.path(), tmp.path(), app).expect("bundler ok");
    let index = fs::read_to_string(tmp.path().join("index.html")).unwrap();
    assert_eq!(index.matches(NOTICE).count(), 1, "{index}");
    // What #117's loader needs is still there, after the notice.
    let title = index.find("</h1>").expect("the heading");
    let status = index
        .find(r#"<p id="status">Loading...</p>"#)
        .expect("status line");
    let notice = index.find(NOTICE).unwrap();
    assert!(title < notice && notice < status, "{index}");
    assert!(index.contains(r#"<script src="/loader.js"></script>"#));
}

/// What an app says about itself comes after everything a waiting visitor
/// reads, in the same card, so a page that says why the app cannot start
/// replaces it as well. It is in the HTML and needs no script.
#[test]
fn the_boot_shell_ends_with_what_an_app_says_about_itself() {
    let tmp = production_pkg_copy_with_index();
    let app = AppConfig {
        boot_about_html: Some(NOTICE.to_string()),
        ..AppConfig::default()
    };
    run(tmp.path(), tmp.path(), app).expect("bundler ok");
    let index = fs::read_to_string(tmp.path().join("index.html")).unwrap();
    let end = format!("</noscript>{NOTICE}\n    </div>\n    <script");
    assert_eq!(index.matches(&end).count(), 1, "{index}");
    assert_eq!(index.matches(NOTICE).count(), 1, "{index}");
}

/// The template is generic: an app with no notice gets nothing between its
/// heading and its status line, and a `<noscript>` line built from its own
/// title — and not a word about a sandbox, an `llms.txt` or `/b/dev`.
#[test]
fn a_plain_boot_shell_has_no_notice_and_no_sandbox_wording() {
    let tmp = production_pkg_copy_with_index();
    let app = AppConfig {
        app_title: Some("My Shop".to_string()),
        ..AppConfig::default()
    };
    run(tmp.path(), tmp.path(), app).expect("bundler ok");
    let index = fs::read_to_string(tmp.path().join("index.html")).unwrap();
    let after_heading = &index[index.find("</h1>").expect("the heading") + "</h1>".len()..];
    let before_status = &after_heading[..after_heading
        .find(r#"<p id="status">"#)
        .expect("status line")];
    assert_eq!(before_status.trim(), "", "{index}");
    assert!(
        index.contains(
            "<noscript><p><span data-app-title>My Shop</span> runs in your browser and needs JavaScript to start.</p></noscript>"
        ),
        "{index}"
    );
    assert!(index.contains("</noscript>\n    </div>"), "{index}");
    let lower = index.to_lowercase();
    for word in ["sandbox", "llms.txt", "/b/dev", "impresspress.org"] {
        assert!(
            !lower.contains(word),
            "the generic shell says {word:?}: {index}"
        );
    }
}

/// Every place the shell shows the app's title is one a consumer can find by
/// exact text — `<title>`, and the wrapper around each of the two in the
/// body — and the title is text there, never markup.
#[test]
fn the_boot_shell_shows_the_title_only_where_it_can_be_found_again() {
    let tmp = production_pkg_copy_with_index();
    let app = AppConfig {
        app_title: Some("Kiln & <Co>".to_string()),
        ..AppConfig::default()
    };
    run(tmp.path(), tmp.path(), app).expect("bundler ok");
    let index = fs::read_to_string(tmp.path().join("index.html")).unwrap();
    let escaped = "Kiln &amp; &lt;Co&gt;";
    assert!(
        index.contains(&format!("<title>{escaped}</title>")),
        "{index}"
    );
    let wrapped = format!("{APP_TITLE_OPEN}{escaped}{APP_TITLE_CLOSE}");
    assert_eq!(index.matches(&wrapped).count(), 2, "{index}");
    // …and nowhere else: three occurrences, all accounted for.
    assert_eq!(index.matches(escaped).count(), 3, "{index}");
    assert!(!index.contains("Kiln & <Co>"), "{index}");
}

/// `loader.js` names the app to a PERSON only by what the page shows
/// (`appTitle()`); the name it was built with appears in console lines and
/// nowhere else. A baked name in visible text would survive a copy of the
/// shell that retitles `index.html` — the development sandbox's export of
/// its export shell — and go on telling the copied site's visitors the name
/// the shell was built with.
#[test]
fn the_loader_bakes_the_app_name_into_console_lines_only() {
    let tmp = production_pkg_copy();
    let app = AppConfig {
        app_name: Some(AppName::parse("zq-build-name").unwrap()),
        ..AppConfig::default()
    };
    run(tmp.path(), tmp.path(), app).expect("bundler ok");
    let loader = fs::read_to_string(tmp.path().join("loader.js")).unwrap();
    let naming: Vec<&str> = loader
        .lines()
        .filter(|line| line.contains("zq-build-name"))
        .collect();
    assert!(!naming.is_empty(), "the console prefix is still rendered");
    for line in naming {
        assert!(
            line.trim_start().starts_with("console."),
            "loader.js shows the build's name outside a console line: {line}"
        );
    }
    assert!(loader.contains("document.querySelector('[data-app-title]')"));
}

/// `/llms.txt` is not the bundler's: no bundle — in any sandbox mode, with a
/// boot notice or without — carries the file, lists it in the shell, or keeps
/// the path from the runtime. A deployment that wants a static one overlays it
/// (the dev sandbox does); the runtime must still be the one asked once the
/// worker controls the page, or a site's own `llms.txt` would be shadowed.
#[test]
fn no_bundle_emits_lists_or_bypasses_llms_txt() {
    for sandbox in SANDBOX_MODES {
        let tmp = production_pkg_copy_with_index();
        let app = AppConfig {
            sandbox,
            boot_notice_html: (sandbox == SandboxShell::Workspace).then(|| NOTICE.to_string()),
            ..AppConfig::default()
        };
        let rules = BypassRules::for_bundle("/app", &app);
        declare_runtime(tmp.path(), app.sandbox);
        run(tmp.path(), tmp.path(), app).expect("bundler ok");

        assert!(!tmp.path().join("llms.txt").exists(), "{sandbox:?}");
        let manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(tmp.path().join("asset-manifest.json")).unwrap(),
        )
        .unwrap();
        let files = manifest["files"].as_array().expect("files");
        assert!(
            !files.iter().any(|f| f.as_str() == Some("llms.txt")),
            "{sandbox:?}: {files:?}"
        );
        let sw = fs::read_to_string(tmp.path().join("sw.js")).unwrap();
        assert!(!bypasses(&sw, "/llms.txt"), "{sandbox:?}");
        assert!(!rules.exact.iter().any(|p| p == "/llms.txt"), "{rules:?}");
        assert!(
            !rules
                .prefixes
                .iter()
                .any(|p| "/llms.txt".starts_with(p.as_str())),
            "{rules:?}"
        );
    }
}

fn copy_dir(src: &std::path::Path, dst: &std::path::Path) {
    for entry in fs::read_dir(src).unwrap() {
        let e = entry.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            fs::create_dir_all(&to).unwrap();
            copy_dir(&e.path(), &to);
        } else {
            fs::copy(e.path(), to).unwrap();
        }
    }
}

/// The boot page says how much a first visit downloads: the runtime of this
/// build and the database engine as a host sends them, compressed.
#[test]
fn the_boot_shell_says_how_much_a_first_visit_downloads() {
    let tmp = production_pkg_copy_with_index();
    let wasm = fs::read_dir(tmp.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with("_bg.wasm"))
        .expect("the runtime");
    // One more custom section, `x`, of 9 MB: 2.9 MB of it noise, the rest zeros,
    // which compress to nearly nothing. The engine is 0.3 MB more.
    let mut section = vec![0; 9_000_000];
    section[..2].copy_from_slice(&[1, b'x']);
    let mut noise = 1_u64;
    for byte in &mut section[2..2_900_000] {
        noise = noise
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        *byte = (noise >> 56) as u8;
    }
    let mut bytes = fs::read(&wasm).unwrap();
    // Section 0, and 9,000,000 in LEB128.
    bytes.extend([0, 0xc0, 0xa8, 0xa5, 0x04]);
    bytes.extend(section);
    fs::write(&wasm, bytes).unwrap();
    run(tmp.path(), tmp.path(), AppConfig::default()).expect("bundler ok");
    let loader = fs::read_to_string(tmp.path().join("loader.js")).unwrap();
    assert!(loader.contains("about 4 MB the first time"));
}
