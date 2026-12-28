//! `impresspress serve --port` for an embedded native app, whose own binary
//! chooses its address: the flag is refused. `native_first_start.rs` has the
//! server that honors it.

use impresspress::cli::flows::embed_native;

#[tokio::test]
async fn embed_native_refuses_the_port_flag() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let err = embed_native::serve(tmp.path(), false, Some(9123))
        .await
        .expect_err("an embedded native app accepted --port");
    let shown = format!("{err:#}");
    assert!(shown.contains("--port 9123"), "{shown}");
    assert!(shown.contains("IMPRESSPRESS_LISTEN"), "{shown}");
}
