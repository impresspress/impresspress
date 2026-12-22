//! What the providers and models pages' controls answer: each request goes
//! through [`LlmBlock`]'s own route table, with the headers and body htmx
//! sends, and the assertions are on what the operator then sees (the toast,
//! the re-rendered page, a refusal's message).

use std::sync::Arc;

use wafer_core::clients::llm::ModelInfo;
use wafer_run::{
    streams::output::TerminalNotResponse, Block, ErrorCode, InputStream, MetaGet, WaferError,
};

use super::{
    routes::test_support::{
        admin_msg, form_request, json_request, RecordingProviderAdmin, StubLlmServiceBlock,
    },
    LlmBlock, EXAMPLE_KEY_VAR,
};
use crate::test_support::TestContext;

const PROVIDERS: &str = "/b/llm/api/providers";

/// A page-body answer: its markup and its `HX-*` headers.
struct Swap {
    html: String,
    trigger: serde_json::Value,
    retarget: Option<String>,
}

impl Swap {
    fn toast(&self) -> (&str, &str) {
        let toast = &self.trigger["showToast"];
        (
            toast["message"].as_str().unwrap_or_default(),
            toast["type"].as_str().unwrap_or_default(),
        )
    }

    fn closed_modal(&self) -> Option<&str> {
        self.trigger["closeModal"]["id"].as_str()
    }
}

fn recording_block() -> LlmBlock {
    LlmBlock::new(Arc::new(RecordingProviderAdmin::default()))
}

/// One htmx request to `block`, with `form` as its urlencoded body.
async fn htmx(
    block: &LlmBlock,
    ctx: &TestContext,
    action: &str,
    path: &str,
    form: &str,
) -> Result<Swap, WaferError> {
    let mut msg = form_request(admin_msg(action, path));
    msg.set_meta("http.header.hx-request", "true");
    let out = block
        .handle(ctx, msg, InputStream::from_bytes(form.as_bytes().to_vec()))
        .await;
    match out.collect_buffered().await {
        Ok(buf) => {
            let header = |name: &str| {
                MetaGet::get(&buf.meta, &format!("resp.header.{name}")).map(str::to_string)
            };
            Ok(Swap {
                trigger: header("HX-Trigger")
                    .map(|h| serde_json::from_str(&h).expect("HX-Trigger is JSON"))
                    .unwrap_or_default(),
                retarget: header("HX-Retarget"),
                html: String::from_utf8(buf.body).expect("utf-8"),
            })
        }
        Err(TerminalNotResponse::Error(e)) => Err(e),
        Err(other) => panic!("expected a response, got {other:?}"),
    }
}

fn form(name: &str, endpoint: &str, key_var: &str, models: &str, enabled: bool) -> String {
    let encode = crate::util::urlencode;
    format!(
        "name={name}&protocol=open_ai_compatible&endpoint={}&key_var={key_var}\
         &max_tokens_field=&models={}{}",
        encode(endpoint),
        encode(models),
        if enabled { "&enabled=true" } else { "" }
    )
}

/// Create a provider as an API caller does, and return its row id.
async fn seed(block: &LlmBlock, ctx: &TestContext, endpoint: &str, models: &[&str]) -> String {
    let out = block
        .handle(
            ctx,
            json_request(admin_msg("create", PROVIDERS)),
            InputStream::from_bytes(
                serde_json::to_vec(&serde_json::json!({
                    "name": "openai-eu",
                    "protocol": "open_ai_compatible",
                    "endpoint": endpoint,
                    "models": models,
                }))
                .expect("encode"),
            ),
        )
        .await;
    crate::test_support::output_json(out).await["id"]
        .as_str()
        .expect("created id")
        .to_string()
}

const ENDPOINT: &str = "https://api.openai.com/v1";

