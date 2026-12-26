use std::fs;

use impresspress::cli::flows::sealed_native;
use tempfile::tempdir;

#[tokio::test]
async fn build_in_empty_dir_succeeds_with_no_work() {
    let tmp = tempdir().unwrap();
    sealed_native::build(tmp.path(), false).await.unwrap();
}

/// `build` is for the machine it runs on: it makes no storage folder and does
/// not read the server's settings, also when the project has pages.
#[tokio::test]
async fn build_reads_no_settings_and_makes_no_storage_folder() {
    let tmp = tempdir().unwrap();
    fs::create_dir(tmp.path().join("public")).unwrap();
    fs::write(tmp.path().join("public/index.html"), "home").unwrap();
    fs::write(tmp.path().join(".env"), "not a setting\n").unwrap();

    sealed_native::build(tmp.path(), false).await.unwrap();

    assert!(!tmp.path().join("data").exists());
}

/// A present-but-malformed `impresspress.toml` is refused, not treated as
/// "no config" (which would skip the operator's overlays without a word).
#[tokio::test]
async fn build_refuses_malformed_impresspress_toml() {
    let tmp = tempdir().unwrap();
    fs::write(tmp.path().join("impresspress.toml"), "[app\n").unwrap();

    let err = sealed_native::build(tmp.path(), false)
        .await
        .expect_err("a malformed impresspress.toml must fail the build");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("parse") && msg.contains("impresspress.toml"),
        "{msg}"
    );
}
