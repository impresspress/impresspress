use maud::{html, Markup};
use wafer_run::{context::Context, InputStream, Message, OutputStream, WaferError};

use crate::{
    blocks::{admin::ops, crud},
    http::err_not_found,
    // `key_can_be_seeded_from_env` lives in `platform_state::variables` because
    // it mirrors the two gates between the process environment and that table —
    // `impresspress_server::filter_to_declared_keys` and `seed_and_load`'s own
    // runtime-owned refusal — and because the bulk release's selection applies
    // it too, so the page and the action cannot disagree about which keys the
    // environment can set.
    platform_state::variables::{self, key_can_be_seeded_from_env},
    ui::{
        self,
        components::{self, Badge, BadgeVariant},
        icons,
    },
    util::{parse_form_body, url_path_encode},
};

/// The Variables page.
pub(crate) const VARIABLES_PATH: &str = "/b/admin/settings/variables";

/// The query parameter that fills the Variables page's search box.
const SEARCH_PARAM: &str = "search";

/// The Variables page searched for `search`: where a page that shows a
/// variable's value sends an admin to change it. The page opens the groups
/// that hold a match and hides every other row ([`VAR_FILTER_JS`]).
///
/// Its callers are the LLM and Tickets settings pages, so it is compiled with
/// either block; a page of another optional block that links here adds its
/// feature to this list, the re-export's in `admin/mod.rs` and the link tests'.
#[cfg(any(feature = "block-llm", feature = "block-tickets"))]
pub(crate) fn variables_search_href(search: &str) -> String {
    format!(
        "{VARIABLES_PATH}?{SEARCH_PARAM}={}",
        crate::util::urlencode(search)
    )
}

/// Render JUST the variables settings body. The parent `settings_page`
/// handler wraps this in the form-less `tabbed_page` shell — this body's
/// Add-Variable modal renders its own `<form hx-post="/b/admin/variables">`
/// (and the htmx-loaded edit modal its own `<form hx-put=...>`), which is
/// only valid because the shell contributes no outer `<form>` to nest in.
///
/// `Err` when the variables table could not be listed: the caller answers
/// it, never a table drawn without the rows.
pub async fn settings_body(ctx: &dyn Context, msg: &Message) -> Result<Markup, WaferError> {
    // ONE read of the table and one of the process-environment marker per
    // render, here rather than inside each consumer. The groups and the bulk
    // control's count want the same rows; a second read for the count would
    // have made the page's answer to "how many keys are pinned" depend on
    // which snapshot you asked.
    let rows = variables::list_all(ctx).await?;
    let offer_reset = variables::deployment_seeds_from_process_env(ctx).await?;
    let upgrade_pins = bulk_release_count(&rows, offer_reset);

    // One toolbar row: the search, then the actions at its end, secondaries
    // first and the tab's one primary last (layout rule 6). The settings
    // header is shared by every tab and sits outside `#content`, so a tab's
    // own actions live here rather than in it.
    Ok(html! {
        div .filter-bar {
            (components::FilterInput {
                action: "var-filter",
                label: "Search variables by key, name or description",
                placeholder: "Search by key, name or description",
                controls: "variables-content",
                value: msg.query(SEARCH_PARAM),
            }
            .render())
            div .filter-bar__actions {
                @if upgrade_pins > 0 {
                    (reset_pinned_at_upgrade_button(upgrade_pins))
                }
                (components::Action::primary("Add variable", components::ActionTarget::Modal(CREATE_MODAL_ID))
                    .icon(icons::plus())
                    .render())
            }
        }

        div #variables-content {
            (variable_groups(ctx, &rows, offer_reset))
            // A status region, so a search that leaves nothing is announced.
            div #var-filter-empty role="status" hidden {
                (components::empty_state(
                    icons::search(),
                    "No matching variables",
                    "No variable's key, name or description contains this search.",
                    None,
                ))
            }
        }
        script { (maud::PreEscaped(VAR_FILTER_JS)) }

        // Create variable modal
        (components::modal(CREATE_MODAL_ID, "Add variable", create_variable_form(&CreateVarForm::default())))

        // Where a row's Edit button swaps the edit modal
        // ([`handle_edit_variable_form`] answers with the whole `<dialog>`).
        div #edit-var-slot {}
    })
}

/// The search box over the variable groups. A query hides the rows whose
/// text does not contain it, hides the groups (each a card,
/// `[data-fold="variable"]`) left with none, and opens the groups that still
/// have one, so a key named in a boot warning is found
/// whichever block owns it; clearing it puts every group back the way the
/// page drew it (`data-default-open`). `#var-filter-empty` says when nothing
/// matches. The query survives a row control's redraw of `#content`.
///
/// A box the page drew with a query in it ([`variables_search_href`]) is
/// applied as the script runs, which is on every render; the listeners are
/// added once.
const VAR_FILTER_JS: &str = r#"
(function () {
  function apply(box) {
    var query = box.value.trim().toLowerCase();
    var matched = 0;
    document.querySelectorAll('[data-fold="variable"]').forEach(function (group) {
      var fold = group.querySelector('details');
      var rows = group.querySelectorAll('tbody > tr');
      var hits = 0;
      rows.forEach(function (row) {
        var show = !query || row.textContent.toLowerCase().indexOf(query) >= 0;
        row.hidden = !show;
        if (show) hits++;
      });
      matched += hits;
      group.hidden = query !== '' && hits === 0;
      fold.open = query ? hits > 0 : fold.hasAttribute('data-default-open');
    });
    var empty = document.getElementById('var-filter-empty');
    if (empty) empty.hidden = !query || matched !== 0;
  }
  var drawn = document.querySelector('[data-action="var-filter"]');
  if (drawn && drawn.value) apply(drawn);
  if (window.__varFilterInit) return;
  window.__varFilterInit = true;
  document.addEventListener('input', function (e) {
    var el = e.target;
    if (el instanceof Element && el.getAttribute('data-action') === 'var-filter') apply(el);
  });
  // A row control's answer (Delete, an edit's Save) redraws `#content`,
  // search box and all; the query carries over the swap and is applied to
  // the redrawn groups.
  var kept = '';
  document.addEventListener('htmx:beforeSwap', function () {
    var field = document.querySelector('[data-action="var-filter"]');
    kept = field ? field.value : '';
  });
  document.addEventListener('htmx:afterSettle', function () {
    var field = document.querySelector('[data-action="var-filter"]');
    if (!field || !kept || field.value) return;
    field.value = kept;
    field.dispatchEvent(new Event('input', { bubbles: true }));
  });
})();
"#;

/// What the Add variable form holds: empty on the page, and what the operator
/// submitted, plus the refusal, when [`handle_create_variable`] answers with
/// the form again.
struct CreateVarForm<'a> {
    key: &'a str,
    value: &'a str,
    description: &'a str,
    sensitive: bool,
    error: Option<(ops::VariableField, String)>,
}

impl Default for CreateVarForm<'_> {
    fn default() -> Self {
        Self {
            key: "",
            value: "",
            description: "",
            // Checked by default: masking is the safe side to be wrong on.
            sensitive: true,
            error: None,
        }
    }
}

/// The Add variable form. Rendered into the modal by [`settings_body`], and
/// by [`handle_create_variable`] in place of itself when the create is
/// refused for one of its fields: htmx 2 swaps only a 2xx, so a refusal that
/// is to appear under the field it is about comes back as this form, carrying
/// it (the convention `auth_ui::api::change_password::refused` and
/// `userportal::pages::security::handle_unlink` follow).
///
/// The error sits under its field as `role="alert"`, and the field carries
/// `aria-invalid` and names the error in `aria-describedby` beside its hint,
/// and takes focus (`autofocus`, which htmx honours on a swap).
///
/// `pattern` is [`crate::config_vars::VARIABLE_KEY_HTML_PATTERN`], the browser's
/// copy of the rule the server applies, so a malformed key is caught before it
/// is sent; the server's refusal is what a request that skips the browser
/// meets.
fn create_variable_form(form: &CreateVarForm<'_>) -> Markup {
    let error_for = |field: ops::VariableField| {
        form.error
            .as_ref()
            .filter(|(at, _)| *at == field)
            .map(|(_, message)| message.as_str())
    };
    let key_error = error_for(ops::VariableField::Key);
    let value_error = error_for(ops::VariableField::Value);
    // The form opens with a plain field: Sensitive is on before anything is
    // typed. Once a refused submission says the value is a secret, the field
    // comes back masked and blank (SEC-060). Nothing is stored for a blank to
    // keep, so sent back as drawn it is still an empty value.
    let masked = form.error.is_some() && (form.sensitive || ops::is_sensitive_key(form.key, 0));
    let value_dropped = masked && !form.value.is_empty();
    let value_describedby = match (value_dropped, value_error.is_some()) {
        (true, true) => Some("var-value-hint var-value-error"),
        (true, false) => Some("var-value-hint"),
        (false, true) => Some("var-value-error"),
        (false, false) => None,
    };
    let key_describedby = if key_error.is_some() {
        "var-key-hint var-key-error"
    } else {
        "var-key-hint"
    };
    html! {
        form #create-var-form hx-post="/b/admin/variables" hx-target="#content" {
            div .form-group {
                label .form-label .required for="var-key" { "Key" }
                input .form-input type="text" #var-key name="key" value=(form.key)
                    placeholder="e.g. IMPRESSPRESS__MY_BLOCK__SETTING"
                    required
                    pattern=(crate::config_vars::VARIABLE_KEY_HTML_PATTERN)
                    title="Uppercase parts joined by a double underscore: WAFER_RUN_SHARED__<NAME>, or <ORG>__<BLOCK>__<NAME>"
                    autocapitalize="characters"
                    autocomplete="off"
                    spellcheck="false"
                    aria-invalid=[key_error.map(|_| "true")]
                    aria-describedby=(key_describedby)
                    autofocus[key_error.is_some()];
                p .form-hint #var-key-hint {
                    "Uppercase letters, digits and underscores, with "
                    code { "__" }
                    " between parts: "
                    code { "WAFER_RUN_SHARED__<NAME>" }
                    " for shared config, or "
                    code { "<ORG>__<BLOCK>__<NAME>" }
                    " for one block's."
                }
                @if let Some(message) = key_error {
                    p .form-error #var-key-error role="alert" { (message) }
                }
            }
            div .form-group {
                label .form-label .required[value_dropped] for="var-value" { "Value" }
                @if masked {
                    (components::SecretInput {
                        id: "var-value",
                        name: "value",
                        placeholder: "Value",
                        reveal_label: "Show value",
                        describedby: value_describedby,
                        required: value_dropped,
                        invalid: value_error.is_some(),
                    }.render())
                } @else {
                    input .form-input type="text" #var-value name="value" value=(form.value)
                        placeholder="Value"
                        aria-invalid=[value_error.map(|_| "true")]
                        aria-describedby=[value_describedby]
                        autofocus[value_error.is_some()];
                }
                // The error may be about Key, with the focus there, so the
                // field itself says that its value is gone.
                @if value_dropped {
                    p .form-hint #var-value-hint {
                        "A sensitive value is not kept after a refused save. Type it again."
                    }
                }
                @if let Some(message) = value_error {
                    p .form-error #var-value-error role="alert" { (message) }
                }
            }
            div .form-group {
                label .form-label for="var-desc" { "Description" }
                input .form-input type="text" #var-desc name="description" value=(form.description) placeholder="Optional description";
            }
            div .form-group {
                // Hidden first, switch second: `parse_form_body` keeps the
                // last value for a repeated key, so an on switch posts `1`
                // and an off one still posts an explicit `0` rather than
                // nothing. The switch is the shared settings-form markup
                // (`ui::settings_form`'s `Toggle`): a native checkbox with
                // `role="switch"`, its whole label row the hit area.
                input type="hidden" name="sensitive" value="0";
                label .form-switch {
                    input .form-switch__input #var-sensitive type="checkbox" role="switch"
                        name="sensitive" value="1" checked[form.sensitive];
                    span { "Sensitive — mask the value in listings" }
                }
            }
            (components::modal_footer(html! {
                (components::modal_cancel())
                (components::Action::primary("Create", components::ActionTarget::Submit { form: None }).render())
            }))
        }
    }
}

/// How a variable's value cell should render. SEC-060: the masking decision
/// is made once, by `ops::is_sensitive_key`, so every table agrees on it.
enum ValueState {
    /// Sensitive value present — show the mask.
    Masked,
    /// Non-sensitive value present — show it verbatim.
    Plain(String),
    /// No value: nothing is stored, or what is stored is empty.
    NotSet,
}

impl ValueState {
    /// Resolve the value cell from a key + raw value + sensitive flag, applying
    /// the SEC-060 key rule (suffix OR declaration) via
    /// `ops::is_sensitive_key`. An empty value is `(not set)` in every table,
    /// sensitive or not: a mask over nothing would say a secret is stored
    /// ([`crate::util::masked_for_reading`]).
    fn resolve(key: &str, value: &str, sensitive_flag: i64) -> Self {
        if value.is_empty() {
            ValueState::NotSet
        } else if ops::is_sensitive_key(key, sensitive_flag) {
            ValueState::Masked
        } else {
            ValueState::Plain(value.to_string())
        }
    }
}

/// The data needed to render one variable table row. Built per-section, then
/// handed to [`var_row`] so the masking/edit-button/warning markup lives in
/// one place.
struct VarRow<'a> {
    key: &'a str,
    /// Friendly name shown under the key (block-config tables only).
    name: Option<&'a str>,
    value: ValueState,
    /// Declared default, shown beneath the value with the auto-generate state
    /// (block-config tables only; see [`default_note`]).
    default: Option<&'a str>,
    auto_generate: bool,
    description: &'a str,
    warning: &'a str,
    /// Whether this row offers the delete control.
    ///
    /// Explicit rather than derived from [`ValueState`], because only the
    /// caller knows whether a stored row exists: an unowned variable always
    /// has one, a declared `ConfigVar` only when someone has overridden it,
    /// and a declared var with no override has nothing to delete. Shared
    /// (`WAFER_RUN_SHARED__*`) keys are never deletable —
    /// `ops::delete_variable` refuses them, so a button there would only ever
    /// produce an error.
    deletable: bool,
    /// Whether a block or the shared set declares the key, so its row stays
    /// at its default when the stored value is deleted.
    declared: bool,
    /// Why this row outranks the process environment, when it does.
    ///
    /// Rendered as a badge whatever the target, because a pin is a real
    /// property of the row: it is what `variables::set_by_admin` records and
    /// what the boot log reports.
    pin: Option<variables::Pin>,
    /// Whether THIS DEPLOYMENT has a process environment to hand a key back to.
    ///
    /// Separate from [`Self::pin`], and per-render rather than per-row, because
    /// the two answer different questions: the pin says the row is claimed, this
    /// says whether un-claiming it means anything here. Cloudflare never runs
    /// `variables::seed_and_load` and the browser runs it with an empty batch,
    /// so on those targets the control's own toast — "replaced on the next
    /// restart" — would be false.
    offer_reset: bool,
}

/// Build one variable table row's cells, in column order against
/// [`VAR_COLUMNS`]: the variable (key, friendly name, description, pin badge
/// and warning), its value (masked per SEC-060, with the declared default
/// beneath it in the block-config tables), and the controls. Shared by every
/// variable table so the masking policy and edit affordance can't drift
/// between them. The `<td>`s around these belong to `components::data_table`.
///
/// Three columns, not one per field: these tables sit beside the settings
/// navigation, about 610px wide at a 1280px window, and five columns there
/// forced the description into a sliver (rows hundreds of pixels tall) and
/// pushed the controls out of the card. The description reads as part of the
/// variable it describes, and the default as part of the value.
fn var_row(row: &VarRow) -> Vec<Markup> {
    vec![
        variable_cell(row.key, row.name, row.description, row.pin, row.warning),
        html! {
            div .var-cell {
                span .cell-wrap {
                    @match &row.value {
                        ValueState::Masked => code { "********" },
                        ValueState::Plain(v) => code { (components::breakable_id(v)) },
                        ValueState::NotSet => span .text-muted { "(not set)" },
                    }
                }
                @if let Some(note) = row.default.and_then(|d| default_note(d, row.auto_generate)) {
                    span .var-cell__note .cell-wrap { (note) }
                }
            }
        },
        // All three controls share the final cell: the cells are columns
        // against `VAR_COLUMNS`, so a conditional extra cell would misalign
        // every row that has no delete control against every row that does.
        html! {
            div .flex .gap-1 {
                @if editable(row.key) {
                    button .btn .btn--quiet .btn--icon
                        type="button"
                        hx-get={"/b/admin/variables/" (url_path_encode(row.key)) "/edit"}
                        hx-target="#edit-var-slot"
                        hx-swap="innerHTML"
                        // Stable across a re-render of `#content`, so focus
                        // comes back to it after the modal's Save.
                        id=(edit_opener_id(row.key))
                        title="Edit"
                        aria-label=(format!("Edit {}", row.key))
                    { (icons::edit()) }
                }
                @if row.pin.is_some() && row.offer_reset && key_can_be_seeded_from_env(row.key) {
                    (reset_to_environment_button(row.key))
                }
                @if row.deletable {
                    (delete_button(row.key, row.declared))
                }
            }
        },
    ]
}

/// What a declared variable is when nothing is stored for it, as its table row
/// and its edit form both say it: the declared default, or that the value is
/// generated. `None` when the declaration has neither.
fn default_note(default: &str, auto_generate: bool) -> Option<Markup> {
    if !default.is_empty() {
        Some(html! { "Default: " code { (components::breakable_id(default)) } })
    } else if auto_generate {
        Some(Badge::new(BadgeVariant::Info).render(html! { "Auto-generated" }))
    } else {
        None
    }
}

/// The first cell of every variable table: the key, then what an operator
/// reads to recognise it — the declared friendly name, the description, the
/// badge saying why the row outranks the environment, and any warning.
fn variable_cell(
    key: &str,
    name: Option<&str>,
    description: &str,
    pin: Option<variables::Pin>,
    warning: &str,
) -> Markup {
    html! {
        div .var-cell {
            code .var-cell__key .data-table__title { (components::breakable_id(key)) }
            @if let Some(name) = name.filter(|name| !name.is_empty()) {
                span .var-cell__name { (name) }
            }
            @if !description.is_empty() {
                span .var-cell__note { (description) }
            }
            @if let Some(pin) = pin {
                span .var-cell__note { (pin_badge(pin)) }
            }
            @if !warning.is_empty() {
                span .var-warning-note { "Warning: " (warning) }
            }
            @if crate::config_vars::check_variable_key(key).is_err() {
                span .var-warning-note {
                    "Not a valid variable key, so no block reads it and it cannot be edited. \
                     Delete it, and add the setting again under a valid key."
                }
            }
        }
    }
}

/// Whether a key may be edited: whether every writer accepts it. Two kinds are
/// listed and deletable, but offer no Edit control, because
/// `ops::update_variable` would refuse the save: a row stored under a
/// malformed key before the key rule existed
/// ([`crate::config_vars::check_variable_key`]; [`variable_cell`]'s note says
/// so), and a secret for the first administrator, which is never stored
/// ([`crate::config_vars::is_first_admin_secret`]; its description says so).
fn editable(key: &str) -> bool {
    crate::config_vars::check_variable_key(key).is_ok()
        && !crate::config_vars::is_first_admin_secret(key)
}

