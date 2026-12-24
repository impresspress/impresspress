use std::collections::{BTreeMap, HashMap};

use wafer_core::clients::database as db;
use wafer_run::{
    context::Context, ConfigVar, ErrorCode, InputStream, Message, OutputStream, WaferError,
};

use super::{
    contracts::{AdminSettingView, AdminSettingsResponse},
    ops,
};
use crate::{
    blocks::crud,
    http::{err_bad_request, ok_json, require_row},
    platform_state::{
        block_settings::{self, BlockSettingsPatch},
        variables::{self, NewVariable, VariablePatch},
    },
    util::masked_for_reading,
};

/// `GET /b/admin/api/settings/all`.
///
/// A declared key's `name`, `description` and `warning` are its declaration's
/// ([`ops::declared_vars`]), as on the Variables page, so a rename in a
/// declaration reaches this listing with no write to the stored row. Rows
/// written by the settings forms store an empty name, and rows written before
/// a rename store the old one; neither is what the variable is called. Only an
/// unowned key is described by its stored row.
pub(super) async fn handle_list_full(ctx: &dyn Context) -> OutputStream {
    match variables::list_all(ctx).await {
        Ok(rows) => {
            let declared = ops::declared_vars(ctx);
            let vars: Vec<_> = rows
                .iter()
                .map(|row| {
                    let (name, description, warning) = match declared.get(&row.key) {
                        Some(var) => (&var.name, &var.description, &var.warning),
                        None => (&row.name, &row.description, &row.warning),
                    };
                    let is_sensitive = ops::is_sensitive_key(&row.key, i64::from(row.sensitive));
                    let is_system = row.key.starts_with("WAFER_RUN_SHARED__");
                    // Mask sensitive values even in the "full" listing
                    let value = masked_for_reading(&row.key, i64::from(row.sensitive), &row.value);
                    serde_json::json!({
                        "key": row.key,
                        "name": name,
                        "description": description,
                        "value": value,
                        "warning": warning,
                        "sensitive": is_sensitive,
                        "system": is_system,
                        "updated_at": row.updated_at,
                    })
                })
                .collect();
            ok_json(&vars)
        }
        Err(e) => crud::db_error_internal(e, "Database error"),
    }
}

/// `GET /b/admin/api/settings`.
pub(super) async fn handle_list(ctx: &dyn Context) -> OutputStream {
    match variables::list_all(ctx).await {
        Ok(rows) => {
            // Collected into a `BTreeMap` first, then flattened: the
            // response is a public contract, and a randomized key order made
            // two identical reads differ byte for byte.
            let mut by_key = BTreeMap::new();
            for row in &rows {
                let flag = i64::from(row.sensitive);
                by_key.insert(
                    row.key.clone(),
                    AdminSettingView {
                        key: row.key.clone(),
                        value: masked_for_reading(&row.key, flag, &row.value).to_string(),
                        sensitive: ops::is_sensitive_key(&row.key, flag),
                    },
                );
            }
            ok_json(&AdminSettingsResponse {
                settings: by_key.into_values().collect(),
            })
        }
        Err(e) => crud::db_error_internal(e, "Database error"),
    }
}

/// A stored row in the `{id, data}` record envelope the single-variable routes
/// have always published, declared without a schema until it is typed. The
/// value is the one a reader may see ([`masked_for_reading`], SEC-060), so a
/// secret is never sent back, not even to the request that stored it.
fn row_response(mut row: variables::VariableRow) -> db::Record {
    row.value = masked_for_reading(&row.key, i64::from(row.sensitive), &row.value).to_string();
    db::Record {
        data: row.to_data().into_iter().collect(),
        id: row.id,
    }
}

/// `GET /b/admin/api/settings/{key}`. `{key}` is read only as the route
/// table bound it.
pub(super) async fn handle_get(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let key = match crud::path_var(msg, "key", "Missing setting key") {
        Ok(value) => value,
        Err(response) => return response,
    };

    let row = match variables::get_by_key(ctx, key)
        .await
        .map_err(|e| crud::db_error(e, "Setting not found", "Database error"))
        .and_then(|row| require_row(row, "Setting not found"))
    {
        Ok(row) => row,
        Err(response) => return response,
    };
    // SEC-060: mask on the row flag OR what the KEY says — the `_SECRET` /
    // `_KEY` suffix, or a declaration that calls the var a password. The
    // single-key getter masked on the flag alone once, so a `*_SECRET` key with
    // the flag unset leaked its value here; it then masked on flag-or-suffix,
    // so an unrepaired `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD` row
    // leaked instead.
    ok_json(&row_response(row))
}

/// `PATCH /b/admin/api/settings/{key}`. `{key}` is read only as the route
/// table bound it.
///
/// A real partial update: every field of the body is optional and an absent
/// one leaves its column alone. `value` in particular, because a sensitive key
/// reads back as `MASKED_VALUE` and [`ops::update_variable`] refuses to store
/// that mask — leaving it out is how a caller says "keep the secret I cannot
/// see", and the echoed record then carries no `value` field at all. When a
/// value WAS supplied, the echo masks it the same way [`handle_get`] does.
pub(super) async fn handle_set(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> OutputStream {
    let key = match crud::path_var(msg, "key", "Missing setting key") {
        Ok(value) => value,
        Err(response) => return response,
    };

    #[derive(serde::Deserialize)]
    struct Req {
        /// Optional: absent leaves the stored value alone.
        ///
        /// It was required, which made this a PATCH that could not patch. A
        /// sensitive key reads back as `MASKED_VALUE` and `ops::update_variable`
        /// refuses to store that mask, so with `value` required there was no
        /// request at all that changed only the `sensitive` flag of a key whose
        /// value the caller cannot see. Absent is how a caller says "not this
        /// field", and it is the remedy the mask refusal names.
        #[serde(default)]
        value: Option<serde_json::Value>,
        /// Optional: absent leaves the stored masking flag alone.
        #[serde(default)]
        sensitive: Option<bool>,
    }
    let raw = match input.collect_to_bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return OutputStream::error(e),
    };
    let body: Req = match serde_json::from_slice(&raw) {
        Ok(b) => b,
        Err(e) => return err_bad_request(&format!("Invalid body: {e}")),
    };

    // Both fields optional means a body carrying neither now parses, and
    // `update_variable` upserts — so `PATCH {}` against an unstored key would
    // create a blank row, and against a stored one would write an audit entry
    // for a change nobody made. A request with nothing to change is a malformed
    // request, not a no-op, and saying so keeps the field-is-absent spelling
    // meaning exactly one thing.
    if body.value.is_none() && body.sensitive.is_none() {
        return err_bad_request(
            "Nothing to update: send `value`, `sensitive`, or both. Leaving `value` out \
             keeps the stored value.",
        );
    }

    // The `value` column is TEXT; a string value is stored verbatim, anything
    // else as its JSON form (the prior validation already read it via
    // `as_str().unwrap_or("")`, so non-string values were treated as empty).
    let value = body.value.as_ref().map(|value| match value {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    });

    // Guards (sensitive-empty + URL/SSRF), audit-log write, and upsert live in
    // the shared ops layer so the SSR variable surface can't diverge.
    match ops::update_variable(
        ctx,
        msg,
        key,
        ops::VariableUpdate {
            value: value.as_deref(),
            description: None,
            sensitive: body.sensitive,
        },
    )
    .await
    {
        // The stored value is never handed back to a request that did not send
        // it: the echo is the row AS STORED, so without this a
        // `PATCH {"sensitive": true}` would answer with the plaintext secret,
        // turning the writer into the reader the masking exists to prevent.
        //
        // Two different situations, and they get two different answers, because
        // masking is the wrong way to spell "this field was not returned".
        //
        // * The request supplied no value: the field is ABSENT from the record.
        //   Substituting the mask here invented a value for rows nothing masks
        //   — and a client replaying what it had just read then stored
        //   `"********"` as a plain setting's value, with
        //   `is_masked_submission` rightly declining to stop it, since for such
        //   a row that string is ordinary. That is this endpoint's own hazard,
        //   re-opened from the other side. Absent is what the request said and
        //   what a JSON object has for "no value".
        // * The request supplied a value for a key something masks: the mask,
        //   as `handle_get` answers. Read off the POST-WRITE flag, which is
        //   right here precisely because the value came in with the request —
        //   the caller already knows it.
        Ok(row) => {
            let mut record = row_response(row);
            if value.is_none() {
                record.data.shift_remove("value");
            }
            ok_json(&record)
        }
        Err(refusal) => refusal.into_response(),
    }
}

/// `POST /b/admin/api/settings`.
pub(super) async fn handle_create(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> OutputStream {
    #[derive(serde::Deserialize)]
    struct Req {
        key: String,
        value: Option<String>,
        name: Option<String>,
        description: Option<String>,
        sensitive: Option<bool>,
    }
    let raw = match input.collect_to_bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return OutputStream::error(e),
    };
    let body: Req = match serde_json::from_slice(&raw) {
        Ok(b) => b,
        Err(e) => return err_bad_request(&format!("Invalid body: {e}")),
    };
    // Key-empty guard, URL/SSRF validation, audit-log write, and the create
    // live in the shared ops layer so the SSR variable surface can't diverge.
    match ops::create_variable(
        ctx,
        msg,
        &body.key,
        body.value.as_deref().unwrap_or(""),
        body.name.as_deref(),
        body.description.as_deref(),
        // Absent means sensitive, for every key. A caller that does not say is
        // protected; one that wants a plain-text variable says `false`. A
        // `PATCH` that creates the row defaults by key instead: see
        // `config_vars::is_sensitive_by_default_when_created` for why the two
        // differ.
        body.sensitive,
    )
    .await
    {
        Ok(row) => ok_json(&row_response(row)),
        Err(refusal) => refusal.into_response(),
    }
}

/// `DELETE /b/admin/api/settings/{key}`. `{key}` is read only as the route
/// table bound it.
pub(super) async fn handle_delete(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let key = match crud::path_var(msg, "key", "Missing setting key") {
        Ok(value) => value,
        Err(response) => return response,
    };

    // The shared-key guard, the delete and the audit row all live in `ops`,
    // shared with the Variables page's row control — so the two surfaces
    // refuse the same keys and leave the same trail. This path wrote no audit
    // row at all before: create and update were audited, delete was not.
    if let Err(response) = ops::delete_variable(ctx, msg, key).await {
        return response;
    }
    ok_json(&serde_json::json!({"deleted": key}))
}

/// `POST /b/admin/api/settings/{key}/reset-to-environment`.
///
/// Releases the row's pin so the next boot seeds the key from the process
/// environment again. The supported way out of a pinned key — see
/// [`ops::reset_variable_to_environment`] for why neither delete nor an empty
/// update is that way.
pub(super) async fn handle_reset_to_environment(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let key = match crud::path_var(msg, "key", "Missing setting key") {
        Ok(value) => value,
        Err(response) => return response,
    };
    if let Err(response) = ops::reset_variable_to_environment(ctx, msg, key).await {
        return response;
    }
    ok_json(&serde_json::json!({"reset_to_environment": key}))
}

/// Full block name of the admin block — the `block_settings` row whose
/// `seed_defaults_hash` column gates this function.
const ADMIN_BLOCK_NAME: &str = "impresspress/admin";

/// Compute a deterministic SHA-256 hex digest over the declared shared
/// config vars. Anything that affects the seed outcome (key, name,
/// description, default, warning, sensitive flag) feeds the hash; sort by
/// key so map ordering can't make two equivalent inputs hash differently.
///
/// `var.optional` does not affect what `seed_defaults` writes — it is consumed
/// by the startup validator — so it is intentionally omitted.
///
/// `var.auto_generate` IS folded in, through the `sensitive` term:
/// `config_vars::is_sensitive_var` unions it (an auto-generated secret is a
/// secret, whatever its `input_type` says), so flipping `auto_generate` on a
/// declared var moves this hash. That is deliberate — it changes the flag a
/// fresh row is created with — and it is why the term is `is_sensitive_var(v)`
/// rather than `input_type == Password`.
fn seed_payload_hash(vars: &[ConfigVar]) -> String {
    use std::fmt::Write as _;
    let mut keys: Vec<&ConfigVar> = vars.iter().collect();
    keys.sort_by(|a, b| a.key.cmp(&b.key));
    let mut buf = String::with_capacity(vars.len() * 128);
    for v in keys {
        // The same rule the seed loop below writes with, so the hash and the
        // write cannot disagree about what a var's flag should be — and so a
        // build that changes a var's sensitivity invalidates the gate and
        // re-seeds instead of leaving the stored flag stale. Read from the var
        // in hand (`is_sensitive_var`), not looked up by key: this hash exists
        // to notice a DECLARATION change, including a var that just became a
        // password.
        let sensitive = i32::from(crate::config_vars::is_sensitive_var(v));
        // Fixed shape per var: `key\x1fname\x1fdescription\x1fdefault\x1fwarning\x1fsensitive\x1e`.
        // ASCII unit-separator (0x1f) + record-separator (0x1e) bracket
        // each field so embedded newlines / colons in description text
        // can't collide field boundaries across different var shapes.
        let _ = write!(
            &mut buf,
            "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1e}",
            v.key, v.name, v.description, v.default, v.warning, sensitive,
        );
    }
    crate::migration_helper::sha256_hex_bytes(buf.as_bytes())
}

