//! Admin SSR pages for the `impresspress/llm` feature block.
//!
//! Two admin-only pages, both wired into `LlmBlock::handle`:
//!
//! - `GET /b/llm/providers` — provider CRUD table with an "Add provider"
//!   form. Reads rows directly from `impresspress__llm__providers` via
//!   `db::list` + `row_to_config` for a flash-free first paint.
//! - `GET /b/llm/models` — aggregated models across every registered
//!   backend. Renders an empty table shell that fills in each row's
//!   status asynchronously via `hx-get` + `hx-trigger="load"` so a slow
//!   provider never blocks the first paint.
//!
//! Both handlers enforce admin access in addition to the dispatcher-level
//! guard — defence in depth for the case where a caller reaches this
//! function directly (tests, future router changes).

use maud::{html, Markup};
use wafer_core::clients::llm::ModelInfo;
use wafer_run::{context::Context, Message, OutputStream, WaferError};

use super::{
    provider_admin::ProviderAdmin,
    providers::config::{ProviderConfig, ProviderProtocol},
    schema::{row_to_config, TABLE as PROVIDERS_TABLE},
    LlmBlock, EXAMPLE_KEY_VAR,
};
use crate::{
    db_read::{self, Bound},
    llm_wire::openai::MaxTokensField,
    ui::{
        self,
        components::{self, Action, ActionTarget},
        icons,
    },
};

// ---------------------------------------------------------------------------
// Providers page
// ---------------------------------------------------------------------------

/// `GET /b/llm/providers` — admin-only provider CRUD page.
///
/// Fetches rows directly from the block's own collection (Option A: avoids a
/// flash-of-empty during first paint).
///
/// The page renders the create form and the per-row actions only when the
/// runtime can actually manage providers. A runtime built without the `llm`
/// cargo feature holds a `NoopProviderAdmin`, and its CRUD handlers answer
/// `501 Unimplemented` — but htmx does not swap on a non-2xx, so the
/// administrator clicked and nothing visible happened at all. Before the
/// handlers started refusing, the same click lied with a success. Neither is
/// right: the page reads the same predicate the handlers do
/// (`ProviderAdmin::manages_providers`) and says so instead of offering
/// controls that cannot work.
pub(super) async fn providers_page(
    block: &LlmBlock,
    ctx: &dyn Context,
    msg: &Message,
) -> OutputStream {
    // Admin gate enforced centrally from the declared `AuthLevel::Admin` on
    // `GET /b/llm/providers` (no per-handler `is_admin` re-check).
    match providers_document(block, ctx, msg).await {
        Ok(page) => ui::html_response(page),
        Err(e) => {
            super::pages::error_page(
                ctx,
                msg,
                super::pages::Section::Providers,
                "Providers",
                e,
                "llm providers page: read failed",
            )
            .await
        }
    }
}

/// What a write submitted from the providers page says once it has landed.
pub(super) struct AfterWrite<'a> {
    done: &'a str,
    toast: &'static str,
    /// The provider a create or an update saved.
    saved: Option<&'a str>,
    /// The modal the write was submitted from.
    modal: Option<&'a str>,
}

impl<'a> AfterWrite<'a> {
    /// A row control's write.
    pub(super) fn done(done: &'a str) -> Self {
        Self {
            done,
            toast: "success",
            saved: None,
            modal: None,
        }
    }

    /// A row control's write with a result the operator should look at.
    pub(super) fn warning(done: &'a str) -> Self {
        Self {
            toast: "warning",
            ..Self::done(done)
        }
    }

    /// `provider` saved from the form in `modal`.
    pub(super) fn saved(done: &'a str, provider: &'a str, modal: &'a str) -> Self {
        Self {
            saved: Some(provider),
            modal: Some(modal),
            ..Self::done(done)
        }
    }
}

/// The answer to a write submitted from the providers page: the page's body
/// re-rendered for the control's `#content` target, a toast saying what was
/// done, and the form's modal closed. A saved provider whose key variable has
/// no value gets a warning toast; the re-rendered page carries the details
/// ([`keyless_providers_notice`]).
///
/// The write has landed, so a page that cannot be re-read is a notice saying
/// both, not an error status: htmx swaps only a 2xx.
pub(super) async fn providers_page_after_write(
    block: &LlmBlock,
    ctx: &dyn Context,
    msg: &Message,
    after: AfterWrite<'_>,
) -> OutputStream {
    let page = match providers_document(block, ctx, msg).await {
        Ok(page) => page,
        Err(e) => {
            let reason = crate::blocks::crud::db_error_notice(
                e,
                "llm providers page: re-read after a write failed",
            );
            return ui::swap_notice_response(&format!(
                "{}, but the providers could not be reloaded: {reason}. Reload the page to see \
                 them.",
                after.done
            ));
        }
    };
    let missing_key = after
        .saved
        .and_then(|name| missing_key_var(block.provider_admin.as_ref(), name));
    let (message, toast) = match missing_key {
        Some(var) => (format!("{}, but {var} has no value", after.done), "warning"),
        None => (after.done.to_string(), after.toast),
    };
    match after.modal {
        Some(modal) => ui::html_response_closing_modal(page, modal, &message, toast),
        None => ui::html_response_with_toast(page, &message, toast),
    }
}

/// The key variable that live provider `name` names but had no value when the
/// providers were last loaded, so the router holds no key for it.
fn missing_key_var(admin: &dyn ProviderAdmin, name: &str) -> Option<String> {
    admin
        .providers_snapshot()
        .into_iter()
        .find(|provider| provider.name == name && provider.api_key.is_none())
        .and_then(|provider| provider.key_var)
}