/// What the per-block tables need from a stored row: the columns they render
/// that the `ConfigVar` declaration cannot supply.
///
/// A named struct rather than a wider tuple because the third member is not
/// obvious from its type — `Option<Pin>` beside a `String` and an `i64` reads
/// as nothing in particular at the call site, while `pin` reads as itself.
struct StoredVar {
    value: String,
    /// Kept as the `i64` `ops::is_sensitive_key` takes, so the SEC-060 key rule
    /// — the `_SECRET`/`_KEY` suffix or the key's own declaration — is applied
    /// at render time rather than trusted from the column.
    sensitive_flag: i64,
    pin: Option<variables::Pin>,
}

/// The flag [`ops::is_sensitive_key`] takes for a variable: the stored row's,
/// or the declaration's own when nothing is stored. The table, the edit form
/// and the save that reads the form back all take it from here, so none of
/// them masks what another shows.
fn effective_sensitive_flag(stored: Option<i64>, declared: Option<&wafer_run::ConfigVar>) -> i64 {
    stored.unwrap_or_else(|| i64::from(declared.is_some_and(|var| var.is_sensitive())))
}

/// One variable as the page knows it: its stored row, its declaration, or
/// both. A variable is on the page when it has either, and those are the
/// variables that can be edited.
struct KnownVar {
    stored: Option<variables::VariableRow>,
    declared: Option<wafer_run::ConfigVar>,
}

impl KnownVar {
    async fn load(ctx: &dyn Context, key: &str) -> Result<Self, WaferError> {
        Ok(Self {
            stored: variables::get_by_key(ctx, key).await?,
            declared: ops::declared_vars(ctx).remove(key),
        })
    }

    fn exists(&self) -> bool {
        self.stored.is_some() || self.declared.is_some()
    }

    fn stored_value(&self) -> &str {
        self.stored.as_ref().map_or("", |row| row.value.as_str())
    }

    /// The declaration's text where there is one: it is the only source of a
    /// declared variable's description, here as in the table
    /// ([`ops::declared_vars`]).
    fn description(&self) -> &str {
        match (&self.declared, &self.stored) {
            (Some(var), _) => &var.description,
            (None, Some(row)) => &row.description,
            (None, None) => "",
        }
    }

    /// The warning, from the same source as [`Self::description`].
    fn warning(&self) -> &str {
        match (&self.declared, &self.stored) {
            (Some(var), _) => &var.warning,
            (None, Some(row)) => &row.warning,
            (None, None) => "",
        }
    }

    /// Whether the variable is masked as it stands, whatever a form submits.
    fn is_masked(&self, key: &str) -> bool {
        let stored = self.stored.as_ref().map(|row| i64::from(row.sensitive));
        ops::is_sensitive_key(
            key,
            effective_sensitive_flag(stored, self.declared.as_ref()),
        )
    }
}

/// Build and render one row for a declared [`ConfigVar`] (the shared + per-block
/// tables): pulls the stored value + sensitive flag from `var_map`, falling
/// back to the var's declared sensitivity when no DB row exists, and shows the
/// declared default / auto-generate badge.
fn config_var_row(
    var: &wafer_run::ConfigVar,
    var_map: &std::collections::HashMap<String, StoredVar>,
    offer_reset: bool,
    declared_shared: &std::collections::HashSet<String>,
) -> Vec<Markup> {
    let stored = var_map.get(&var.key);
    let db_value = stored.map_or("", |s| s.value.as_str());
    let sensitive_flag = effective_sensitive_flag(stored.map(|s| s.sensitive_flag), Some(var));
    var_row(&VarRow {
        pin: stored.and_then(|s| s.pin),
        offer_reset,
        key: &var.key,
        name: Some(&var.name),
        value: ValueState::resolve(&var.key, db_value, sensitive_flag),
        default: Some(&var.default),
        auto_generate: var.auto_generate,
        description: &var.description,
        warning: &var.warning,
        // Only a stored override can be deleted, and only where
        // `ops::delete_variable` would delete it. The row stays: it exists
        // because a block DECLARES the key, and the page re-rendered after
        // the delete shows it at its default.
        deletable: stored.is_some() && key_is_deletable(&var.key, declared_shared),
        declared: true,
    })
}

/// The variable tables' columns, the three [`var_row`] emits. The last column
/// only carries the controls; it keeps the 50px width the old `th .w-50` gave
/// it.
///
/// The value column has a share of its own. A value may break anywhere
/// (`.cell-wrap`, so a long CSP directive cannot push the table past its
/// card), which leaves it no minimum width, and the automatic layout gave
/// all the room to the variable's description: at 1280px a URL broke after
/// every few letters. At 35% beside the settings rail a URL fits on its
/// line, and a longer path wraps between its parts (after a `/`, `:` or `_`,
/// before a `.`; [`components::breakable_id`]), while the keys in the
/// first column still fit theirs.
const VAR_COLUMNS: [components::TableCol<'static>; 3] = [
    components::TableCol::new("Variable").primary(),
    components::TableCol::new("Value").width("35%"),
    components::TableCol::new("Actions").actions().width("50px"),
];

/// The delete control, shared by every row that offers one so the affordance
/// and the confirm text cannot drift between them: a quiet danger icon, with
/// the confirm step as the guard.
///
/// The answer is the whole settings body for `#content`
/// ([`handle_delete_variable`]), not an empty swap of the row: a declared
/// key's row stays after its stored override is deleted, showing its default.
///
/// A declared key is not deleted: its stored value is, and the key reads its
/// default again — so the confirm says that, rather than "cannot be undone"
/// about a row that stays.
fn delete_button(key: &str, declared: bool) -> Markup {
    let confirm = if declared {
        format!("Remove the stored value of {key}? It goes back to its default.")
    } else {
        format!("Delete {key}? This cannot be undone.")
    };
    let label = if declared {
        format!("Remove the stored value of {key}")
    } else {
        format!("Delete {key}")
    };
    html! {
        button .btn .btn--quiet-danger .btn--icon
            type="button"
            hx-delete={"/b/admin/variables/" (url_path_encode(key))}
            hx-target="#content"
            hx-confirm=(confirm)
            data-confirm-label=(if declared { "Remove value" } else { "Delete variable" })
            data-confirm-tone="danger"
            title=(if declared { "Remove stored value" } else { "Delete" })
            aria-label=(label)
        { (icons::trash()) }
    }
}

/// Whether a block or the shared set declares `key` — the keys whose row
/// outlives a delete of its stored value.
fn is_declared(ctx: &dyn Context, key: &str) -> bool {
    ops::declared_vars(ctx).contains_key(key)
}

/// The control that hands one key back to the process environment, shared by
/// every table that offers one so the affordance and its confirm text cannot
/// drift between them.
///
/// The UI half of the recovery route [`variables::seed_and_load`]'s boot WARN
/// names. It is the ONLY route out of a pinned key: `ops::delete_variable`
/// refuses every declared `WAFER_RUN_SHARED__*` row, and `ops::update_variable`
/// re-stamps ownership on every write, so clearing the value would re-pin the
/// row it was meant to release.
///
/// `hx-swap="none"`, unlike [`delete_button`]'s re-render of `#content`:
/// nothing is removed and no row's identity changes, so the response body is
/// empty and the toast its `HX-Trigger` carries is the whole result. The pin
/// badge beside it goes stale until the next render, which is the honest cost
/// of not re-rendering a table from a row control — the change this reports
/// does not take effect until a restart either.
fn reset_to_environment_button(key: &str) -> Markup {
    html! {
        button .btn .btn--quiet .btn--icon type="button"
            hx-post={"/b/admin/variables/" (url_path_encode(key)) "/reset-to-environment"}
            hx-swap="none"
            hx-confirm={
                "Hand " (key) " back to the environment? The stored value stops taking \
                 precedence, and the next restart seeds this key from the process \
                 environment again."
            }
            data-confirm-label="Reset to environment"
            data-confirm-tone="primary"
            data-error-label="Could not hand this variable back to the environment"
            title="Reset to environment"
            aria-label=(format!("Reset {key} to environment"))
        { (icons::refresh_cw()) }
    }
}

/// How many keys the bulk release would act on, or `0` when the page must not
/// offer it at all.
///
/// Two independent conditions, the same pair the per-row control is gated on
/// and for the same reasons:
///
/// - PER DEPLOYMENT, [`variables::deployment_seeds_from_process_env`], which
///   arrives here as `offer_reset`: Cloudflare never runs
///   `variables::seed_and_load` and the browser runs it with an empty batch, so
///   nothing there is pinned against a process environment and the action's
///   toast would be false.
/// - PER KEY, `key_can_be_seeded_from_env`, which
///   [`variables::count_pinned_at_upgrade`] applies for itself.
///
/// Counted over the rows [`settings_body`] already holds rather than from a
/// read of its own, and through the same selection the action uses. So the
/// number on the button is the number of rows below it carrying a "Pinned at
/// upgrade" badge and their own reset control — by construction, not by two
/// filters that happen to agree, and from the same snapshot, not from a second
/// read that could have moved.
///
/// An unreadable table means no count at all: [`settings_body`] does not call
/// this, and the control does not render. That is the honest answer — both
/// tabs report the failure in place of their tables, and a bulk button drawn
/// from a count nobody could take would offer work it has no evidence exists.
fn bulk_release_count(rows: &[variables::VariableRow], offer_reset: bool) -> usize {
    if !offer_reset {
        return 0;
    }
    variables::count_pinned_at_upgrade(rows)
}

/// The control that hands every key pinned at upgrade back to the process
/// environment at once.
///
/// The per-key control is the correctness fix; this is the one that matches
/// what the upgrade boot actually does. The transition pins precisely the keys
/// whose stored value disagreed with an export — the keys the operator had
/// configured — so "several" is the ordinary case, and an operator who decides
/// the environment was right all along faced one confirm dialog per key before
/// a single restart.
///
/// It names the count rather than the keys: the keys are listed on this page,
/// each carrying the "Pinned at upgrade" badge, and a confirm dialog carrying
/// ten `WAFER_RUN_SHARED__*` names is one nobody reads. The confirm text says
/// what it will NOT touch instead, because that is the question a bulk action
/// over configuration has to answer before it is pressed.
///
/// `hx-swap="none"` for the reason [`reset_to_environment_button`] gives:
/// nothing is removed and no row's identity changes, so the toast its
/// `HX-Trigger` carries is the whole result, and the pin badges go stale until
/// the next render — the change does not take effect until a restart either.
fn reset_pinned_at_upgrade_button(count: usize) -> Markup {
    let keys = pluralize_keys(count);
    html! {
        button .btn .btn--secondary type="button"
            hx-post="/b/admin/variables/reset-pinned-at-upgrade"
            hx-swap="none"
            hx-confirm={
                "Hand " (keys) " pinned at upgrade back to the environment? Their stored \
                 values stop taking precedence, and the next restart seeds those keys from \
                 the process environment again. Keys an admin edited here are not affected."
            }
            data-confirm-label="Reset keys"
            data-confirm-tone="primary"
            data-error-label="Could not hand the keys pinned at upgrade back to the environment"
            title="Reset every key the upgrade boot pinned"
        { (icons::refresh_cw()) "Reset all keys pinned at upgrade (" (count) ")" }
    }
}

/// `"1 key"` / `"4 keys"`, so the confirm dialog and the toast read as English
/// on the single-key case the bulk control still renders for.
fn pluralize_keys(count: usize) -> String {
    if count == 1 {
        "1 key".to_string()
    } else {
        format!("{count} keys")
    }
}

/// The badge that says WHY a row outranks the process environment.
///
/// Two wordings, because they are two different claims and only one of them is
/// about a person: an admin edit is a decision somebody made and this build
/// recorded, while an upgrade pin is this build saying it cannot tell. Calling
/// the second one an admin edit would be the same class of untruth the boot
/// WARN exists to avoid.
fn pin_badge(pin: variables::Pin) -> Markup {
    let (label, title) = match pin {
        variables::Pin::AdminEdit => (
            "Edited here",
            "An admin edited this through the admin UI, so the process environment no \
             longer sets it.",
        ),
        variables::Pin::PreUpgrade => (
            "Pinned at upgrade",
            "Kept when this deployment upgraded: the stored value predates edit tracking \
             and differed from the environment, so no admin edit can be proved either way.",
        ),
    };
    html! {
        span title=(title) {
            (Badge::new(BadgeVariant::Secondary).render(html! { (label) }))
        }
    }
}

/// Whether the page offers a delete control for `key`, given the set of
/// shared vars this build still declares.
///
/// Mirrors `ops::delete_variable`'s refusals exactly, so the page never
/// renders a button that could only produce an error: the JWT signing secret
/// is never deletable, and a shared var is deletable only when nothing seeds it
/// again: once it is no longer declared, or as a secret for the first
/// administrator.
fn key_is_deletable(key: &str, declared_shared: &std::collections::HashSet<String>) -> bool {
    key != crate::blocks::auth::JWT_SECRET_KEY
        && (!declared_shared.contains(key) || crate::config_vars::is_first_admin_secret(key))
}

/// The shared keys this build declares, for [`key_is_deletable`]. Built once
/// per render rather than per row — `shared_config_vars()` allocates.
fn declared_shared_keys() -> std::collections::HashSet<String> {
    crate::config_vars::shared_config_vars()
        .into_iter()
        .map(|v| v.key)
        .collect()
}

/// One collapsible group of variables: the shared platform config, one
/// block's declared config, or the stored rows nothing declares.
struct VarGroup {
    /// The group's heading.
    title: Markup,
    /// Who may read and write these keys (WRAP), under the heading.
    access: Markup,
    /// Drawn open: the shared config, which every block reads, and the
    /// unowned rows, which are there to be cleaned up.
    open: bool,
    rows: Vec<Vec<Markup>>,
    /// How many of the rows an admin edited here, and how many the upgrade
    /// pinned — the summary a closed group still shows.
    edited: usize,
    pinned: usize,
}

/// Another block's grant on a block's variables, in words: "impresspress/admin
/// can read and write". The grantee is a block name, written as it is.
fn grant_badge(grantee: &str, write: wafer_block::GrantWrite) -> Markup {
    Badge::new(BadgeVariant::Secondary).render(html! {
        (grantee)
        (match write {
            wafer_block::GrantWrite::Full => " can read and write",
            wafer_block::GrantWrite::Append => " can append",
            wafer_block::GrantWrite::None => " can read",
        })
    })
}

/// Every variable on one page, grouped by who owns it.
///
/// Collapsible groups rather than one flat table, because the owner is what
/// decides who may read and write a key (each group carries its WRAP access
/// line once instead of on every row) and the shared config is what an
/// operator edits most: it opens drawn open, and the per-block groups closed
/// behind a one-line "N variables · M edited here" summary, which keeps the
/// page a screen tall instead of ten. Finding one key whatever its owner — the
/// job the flat "All Variables" tab did — is the search box's
/// ([`VAR_FILTER_JS`]). Every stored row appears in exactly one group: a key
/// no block or shared declaration names falls to "Unowned".
///
/// The rows and `offer_reset` are the caller's — see [`settings_body`],
/// which takes each exactly once for the whole page. The rows arrive already
/// read: a failed read never reaches here, because [`settings_body`] answers
/// it instead. Nothing may fall back to the declared vars and their
/// defaults: a declared var reads as "at its default, not pinned", so a failed
/// read would tell the operator every value they set is gone.
fn variable_groups(
    ctx: &dyn Context,
    all_vars: &[variables::VariableRow],
    offer_reset: bool,
) -> Markup {
    let blocks = ctx.registered_blocks();
    let shared_vars = crate::config_vars::shared_config_vars();
    let declared_shared = declared_shared_keys();

    let var_map: std::collections::HashMap<String, StoredVar> = all_vars
        .iter()
        .map(|row| {
            (
                row.key.clone(),
                StoredVar {
                    value: row.value.clone(),
                    sensitive_flag: i64::from(row.sensitive),
                    pin: variables::pin_of(row),
                },
            )
        })
        .collect();

    // A stored row whose key is not declared is unowned.
    let declared = ops::declared_vars(ctx);

    // Grants keyed by exact resource pattern, built once, so each block's
    // access line is an O(1) lookup per config key rather than a
    // `blocks × grants × config_keys` walk per render.
    let mut grants_by_resource: std::collections::HashMap<
        String,
        Vec<(&str, wafer_block::GrantWrite)>,
    > = std::collections::HashMap::new();
    for grant_block in blocks {
        for grant in &grant_block.grants {
            grants_by_resource
                .entry(grant.resource.clone())
                .or_default()
                .push((grant.grantee.as_str(), grant.write));
        }
    }

    let pins_of = |keys: &mut dyn Iterator<Item = &str>| {
        let mut edited = 0;
        let mut pinned = 0;
        for key in keys {
            match var_map.get(key).and_then(|v| v.pin) {
                Some(variables::Pin::AdminEdit) => edited += 1,
                Some(variables::Pin::PreUpgrade) => pinned += 1,
                None => {}
            }
        }
        (edited, pinned)
    };

    let mut groups: Vec<VarGroup> = Vec::new();
    if !shared_vars.is_empty() {
        let (edited, pinned) = pins_of(&mut shared_vars.iter().map(|v| v.key.as_str()));
        groups.push(VarGroup {
            title: html! { "Shared platform config" },
            access: html! { "Any block can read. Only admin can write." },
            open: true,
            rows: shared_vars
                .iter()
                .map(|var| config_var_row(var, &var_map, offer_reset, &declared_shared))
                .collect(),
            edited,
            pinned,
        });
    }
    for block in blocks.iter().filter(|b| !b.config_keys.is_empty()) {
        let (edited, pinned) = pins_of(&mut block.config_keys.iter().map(|v| v.key.as_str()));
        groups.push(VarGroup {
            title: html! { code { (block.name) } },
            access: html! {
                "Owner: " code { (block.name) } " \u{2014} admin can read and write all."
                @for ck in &block.config_keys {
                    @for resource in [ck.key.clone(), format!("{}*", ck.key)] {
                        @if let Some(matches) = grants_by_resource.get(&resource) {
                            @for (grantee, write) in matches {
                                @if *grantee != block.name {
                                    " "
                                    (grant_badge(grantee, *write))
                                }
                            }
                        }
                    }
                }
            },
            open: false,
            rows: block
                .config_keys
                .iter()
                .map(|var| config_var_row(var, &var_map, offer_reset, &declared_shared))
                .collect(),
            edited,
            pinned,
        });
    }
    let unowned: Vec<&variables::VariableRow> = all_vars
        .iter()
        .filter(|row| !declared.contains_key(&row.key))
        .collect();
    if !unowned.is_empty() {
        let (edited, pinned) = pins_of(&mut unowned.iter().map(|row| row.key.as_str()));
        groups.push(VarGroup {
            title: html! { "Unowned variables" },
            access: html! {
                "Stored, but declared by no block: legacy or hand-made settings nothing reads."
            },
            open: true,
            rows: unowned
                .iter()
                .map(|row| {
                    let key = row.key.as_str();
                    var_row(&VarRow {
                        key,
                        name: None,
                        value: ValueState::resolve(key, &row.value, i64::from(row.sensitive)),
                        default: None,
                        auto_generate: false,
                        description: &row.description,
                        warning: &row.warning,
                        // Every row here exists in the database by definition
                        // — that is what "unowned" means — so these are the
                        // rows an operator needs to be able to remove. A
                        // declared shared var cannot reach this group
                        // (`declared` covers it), so a
                        // `WAFER_RUN_SHARED__*` row here is stale and
                        // removable; only the JWT secret is kept.
                        deletable: key != crate::blocks::auth::JWT_SECRET_KEY,
                        declared: false,
                        pin: variables::pin_of(row),
                        offer_reset,
                    })
                })
                .collect(),
            edited,
            pinned,
        });
    }

    html! {
        @if groups.is_empty() {
            (components::empty_state(
                icons::settings(),
                "No variables are set",
                "Variables that blocks declare, and any you add, are listed here.",
                None,
            ))
        }
        @for group in groups {
            (super::group_fold(
                "variable",
                group.open,
                group.title,
                html! {
                    (group.rows.len())
                    @if group.rows.len() == 1 { " variable" } @else { " variables" }
                    @if group.edited > 0 { " \u{b7} " (group.edited) " edited here" }
                    @if group.pinned > 0 { " \u{b7} " (group.pinned) " pinned at upgrade" }
                },
                html! {
                    p .group-fold__lead { (group.access) }
                    (components::DataTable::new(&VAR_COLUMNS).rows(group.rows.into_iter().map(components::TableRow::new).collect()).render())
                },
            ))
        }
    }
}