/// Seed every declared shared variable admin's `Init` owns: insert a missing
/// row (from the process environment when it holds a valid value, else the
/// declared default), refresh a stored row's descriptive metadata, and repair
/// a stored URL for a built-in asset this build no longer serves.
///
/// Runs at admin's `Init` on a provisioning build, or when admin's own
/// migrations ran now (`migration_helper::provisions`) — never on every
/// Cloudflare cold isolate. Hash-gated on top of that, so a settled database
/// reads nothing.
///
/// Every key is attempted. Any failed read or write returns `Err` naming the
/// failed keys, and leaves the gate unstamped so the next provisioning build
/// runs the seed again; admin's `Init` propagates it, so a Cloudflare deploy
/// fails before promotion and a native server refuses to start.
pub async fn seed_defaults(ctx: &dyn Context) -> Result<(), WaferError> {
    let vars = crate::config_vars::shared_config_vars();

    // Hash-gate: if the cached `block_settings.seed_defaults_hash` row for
    // the admin block already matches the current declared-vars hash, every
    // shared var was seeded against the same metadata last time — there is
    // no outcome change possible and we can skip the entire seed (zero
    // queries). Mirrors `migration_helper::apply_pending`'s gate; reads the
    // same in-memory snapshot the migration helper does, so a settled
    // provisioning build costs zero round-trips. See 2026-05-14
    // config-snapshot spec § "Hash-gate seed_defaults like migrations" (PR 3).
    let code_hash = seed_payload_hash(&vars);
    let json = ctx
        .config_get(crate::features::BLOCK_SETTINGS_CONFIG_KEY)
        .unwrap_or("{}");
    let cached_hash =
        crate::features::BlockSettings::state_for(json, ADMIN_BLOCK_NAME).seed_defaults_hash;
    if cached_hash == code_hash && !code_hash.is_empty() {
        return Ok(());
    }

    // Single bulk fetch of every existing variable, then in-memory diff
    // per declared shared var, instead of a `get_by_field` per var — two
    // queries per shared var otherwise. Without this read there is nothing
    // to diff against: inserting every key blind would collide with each row
    // it could not see. So a failed read ends the run here, unstamped.
    let existing: HashMap<String, _> = variables::list_all(ctx)
        .await
        .map_err(|e| {
            crate::blocks::errors::db_failed(
                "seed the shared variables: could not read the variables table, so nothing \
                 was seeded",
                e,
            )
        })?
        .into_iter()
        .map(|row| (row.key.clone(), row))
        .collect();

    // Keys whose write failed, with the error. The hash gate below may only
    // be stamped when this stays empty: the gate skips the whole function on
    // every later provisioning build, so stamping over a failed write would
    // leave that row un-seeded, its metadata stale, or its dead asset URL
    // unrepaired, until a release happens to change a declaration.
    let mut failed: Vec<(&str, WaferError)> = Vec::new();

    for var in &vars {
        // What the DECLARATION requires. Not what gets written unconditionally:
        // see the existing-row branch, which may only raise.
        let sensitive = crate::config_vars::is_sensitive_var(var);
        let name = if var.name.is_empty() {
            &var.key
        } else {
            &var.name
        };

        match existing.get(&var.key) {
            Some(row) => {
                // A stored value pointing at our own `/b/static/` route for a
                // file this build does not serve is a stale pointer *this
                // function wrote*: built-in asset URLs carry a content hash
                // and are seeded into the database as defaults, so any release
                // that changes the artwork — new logo, new favicon, or the
                // removed raster wordmark whose route is gone outright —
                // leaves every existing deployment pointing at a 404. Left
                // alone it renders a broken image on every page that shows
                // the brand.
                //
                // Repaired here, in `seed_defaults`, which runs only on a
                // provisioning build whose declared shared vars changed (the
                // hash gate above). A release that changes a content-hashed
                // default (`LOGO_ICON_URL`, `FAVICON_URL`) changes a
                // declaration, so its deploy opens the gate. One that only
                // removes a built-in file a stored `LOGO_URL` or
                // `AUTH_LOGO_URL` points at (their defaults are "") changes
                // none, and its deploy does not repair the row; the next
                // release that changes a declaration does. It costs one
                // manifest scan per stored value and is
                // idempotent: once repaired the value names a served file, so
                // it no longer matches. Scoped to the built-in route by
                // `is_stale_builtin_asset_url`, so a white-labelled URL is
                // never touched.
                let stale_builtin_asset = crate::ui::assets::is_stale_builtin_asset_url(&row.value);

                // Only refresh metadata when at least one declared field
                // actually differs. Without this guard every seed run
                // re-writes every shared config var (~80 useless UPDATEs per
                // run).
                let same_name = row.name == *name;
                let same_desc = row.description == var.description;
                let same_warn = row.warning == var.warning;
                // `sensitive` is deliberately NOT patched here, in either
                // direction. This branch is behind the declared-vars hash gate
                // above, which every settled deployment passes — so anything
                // written here waits for a release that changes a declaration,
                // and a security flag cannot be on that schedule.
                // `platform_state::variables::repair_sensitive_flags` owns the
                // reconciliation instead: same rule, un-gated, on all three
                // targets. This loop keeps only the descriptive metadata, which
                // is exactly what the gate is appropriate for.
                if same_name && same_desc && same_warn && !stale_builtin_asset {
                    continue;
                }
                let mut patch = VariablePatch {
                    name: Some(name.clone()),
                    description: Some(var.description.clone()),
                    warning: Some(var.warning.clone()),
                    ..Default::default()
                };
                if stale_builtin_asset {
                    tracing::warn!(
                        key = %var.key,
                        stale = %row.value,
                        repaired_to = %var.default,
                        "repaired a persisted URL for a built-in asset this build \
                         no longer serves; reset to the declared default"
                    );
                    patch.value = Some(var.default.clone());
                }
                if let Err(e) = variables::upsert_by_key(ctx, &var.key, patch).await {
                    failed.push((&var.key, e));
                }
            }
            None => {
                // Seed from process env when set (lets `.env` bootstrap a
                // fresh deployment), otherwise fall back to the declared
                // default. Empty env values are treated as unset so that
                // `FOO=` doesn't accidentally clear a meaningful default, and
                // so is one that fails the key's declared value rule:
                // `variables::seed_and_load`, which a native start runs
                // before this, has named that export in the log.
                let seed_value = std::env::var(&var.key)
                    .ok()
                    .filter(|v| !v.is_empty())
                    .filter(|v| crate::config_vars::check_config_value(&var.key, v).is_ok())
                    .unwrap_or_else(|| var.default.clone());
                if !seed_value.is_empty() {
                    let inserted = variables::insert(
                        ctx,
                        NewVariable {
                            key: var.key.clone(),
                            value: seed_value,
                            name: name.clone(),
                            description: var.description.clone(),
                            warning: var.warning.clone(),
                            sensitive,
                            updated_by: String::new(),
                            block: variables::block_for_key(&var.key),
                        },
                    )
                    .await;
                    if let Err(e) = inserted {
                        failed.push((&var.key, e));
                    }
                }
            }
        }
    }

    if !failed.is_empty() {
        return Err(failed_writes(&failed, vars.len()));
    }

    // Every read and write above succeeded: stamp the new hash on the admin
    // block_settings row so the next provisioning build short-circuits before
    // issuing `list_all`. The `block_settings` row may not exist yet (admin
    // migrations create it on the same `Init` pass), which is why this is
    // `upsert_fields` rather than an update.
    //
    // A failed read or write never reaches this stamp: the read returns
    // above, a failed write at the `failed` check, so the gate stays open and
    // the next provisioning build runs the whole seed again. The same holds
    // for a write that fails PERMANENTLY — a row the database refuses on
    // every attempt — which therefore fails every deploy until the row is
    // repaired. A failed stamp is a failed write too: the seed is complete
    // but unrecorded, and the deploy that cannot record it fails rather than
    // promoting a version whose every provisioning build re-runs it.
    let patch = BlockSettingsPatch {
        seed_defaults_hash: Some(code_hash),
        ..Default::default()
    };
    block_settings::upsert_fields(ctx, ADMIN_BLOCK_NAME, patch)
        .await
        .map_err(|e| {
            crate::blocks::errors::db_failed(
                "seed the shared variables: every key was seeded, but recording the seed \
                 (block_settings.seed_defaults_hash) failed",
                e,
            )
        })
}

/// The error for a seed whose writes to `failed` keys failed, of `declared`
/// keys it attempted.
///
/// Classified by the rule every `Init` failure is
/// ([`wafer_run::init_failure_is_transient`]): when every failure is
/// transient — the database unreachable, or the invocation's call budget
/// spent — a retry may clear all of them, so the error is the first failure
/// itself (its code and its detail code, which is how the budget's
/// `ResourceExhausted` reads as transient) with this seed's message. One
/// write refused for any other reason will not clear by retrying, so the
/// first such failure is the one carried.
fn failed_writes(failed: &[(&str, WaferError)], declared: usize) -> WaferError {
    let transient = |e: &WaferError| wafer_run::init_failure_is_transient(e.code, e.detail_code());
    let carried = failed
        .iter()
        .map(|(_, e)| e)
        .find(|e| !transient(e))
        .or_else(|| failed.first().map(|(_, e)| e))
        .cloned()
        .unwrap_or_else(|| WaferError::new(ErrorCode::Internal, "no write failed"));
    let keys = failed
        .iter()
        .map(|(key, e)| format!("{key} ({})", e.message))
        .collect::<Vec<_>>()
        .join("; ");
    WaferError {
        message: format!(
            "seed the shared variables: {} of {declared} keys could not be written, and the \
             seed is left unrecorded so the next provisioning build runs it again: {keys}",
            failed.len()
        ),
        ..carried
    }
}

#[cfg(test)]
mod tests {
    use wafer_run::InputType;

    use super::{ops::MASKED_VALUE, *};
    use crate::{
        config_vars::{FAVICON_URL_KEY, FRONTEND_URL_KEY, LOGO_ICON_URL_KEY},
        test_support::TestContext,
    };

    /// Seed one `variables` row with an explicit `sensitive` flag.
    async fn seed_var(ctx: &dyn Context, key: &str, value: &str, sensitive: bool) {
        variables::insert(
            ctx,
            NewVariable {
                key: key.to_string(),
                value: value.to_string(),
                name: key.to_string(),
                description: String::new(),
                warning: String::new(),
                sensitive,
                updated_by: String::new(),
                block: variables::block_for_key(key),
            },
        )
        .await
        .expect("seed variable");
    }

    /// The site's address is what every link starts with, so a value that is
    /// no such address is refused when it is saved: the answer names the
    /// problem, and nothing is stored.
    #[tokio::test]
    async fn an_address_no_link_can_start_with_is_not_saved() {
        let mut ctx = TestContext::with_admin().await;
        for (address, says) in [
            ("/relative", "https://"),
            ("https://app.example/shop", "path"),
            ("http://app.example", "https"),
        ] {
            let out = ctx.save_setting(FRONTEND_URL_KEY, address).await;
            let answer = wafer_block::http_codec::collect_http_response(out).await;
            let body = String::from_utf8_lossy(&answer.body);
            assert_eq!(answer.status, 400, "{address}: {body}");
            assert!(body.contains(says), "{address}: {body}");
            let row = variables::get_by_key(&ctx.fixture(), FRONTEND_URL_KEY)
                .await
                .expect("read back");
            assert_eq!(row, None, "{address}");
        }
    }