/// The providers page's markup (htmx-aware, as every shelled page is).
async fn providers_document(
    block: &LlmBlock,
    ctx: &dyn Context,
    msg: &Message,
) -> Result<Markup, WaferError> {
    // Load all provider rows (both enabled and disabled) — the admin UI
    // wants the full picture, not just the in-flight set.
    let configs: Vec<(String, ProviderConfig)> = db_read::list_bounded(
        ctx,
        PROVIDERS_TABLE,
        vec![],
        Bound::Curated("LLM providers are configured by an admin"),
    )
    .await?
    .into_iter()
    .filter_map(|rec| row_to_config(&rec).ok().map(|cfg| (rec.id, cfg)))
    .collect();
    let keyless: Vec<(&str, String)> = configs
        .iter()
        .filter_map(|(_, cfg)| {
            let var = missing_key_var(block.provider_admin.as_ref(), &cfg.name)?;
            Some((cfg.name.as_str(), var))
        })
        .collect();

    let manages = block.provider_admin.manages_providers();

    // The list is the page; the create and edit forms wait in modals, opened
    // from the topbar's Add provider and from each row's Edit.
    let content = html! {
        @if !manages {
            (cannot_manage_providers_notice())
        }
        @if !keyless.is_empty() {
            (keyless_providers_notice(&keyless))
        }
        (render_providers_table(&configs, manages))
        @if manages {
            (components::modal(ADD_PROVIDER_MODAL_ID, "Add provider", provider_form(ProviderForm::default())))
            @for (id, cfg) in &configs {
                (components::modal(
                    &edit_modal_id(id),
                    &format!("Edit {}", cfg.name),
                    provider_form(ProviderForm::edit(id, cfg)),
                ))
            }
        }
    };

    let shell = ui::Shell::admin(super::pages::Section::Providers.window_title(), "Providers")
        .trail(super::pages::llm_trail("Providers"))
        .subtitle(if manages {
            "OpenAI, Anthropic and OpenAI-compatible endpoints the chat can route to"
        } else {
            "Read-only on this deployment"
        });
    let shell = if manages {
        let (label, target, icon) = ADD_PROVIDER;
        shell.primary_action(components::HeaderAction::new(label, target).icon(icon()))
    } else {
        shell
    };
    ui::shell_document(
        ctx,
        msg,
        shell,
        ui::PageBody::from(content)
            .with_subnav(super::pages::sections(super::pages::Section::Providers)),
    )
    .await
}

/// The variables page, searched for `key`.
fn variable_href(key: &str) -> String {
    format!(
        "/b/admin/settings/variables?search={}",
        crate::util::urlencode(key)
    )
}

/// What the page says about providers whose key variable has no value: each
/// provider, its variable, and where to set it. Setting the variable is not
/// enough: a key is read when the providers are loaded, on a save or at boot.
fn keyless_providers_notice(keyless: &[(&str, String)]) -> Markup {
    components::callout(
        components::CalloutTone::Warning,
        "API key missing",
        html! {
            @for (name, var) in keyless {
                p {
                    strong { (components::breakable_id(name)) } " uses "
                    code { (components::breakable_id(var)) } ", which has no value. "
                    a href=(variable_href(var)) { "Set it in Settings › Variables" }
                    ", then save the provider again."
                }
            }
        },
        None,
    )
}

/// What the name of a variable this block owns starts with.
pub(super) fn key_var_prefix() -> String {
    format!(
        "{}__",
        crate::config_vars::screaming_block(LlmBlock::BLOCK_NAME)
    )
}

/// The Add provider modal's element id, which its triggers name in
/// `data-modal-target`.
pub(super) const ADD_PROVIDER_MODAL_ID: &str = "add-provider";

/// The Add provider trigger: the header's primary and the empty list's
/// secondary copy are drawn from this one label, target and icon.
const ADD_PROVIDER: (&str, ActionTarget<'static>, fn() -> Markup) = (
    "Add provider",
    ActionTarget::Modal(ADD_PROVIDER_MODAL_ID),
    icons::plus,
);

/// The element id of provider `id`'s edit modal.
pub(super) fn edit_modal_id(id: &str) -> String {
    format!("edit-provider-{id}")
}

/// The empty provider list's call to action: the header's Add provider
/// again, as a secondary — the header holds the page's one primary.
fn add_provider_button() -> Markup {
    let (label, target, icon) = ADD_PROVIDER;
    Action::secondary(label, target).icon(icon()).render()
}

/// What the page says instead of offering controls when the runtime holds a
/// handle that cannot manage providers.
///
/// It names the two things an administrator needs: that the rows below are a
/// read-only view, and where provider configuration lives on such a
/// deployment. A browser runtime configures its providers inside
/// `BrowserLlmService`, not through this block.
fn cannot_manage_providers_notice() -> Markup {
    components::callout(
        components::CalloutTone::Warning,
        "This deployment cannot manage providers",
        html! {
            p {
                "No provider backend is compiled into this runtime, so \
                 creating, editing, discovering and deleting providers are \
                 unavailable here — the API answers 501 for all four. Any \
                 rows below are stored configuration, shown read-only."
            }
            p {
                "A browser deployment configures its providers inside its own \
                 LLM service rather than through this page. A server \
                 deployment gets these controls by building with the `llm` \
                 feature."
            }
        },
        None,
    )
}

/// Which provider form to render, and what it holds. The default is the empty
/// create form.
#[derive(Clone, Copy, Default)]
pub(super) struct ProviderForm<'a> {
    /// The stored provider being edited; `None` creates one.
    pub(super) id: Option<&'a str>,
    /// What the fields are filled with.
    pub(super) cfg: Option<&'a ProviderConfig>,
    /// Why the key variable was refused.
    pub(super) key_var_error: Option<&'a str>,
}

impl<'a> ProviderForm<'a> {
    fn edit(id: &'a str, cfg: &'a ProviderConfig) -> Self {
        Self {
            id: Some(id),
            cfg: Some(cfg),
            key_var_error: None,
        }
    }