/// POST /b/admin/variables -- create a new variable
pub async fn handle_create_variable(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> OutputStream {
    let bytes = match input.collect_to_bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return OutputStream::error(e),
    };
    let body = parse_form_body(&bytes);

    let key = body.get("key").map(|s| s.as_str()).unwrap_or("");
    let value = body.get("value").map(|s| s.as_str()).unwrap_or("");
    let description = body.get("description").map(|s| s.as_str());
    // Absent means sensitive, same as the JSON API. The modal always posts an
    // explicit value (a hidden `0` that a checked box overrides with `1`), so
    // "absent" here is a post that bypassed the form, and it fails safe.
    let sensitive = body
        .get("sensitive")
        .map(|value| crate::config_vars::is_truthy(value));

    // Key rule, URL/SSRF validation (the SSR path previously had none),
    // audit-log write, and the create live in the shared ops layer.
    if let Err(refusal) =
        ops::create_variable(ctx, msg, key, value, None, description, sensitive).await
    {
        // From the modal, a refusal about a field is the form again with the
        // sentence under that field, swapped over the form that was sent. A
        // request from anywhere else, or a failure no field caused, gets the
        // status the JSON API answers.
        return match refusal.field_error() {
            Some(error) if ui::is_htmx(msg) => {
                let form = create_variable_form(&CreateVarForm {
                    key,
                    value,
                    description: description.unwrap_or_default(),
                    sensitive: sensitive.unwrap_or(ops::CREATE_SENSITIVE_UNSAID),
                    error: Some(error),
                });
                crate::http::ResponseBuilder::new()
                    .set_header("HX-Retarget", "#create-var-form")
                    .set_header("HX-Reswap", "outerHTML")
                    .body(form.into_string().into_bytes(), "text/html; charset=utf-8")
            }
            _ => refusal.into_response(),
        };
    }

    // The whole settings body, for the form's `hx-target="#content"` — the
    // shell's body, which is what an htmx request to a shelled page answers
    // (the edit modal's form swaps the same answer into the same target). The
    // form used to target `#variables-content`, one tab's table, so a created
    // variable drew the settings page — nav, tabs, modal and all — inside its
    // own table.
    super::settings::settings_page_closing_modal(
        ctx,
        msg,
        "variables",
        "Variable created",
        CREATE_MODAL_ID,
    )
    .await
}

/// `GET /b/admin/variables/{key}/edit` -- return modal edit form content, for
/// every key the page lists: one with a stored row, and one that is only
/// declared, whose form opens empty. `{key}` is read only as the route table
/// bound it.
pub async fn handle_edit_variable_form(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let key = msg.var("key");
    let var = match KnownVar::load(ctx, key).await {
        Ok(var) if var.exists() => var,
        Ok(_) => return err_not_found("Variable not found"),
        Err(e) => return crud::db_error_internal(e, "Database error"),
    };
    let form = edit_variable_form(&EditVarForm {
        key,
        var: &var,
        value: var.stored_value(),
        description: var.description(),
        // Checked on the EFFECTIVE flag, not the stored one: a legacy row an
        // older build stored unflagged for a required key would otherwise
        // read as unchecked under a hint saying it is always sensitive.
        sensitive: var.is_masked(key),
        error: None,
    });
    ui::html_response_opening_modal(
        components::modal(EDIT_MODAL_ID, "Edit variable", form),
        EDIT_MODAL_ID,
    )
}

/// What the Edit variable form holds: the variable as stored when it opens,
/// and what the operator submitted, plus the refusal, when
/// [`handle_update_variable`] answers with the form again.
struct EditVarForm<'a> {
    key: &'a str,
    var: &'a KnownVar,
    /// The stored or submitted value, in the page unless
    /// [`Self::withholds_value`].
    value: &'a str,
    description: &'a str,
    /// The Sensitive box: as stored, or as submitted. How Value is drawn is
    /// [`Self::withholds_value`]'s to say, not this.
    sensitive: bool,
    /// Why the value was refused.
    error: Option<&'a str>,
}

impl EditVarForm<'_> {
    /// Whether Value is drawn masked and blank instead of holding `value`.
    ///
    /// A refused form comes back as it was sent, plus the sentence. All it may
    /// leave out is a value SEC-060 keeps out of the page, because a
    /// `type="password"` input masks the glyphs and not the bytes: any value of
    /// a variable that is masked already, and one TYPED into a plain variable
    /// that the same save makes sensitive. An empty value has nothing to hide,
    /// so a plain variable's cleared field comes back cleared, whatever the
    /// Sensitive box says; drawn as withheld, it would turn the clear into
    /// "keep the stored value".
    fn withholds_value(&self) -> bool {
        self.var.is_masked(self.key) || (self.sensitive && !self.value.is_empty())
    }
}

/// The hidden field by which the Edit variable form says that it drew Value
/// blank without that being the value it stands for: a value is withheld
/// ([`EditVarForm::withholds_value`]), or none is stored. Value sent back empty
/// then means it was not touched. [`handle_update_variable`] reads it by
/// presence.
const BLANK_VALUE_KEEPS: &str = "value_blank_keeps";

/// The Edit variable form, inside the modal [`handle_edit_variable_form`]
/// answers with, and in place of itself when [`handle_update_variable`]
/// refuses the value (as [`create_variable_form`] does for a create).
fn edit_variable_form(form: &EditVarForm<'_>) -> Markup {
    let key = form.key;
    let var = form.var;
    let is_set = !var.stored_value().is_empty();
    let withheld = form.withholds_value();
    let blank_keeps = withheld || var.stored.is_none();
    let key_hint = var.declared.is_some() && !form.description.is_empty();
    let warning = var.warning();
    let default_note = var
        .declared
        .as_ref()
        .and_then(|declared| default_note(&declared.default, declared.auto_generate));
    // A key the storage rule requires cannot be unflagged; show the control as
    // set-and-locked rather than offering a change that would be refused.
    let required_sensitive = crate::config_vars::is_sensitive_for_storage(key);
    // Presence only, never the content: enough for the placeholder to tell a
    // configured secret from an unset one without publishing either.
    let masked_placeholder = if is_set {
        format!("{} (set)", ops::MASKED_VALUE)
    } else {
        "Not configured".to_string()
    };
    let value_describedby = match (default_note.is_some(), form.error.is_some()) {
        (true, true) => Some("edit-value-default edit-value-error"),
        (true, false) => Some("edit-value-default"),
        (false, true) => Some("edit-value-error"),
        (false, false) => None,
    };
    html! {
        form #edit-var-form hx-put={"/b/admin/variables/" (url_path_encode(key))} hx-target="#content" {
            div .form-group {
                label .form-label for="edit-key" { "Key" }
                // Read-only, not disabled: it stays focusable and
                // readable (a disabled field is skipped by the keyboard
                // and drawn below text contrast). It has no `name`, so it
                // is never posted; the key is the URL's.
                input .form-input #edit-key type="text" value=(key) readonly
                    aria-describedby=[key_hint.then_some("edit-key-hint")];
                // A declared variable is described by its declaration
                // ([`KnownVar::description`]), so there is nothing to edit.
                @if key_hint {
                    p .form-hint #edit-key-hint { (form.description) }
                }
            }
            div .form-group {
                label .form-label for="edit-value" { "Value" }
                @if blank_keeps {
                    input type="hidden" name=(BLANK_VALUE_KEEPS) value="1";
                }
                @if withheld {
                    // The placeholder says whether a value is stored.
                    (components::SecretInput {
                        id: "edit-value",
                        name: "value",
                        placeholder: &masked_placeholder,
                        reveal_label: "Show value",
                        describedby: value_describedby,
                        required: false,
                        invalid: form.error.is_some(),
                    }.render())
                    @if is_set {
                        p .form-hint {
                            "Leave blank to keep the stored value. Typing a new one replaces it."
                        }
                    }
                } @else {
                    input .form-input type="text" #edit-value name="value" value=(form.value)
                        aria-invalid=[form.error.map(|_| "true")]
                        aria-describedby=[value_describedby]
                        autofocus[form.error.is_some()];
                }
                @if let Some(note) = default_note {
                    p .form-hint .cell-wrap #edit-value-default { (note) }
                }
                @if let Some(message) = form.error {
                    p .form-error #edit-value-error role="alert" { (message) }
                }
            }
            @if var.declared.is_none() {
                div .form-group {
                    label .form-label for="edit-desc" { "Description" }
                    input .form-input type="text" #edit-desc name="description" value=(form.description);
                }
            }
            div .form-group {
                label .form-checkbox {
                    // A hidden field carries the answer and the checkbox
                    // overrides it, exactly as the Add variable modal does:
                    // `parse_form_body` keeps the LAST value for a repeated
                    // key, so `sensitive` is always posted and the handler
                    // never has to guess whether the field was on the form.
                    //
                    // A DISABLED checkbox is not serialized — not by
                    // `FormData`, not by htmx's `shouldInclude` — so for a
                    // required key the hidden field must already say `1`;
                    // a `0` there would post an unflag the ops guard refuses,
                    // and drop the rest of the edit with it.
                    @if required_sensitive {
                        input type="hidden" name="sensitive" value="1";
                        input type="checkbox" name="sensitive" value="1" checked disabled;
                    } @else {
                        input type="hidden" name="sensitive" value="0";
                        input type="checkbox" name="sensitive" value="1" checked[form.sensitive];
                    }
                    span { "Sensitive — mask this value in listings and keep it out of exports" }
                }
                @if required_sensitive {
                    p .form-hint {
                        "This variable is always sensitive: its declaration, or its \
                         _SECRET/_KEY name, requires it."
                    }
                }
            }
            @if !warning.is_empty() {
                div .var-warning-banner {
                    (ui::icons::triangle_alert()) (warning)
                }
            }
            (components::modal_footer(html! {
                (components::modal_cancel())
                (components::Action::primary("Save", components::ActionTarget::Submit { form: None }).render())
            }))
        }
    }
}

/// The Add variable modal's element id: its trigger's `data-modal-target`,
/// and what a landed create closes.
const CREATE_MODAL_ID: &str = "create-var";

/// The edit modal's element id: what [`handle_edit_variable_form`] renders
/// the `<dialog>` with and asks chrome.js to open.
const EDIT_MODAL_ID: &str = "edit-var";

/// The element id of the Edit button on `key`'s row: chrome.js finds the
/// opener again by it once the Save has re-rendered `#content`. Only an
/// [`editable`] key gets the button, and an editable key is uppercase letters,
/// digits and underscores, so it is a valid id as it stands.
fn edit_opener_id(key: &str) -> String {
    format!("edit-var-open-{key}")
}

/// `PUT`/`PATCH /b/admin/variables/{key}` -- update variable value (the row
/// is declared `PATCH`; the edit form sends `PUT`, which maps to the same
/// `update` action). `{key}` is read only as the route table bound it.
pub async fn handle_update_variable(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> OutputStream {
    let var_key = msg.var("key");
    let bytes = match input.collect_to_bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return OutputStream::error(e),
    };
    let body = parse_form_body(&bytes);

    // Through `crud::db_error_internal` rather than `err_internal`, for the
    // reason `ops::stored_sensitive_flag`'s sibling read gives: this read names
    // its own table, so a `NotFound` really is a 500 — but a WRAP refusal is a
    // 403 and a quota a 429, and flattening those into "Internal server error"
    // is the drift `tests/error_door.rs` exists to stop.
    let var = match KnownVar::load(ctx, var_key).await {
        Ok(var) => var,
        Err(e) => return crud::db_error_internal(e, "Database error"),
    };

    let value = body.get("value").map(|s| s.as_str());
    let description = body.get("description").map(|s| s.as_str());
    // Present whenever the surface offers the control — the edit modal always
    // posts it, hidden field plus checkbox. Absent means the caller is not
    // editing the flag, and the stored one is left alone.
    let sensitive = body
        .get("sensitive")
        .map(|value| crate::config_vars::is_truthy(value));
    let sensitive_as_submitted = sensitive.unwrap_or_else(|| var.is_masked(var_key));

    // Whether an empty `value` means "leave the value alone" rather than
    // "store nothing". Leaving it alone reaches `ops::update_variable` as an
    // absent value: a stored variable keeps its value and lands the rest of
    // the edit, and one with nothing stored is refused for want of a value.
    //
    // The edit form says so itself, with [`BLANK_VALUE_KEEPS`]: only the form
    // knows how it drew the field, and the Sensitive box can be toggled after
    // that. A cleared plain field is redrawn without it, so a refused clear
    // stays a clear when it is sent again. The field is the client's to send,
    // and honouring it is safe: all it can do is stop this request from writing
    // an empty value.
    //
    // Without it, the variable as it stands decides, never the submitted flag:
    //   * masked (the stored flag, or the key itself): left alone. Its reader
    //     never saw the value, so empty is not a request to clear it.
    //   * stored and not masked: an explicit clear, stored as empty.
    //   * nothing stored: left alone, so refused, when the key itself is
    //     masked; otherwise a row holding the empty value is created.
    // `ops::update_variable` refuses the last two when the same request makes
    // the variable sensitive.
    let stored_flag = var
        .stored
        .as_ref()
        .map_or(0, |row| i64::from(row.sensitive));
    let blank_keeps =
        body.contains_key(BLANK_VALUE_KEEPS) || ops::is_sensitive_key(var_key, stored_flag);

    // Sensitive-empty guard, the masked-round-trip refusal, URL/SSRF
    // validation, audit-log write, and the upsert live in the shared ops
    // layer. A literal `MASKED_VALUE` is deliberately NOT dropped here: this
    // form never renders it, so one arriving was typed, and the operator gets
    // the same refusal the JSON API gives rather than a silent no-op reported
    // as a save.
    let update = ops::VariableUpdate {
        value: value.filter(|value| !(blank_keeps && value.is_empty())),
        description,
        sensitive,
    };
    if let Err(refusal) = ops::update_variable(ctx, msg, var_key, update).await {
        // From the modal, a refused value is the form again with the sentence
        // under Value, otherwise as it was sent but for a value it must
        // withhold ([`EditVarForm::withholds_value`]). Anything else gets the
        // status the JSON API answers.
        return match refusal.field_error() {
            Some((ops::VariableField::Value, message)) if ui::is_htmx(msg) => {
                let form = edit_variable_form(&EditVarForm {
                    key: var_key,
                    var: &var,
                    value: value.unwrap_or_default(),
                    description: description.unwrap_or_else(|| var.description()),
                    sensitive: sensitive_as_submitted,
                    error: Some(&message),
                });
                crate::http::ResponseBuilder::new()
                    .set_header("HX-Retarget", "#edit-var-form")
                    .set_header("HX-Reswap", "outerHTML")
                    .body(form.into_string().into_bytes(), "text/html; charset=utf-8")
            }
            _ => refusal.into_response(),
        };
    }

    super::settings::settings_page_closing_modal(
        ctx,
        msg,
        "variables",
        "Variable updated",
        EDIT_MODAL_ID,
    )
    .await
}

/// `POST /b/admin/variables/{key}/reset-to-environment` — the Variables page's
/// row control for handing a key back to the process environment.
///
/// The UI half of the recovery route the boot WARN names. Neither of the
/// controls already on this page can do it: delete refuses a declared shared
/// var, and an edit re-stamps ownership.
pub async fn handle_reset_variable_to_environment(
    ctx: &dyn Context,
    msg: &Message,
) -> OutputStream {
    let key = msg.var("key");
    if let Err(out) = ops::reset_variable_to_environment(ctx, msg, key).await {
        return out;
    }
    // The stored value is deliberately left in place; only the next boot
    // re-seeds it from the environment. Saying so avoids the obvious
    // misreading of a control called "reset".
    ui::html_response_with_toast(
        html! {},
        "Handed back to the environment — the stored value is replaced on the next restart",
        "success",
    )
}

/// `POST /b/admin/variables/reset-pinned-at-upgrade` — the Variables page's
/// bulk control for handing back every key the one-time upgrade transition
/// pinned.
///
/// Takes no key: which rows qualify is `ops::release_keys_pinned_at_upgrade`'s
/// to decide, and the type it decides with is what keeps an admin-edited row
/// out of reach. A body or a path variable here would be the widenable filter
/// that design exists to avoid.
///
/// Reports ZERO as a success rather than an error. The page only renders the
/// control when the count is non-zero, so reaching this with nothing to do has
/// three causes and none of them is a failure: the page went stale because
/// another admin released the keys; this admin released them from the per-row
/// controls beside them; or every selected key was skipped at write time by
/// `ops::ReleaseGuard::StillPinnedAtUpgrade`, which is the action working
/// exactly as intended. Saying so beats an error the operator cannot act on.
///
/// A PARTIAL skip needs no special case either: `released` is what actually
/// moved, so the toast counts that rather than what was selected.
pub async fn handle_reset_variables_pinned_at_upgrade(
    ctx: &dyn Context,
    msg: &Message,
) -> OutputStream {
    let released = match ops::release_keys_pinned_at_upgrade(ctx, msg).await {
        Ok(released) => released,
        Err(out) => return out,
    };
    // The stored values are deliberately left in place; only the next boot
    // re-seeds them from the environment. Same wording as the per-key toast,
    // because it is the same promise.
    let toast = if released.is_empty() {
        "No keys are pinned at upgrade — nothing to hand back".to_string()
    } else {
        format!(
            "Handed {} back to the environment — the stored values are replaced on the next \
             restart",
            pluralize_keys(released.len())
        )
    };
    ui::html_response_with_toast(html! {}, &toast, "success")
}

