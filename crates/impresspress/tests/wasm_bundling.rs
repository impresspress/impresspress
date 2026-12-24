//! Verifies the bundled impresspress-web wasm is non-empty and starts with
//! the wasm magic bytes (0x00 0x61 0x73 0x6D — "\0asm").

#[test]
fn bundled_wasm_is_present_and_valid() {
    let bytes = impresspress::IMPRESSPRESS_WEB_WASM;
    assert!(!bytes.is_empty(), "bundled wasm must be non-empty");
    assert_eq!(
        &bytes[0..4],
        &[0x00, 0x61, 0x73, 0x6D],
        "bundled bytes must start with wasm magic"
    );
}

/// The baked wasm is the real `crates/impresspress-web/pkg` build — in CI the
/// `build-wasm` artifact, through wasm-bindgen and `wasm-opt -Oz` — and it
/// declares its sandbox mode where the bundler reads it: one
/// `impresspress.sandbox_mode` custom section, written by
/// `impresspress-browser` under the name `impresspress-bundle` spells
/// separately. A runtime built with no sandbox feature is `none`. This is
/// what holds the two spellings of the section's name together, and the
/// section to surviving the release pipeline: if either drifts, every
/// `impresspress build --target web` refuses its runtime, and this says why.
#[test]
fn bundled_wasm_declares_no_sandbox() {
    assert_eq!(
        impresspress_bundle::bundle::sandbox_mode::compiled_sandbox_mode(
            impresspress::IMPRESSPRESS_WEB_WASM
        ),
        Ok(impresspress_bundle::bundle::SandboxShell::None)
    );
}

/// The baked wasm is WebAssembly 2.0 and nothing newer: what every browser in
/// "Browser requirements" (`docs/dev-sandbox.md`) can compile. rustc writes no
/// more than that; `wasm-opt` writes whatever its switches in
/// `crates/impresspress-web/Cargo.toml` allow. If this fails, one of the two
/// has begun to use something newer, and the browsers without it no longer
/// start any app this CLI bundles.
#[test]
fn bundled_wasm_is_webassembly_2() {
    if let Err(newer) = wasmparser::Validator::new_with_features(wasmparser::WasmFeatures::WASM2)
        .validate_all(impresspress::IMPRESSPRESS_WEB_WASM)
    {
        panic!("the bundled wasm is not WebAssembly 2.0: {newer}");
    }
}

/// Every runtime that wasm-pack builds is optimised with the switches of
/// `crates/impresspress-web/Cargo.toml`, which says why these. A manifest
/// cannot take them from another one, so each has the list.
#[test]
fn every_runtime_is_optimised_with_the_same_switches() {
    let switches = |manifest: &str| {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let text = std::fs::read_to_string(format!("{root}/{manifest}")).expect(manifest);
        let manifest: toml::Table = text.parse().expect(manifest);
        manifest["package"]["metadata"]["wasm-pack"]["profile"]["release"]["wasm-opt"].clone()
    };
    let web = switches("crates/impresspress-web/Cargo.toml");
    for other in [
        "crates/impresspress-browser/Cargo.toml",
        "examples/minimal-browser/Cargo.toml",
    ] {
        assert_eq!(switches(other), web, "{other}");
    }
}