    /// What the form's element ids start with.
    fn prefix(&self) -> String {
        match self.id {
            None => "new".to_string(),
            Some(id) => format!("edit-{id}"),
        }
    }
}

/// `form` swapped over the form that was submitted: a refusal about one of
/// its fields, which htmx would not swap in from an error status.
pub(super) fn refused_provider_form(form: ProviderForm<'_>) -> OutputStream {
    crate::http::ResponseBuilder::new()
        .set_header("HX-Retarget", &format!("#{}-form", form.prefix()))
        .set_header("HX-Reswap", "outerHTML")
        .body(
            provider_form(form).into_string().into_bytes(),
            "text/html; charset=utf-8",
        )
}

/// The provider form, in the Add provider modal or in one provider's edit
/// modal.
///
/// A plain htmx form: it sends `application/x-www-form-urlencoded`, which
/// both `POST /b/llm/api/providers` and `PATCH /b/llm/api/providers/{id}`
/// parse. Nothing here reshapes the body in the browser — the `models` text
/// input and the `enabled` checkbox are coerced by
/// `routes::providers::parse_provider_body`, which is one description of the field
/// shapes for both routes instead of one per form.
///
/// Like every control on this page it needs htmx: there is no `action` or
/// `method`, so the submit is htmx's or it is nothing.
///
/// A save is answered with the page's body ([`providers_page_after_write`]).
/// A key variable the block may not read comes back as this form with the
/// reason under the field ([`refused_provider_form`]); any other refusal is a
/// toast (chrome.js), which an open modal shows inside itself.
fn provider_form(form: ProviderForm<'_>) -> Markup {
    let prefix = form.prefix();
    let cfg = form.cfg;
    let field = |name: &str| format!("{prefix}-{name}");
    // A new provider starts on `open_ai`, said with `selected` rather than
    // left to the browser's first-option default: the modal's Esc guard
    // compares every option with its `defaultSelected`, and an implicit
    // selection reads as a change nobody made.
    let protocol = cfg.map_or(ProviderProtocol::OpenAi, |c| c.protocol);
    let budget = cfg.and_then(|c| c.max_tokens_field);
    let models = cfg.map(|c| c.models.join(", ")).unwrap_or_default();
    let enabled = cfg.is_none_or(|c| c.enabled);
    let submit = if form.id.is_some() {
        "Save changes"
    } else {
        "Add provider"
    };
    let key_hint = field("key-var-hint");
    let key_error = field("key-var-error");
    let key_describedby = match form.key_var_error {
        Some(_) => format!("{key_hint} {key_error}"),
        None => key_hint.clone(),
    };
    let budget_hint = field("max-tokens-field-hint");
    let models_hint = field("models-hint");
    html! {
        form
            id=(field("form"))
            hx-post=[form.id.is_none().then_some("/b/llm/api/providers")]
            hx-patch=[form.id.map(|id| format!("/b/llm/api/providers/{id}"))]
            hx-target="#content"
        {
            div .form-group {
                label .form-label .required for=(field("name")) { "Name" }
                input .form-input type="text" name="name" id=(field("name"))
                    value=[cfg.map(|c| c.name.as_str())]
                    placeholder="openai-main"
                    autocomplete="off" spellcheck="false"
                    required;
            }
            div .form-group {
                label .form-label for=(field("protocol")) { "Protocol" }
                select .form-select name="protocol" id=(field("protocol")) {
                    @for p in [ProviderProtocol::OpenAi, ProviderProtocol::Anthropic, ProviderProtocol::OpenAiCompatible] {
                        option value=(p.as_str()) selected[protocol == p] { (p.label()) }
                    }
                }
            }
            div .form-group {
                label .form-label .required for=(field("endpoint")) { "Endpoint" }
                input .form-input type="url" name="endpoint" id=(field("endpoint"))
                    value=[cfg.map(|c| c.endpoint.as_str())]
                    placeholder="https://api.openai.com/v1"
                    autocomplete="off" spellcheck="false"
                    required;
            }
            div .form-group {
                label .form-label for=(field("key-var")) { "Key variable" }
                input .form-input type="text" name="key_var" id=(field("key-var"))
                    value=[cfg.and_then(|c| c.key_var.as_deref())]
                    placeholder=(EXAMPLE_KEY_VAR)
                    autocomplete="off" spellcheck="false"
                    aria-invalid=[form.key_var_error.map(|_| "true")]
                    aria-describedby=(key_describedby)
                    autofocus[form.key_var_error.is_some()];
                p .form-hint id=(key_hint) {
                    "The variable holding the API key, created under Settings › Variables. Its \
                     name starts with "
                    code { (key_var_prefix()) }
                    ". Leave empty for providers that don't need auth."
                }
                @if let Some(message) = form.key_var_error {
                    p .form-error id=(key_error) role="alert" { (message) }
                }
            }
            div .form-group {
                label .form-label for=(field("max-tokens-field")) { "Token budget field" }
                // The empty option is the ordinary case. A select always
                // posts something, so the form parser reads the empty value
                // as "no override" rather than handing serde a token the
                // contract does not have.
                select .form-select name="max_tokens_field" id=(field("max-tokens-field"))
                    aria-describedby=(budget_hint)
                {
                    option value="" selected[budget.is_none()] { "Follow the protocol" }
                    @for f in [MaxTokensField::MaxTokens, MaxTokensField::MaxCompletionTokens] {
                        option value=(f.as_str()) selected[budget == Some(f)] { (f.as_str()) }
                    }
                }
                p .form-hint id=(budget_hint) {
                    "Only for an OpenAI-shaped endpoint that wants the other \
                     spelling than its protocol's — an Azure OpenAI reasoning \
                     deployment on "
                    (ProviderProtocol::OpenAiCompatible.label())
                    " needs max_completion_tokens. Not used by the "
                    (ProviderProtocol::Anthropic.label())
                    " protocol."
                }
            }
            div .form-group {
                label .form-label for=(field("models")) { "Models" }
                // One text input; the handler splits it into the contract's
                // `models` array.
                input .form-input type="text" name="models" id=(field("models"))
                    value=(models)
                    placeholder="gpt-4o, gpt-4o-mini"
                    autocomplete="off" spellcheck="false"
                    aria-describedby=(models_hint);
                p .form-hint id=(models_hint) {
                    "Comma-separated. For OpenAI and OpenAI-compatible providers you can leave \
                     this empty and use Discover once the provider is saved."
                }
            }
            div .form-group {
                label .form-checkbox {
                    input type="checkbox" name="enabled" id=(field("enabled")) checked[enabled] value="true";
                    " Enabled"
                }
            }
            (components::modal_footer(html! {
                (components::modal_cancel())
                (Action::primary(submit, ActionTarget::Submit { form: None }).render())
            }))
        }
    }
}