    /// `GET /b/admin/api/settings` never publishes a secret value.
    ///
    /// The endpoint's OpenAPI description promises exactly this, and the
    /// promise rests on two independent halves of `is_sensitive_key`: the
    /// row's `sensitive` flag, and what the KEY says — the `_SECRET` / `_KEY`
    /// suffix convention, or a declaration that calls the var a password. A
    /// key needs only one of them. Nothing tested this before the endpoint was
    /// documented, which is the worst order to do it in.
    #[tokio::test]
    async fn list_masks_every_sensitive_value() {
        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        // Not sensitive: no flag, no suffix.
        seed_var(
            &ctx,
            crate::blocks::admin::fixture_keys::SITE_NAME,
            "Acme",
            false,
        )
        .await;
        // Sensitive by suffix alone (SEC-060): the flag is clear.
        seed_var(
            &ctx,
            crate::blocks::admin::fixture_keys::STRIPE_SECRET,
            "sk_live_realsecret",
            false,
        )
        .await;
        seed_var(
            &ctx,
            crate::blocks::admin::fixture_keys::MAILGUN_API_KEY,
            "key-realsecret",
            false,
        )
        .await;
        // Sensitive by flag alone: `InputType::Password` vars carry neither
        // suffix, and `seed_defaults` is what sets their flag.
        seed_var(
            &ctx,
            crate::blocks::admin::fixture_keys::BOOTSTRAP_ADMIN_PASSWORD,
            "hunter2",
            true,
        )
        .await;

        let body = crate::test_support::output_json(handle_list(&ctx).await).await;
        let by_key: std::collections::HashMap<&str, &serde_json::Value> = body["settings"]
            .as_array()
            .expect("settings is an array")
            .iter()
            .map(|entry| (entry["key"].as_str().expect("key is a string"), entry))
            .collect();

        assert_eq!(
            by_key[crate::blocks::admin::fixture_keys::SITE_NAME]["value"],
            serde_json::json!("Acme"),
            "a non-sensitive value must be published unchanged"
        );
        assert_eq!(
            by_key[crate::blocks::admin::fixture_keys::SITE_NAME]["sensitive"],
            serde_json::json!(false),
            "a non-sensitive variable must say so"
        );
        for masked in [
            crate::blocks::admin::fixture_keys::STRIPE_SECRET,
            crate::blocks::admin::fixture_keys::MAILGUN_API_KEY,
            crate::blocks::admin::fixture_keys::BOOTSTRAP_ADMIN_PASSWORD,
        ] {
            assert_eq!(
                by_key[masked]["value"],
                serde_json::json!(MASKED_VALUE),
                "{masked} must be masked"
            );
            assert_eq!(
                by_key[masked]["sensitive"],
                serde_json::json!(true),
                "{masked} must be flagged sensitive, or a reader cannot tell \
                 the mask from a literal value"
            );
        }

        let raw = body.to_string();
        for secret in ["sk_live_realsecret", "key-realsecret", "hunter2"] {
            assert!(
                !raw.contains(secret),
                "GET /b/admin/api/settings leaked `{secret}`: {raw}"
            );
        }
    }

