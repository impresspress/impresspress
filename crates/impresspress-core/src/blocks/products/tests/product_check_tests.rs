//! The rules an offer must satisfy to be saved or published, and the check
//! endpoint the product wizard asks about them before it saves anything.
//! Everything goes through `ProductsBlock::handle` on the wire paths.

use std::collections::HashMap;

use serde_json::{json, Value};
use wafer_core::clients::database as db;
use wafer_run::ErrorCode;

use super::harness::*;
use crate::{
    blocks::products::{money, offer_pricing, repo},
    test_support::TestContext,
};

const PRODUCTS: &str = "/b/products/api/admin/products";
const CHECK: &str = "/b/products/api/admin/products/check";

fn product() -> Value {
    json!({
        "name": "Pro plan",
        "slug": "pro-plan",
        "currency": "USD",
        "product_template_id": "simple_subscription"
    })
}

fn subscription() -> Value {
    json!({
        "name": "Pro plan",
        "mode": "subscription",
        "currency": "USD",
        "pricing_model": "fixed",
        "recurring_interval": "month",
        "interval_count": 1,
        "usage_type": "licensed",
        "billing_scheme": "per_unit",
        "tax_behavior": "unspecified",
        "components": [{
            "key": "price",
            "label": "Pro plan",
            "required": true,
            "amount": {"type": "fixed", "unit_amount_minor": 999},
            "recurrence": {"interval": "month", "interval_count": 1}
        }],
        "checkout": {"trial_days": 14, "require_terms_consent": true}
    })
}

fn per_unit_offer(variable: Value) -> Value {
    json!({
        "name": "Seats",
        "mode": "payment",
        "currency": "USD",
        "pricing_model": "components",
        "usage_type": "licensed",
        "billing_scheme": "per_unit",
        "tax_behavior": "unspecified",
        "variables": [variable],
        "components": [{
            "key": "base",
            "label": "Base",
            "required": true,
            "amount": {"type": "fixed", "unit_amount_minor": 500}
        }]
    })
}

fn quantity(limits: Value) -> Value {
    let mut variable = json!({
        "key": "quantity", "kind": "integer", "label": "Quantity", "required": true
    });
    for (name, value) in limits.as_object().unwrap() {
        variable[name] = value.clone();
    }
    variable
}

async fn admin_post(ctx: &TestContext, path: &str, body: Value) -> Value {
    let (msg, input) = admin_create_msg(path, body);
    let answer = output_to_json(dispatch(ctx, msg, input).await).await;
    assert_ne!(answer, Value::Null, "POST {path} was refused");
    answer
}

async fn admin_refused(ctx: &TestContext, action: &str, path: &str, body: Value) -> String {
    let (mut msg, input) = request_msg(action, path, "admin_1", body);
    msg.set_meta("auth.user_roles", "admin");
    match dispatch(ctx, msg, input).await.collect_buffered().await {
        Err(wafer_run::streams::output::TerminalNotResponse::Error(error)) => {
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{error:?}");
            error.message
        }
        Ok(response) => panic!(
            "{action} {path} was accepted: {}",
            String::from_utf8_lossy(&response.body)
        ),
        Err(other) => panic!("{action} {path}: {other:?}"),
    }
}