/// The providers table's columns. A provider is named by its name with its
/// endpoint, and the key variable and budget field it may set, on lines under
/// it: eight columns of URLs and variable names did not fit the content column
/// even at 1280px. Narrow, the protocol, the models and the status join those
/// lines too (table.css `.llm-table--providers`, which hides headers and cells
/// by their label: a column renamed here is renamed there).
const PROVIDER_COLUMNS: [components::TableCol<'static>; 5] = [
    components::TableCol::new("Provider").primary(),
    components::TableCol::new("Protocol"),
    components::TableCol::new("Models"),
    components::TableCol::new("Status"),
    components::TableCol::new("Actions").actions(),
];

/// The same columns less Actions, for a runtime that cannot manage
/// providers: the buttons are the only things in that column, and a runtime
/// that answers 501 to every one of them has no action to offer.
const READ_ONLY_PROVIDER_COLUMNS: [components::TableCol<'static>; 4] = [
    PROVIDER_COLUMNS[0],
    PROVIDER_COLUMNS[1],
    PROVIDER_COLUMNS[2],
    PROVIDER_COLUMNS[3],
];

/// Render the providers table. Pure function of the loaded configs — used
/// directly by `providers_page` and by the unit tests that assert shape.
///
/// `configs` is `(row_id, ProviderConfig)` pairs so the Edit / Delete /
/// Discover-models actions can target the concrete row ID.
///
/// `manages` is `ProviderAdmin::manages_providers()`; see
/// [`READ_ONLY_PROVIDER_COLUMNS`].
fn render_providers_table(configs: &[(String, ProviderConfig)], manages: bool) -> Markup {
    let rows = configs
        .iter()
        .map(|(id, cfg)| components::TableRow::new(provider_cells(id, cfg, manages)))
        .collect();
    let columns: &[components::TableCol<'static>] = if manages {
        &PROVIDER_COLUMNS
    } else {
        &READ_ONLY_PROVIDER_COLUMNS
    };
    let table = components::DataTable::new(columns).rows(rows);
    let table = if manages {
        table.empty_state(
            "No providers yet",
            "Add an OpenAI, Anthropic or OpenAI-compatible endpoint, and the chat can route to it.",
            Some(add_provider_button()),
        )
    } else {
        table.empty_state(
            "No providers",
            "None are configured, and this deployment cannot add one.",
            None,
        )
    };
    html! { div .llm-table .llm-table--providers { (table.render()) } }
}

/// A provider's models as one line, or what the list says when it has none.
fn models_text(cfg: &ProviderConfig) -> Markup {
    if cfg.models.is_empty() {
        html! { span .text-muted { "None yet" } }
    } else {
        html! {
            @for (i, model) in cfg.models.iter().enumerate() {
                @if i > 0 { ", " }
                (components::breakable_id(model))
            }
        }
    }
}

/// One provider's cells, in [`PROVIDER_COLUMNS`] order; the Actions cell
/// only when `manages`.
fn provider_cells(id: &str, cfg: &ProviderConfig, manages: bool) -> Vec<Markup> {
    let key_var = cfg.key_var.as_deref();
    let budget = cfg.max_tokens_field;
    let mut cells = vec![
        html! {
            strong .data-table__title { (components::breakable_id(&cfg.name)) }
            span .llm-table__line { (components::breakable_id(&cfg.endpoint)) }
            @if key_var.is_some() || budget.is_some() {
                span .llm-table__line {
                    @if let Some(kv) = key_var { "Key " code { (components::breakable_id(kv)) } }
                    @if key_var.is_some() && budget.is_some() { " · " }
                    @if let Some(field) = budget {
                        "Budget field " code { (components::breakable_id(field.as_str())) }
                    }
                }
            }
            // The status, protocol and models columns, when the table is too
            // narrow for them.
            span .llm-table__meta {
                @if !cfg.enabled {
                    (components::badge(components::BadgeVariant::Secondary, "Disabled")) " "
                }
                (cfg.protocol.label()) " · " (models_text(cfg))
            }
        },
        components::badge(components::BadgeVariant::Secondary, cfg.protocol.label()),
        models_text(cfg),
        // Only the state that is not the default (design rule 11): a
        // provider is enabled unless it says otherwise.
        if cfg.enabled {
            html! {}
        } else {
            components::badge(components::BadgeVariant::Secondary, "Disabled")
        },
    ];
    if manages {
        cells.push(html! {
            button .btn.btn--sm.btn--icon.btn--quiet type="button"
                data-action="modal-open" data-modal-target=(edit_modal_id(id))
                aria-label={"Edit " (cfg.name)}
                title="Edit provider"
            {
                (icons::edit())
            }
            @if cfg.protocol.supports_discovery() {
                button
                    .btn.btn--sm.btn--secondary
                    type="button"
                    // Where chrome.js puts focus back once the page body,
                    // this button included, has been re-rendered.
                    id={"discover-" (id)}
                    hx-post={"/b/llm/api/providers/" (id) "/discover-models"}
                    hx-target="#content"
                    hx-confirm={"Ask \"" (cfg.name) "\" for its models? The answer replaces the models listed here."}
                    data-confirm-label="Discover models"
                    data-confirm-tone="primary"
                    data-error-label={"Could not discover models for " (cfg.name)}
                    aria-label={"Discover models for " (cfg.name)}
                {
                    "Discover"
                }
            }
            button
                .btn.btn--sm.btn--icon.btn--quiet-danger
                type="button"
                hx-delete={"/b/llm/api/providers/" (id)}
                hx-target="#content"
                hx-confirm={"Delete provider \"" (cfg.name) "\"?"}
                data-confirm-label="Delete provider"
                data-confirm-tone="danger"
                aria-label={"Delete " (cfg.name)}
                title="Delete provider"
            {
                (icons::trash())
            }
        });
    }
    cells
}