/// `DELETE /b/admin/variables/{key}` — the Variables page's delete row control.
///
/// The page had no delete affordance at all before this: a variable could only
/// be removed by calling `DELETE /b/admin/api/settings/{key}` by hand, which
/// is not a thing an operator can be expected to discover.
///
/// The shared-key guard, the delete and the audit row live in
/// `ops::delete_variable`, shared with that JSON surface, so the two cannot
/// drift on what they refuse.
///
/// Answers the re-rendered settings body for the control's `#content`
/// target, the way [`handle_update_variable`] does: a declared key's row
/// outlives its stored override (it shows the default again), so an empty
/// swap of the row would have removed a row that is still there.
pub async fn handle_delete_variable(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let key = msg.var("key");
    if let Err(out) = ops::delete_variable(ctx, msg, key).await {
        return out;
    }
    let boot_provided = ctx.config_get(key).is_some();
    // The row is gone — but an env-provided or auto-generated key is ALSO in
    // the boot map, which `blocks::config`'s read order falls back to when the
    // table holds no row. For those the value keeps being served and the row
    // is written again on the next boot, so reporting a flat "deleted" would
    // be untrue in exactly the case an operator is most likely to be trying to
    // turn something off.
    //
    // A declared key's row stays, so what went is its stored value, and the
    // toast says what the key reads now.
    let toast = match (is_declared(ctx, key), boot_provided) {
        (true, true) => {
            format!("Stored value of {key} removed — a boot-provided value is in effect")
        }
        (true, false) => format!("Stored value of {key} removed — it is back to its default"),
        (false, true) => "Variable deleted — a boot-provided value is still in effect".to_string(),
        (false, false) => "Variable deleted".to_string(),
    };
    // The whole settings body, for the control's `hx-target="#content"`: a
    // declared key's row stays, now at its default, and an unowned one goes.
    super::settings::settings_page_with_toast(ctx, msg, "variables", &toast).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grant reads as a sentence that opens with the grantee's block name,
    /// which the label guard reads as a value, not a lowercase first word.
    #[test]
    fn a_grant_badge_is_a_sentence_after_the_block_name() {
        for (write, text) in [
            (
                wafer_block::GrantWrite::Full,
                "impresspress/admin can read and write",
            ),
            (
                wafer_block::GrantWrite::Append,
                "impresspress/admin can append",
            ),
            (wafer_block::GrantWrite::None, "impresspress/admin can read"),
        ] {
            let html = grant_badge("impresspress/admin", write).into_string();
            let labels = crate::test_support::dom::ui_labels(&html);
            assert_eq!(labels, vec![("badge", text.to_string())], "{html}");
            assert!(crate::test_support::case::is_sentence_case(text), "{text}");
        }
    }
    use crate::{
        config_vars::{APP_NAME_KEY, AUTH_HEADLINE_KEY},
        test_support::{admin_msg, output_html, TestContext},
    };

    /// The page answers a failed read with the error page, instead of listing
    /// every declared var at its default, unpinned — which tells the operator
    /// every value they set is gone.
    #[tokio::test]
    async fn a_failed_read_is_the_error_page_not_the_defaults() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID)
            .break_reads();

        {
            let mut msg = crate::blocks::admin::test_support::routed(admin_msg(
                "retrieve",
                "/b/admin/settings/variables",
            ));
            msg.set_meta("http.header.accept", "text/html");
            let parts = wafer_block::http_codec::collect_http_response(
                crate::blocks::admin::pages::settings::settings_page(&ctx, &msg, "variables").await,
            )
            .await;
            let html = String::from_utf8_lossy(&parts.body);
            assert_eq!(parts.status, 500, "{html}");
            assert!(
                !html.contains(APP_NAME_KEY),
                "a declared var rendered from its default: {html}"
            );
        }
    }

    /// Serialize a rendered form the way a BROWSER would, so a test posts what
    /// a real submit posts.
    ///
    /// Two rules carry the weight, and both are why an ops-layer test cannot
    /// stand in for this one: a `disabled` control is never serialized (not by
    /// `FormData`, not by htmx's `shouldInclude`), and an unchecked checkbox
    /// posts nothing. A hidden field with the same `name` is what carries the
    /// answer in either case — the pattern both variable modals use.
    pub(super) fn serialize_form(html: &str) -> std::collections::HashMap<String, String> {
        let mut out = std::collections::HashMap::new();
        for tag in html.split("<input").skip(1) {
            let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
            if tag.contains("disabled") {
                continue;
            }
            let is_checkbox = tag.contains(r#"type="checkbox""#);
            if is_checkbox && !tag.contains("checked") {
                continue;
            }
            let attr = |name: &str| -> Option<String> {
                let pat = format!("{name}=\"");
                let i = tag.find(&pat)? + pat.len();
                let rest = &tag[i..];
                Some(rest[..rest.find('"')?].to_string())
            };
            if let (Some(name), value) = (attr("name"), attr("value")) {
                // Later fields win, matching `parse_form_body`'s last-value rule.
                out.insert(name, value.unwrap_or_default());
            }
        }
        out
    }

    pub(super) fn urlencode_form(fields: &std::collections::HashMap<String, String>) -> Vec<u8> {
        fields
            .iter()
            .map(|(k, v)| {
                format!(
                    "{}={}",
                    crate::util::urlencode(k),
                    crate::util::urlencode(v)
                )
            })
            .collect::<Vec<_>>()
            .join("&")
            .into_bytes()
    }

    /// Editing a REQUIRED-sensitive variable through the modal must work.
    ///
    /// The modal's Sensitive checkbox is `disabled` for such a key, so a
    /// browser posts nothing for it; the hidden field beside it has to already
    /// say `1`. It said `0` under a separate presence marker, so the form
    /// posted "not sensitive", `update_variable` refused the unflag, and the
    /// admin's value edit was dropped with a 400 — on exactly the keys that
    /// most need the edit path, including `WAFER_RUN__AUTH__JWT_SECRET`, which
    /// `reject_runtime_owned_key` deliberately leaves rotatable.
    ///
    /// Drives the real path: render the modal, serialize it as a browser
    /// would, post that.
    #[tokio::test]
    async fn a_required_sensitive_variable_can_be_edited_through_the_modal() {
        for key in [
            crate::blocks::auth::JWT_SECRET_KEY,
            crate::blocks::auth_ui::OAUTH_GITHUB_CLIENT_SECRET_KEY,
        ] {
            let ctx = TestContext::with_admin()
                .await
                .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
            assert!(
                crate::config_vars::is_sensitive_for_storage(key),
                "{key} must be required-sensitive for this test to mean anything"
            );
            variables::insert(
                &ctx,
                variables::NewVariable {
                    key: key.to_string(),
                    value: "old-secret".to_string(),
                    name: String::new(),
                    description: String::new(),
                    warning: String::new(),
                    sensitive: true,
                    updated_by: String::new(),
                    block: variables::block_for_key(key),
                },
            )
            .await
            .expect("seed the row");

            let msg = crate::blocks::admin::test_support::routed(admin_msg(
                "retrieve",
                &format!("/b/admin/variables/{key}/edit"),
            ));
            let html = output_html(handle_edit_variable_form(&ctx, &msg).await).await;

            let mut fields = serialize_form(&html);
            assert_eq!(
                fields.get("sensitive").map(String::as_str),
                Some("1"),
                "a browser must post sensitive=1 for a required key, since the \
                 checkbox is disabled and not serialized: {html}"
            );
            let rotated = "a rotated secret of 32 bytes or more";
            fields.insert("value".to_string(), rotated.to_string());

            let put = crate::blocks::admin::test_support::routed(admin_msg(
                "update",
                &format!("/b/admin/variables/{key}"),
            ));
            let out = handle_update_variable(
                &ctx,
                &put,
                InputStream::from_bytes(urlencode_form(&fields)),
            )
            .await;
            let _ = output_html(out).await;

            let row = variables::get_by_key(&ctx, key)
                .await
                .expect("get")
                .expect("row");
            assert_eq!(
                row.value, rotated,
                "the admin's edit to {key} must land, not be dropped by the masking guard"
            );
            assert!(row.sensitive, "and the key stays masked");
        }
    }

    /// A required key whose stored row is still UNFLAGGED must render masked.
    ///
    /// That is the row `repair_sensitive_flags` exists for, seen on a
    /// deployment that has not rebooted since the upgrade — on Cloudflare, one
    /// that has had no `/_deploy/init`. Reading the checkbox and the input type
    /// off the stored flag put the secret in a plain text field directly under
    /// a hint saying the variable is always sensitive.
    #[tokio::test]
    async fn an_unrepaired_required_row_still_renders_masked() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let key = crate::blocks::auth::JWT_SECRET_KEY;

        // `into_row` would flag it on the way in, which is the whole point —
        // this is a row an OLDER build left behind. The fixture lives in
        // `test_support` so no block file names the variables table.
        variables::seed_row_with_flag(&ctx, key, "legacy-secret", 0).await;

        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "retrieve",
            &format!("/b/admin/variables/{key}/edit"),
        ));
        let html = output_html(handle_edit_variable_form(&ctx, &msg).await).await;

        assert!(
            !html.contains(r#"type="text" name="value""#),
            "an unrepaired required key must not render its secret in a plain text input: {html}"
        );
        assert!(
            html.contains(r#"type="password" name="value""#),
            "it must use the masked input: {html}"
        );
        assert!(
            html.contains(r#"type="checkbox" name="sensitive" value="1" checked disabled"#),
            "and the control must read as set-and-locked, not unchecked: {html}"
        );
    }

    /// The Variables PAGE must mask the same unrepaired row the edit modal
    /// masks.
    ///
    /// `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD` is sensitive by
    /// DECLARATION only — neither `_SECRET` nor `_KEY` — so a row an older
    /// build stored unflagged was rendered in clear in the table while the edit
    /// modal one click away rendered it masked. Whatever source settles the
    /// modal has to settle the table.
    #[tokio::test]
    async fn an_unrepaired_declaration_only_row_is_masked_in_the_table() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let key = crate::blocks::auth::config::BOOTSTRAP_ADMIN_PASSWORD_KEY;
        assert!(
            !crate::config_vars::has_sensitive_suffix(key),
            "the point of this test is a key the suffix rule cannot catch"
        );

        variables::seed_row_with_flag(&ctx, key, "hunter2", 0).await;

        let msg =
            crate::blocks::admin::test_support::routed(admin_msg("retrieve", "/b/admin/variables"));
        let html = output_html(
            crate::blocks::admin::pages::settings::settings_page(&ctx, &msg, "variables").await,
        )
        .await;

        assert!(
            html.contains(key),
            "the row must be on the page at all, or this test proves nothing: {html}"
        );
        assert!(
            !html.contains("hunter2"),
            "the Variables page rendered an unrepaired bootstrap password in clear: {html}"
        );
    }

    /// Render the Variables page the way `Route::SettingsVariablesPage`
    /// dispatches it, over a context that does or does not claim a process
    /// environment.
    ///
    /// `settings_page(ctx, msg, "variables")` is verbatim what `mod.rs`'s
    /// dispatch arm calls, which is the point: a helper that emits a control
    /// proves nothing about whether the page ever calls that helper, and the
    /// missing markup this test exists for was exactly that gap.
    async fn variables_page_html(ctx: &TestContext) -> String {
        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "retrieve",
            "/b/admin/settings/variables",
        ));
        output_html(
            crate::blocks::admin::pages::settings::settings_page(ctx, &msg, "variables").await,
        )
        .await
    }

    /// An admin context on a deployment that boots from a process environment,
    /// holding one pinned declared key.
    async fn ctx_with_a_pinned_key(key: &str, has_process_env: bool) -> TestContext {
        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        if has_process_env {
            ctx.set_config(variables::HAS_PROCESS_ENV_CONFIG_KEY, "1");
        }
        // Through the real admin surface, which is what stamps the pin.
        let msg = admin_msg("update", "/admin/settings");
        let value = "an admin's choice, long enough for a token secret";
        assert!(
            ops::create_variable(&ctx, &msg, key, value, None, None, Some(false))
                .await
                .is_ok(),
            "the fixture's admin create must land"
        );
        assert!(
            variables::is_pinned(
                &variables::get_by_key(&ctx, key)
                    .await
                    .expect("get")
                    .expect("row")
            ),
            "the fixture has to leave the row pinned or the test proves nothing"
        );
        ctx
    }

    /// THE MISSING AFFORDANCE. The boot WARN and the reset toast both tell an
    /// operator to use "Reset to environment" on the admin Variables page —
    /// and no markup rendered it. The handler, both routes and their route-table
    /// tests all existed; the button did not.
    ///
    /// Asserted on the page the operator actually lands on
    /// (`/b/admin/settings/variables`), for a
    /// declared shared key, because that is where a pinned
    /// `WAFER_RUN_SHARED__*` row is shown.
    #[tokio::test]
    async fn the_variables_page_offers_the_reset_control_for_a_pinned_key() {
        let key = APP_NAME_KEY;
        let ctx = ctx_with_a_pinned_key(key, true).await;

        {
            let html = variables_page_html(&ctx).await;
            assert!(
                html.contains(key),
                "the row must be on the page at all, or this proves nothing: {html}"
            );
            assert!(
                html.contains(&format!(
                    r#"hx-post="/b/admin/variables/{key}/reset-to-environment""#
                )),
                "the page must offer the control the boot WARN names: {html}"
            );
            assert!(
                html.contains(&format!(r#"aria-label="Reset {key} to environment""#)),
                "an icon-only control must expose an accessible name: {html}"
            );
        }
    }

    /// A row nothing has pinned takes the environment already, so offering to
    /// hand it back would be an action with no effect.
    #[tokio::test]
    async fn an_unpinned_row_offers_no_reset_control() {
        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        ctx.set_config(variables::HAS_PROCESS_ENV_CONFIG_KEY, "1");
        variables::seed_row_with_flag(&ctx, APP_NAME_KEY, "Seeded", 0).await;

        let html = variables_page_html(&ctx).await;
        assert!(
            html.contains(APP_NAME_KEY),
            "the row must be on the page: {html}"
        );
        assert!(
            !html.contains("reset-to-environment"),
            "an unpinned row must offer no reset control: {html}"
        );
    }

    /// On a target with no process environment there is nothing to hand a key
    /// back TO.
    ///
    /// Cloudflare never calls `variables::seed_and_load` and the browser calls
    /// it with an empty batch, so the control's toast ("replaced on the next
    /// restart") would be a plain lie there. Absent marker means absent
    /// control — see `variables::HAS_PROCESS_ENV_CONFIG_KEY` for why the
    /// default is the safe side.
    #[tokio::test]
    async fn a_target_without_a_process_environment_offers_no_reset_control() {
        let key = APP_NAME_KEY;
        let ctx = ctx_with_a_pinned_key(key, false).await;

        {
            let html = variables_page_html(&ctx).await;
            assert!(html.contains(key), "the row must be on the page: {html}");
            assert!(
                !html.contains("reset-to-environment"),
                "the page must not offer to hand a key back to an environment this \
                 deployment does not have: {html}"
            );
        }
    }

    /// A pinned row the process environment can NEVER set offers no reset
    /// control.
    ///
    /// Two shapes, both reachable today:
    ///
    /// - an ad hoc key an operator created and edited. `filter_to_declared_keys`
    ///   keeps only declared keys, so nothing the environment says about it ever
    ///   reaches the seeder.
    /// - `WAFER_RUN__AUTH__JWT_SECRET`, which `reject_runtime_owned_key`
    ///   deliberately lets an admin edit — and which no `ConfigVar` declares, so
    ///   the same filter strips it from every env batch.
    ///
    /// For both, clearing the pin does nothing and the toast ("replaced on the
    /// next restart") would be false: nothing ever replaces it. Same rule as
    /// `key_is_deletable` — the page does not render a button whose action is
    /// inert.
    #[tokio::test]
    async fn a_key_the_environment_cannot_set_offers_no_reset_control() {
        for key in [
            crate::blocks::admin::fixture_keys::MY_LEGACY_THING,
            crate::blocks::auth::JWT_SECRET_KEY,
        ] {
            assert!(
                !key_can_be_seeded_from_env(key),
                "{key} must be one the env batch cannot carry, or this proves nothing"
            );
            let ctx = ctx_with_a_pinned_key(key, true).await;

            {
                let html = variables_page_html(&ctx).await;
                assert!(html.contains(key), "the row must be on the page: {html}");
                assert!(
                    !html.contains(&format!(
                        r#"hx-post="/b/admin/variables/{key}/reset-to-environment""#
                    )),
                    "{key} cannot be seeded from the environment, so the page must \
                     not offer to hand it back: {html}"
                );
            }
        }
    }

    /// The page has to say WHICH claim pins a row, because the two are not the
    /// same claim and only one of them is about a person.
    #[tokio::test]
    async fn the_page_distinguishes_an_admin_edit_from_an_upgrade_pin() {
        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        ctx.set_config(variables::HAS_PROCESS_ENV_CONFIG_KEY, "1");
        let key = APP_NAME_KEY;
        variables::seed_row_with_owner(&ctx, key, "KeptAtUpgrade", variables::PRE_UPGRADE_SENTINEL)
            .await;

        let html = variables_page_html(&ctx).await;
        assert!(
            html.contains("Pinned at upgrade"),
            "an upgrade pin must not read as an admin edit: {html}"
        );
        assert!(
            !html.contains("Edited here"),
            "and must not claim a person made a decision nobody recorded: {html}"
        );
    }

    /// The icon-only edit button must carry an accessible name derived from
    /// the row key (2026-07-11 review: 49 unlabeled icon buttons on the
    /// Variables page alone).
    #[test]
    fn var_row_edit_button_carries_accessible_name() {
        let cells = var_row(&VarRow {
            key: APP_NAME_KEY,
            name: None,
            value: ValueState::Plain("Impresspress".to_string()),
            default: None,
            auto_generate: false,
            description: "App name",
            warning: "",
            deletable: false,
            declared: false,
            pin: None,
            offer_reset: false,
        });
        let s = components::TableRow::new(cells)
            .render(&VAR_COLUMNS, None)
            .into_string();
        assert!(
            s.contains(r#"aria-label="Edit WAFER_RUN_SHARED__APP_NAME""#),
            "edit button must expose an aria-label with the row key: {s}"
        );
    }

    fn row_html(key: &str, deletable: bool) -> String {
        let cells = var_row(&VarRow {
            key,
            name: None,
            value: ValueState::Plain("v".to_string()),
            default: None,
            auto_generate: false,
            description: "d",
            warning: "",
            deletable,
            declared: false,
            pin: None,
            offer_reset: false,
        });
        components::TableRow::new(cells)
            .render(&VAR_COLUMNS, None)
            .into_string()
    }

    /// A stored row offers a delete control, and it carries an accessible
    /// name for the same reason the edit button does.
    #[test]
    fn a_deletable_row_offers_a_labelled_delete_control() {
        let s = row_html(crate::blocks::admin::fixture_keys::LEGACY_THING, true);
        assert!(
            s.contains(r#"hx-delete="/b/admin/variables/WAFER_RUN_SHARED__LEGACY_THING""#),
            "delete control must post to the row's own key: {s}"
        );
        assert!(
            s.contains(r#"aria-label="Delete WAFER_RUN_SHARED__LEGACY_THING""#),
            "icon-only delete button must expose an aria-label: {s}"
        );
    }

    /// Deleting a declared key's stored value leaves the key at its default,
    /// and the confirm says so; an undeclared row is deleted outright.
    #[tokio::test]
    async fn the_delete_confirm_says_what_a_declared_key_keeps() {
        let declared = delete_button("ACME__WIDGET__COLOR", true).into_string();
        assert!(
            declared.contains(
                "Remove the stored value of ACME__WIDGET__COLOR? It goes back to its default."
            ),
            "{declared}"
        );
        assert!(!declared.contains("cannot be undone"), "{declared}");
        let undeclared = delete_button("ACME__WIDGET__COLOR", false).into_string();
        assert!(
            undeclared.contains("Delete ACME__WIDGET__COLOR? This cannot be undone."),
            "{undeclared}"
        );

        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        assert!(is_declared(&ctx, APP_NAME_KEY));
        assert!(!is_declared(&ctx, "ACME__NOBODY__DECLARES_THIS"));
    }

    /// A row stored under a malformed key before the key rule existed is
    /// listed and deletable, says why it cannot be edited, and offers no Edit
    /// control (`ops::update_variable` would refuse the save). Its key is
    /// percent-encoded into the control's URL, not interpolated raw.
    #[test]
    fn a_legacy_malformed_row_is_deletable_but_not_editable() {
        let s = row_html("bad key!", true);
        assert!(
            s.contains(r#"hx-delete="/b/admin/variables/bad%20key%21""#),
            "the key must be percent-encoded into the URL: {s}"
        );
        assert!(
            !s.contains("/edit"),
            "no Edit control for a key no writer accepts: {s}"
        );
        assert!(
            s.contains("Not a valid variable key"),
            "the row must say why: {s}"
        );

        let valid = row_html(crate::blocks::admin::fixture_keys::LEGACY_THING, true);
        assert!(
            valid.contains(r#"hx-get="/b/admin/variables/WAFER_RUN_SHARED__LEGACY_THING/edit""#)
        );
        assert!(!valid.contains("Not a valid variable key"), "{valid}");
    }

    /// A secret for the first administrator is never stored: its row offers no
    /// Edit control, and a delete when an earlier version stored one.
    #[test]
    fn a_secret_for_the_first_administrator_is_deletable_but_not_editable() {
        use crate::blocks::auth::config::{
            BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY, BOOTSTRAP_ADMIN_TOKEN_KEY,
        };

        let declared = declared_shared_keys();
        for (key, stored) in [
            (BOOTSTRAP_ADMIN_EMAIL_KEY, true),
            (BOOTSTRAP_ADMIN_PASSWORD_KEY, false),
            (BOOTSTRAP_ADMIN_TOKEN_KEY, false),
        ] {
            assert_eq!(editable(key), stored, "{key}");
            assert_eq!(key_is_deletable(key, &declared), !stored, "{key}");
        }
    }

    /// The edit modal's form PUTs to the key percent-encoded.
    #[tokio::test]
    async fn the_edit_modal_encodes_the_key_into_its_url() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let key = "bad key!";
        variables::insert(
            &ctx,
            variables::NewVariable {
                key: key.to_string(),
                value: "v".to_string(),
                name: String::new(),
                description: String::new(),
                warning: String::new(),
                sensitive: false,
                updated_by: String::new(),
                block: None,
            },
        )
        .await
        .expect("seed a legacy row");
        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "retrieve",
            "/b/admin/variables/bad%20key%21/edit",
        ));
        let html = output_html(handle_edit_variable_form(&ctx, &msg).await).await;
        assert!(
            html.contains(r#"hx-put="/b/admin/variables/bad%20key%21""#),
            "{html}"
        );
    }

    /// Seed one sensitive row and render its edit modal, returning the HTML.
    async fn sensitive_row_modal(ctx: &TestContext, key: &str, value: &str) -> String {
        variables::insert(
            ctx,
            variables::NewVariable {
                key: key.to_string(),
                value: value.to_string(),
                name: String::new(),
                description: "before".to_string(),
                warning: String::new(),
                sensitive: true,
                updated_by: String::new(),
                block: variables::block_for_key(key),
            },
        )
        .await
        .expect("seed the row");

        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "retrieve",
            &format!("/b/admin/variables/{key}/edit"),
        ));
        output_html(handle_edit_variable_form(ctx, &msg).await).await
    }

    /// POST a serialized edit form back through the real update handler.
    async fn submit_edit(
        ctx: &TestContext,
        key: &str,
        fields: &std::collections::HashMap<String, String>,
    ) -> u16 {
        let put = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            &format!("/b/admin/variables/{key}"),
        ));
        crate::test_support::output_http_status(
            handle_update_variable(ctx, &put, InputStream::from_bytes(urlencode_form(fields)))
                .await,
        )
        .await
    }

    /// SEC-060: the edit modal must not put the stored secret in the DOM.
    ///
    /// It rendered `value=(value)` inside a `type="password"` input, which is
    /// the exact pattern `ui::settings_form::render_field` refuses: the masking
    /// is a rendering of the character glyphs, not of the bytes, so the secret
    /// is plain in page source, in devtools, in a saved page and in anything
    /// that reads the response body. Every other admin surface masks this row;
    /// one `hx-get` away it was readable in full.
    ///
    /// Asserts on what the REAL page handler emits, and on what a browser would
    /// submit from it — a secret that is not in the serialized form is not in
    /// the document either.
    #[tokio::test]
    async fn the_edit_modal_does_not_render_the_stored_secret() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let key = crate::blocks::admin::fixture_keys::MAILER_API_KEY;
        let html = sensitive_row_modal(&ctx, key, "sk-live-realsecret").await;

        assert!(
            html.contains(r#"type="password" name="value""#),
            "the fixture must be taking the masked branch, or it proves nothing: {html}"
        );
        assert!(
            !html.contains("sk-live-realsecret"),
            "the edit modal put the stored secret in the page source: {html}"
        );
        assert_ne!(
            serialize_form(&html).get("value").map(String::as_str),
            Some("sk-live-realsecret"),
            "and a browser would have submitted it straight back: {html}"
        );
        assert!(
            html.contains("(set)"),
            "the blank field must still say the variable HAS a value, or an \
             operator cannot tell 'unchanged' from 'not configured': {html}"
        );
    }

    /// Saving the modal without retyping the secret must keep the secret and
    /// land the rest of the edit.
    ///
    /// This is the half a blank-the-field fix breaks on its own: the field the
    /// browser posts is empty, `ops::update_variable`'s sensitive-empty guard
    /// refuses an empty value for a sensitive key, and the admin's description
    /// edit dies with a 400 — the same shape as the `disabled`-checkbox bug,
    /// where the form posted something the server could not read as "leave this
    /// alone". An empty masked field means "not supplied", not "clear it".
    #[tokio::test]
    async fn saving_the_modal_without_retyping_the_secret_keeps_it() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let key = crate::blocks::admin::fixture_keys::MAILER_API_KEY;
        let html = sensitive_row_modal(&ctx, key, "sk-live-realsecret").await;

        let mut fields = serialize_form(&html);
        fields.insert("description".to_string(), "after".to_string());
        assert_eq!(submit_edit(&ctx, key, &fields).await, 200);

        let row = variables::get_by_key(&ctx, key)
            .await
            .expect("get")
            .expect("row");
        assert_eq!(
            row.value, "sk-live-realsecret",
            "an untouched masked field must leave the stored secret alone",
        );
        assert_eq!(
            row.description, "after",
            "and the edit the admin actually made must land",
        );
    }

    /// Rotation still works: a value typed into the blank field is written.
    #[tokio::test]
    async fn a_secret_typed_into_the_blank_field_rotates_it() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let key = crate::blocks::admin::fixture_keys::MAILER_API_KEY;
        let html = sensitive_row_modal(&ctx, key, "sk-live-realsecret").await;

        let mut fields = serialize_form(&html);
        fields.insert("value".to_string(), "sk-live-rotated".to_string());
        assert_eq!(submit_edit(&ctx, key, &fields).await, 200);

        assert_eq!(
            variables::get_by_key(&ctx, key)
                .await
                .expect("get")
                .expect("row")
                .value,
            "sk-live-rotated",
        );
    }

    /// A row the OPERATOR flagged sensitive, whose key says nothing, behaves
    /// like a declared one — masked on render, and read back as masked.
    ///
    /// This is the case that pins where `field_was_masked` comes from. Both
    /// other modal fixtures are decided by the KEY (`MAILER_API_KEY`'s suffix,
    /// `SITE_MOTTO`'s absence of one), so swapping the handler's stored-row read
    /// for `config_vars::is_sensitive_for_storage(key)` passes them both. It
    /// cannot pass this one: the key half answers false here, the render masks
    /// off the stored flag anyway, and a handler reading the widget back off the
    /// narrower rule would forward the blank field to the sensitive-empty guard
    /// and drop the admin's edit with a 400.
    #[tokio::test]
    async fn an_operator_flagged_row_is_masked_and_read_back_as_masked() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let key = crate::blocks::admin::fixture_keys::MY_SERVICE_HANDLE;
        assert!(
            !crate::config_vars::is_sensitive_for_storage(key),
            "the point of this test is a key the declaration/suffix rule cannot catch"
        );
        let html = sensitive_row_modal(&ctx, key, "acme-prod-secret").await;

        assert!(
            !html.contains("acme-prod-secret"),
            "a row the operator flagged sensitive must be masked too: {html}"
        );

        let mut fields = serialize_form(&html);
        fields.insert("description".to_string(), "after".to_string());
        assert_eq!(submit_edit(&ctx, key, &fields).await, 200);

        let row = variables::get_by_key(&ctx, key)
            .await
            .expect("get")
            .expect("row");
        assert_eq!(
            row.value, "acme-prod-secret",
            "the secret survives the save"
        );
        assert_eq!(row.description, "after", "and the edit lands");
    }

    /// A NON-sensitive variable keeps the editor it always had: its value is
    /// rendered, and clearing the field really does clear it.
    #[tokio::test]
    async fn a_plain_variable_still_shows_and_clears_its_value() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let key = crate::blocks::admin::fixture_keys::SITE_MOTTO;
        variables::insert(
            &ctx,
            variables::NewVariable {
                key: key.to_string(),
                value: "move fast".to_string(),
                name: String::new(),
                description: String::new(),
                warning: String::new(),
                sensitive: false,
                updated_by: String::new(),
                block: variables::block_for_key(key),
            },
        )
        .await
        .expect("seed the row");

        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "retrieve",
            &format!("/b/admin/variables/{key}/edit"),
        ));
        let html = output_html(handle_edit_variable_form(&ctx, &msg).await).await;
        assert!(
            html.contains(r#"value="move fast""#),
            "a plain variable's value is not a secret and is still editable in place: {html}"
        );

        let mut fields = serialize_form(&html);
        fields.insert("value".to_string(), String::new());
        assert_eq!(submit_edit(&ctx, key, &fields).await, 200);
        assert_eq!(
            variables::get_by_key(&ctx, key)
                .await
                .expect("get")
                .expect("row")
                .value,
            "",
            "an empty field on an unmasked variable is an explicit clear",
        );
    }

    /// A declared var showing its default has no stored row to delete, and a
    /// shared key is refused server-side — neither may render a control that
    /// could only fail.
    #[test]
    fn a_non_deletable_row_offers_no_delete_control() {
        let s = row_html(APP_NAME_KEY, false);
        assert!(
            !s.contains("hx-delete"),
            "a non-deletable row must render no delete control: {s}"
        );
        assert!(s.contains("hx-get"), "the edit control is unaffected: {s}");
    }

    // -----------------------------------------------------------------------
    // "Reset all keys pinned at upgrade"
    // -----------------------------------------------------------------------

    /// Three rows in the three states the bulk action has to tell apart:
    /// pinned by the upgrade transition (released), pinned by an admin edit
    /// (never touched), and claimed by nobody (already follows the
    /// environment, so nothing to release).
    const UPGRADE_PINNED: [&str; 2] = [APP_NAME_KEY, AUTH_HEADLINE_KEY];
    const ADMIN_EDITED: &str = crate::config_vars::ALLOW_SIGNUP_KEY;
    const UNCLAIMED: &str = crate::config_vars::PRIMARY_COLOR_KEY;

    /// An admin context holding one row in each pin state, over the database of
    /// a site from before edit tracking: only there does a boot pin a row.
    ///
    /// The upgrade-pinned rows are staged through
    /// `variables::seed_row_with_owner`, which writes the `updated_by` column
    /// directly, because no surface a test can reach writes
    /// `PRE_UPGRADE_SENTINEL`: only `seed_and_load`'s one-time transition does.
    /// The admin-edited row goes through the REAL admin create, which is what
    /// stamps an admin pin — a hand-written marker there would prove nothing
    /// about the state the surface actually produces.
    async fn ctx_with_every_pin_state(has_process_env: bool) -> TestContext {
        let mut ctx = TestContext::with_admin_from_before_edit_tracking()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        if has_process_env {
            ctx.set_config(variables::HAS_PROCESS_ENV_CONFIG_KEY, "1");
        }
        for key in UPGRADE_PINNED {
            variables::seed_row_with_owner(
                &ctx,
                key,
                "KeptAtUpgrade",
                variables::PRE_UPGRADE_SENTINEL,
            )
            .await;
        }
        let msg = admin_msg("update", "/admin/settings");
        assert!(
            ops::create_variable(&ctx, &msg, ADMIN_EDITED, "false", None, None, Some(false))
                .await
                .is_ok(),
            "the fixture's admin create must land"
        );
        variables::seed_row_with_owner(&ctx, UNCLAIMED, "#123456", "").await;

        assert_eq!(
            pin_of_key(&ctx, ADMIN_EDITED).await,
            Some(variables::Pin::AdminEdit),
            "the fixture's admin row has to be an admin pin, or the exclusion is untested"
        );
        assert_eq!(
            pin_of_key(&ctx, UPGRADE_PINNED[0]).await,
            Some(variables::Pin::PreUpgrade),
            "and the upgrade rows have to be upgrade pins"
        );
        ctx
    }

    async fn pin_of_key(ctx: &TestContext, key: &str) -> Option<variables::Pin> {
        variables::pin_of(
            &variables::get_by_key(ctx, key)
                .await
                .expect("get")
                .expect("row"),
        )
    }

    async fn updated_by_of(ctx: &TestContext, key: &str) -> String {
        variables::get_by_key(ctx, key)
            .await
            .expect("get")
            .expect("row")
            .updated_by
    }

    /// The bulk action as the wire reaches it: through the block's own
    /// dispatch, so the route table and the handler are both the production
    /// ones. Calling the handler directly would pass even with no route bound
    /// to it.
    ///
    /// The response is returned rather than collected here, because the tests
    /// that assert on the STORED rows must fail on those assertions — collecting
    /// an unrouted request through `output_html` panics inside the helper
    /// instead, which says nothing about whether the release happened.
    async fn bulk_release_request(ctx: &TestContext) -> OutputStream {
        use wafer_run::Block as _;
        crate::blocks::admin::AdminBlock::new()
            .handle(
                ctx,
                admin_msg("create", "/b/admin/variables/reset-pinned-at-upgrade"),
                InputStream::empty(),
            )
            .await
    }

    /// Drive the bulk action and discard the response, for a test whose subject
    /// is what the table now holds.
    async fn post_bulk_release(ctx: &TestContext) {
        crate::test_support::output_http_status(bulk_release_request(ctx).await).await;
    }

    /// THE ACTION. Every key the upgrade transition pinned is released in one
    /// press, and NOTHING else moves.
    ///
    /// The admin-edited row is the assertion that matters: "an admin edit wins
    /// permanently" is the contract the whole precedence design rests on, and a
    /// bulk control that quietly cleared one would be a worse defect than the
    /// clicking it saves.
    #[tokio::test]
    async fn the_bulk_action_releases_every_upgrade_pin_and_only_those() {
        let ctx = ctx_with_every_pin_state(true).await;

        post_bulk_release(&ctx).await;

        for key in UPGRADE_PINNED {
            assert_eq!(
                updated_by_of(&ctx, key).await,
                variables::RELEASED_TO_ENV_SENTINEL,
                "{key} must carry the same released marker the per-key control writes"
            );
        }
        assert_eq!(
            pin_of_key(&ctx, ADMIN_EDITED).await,
            Some(variables::Pin::AdminEdit),
            "an admin edit wins permanently; a bulk release must never clear one"
        );
        assert_eq!(
            updated_by_of(&ctx, UNCLAIMED).await,
            "",
            "a row nothing has claimed already follows the environment, and stamping it \
             released would hide it from the one-time upgrade transition"
        );
    }

    /// THE RACE. An admin edit that lands BETWEEN the selection and the write
    /// must still be safe.
    ///
    /// `PinnedAtUpgrade` proves a row was an upgrade pin when the set was READ.
    /// The loop then writes each key one at a time, and `release_each`'s
    /// per-key re-read is what decides whether the row still qualifies — so
    /// without a pin check there, a bulk release started before a colleague's
    /// edit lands would clear that edit, which is the one thing this action must
    /// never do. Recoverable rather than destructive (only `updated_by` moves,
    /// the stored value stands until the next boot), but only if somebody
    /// notices before that boot.
    ///
    /// Driven at the `release_each` boundary because that is where the window
    /// is: the set is collected first, the row is edited second, the writes run
    /// third. The interleaving is real even though the test is single-threaded.
    #[tokio::test]
    async fn an_admin_edit_landing_after_the_selection_is_not_released() {
        let ctx = ctx_with_every_pin_state(true).await;
        let msg = admin_msg("update", "/admin/settings");

        // The operator presses the button: the set is read, both keys qualify.
        let selected = variables::keys_pinned_at_upgrade(&ctx)
            .await
            .expect("select the upgrade pins");
        assert_eq!(
            selected.len(),
            UPGRADE_PINNED.len(),
            "both keys have to be in the selection, or the race is not staged"
        );

        // A colleague edits one of them before the writes land.
        let raced = UPGRADE_PINNED[1];
        assert!(
            ops::update_variable(
                &ctx,
                &msg,
                raced,
                ops::VariableUpdate {
                    value: Some("DecidedJustNow"),
                    description: None,
                    sensitive: None,
                },
            )
            .await
            .is_ok(),
            "the racing admin edit must land"
        );
        assert_eq!(
            pin_of_key(&ctx, raced).await,
            Some(variables::Pin::AdminEdit),
            "and it must really have re-pinned the row"
        );

        let Ok(released) = ops::release_each(&ctx, &msg, &selected).await else {
            panic!("the release must not fail over one racing edit")
        };

        assert_eq!(
            released,
            vec![UPGRADE_PINNED[0].to_string()],
            "only the key that still qualified at write time may be released"
        );
        assert_eq!(
            pin_of_key(&ctx, raced).await,
            Some(variables::Pin::AdminEdit),
            "the decision made during the window survives it"
        );
        assert_eq!(
            variables::get_by_key(&ctx, raced)
                .await
                .expect("get")
                .expect("row")
                .value,
            "DecidedJustNow",
            "and so does the value that decision set"
        );
    }

    /// One audit row per released key, naming the key.
    ///
    /// The same `variable.reset_to_environment` action the per-key control
    /// writes: the outcome is identical per key, so an operator filtering the
    /// audit log for who released a given key must find it whichever control
    /// was used.
    #[tokio::test]
    async fn the_bulk_action_audits_each_key_it_released() {
        let ctx = ctx_with_every_pin_state(true).await;

        post_bulk_release(&ctx).await;

        let rows = crate::db_read::list_every(
            &ctx,
            crate::blocks::admin::logs::AUDIT_LOGS_TABLE,
            vec![wafer_block::db::Filter {
                field: "action".to_string(),
                operator: wafer_block::db::FilterOp::Equal,
                value: serde_json::Value::String("variable.reset_to_environment".to_string()),
            }],
        )
        .await
        .expect("list audit rows");
        let resources: std::collections::BTreeSet<String> = rows
            .iter()
            .filter_map(|r| r.data.get("resource")?.as_str().map(str::to_string))
            .collect();

        assert_eq!(
            resources,
            UPGRADE_PINNED
                .iter()
                .map(|k| format!("variables/{k}"))
                .collect::<std::collections::BTreeSet<String>>(),
            "the trail has to say WHICH keys were released, and no others"
        );
    }

    /// The control renders only when there is something for it to do.
    #[tokio::test]
    async fn the_page_offers_the_bulk_release_when_a_key_is_pinned_at_upgrade() {
        let ctx = ctx_with_every_pin_state(true).await;

        {
            let html = variables_page_html(&ctx).await;
            assert!(
                html.contains(r#"hx-post="/b/admin/variables/reset-pinned-at-upgrade""#),
                "the page must offer the bulk release: {html}"
            );
            assert!(
                html.contains("Reset all keys pinned at upgrade"),
                "and label it the way the pin badge names the state: {html}"
            );
        }
    }

    /// The toolbar is one row: the filter box (a `search` landmark, the same
    /// box as every list's search), then the actions at its end — the bulk
    /// release as a full-size secondary, then "Add variable", the tab's one
    /// primary, last.
    #[tokio::test]
    async fn the_toolbar_ends_with_the_tabs_one_primary() {
        use crate::test_support::dom;

        let ctx = ctx_with_every_pin_state(true).await;
        let html = variables_page_html(&ctx).await;
        assert!(
            html.contains(concat!(
                r#"<div class="filter-bar"><div class="search-input" role="search">"#,
                r#"<span class="search-input-icon">"#,
            )),
            "{html}"
        );
        assert!(
            html.contains(r#"<input class="form-input" type="search" data-action="var-filter" placeholder="Search by key, name or description" aria-label="Search variables by key, name or description" aria-controls="variables-content""#),
            "{html}"
        );
        let actions = html
            .find(r#"<div class="filter-bar__actions"><button class="btn btn--secondary" type="button" hx-post="/b/admin/variables/reset-pinned-at-upgrade""#)
            .unwrap_or_else(|| panic!("the bulk release opens the actions, full size: {html}"));
        let add = html
            .find(r#"<button class="btn btn--primary" type="button" data-action="modal-open" data-modal-target="create-var">"#)
            .expect("Add variable");
        assert!(actions < add, "{html}");
        let (page, dialogs) = dom::visible_primaries(&html);
        assert_eq!(
            page,
            [r#"button.btn.btn--primary "Add variable""#],
            "{html}"
        );
        assert!(
            dialogs
                .iter()
                .any(|d| d == &[r#"button.btn.btn--primary "Create""#.to_string()]),
            "{dialogs:?}"
        );
        assert!(
            html.contains(r#"<h2 class="modal__title" id="create-var-title">Add variable</h2>"#),
            "{html}"
        );
        assert!(html.contains(">Pinned at upgrade</span>"), "{html}");
    }

    /// Each owner's variables are a flush fold card, the shared config drawn
    /// open and a block's closed, so the table is the card's one card-level
    /// surface; the filter keys on the card (`data-fold`) to hide a group
    /// frame and all. No running text is set below 14px.
    #[tokio::test]
    async fn each_owner_is_a_fold_card_holding_its_table() {
        use crate::test_support::dom;

        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        for info in crate::blocks::all_block_infos() {
            let name = info.name.clone();
            ctx.register_block_info(&name, info);
        }
        let html = variables_page_html(&ctx).await;
        assert!(
            html.contains(concat!(
                r#"<div data-fold="variable" class="card card--flush"><div class="card__body">"#,
                r#"<details class="group-fold" open data-default-open><summary class="group-fold__summary">"#,
                r#"<h2 class="group-fold__title">Shared platform config</h2>"#,
            )),
            "{html}"
        );
        assert!(
            html.contains(concat!(
                r#"<details class="group-fold"><summary class="group-fold__summary">"#,
                r#"<h2 class="group-fold__title"><code>impresspress/auth-ui</code></h2>"#,
            )),
            "a block's group starts closed: {html}"
        );
        assert!(
            html.contains(
                r#"<p class="group-fold__lead">Any block can read. Only admin can write.</p>"#
            ),
            "{html}"
        );
        assert!(dom::card_level_inside_card(&html).is_empty(), "{html}");
        assert!(VAR_FILTER_JS.contains(r#"querySelectorAll('[data-fold="variable"]')"#));
        assert!(!html.contains("var-group"), "{html}");
    }

    /// The value column has its own share of the row (`VAR_COLUMNS`), and a
    /// value or default breaks only between its parts: at 1280px a URL in the
    /// starved column broke after every few letters.
    #[test]
    fn a_value_has_its_column_and_breaks_between_its_parts() {
        assert!(components::DataTable::new(&VAR_COLUMNS)
            .rows(vec![components::TableRow::new(vec![
                html! {},
                html! {},
                html! {}
            ])])
            .render()
            .into_string()
            .contains(r#"<th class="data-table__col-w" style="--col-width:35%" data-label="Value">Value</th>"#));
        let cells = var_row(&VarRow {
            key: crate::config_vars::FRONTEND_URL_KEY,
            name: Some("Frontend URL"),
            value: ValueState::Plain("http://localhost:5173/b/x".into()),
            default: Some("/b/static/logo.png"),
            auto_generate: false,
            description: "",
            warning: "",
            deletable: false,
            declared: true,
            pin: None,
            offer_reset: false,
        });
        let value = cells[1].clone().into_string();
        assert!(
            value.contains(r#"<span class="cell-wrap"><code>http://localhost:<wbr>5173/<wbr>b/<wbr>x</code></span>"#),
            "{value}"
        );
        assert!(
            value.contains(r#"Default: <code>/b/<wbr>static/<wbr>logo.png</code>"#),
            "{value}"
        );
    }

    /// An admin edit is not an upgrade pin, and must not make the bulk control
    /// appear: pressing it would release nothing, and a control that offers to
    /// clear admin edits is the misreading this action must not invite.
    #[tokio::test]
    async fn an_admin_edit_alone_offers_no_bulk_release() {
        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        ctx.set_config(variables::HAS_PROCESS_ENV_CONFIG_KEY, "1");
        let msg = admin_msg("update", "/admin/settings");
        assert!(
            ops::create_variable(&ctx, &msg, ADMIN_EDITED, "false", None, None, Some(false))
                .await
                .is_ok(),
            "the fixture's admin create must land"
        );

        {
            let html = variables_page_html(&ctx).await;
            assert!(
                html.contains(ADMIN_EDITED),
                "the row must be on the page, or this proves nothing: {html}"
            );
            assert!(
                !html.contains("reset-pinned-at-upgrade"),
                "nothing is pinned at upgrade, so the page must offer no bulk \
                 release: {html}"
            );
        }
    }

    /// The released rows have to hold against the ONE-TIME UPGRADE TRANSITION,
    /// not merely against later boots — the property
    /// [`variables::RELEASED_TO_ENV_SENTINEL`] exists for.
    ///
    /// The gate is recorded only by a boot that HAD exports, so an older
    /// deployment that has had none since the upgrade reaches the admin UI with
    /// the transition still armed. If the bulk release emptied `updated_by`
    /// instead, the first boot that did carry an export would read every
    /// released row as never-considered and pin it straight back — the control
    /// silently not working, in bulk. Mirrors
    /// `variables::boot_tests::a_reset_is_not_undone_by_a_transition_that_has_not_run_yet`
    /// for the path that releases many keys at once.
    #[tokio::test]
    async fn keys_released_in_bulk_are_not_re_pinned_by_the_next_boot() {
        let ctx = ctx_with_every_pin_state(true).await;
        assert!(
            variables::get_by_key(&ctx, variables::ENV_PRECEDENCE_TRANSITION_KEY)
                .await
                .expect("get")
                .is_none(),
            "the premise: the transition has not run, so it could still re-pin a row"
        );

        post_bulk_release(&ctx).await;

        // The operator adds the exports they wanted all along, and restarts.
        let exports: Vec<(&str, &str)> = UPGRADE_PINNED
            .iter()
            .map(|key| (*key, "FromEnv"))
            .chain(std::iter::once((ADMIN_EDITED, "true")))
            .collect();
        ctx.seed_env_vars(&exports).await;

        for key in UPGRADE_PINNED {
            let row = variables::get_by_key(&ctx, key)
                .await
                .expect("get")
                .expect("row");
            assert_eq!(
                row.value, "FromEnv",
                "{key} was released, so the environment sets it from this boot on"
            );
            assert!(
                !variables::is_pinned(&row),
                "{key} must not be re-pinned by a transition that had not run yet"
            );
        }
        assert_eq!(
            variables::get_by_key(&ctx, ADMIN_EDITED)
                .await
                .expect("get")
                .expect("row")
                .value,
            "false",
            "the admin-edited key the bulk release passed over still outranks its export"
        );
    }

    /// A key pinned at upgrade that the environment can NEVER set is left
    /// alone, and does not make the control appear.
    ///
    /// `key_can_be_seeded_from_env` mirrors the two gates between the process
    /// environment and this table, so releasing such a key would change nothing
    /// and the toast ("replaced on the next restart") would be false — the same
    /// rule that keeps the per-row control off it. The two agreeing is what
    /// stops a bulk button appearing above a table where no row offers the
    /// single-key one.
    #[tokio::test]
    async fn a_key_the_environment_cannot_set_is_not_part_of_the_bulk_release() {
        let key = crate::blocks::admin::fixture_keys::MY_LEGACY_THING;
        assert!(
            !key_can_be_seeded_from_env(key),
            "the fixture's key must be one no env batch can carry, or this proves nothing"
        );
        // Declared, and never stored from the environment either.
        for secret in crate::config_vars::shared_config_vars()
            .into_iter()
            .filter(|var| crate::config_vars::is_first_admin_secret(&var.key))
        {
            assert!(!key_can_be_seeded_from_env(&secret.key), "{}", secret.key);
        }
        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        ctx.set_config(variables::HAS_PROCESS_ENV_CONFIG_KEY, "1");
        variables::seed_row_with_owner(&ctx, key, "legacy", variables::PRE_UPGRADE_SENTINEL).await;

        {
            let html = variables_page_html(&ctx).await;
            assert!(html.contains(key), "the row must be on the page: {html}");
            assert!(
                !html.contains("reset-pinned-at-upgrade"),
                "no row on the page can be handed back, so no bulk control: {html}"
            );
        }

        post_bulk_release(&ctx).await;
        assert_eq!(
            updated_by_of(&ctx, key).await,
            variables::PRE_UPGRADE_SENTINEL,
            "and the action itself leaves it pinned"
        );
    }

    /// The toast is the whole result — `hx-swap="none"` swaps no markup — so it
    /// has to say how many keys moved and that nothing changes until a restart.
    #[tokio::test]
    async fn the_bulk_action_reports_what_it_released() {
        let ctx = ctx_with_every_pin_state(true).await;

        let trigger =
            crate::test_support::output_header(bulk_release_request(&ctx).await, "HX-Trigger")
                .await
                .expect("the control's only result is its toast");

        assert!(
            trigger.contains("Handed 2 keys back to the environment"),
            "the toast must name how many keys moved: {trigger}"
        );
        assert!(
            trigger.contains("next restart"),
            "and that the stored values stand until then: {trigger}"
        );
    }

    /// Pressing the control on a stale page, after the keys have already been
    /// released, is news rather than a failure.
    #[tokio::test]
    async fn a_bulk_release_with_nothing_pinned_succeeds_and_says_so() {
        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        ctx.set_config(variables::HAS_PROCESS_ENV_CONFIG_KEY, "1");

        let trigger =
            crate::test_support::output_header(bulk_release_request(&ctx).await, "HX-Trigger")
                .await
                .expect("a toast, not an error");
        assert!(
            trigger.contains("No keys are pinned at upgrade"),
            "an empty release must report the truth, not a failure: {trigger}"
        );
    }

    /// On a target with no process environment there is nothing to hand the
    /// keys back to — the same gate the per-key control uses, for the same
    /// reason.
    #[tokio::test]
    async fn a_target_without_a_process_environment_offers_no_bulk_release() {
        let ctx = ctx_with_every_pin_state(false).await;

        {
            let html = variables_page_html(&ctx).await;
            assert!(
                html.contains(UPGRADE_PINNED[0]),
                "the pinned row must be on the page: {html}"
            );
            assert!(
                !html.contains("reset-pinned-at-upgrade"),
                "the page must not offer to hand keys back to an environment this \
                 deployment does not have: {html}"
            );
        }
    }
}

#[cfg(test)]
mod unset_variable_tests {
    //! Declared variables with no stored row: every one the page lists can be
    //! opened, saved and put back.

    use wafer_core::clients::config;

    use super::{
        tests::{serialize_form, urlencode_form},
        *,
    };
    use crate::{
        blocks::{
            admin::{
                fixture_keys,
                test_support::{browser_request, routed},
            },
            email::{
                MAILGUN_API_KEY as SECRET, MAILGUN_DOMAIN as PLAIN,
                RATE_LIMIT_WINDOW_SECS as WITH_DEFAULT,
            },
        },
        config_vars::LOGO_URL_KEY as LOGO_URL,
        test_support::{admin_msg, collect_or_panic, output_html, TestContext},
    };

    /// A fresh admin database under the declarations of every block this
    /// build ships.
    async fn full_ctx() -> TestContext {
        let mut ctx = TestContext::with_admin().await;
        for info in crate::blocks::all_block_infos() {
            let name = info.name.clone();
            ctx.register_block_info(&name, info);
        }
        ctx.running_as(crate::blocks::admin::ADMIN_BLOCK_ID)
    }

    /// `GET path` through the admin block's own dispatch.
    async fn get(ctx: &TestContext, path: &str) -> (u16, String) {
        let parts = browser_request(ctx, admin_msg("retrieve", path)).await;
        (
            parts.status,
            String::from_utf8(parts.body).expect("UTF-8 body"),
        )
    }

    async fn edit_form(ctx: &TestContext, key: &str) -> String {
        let (status, html) = get(ctx, &format!("/b/admin/variables/{key}/edit")).await;
        assert_eq!(status, 200, "{key}: {html}");
        html
    }

    /// The edit form's own request: a `PUT` with `HX-Request` set.
    async fn save(ctx: &TestContext, key: &str, body: &str) -> OutputStream {
        let mut msg = admin_msg("update", &format!("/b/admin/variables/{key}"));
        msg.set_meta("http.header.hx-request", "true");
        handle_update_variable(
            ctx,
            &routed(msg),
            InputStream::from_bytes(body.as_bytes().to_vec()),
        )
        .await
    }

    /// [`save`] with the fields of a form as the page drew it.
    async fn send(
        ctx: &TestContext,
        key: &str,
        fields: &std::collections::HashMap<String, String>,
    ) -> OutputStream {
        let body = String::from_utf8(urlencode_form(fields)).expect("utf-8");
        save(ctx, key, &body).await
    }

    /// `key`'s stored value and masking flag.
    async fn stored(ctx: &TestContext, key: &str) -> Option<(String, bool)> {
        variables::get_by_key(ctx, key)
            .await
            .expect("read")
            .map(|row| (row.value, row.sensitive))
    }

    /// `key`'s table row on the page.
    async fn row(ctx: &TestContext, key: &str) -> String {
        let (status, html) = get(ctx, VARIABLES_PATH).await;
        assert_eq!(status, 200, "{html}");
        let control = format!(r#"id="{}""#, edit_opener_id(key));
        html.split("<tr")
            .find(|row| row.contains(&control))
            .unwrap_or_else(|| panic!("{key} has no row: {html}"))
            .to_string()
    }

    /// The control the page draws and the handler behind it agree on which
    /// variables exist: no edit URL in the page answers anything but a form.
    #[tokio::test]
    async fn every_edit_control_on_the_page_opens_a_form() {
        let ctx = full_ctx().await;
        // An unowned row too, so all three kinds of group are drawn.
        ctx.store_variable(fixture_keys::LEGACY_THING, "v", false)
            .await;

        let (status, html) = get(&ctx, VARIABLES_PATH).await;
        assert_eq!(status, 200, "{html}");
        let urls: Vec<&str> = html
            .split(r#"hx-get=""#)
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .filter(|url| url.starts_with("/b/admin/variables/") && url.ends_with("/edit"))
            .collect();
        let declared = ops::declared_vars(&ctx).len();
        assert!(
            declared > crate::config_vars::shared_config_vars().len(),
            "blocks' own declarations too: {declared}"
        );
        // The two secrets for the first administrator have none.
        assert_eq!(urls.len(), declared + 1 - 2, "one control per variable");

        let mut refused = Vec::new();
        for url in urls {
            let (status, body) = get(&ctx, url).await;
            if status != 200 || !body.contains(r#"id="edit-var-form""#) {
                refused.push(format!("{status} {url}"));
            }
        }
        assert!(refused.is_empty(), "{refused:#?}");
    }

    #[tokio::test]
    async fn a_declared_key_with_no_row_opens_a_form_built_from_its_declaration() {
        let ctx = full_ctx().await;
        let declared = ops::declared_vars(&ctx);
        for key in [PLAIN, WITH_DEFAULT, SECRET, LOGO_URL] {
            assert!(
                variables::get_by_key(&ctx, key)
                    .await
                    .expect("read")
                    .is_none(),
                "{key} must have no stored row"
            );
            let html = edit_form(&ctx, key).await;
            assert!(
                html.contains(&format!(r#"value="{key}" readonly"#)),
                "{html}"
            );
            let description = &declared[key].description;
            assert!(!description.is_empty());
            assert!(
                html.contains(&html! { (description) }.into_string()),
                "{key}: {html}"
            );
        }

        let secret = edit_form(&ctx, SECRET).await;
        assert!(
            secret.contains(r#"type="password" name="value" value="""#),
            "{secret}"
        );
        // A saved login filled in here would replace the secret on Save.
        assert!(
            secret.contains(r#"autocomplete="new-password""#),
            "{secret}"
        );
        assert!(secret.contains("Not configured"), "{secret}");
        assert!(!secret.contains("keep the stored value"), "{secret}");

        // The default is what applies while the field is empty, in the words
        // the table uses.
        let with_default = edit_form(&ctx, WITH_DEFAULT).await;
        let note = default_note(&declared[WITH_DEFAULT].default, false)
            .expect("the key declares a default")
            .into_string();
        assert!(with_default.contains(&note), "{with_default}");
        assert!(row(&ctx, WITH_DEFAULT).await.contains(&note));
        assert!(
            with_default.contains(r#"id="edit-value" type="text" name="value" value="""#),
            "the default is not typed into the field: {with_default}"
        );
    }

    #[tokio::test]
    async fn a_key_neither_stored_nor_declared_has_no_edit_form() {
        let ctx = full_ctx().await;
        let (status, body) = get(
            &ctx,
            &format!("/b/admin/variables/{}/edit", fixture_keys::NOT_STORED_YET),
        )
        .await;
        assert_eq!(status, 404, "{body}");
    }

    /// Setting a variable for the first time through the form: the config
    /// read, the row and the form all have it, and deleting the override puts
    /// the row back.
    #[tokio::test]
    async fn a_first_value_saved_through_the_form_is_read_shown_and_removable() {
        let ctx = full_ctx().await;
        assert!(row(&ctx, PLAIN).await.contains("(not set)"));

        let page = output_html(save(&ctx, PLAIN, "value=mg.example.com&sensitive=0").await).await;
        assert!(page.contains(r#"id="variables-content""#), "{page}");

        assert_eq!(
            config::get(&ctx, PLAIN).await.expect("config read"),
            "mg.example.com"
        );
        let shown = row(&ctx, PLAIN).await;
        assert!(
            shown.contains(&components::breakable_id("mg.example.com").into_string()),
            "{shown}"
        );
        assert!(!shown.contains("(not set)"), "{shown}");
        assert!(shown.contains("hx-delete="), "{shown}");
        assert!(edit_form(&ctx, PLAIN)
            .await
            .contains(r#"value="mg.example.com""#));

        let msg = routed(admin_msg("delete", &format!("/b/admin/variables/{PLAIN}")));
        output_html(handle_delete_variable(&ctx, &msg).await).await;
        let back = row(&ctx, PLAIN).await;
        assert!(
            back.contains("(not set)") && !back.contains("hx-delete="),
            "{back}"
        );
    }

    /// A secret's first value is stored flagged and shown masked, and its
    /// warning, which only the declaration holds, is still on the form.
    #[tokio::test]
    async fn a_first_secret_is_stored_sensitive_and_shown_masked() {
        let ctx = full_ctx().await;
        output_html(save(&ctx, SECRET, "value=key-typed&sensitive=1").await).await;
        let stored = variables::get_by_key(&ctx, SECRET)
            .await
            .expect("read")
            .expect("stored");
        assert_eq!(stored.value, "key-typed");
        assert!(stored.sensitive);
        let shown = row(&ctx, SECRET).await;
        assert!(
            shown.contains("********") && !shown.contains("key-typed"),
            "{shown}"
        );
        let form = edit_form(&ctx, SECRET).await;
        assert!(!form.contains("key-typed"), "{form}");
        assert!(form.contains("keep the stored value"), "{form}");
    }

    /// The declaration describes a declared variable whether or not a value
    /// is stored for it, warning included.
    #[tokio::test]
    async fn a_declared_warning_is_on_the_form_before_and_after_a_save() {
        let mut ctx = full_ctx().await;
        // No block in this build declares a warning, so give one of the email
        // block's variables one.
        let mut info = crate::blocks::all_block_infos()
            .into_iter()
            .find(|info| info.config_keys.iter().any(|var| var.key == PLAIN))
            .expect("the email block declares it");
        for var in &mut info.config_keys {
            if var.key == PLAIN {
                var.warning = "Changes who mail comes from".to_string();
            }
        }
        let name = info.name.clone();
        ctx.register_block_info(&name, info);

        assert!(edit_form(&ctx, PLAIN)
            .await
            .contains("Changes who mail comes from"));
        output_html(save(&ctx, PLAIN, "value=mg.example.com&sensitive=0").await).await;
        let form = edit_form(&ctx, PLAIN).await;
        assert!(form.contains(r#"value="mg.example.com""#), "{form}");
        assert!(form.contains("Changes who mail comes from"), "{form}");
    }

    /// A refused save comes back as the form, under Value, holding what was
    /// typed; nothing is stored.
    async fn assert_value_refused(ctx: &TestContext, key: &str, body: &str, typed: &str) -> String {
        let buf = collect_or_panic(save(ctx, key, body).await).await;
        let header = |name: &str| {
            let name = format!("resp.header.{name}");
            buf.meta
                .iter()
                .find(|m| m.key == name)
                .map(|m| m.value.clone())
        };
        assert_eq!(
            wafer_block::http_codec::resolve_status(&buf.meta, 200),
            200,
            "htmx 2 swaps only a 2xx"
        );
        assert_eq!(header("HX-Retarget").as_deref(), Some("#edit-var-form"));
        assert_eq!(header("HX-Reswap").as_deref(), Some("outerHTML"));
        assert_eq!(header("HX-Trigger"), None, "no toast, and the modal stays");
        let html = String::from_utf8(buf.body).expect("utf-8");
        assert!(html.starts_with(r#"<form id="edit-var-form""#), "{html}");
        assert!(
            html.contains(r#"id="edit-value-error" role="alert""#),
            "{html}"
        );
        assert!(html.contains(r#"aria-invalid="true""#), "{html}");
        assert!(
            html.contains(&format!(r#"name="value" value="{typed}""#)),
            "{html}"
        );
        assert!(
            variables::get_by_key(ctx, key)
                .await
                .expect("read")
                .is_none(),
            "a refused save stores nothing"
        );
        html
    }

    #[tokio::test]
    async fn a_refused_value_is_shown_in_the_form_with_what_was_typed() {
        let ctx = full_ctx().await;
        let html =
            assert_value_refused(&ctx, LOGO_URL, "value=not-a-url&sensitive=0", "not-a-url").await;
        assert!(
            html.contains(">Not saved: invalid URL: relative URL without a base<"),
            "the reason alone, beside the key's own field: {html}"
        );
        assert!(
            !html.contains(r#"name="sensitive" value="1" checked"#),
            "the box stays as it was submitted: {html}"
        );
    }

    /// SEC-060: a refused secret is no more written back into the page than a
    /// stored one. The field returns as it opened, with the reason under it.
    #[tokio::test]
    async fn a_refused_secret_is_not_in_the_response() {
        let ctx = full_ctx().await;
        const KEY: &str = fixture_keys::WEBHOOK_URL;
        ctx.store_variable(KEY, "https://example.com/stored-token", true)
            .await;
        let buf =
            collect_or_panic(save(&ctx, KEY, "value=typed-secret-token&sensitive=1").await).await;
        let html = String::from_utf8(buf.body).expect("utf-8");
        assert!(
            html.contains(r#"id="edit-value-error" role="alert""#),
            "{html}"
        );
        assert!(!html.contains("typed-secret-token"), "{html}");
        assert!(!html.contains("stored-token"), "{html}");
        assert!(
            html.contains(r#"type="password" name="value" value="" placeholder="******** (set)""#),
            "{html}"
        );
        assert_eq!(
            variables::get_by_key(&ctx, KEY)
                .await
                .expect("read")
                .expect("stored")
                .value,
            "https://example.com/stored-token"
        );
    }

    /// SEC-060 goes by what is being submitted: a plain variable's value typed
    /// with Sensitive ticked is a secret already, so the refusal draws the
    /// masked field, blank, with the box still ticked. Sending that form back
    /// as drawn keeps the stored value, as its hint says: the blank stands for
    /// the value withheld, where a field that was sent empty comes back as the
    /// clear it is (`clearing_a_shown_value_stores_it_empty`).
    #[tokio::test]
    async fn a_refused_value_submitted_as_sensitive_is_not_in_the_response() {
        let ctx = full_ctx().await;
        const KEY: &str = fixture_keys::WEBHOOK_URL;
        const STORED: &str = "https://hooks.example/old";
        ctx.store_variable(KEY, STORED, false).await;
        assert!(
            edit_form(&ctx, KEY)
                .await
                .contains(r#"type="text" name="value" value="https://hooks.example/old""#),
            "the variable is not masked yet"
        );

        let refused = save(
            &ctx,
            KEY,
            "value=http%3A%2F%2Fhooks.example%2FT0KEN&sensitive=0&sensitive=1",
        )
        .await;
        let html = String::from_utf8(collect_or_panic(refused).await.body).expect("utf-8");
        assert!(!html.contains("T0KEN"), "{html}");
        assert!(
            html.contains(r#"type="password" name="value" value="" placeholder="******** (set)""#),
            "{html}"
        );
        assert!(
            html.contains(r#"type="checkbox" name="sensitive" value="1" checked"#),
            "{html}"
        );
        assert!(
            html.contains(r#"id="edit-value-error" role="alert""#),
            "{html}"
        );
        assert!(html.contains("keep the stored value"), "{html}");

        output_html(send(&ctx, KEY, &serialize_form(&html)).await).await;
        let row = variables::get_by_key(&ctx, KEY)
            .await
            .expect("read")
            .expect("stored");
        assert_eq!(row.value, STORED);
        assert!(row.sensitive);
    }

    /// Unticking Sensitive on that masked, blank redraw still keeps the stored
    /// value: how the field was drawn decides, not the box as it is now.
    #[tokio::test]
    async fn unticking_sensitive_on_a_masked_redraw_keeps_the_stored_value() {
        let ctx = full_ctx().await;
        const KEY: &str = fixture_keys::WEBHOOK_URL;
        const STORED: &str = "https://hooks.example/old";
        ctx.store_variable(KEY, STORED, false).await;

        let mut fields = serialize_form(&edit_form(&ctx, KEY).await);
        fields.insert("value".to_string(), "http://x".to_string());
        fields.insert("sensitive".to_string(), "1".to_string());
        let html = output_html(send(&ctx, KEY, &fields).await).await;
        assert!(html.contains(r#"id="edit-value-error""#), "{html}");
        assert!(html.contains("keep the stored value"), "{html}");

        let mut fields = serialize_form(&html);
        assert_eq!(fields["value"], "");
        fields.insert("sensitive".to_string(), "0".to_string());
        let page = output_html(send(&ctx, KEY, &fields).await).await;
        assert!(page.contains(r#"id="variables-content""#), "{page}");
        assert_eq!(stored(&ctx, KEY).await, Some((STORED.to_string(), false)));
    }

    /// Clearing a field that showed its value is a clear. With Sensitive
    /// ticked in the same save it is refused, since it would leave a secret
    /// holding nothing, and it is still a clear in the form that comes back:
    /// refused again as it is, stored once Sensitive is unticked, and replaced
    /// by a typed value.
    #[tokio::test]
    async fn clearing_a_shown_value_stores_it_empty() {
        let ctx = full_ctx().await;
        const KEY: &str = fixture_keys::SITE_MOTTO;
        ctx.store_variable(KEY, "foo", false).await;
        let mut sent = serialize_form(&edit_form(&ctx, KEY).await);
        assert_eq!(sent["value"], "foo");
        sent.insert("value".to_string(), String::new());
        sent.insert("sensitive".to_string(), "1".to_string());
        for _ in 0..2 {
            let html = output_html(send(&ctx, KEY, &sent).await).await;
            assert!(
                html.contains("A sensitive variable cannot be empty"),
                "{html}"
            );
            assert!(!html.contains("keep the stored value"), "{html}");
            assert!(!html.contains("(set)"), "{html}");
            assert_eq!(serialize_form(&html), sent, "the form as it was sent");
            assert_eq!(stored(&ctx, KEY).await, Some(("foo".to_string(), false)));
        }

        for (field, typed, now) in [
            ("sensitive", "0", (String::new(), false)),
            ("value", "bar", ("bar".to_string(), true)),
        ] {
            let ctx = full_ctx().await;
            ctx.store_variable(KEY, "foo", false).await;
            let mut fields = sent.clone();
            fields.insert(field.to_string(), typed.to_string());
            output_html(send(&ctx, KEY, &fields).await).await;
            assert_eq!(stored(&ctx, KEY).await, Some(now));
        }
    }

    /// The marker, the placeholder and the hint are drawn together, and only
    /// when the form withholds a value.
    #[tokio::test]
    async fn a_refused_form_says_blank_keeps_only_when_it_withholds_a_value() {
        const KEY: &str = fixture_keys::WEBHOOK_URL;
        const STORED: &str = "https://hooks.example/old";
        for (stored_flag, value, withheld) in [
            (false, "", false),
            (false, "http://x", true),
            (true, "http://x", true),
        ] {
            let ctx = full_ctx().await;
            ctx.store_variable(KEY, STORED, stored_flag).await;
            let mut fields = serialize_form(&edit_form(&ctx, KEY).await);
            fields.insert("value".to_string(), value.to_string());
            fields.insert("sensitive".to_string(), "1".to_string());
            let html = output_html(send(&ctx, KEY, &fields).await).await;
            let case = format!("stored {stored_flag}, sent {value:?}: {html}");
            assert!(html.contains(r#"id="edit-value-error""#), "{case}");
            assert_eq!(html.contains(BLANK_VALUE_KEEPS), withheld, "{case}");
            assert_eq!(
                html.contains(r#"placeholder="******** (set)""#),
                withheld,
                "{case}"
            );
            assert_eq!(html.contains("keep the stored value"), withheld, "{case}");
            assert_eq!(
                html.contains(r#"type="text" name="value" value="""#),
                !withheld,
                "{case}"
            );
            assert!(
                html.contains(r#"type="checkbox" name="sensitive" value="1" checked"#),
                "{case}"
            );
        }
    }

    /// A variable holding nothing cannot be marked sensitive without a value,
    /// from the form or the API, however often the refused form is sent back.
    /// One that is sensitive and empty already can still be edited.
    #[tokio::test]
    async fn an_empty_variable_cannot_be_marked_sensitive() {
        let ctx = full_ctx().await;
        const KEY: &str = fixture_keys::SITE_MOTTO;
        ctx.store_variable(KEY, "", false).await;
        let mut fields = serialize_form(&edit_form(&ctx, KEY).await);
        fields.insert("sensitive".to_string(), "1".to_string());
        for _ in 0..2 {
            let html = output_html(send(&ctx, KEY, &fields).await).await;
            assert!(
                html.contains("A sensitive variable cannot be empty"),
                "{html}"
            );
            fields = serialize_form(&html);
        }
        let api = |key: &str, body: serde_json::Value| {
            let msg = routed(admin_msg("update", &format!("/b/admin/api/settings/{key}")));
            let ctx = &ctx;
            async move {
                let input = InputStream::from_bytes(body.to_string().into_bytes());
                let out = crate::blocks::admin::settings::handle_set(ctx, &msg, input).await;
                crate::test_support::output_http_status(out).await
            }
        };
        assert_eq!(
            api(KEY, serde_json::json!({ "sensitive": true })).await,
            400
        );
        assert_eq!(stored(&ctx, KEY).await, Some((String::new(), false)));

        // An undeclared key is created sensitive unless told otherwise.
        const NEW: &str = fixture_keys::NOT_STORED_YET;
        assert_eq!(api(NEW, serde_json::json!({ "value": "" })).await, 400);
        assert_eq!(stored(&ctx, NEW).await, None);

        const EMPTY: &str = fixture_keys::MY_SERVICE_TOKEN;
        ctx.store_variable(EMPTY, "", true).await;
        let mut fields = serialize_form(&edit_form(&ctx, EMPTY).await);
        fields.insert("description".to_string(), "after".to_string());
        output_html(send(&ctx, EMPTY, &fields).await).await;
        let row = variables::get_by_key(&ctx, EMPTY)
            .await
            .expect("read")
            .expect("stored");
        assert_eq!(
            (row.value.as_str(), row.sensitive, row.description.as_str()),
            ("", true, "after")
        );
    }

    /// A sensitive variable holding nothing reads "(not set)" in the owned and
    /// the unowned table; one holding a value is masked in both.
    #[tokio::test]
    async fn an_empty_sensitive_value_is_listed_as_not_set() {
        let ctx = full_ctx().await;
        const UNOWNED: &str = fixture_keys::MY_SERVICE_TOKEN;
        for key in [SECRET, UNOWNED] {
            ctx.store_variable(key, "", true).await;
            let empty = row(&ctx, key).await;
            assert!(empty.contains("(not set)"), "{key}: {empty}");
            assert!(!empty.contains("********"), "{key}: {empty}");
        }
        let ctx = full_ctx().await;
        for key in [SECRET, UNOWNED] {
            ctx.store_variable(key, "key-stored", true).await;
            let set = row(&ctx, key).await;
            assert!(set.contains("********"), "{key}: {set}");
            assert!(!set.contains("(not set)"), "{key}: {set}");
            assert!(!set.contains("key-stored"), "{key}: {set}");
        }
    }

    /// What an empty value means from a caller that is not the edit form: the
    /// variable as it stands decides, whatever flag is sent with it.
    #[tokio::test]
    async fn a_blank_value_without_the_forms_marker_goes_by_the_stored_variable() {
        const KEY: &str = fixture_keys::SITE_MOTTO;
        for (flag, sent) in [
            ("", None),
            ("&sensitive=0", Some(false)),
            ("&sensitive=1", Some(true)),
        ] {
            let body = format!("value={flag}");
            let ctx = full_ctx().await;

            // Masked by its stored flag: the value is kept.
            ctx.store_variable(KEY, "kept", true).await;
            output_html(save(&ctx, KEY, &body).await).await;
            assert_eq!(
                stored(&ctx, KEY).await,
                Some(("kept".to_string(), sent.unwrap_or(true))),
                "{body}"
            );

            // Not masked: the empty value is stored, unless the request makes
            // the variable sensitive.
            const OTHER: &str = fixture_keys::WEBHOOK_URL;
            ctx.store_variable(OTHER, "https://hooks.example/old", false)
                .await;
            output_html(save(&ctx, OTHER, &body).await).await;
            let expected = if sent == Some(true) {
                ("https://hooks.example/old".to_string(), false)
            } else {
                (String::new(), false)
            };
            assert_eq!(stored(&ctx, OTHER).await, Some(expected), "{body}");

            // Nothing stored: a plain key gets an empty row, by the same
            // rule; a secret's is refused for want of a value.
            output_html(save(&ctx, PLAIN, &body).await).await;
            assert_eq!(
                stored(&ctx, PLAIN).await,
                (sent != Some(true)).then(|| (String::new(), false)),
                "{body}"
            );
            let refused = output_html(save(&ctx, SECRET, &body).await).await;
            assert!(refused.contains(r#"id="edit-value-error""#), "{refused}");
            assert_eq!(stored(&ctx, SECRET).await, None, "{body}");
        }
    }

    /// The edit form of a variable with nothing stored, saved untouched, asks
    /// for a value: an empty row would mark the key as edited by an admin and
    /// change nothing.
    #[tokio::test]
    async fn saving_an_unset_variable_blank_asks_for_a_value() {
        let ctx = full_ctx().await;
        for key in [PLAIN, SECRET] {
            let fields = serialize_form(&edit_form(&ctx, key).await);
            let body = String::from_utf8(urlencode_form(&fields)).expect("utf-8");
            assert_value_refused(&ctx, key, &body, "").await;
        }
    }

    /// A variable declared as a URL is held to the URL rule on every route
    /// that writes it, although its key does not end in `_URL`.
    #[tokio::test]
    async fn a_declared_url_is_validated_whatever_its_key_is_called() {
        use crate::blocks::{admin::settings, auth_ui::OAUTH_REDIRECT_URI_KEY as KEY};
        let json = |body: serde_json::Value| InputStream::from_bytes(body.to_string().into_bytes());
        let create = || {
            let mut msg = admin_msg("create", "/b/admin/variables");
            msg.set_meta("http.header.hx-request", "true");
            msg
        };
        let api_key = || routed(admin_msg("update", &format!("/b/admin/api/settings/{KEY}")));
        let api = || admin_msg("create", "/b/admin/api/settings");
        let status = crate::test_support::output_http_status;

        let ctx = full_ctx().await;
        assert!(!KEY.ends_with("_URL") && ops::declared_vars(&ctx)[KEY].is_url());
        for bad in ["not a url", "http://10.0.0.5/callback"] {
            let typed = crate::util::urlencode(bad);
            assert_value_refused(&ctx, KEY, &format!("value={typed}&sensitive=0"), bad).await;

            let form = format!("key={KEY}&value={typed}&sensitive=0");
            let out =
                handle_create_variable(&ctx, &create(), InputStream::from_bytes(form.into_bytes()))
                    .await;
            let html = output_html(out).await;
            assert!(html.contains(r#"id="var-value-error""#), "{html}");

            let body = serde_json::json!({ "value": bad });
            let out = settings::handle_set(&ctx, &api_key(), json(body)).await;
            assert_eq!(status(out).await, 400, "{bad}");
            let body = serde_json::json!({ "key": KEY, "value": bad });
            let out = settings::handle_create(&ctx, &api(), json(body)).await;
            assert_eq!(status(out).await, 400, "{bad}");
            assert_eq!(stored(&ctx, KEY).await, None, "{bad}");
        }

        const GOOD: &str = "https://app.example.com/callback";
        let good = crate::util::urlencode(GOOD);
        output_html(save(&ctx, KEY, &format!("value={good}&sensitive=0")).await).await;
        assert_eq!(stored(&ctx, KEY).await, Some((GOOD.to_string(), false)));

        let ctx = full_ctx().await;
        let form = format!("key={KEY}&value={good}&sensitive=0");
        let out =
            handle_create_variable(&ctx, &create(), InputStream::from_bytes(form.into_bytes()))
                .await;
        output_html(out).await;
        assert_eq!(stored(&ctx, KEY).await, Some((GOOD.to_string(), false)));
    }

    /// A key nothing declares is still held to the URL rule by its `_URL`
    /// suffix.
    #[tokio::test]
    async fn an_undeclared_url_key_is_validated_by_its_suffix() {
        let ctx = full_ctx().await;
        const KEY: &str = fixture_keys::WEBHOOK_URL;
        assert!(!ops::declared_vars(&ctx).contains_key(KEY));
        assert_value_refused(
            &ctx,
            KEY,
            "value=http%3A%2F%2F10.0.0.5%2Fhook&sensitive=0",
            "http://10.0.0.5/hook",
        )
        .await;
        let mut msg = admin_msg("create", "/b/admin/variables");
        msg.set_meta("http.header.hx-request", "true");
        let form = format!("key={KEY}&value=http%3A%2F%2F10.0.0.5%2Fhook&sensitive=0");
        let out =
            handle_create_variable(&ctx, &msg, InputStream::from_bytes(form.into_bytes())).await;
        let html = output_html(out).await;
        assert!(html.contains(r#"id="var-value-error""#), "{html}");
        assert_eq!(stored(&ctx, KEY).await, None);
    }

    /// The same refusal without htmx is the JSON API's 400.
    #[tokio::test]
    async fn a_refused_value_posted_without_htmx_is_a_400() {
        let ctx = full_ctx().await;
        let msg = routed(admin_msg(
            "update",
            &format!("/b/admin/variables/{LOGO_URL}"),
        ));
        let out = handle_update_variable(
            &ctx,
            &msg,
            InputStream::from_bytes(b"value=not-a-url".to_vec()),
        )
        .await;
        assert_eq!(crate::test_support::output_http_status(out).await, 400);
    }

    /// Follow `href`, a [`variables_search_href`] another page links to, and
    /// check the page opens searched for it with a row for each of `keys`
    /// among the matches.
    #[cfg(any(feature = "block-llm", feature = "block-tickets"))]
    async fn assert_search_link_lists(href: &str, keys: &[&str]) {
        let (path, query) = href.split_once('?').expect("a searched link");
        assert_eq!(path, VARIABLES_PATH);
        let ctx = full_ctx().await;
        let mut msg = admin_msg("retrieve", path);
        for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
            msg.set_meta(format!("req.query.{name}"), value.into_owned());
        }
        let search = msg.query(SEARCH_PARAM).to_string();
        assert!(!search.is_empty(), "{href}");
        let parts = browser_request(&ctx, msg).await;
        let html = String::from_utf8(parts.body).expect("UTF-8 body");
        assert!(
            html.contains(&format!(
                r#"aria-controls="variables-content" value="{search}""#
            )),
            "the search box holds the link's search: {html}"
        );
        for key in keys {
            assert!(key.contains(&search), "{search} does not match {key}");
            assert!(
                html.contains(&format!(r#"id="{}""#, edit_opener_id(key))),
                "{key} is not on the page"
            );
        }
    }

    #[cfg(any(feature = "block-llm", feature = "block-tickets"))]
    fn edit_in_variables_href(html: &str) -> String {
        html.split("<a ")
            .find(|tag| tag.contains(">Edit in variables</a>"))
            .and_then(|tag| tag.split(r#"href=""#).nth(1))
            .and_then(|rest| rest.split('"').next())
            .unwrap_or_else(|| panic!("no Edit in variables link: {html}"))
            .to_string()
    }

    #[cfg(feature = "block-llm")]
    #[tokio::test]
    async fn the_llm_settings_link_lists_the_two_defaults() {
        let ctx = TestContext::with_llm().await;
        let html = output_html(
            crate::blocks::llm::pages::settings_page(
                &ctx,
                &admin_msg("retrieve", "/b/llm/settings"),
            )
            .await,
        )
        .await;
        assert_search_link_lists(
            &edit_in_variables_href(&html),
            &[
                crate::blocks::llm::DEFAULT_PROVIDER_VAR,
                crate::blocks::llm::DEFAULT_MODEL_VAR,
            ],
        )
        .await;
    }

    #[cfg(feature = "block-tickets")]
    #[tokio::test]
    async fn the_ticket_settings_link_lists_every_ticket_setting() {
        let ctx = TestContext::with_tickets().await;
        let html = output_html(
            crate::blocks::tickets::pages::settings(
                &ctx,
                &admin_msg("retrieve", "/b/tickets/admin/settings"),
            )
            .await,
        )
        .await;
        let vars = crate::blocks::tickets::config::config_vars();
        let keys: Vec<&str> = vars.iter().map(|var| var.key.as_str()).collect();
        assert_search_link_lists(&edit_in_variables_href(&html), &keys).await;
    }
}

#[cfg(test)]
mod create_form_tests {
    use wafer_run::InputStream;

    use super::*;
    use crate::test_support::{admin_msg, collect_or_panic, output_html, TestContext};

    async fn admin_ctx() -> TestContext {
        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");
        ctx
    }

    async fn sensitive_flag(ctx: &dyn Context, key: &str) -> bool {
        variables::get_by_key(ctx, key)
            .await
            .expect("get variable")
            .unwrap_or_else(|| panic!("{key} was not created"))
            .sensitive
    }

    async fn post_form(ctx: &dyn Context, body: &str) {
        let out = handle_create_variable(
            ctx,
            &admin_msg("create", "/admin/variables"),
            InputStream::from_bytes(body.as_bytes().to_vec()),
        )
        .await;
        collect_or_panic(out).await;
    }

    /// A create POSTED WITHOUT htmx answers the SAME 409 the JSON API does
    /// for a key that is already stored, with the sentence naming the key.
    /// (The modal's own request carries `HX-Request` and gets the form back
    /// with that sentence under Key — see
    /// `the_modal_shows_a_taken_key_under_the_key_field`.)
    #[tokio::test]
    async fn form_post_with_an_existing_key_answers_conflict() {
        let ctx = admin_ctx().await;
        post_form(&ctx, "key=WAFER_RUN_SHARED__SITE_MOTTO&value=one").await;

        let msg = admin_msg("create", "/admin/variables");
        let refused = || {
            handle_create_variable(
                &ctx,
                &msg,
                InputStream::from_bytes(b"key=WAFER_RUN_SHARED__SITE_MOTTO&value=two".to_vec()),
            )
        };
        assert_eq!(
            crate::test_support::output_http_status(refused().await).await,
            409,
        );

        let body = crate::test_support::output_http_json(refused().await).await;
        assert_eq!(body["error"], serde_json::json!("AlreadyExists"));
        let message = body["message"].as_str().unwrap_or_default();
        assert_eq!(
            message,
            format!(
                "A variable with the key \"{}\" already exists. Choose a different key.",
                crate::blocks::admin::fixture_keys::SITE_MOTTO
            ),
            "the toast has only this to show the operator",
        );
    }

    /// A form post that says nothing about sensitivity — a curl'd or
    /// hand-built post, or a form that lost its checkbox — fails safe.
    #[tokio::test]
    async fn form_post_without_the_flag_defaults_to_sensitive() {
        let ctx = admin_ctx().await;
        post_form(&ctx, "key=WAFER_RUN_SHARED__SITE_MOTTO&value=move+fast").await;
        assert!(sensitive_flag(&ctx, crate::blocks::admin::fixture_keys::SITE_MOTTO).await);
    }

    #[tokio::test]
    async fn form_post_with_an_explicit_zero_is_not_sensitive() {
        let ctx = admin_ctx().await;
        post_form(
            &ctx,
            "key=WAFER_RUN_SHARED__SITE_MOTTO&value=move+fast&sensitive=0",
        )
        .await;
        assert!(!sensitive_flag(&ctx, crate::blocks::admin::fixture_keys::SITE_MOTTO).await);
    }

    /// The modal posts a hidden `sensitive=0` followed by the checkbox's
    /// `sensitive=1` when checked; `parse_form_body` keeps the last value,
    /// which is what makes "unchecked" an explicit answer rather than an
    /// absence.
    #[tokio::test]
    async fn form_post_with_the_checkbox_checked_is_sensitive() {
        let ctx = admin_ctx().await;
        post_form(
            &ctx,
            "key=WAFER_RUN_SHARED__SITE_MOTTO&value=move+fast&sensitive=0&sensitive=1",
        )
        .await;
        assert!(sensitive_flag(&ctx, crate::blocks::admin::fixture_keys::SITE_MOTTO).await);
    }

    /// The create modal is checked by default and always posts an explicit
    /// value, so an admin who unchecks it is making a decision the server
    /// can see, and one who does not is protected.
    #[tokio::test]
    async fn create_modal_posts_the_flag_explicitly_and_is_checked_by_default() {
        let ctx = admin_ctx().await;
        let html = settings_body(&ctx, &admin_msg("retrieve", "/admin/settings"))
            .await
            .expect("the variables read succeeds")
            .into_string();
        assert!(
            html.contains(r#"type="hidden" name="sensitive" value="0""#),
            "the modal must post an explicit 0 when the box is unchecked: {html}"
        );
        assert!(
            html.contains(
                r#"id="var-sensitive" type="checkbox" role="switch" name="sensitive" value="1" checked"#
            ),
            "the modal's switch must be on by default: {html}"
        );
    }

    /// The modal's request: `handle_create_variable` with `HX-Request` set.
    async fn post_from_modal(ctx: &dyn Context, body: &str) -> OutputStream {
        let mut msg = admin_msg("create", "/admin/variables");
        msg.set_meta("http.header.hx-request", "true");
        handle_create_variable(ctx, &msg, InputStream::from_bytes(body.as_bytes().to_vec())).await
    }

    /// What a refused modal submit must come back as: a 2xx (htmx swaps
    /// nothing else) that replaces the form it was sent from, carrying the
    /// sentence under Key as an alert the field points at, with the key the
    /// operator typed still in the field. Returns the form's HTML.
    async fn assert_key_refused_in_place(out: OutputStream, sentence: &str, typed: &str) -> String {
        let buf = collect_or_panic(out).await;
        let header = |name: &str| {
            let key = format!("resp.header.{name}");
            buf.meta
                .iter()
                .find(|m| m.key == key)
                .map(|m| m.value.clone())
        };
        assert_eq!(
            wafer_block::http_codec::resolve_status(&buf.meta, 200),
            200,
            "htmx 2 swaps only a 2xx"
        );
        assert_eq!(header("HX-Retarget").as_deref(), Some("#create-var-form"));
        assert_eq!(header("HX-Reswap").as_deref(), Some("outerHTML"));
        assert_eq!(
            header("HX-Trigger"),
            None,
            "the error is under the field, not in a toast"
        );
        let html = String::from_utf8(buf.body).expect("utf-8");
        assert!(html.starts_with(r#"<form id="create-var-form""#), "{html}");
        let error = format!(
            r#"<p class="form-error" id="var-key-error" role="alert">{}</p>"#,
            maud::html! { (sentence) }.into_string()
        );
        assert!(html.contains(&error), "expected {error} in {html}");
        assert!(html.contains(r#"aria-invalid="true""#), "{html}");
        assert!(
            html.contains(r#"aria-describedby="var-key-hint var-key-error""#),
            "{html}"
        );
        assert!(
            html.contains("autofocus"),
            "the refused field takes focus: {html}"
        );
        assert!(
            html.contains(&format!(
                r#"name="key" value="{}""#,
                maud::html! { (typed) }.into_string()
            )),
            "what the operator typed stays in the field: {html}"
        );
        html
    }

    /// A malformed key is refused under the Key field, saying what a valid
    /// key looks like, and nothing is stored.
    #[tokio::test]
    async fn the_modal_shows_a_malformed_key_under_the_key_field() {
        let ctx = admin_ctx().await;
        let out = post_from_modal(&ctx, "key=bad+key%21&value=v&description=d&sensitive=0").await;
        let sentence = crate::config_vars::check_variable_key("bad key!").expect_err("malformed");
        let html = assert_key_refused_in_place(out, &sentence, "bad key!").await;
        assert!(html.contains(r#"name="value" value="v""#), "{html}");
        assert!(html.contains(r#"name="description" value="d""#), "{html}");
        assert!(
            !html.contains(r#"value="1" checked"#),
            "the unchecked box stays unchecked: {html}"
        );
        assert!(
            variables::get_by_key(&ctx, "bad key!")
                .await
                .expect("read")
                .is_none(),
            "a refused key must not be stored"
        );
    }

    /// A key that is already stored is refused under the Key field with the
    /// 409's own sentence, and the stored row keeps its value.
    #[tokio::test]
    async fn the_modal_shows_a_taken_key_under_the_key_field() {
        let ctx = admin_ctx().await;
        const KEY: &str = crate::blocks::admin::fixture_keys::SITE_MOTTO;
        post_form(&ctx, &format!("key={KEY}&value=one")).await;

        let out = post_from_modal(&ctx, &format!("key={KEY}&value=two")).await;
        assert_key_refused_in_place(
            out,
            &format!("A variable with the key \"{KEY}\" already exists. Choose a different key."),
            KEY,
        )
        .await;
        assert_eq!(
            variables::get_by_key(&ctx, KEY)
                .await
                .expect("read")
                .expect("stored")
                .value,
            "one"
        );
    }

    /// A refused VALUE is shown under Value, not under Key.
    #[tokio::test]
    async fn the_modal_shows_a_refused_value_under_the_value_field() {
        let ctx = admin_ctx().await;
        let out = post_from_modal(
            &ctx,
            "key=WAFER_RUN_SHARED__STRIPE_SECRET&value=&sensitive=1",
        )
        .await;
        let html = output_html(out).await;
        assert!(
            html.contains(r#"<p class="form-error" id="var-value-error" role="alert">"#),
            "{html}"
        );
        assert!(
            html.contains(r#"aria-describedby="var-value-error""#),
            "{html}"
        );
        assert!(!html.contains("var-key-error"), "{html}");
    }

    /// SEC-060: a value sent with Sensitive on, or under a key that is itself
    /// a secret's, is not in the refused form, whichever field was refused.
    /// The field comes back masked and says to type it again.
    #[tokio::test]
    async fn a_refused_create_does_not_return_a_sensitive_value() {
        let ctx = admin_ctx().await;
        for body in [
            "key=bad+key%21&value=http%3A%2F%2Fhooks.example%2FT0KEN&sensitive=0&sensitive=1",
            "key=WAFER_RUN_SHARED__WEBHOOK_URL&value=http%3A%2F%2Fhooks.example%2FT0KEN&sensitive=1",
            "key=bad+STRIPE_SECRET&value=T0KEN&sensitive=0",
        ] {
            let html = output_html(post_from_modal(&ctx, body).await).await;
            assert!(html.contains(r#"class="form-error""#), "{body}: {html}");
            assert!(!html.contains("T0KEN"), "{body}: {html}");
            assert!(
                html.contains(r#"id="var-value" type="password" name="value" value="""#),
                "{body}: {html}"
            );
            assert!(
                html.contains(r#"autocomplete="new-password""#),
                "{body}: {html}"
            );
            assert!(html.contains("Type it again."), "{body}: {html}");
            assert_eq!(
                html.contains(r#"value="1" checked"#),
                body.ends_with("sensitive=1"),
                "{body}: {html}"
            );
        }
    }

    /// A taken key with a sensitive value comes back with the value gone, and
    /// sending that form with a new key does not create an empty secret: it is
    /// refused at Value.
    #[tokio::test]
    async fn a_refused_create_sent_again_without_its_value_is_refused_at_value() {
        use super::tests::{serialize_form, urlencode_form};
        use crate::blocks::admin::fixture_keys::{SITE_MOTTO, WEBHOOK_URL};
        let ctx = admin_ctx().await;
        ctx.store_variable(SITE_MOTTO, "taken", false).await;
        let body = format!("key={SITE_MOTTO}&value=T0KEN&sensitive=0&sensitive=1");
        let html = output_html(post_from_modal(&ctx, &body).await).await;
        assert!(html.contains(r#"id="var-key-error""#), "{html}");
        let value = html
            .split("<input")
            .find(|tag| tag.contains(r#"id="var-value""#))
            .expect("the value field");
        let tag = &value[..value.find('>').expect("a closed tag")];
        assert!(tag.contains(" required"), "{tag}");

        let mut fields = serialize_form(&html);
        assert_eq!(fields["value"], "");
        fields.insert("key".to_string(), WEBHOOK_URL.to_string());
        let body = String::from_utf8(urlencode_form(&fields)).expect("utf-8");
        let html = output_html(post_from_modal(&ctx, &body).await).await;
        assert!(html.contains(r#"id="var-value-error""#), "{html}");
        assert!(html.contains("cannot be empty: enter a value"), "{html}");
        let row = variables::get_by_key(&ctx, WEBHOOK_URL)
            .await
            .expect("read");
        assert!(row.is_none());
    }

    /// The same refusals reach a non-htmx post as the JSON API's statuses: a
    /// malformed key is a 400 saying what a valid key looks like.
    #[tokio::test]
    async fn a_malformed_key_posted_without_htmx_is_a_400() {
        let ctx = admin_ctx().await;
        let out = handle_create_variable(
            &ctx,
            &admin_msg("create", "/admin/variables"),
            InputStream::from_bytes(b"key=bad+key%21&value=v".to_vec()),
        )
        .await;
        let body = crate::test_support::output_http_json(out).await;
        assert_eq!(body["error"], serde_json::json!("InvalidArgument"));
        assert!(
            body["message"]
                .as_str()
                .unwrap_or_default()
                .contains(crate::config_vars::VARIABLE_KEY_FORMAT),
            "{body}"
        );
    }

    /// A create that lands answers the settings body for `#content`, which is
    /// where the form swaps it: no retarget (that is the refusal's), no shell
    /// (`#content` is the shell's own body), and exactly one variables table,
    /// now holding the new key. The form used to target `#variables-content`,
    /// and the same answer drew the page inside its own table.
    #[tokio::test]
    async fn a_created_variable_redraws_the_settings_body_once() {
        let ctx = admin_ctx().await;
        let html = settings_body(&ctx, &admin_msg("retrieve", "/admin/settings"))
            .await
            .expect("the variables read succeeds")
            .into_string();
        assert!(
            html.contains(
                r##"<form id="create-var-form" hx-post="/b/admin/variables" hx-target="#content">"##
            ),
            "{html}"
        );

        const KEY: &str = crate::blocks::admin::fixture_keys::SITE_MOTTO;
        let buf =
            collect_or_panic(post_from_modal(&ctx, &format!("key={KEY}&value=v")).await).await;
        let header = |name: &str| {
            let key = format!("resp.header.{name}");
            buf.meta.iter().any(|m| m.key == key)
        };
        assert!(
            !header("HX-Retarget") && !header("HX-Reswap"),
            "a success keeps the form's own target"
        );
        assert_eq!(wafer_block::http_codec::resolve_status(&buf.meta, 200), 200);
        let body = String::from_utf8(buf.body).expect("utf-8");
        assert!(
            !body.contains(r#"class="shell"#),
            "an htmx answer carries no shell: {body}"
        );
        assert!(
            !body.contains(r#"id="content""#),
            "the answer is swapped INTO #content: {body}"
        );
        assert_eq!(
            body.matches(r#"id="variables-content""#).count(),
            1,
            "{body}"
        );
        assert_eq!(body.matches(r#"id="create-var-form""#).count(), 1, "{body}");
        assert!(body.contains(KEY), "the new row is listed: {body}");
    }

    /// The Key field carries the browser's copy of the key rule and the hint
    /// it is described by.
    #[tokio::test]
    async fn the_key_field_carries_the_pattern_and_its_hint() {
        let ctx = admin_ctx().await;
        let html = settings_body(&ctx, &admin_msg("retrieve", "/admin/settings"))
            .await
            .expect("the variables read succeeds")
            .into_string();
        let pattern = maud::html! { (crate::config_vars::VARIABLE_KEY_HTML_PATTERN) }.into_string();
        assert!(html.contains(&format!(r#"pattern="{pattern}""#)), "{html}");
        assert!(html.contains(r#"autocapitalize="characters""#), "{html}");
        assert!(
            html.contains(r#"aria-describedby="var-key-hint""#),
            "{html}"
        );
        assert!(
            html.contains(r#"<p class="form-hint" id="var-key-hint">"#),
            "{html}"
        );
        assert!(
            !html.contains("aria-invalid"),
            "nothing is invalid yet: {html}"
        );
    }
}