    /// `seed_payload_hash` is independent of input order (sorts by `key`).
    #[test]
    fn payload_hash_independent_of_input_order() {
        let a = ConfigVar::new("AAA", "first", "1");
        let b = ConfigVar::new("BBB", "second", "2");
        let h1 = seed_payload_hash(&[a.clone(), b.clone()]);
        let h2 = seed_payload_hash(&[b, a]);
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 64);
    }

    /// Hash changes whenever any seed-relevant field changes.
    #[test]
    fn payload_hash_sensitive_to_each_field() {
        let base = vec![ConfigVar::new("KEY", "desc", "def")];
        let h_base = seed_payload_hash(&base);

        let mut name_changed = base.clone();
        name_changed[0].name = "label".into();
        assert_ne!(h_base, seed_payload_hash(&name_changed));

        let mut desc_changed = base.clone();
        desc_changed[0].description = "different".into();
        assert_ne!(h_base, seed_payload_hash(&desc_changed));

        let mut default_changed = base.clone();
        default_changed[0].default = "other".into();
        assert_ne!(h_base, seed_payload_hash(&default_changed));

        let mut warning_changed = base.clone();
        warning_changed[0].warning = "careful".into();
        assert_ne!(h_base, seed_payload_hash(&warning_changed));

        let mut sensitive_changed = base;
        sensitive_changed[0].input_type = InputType::Password;
        assert_ne!(h_base, seed_payload_hash(&sensitive_changed));
    }

    /// End-to-end: after `seed_defaults` runs once, the admin
    /// `block_settings` row carries the current hash. Wiring that hash into
    /// the next cold-start's config snapshot short-circuits `seed_defaults`
    /// before it can touch the `variables` table — even if every row was
    /// deleted between starts.
    #[tokio::test]
    async fn second_call_with_matching_snapshot_hash_short_circuits() {
        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);

        // 1. Run admin migrations so the block_settings + variables tables
        //    exist (with the new seed_defaults_hash column).
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        // 2. First seed run — populates variables + stamps the hash row.
        seed_defaults(&ctx)
            .await
            .expect("seed the shared variables");
        let var_count_after_first = variables::list_all(&ctx)
            .await
            .expect("list variables")
            .len();
        assert!(
            var_count_after_first > 0,
            "first seed_defaults should populate at least one variable"
        );

        // 3. Read the stamped hash from the block_settings row directly.
        let admin_rows: Vec<_> = block_settings::list_all(&ctx)
            .await
            .expect("list block_settings")
            .into_iter()
            .filter(|row| row.block_name == ADMIN_BLOCK_NAME)
            .collect();
        assert_eq!(
            admin_rows.len(),
            1,
            "admin block_settings row should be present after first seed_defaults"
        );
        let stamped_hash = admin_rows[0].seed_defaults_hash.clone();
        let code_hash = seed_payload_hash(&crate::config_vars::shared_config_vars());
        assert_eq!(
            stamped_hash, code_hash,
            "stamped seed_defaults_hash should match current declared vars",
        );

        // 4. Simulate a fresh cold start: build a new TestContext (fresh
        //    in-memory DB — no variables, no block_settings row), but
        //    pre-populate the config snapshot with the stamped hash. This
        //    mirrors what the production loader does on the next boot.
        let mut next_ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&next_ctx)
            .await
            .expect("apply admin migrations on next ctx");
        let snapshot = serde_json::json!({
            ADMIN_BLOCK_NAME: { "enabled": true, "seed_defaults_hash": stamped_hash }
        })
        .to_string();
        next_ctx.set_config(crate::features::BLOCK_SETTINGS_CONFIG_KEY, &snapshot);

        // 5. seed_defaults should short-circuit before any list_all on
        //    variables — leaving the (empty) variables table untouched.
        seed_defaults(&next_ctx)
            .await
            .expect("seed the shared variables");
        let var_count_after_second = variables::list_all(&next_ctx)
            .await
            .expect("list variables on next ctx")
            .len();
        assert_eq!(
            var_count_after_second, 0,
            "seed_defaults should short-circuit when snapshot hash matches; \
             expected 0 rows in fresh variables table, got {var_count_after_second}"
        );
    }

    /// When the snapshot's cached hash differs from the current code hash
    /// (e.g. a new shared var was declared), `seed_defaults` runs again
    /// and re-stamps the row.
    #[tokio::test]
    async fn mismatched_snapshot_hash_re_runs_seed() {
        let mut ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        // Pre-populate the snapshot with a deliberately-wrong hash.
        let snapshot = serde_json::json!({
            ADMIN_BLOCK_NAME: {
                "enabled": true,
                "seed_defaults_hash": "deadbeef".to_string(),
            }
        })
        .to_string();
        ctx.set_config(crate::features::BLOCK_SETTINGS_CONFIG_KEY, &snapshot);

        seed_defaults(&ctx)
            .await
            .expect("seed the shared variables");
        let count = variables::list_all(&ctx)
            .await
            .expect("list variables")
            .len();
        assert!(
            count > 0,
            "mismatched snapshot hash should still run the seed; got 0 rows"
        );
    }

    /// The `seed_defaults_hash` the admin `block_settings` row carries, or
    /// empty when there is no row.
    async fn stored_seed_hash(ctx: &dyn Context) -> String {
        block_settings::list_all(ctx)
            .await
            .expect("list block_settings")
            .into_iter()
            .find(|row| row.block_name == ADMIN_BLOCK_NAME)
            .map(|row| row.seed_defaults_hash)
            .unwrap_or_default()
    }

    /// The next boot as the production loader builds it: the config snapshot
    /// carries whatever hash the database holds.
    async fn snapshot_stored_hash(ctx: &mut TestContext) {
        let snapshot = serde_json::json!({
            ADMIN_BLOCK_NAME: { "enabled": true, "seed_defaults_hash": stored_seed_hash(ctx).await }
        })
        .to_string();
        ctx.set_config(crate::features::BLOCK_SETTINGS_CONFIG_KEY, &snapshot);
    }

    /// One failed write mid-seed fails the seed, naming the key, and leaves
    /// the hash gate unstamped, so the next provisioning build runs the seed
    /// again and finishes it.
    ///
    /// The gate skips the whole function once the stamped hash matches the
    /// declarations. Stamping it over a dropped write — which the seed did,
    /// discarding every write result — left that row's metadata stale (or a
    /// dead asset URL unrepaired) on every later boot, until a release
    /// changed a declaration. The fixture stores one declared var under a
    /// stale name, so its metadata refresh is the one `database.update` on
    /// the table in the run; the injector fails exactly that write, while the
    /// inserts for every other var go through.
    ///
    /// Names `variables::TABLE` only to aim the fault injector;
    /// `tests/repo_door.rs` allowlists it as one.
    #[tokio::test]
    async fn a_failed_seed_write_leaves_the_gate_open_for_the_next_boot() {
        use crate::test_support::FailingDbOpContext;

        let mut ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");
        let declared = crate::config_vars::shared_config_vars();
        let stale = &declared[1];
        assert!(!stale.name.is_empty() && stale.name != stale.key);
        // Stored under its key as its name: the declared name differs.
        seed_var(&ctx, &stale.key, &stale.default, false).await;
        let last = declared
            .iter()
            .rev()
            .find(|v| !v.default.is_empty())
            .expect("a declared var with a default");

        let failing =
            FailingDbOpContext::new(ctx.clone(), vec![("database.update", variables::TABLE)]);
        let err = seed_defaults(&failing)
            .await
            .expect_err("a seed with a failed write fails");
        assert!(
            err.message.contains(&stale.key),
            "the error names the key whose write failed: {}",
            err.message
        );
        assert_eq!(
            err.code,
            ErrorCode::Internal,
            "a write refused for anything but unavailability keeps its code"
        );

        assert!(
            variables::get_by_key(&ctx, &last.key)
                .await
                .expect("read")
                .is_some(),
            "precondition: the seed kept going past the failed write"
        );
        let code_hash = seed_payload_hash(&declared);
        assert_ne!(
            stored_seed_hash(&ctx).await,
            code_hash,
            "a seed with a failed write must not stamp the gate"
        );

        snapshot_stored_hash(&mut ctx).await;
        seed_defaults(&ctx)
            .await
            .expect("seed the shared variables");
        assert_eq!(
            variables::get_by_key(&ctx, &stale.key)
                .await
                .expect("read")
                .expect("row")
                .name,
            stale.name,
            "the next boot re-runs the seed and refreshes the metadata"
        );
        assert_eq!(
            stored_seed_hash(&ctx).await,
            code_hash,
            "a seed whose every write landed stamps the gate"
        );
    }

    /// A failed read of the variables table seeds nothing, stamps nothing
    /// and fails. There is nothing to diff against, and treating it as an
    /// empty table stamped the gate over a seed that never happened.
    ///
    /// Names `variables::TABLE` only to aim the fault injector;
    /// `tests/repo_door.rs` allowlists it as one.
    #[tokio::test]
    async fn a_failed_variables_read_leaves_the_gate_open() {
        use crate::test_support::FailingDbOpContext;

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        let failing =
            FailingDbOpContext::new(ctx.clone(), vec![("database.list", variables::TABLE)]);
        seed_defaults(&failing)
            .await
            .expect_err("a seed that cannot read the table fails");

        assert_ne!(
            stored_seed_hash(&ctx).await,
            seed_payload_hash(&crate::config_vars::shared_config_vars()),
            "a seed that could not read the table must not stamp the gate"
        );
    }

    /// Admin's `Init` seeds on a provisioning build, never on a settled
    /// build that does not migrate (a Cloudflare cold isolate), even when the
    /// declarations changed: the seed's read is refused here, so a seed that
    /// ran would fail `Init`. On a provisioning build it runs, and its failed
    /// read fails `Init`.
    ///
    /// Names `variables::TABLE` only to aim the fault injector.
    #[tokio::test]
    async fn admin_init_seeds_on_a_provisioning_build_only_and_fails_with_it() {
        use wafer_run::{Block as _, LifecycleEvent, LifecycleType};

        use crate::test_support::FailingDbOpContext;

        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let admin = &crate::blocks::admin::migrations::MIGRATIONS;
        ctx.set_config(
            crate::features::BLOCK_SETTINGS_CONFIG_KEY,
            &serde_json::json!({
                ADMIN_BLOCK_NAME: {
                    "migration": {
                        "current_hash": crate::migration_helper::migration_set_hash(admin.sqlite)
                    },
                    "seed_defaults_hash": "a hash an older release stamped",
                }
            })
            .to_string(),
        );
        let init = || LifecycleEvent {
            event_type: LifecycleType::Init,
            data: Vec::new(),
        };
        let refusing = |ctx: &TestContext| {
            FailingDbOpContext::new(ctx.clone(), vec![("database.list", variables::TABLE)])
        };

        crate::blocks::admin::AdminBlock::new()
            .lifecycle(&refusing(&ctx), init())
            .await
            .expect("a settled request-path Init does not seed, so reads nothing to refuse");

        ctx.set_config(crate::migration_helper::RUN_MIGRATIONS_KEY, "1");
        let err = crate::blocks::admin::AdminBlock::new()
            .lifecycle(&refusing(&ctx), init())
            .await
            .expect_err("a provisioning build seeds, and the failed seed fails Init");
        assert!(
            err.message.contains("seed the shared variables"),
            "{}",
            err.message
        );
    }

    /// A seed whose every write landed but whose stamp failed fails too: a
    /// deploy that cannot record its seed is not promoted with the gate open.
    ///
    /// Names `block_settings::TABLE` only to aim the fault injector.
    #[tokio::test]
    async fn a_failed_stamp_fails_the_seed() {
        use crate::test_support::FailingDbOpContext;

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        let failing =
            FailingDbOpContext::new(ctx.clone(), vec![("database.list", block_settings::TABLE)]);
        let err = seed_defaults(&failing)
            .await
            .expect_err("an unrecorded seed fails");
        assert!(
            err.message.contains("seed_defaults_hash"),
            "{}",
            err.message
        );
        assert!(
            variables::get_by_key(&ctx, crate::config_vars::APP_NAME_KEY)
                .await
                .expect("read")
                .is_some(),
            "precondition: the seed's writes landed"
        );
    }

    /// The seed's error is transient only when every failed write was, so
    /// the runtime retries a transient `Init` and nothing else — and a write
    /// the invocation's call budget refused is transient, by its detail code.
    #[test]
    fn a_failed_seed_is_transient_only_when_every_write_was() {
        use wafer_block::wire::database::CALL_BUDGET_EXHAUSTED;
        let budget = || {
            WaferError::new(ErrorCode::ResourceExhausted, "no call left")
                .with_detail_code(CALL_BUDGET_EXHAUSTED)
        };
        let transient =
            |e: &WaferError| wafer_run::init_failure_is_transient(e.code, e.detail_code());

        let spent = failed_writes(
            &[
                ("A", budget()),
                ("B", WaferError::new(ErrorCode::Unavailable, "d1 down")),
            ],
            9,
        );
        assert_eq!(spent.detail_code(), Some(CALL_BUDGET_EXHAUSTED));
        assert!(transient(&spent), "{spent:?}");

        let mixed = failed_writes(
            &[
                ("A", budget()),
                ("B", WaferError::new(ErrorCode::InvalidArgument, "refused")),
            ],
            9,
        );
        assert_eq!(mixed.code, ErrorCode::InvalidArgument);
        assert!(!transient(&mixed), "{mixed:?}");
    }

    /// The seed's error is `Unavailable` only when every failed write was,
    /// so the runtime retries a transient `Init` and nothing else.
    #[test]
    fn a_failed_seed_is_unavailable_only_when_every_write_was() {
        let unavailable = || WaferError::new(ErrorCode::Unavailable, "d1 down");
        let refused = WaferError::new(ErrorCode::InvalidArgument, "refused");
        assert_eq!(
            failed_writes(&[("A", unavailable()), ("B", unavailable())], 9).code,
            ErrorCode::Unavailable
        );
        let mixed = failed_writes(&[("A", unavailable()), ("B", refused)], 9);
        assert_eq!(mixed.code, ErrorCode::InvalidArgument);
        assert!(
            mixed.message.contains("2 of 9") && mixed.message.contains("A (d1 down)"),
            "{}",
            mixed.message
        );
    }

    /// `GET /b/admin/api/settings/all` names a declared key from its
    /// declaration. A block var saved through the settings forms
    /// (`variables::set_by_admin`) is stored with an empty name, and the
    /// listing still calls it what the block declares; a key nothing declares
    /// is described by its stored row.
    #[tokio::test]
    async fn the_full_listing_names_a_declared_key_from_its_declaration() {
        use wafer_run::Block as _;

        use crate::test_support::output_json;

        let mut ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");
        let info = crate::blocks::email::EmailBlock::new().info();
        ctx.register_block_info(&info.name.clone(), info);

        let key = crate::blocks::email::MAILGUN_DOMAIN;
        variables::set_by_admin(
            &ctx.database_service(),
            key,
            "mg.acme.example",
            Some(false),
            crate::features::USER_EDITED_SENTINEL,
        )
        .await
        .expect("save the block var as the settings form does");
        assert_eq!(
            variables::get_by_key(&ctx, key)
                .await
                .expect("read")
                .expect("row")
                .name,
            "",
            "precondition: the settings-form write stores no name"
        );
        let unowned = crate::blocks::admin::fixture_keys::LEGACY_THING;
        variables::insert(
            &ctx,
            NewVariable {
                key: unowned.to_string(),
                value: "kept".to_string(),
                name: "Legacy thing".to_string(),
                description: "stored description".to_string(),
                warning: String::new(),
                sensitive: false,
                updated_by: String::new(),
                block: variables::block_for_key(unowned),
            },
        )
        .await
        .expect("store an unowned row");

        let listing = output_json(handle_list_full(&ctx).await).await;
        let entry = |k: &str| {
            listing
                .as_array()
                .expect("an array")
                .iter()
                .find(|v| v["key"] == k)
                .cloned()
                .unwrap_or_else(|| panic!("{k} is listed: {listing}"))
        };
        let declared = crate::config_vars::var_in(
            &crate::blocks::email::EmailBlock::new().info().config_keys,
            key,
        );
        let mailgun = entry(key);
        assert_eq!(mailgun["name"], declared.name.as_str());
        assert_eq!(mailgun["description"], declared.description.as_str());
        assert_eq!(mailgun["value"], "mg.acme.example");
        let legacy = entry(unowned);
        assert_eq!(legacy["name"], "Legacy thing");
        assert_eq!(legacy["description"], "stored description");
    }

    /// This release's upgrade, for a shared var: a row stored under the old
    /// Title Case name, with an admin-edited value pinned by `updated_by`,
    /// takes the declared name and description and keeps its value and its
    /// pin, so the admin's edit still outranks the environment after the
    /// rename.
    #[tokio::test]
    async fn a_renamed_shared_var_keeps_its_edited_value_and_pin() {
        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");
        let key = crate::config_vars::APP_NAME_KEY;
        variables::insert(
            &ctx,
            NewVariable {
                key: key.to_string(),
                value: "Acme Admin Edit".to_string(),
                name: "App Name".to_string(),
                description: "an older description".to_string(),
                warning: String::new(),
                sensitive: false,
                updated_by: crate::features::USER_EDITED_SENTINEL.to_string(),
                block: variables::block_for_key(key),
            },
        )
        .await
        .expect("store the pre-upgrade row");

        seed_defaults(&ctx)
            .await
            .expect("seed the shared variables");

        let declared = crate::config_vars::shared_var(key);
        let row = variables::get_by_key(&ctx, key)
            .await
            .expect("read")
            .expect("row");
        assert_eq!(
            row.name, declared.name,
            "the stored name follows the declaration"
        );
        assert_eq!(row.description, declared.description);
        assert_eq!(row.value, "Acme Admin Edit", "the value is the admin's");
        assert_eq!(row.updated_by, crate::features::USER_EDITED_SENTINEL);
        assert_eq!(variables::pin_of(&row), Some(variables::Pin::AdminEdit));
    }

    /// SEC-060 regression: the single-key getter must mask a `*_SECRET` value
    /// even when its `sensitive` flag is 0 (the prior code masked on the flag
    /// alone, leaking the secret here).
    #[tokio::test]
    async fn handle_get_masks_secret_suffix_without_flag() {
        use crate::test_support::{admin_msg, output_json};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        // Insert a *_SECRET row with the sensitive flag explicitly unset.
        seed_var(
            &ctx,
            crate::blocks::admin::fixture_keys::STRIPE_SECRET,
            "sk_live_supersecret",
            false,
        )
        .await;

        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "retrieve",
            "/b/admin/api/settings/WAFER_RUN_SHARED__STRIPE_SECRET",
        ));
        let body = output_json(handle_get(&ctx, &msg).await).await;
        // `Record` serializes as `{ id, data: { value, ... } }`.
        assert_eq!(
            body.get("data")
                .and_then(|d| d.get("value"))
                .and_then(|v| v.as_str()),
            Some(MASKED_VALUE),
            "a *_SECRET value must be masked even with the sensitive flag unset"
        );
    }

    /// A `Password`-typed declared var supplied through the process
    /// environment must come back MASKED from the settings read path.
    ///
    /// The boot seeder derived the row's `sensitive` flag from the
    /// `_SECRET`/`_KEY` suffix alone, so
    /// `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD` — declared
    /// `InputType::Password`, ending in neither suffix — landed with
    /// `sensitive = 0`. `is_sensitive_key` was then a union of the stored flag
    /// and the suffix alone, and this key satisfies neither, so `GET
    /// /b/admin/api/settings/{key}` returned the bootstrap password in clear.
    /// `seed_defaults` never repairs it: the declared-vars hash gate
    /// short-circuits once stamped. Both halves are closed now and this test
    /// pins the WRITE one — the reader's own declaration half is pinned by
    /// `a_legacy_unflagged_declared_password_row_is_masked_by_every_read_path`,
    /// which stages the row the writer can no longer produce.
    ///
    /// Drives the real write path (`seed_and_load`) into the real read paths,
    /// not the stored integer, because the integer is only interesting for
    /// what the reader does with it.
    #[tokio::test]
    async fn an_env_supplied_password_var_is_masked_by_the_settings_read_path() {
        use crate::test_support::{admin_msg, output_json};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        let key = crate::blocks::auth::config::BOOTSTRAP_ADMIN_PASSWORD_KEY;
        ctx.seed_env_vars(&[(key, "hunter2")]).await;

        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "retrieve",
            &format!("/b/admin/api/settings/{key}"),
        ));
        let body = output_json(handle_get(&ctx, &msg).await).await;
        assert_eq!(
            body.get("data")
                .and_then(|d| d.get("value"))
                .and_then(|v| v.as_str()),
            Some(MASKED_VALUE),
            "an env-supplied bootstrap password must not be readable through the settings API"
        );

        // The listings publish it too, and both must agree.
        for listing in [
            output_json(handle_list(&ctx).await).await,
            output_json(handle_list_full(&ctx).await).await,
        ] {
            let raw = listing.to_string();
            assert!(
                !raw.contains("hunter2"),
                "a settings listing leaked the bootstrap password: {raw}"
            );
        }
    }

    /// A row an OLDER build stored UNFLAGGED for a declaration-only-sensitive
    /// key must still be masked by every settings read path.
    ///
    /// `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD` is declared
    /// `InputType::Password` and spelled with neither `_SECRET` nor `_KEY`, so
    /// the stored flag was the only thing the readers consulted — and on a
    /// deployment that has not yet run `repair_sensitive_flags` (on Cloudflare,
    /// one with no `/_deploy/init` since the upgrade) that flag is still `0`.
    /// The edit modal already masks such a row off the DECLARATION
    /// (`handle_edit_variable_form`'s `show_sensitive`); these three endpoints
    /// published the password verbatim in the same window. The modal's source
    /// and the read paths' have to be the same source.
    ///
    /// Stages the row in the variables TABLE, not the boot snapshot, and drives
    /// the three real handlers.
    #[tokio::test]
    async fn a_legacy_unflagged_declared_password_row_is_masked_by_every_read_path() {
        use crate::test_support::{admin_msg, output_json};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        let key = crate::blocks::auth::config::BOOTSTRAP_ADMIN_PASSWORD_KEY;
        assert!(
            !crate::config_vars::has_sensitive_suffix(key),
            "the point of this test is a key the suffix rule cannot catch"
        );
        assert!(
            crate::config_vars::is_sensitive_for_storage(key),
            "and one the declaration does call sensitive"
        );

        // `variables::insert` would raise the flag on the way in — this is the
        // row an older build left behind, so it goes in unflagged.
        variables::seed_row_with_flag(&ctx, key, "hunter2", 0).await;

        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "retrieve",
            &format!("/b/admin/api/settings/{key}"),
        ));
        let body = output_json(handle_get(&ctx, &msg).await).await;
        assert_eq!(
            body.get("data")
                .and_then(|d| d.get("value"))
                .and_then(|v| v.as_str()),
            Some(MASKED_VALUE),
            "an unrepaired bootstrap-password row must not be readable through the settings API"
        );

        for listing in [
            output_json(handle_list(&ctx).await).await,
            output_json(handle_list_full(&ctx).await).await,
        ] {
            let raw = listing.to_string();
            assert!(
                !raw.contains("hunter2"),
                "a settings listing leaked an unrepaired bootstrap password: {raw}"
            );
        }
    }

    /// A client that reads a sensitive setting and writes what it read back
    /// must not be able to replace the secret with the mask.
    ///
    /// `GET /b/admin/api/settings/{key}` answers `"********"` for a sensitive
    /// key, and `PATCH` stored the request value verbatim — so the read/modify/
    /// write loop every JSON client is built around (GET the settings, change
    /// one, PATCH them back) overwrote every OTHER secret with eight asterisks.
    /// The worst case is a LIVE `..._BOOTSTRAP_ADMIN_TOKEN`, which is what
    /// provisions the first admin: destroying it strands the deployment with no
    /// admin path, and on Cloudflare there is no process environment to re-seed
    /// it from.
    ///
    /// Drives the two real handlers, GET into PATCH, with the row staged in the
    /// `variables` table — a hand-built mask string would prove only that the
    /// constant is refused, not that the round trip produces it.
    #[tokio::test]
    async fn patching_back_a_masked_value_cannot_overwrite_the_secret() {
        use crate::test_support::{admin_msg, output_json};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        let key = crate::blocks::auth::config::BOOTSTRAP_ADMIN_TOKEN_KEY;
        seed_var(&ctx, key, "live-bootstrap-token", true).await;

        // What the client reads.
        let get = crate::blocks::admin::test_support::routed(admin_msg(
            "retrieve",
            &format!("/b/admin/api/settings/{key}"),
        ));
        let read_back = output_json(handle_get(&ctx, &get).await).await["data"]["value"]
            .as_str()
            .expect("the getter publishes a value")
            .to_string();
        assert_eq!(
            read_back, MASKED_VALUE,
            "the read path masks it, which is what makes the write path reachable"
        );

        // ...and what it writes straight back.
        let put = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            &format!("/b/admin/api/settings/{key}"),
        ));
        let body = serde_json::to_vec(&serde_json::json!({ "value": read_back }))
            .expect("serialize request body");
        let refused = wafer_block::http_codec::collect_http_response(
            handle_set(&ctx, &put, InputStream::from_bytes(body)).await,
        )
        .await;

        assert_eq!(
            variables::get_by_key(&ctx, key)
                .await
                .expect("read the row back")
                .expect("the row is still there")
                .value,
            "live-bootstrap-token",
            "a masked round trip must not overwrite the stored secret",
        );
        assert_eq!(
            refused.status, 400,
            "and the client must be told, not given a 200 for a write that did not happen",
        );
        let text = String::from_utf8(refused.body).expect("UTF-8 body");
        assert!(
            text.contains("is the mask"),
            "as the mask it is, not as a token that is too short: {text}"
        );
    }

    /// The admin API refuses a session lifetime past its bound, on create and
    /// on update, and leaves what is stored alone.
    ///
    /// `100000000` days put the refresh expiry past the last date chrono can
    /// represent, where the addition panicked and aborted the native server on
    /// every login. Drives the two real handlers.
    #[tokio::test]
    async fn an_out_of_range_session_lifetime_is_refused_by_the_settings_api() {
        use crate::test_support::{admin_msg, output_http_status};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");
        let key = crate::blocks::auth::config::SESSION_LIFETIME_DAYS_KEY;

        let post = crate::blocks::admin::test_support::routed(admin_msg(
            "create",
            "/b/admin/api/settings",
        ));
        let body = serde_json::to_vec(&serde_json::json!({
            "key": key,
            "value": "100000000",
            "sensitive": false,
        }))
        .expect("serialize request body");
        let status =
            output_http_status(handle_create(&ctx, &post, InputStream::from_bytes(body)).await)
                .await;
        assert_eq!(status, 400, "create must refuse an out-of-range lifetime");
        assert!(
            variables::get_by_key(&ctx, key)
                .await
                .expect("read back")
                .is_none(),
            "a refused create must not leave a row behind"
        );

        seed_var(&ctx, key, "7", false).await;
        let put = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            &format!("/b/admin/api/settings/{key}"),
        ));
        for refused in ["100000000", "0", "3651"] {
            let body = serde_json::to_vec(&serde_json::json!({ "value": refused }))
                .expect("serialize request body");
            let status =
                output_http_status(handle_set(&ctx, &put, InputStream::from_bytes(body)).await)
                    .await;
            assert_eq!(status, 400, "update must refuse {refused:?}");
        }
        assert_eq!(
            variables::get_by_key(&ctx, key)
                .await
                .expect("read back")
                .expect("the row is still there")
                .value,
            "7",
            "a refused update must leave the stored lifetime alone"
        );

        let body = serde_json::to_vec(&serde_json::json!({ "value": "30" }))
            .expect("serialize request body");
        let status =
            output_http_status(handle_set(&ctx, &put, InputStream::from_bytes(body)).await).await;
        assert_eq!(status, 200, "an in-range lifetime is accepted");
    }

    /// Every request that stores a variable takes a token secret the next
    /// start can use, and no shorter one. 31 bytes answer a 400 that names the
    /// key and the shortest length but not the value, and leave the table as
    /// it was; 32 bytes are stored.
    ///
    /// Through the admin block's own dispatch: the JSON API's create and
    /// update, then the create and edit forms of the Variables page.
    #[tokio::test]
    async fn every_variable_writer_takes_a_token_secret_of_32_bytes_and_no_shorter_one() {
        use wafer_block::http_codec::collect_http_response;

        use crate::{
            blocks::{
                admin::{AdminBlock, ADMIN_BLOCK_ID},
                auth::JWT_SECRET_KEY,
            },
            test_support::admin_msg,
        };

        const STORED: &str = "the secret this deployment runs with";
        const SHORT: &str = "0123456789abcdef0123456789abcde";
        const ENOUGH: &str = "0123456789abcdef0123456789abcdef";
        assert_eq!((SHORT.len(), ENOUGH.len()), (31, 32));

        let json_api = "/b/admin/api/settings";
        let forms = "/b/admin/variables";
        type Body = fn(&str) -> String;
        let writers: [(&str, String, Body); 4] = [
            ("create", json_api.to_string(), |value| {
                serde_json::json!({ "key": JWT_SECRET_KEY, "value": value }).to_string()
            }),
            ("update", format!("{json_api}/{JWT_SECRET_KEY}"), |value| {
                serde_json::json!({ "value": value }).to_string()
            }),
            ("create", forms.to_string(), |value| {
                format!("key={JWT_SECRET_KEY}&value={value}")
            }),
            ("update", format!("{forms}/{JWT_SECRET_KEY}"), |value| {
                format!("value={value}")
            }),
        ];
        for (action, path, body) in writers {
            let ctx = TestContext::with_admin().await.running_as(ADMIN_BLOCK_ID);
            let before = (action == "update").then(|| STORED.to_string());
            if let Some(stored) = &before {
                seed_var(&ctx, JWT_SECRET_KEY, stored, true).await;
            }
            let send = |value: &str| {
                let input = InputStream::from_bytes(body(value).into_bytes());
                let msg = admin_msg(action, &path);
                let ctx = &ctx;
                async move {
                    let block = AdminBlock::new();
                    let out = wafer_run::Block::handle(&block, ctx, msg, input).await;
                    let answer = collect_http_response(out).await;
                    let text = String::from_utf8(answer.body).expect("UTF-8 body");
                    (answer.status, text)
                }
            };

            let (status, text) = send(SHORT).await;
            assert_eq!(status, 400, "{action} {path}: {text}");
            assert!(
                text.contains(JWT_SECRET_KEY) && text.contains("at least 32 bytes"),
                "{action} {path}: {text}"
            );
            assert!(!text.contains(SHORT), "{action} {path}: {text}");
            assert_eq!(
                stored_value(&ctx, JWT_SECRET_KEY).await,
                before,
                "{action} {path}: a refused value changes nothing"
            );

            let (status, text) = send(ENOUGH).await;
            assert_eq!(status, 200, "{action} {path}: {text}");
            assert_eq!(
                stored_value(&ctx, JWT_SECRET_KEY).await.as_deref(),
                Some(ENOUGH),
                "{action} {path}"
            );
        }
    }

    /// The settings API stores a bootstrap token of the shortest allowed
    /// length. One character less answers a 400 that gives the key and that
    /// length but not the token, on create and on update, and changes nothing.
    #[tokio::test]
    async fn the_settings_api_takes_a_bootstrap_token_of_the_shortest_length_and_no_shorter_one() {
        use wafer_block::http_codec::collect_http_response;

        use crate::{
            blocks::{
                admin::{test_support::routed, ADMIN_BLOCK_ID},
                auth::config::{BOOTSTRAP_ADMIN_TOKEN_KEY as KEY, BOOTSTRAP_ADMIN_TOKEN_MIN_LEN},
            },
            test_support::{admin_msg, bootstrap_token},
        };

        let ctx = TestContext::with_admin().await.running_as(ADMIN_BLOCK_ID);
        let enough = bootstrap_token("stored");
        let short = &enough[1..];
        let post = |value: &str| {
            let body = serde_json::json!({ "key": KEY, "value": value }).to_string();
            let msg = routed(admin_msg("create", "/b/admin/api/settings"));
            let ctx = &ctx;
            async move {
                let input = InputStream::from_bytes(body.into_bytes());
                collect_http_response(handle_create(ctx, &msg, input).await).await
            }
        };
        let patch = |value: &str| {
            let body = serde_json::json!({ "value": value }).to_string();
            let msg = routed(admin_msg("update", &format!("/b/admin/api/settings/{KEY}")));
            let ctx = &ctx;
            async move {
                let input = InputStream::from_bytes(body.into_bytes());
                collect_http_response(handle_set(ctx, &msg, input).await).await
            }
        };
        let assert_refused = |answer: wafer_block::http_codec::HttpResponseParts| {
            let text = String::from_utf8(answer.body).expect("UTF-8 body");
            assert_eq!(answer.status, 400, "{text}");
            assert!(
                text.contains(KEY)
                    && text.contains(&format!(
                        "at least {BOOTSTRAP_ADMIN_TOKEN_MIN_LEN} characters"
                    )),
                "{text}"
            );
            assert!(!text.contains(short), "{text}");
        };

        assert_refused(post(short).await);
        assert_eq!(stored_value(&ctx, KEY).await, None);
        assert_eq!(post(&enough).await.status, 200);
        assert_refused(patch(short).await);
        assert_eq!(stored_value(&ctx, KEY).await, Some(enough));
    }

    /// The remedy the refusal names has to exist: a `PATCH` that leaves `value`
    /// out changes only the fields it carries.
    ///
    /// Without it the refusal would be a dead end for a sensitive key — the
    /// only value a client can read is the mask, and the mask is now refused,
    /// so there would be no way to change the `sensitive` flag (or, later, any
    /// other column) without also knowing the secret.
    #[tokio::test]
    async fn patching_without_a_value_leaves_the_stored_value_alone() {
        use crate::test_support::{admin_msg, output_http_status};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        // An ad hoc row: sensitive by the operator's flag alone, so the flag is
        // a thing that can legitimately be turned off.
        seed_var(
            &ctx,
            crate::blocks::admin::fixture_keys::MY_SERVICE_HANDLE,
            "acme-prod",
            true,
        )
        .await;

        let put = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            "/b/admin/api/settings/WAFER_RUN_SHARED__MY_SERVICE_HANDLE",
        ));
        let body = serde_json::to_vec(&serde_json::json!({ "sensitive": false }))
            .expect("serialize request body");
        let status =
            output_http_status(handle_set(&ctx, &put, InputStream::from_bytes(body)).await).await;
        assert_eq!(status, 200, "a value-less PATCH is a valid partial update");

        let row =
            variables::get_by_key(&ctx, crate::blocks::admin::fixture_keys::MY_SERVICE_HANDLE)
                .await
                .expect("read the row back")
                .expect("the row is still there");
        assert_eq!(row.value, "acme-prod", "the value column is untouched");
        assert!(!row.sensitive, "and the field that was sent did change");
    }

    /// The echoed row never carries a value the request did not supply.
    ///
    /// The echo used to be masked on the POST-WRITE flag alone, and this exact
    /// request lowers it: an ad hoc row is sensitive by its column only — the
    /// key says nothing — so `PATCH {"sensitive": false}` cleared the flag,
    /// `is_sensitive_key` then answered false, and the response body carried
    /// the plaintext secret back in a request that supplied no value. Making
    /// `value` optional is what created that read; before it, an unflag was
    /// impossible without also overwriting the value it would expose.
    #[tokio::test]
    async fn a_value_less_patch_never_echoes_the_stored_value() {
        use crate::test_support::{admin_msg, output_json};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");
        seed_var(
            &ctx,
            crate::blocks::admin::fixture_keys::MY_SERVICE_HANDLE,
            "acme-prod",
            true,
        )
        .await;

        let put = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            "/b/admin/api/settings/WAFER_RUN_SHARED__MY_SERVICE_HANDLE",
        ));
        let body = serde_json::to_vec(&serde_json::json!({ "sensitive": false }))
            .expect("serialize request body");
        let echoed = output_json(handle_set(&ctx, &put, InputStream::from_bytes(body)).await).await;

        assert_ne!(
            echoed["data"]["value"],
            serde_json::json!("acme-prod"),
            "a request that supplied no value must not be answered with one: {echoed}",
        );
        assert!(
            echoed["data"].get("value").is_none(),
            "and the way it is not answered is ABSENCE, not a substituted mask — see \
             `a_value_less_patch_on_a_plain_row_does_not_invent_a_mask` for what \
             substituting one did to rows nothing masks: {echoed}",
        );
    }

    /// A value-less PATCH on a row NOTHING masks must not answer with a mask.
    ///
    /// Substituting `MASKED_VALUE` was the wrong way to spell "this field was
    /// not returned", and it re-opened this PR's own hazard from the other
    /// side: the echo for a plain row said `"********"`, and a client that
    /// replayed what it had just read stored that string as the value — with
    /// `is_masked_submission` correctly declining to stop it, because for a row
    /// nothing masks `"********"` is an ordinary value. The field is simply
    /// absent from the record now, which is what "no value" means in a JSON
    /// object and what the request itself said.
    #[tokio::test]
    async fn a_value_less_patch_on_a_plain_row_does_not_invent_a_mask() {
        use crate::test_support::{admin_msg, output_json};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");
        seed_var(
            &ctx,
            crate::blocks::admin::fixture_keys::SITE_MOTTO,
            "move fast",
            false,
        )
        .await;

        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            "/b/admin/api/settings/WAFER_RUN_SHARED__SITE_MOTTO",
        ));
        let body = serde_json::to_vec(&serde_json::json!({ "sensitive": false }))
            .expect("serialize request body");
        let echoed = output_json(handle_set(&ctx, &msg, InputStream::from_bytes(body)).await).await;
        assert!(
            echoed["data"].get("value").is_none(),
            "a field the request did not supply must be absent, not masked: {echoed}"
        );

        // The read/modify/write client, replaying exactly the fields it was
        // handed. With `value` absent there is nothing to replay.
        let mut replay = serde_json::Map::new();
        if let Some(value) = echoed["data"].get("value") {
            replay.insert("value".to_string(), value.clone());
        }
        replay.insert("sensitive".to_string(), serde_json::json!(false));
        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            "/b/admin/api/settings/WAFER_RUN_SHARED__SITE_MOTTO",
        ));
        let body =
            serde_json::to_vec(&serde_json::Value::Object(replay)).expect("serialize request body");
        let _ = crate::test_support::output_http_status(
            handle_set(&ctx, &msg, InputStream::from_bytes(body)).await,
        )
        .await;

        assert_eq!(
            variables::get_by_key(&ctx, crate::blocks::admin::fixture_keys::SITE_MOTTO)
                .await
                .expect("read back")
                .expect("row")
                .value,
            "move fast",
            "replaying the echo must not destroy the value it stood for",
        );
    }

    /// A `PATCH` that supplies no value must not CREATE the row it would then
    /// have to leave empty.
    ///
    /// `update_variable` upserts, and the "Nothing to update" guard only closes
    /// the both-fields-absent case — so `{"sensitive": true}` on a key with no
    /// stored row skipped the `if let Some(value)` block entirely, which is
    /// where the sensitive-empty guard lives, and created a row with `value:
    /// ""`. Before `value` became optional the equivalent `{"value": ""}` was
    /// refused by that guard, so optionality removed a check that had been
    /// running only because the field was always present.
    ///
    /// The blank row is then permanent AND load-bearing: `seed_and_load` seeds
    /// through `insert_if_absent`, which skips any key that already has a row,
    /// and `delete_variable` refuses a declared `WAFER_RUN_SHARED__*` row. One
    /// such request against the bootstrap token disables the environment path
    /// for it forever — the lockout class this whole change exists to prevent.
    #[tokio::test]
    async fn a_value_less_patch_does_not_create_a_blank_row() {
        use crate::test_support::{admin_msg, output_http_status};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        let key = crate::blocks::auth::config::BOOTSTRAP_ADMIN_TOKEN_KEY;
        let put = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            &format!("/b/admin/api/settings/{key}"),
        ));
        let body = serde_json::to_vec(&serde_json::json!({ "sensitive": true }))
            .expect("serialize request body");
        let status =
            output_http_status(handle_set(&ctx, &put, InputStream::from_bytes(body)).await).await;

        assert!(
            variables::get_by_key(&ctx, key)
                .await
                .expect("read back")
                .is_none(),
            "a PATCH with no value must not create a row the boot seeder can never fill",
        );
        assert_eq!(status, 400);
    }

    /// `POST` must not create a blank row for a key something masks either.
    ///
    /// The same row by the other route, and this one predates the change:
    /// `ops::create_variable` has never had an empty-value guard, so
    /// `POST {"key": "...BOOTSTRAP_ADMIN_TOKEN", "value": ""}` produced exactly
    /// the permanent blank row above. Closed here because the guard belongs to
    /// the write, not to one surface's request shape.
    #[tokio::test]
    async fn creating_a_masked_key_with_an_empty_value_is_refused() {
        use crate::test_support::{admin_msg, output_http_status};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        let key = crate::blocks::auth::config::BOOTSTRAP_ADMIN_TOKEN_KEY;
        let post = crate::blocks::admin::test_support::routed(admin_msg(
            "create",
            "/b/admin/api/settings",
        ));
        let body = serde_json::to_vec(&serde_json::json!({ "key": key, "value": "" }))
            .expect("serialize request body");
        let status =
            output_http_status(handle_create(&ctx, &post, InputStream::from_bytes(body)).await)
                .await;

        assert!(
            variables::get_by_key(&ctx, key)
                .await
                .expect("read back")
                .is_none(),
            "a create with an empty value must not store a masked key as blank",
        );
        assert_eq!(status, 400);

        // A plain variable may still be created empty — the guard is about what
        // is masked, not about emptiness.
        let post = crate::blocks::admin::test_support::routed(admin_msg(
            "create",
            "/b/admin/api/settings",
        ));
        let body = serde_json::to_vec(&serde_json::json!({
            "key": crate::blocks::admin::fixture_keys::SITE_NOTES, "value": "", "sensitive": false
        }))
        .expect("serialize request body");
        assert_eq!(
            output_http_status(handle_create(&ctx, &post, InputStream::from_bytes(body)).await)
                .await,
            200,
        );
    }

    /// A create that asks to be masked needs a value as much as one whose key
    /// is a secret's, and absent `sensitive` asks for it.
    #[tokio::test]
    async fn creating_an_empty_variable_marked_sensitive_is_refused() {
        use crate::{
            blocks::admin::fixture_keys::SITE_NOTES,
            test_support::{admin_msg, output_http_status},
        };

        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let create = |body: serde_json::Value| {
            let msg = admin_msg("create", "/b/admin/api/settings");
            let ctx = &ctx;
            async move {
                let input = InputStream::from_bytes(body.to_string().into_bytes());
                output_http_status(handle_create(ctx, &msg, input).await).await
            }
        };
        for body in [
            serde_json::json!({ "key": SITE_NOTES, "value": "", "sensitive": true }),
            serde_json::json!({ "key": SITE_NOTES, "value": "" }),
            serde_json::json!({ "key": SITE_NOTES }),
        ] {
            assert_eq!(create(body.clone()).await, 400, "{body}");
            let row = variables::get_by_key(&ctx, SITE_NOTES).await.expect("read");
            assert!(row.is_none(), "{body}");
        }

        let body = serde_json::json!({ "key": SITE_NOTES, "value": "v", "sensitive": true });
        assert_eq!(create(body).await, 200);
        let row = variables::get_by_key(&ctx, SITE_NOTES)
            .await
            .expect("read")
            .expect("stored");
        assert_eq!((row.value.as_str(), row.sensitive), ("v", true));
    }

    /// A sensitive variable holding nothing reads as empty on every read
    /// route, still flagged; one holding a value reads as the mask.
    #[tokio::test]
    async fn an_empty_sensitive_value_is_not_masked() {
        use crate::{
            blocks::admin::fixture_keys::{MY_SERVICE_TOKEN, STRIPE_SECRET},
            test_support::{admin_msg, output_json},
        };

        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        ctx.store_variable(MY_SERVICE_TOKEN, "", true).await;
        ctx.store_variable(STRIPE_SECRET, "sk-stored", true).await;

        let list = output_json(handle_list(&ctx).await).await;
        let full = output_json(handle_list_full(&ctx).await).await;
        for (key, shown) in [(MY_SERVICE_TOKEN, ""), (STRIPE_SECRET, MASKED_VALUE)] {
            for rows in [&list["settings"], &full] {
                let row = rows
                    .as_array()
                    .expect("a list")
                    .iter()
                    .find(|row| row["key"] == key)
                    .expect("listed");
                assert_eq!(row["value"], shown, "{row}");
                assert_eq!(row["sensitive"], true, "{row}");
            }
            let msg = crate::blocks::admin::test_support::routed(admin_msg(
                "retrieve",
                &format!("/b/admin/api/settings/{key}"),
            ));
            let one = output_json(handle_get(&ctx, &msg).await).await;
            assert_eq!(one["data"]["value"], shown, "{one}");
        }
    }

    /// Making both fields optional must not make an empty body a way to
    /// conjure a blank row: `update_variable` upserts, so `PATCH {}` on an
    /// unstored key would create one.
    #[tokio::test]
    async fn patching_with_no_fields_at_all_is_refused() {
        use crate::test_support::{admin_msg, output_http_status};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        let put = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            "/b/admin/api/settings/WAFER_RUN_SHARED__NOT_STORED_YET",
        ));
        let status = output_http_status(
            handle_set(&ctx, &put, InputStream::from_bytes(b"{}".to_vec())).await,
        )
        .await;
        assert_eq!(status, 400);
        assert!(
            variables::get_by_key(&ctx, crate::blocks::admin::fixture_keys::NOT_STORED_YET)
                .await
                .expect("read back")
                .is_none(),
            "a field-less PATCH must not create a row",
        );
    }

    /// The refusal is scoped to keys whose value the reader masks. A variable
    /// that is not sensitive may hold the literal string — it is only a mask
    /// where something masked it.
    #[tokio::test]
    async fn a_non_sensitive_variable_may_hold_the_mask_string() {
        use crate::test_support::{admin_msg, output_http_status};

        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");
        seed_var(
            &ctx,
            crate::blocks::admin::fixture_keys::PASSWORD_PLACEHOLDER_TEXT,
            "type here",
            false,
        )
        .await;

        let put = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            "/b/admin/api/settings/WAFER_RUN_SHARED__PASSWORD_PLACEHOLDER_TEXT",
        ));
        let body = serde_json::to_vec(&serde_json::json!({ "value": MASKED_VALUE }))
            .expect("serialize request body");
        assert_eq!(
            output_http_status(handle_set(&ctx, &put, InputStream::from_bytes(body)).await).await,
            200,
        );
        assert_eq!(
            variables::get_by_key(
                &ctx,
                crate::blocks::admin::fixture_keys::PASSWORD_PLACEHOLDER_TEXT
            )
            .await
            .expect("read the row back")
            .expect("the row is still there")
            .value,
            MASKED_VALUE,
        );
    }

    /// Read one variable row's `value` column.
    async fn stored_value(ctx: &dyn Context, key: &str) -> Option<String> {
        variables::get_by_key(ctx, key)
            .await
            .expect("get variable")
            .map(|row| row.value)
    }

    /// Releases before the pixel-art mark seeded `LOGO_URL` with the built-in
    /// raster wordmark's content-hashed URL. That asset and its route are
    /// gone, so a deployment still carrying the seeded value renders a broken
    /// image on every auth card, sidebar and account card. `seed_defaults`
    /// must clear it back to blank so the app-name fallback takes over.
    #[tokio::test]
    async fn seed_defaults_clears_the_removed_builtin_wordmark_url() {
        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        // Exactly what an older release's `seed_defaults` wrote: the route
        // prefix plus that release's content hash.
        seed_var(
            &ctx,
            crate::config_vars::LOGO_URL_KEY,
            "/b/static/impresspress-logo-long-1f4c8ab2.png",
            false,
        )
        .await;

        seed_defaults(&ctx)
            .await
            .expect("seed the shared variables");

        assert_eq!(
            stored_value(&ctx, crate::config_vars::LOGO_URL_KEY)
                .await
                .as_deref(),
            Some(""),
            "a persisted pointer at the removed built-in wordmark must be \
             cleared so the app-name fallback renders"
        );
    }

    /// The repair reaches a *real* upgrade, not just a blank slate.
    ///
    /// The seed short-circuits when the stamped `seed_defaults_hash` matches
    /// the current declared vars, so the repair only ever runs if that gate
    /// opens. It does: this release changed `LOGO_URL`'s declared default
    /// *and* its description, both of which feed `seed_payload_hash`, so any
    /// older release's stamped hash necessarily differs. This pins that —
    /// stamp a prior release's hash, then assert the stale value is still
    /// repaired.
    #[tokio::test]
    async fn stale_wordmark_is_repaired_through_a_prior_releases_stamped_hash() {
        let mut ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        // A prior release's declared LOGO_URL: the old description, and the
        // built-in wordmark URL as the default. Its hash is what that release
        // would have stamped.
        let mut prior = crate::config_vars::shared_config_vars();
        let logo = prior
            .iter_mut()
            .find(|v| v.key == crate::config_vars::LOGO_URL_KEY)
            .expect("LOGO_URL must be a declared shared var");
        logo.description = "Logo shown in header and emails".into();
        logo.default = "/b/static/impresspress-logo-long-1f4c8ab2.png".into();
        let prior_hash = seed_payload_hash(&prior);

        ctx.set_config(
            crate::features::BLOCK_SETTINGS_CONFIG_KEY,
            &serde_json::json!({
                ADMIN_BLOCK_NAME: { "enabled": true, "seed_defaults_hash": prior_hash }
            })
            .to_string(),
        );
        seed_var(
            &ctx,
            crate::config_vars::LOGO_URL_KEY,
            "/b/static/impresspress-logo-long-1f4c8ab2.png",
            false,
        )
        .await;

        seed_defaults(&ctx)
            .await
            .expect("seed the shared variables");

        assert_eq!(
            stored_value(&ctx, crate::config_vars::LOGO_URL_KEY)
                .await
                .as_deref(),
            Some(""),
            "the hash gate must open on upgrade so the repair runs"
        );
    }

    /// The repair above is scoped to the built-in wordmark's own route. An
    /// operator's white-label logo is their data and must survive untouched.
    #[tokio::test]
    async fn seed_defaults_keeps_an_operator_configured_logo_url() {
        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        seed_var(
            &ctx,
            crate::config_vars::LOGO_URL_KEY,
            "https://acme.example/wordmark.png",
            false,
        )
        .await;

        seed_defaults(&ctx)
            .await
            .expect("seed the shared variables");

        assert_eq!(
            stored_value(&ctx, crate::config_vars::LOGO_URL_KEY)
                .await
                .as_deref(),
            Some("https://acme.example/wordmark.png"),
            "a white-labelled logo URL must not be cleared"
        );
    }

    /// The repair is not specific to the removed wordmark. Any release that
    /// changes an asset's bytes changes its content hash, and the previous
    /// hash is already seeded into every existing deployment's database —
    /// so the sidebar mark and the browser tab icon go dead on upgrade
    /// exactly like the wordmark did. Unlike the wordmark, these assets still
    /// exist, so the repair must point them at the *current* default rather
    /// than blank.
    #[tokio::test]
    async fn seed_defaults_repairs_stale_builtin_logo_and_favicon_urls() {
        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        // What a release built before the artwork changed would have seeded:
        // the right route, a hash this build no longer serves.
        seed_var(
            &ctx,
            LOGO_ICON_URL_KEY,
            "/b/static/impresspress-logo-5e884a3a.png",
            false,
        )
        .await;
        seed_var(
            &ctx,
            FAVICON_URL_KEY,
            "/b/static/favicon-2845a6ac.ico",
            false,
        )
        .await;

        seed_defaults(&ctx)
            .await
            .expect("seed the shared variables");

        assert_eq!(
            stored_value(&ctx, LOGO_ICON_URL_KEY).await.as_deref(),
            Some(crate::ui::assets::logo_icon_url().as_str()),
            "a stale built-in logo URL must be repaired to the current asset"
        );
        assert_eq!(
            stored_value(&ctx, FAVICON_URL_KEY).await.as_deref(),
            Some(crate::ui::assets::favicon_url().as_str()),
            "a stale built-in favicon URL must be repaired to the current asset"
        );
    }

    /// A row already naming the current asset is left alone — the repair is
    /// idempotent, and must not churn a write on every boot.
    #[tokio::test]
    async fn seed_defaults_leaves_a_current_builtin_logo_url_untouched() {
        let ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");

        let current = crate::ui::assets::logo_icon_url();
        seed_var(&ctx, LOGO_ICON_URL_KEY, &current, false).await;

        seed_defaults(&ctx)
            .await
            .expect("seed the shared variables");

        assert_eq!(
            stored_value(&ctx, LOGO_ICON_URL_KEY).await.as_deref(),
            Some(current.as_str()),
        );
    }
}