// ---------------------------------------------------------------------------
// Models page
// ---------------------------------------------------------------------------

/// `GET /b/llm/models` — admin aggregated-models table.
///
/// Loads the aggregated model list with one typed call to
/// `wafer_core::clients::llm::list_models(ctx)` (the same path `pages.rs`
/// uses) — no in-process self-HTTP hop through `routes::list_models` and no
/// JSON-envelope reparse. Each row's status cell fetches from
/// `/b/llm/api/models/{backend}/{model}/status` via `hx-get` +
/// `hx-trigger="load"` so a slow backend never blocks the first paint.
pub(super) async fn models_page(
    block: &LlmBlock,
    ctx: &dyn Context,
    msg: &Message,
) -> OutputStream {
    // Admin gate enforced centrally from the declared `AuthLevel::Admin` on
    // `GET /b/llm/models` (no per-handler `is_admin` re-check).

    let models = match wafer_core::clients::llm::list_models(ctx).await {
        Ok(m) => m,
        Err(e) => {
            return super::pages::error_page(
                ctx,
                msg,
                super::pages::Section::Models,
                "Models",
                e,
                "llm models page: list_models failed",
            )
            .await
        }
    };

    ui::shell_page(
        ctx,
        msg,
        ui::Shell::admin(super::pages::Section::Models.window_title(), "Models")
            .trail(super::pages::llm_trail("Models"))
            .subtitle("Every model the configured providers offer"),
        ui::PageBody::from(render_models_table(&models, |backend_id| {
            block.provider_admin.hosts_remotely(backend_id)
        }))
        .with_subnav(super::pages::sections(super::pages::Section::Models)),
    )
    .await
}

/// The models table's columns. Narrow, the provider and capabilities move to a
/// line under the model (table.css `.llm-table--models`, which hides headers
/// and cells by their label: a column renamed here is renamed there). Actions
/// is dropped when no listed model can be loaded or unloaded.
const MODEL_COLUMNS: [components::TableCol<'static>; 5] = [
    components::TableCol::new("Model").primary(),
    components::TableCol::new("Provider"),
    components::TableCol::new("Capabilities"),
    components::TableCol::new("Status"),
    components::TableCol::new("Actions").actions().optional(),
];

/// Render the models table. Pure function of the typed `ModelInfo` slice so
/// the shape can be tested without constructing a `Context`.
/// `hosted_remotely` is `ProviderAdmin::hosts_remotely`, asked per backend.
///
/// The empty state leads to the Providers page, which is where a model list
/// comes from: a provider's own `models`, or Discover on its row.
fn render_models_table(models: &[ModelInfo], hosted_remotely: impl Fn(&str) -> bool) -> Markup {
    let table = components::DataTable::new(&MODEL_COLUMNS)
        .rows(
            models
                .iter()
                .enumerate()
                .map(|(row, m)| {
                    components::TableRow::new(model_cells(row, m, hosted_remotely(&m.backend_id)))
                })
                .collect(),
        )
        .empty_state(
            "No models yet",
            "Models appear here once a provider lists them. Add a provider, or use Discover on one.",
            // A way forward, not the page's main action: a secondary.
            Some(Action::secondary("Go to providers", ActionTarget::Link("/b/llm/providers")).render()),
        )
        .render();
    html! { div .llm-table .llm-table--models { (table) } }
}