/// Adding, saving, disabling, enabling and deleting each re-render the page
/// and say which of them happened.
#[tokio::test]
async fn every_provider_write_is_confirmed_on_the_re_rendered_page() {
    let ctx = TestContext::with_llm().await;
    let block = recording_block();

    let added = htmx(
        &block,
        &ctx,
        "create",
        PROVIDERS,
        &form("openai-eu", ENDPOINT, "", "gpt-4o", true),
    )
    .await
    .expect("add");
    assert_eq!(added.toast(), ("Provider \"openai-eu\" added", "success"));
    assert_eq!(added.closed_modal(), Some("add-provider"));
    assert!(added.html.contains("openai-eu"), "{}", added.html);
    assert!(added.html.contains("OpenAI-compatible · gpt-4o"));

    let id = {
        let from = added.html.find("id=\"edit-provider-").expect("edit modal") + 18;
        added.html[from..]
            .split('"')
            .next()
            .expect("id")
            .to_string()
    };
    let path = format!("{PROVIDERS}/{id}");
    for (enabled, models, done) in [
        (true, "gpt-4o, o3", "saved"),
        (false, "gpt-4o, o3", "disabled"),
        (true, "gpt-4o, o3", "enabled"),
    ] {
        let saved = htmx(
            &block,
            &ctx,
            "update",
            &path,
            &form("openai-eu", ENDPOINT, "", models, enabled),
        )
        .await
        .expect(done);
        assert_eq!(
            saved.toast(),
            (format!("Provider \"openai-eu\" {done}").as_str(), "success")
        );
        assert_eq!(
            saved.closed_modal(),
            Some(format!("edit-provider-{id}").as_str())
        );
        assert!(saved.html.contains("gpt-4o, o3"), "{}", saved.html);
    }

    let deleted = htmx(&block, &ctx, "delete", &path, "")
        .await
        .expect("delete");
    assert_eq!(deleted.toast(), ("Provider deleted", "success"));
    assert!(!deleted.html.contains("openai-eu"), "{}", deleted.html);
}

/// A key variable the block may not read comes back as the submitted form,
/// typed values kept, with the rule under the field.
#[tokio::test]
async fn a_refused_key_variable_is_an_error_at_its_field() {
    let mut ctx = TestContext::with_llm().await;
    ctx.refuse_config_reads_of(
        "OPENAI_KEY",
        WaferError::new(ErrorCode::PermissionDenied, "WRAP: no grant"),
    );
    let block = recording_block();
    let id = seed(&block, &ctx, ENDPOINT, &[]).await;

    for (action, path, prefix) in [
        ("create", PROVIDERS.to_string(), "new".to_string()),
        ("update", format!("{PROVIDERS}/{id}"), format!("edit-{id}")),
    ] {
        let refused = htmx(
            &block,
            &ctx,
            action,
            &path,
            &form("typed-name", ENDPOINT, "OPENAI_KEY", "", true),
        )
        .await
        .expect("a form to swap in");
        assert_eq!(refused.retarget, Some(format!("#{prefix}-form")));
        let html = &refused.html;
        assert!(
            html.contains(&format!("id=\"{prefix}-key-var-error\"")),
            "{html}"
        );
        assert!(
            html.contains(
                "OPENAI_KEY is not a variable the chat may read. Use one whose name starts with \
                 IMPRESSPRESS__LLM__"
            ),
            "{html}"
        );
        assert!(html.contains("aria-invalid=\"true\""), "{html}");
        assert!(html.contains("value=\"typed-name\""), "{html}");
        assert!(!html.contains("WRAP"), "{html}");
    }
}

/// A saved provider whose key variable has no value is flagged at the save,
/// and on the page with a link to where the variable is set. Once it has a
/// value and the provider is saved again, both are gone.
#[tokio::test]
async fn a_key_variable_without_a_value_is_flagged_at_save() {
    let mut ctx = TestContext::with_llm().await;
    let block = recording_block();
    let id = seed(&block, &ctx, ENDPOINT, &[]).await;
    let path = format!("{PROVIDERS}/{id}");
    let body = form("openai-eu", ENDPOINT, EXAMPLE_KEY_VAR, "", true);
    let link = format!("/b/admin/settings/variables?search={EXAMPLE_KEY_VAR}");

    let keyless = htmx(&block, &ctx, "update", &path, &body)
        .await
        .expect("save");
    assert_eq!(
        keyless.toast(),
        (
            format!("Provider \"openai-eu\" saved, but {EXAMPLE_KEY_VAR} has no value").as_str(),
            "warning"
        )
    );
    assert!(keyless.html.contains(&link), "{}", keyless.html);

    ctx.set_config(EXAMPLE_KEY_VAR, "sk-test");
    let keyed = htmx(&block, &ctx, "update", &path, &body)
        .await
        .expect("save");
    assert_eq!(keyed.toast(), ("Provider \"openai-eu\" saved", "success"));
    assert!(!keyed.html.contains(&link), "{}", keyed.html);
}