#[cfg(test)]
mod create_tests {
    use wafer_run::InputStream;

    use super::*;
    use crate::test_support::{admin_msg, collect_or_panic, TestContext};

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

    async fn create(ctx: &dyn Context, body: serde_json::Value) {
        let out = handle_create(
            ctx,
            &admin_msg("create", "/b/admin/api/settings"),
            InputStream::from_bytes(serde_json::to_vec(&body).unwrap()),
        )
        .await;
        collect_or_panic(out).await;
    }

    /// `POST /b/admin/api/settings` with a key that is already stored answers
    /// **409**, not the 500 the 2026-09-10 live-server audit found. The
    /// classification lives in `ops::create_variable`; this pins that the JSON
    /// surface publishes it rather than reshaping it on the way out.
    #[tokio::test]
    async fn creating_an_existing_key_answers_conflict() {
        let ctx = admin_ctx().await;
        create(
            &ctx,
            serde_json::json!({"key": crate::blocks::admin::fixture_keys::SITE_MOTTO, "value": "one"}),
        )
        .await;

        let out = handle_create(
            &ctx,
            &admin_msg("create", "/b/admin/api/settings"),
            InputStream::from_bytes(
                serde_json::to_vec(&serde_json::json!({"key": crate::blocks::admin::fixture_keys::SITE_MOTTO, "value": "two"}))
                    .unwrap(),
            ),
        )
        .await;
        assert_eq!(crate::test_support::output_http_status(out).await, 409);
    }

