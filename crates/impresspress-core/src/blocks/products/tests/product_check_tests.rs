//! The rules an offer must satisfy to be saved or published, and the check
//! endpoint the product wizard asks about them before it saves anything.
//! Everything goes through `ProductsBlock::handle` on the wire paths.

use std::collections::HashMap;

use serde_json::{json, Value};
use wafer_core::clients::database as db;
use wafer_run::ErrorCode;

use super::harness::*;
use crate::{
    blocks::products::{contracts::RecurringInterval, money, offer_pricing, repo},
    test_support::TestContext,
    util::wire_str,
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

async fn admin_patch(ctx: &TestContext, path: &str, body: Value) -> Value {
    let (mut msg, input) = update_msg(path, "admin_1", body);
    msg.set_meta("auth.user_roles", "admin");
    let answer = output_to_json(dispatch(ctx, msg, input).await).await;
    assert_ne!(answer, Value::Null, "PATCH {path} was refused");
    answer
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
        let longest = admin_post(&ctx, &offers, every(interval, most)).await;
        // The product page saves its edits to the same draft.
        let draft = format!("{offers}/{}", longest["offer"]["id"].as_str().unwrap());
        let edited = admin_patch(&ctx, &draft, every(interval, most)).await;
        assert_eq!(edited["offer"]["interval_count"], most);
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

/// A shop may price in any well-formed code, named in the wizard's list or
/// not, in any letter case; the check says what the writes say.
#[tokio::test]
async fn an_admin_can_sell_in_a_currency_the_wizard_has_no_name_for() {
    let ctx = ctx().await;
    let mut thai = product();
    thai["currency"] = json!("thb");
    let mut offer = subscription();
    offer["currency"] = json!("thb");
    let checked = admin_post(&ctx, CHECK, json!({"product": thai, "offer": offer})).await;
    assert_eq!(checked["problems"], json!([]));

    let made = admin_post(&ctx, PRODUCTS, thai).await;
    assert_eq!(made["currency"], "THB");
    let one = format!("{PRODUCTS}/{}", made["id"].as_str().unwrap());
    let draft = admin_post(&ctx, &format!("{one}/offers"), offer.clone()).await;
    assert_eq!(draft["offer"]["currency"], "THB");
    let draft = format!("{one}/offers/{}", draft["offer"]["id"].as_str().unwrap());
    admin_patch(&ctx, &draft, offer).await;
    let edited = admin_patch(&ctx, &one, json!({"name": "Renamed", "currency": "THB"})).await;
    assert_eq!(edited["currency"], "THB");
    let published = admin_post(&ctx, &format!("{draft}/publish"), json!({})).await;
    assert_eq!(published["status"], "active");
    let live = admin_patch(&ctx, &one, json!({"status": "active"})).await;
    assert_eq!(live["status"], "active");
}

/// The seller policy is the only list a price is held to, and it may name a
/// currency the wizard has no name for.
#[tokio::test]
async fn a_seller_prices_only_in_currencies_their_policy_allows() {
    let ctx = ctx_with(&[
        ("WAFER_RUN_SHARED__ALLOW_USER_PRODUCTS", "true"),
        ("IMPRESSPRESS__PRODUCTS__SELLER_ALLOWED_CURRENCIES", "THB"),
        ("IMPRESSPRESS__PRODUCTS__DEFAULT_CURRENCY", "THB"),
    ])
    .await;
    let products = "/b/products/api/products";
    // No currency sent: the shop's default.
    let (msg, input) = create_msg(
        products,
        "seller_1",
        json!({"name": "Print", "slug": "print"}),
    );
    let own = output_to_json(dispatch(&ctx, msg, input).await).await;
    assert_eq!(own["currency"], "THB");
    let offers = format!("{products}/{}/offers", own["id"].as_str().unwrap());
    let priced_in = |currency: &str| {
        let mut offer = subscription();
        offer["currency"] = json!(currency);
        offer
    };
    let (msg, input) = create_msg(&offers, "seller_1", priced_in("thb"));
    let offer = output_to_json(dispatch(&ctx, msg, input).await).await;
    assert_eq!(offer["offer"]["currency"], "THB");
    for (path, body) in [
        (offers.as_str(), priced_in("USD")),
        (
            products,
            json!({"name": "Other", "slug": "other", "currency": "USD"}),
        ),
    ] {
        let (msg, input) = create_msg(path, "seller_1", body);
        match dispatch(&ctx, msg, input).await.collect_buffered().await {
            Err(wafer_run::streams::output::TerminalNotResponse::Error(error)) => {
                assert_eq!(error.code, ErrorCode::InvalidArgument);
                assert_eq!(error.message, "This currency is not allowed for sellers");
            }
            other => panic!("USD on {path} was not refused: {other:?}"),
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
    let (msg, input) = admin_get_msg(&format!("{PRODUCTS}/{id}"));
    let made = output_to_json(dispatch(&ctx, msg, input).await).await;
    // `admin_create_msg`, which made the product, signs in as `admin_1`.
    let checked = output_to_json(ask("admin_1").await).await;
    assert_eq!(
        checked["problems"],
        json!([{
            "field": "product.slug",
            "message": "That web address is already used by one of your drafts, \
                        created less than a minute ago.",
            "draft_id": id,
            "draft_created_at": made["created_at"]
        }])
    );
    let checked = output_to_json(ask("admin_2").await).await;
    assert_eq!(problem_fields(&checked), ["product.slug"]);
    assert_eq!(checked["problems"][0]["draft_id"], Value::Null);
    assert_eq!(checked["problems"][0]["draft_created_at"], Value::Null);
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
    assert_eq!(checked["problems"][0]["draft_created_at"], Value::Null);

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

/// The options of the wizard's Currency select.
fn currency_options(html: &str) -> Vec<&str> {
    let (_, select) = html.split_once(r#"id="wizard-currency""#).unwrap();
    let (_, options) = select.split_once('>').unwrap();
    let (options, _) = options.split_once("</select>").unwrap();
    options.split_inclusive("</option>").collect()
}

#[tokio::test]
async fn the_wizard_offers_the_shops_default_first_and_the_common_currencies() {
    for (default, first) in [
        ("thb", r#"<option value="THB" selected>THB</option>"#),
        (
            "NZD",
            r#"<option value="NZD" selected>NZD — New Zealand Dollar</option>"#,
        ),
    ] {
        let ctx = ctx_with(&[("IMPRESSPRESS__PRODUCTS__DEFAULT_CURRENCY", default)]).await;
        let (msg, input) = admin_get_msg("/b/products/admin/new");
        let html = output_to_html(dispatch(&ctx, msg, input).await).await;
        let default = default.to_uppercase();
        let common = money::CURRENCY_OPTIONS
            .iter()
            .filter(|(code, _)| *code != default)
            .map(|(code, label)| format!(r#"<option value="{code}">{label}</option>"#));
        let expected: Vec<_> = std::iter::once(first.to_string()).chain(common).collect();
        assert_eq!(currency_options(&html), expected);
    }
}

#[tokio::test]
async fn the_sellers_wizard_offers_exactly_the_policys_currencies() {
    let ctx = ctx_with(&[
        ("WAFER_RUN_SHARED__ALLOW_USER_PRODUCTS", "true"),
        (
            "IMPRESSPRESS__PRODUCTS__SELLER_ALLOWED_CURRENCIES",
            "thb, KRW",
        ),
    ])
    .await;
    let (msg, input) = get_msg("/b/products/my-products/new", "seller_1");
    let html = output_to_html(dispatch(&ctx, msg, input).await).await;
    assert_eq!(
        currency_options(&html),
        [
            r#"<option value="KRW">KRW</option>"#,
            r#"<option value="THB">THB</option>"#
        ]
    );
}

/// The wizard's fields carry the server's limits, not copies of them.
#[tokio::test]
async fn the_wizard_renders_the_servers_limits() {
    let ctx = ctx().await;
    let (msg, input) = admin_get_msg("/b/products/admin/new");
    let html = output_to_html(dispatch(&ctx, msg, input).await).await;
    assert!(
        html.contains(&format!(
            r#"id="wizard-trial-days" type="number" min="0" max="{}""#,
            offer_pricing::MAX_TRIAL_DAYS
        )),
        "{html}"
    );
    // A one-time payment's option, which the script hides for subscriptions.
    assert_eq!(html.matches("data-one-time-field").count(), 1, "{html}");
}

/// Both editors of a billing interval take each unit's limit from the server,
/// so an offer made in one can be saved from the other.
#[tokio::test]
async fn the_wizard_and_the_product_page_render_the_same_interval_limits() {
    let ctx = ctx().await;
    let id = create_product(&ctx).await;
    for (path, select, start) in [
        (
            "/b/products/admin/new".to_string(),
            "wizard-interval",
            RecurringInterval::Month,
        ),
        (
            format!("/b/products/admin/products/{id}"),
            "manager-visual-interval",
            RecurringInterval::Day,
        ),
    ] {
        let (msg, input) = admin_get_msg(&path);
        let html = output_to_html(dispatch(&ctx, msg, input).await).await;
        // This editor's own options, not another select's on the page.
        let options = html
            .split_once(&format!(r#"id="{select}""#))
            .and_then(|(_, rest)| rest.split_once("</select>"))
            .map(|(options, _)| options)
            .unwrap_or_else(|| panic!("{path}: no {select}"));
        assert_eq!(options.matches("<option").count(), 4, "{options}");
        for unit in [
            RecurringInterval::Day,
            RecurringInterval::Week,
            RecurringInterval::Month,
            RecurringInterval::Year,
        ] {
            let option = format!(
                r#"<option value="{}" data-max-count="{}">"#,
                wire_str(&unit),
                offer_pricing::max_interval_count(unit)
            );
            assert!(options.contains(&option), "{path}: {option}");
        }
        assert!(html.contains(&format!(r#"data-count-field="{select}-count""#)));
        assert!(
            html.contains(&format!(
                r#"id="{select}-count" type="number" min="1" max="{}""#,
                offer_pricing::max_interval_count(start)
            )),
            "{path}"
        );
    }
}