/// A model of a configured provider has no Load or Unload on the page, and
/// both routes refuse it as unsupported. The service is not asked: here it
/// would have answered both with a success.
#[tokio::test]
async fn a_remote_model_can_be_neither_loaded_nor_unloaded() {
    let mut ctx = TestContext::with_llm().await;
    ctx.register_block(
        "wafer-run/llm",
        Arc::new(StubLlmServiceBlock {
            models: vec![ModelInfo::new("openai-eu", "org/gpt-4o", "gpt-4o")],
            ..Default::default()
        }),
    );
    let block = recording_block();
    seed(&block, &ctx, ENDPOINT, &["org/gpt-4o"]).await;

    let page = htmx(&block, &ctx, "retrieve", "/b/llm/models", "")
        .await
        .expect("models page");
    assert!(
        page.html
            .contains("/b/llm/api/models/openai-eu/org%2Fgpt-4o/status"),
        "{}",
        page.html
    );
    // The phone card's line under the title: the provider, and no dash run
    // into it for the capabilities the provider does not publish.
    assert!(
        page.html.contains(r#"llm-table__meta">openai-eu</div>"#),
        "{}",
        page.html
    );
    assert!(!page.html.contains("/load\""), "{}", page.html);
    assert!(!page.html.contains("/unload\""), "{}", page.html);

    for op in ["load", "unload"] {
        let path = format!("/b/llm/api/models/openai-eu/org%2Fgpt-4o/{op}");
        let Err(refused) = htmx(&block, &ctx, "create", &path, "").await else {
            panic!("{op} of a remote model was not refused");
        };
        assert_eq!(refused.code, ErrorCode::Unimplemented, "{op}: {refused:?}");
        assert!(refused.message.contains("openai-eu"), "{}", refused.message);
    }
}

/// Loading and unloading a local model answer its status cell and say so.
#[tokio::test]
async fn loading_and_unloading_a_local_model_are_confirmed() {
    let mut ctx = TestContext::with_llm().await;
    ctx.register_block(
        "wafer-run/llm",
        Arc::new(StubLlmServiceBlock {
            models: vec![ModelInfo::new("local", "org/llama", "Llama")],
            ..Default::default()
        }),
    );
    let block = recording_block();
    let page = htmx(&block, &ctx, "retrieve", "/b/llm/models", "")
        .await
        .expect("models page")
        .html;
    for op in ["load", "unload"] {
        let path = format!("/b/llm/api/models/local/org%2Fllama/{op}");
        assert!(page.contains(&format!("hx-post=\"{path}\"")), "{page}");
        let done = htmx(&block, &ctx, "create", &path, "").await.expect(op);
        assert_eq!(
            done.toast(),
            (format!("Model \"org/llama\" {op}ed").as_str(), "success")
        );
        assert_eq!(
            done.html,
            r#"<span class="badge badge-success">Ready</span>"#
        );
    }
}

/// A local backend that lacks the operation is a refusal that says so, on
/// both routes: a page's load is not answered before its stream has ended.
#[tokio::test]
async fn an_operation_the_backend_lacks_is_not_a_server_error() {
    let mut ctx = TestContext::with_llm().await;
    ctx.register_block(
        "wafer-run/llm",
        Arc::new(StubLlmServiceBlock {
            error: Some((ErrorCode::Unimplemented, "not supported".into())),
            ..Default::default()
        }),
    );
    let block = recording_block();
    for op in ["load", "unload"] {
        let path = format!("/b/llm/api/models/local/llama/{op}");
        let Err(refused) = htmx(&block, &ctx, "create", &path, "").await else {
            panic!("{op} was not refused");
        };
        assert_eq!(refused.code, ErrorCode::Unimplemented, "{op}: {refused:?}");
        assert!(
            refused.message.contains("does not support"),
            "{}",
            refused.message
        );
    }
}

/// Discover against the real provider router and a listening HTTP server.
#[cfg(feature = "llm")]
mod discovery {
    use std::sync::Mutex;

    use super::*;
    use crate::blocks::llm::providers::ProviderLlmService;

    type Answer = Arc<Mutex<(&'static str, &'static str)>>;

    /// A server answering every request with the current `(status, body)`.
    async fn provider(answer: Answer) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("localhost:0")
            .await
            .expect("bind a loopback port");
        let port = listener.local_addr().expect("address").port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.ends_with(b"\r\n\r\n") {
                    match sock.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let (status, body) = *answer.lock().expect("answer");
                let _ = sock
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            }
        });
        format!("http://localhost:{port}/v1")
    }

    fn real_block() -> LlmBlock {
        LlmBlock::new(Arc::new(ProviderLlmService::try_new().expect("client")))
    }

    /// The provider is asked although it already has models, its answer
    /// replaces them, and the toast says what was found.
    #[tokio::test]
    async fn discover_always_asks_and_reports_what_it_found() {
        let ctx = TestContext::with_llm().await;
        let block = real_block();
        let answer: Answer = Arc::new(Mutex::new((
            "200 OK",
            r#"{"data":[{"id":"a"},{"id":"b"},{"id":"c"}]}"#,
        )));
        let endpoint = provider(answer.clone()).await;
        let id = seed(&block, &ctx, &endpoint, &["hand-typed"]).await;
        let path = format!("{PROVIDERS}/{id}/discover-models");

        for (body, message, tone, listed) in [
            (None, "openai-eu: 3 models found", "success", "a, b, c"),
            (
                None,
                "openai-eu: 3 models found, no change",
                "success",
                "a, b, c",
            ),
            (
                Some(r#"{"data":[{"id":"only"}]}"#),
                "openai-eu: 1 model found",
                "success",
                "only",
            ),
            (
                Some(r#"{"data":[]}"#),
                "openai-eu: no models found",
                "warning",
                "None yet",
            ),
        ] {
            if let Some(body) = body {
                *answer.lock().expect("answer") = ("200 OK", body);
            }
            let found = htmx(&block, &ctx, "create", &path, "")
                .await
                .expect("discover");
            assert_eq!(found.toast(), (message, tone));
            assert!(found.html.contains(listed), "{}", found.html);
            assert!(!found.html.contains("hand-typed"), "{}", found.html);
        }
    }

    /// Each way a provider can fail to answer names itself, is not a 500, and
    /// leaves the stored models alone.
    #[tokio::test]
    async fn a_failed_discovery_names_the_cause() {
        let ctx = TestContext::with_llm().await;
        let block = real_block();
        let answer: Answer = Arc::new(Mutex::new(("200 OK", "")));
        let endpoint = provider(answer.clone()).await;
        let id = seed(&block, &ctx, &endpoint, &["kept"]).await;
        let path = format!("{PROVIDERS}/{id}/discover-models");

        for (status, body, code, message) in [
            (
                "500 Internal Server Error",
                "boom",
                ErrorCode::Unavailable,
                "answered 500",
            ),
            (
                "401 Unauthorized",
                "{}",
                ErrorCode::InvalidArgument,
                "did not authorise",
            ),
            (
                "404 Not Found",
                "",
                ErrorCode::InvalidArgument,
                "answered 404",
            ),
            (
                "200 OK",
                r#"{"message":"hello"}"#,
                ErrorCode::InvalidArgument,
                "did not answer with a model list",
            ),
        ] {
            *answer.lock().expect("answer") = (status, body);
            let Err(e) = htmx(&block, &ctx, "create", &path, "").await else {
                panic!("{status} was reported as a success");
            };
            assert_eq!(e.code, code, "{e:?}");
            assert!(e.message.contains(message), "{}", e.message);
            assert!(e.message.contains(&endpoint), "{}", e.message);
            assert!(!e.message.contains("boom"), "{}", e.message);
        }

        // A port nothing listens on: bound, then let go.
        let closed = {
            let listener = tokio::net::TcpListener::bind("localhost:0")
                .await
                .expect("bind");
            listener.local_addr().expect("address").port()
        };
        let form = form(
            "openai-eu",
            &format!("http://localhost:{closed}/v1"),
            "",
            "kept",
            true,
        );
        htmx(&block, &ctx, "update", &format!("{PROVIDERS}/{id}"), &form)
            .await
            .expect("repoint");
        let Err(e) = htmx(&block, &ctx, "create", &path, "").await else {
            panic!("a closed port was reported as a success");
        };
        assert_eq!(e.code, ErrorCode::Unavailable, "{e:?}");
        assert!(
            e.message
                .starts_with(&format!("Could not reach http://localhost:{closed}/v1")),
            "{}",
            e.message
        );

        let page = htmx(&block, &ctx, "retrieve", "/b/llm/providers", "")
            .await
            .expect("page");
        assert!(page.html.contains("kept"), "{}", page.html);
    }
}