    /// `POST /b/admin/api/settings` with a key the naming rule refuses
    /// answers **400** saying what a valid key looks like, and stores
    /// nothing. "bad key!" is the key the 2026-10 admin review found stored.
    #[tokio::test]
    async fn creating_a_malformed_key_is_a_400_that_says_what_is_valid() {
        let ctx = admin_ctx().await;
        for key in [
            "bad key!",
            "MY_SETTING",
            "impresspress__email__from",
            "IMPRESSPRESS__EMAIL",
        ] {
            let out = handle_create(
                &ctx,
                &admin_msg("create", "/b/admin/api/settings"),
                InputStream::from_bytes(
                    serde_json::to_vec(&serde_json::json!({"key": key, "value": "v"})).unwrap(),
                ),
            )
            .await;
            let body = crate::test_support::output_http_json(out).await;
            assert_eq!(
                body["error"],
                serde_json::json!("InvalidArgument"),
                "{key}: {body}"
            );
            let message = body["message"].as_str().unwrap_or_default();
            assert!(
                message.contains(crate::config_vars::VARIABLE_KEY_FORMAT),
                "{key}: the 400 must say what a valid key looks like: {message}"
            );
            assert!(
                variables::get_by_key(&ctx, key)
                    .await
                    .expect("read")
                    .is_none(),
                "{key} must not be stored"
            );
        }
    }