/// The cells of the model in row `row`, in [`MODEL_COLUMNS`] order.
///
/// Status loads lazily on row mount. Load and Unload are rendered only for a
/// model this deployment runs: a remote provider hosts its own. Which of the
/// two a local backend implements is not something it publishes, so one that
/// lacks an operation refuses it when asked, with a toast saying so. A
/// finished one swaps the model's new status into the row's status cell.
fn model_cells(row: usize, model: &ModelInfo, remote: bool) -> Vec<Markup> {
    let backend_id = model.backend_id.as_str();
    let model_id = model.model_id.as_str();
    let display_name = if model.display_name.is_empty() {
        model_id
    } else {
        model.display_name.as_str()
    };

    let caps = &model.capabilities;
    let capabilities = [
        (caps.streaming, "streaming"),
        (caps.tools, "tools"),
        (caps.vision, "vision"),
        (caps.json_mode, "json"),
    ];
    let any_capability = capabilities.iter().any(|(on, _)| *on);
    let capability_badges = html! {
        @if any_capability {
            div .flex .gap-1 .flex-wrap {
                @for (on, name) in capabilities {
                    @if on { (components::badge(components::BadgeVariant::Secondary, name)) }
                }
            }
        } @else {
            (components::NO_VALUE)
        }
    };

    // Encoded: a model id may hold a `/` (`accounts/x/models/y`), and the
    // route binds each id from one segment.
    let model_url = format!(
        "/b/llm/api/models/{}/{}",
        crate::util::url_path_encode(backend_id),
        crate::util::url_path_encode(model_id)
    );
    let status_id = format!("model-status-{row}");

    vec![
        html! {
            strong .data-table__title { (components::breakable_id(display_name)) }
            @if display_name != model_id {
                " "
                code { (components::breakable_id(model_id)) }
            }
            // The provider and capabilities columns, when the table is too
            // narrow for them.
            div .llm-table__meta {
                (components::breakable_id(backend_id))
                @if any_capability { (capability_badges) }
            }
        },
        // A provider's name, not a state: plain text that wraps, where a
        // badge cannot.
        html! { (components::breakable_id(backend_id)) },
        capability_badges,
        // Lazy-load the per-model status so a slow backend doesn't hold up
        // the initial render. The status route answers an htmx request with
        // the badge itself (`routes::models::status_badge`).
        html! {
            span
                .text-muted .text-sm
                id=(status_id)
                hx-get={(model_url) "/status"}
                hx-trigger="load"
            {
                "Checking…"
            }
        },
        html! {
            @if !remote {
                button
                    .btn.btn--sm.btn--secondary
                    type="button"
                    hx-post={(model_url) "/load"}
                    hx-target={"#" (status_id)}
                    hx-confirm={"Load model \"" (model_id) "\" on backend \"" (backend_id) "\"?"}
                    data-confirm-label="Load model"
                    data-confirm-tone="primary"
                    data-error-label={"Could not load " (display_name)}
                    aria-label={"Load " (display_name)}
                {
                    "Load"
                }
                button
                    .btn.btn--sm.btn--quiet
                    type="button"
                    hx-post={(model_url) "/unload"}
                    hx-target={"#" (status_id)}
                    hx-confirm={"Unload model \"" (model_id) "\" on backend \"" (backend_id) "\"?"}
                    data-confirm-label="Unload model"
                    data-confirm-tone="primary"
                    data-error-label={"Could not unload " (display_name)}
                    aria-label={"Unload " (display_name)}
                {
                    "Unload"
                }
            }
        },
    ]
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::llm::providers::config::ProviderProtocol;

    // The provider/model admin pages are gated centrally by the declared
    // `AuthLevel::Admin` on `GET /b/llm/providers` + `GET /b/llm/models`; the
    // non-admin rejection is pinned at the enforcement point in
    // `tests/extra_routes_test.rs` (llm_admin_ui_*), not here, so these page
    // renderers no longer carry their own `is_admin` re-check.

    /// The add-provider form is submitted with the browser's own encoding,
    /// and `routes::providers::create_provider` parses that.
    ///
    /// The form used to declare `hx-ext="json-enc"` and carry a script that
    /// reshaped the parameters for it. Neither did anything: no json-enc
    /// extension is shipped with the chrome — asserted below against the
    /// bytes actually served — and htmx silently ignores an extension it was
    /// never given, so the body went out form-encoded either way and the
    /// handler answered 400 to every submit.
    #[test]
    fn the_add_provider_form_declares_no_encoding_extension() {
        let m = provider_form(ProviderForm::default()).into_string();

        assert!(
            !m.contains("hx-ext"),
            "no htmx extension is shipped, so declaring one only misdescribes \
             the request; got: {m}"
        );
        assert!(
            !m.contains("<script"),
            "the field coercions are the handler's, not the browser's; got: {m}"
        );
        assert!(
            m.contains(r#"hx-post="/b/llm/api/providers""#),
            "the form must post to the create endpoint; got: {m}"
        );
        for field in [
            "name",
            "protocol",
            "endpoint",
            "key_var",
            "max_tokens_field",
            "models",
            "enabled",
        ] {
            assert!(
                m.contains(&format!(r#"name="{field}""#)),
                "the form must send `{field}` — `routes::providers`'s form tests \
                 post exactly these; got: {m}"
            );
        }
    }

    /// What makes the assertion above true rather than merely asserted: no
    /// script this deployment serves mentions json-enc, so nothing can be
    /// registering it. Scanning htmx alone would have missed a
    /// `htmx.defineExtension('json-enc', …)` in the shared chrome or in a
    /// block's own bundle, which is exactly where a hand-rolled one would go.
    ///
    /// Ship an extension and this test is the place that says `hx-ext` may be
    /// used again.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn no_shipped_script_registers_a_json_enc_extension() {
        let mut scanned: Vec<&str> = Vec::new();
        for asset in crate::ui::assets::ASSETS {
            if !asset.logical.ends_with(".js") {
                continue;
            }
            // A block's bundle is in the manifest even when that block is not
            // compiled into this build; only the embedded ones can be read.
            let Some(bytes) = crate::ui::assets::bytes(asset.logical) else {
                continue;
            };
            assert!(
                !String::from_utf8_lossy(bytes).contains("json-enc"),
                "{} mentions json-enc — check whether an extension is now \
                 registered before trusting `hx-ext`",
                asset.logical
            );
            scanned.push(asset.logical);
        }
        // Without this the scan passes whether it read anything or not.
        for required in ["htmx.min.js", "chrome.js"] {
            assert!(
                scanned.contains(&required),
                "the scan must reach {required}; it read {scanned:?}"
            );
        }
    }

    #[test]
    fn render_providers_table_empty_shows_hint() {
        let m = render_providers_table(&[], true).into_string();
        assert!(
            m.contains("No providers yet"),
            "empty-state hint missing; got: {m}"
        );
        // The empty state's call to action opens the same modal the topbar's
        // primary action does, as a secondary: the header holds the page's
        // one primary.
        assert!(
            m.contains(r#"<button class="btn btn--secondary" type="button" data-action="modal-open" data-modal-target="add-provider">"#),
            "the empty state must offer Add provider as a secondary; got: {m}"
        );
        assert!(!m.contains("btn--primary"), "{m}");
        // No <table> element when empty — keeps the page compact.
        assert!(
            !m.contains("<table"),
            "empty render must not include a table; got: {m}"
        );
    }

    #[test]
    fn render_providers_table_renders_row_per_config() {
        let configs = vec![
            (
                "row-1".to_string(),
                ProviderConfig::new(
                    "openai-main",
                    ProviderProtocol::OpenAi,
                    "https://api.openai.com/v1",
                )
                .with_key_var(EXAMPLE_KEY_VAR)
                .with_models(vec!["gpt-4o".into(), "gpt-4o-mini".into()]),
            ),
            (
                "row-2".to_string(),
                ProviderConfig::new(
                    "anthropic-main",
                    ProviderProtocol::Anthropic,
                    "https://api.anthropic.com/v1",
                ),
            ),
        ];
        let m = render_providers_table(&configs, true).into_string();

        // Each provider's name, and its protocol as the form's select says it.
        assert!(m.contains("openai-main"));
        assert!(m.contains(r#"<span class="badge badge-secondary">OpenAI</span>"#));
        assert!(!m.contains("open_ai"), "a stored token on the page: {m}");
        assert!(m.contains("anthropic-main"));
        assert!(m.contains(r#"<span class="badge badge-secondary">Anthropic</span>"#));

        // Delete/Discover actions target the concrete row ID, not the name.
        assert!(
            m.contains("/b/llm/api/providers/row-1"),
            "row-1 action URLs missing; got: {m}"
        );
        assert!(
            m.contains("/b/llm/api/providers/row-2"),
            "row-2 action URLs missing; got: {m}"
        );
        // Discover only where the protocol has a model listing to read.
        assert!(m.contains("/row-1/discover-models"), "got: {m}");
        assert!(!m.contains("/row-2/discover-models"), "got: {m}");

        // Key-var column renders verbatim, no masking/translation (the
        // `<wbr>` break hints `breakable_id` adds are not characters).
        assert!(m.replace("<wbr>", "").contains(EXAMPLE_KEY_VAR));

        // Model-count badge for the multi-model row.
        assert!(m.contains("gpt-4o"));
    }

    /// A runtime that cannot manage providers offers no control that would
    /// answer 501.
    ///
    /// htmx does not swap on a non-2xx, so a rendered Discover or Delete
    /// button on such a deployment is a control that does nothing visible at
    /// all when clicked. The rows themselves stay: they are stored
    /// configuration and an administrator should be able to see it.
    #[test]
    fn a_runtime_that_cannot_manage_providers_renders_no_action_controls() {
        let configs = vec![(
            "row-1".to_string(),
            ProviderConfig::new(
                "openai-main",
                ProviderProtocol::OpenAi,
                "https://api.openai.com/v1",
            ),
        )];

        let m = render_providers_table(&configs, false).into_string();

        assert!(
            m.contains("openai-main"),
            "the stored rows must still be visible; got: {m}"
        );
        for absent in ["/discover-models", "hx-delete", "Actions"] {
            assert!(
                !m.contains(absent),
                "`{absent}` must not be rendered when the runtime cannot \
                 manage providers; got: {m}"
            );
        }
    }

    /// And it says why, rather than showing a create form whose submit does
    /// nothing visible.
    #[test]
    fn the_inert_notice_names_the_refusal_and_where_providers_are_configured() {
        let m = cannot_manage_providers_notice().into_string();

        assert!(m.contains("cannot manage providers"), "got: {m}");
        assert!(
            m.contains("501"),
            "the notice must name what the API actually answers; got: {m}"
        );
    }

    /// The empty state stops telling an administrator to use a form that is
    /// not on the page.
    #[test]
    fn the_empty_state_does_not_point_at_a_form_that_is_not_rendered() {
        let m = render_providers_table(&[], false).into_string();

        assert!(m.contains("No providers"), "got: {m}");
        assert!(
            !m.contains("form above"),
            "no create form is rendered on such a deployment; got: {m}"
        );
    }

    #[test]
    fn render_models_table_empty_shows_hint() {
        let m = render_models_table(&[], |_| false).into_string();
        assert!(
            m.contains("No models yet"),
            "empty-state hint missing; got: {m}"
        );
        // A real way forward, not a sentence naming a button on another page.
        assert!(
            m.contains(
                r#"<a class="btn btn--secondary" href="/b/llm/providers">Go to providers</a>"#
            ),
            "the empty state must link to the providers page; got: {m}"
        );
    }

    #[test]
    fn render_models_table_wires_status_and_actions() {
        use wafer_core::clients::llm::ModelCapabilities;
        let models = vec![ModelInfo {
            backend_id: "openai-main".into(),
            model_id: "gpt-4o".into(),
            display_name: "GPT-4o".into(),
            capabilities: ModelCapabilities {
                streaming: true,
                tools: true,
                vision: false,
                json_mode: true,
                ..ModelCapabilities::default()
            },
        }];
        let m = render_models_table(&models, |_| false).into_string();

        // Display-name surfaced; model_id also rendered so admins can copy.
        assert!(m.contains("GPT-4o"));
        assert!(m.contains("gpt-4o"));
        assert!(m.contains("openai-main"));

        // Capability badges for the declared flags only.
        assert!(m.contains("streaming"));
        assert!(m.contains("tools"));
        assert!(m.contains("json"));
        // `vision` was false — the badge must not appear.
        assert!(!m.contains(">vision<"), "vision badge leaked; got: {m}");

        // Lazy-load wiring for the status cell.
        assert!(
            m.contains(r#"hx-get="/b/llm/api/models/openai-main/gpt-4o/status""#),
            "status lazy-load missing; got: {m}"
        );
        assert!(m.contains(r#"hx-trigger="load""#));

        // Load / Unload buttons target the per-(backend, model) endpoints.
        assert!(m.contains(r#"hx-post="/b/llm/api/models/openai-main/gpt-4o/load""#));
        assert!(m.contains(r#"hx-post="/b/llm/api/models/openai-main/gpt-4o/unload""#));
    }

    fn sample_configs() -> Vec<(String, ProviderConfig)> {
        vec![(
            "row-1".to_string(),
            ProviderConfig::new(
                "openai-main",
                ProviderProtocol::OpenAiCompatible,
                "https://llm.example.com/v1",
            )
            .with_key_var(EXAMPLE_KEY_VAR)
            .with_max_tokens_field(MaxTokensField::MaxCompletionTokens)
            .with_models(vec!["gpt-4o".into(), "gpt-4o-mini".into()]),
        )]
    }

    /// The list is a `DataTable`, so it collapses to cards on a phone
    /// instead of overflowing the viewport, and every row action is named.
    #[test]
    fn the_providers_list_is_a_data_table_with_named_row_actions() {
        let m = render_providers_table(&sample_configs(), true).into_string();
        assert!(m.contains(r#"<div class="data-table">"#), "got: {m}");
        assert!(
            m.contains(r#"data-action="modal-open" data-modal-target="edit-provider-row-1""#),
            "Edit opens the row's own modal; got: {m}"
        );
        assert!(m.contains(r#"aria-label="Edit openai-main""#), "got: {m}");
        assert!(
            m.contains(r#"aria-label="Discover models for openai-main""#),
            "got: {m}"
        );
        // The delete control is an icon: a quiet-danger icon button whose
        // only name is its label.
        assert!(
            m.contains(r#"class="btn btn--sm btn--icon btn--quiet-danger""#),
            "got: {m}"
        );
        assert!(m.contains(r#"aria-label="Delete openai-main""#), "got: {m}");
    }

    /// The status column shows only the state that is not the default: a
    /// disabled provider says "Disabled", an enabled one says nothing.
    #[test]
    fn only_a_disabled_provider_carries_a_status_badge() {
        let mut configs = sample_configs();
        let mut disabled = configs[0].clone();
        disabled.0 = "row-2".to_string();
        disabled.1.name = "openai-backup".to_string();
        disabled.1.enabled = false;
        configs.push(disabled);
        let m = render_providers_table(&configs, true).into_string();
        assert!(!m.contains(">Enabled<"), "{m}");
        // One in the disabled row's Status cell, one in the line that
        // replaces the column on a narrow table; none for the enabled row.
        assert_eq!(
            m.matches(r#"<span class="badge badge-secondary">Disabled</span>"#)
                .count(),
            2,
            "{m}"
        );
    }

    /// The create form waits in a modal and the edit form of each provider
    /// in its own, filled with what the provider holds and patching it.
    #[test]
    fn the_edit_form_patches_the_row_it_was_rendered_for_and_is_filled_in() {
        let configs = sample_configs();
        let (id, cfg) = &configs[0];
        let m = provider_form(ProviderForm::edit(id, cfg)).into_string();

        assert!(
            m.contains(r#"hx-patch="/b/llm/api/providers/row-1""#),
            "got: {m}"
        );
        assert!(!m.contains("hx-post"), "an edit never creates; got: {m}");
        assert!(m.contains(r#"value="openai-main""#), "got: {m}");
        assert!(
            m.contains(r#"value="https://llm.example.com/v1""#),
            "got: {m}"
        );
        assert!(
            m.contains(&format!(r#"value="{EXAMPLE_KEY_VAR}""#)),
            "got: {m}"
        );
        assert!(m.contains(r#"value="gpt-4o, gpt-4o-mini""#), "got: {m}");
        assert!(
            m.contains(r#"<option value="open_ai_compatible" selected>"#),
            "got: {m}"
        );
        assert!(
            m.contains(r#"<option value="max_completion_tokens" selected>"#),
            "got: {m}"
        );
        // Field ids are the row's, so two edit modals on one page never
        // share a label target.
        assert!(m.contains(r#"for="edit-row-1-name""#), "got: {m}");
        assert!(m.contains(r#"id="edit-row-1-name""#), "got: {m}");
        assert!(m.contains("Save changes"), "got: {m}");
    }

    /// Every select in the Add provider form says which option it starts
    /// on. The modal's Esc guard (chrome.js) compares each option with its
    /// `defaultSelected`; a select left on the browser's implicit first
    /// option counts as changed, and an untouched form asked "Press Esc
    /// again to discard changes".
    #[test]
    fn every_select_in_the_new_provider_form_names_its_starting_option() {
        let m = provider_form(ProviderForm::default()).into_string();
        assert_eq!(m.matches("<select").count(), 2, "got: {m}");
        assert_eq!(m.matches(" selected>").count(), 2, "got: {m}");
        assert!(
            m.contains(r#"<option value="open_ai" selected>"#),
            "got: {m}"
        );
    }

    /// A disabled provider's edit form comes up unticked: the box is what
    /// the save sends, so a box ticked by default would re-enable it.
    #[test]
    fn a_disabled_providers_edit_form_is_unticked() {
        let mut cfg = sample_configs().remove(0).1;
        cfg.enabled = false;
        let m = provider_form(ProviderForm::edit("row-1", &cfg)).into_string();
        assert!(
            !m.contains("checked"),
            "the Enabled box must reflect the stored value; got: {m}"
        );
        let new = provider_form(ProviderForm::default()).into_string();
        assert!(
            new.contains("checked"),
            "a new provider starts enabled; got: {new}"
        );
    }
}