async fn create_product(ctx: &TestContext) -> String {
    admin_post(ctx, PRODUCTS, product()).await["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn problem_fields(checked: &Value) -> Vec<&str> {
    checked["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|problem| problem["field"].as_str().unwrap())
        .collect()
}

/// Definitions nobody could buy, with the member each refusal names.
fn unsellable_variables() -> Vec<(Value, &'static str)> {
    let dated = |kind: &str, minimum: &str, maximum: &str| {
        json!({"key": "quantity", "kind": kind, "label": "When",
               "minimum": minimum, "maximum": maximum})
    };
    vec![
        (
            quantity(json!({"minimum": "200", "maximum": "100"})),
            "maximum",
        ),
        (quantity(json!({"minimum": "abc"})), "minimum"),
        (quantity(json!({"maximum": "1e3"})), "maximum"),
        (quantity(json!({"minimum": "1.5"})), "minimum"),
        (quantity(json!({"step": "0"})), "step"),
        (
            quantity(json!({"maximum": "5", "default_value": 6})),
            "default_value",
        ),
        (dated("date", "2026-08-02", "2026-08-01"), "maximum"),
        (dated("date", "soon", "2026-08-01"), "minimum"),
        (
            dated("date_time", "2026-08-01T10:00", "2026-08-01T09:00"),
            "maximum",
        ),
        (
            json!({"key": "quantity", "kind": "text", "label": "Note", "maximum_length": 0}),
            "maximum_length",
        ),
    ]
}

#[tokio::test]
async fn an_offer_write_refuses_a_customer_field_nobody_could_fill_in() {
    let ctx = ctx().await;
    let offers = format!("{PRODUCTS}/{}/offers", create_product(&ctx).await);
    let draft = admin_post(
        &ctx,
        &offers,
        per_unit_offer(quantity(json!({"minimum": "1", "maximum": "100"}))),
    )
    .await;
    let draft = format!("{offers}/{}", draft["offer"]["id"].as_str().unwrap());

    for (variable, member) in unsellable_variables() {
        let field = format!("variables.quantity.{member}: ");
        for (action, path) in [("create", &offers), ("update", &draft)] {
            let message = admin_refused(&ctx, action, path, per_unit_offer(variable.clone())).await;
            assert!(message.starts_with(&field), "{variable}: {message}");
        }
        let checked = admin_post(
            &ctx,
            CHECK,
            json!({"product": {"name": "Seats"}, "offer": per_unit_offer(variable)}),
        )
        .await;
        assert_eq!(
            problem_fields(&checked),
            [format!("offer.variables.quantity.{member}")]
        );
        assert_eq!(checked["review"], Value::Null);
    }

    // Equal limits, and limits left blank, are fine.
    for limits in [
        json!({"minimum": "5", "maximum": "5"}),
        json!({"minimum": "", "maximum": "", "step": ""}),
    ] {
        admin_post(&ctx, &offers, per_unit_offer(quantity(limits))).await;
    }
}

/// An offer stored before a rule existed: publish refuses it, and a duplicate
/// of it is the draft that can be repaired.
#[tokio::test]
async fn publish_refuses_a_stored_impossible_range_and_a_duplicate_repairs_it() {
    let ctx = ctx().await;
    let offers = format!("{PRODUCTS}/{}/offers", create_product(&ctx).await);
    let good = per_unit_offer(quantity(json!({"minimum": "1", "maximum": "100"})));
    let offer = admin_post(&ctx, &offers, good.clone()).await;
    let id = offer["offer"]["id"].as_str().unwrap();
    let row = &repo::variables::list_for_offer(&ctx, id).await.unwrap()[0];
    db::update(
        &ctx.fixture(),
        repo::variables::TABLE,
        &row.id,
        HashMap::from([("minimum_value".to_string(), json!("200"))]),
    )
    .await
    .unwrap();

    let message = admin_refused(&ctx, "create", &format!("{offers}/{id}/publish"), json!({})).await;
    assert!(
        message.starts_with("variables.quantity.maximum: "),
        "{message}"
    );

    let copy = admin_post(&ctx, &format!("{offers}/{id}/duplicate"), json!({})).await;
    let copy = format!("{offers}/{}", copy["offer"]["id"].as_str().unwrap());
    admin_refused(&ctx, "create", &format!("{copy}/publish"), json!({})).await;
    let (mut msg, input) = update_msg(&copy, "admin_1", good);
    msg.set_meta("auth.user_roles", "admin");
    output_to_json(dispatch(&ctx, msg, input).await).await;
    let published = admin_post(&ctx, &format!("{copy}/publish"), json!({})).await;
    assert_eq!(published["status"], "active");
}

/// Checkout refuses a total of zero, so an offer that can never charge is
/// refused when it is written. One free row beside a priced one is fine.
#[tokio::test]
async fn an_offer_that_can_never_charge_is_refused() {
    let ctx = ctx().await;
    let offers = format!("{PRODUCTS}/{}/offers", create_product(&ctx).await);
    let mut free = per_unit_offer(quantity(json!({})));
    free["components"][0]["amount"]["unit_amount_minor"] = json!(0);
    let message = admin_refused(&ctx, "create", &offers, free.clone()).await;
    assert!(
        message.starts_with("components.base.amount: must be greater than zero"),
        "{message}"
    );
    free["components"].as_array_mut().unwrap().push(json!({
        "key": "seats", "label": "Seats", "sort_order": 1,
        "amount": {"type": "per_unit", "input": "quantity", "unit_amount_minor": 100}
    }));
    admin_post(&ctx, &offers, free).await;
}

#[tokio::test]
async fn a_billing_period_longer_than_three_years_is_refused() {
    let ctx = ctx().await;
    let offers = format!("{PRODUCTS}/{}/offers", create_product(&ctx).await);
    let every = |interval: &str, count: u32| {
        let mut offer = subscription();
        offer["recurring_interval"] = json!(interval);
        offer["interval_count"] = json!(count);
        offer["components"][0]["recurrence"] =
            json!({"interval": interval, "interval_count": count});
        offer
    };
    for (interval, most) in [("day", 1095), ("week", 156), ("month", 36), ("year", 3)] {
        admin_post(&ctx, &offers, every(interval, most)).await;
        let message = admin_refused(&ctx, "create", &offers, every(interval, most + 1)).await;
        assert!(message.starts_with("interval_count: "), "{message}");
    }
}

/// The wizard's bad free trial: refused at its field, with nothing written,
/// so the corrected values are accepted under the same web address.
#[tokio::test]
async fn the_check_refuses_a_bad_trial_at_its_field_and_writes_nothing() {
    let ctx = ctx().await;
    let mut offer = subscription();
    offer["checkout"]["trial_days"] = json!(9999);
    let checked = admin_post(&ctx, CHECK, json!({"product": product(), "offer": offer})).await;
    assert_eq!(
        checked["problems"],
        json!([{
            "field": "offer.checkout.trial_days",
            "message": "Trial days must not exceed 730."
        }])
    );
    assert_eq!(repo::products::count(&ctx, &[]).await.unwrap(), 0);

    let checked = admin_post(
        &ctx,
        CHECK,
        json!({"product": product(), "offer": subscription()}),
    )
    .await;
    assert_eq!(checked["problems"], json!([]));
    assert_eq!(
        checked["review"],
        json!({
            "terms": "Subscription · fixed pricing · USD · every month",
            "price_rows": ["Pro plan: 9.99 USD every month"],
            "checkout": "1 price row, 0 customer fields, terms consent, 14-day free trial"
        })
    );
    assert_eq!(repo::products::count(&ctx, &[]).await.unwrap(), 0);
}

#[tokio::test]
async fn the_check_reports_a_taken_web_address_except_the_products_own() {
    let ctx = ctx().await;
    let id = create_product(&ctx).await;
    let checked = admin_post(&ctx, CHECK, json!({"product": product()})).await;
    assert_eq!(problem_fields(&checked), ["product.slug"]);
    let checked = admin_post(&ctx, CHECK, json!({"product": product(), "product_id": id})).await;
    assert_eq!(checked["problems"], json!([]));

    let mut bad = product();
    bad["slug"] = json!("Pro Plan");
    bad["currency"] = json!("dollars");
    let checked = admin_post(&ctx, CHECK, json!({"product": bad})).await;
    assert_eq!(
        problem_fields(&checked),
        ["product.slug", "product.currency"]
    );
}

#[tokio::test]
async fn the_seller_check_applies_the_seller_policy_and_ownership() {
    let ctx = ctx_with(&[
        ("WAFER_RUN_SHARED__ALLOW_USER_PRODUCTS", "true"),
        ("IMPRESSPRESS__PRODUCTS__SELLER_ALLOWED_CURRENCIES", "nzd"),
        ("IMPRESSPRESS__PRODUCTS__SELLER_MAX_PRODUCTS", "1"),
    ])
    .await;
    let check = "/b/products/api/products/check";
    let ask = |user: &'static str, body: Value| {
        let (msg, input) = create_msg(check, user, body);
        dispatch(&ctx, msg, input)
    };

    // One currency field, one problem, though product and offer both carry it.
    let checked = output_to_json(
        ask(
            "seller_1",
            json!({"product": product(), "offer": subscription()}),
        )
        .await,
    )
    .await;
    assert_eq!(problem_fields(&checked), ["product.currency"]);

    // A platform product's web address is not taken for a seller; another
    // seller's product is not there to save to.
    let id = create_product(&ctx).await;
    let mut nzd = product();
    nzd["currency"] = json!("NZD");
    let checked = output_to_json(ask("seller_1", json!({"product": nzd})).await).await;
    assert_eq!(checked["problems"], json!([]));
    assert!(
        output_is_error(
            ask("seller_1", json!({"product": nzd, "product_id": id})).await,
            ErrorCode::NotFound
        )
        .await
    );

    // At the product limit a new product is refused, but the draft a retry
    // carries on with is not a new one.
    let (msg, input) = create_msg("/b/products/api/products", "seller_1", nzd.clone());
    let own = output_to_json(dispatch(&ctx, msg, input).await).await;
    assert!(
        output_is_error(
            ask(
                "seller_1",
                json!({"product": {"name": "Another", "slug": "another"}})
            )
            .await,
            ErrorCode::InvalidArgument
        )
        .await
    );
    let checked =
        output_to_json(ask("seller_1", json!({"product": nzd, "product_id": own["id"]})).await)
            .await;
    assert_eq!(checked["problems"], json!([]));
}

/// Products and offers are priced only in the currencies the wizard and the
/// settings page list, in any letter case, stored upper-case.
#[tokio::test]
async fn a_currency_outside_the_supported_list_is_refused() {
    let ctx = ctx().await;
    let id = create_product(&ctx).await;
    let one = format!("{PRODUCTS}/{id}");
    let offers = format!("{one}/offers");
    let priced_in = |currency: &str| {
        let mut offer = subscription();
        offer["currency"] = json!(currency);
        offer
    };
    let mut other = product();
    other["slug"] = json!("other");
    other["currency"] = json!("zzz");
    let draft = admin_post(&ctx, &offers, priced_in("USD")).await;
    let draft = format!("{offers}/{}", draft["offer"]["id"].as_str().unwrap());
    for (action, path, body) in [
        ("create", PRODUCTS, other),
        ("update", one.as_str(), json!({"currency": "ZZZ"})),
        ("create", offers.as_str(), priced_in("ZZZ")),
        ("update", draft.as_str(), priced_in("zzz")),
    ] {
        let message = admin_refused(&ctx, action, path, body).await;
        assert!(
            message.contains("currency ZZZ is not supported"),
            "{action} {path}: {message}"
        );
    }

    for (code, _) in money::CURRENCY_OPTIONS {
        let offer = admin_post(&ctx, &offers, priced_in(&code.to_lowercase())).await;
        assert_eq!(offer["offer"]["currency"], *code);
        let made = admin_post(
            &ctx,
            PRODUCTS,
            json!({"name": code, "slug": code.to_lowercase(), "currency": code.to_lowercase()}),
        )
        .await;
        assert_eq!(made["currency"], *code);
    }

    let mut taken = product();
    taken["slug"] = json!("free-address");
    taken["currency"] = json!("ZZZ");
    let checked = admin_post(
        &ctx,
        CHECK,
        json!({"product": taken, "offer": priced_in("ZZZ")}),
    )
    .await;
    assert_eq!(problem_fields(&checked), ["product.currency"]);
}

/// Rows from before the rule, or from an imported snapshot: the draft offer
/// cannot be published, and the product stays editable without changing its
/// currency.
#[tokio::test]
async fn a_stored_unsupported_currency_cannot_be_published_but_can_be_edited_around() {
    let ctx = ctx().await;
    let id = create_product(&ctx).await;
    let offers = format!("{PRODUCTS}/{id}/offers");
    let offer = admin_post(&ctx, &offers, subscription()).await;
    let offer = offer["offer"]["id"].as_str().unwrap();
    for (table, row) in [
        (repo::products::TABLE, id.as_str()),
        (repo::offers::TABLE, offer),
    ] {
        db::update(
            &ctx.fixture(),
            table,
            row,
            HashMap::from([("currency".to_string(), json!("ZZZ"))]),
        )
        .await
        .unwrap();
    }
    let message = admin_refused(
        &ctx,
        "create",
        &format!("{offers}/{offer}/publish"),
        json!({}),
    )
    .await;
    assert!(
        message.contains("currency ZZZ is not supported"),
        "{message}"
    );

    let (mut msg, input) = update_msg(
        &format!("{PRODUCTS}/{id}"),
        "admin_1",
        json!({"name": "Renamed", "currency": "zzz"}),
    );
    msg.set_meta("auth.user_roles", "admin");
    let renamed = output_to_json(dispatch(&ctx, msg, input).await).await;
    assert_eq!(renamed["name"], "Renamed");
    assert_eq!(renamed["currency"], "ZZZ");
}

/// A seller is held to the supported list and to the policy; a policy that
/// names an unsupported code does not open it.
#[tokio::test]
async fn a_seller_prices_only_in_supported_currencies_their_policy_allows() {
    let ctx = ctx_with(&[
        ("WAFER_RUN_SHARED__ALLOW_USER_PRODUCTS", "true"),
        (
            "IMPRESSPRESS__PRODUCTS__SELLER_ALLOWED_CURRENCIES",
            "NZD, ZZZ",
        ),
    ])
    .await;
    let (msg, input) = create_msg(
        "/b/products/api/products",
        "seller_1",
        json!({"name": "Print", "slug": "print", "currency": "nzd"}),
    );
    let own = output_to_json(dispatch(&ctx, msg, input).await).await;
    assert_eq!(own["currency"], "NZD");
    let offers = format!(
        "/b/products/api/products/{}/offers",
        own["id"].as_str().unwrap()
    );
    for (currency, expected) in [("USD", "not allowed for sellers"), ("ZZZ", "not supported")] {
        let mut offer = subscription();
        offer["currency"] = json!(currency);
        for (path, body) in [
            (offers.as_str(), offer),
            (
                "/b/products/api/products",
                json!({"name": "Other", "slug": "other", "currency": currency}),
            ),
        ] {
            let (msg, input) = create_msg(path, "seller_1", body);
            match dispatch(&ctx, msg, input).await.collect_buffered().await {
                Err(wafer_run::streams::output::TerminalNotResponse::Error(error)) => {
                    assert_eq!(error.code, ErrorCode::InvalidArgument);
                    assert!(error.message.contains(expected), "{}", error.message);
                }
                other => panic!("{currency} on {path} was not refused: {other:?}"),
            }
        }
    }
}

/// A web address held by the caller's own draft comes with the draft's id;
/// one held by anything else does not.
#[tokio::test]
async fn the_check_names_only_the_callers_own_draft() {
    let ctx = ctx_with(&[
        ("WAFER_RUN_SHARED__ALLOW_USER_PRODUCTS", "true"),
        ("IMPRESSPRESS__PRODUCTS__SELLER_MAX_PRODUCTS", "1"),
    ])
    .await;
    let id = create_product(&ctx).await;
    let ask = |user: &'static str| {
        let (mut msg, input) = create_msg(CHECK, user, json!({"product": product()}));
        msg.set_meta("auth.user_roles", "admin");
        dispatch(&ctx, msg, input)
    };
    // `admin_create_msg`, which made the product, signs in as `admin_1`.
    let checked = output_to_json(ask("admin_1").await).await;
    assert_eq!(
        checked["problems"],
        json!([{
            "field": "product.slug",
            "message": "That web address is already used by one of your drafts.",
            "draft_id": id
        }])
    );
    let checked = output_to_json(ask("admin_2").await).await;
    assert_eq!(problem_fields(&checked), ["product.slug"]);
    assert_eq!(checked["problems"][0]["draft_id"], Value::Null);
    let (mut msg, input) = update_msg(
        &format!("{PRODUCTS}/{id}"),
        "admin_1",
        json!({"status": "active"}),
    );
    msg.set_meta("auth.user_roles", "admin");
    output_to_json(dispatch(&ctx, msg, input).await).await;
    let checked = output_to_json(ask("admin_1").await).await;
    assert_eq!(problem_fields(&checked), ["product.slug"]);
    assert_eq!(checked["problems"][0]["draft_id"], Value::Null);

    // A seller whose only product is that draft hears about the draft, not
    // that their catalog is full.
    let (msg, input) = create_msg("/b/products/api/products", "seller_1", product());
    let own = output_to_json(dispatch(&ctx, msg, input).await).await;
    let (msg, input) = create_msg(
        "/b/products/api/products/check",
        "seller_1",
        json!({"product": product()}),
    );
    let checked = output_to_json(dispatch(&ctx, msg, input).await).await;
    assert_eq!(checked["problems"][0]["draft_id"], own["id"]);
}

/// The wizard's fields carry the server's limits and the settings page's
/// currency list, not copies of them.
#[tokio::test]
async fn the_wizard_renders_the_servers_limits_and_currencies() {
    let ctx = ctx_with(&[("IMPRESSPRESS__PRODUCTS__DEFAULT_CURRENCY", "THB")]).await;
    let (msg, input) = admin_get_msg("/b/products/admin/new");
    let html = output_to_html(dispatch(&ctx, msg, input).await).await;
    assert!(
        html.contains(&format!(
            r#"id="wizard-trial-days" type="number" min="0" max="{}""#,
            offer_pricing::MAX_TRIAL_DAYS
        )),
        "{html}"
    );
    for (code, label) in money::CURRENCY_OPTIONS {
        assert!(
            html.contains(&format!(r#"<option value="{code}">{label}</option>"#)),
            "{code}: {html}"
        );
    }
    // A default the server would refuse is not offered.
    assert!(!html.contains("THB"), "{html}");
    // A one-time payment's option, which the script hides for subscriptions.
    assert_eq!(html.matches("data-one-time-field").count(), 1, "{html}");
}