    /// `PATCH /b/admin/api/settings/{key}` upserts, so it is a create path
    /// too, and refuses a malformed key with the same 400.
    #[tokio::test]
    async fn a_patch_cannot_create_a_malformed_key() {
        let ctx = admin_ctx().await;
        let msg = crate::blocks::admin::test_support::routed(admin_msg(
            "update",
            "/b/admin/api/settings/bad%20key!",
        ));
        let out = handle_set(
            &ctx,
            &msg,
            InputStream::from_bytes(
                serde_json::to_vec(&serde_json::json!({"value": "v"})).unwrap(),
            ),
        )
        .await;
        let body = crate::test_support::output_http_json(out).await;
        assert_eq!(
            body["error"],
            serde_json::json!("InvalidArgument"),
            "{body}"
        );
        assert!(
            body["message"]
                .as_str()
                .unwrap_or_default()
                .contains(crate::config_vars::VARIABLE_KEY_FORMAT),
            "{body}"
        );
        assert!(variables::get_by_key(&ctx, "bad key!")
            .await
            .expect("read")
            .is_none());
    }

    /// An ad hoc variable created without saying whether it is sensitive is
    /// stored as sensitive. Masking an innocuous value costs the operator one
    /// click to undo; publishing a secret in plain text — which is what the
    /// old `false` default did for any key without a `_SECRET`/`_KEY`
    /// suffix — cannot be undone.
    #[tokio::test]
    async fn create_defaults_to_sensitive_when_the_flag_is_omitted() {
        let ctx = admin_ctx().await;
        create(
            &ctx,
            serde_json::json!({"key": crate::blocks::admin::fixture_keys::SITE_MOTTO, "value": "move fast"}),
        )
        .await;
        assert!(sensitive_flag(&ctx, crate::blocks::admin::fixture_keys::SITE_MOTTO).await);
    }

    /// `POST` with `body` as given, and `PATCH` of the same key with the rest
    /// of it, each on a fresh database: the status, the answer, and what is
    /// stored.
    async fn post_and_patch(
        body: serde_json::Value,
    ) -> [(u16, serde_json::Value, Option<(String, bool)>); 2] {
        let key = body["key"].as_str().expect("a key").to_string();
        let mut rest = body.clone();
        rest.as_object_mut().expect("an object").remove("key");
        let mut answers = Vec::new();
        for (post, sent) in [(true, body), (false, rest)] {
            let ctx = admin_ctx().await;
            let input = InputStream::from_bytes(sent.to_string().into_bytes());
            let out = if post {
                handle_create(&ctx, &admin_msg("create", "/b/admin/api/settings"), input).await
            } else {
                let path = format!("/b/admin/api/settings/{key}");
                let msg = crate::blocks::admin::test_support::routed(admin_msg("update", &path));
                handle_set(&ctx, &msg, input).await
            };
            let parts = wafer_block::http_codec::collect_http_response(out).await;
            let stored = variables::get_by_key(&ctx, &key).await.expect("read");
            answers.push((
                parts.status,
                serde_json::from_slice(&parts.body).expect("a JSON answer"),
                stored.map(|row| (row.value, row.sensitive)),
            ));
        }
        answers.try_into().expect("two answers")
    }

    /// The two routes that can create a row read an absent `sensitive`
    /// differently: a `POST` protects every key, a `PATCH` goes by the key's
    /// declaration and protects what nothing declares.
    #[tokio::test]
    async fn an_absent_flag_is_sensitive_on_post_and_by_key_on_patch() {
        use crate::blocks::{admin::fixture_keys::SITE_MOTTO, email::MAILGUN_DOMAIN};

        // The flag each route stores, `None` where it refuses.
        for (key, value, on_post, on_patch) in [
            (MAILGUN_DOMAIN, "", None, Some(false)),
            (MAILGUN_DOMAIN, "mg.example.com", Some(true), Some(false)),
            (SITE_MOTTO, "", None, None),
            (SITE_MOTTO, "move fast", Some(true), Some(true)),
        ] {
            let body = serde_json::json!({ "key": key, "value": value });
            let answers = post_and_patch(body).await;
            for ((status, answer, row), flag) in answers.into_iter().zip([on_post, on_patch]) {
                assert_eq!(status, if flag.is_some() { 200 } else { 400 }, "{answer}");
                assert_eq!(row, flag.map(|flag| (value.to_string(), flag)), "{answer}");
                if let Some(flag) = flag {
                    let shown = if flag { ops::MASKED_VALUE } else { value };
                    assert_eq!(answer["data"]["value"], shown, "{answer}");
                }
            }

            // Saying `false` is the way to a plain row on either route.
            let body = serde_json::json!({ "key": key, "value": value, "sensitive": false });
            for (status, answer, row) in post_and_patch(body).await {
                assert_eq!(status, 200, "{answer}");
                assert_eq!(row, Some((value.to_string(), false)), "{answer}");
                assert_eq!(answer["data"]["value"], value, "{answer}");
            }
        }
    }

    /// The refusal of an empty sensitive value says why the variable counts as
    /// sensitive, and offers `"sensitive": false` only where that would work.
    #[tokio::test]
    async fn an_empty_sensitive_value_is_refused_with_its_reason() {
        use crate::blocks::{
            admin::fixture_keys::{SITE_MOTTO, STRIPE_SECRET},
            email::MAILGUN_DOMAIN,
        };

        const OPT_OUT: &str = r#""sensitive": false"#;
        const UNSAID: &str = r#"No "sensitive" was sent, so"#;
        for (body, reasons, opt_out) in [
            (
                serde_json::json!({ "key": SITE_MOTTO, "value": "" }),
                [UNSAID, "No block declares"],
                true,
            ),
            (
                serde_json::json!({ "key": MAILGUN_DOMAIN, "value": "", "sensitive": true }),
                ["This request marks"; 2],
                true,
            ),
            (
                serde_json::json!({ "key": STRIPE_SECRET, "value": "" }),
                ["by its name or declaration"; 2],
                false,
            ),
        ] {
            let answers = post_and_patch(body).await;
            for ((status, answer, row), reason) in answers.into_iter().zip(reasons) {
                assert_eq!((status, row), (400, None), "{answer}");
                let message = answer["message"].as_str().expect("a message");
                assert!(message.contains(reason), "{message}");
                assert!(message.contains("enter a value"), "{message}");
                assert_eq!(message.contains(OPT_OUT), opt_out, "{message}");
            }
        }

        // A key declared plain, which only the POST's default makes sensitive.
        let body = serde_json::json!({ "key": MAILGUN_DOMAIN, "value": "" });
        let [(status, answer, row), _] = post_and_patch(body).await;
        assert_eq!((status, row), (400, None), "{answer}");
        let message = answer["message"].as_str().expect("a message");
        assert!(message.contains(UNSAID), "{message}");
        assert!(message.contains(OPT_OUT), "{message}");

        // Emptying a stored one: the remedy it names works.
        let ctx = admin_ctx().await;
        ctx.store_variable(SITE_MOTTO, "stored", true).await;
        let path = format!("/b/admin/api/settings/{SITE_MOTTO}");
        let patch = |body: serde_json::Value| {
            let msg = crate::blocks::admin::test_support::routed(admin_msg("update", &path));
            let ctx = &ctx;
            async move {
                let input = InputStream::from_bytes(body.to_string().into_bytes());
                crate::test_support::output_http_json(handle_set(ctx, &msg, input).await).await
            }
        };
        let refused = patch(serde_json::json!({ "value": "" })).await;
        let message = refused["message"].as_str().expect("a message");
        assert!(message.contains("is stored as sensitive"), "{message}");
        assert!(message.contains(OPT_OUT), "{message}");
        patch(serde_json::json!({ "sensitive": false })).await;
        let emptied = patch(serde_json::json!({ "value": "" })).await;
        assert_eq!(emptied["data"]["value"], "", "{emptied}");
    }

    /// Neither route that stores a value sends a sensitive one back; a plain
    /// one is echoed as stored.
    #[tokio::test]
    async fn a_stored_value_is_echoed_only_when_it_is_not_sensitive() {
        use crate::blocks::admin::fixture_keys::{SITE_MOTTO, STRIPE_SECRET};

        for (body, shown, flag) in [
            (
                serde_json::json!({ "key": SITE_MOTTO, "value": "T0KEN" }),
                ops::MASKED_VALUE,
                1,
            ),
            (
                serde_json::json!({ "key": STRIPE_SECRET, "value": "T0KEN", "sensitive": false }),
                ops::MASKED_VALUE,
                1,
            ),
            (
                serde_json::json!({ "key": SITE_MOTTO, "value": "plain", "sensitive": false }),
                "plain",
                0,
            ),
        ] {
            // A PATCH may not unflag a secret's key, so only its POST applies.
            let routes = if body["key"] == STRIPE_SECRET { 1 } else { 2 };
            for (status, answer, _) in post_and_patch(body).await.into_iter().take(routes) {
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["data"]["value"], shown, "{answer}");
                assert_eq!(answer["data"]["sensitive"], flag, "{answer}");
                assert!(!answer.to_string().contains("T0KEN"), "{answer}");
            }
        }
    }

    #[tokio::test]
    async fn create_honours_an_explicit_not_sensitive() {
        let ctx = admin_ctx().await;
        create(
            &ctx,
            serde_json::json!({"key": crate::blocks::admin::fixture_keys::SITE_MOTTO, "value": "move fast", "sensitive": false}),
        )
        .await;
        assert!(!sensitive_flag(&ctx, crate::blocks::admin::fixture_keys::SITE_MOTTO).await);
    }
}

#[cfg(test)]
mod wrap_denial_tests {
    use super::*;
    use crate::test_support::{admin_msg, output_http_status, TestContext};

    /// A block deployed without the grant its handler needs answers **403**,
    /// not `500 Internal server error (ref: …)`.
    ///
    /// The three-arm `Ok(Some) / Ok(None) / Err` shape these handlers used
    /// tested only for the missing row; a WRAP refusal fell through the `Err`
    /// arm into `err_internal`, so a missing `ResourceGrant` in production was
    /// indistinguishable from a corrupt row. `crud::db_error` is the arm that
    /// was missing.
    async fn denied_ctx() -> TestContext {
        TestContext::with_admin().await.running_as("test/ungranted")
    }

    #[tokio::test]
    async fn a_denied_settings_read_is_403() {
        let ctx = denied_ctx().await;
        let mut msg = admin_msg("retrieve", "/b/admin/api/settings/SOME_KEY");
        msg.set_meta("req.param.key", "SOME_KEY");
        assert_eq!(output_http_status(handle_get(&ctx, &msg).await).await, 403);
    }

    #[tokio::test]
    async fn a_denied_settings_delete_is_403() {
        let ctx = denied_ctx().await;
        let mut msg = admin_msg("delete", "/b/admin/api/settings/SOME_KEY");
        msg.set_meta("req.param.key", "SOME_KEY");
        assert_eq!(
            output_http_status(handle_delete(&ctx, &msg).await).await,
            403
        );
    }
}

/// CFG-01 reproduction. Kept in its own module so the fixture it needs — a
/// config service seeded from the table the way boot seeds it — cannot leak
/// into the tests above, which deliberately seed their own values.
#[cfg(test)]
mod config_store_reproduction {
    use super::*;
    use crate::test_support::{unique_config_value, TestContext};

    /// A setting changed through the documented admin API must reach the
    /// config readers blocks actually use.
    ///
    /// `PATCH /b/admin/api/settings/{key}` persists through
    /// `ops::update_variable` → `variables::upsert_by_key`, which writes the
    /// `variables` table and stops there. Every block instead reads through
    /// `wafer_core::clients::config::get_default`, served by an
    /// `EnvConfigService` that `impresspress_server::build_native_runtime` seeds from that table exactly
    /// once at boot. Nothing rejoins the two surfaces, so an admin who
    /// changes the site's primary colour through the documented endpoint
    /// keeps seeing the old one until the process restarts.
    ///
    /// Confirmed live on 2026-09-10: restarting a native server against the
    /// same database made the page render the new colour.
    #[tokio::test]
    async fn patch_settings_reaches_config_readers_without_a_restart() {
        const KEY: &str = crate::config_vars::PRIMARY_COLOR_KEY;

        let mut ctx = TestContext::new()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        crate::blocks::admin::migrations::apply(&ctx)
            .await
            .expect("apply admin migrations");
        // Boot once, the way the native server does, before any admin write.
        ctx.boot_config_service().await;

        let saved = unique_config_value();
        let mut msg = crate::test_support::admin_msg("update", "/b/admin/api/settings");
        msg.set_meta("req.param.key", KEY);
        let body = serde_json::to_vec(&serde_json::json!({ "value": saved }))
            .expect("serialize request body");
        let status = crate::test_support::output_status(
            handle_set(&ctx, &msg, InputStream::from_bytes(body)).await,
        )
        .await;
        assert_eq!(
            status, 200,
            "the documented admin endpoint accepted the change"
        );

        // The durable half works: the row is there.
        let row = variables::get_by_key(&ctx, KEY)
            .await
            .expect("read the variable back")
            .expect("the admin write created a row");
        assert_eq!(row.value, saved);

        // The half that decides what a visitor sees. `ui/mod.rs:73` reads
        // this key through the async client.
        let seen = wafer_core::clients::config::get_default(&ctx, KEY, "unset")
            .await
            .expect("config read");
        assert_eq!(
            seen, saved,
            "a saved admin setting must be visible to async config readers without a restart"
        );

        // Read surface 2 — the synchronous `ctx.config_get` snapshot, which
        // `blocks/auth_ui/pages/mod.rs:62` uses for this exact key — is
        // deliberately NOT asserted here. The config-store decision does not
        // rejoin that snapshot; its step 3 moves those eleven branding reads
        // onto the async client instead. Asserting `config_get` would pin a
        // surface the plan abandons, and would fail forever however correct
        // the fix. The requirement it stood for — the login page showing the
        // saved colour — belongs to that migration, and is tracked with it.
    }
}
