//! Offers in words: the phrases the product page and the product wizard's
//! review step both show, so the same offer reads the same in both.

use serde_json::Value;

use super::{
    contracts::{AmountRule, Condition, Offer, OfferMode, OfferReview, RecurringInterval},
    money,
};

/// A stored amount and its stored currency, which every writer keeps in the
/// canonical upper-case ISO 4217 spelling, so it is shown as stored.
pub(super) fn display_money(amount_minor: i64, currency: &str) -> String {
    match money::format_amount_minor(amount_minor, currency) {
        Ok(amount) => format!("{amount} {currency}"),
        Err(_) => format!("{amount_minor} minor units ({currency})"),
    }
}

/// `count` followed by `noun`, pluralised with an `s` ("1 listing",
/// "3 listings").
pub(super) fn count_noun(count: i64, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

pub(super) fn commerce_wire<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string())
}

pub(super) fn amount_rule_summary(amount: &AmountRule, currency: &str) -> String {
    match amount {
        AmountRule::Fixed { unit_amount_minor } => display_money(*unit_amount_minor, currency),
        AmountRule::PerUnit {
            input,
            unit_amount_minor,
        } => format!(
            "{} per {input}",
            display_money(*unit_amount_minor, currency)
        ),
        AmountRule::FlatPlusPerUnit {
            base_amount_minor,
            input,
            unit_amount_minor,
        } => format!(
            "{} + {} per {input}",
            display_money(*base_amount_minor, currency),
            display_money(*unit_amount_minor, currency)
        ),
        AmountRule::Lookup { input, prices } => {
            format!(
                "{} selected by {input}",
                count_noun(prices.len() as i64, "price")
            )
        }
        AmountRule::Graduated { input, tiers } => {
            format!(
                "{} based on {input}",
                count_noun(tiers.len() as i64, "graduated tier")
            )
        }
        AmountRule::Volume { input, tiers } => {
            format!(
                "{} based on {input}",
                count_noun(tiers.len() as i64, "volume tier")
            )
        }
        AmountRule::Package {
            input,
            units_per_package,
            package_amount_minor,
            rounding,
        } => format!(
            "{} per {units_per_package} {input} ({})",
            display_money(*package_amount_minor, currency),
            commerce_wire(rounding)
        ),
    }
}

/// "every month", "every 3 months".
fn billing_period(interval: RecurringInterval, count: u32) -> String {
    let interval = commerce_wire(&interval);
    if count == 1 {
        format!("every {interval}")
    } else {
        format!("every {count} {interval}s")
    }
}

/// How the offer is charged: "Subscription · fixed pricing · NZD · every
/// month".
pub(super) fn charge_terms(offer: &Offer) -> String {
    let mode = match offer.mode {
        OfferMode::Subscription => "Subscription",
        OfferMode::Payment => "One-time payment",
    };
    let model = commerce_wire(&offer.pricing_model).replace('_', " ");
    let mut terms = format!("{mode} · {model} pricing · {}", offer.currency);
    if let Some(interval) = offer.recurring_interval {
        terms.push_str(&format!(
            " · {}",
            billing_period(interval, offer.interval_count)
        ));
    }
    terms
}

/// What checkout asks for and applies: "1 price row, 0 customer fields,
/// automatic tax, 14-day free trial".
pub(super) fn checkout_terms(offer: &Offer) -> String {
    let checkout = &offer.checkout;
    let mut terms = vec![
        count_noun(offer.components.len() as i64, "price row"),
        count_noun(offer.variables.len() as i64, "customer field"),
    ];
    if let Some(minimum) = checkout.minimum_total_minor {
        terms.push(format!(
            "minimum {}",
            display_money(minimum, &offer.currency)
        ));
    }
    if let Some(maximum) = checkout.maximum_total_minor {
        terms.push(format!(
            "maximum {}",
            display_money(maximum, &offer.currency)
        ));
    }
    for (chosen, term) in [
        (checkout.automatic_tax, "automatic tax"),
        (checkout.allow_promotion_codes, "promotion codes"),
        (checkout.collect_billing_address, "billing address"),
        (checkout.collect_shipping_address, "shipping address"),
        (checkout.require_terms_consent, "terms consent"),
    ] {
        if chosen {
            terms.push(term.to_string());
        }
    }
    // Checkout applies a trial to a subscription only.
    if offer.mode == OfferMode::Subscription && checkout.trial_days > 0 {
        terms.push(format!("{}-day free trial", checkout.trial_days));
    }
    terms.join(", ")
}

/// The whole offer, for the wizard's review step.
pub(super) fn review(offer: &Offer) -> OfferReview {
    let period = offer
        .recurring_interval
        .map(|interval| format!(" {}", billing_period(interval, offer.interval_count)))
        .unwrap_or_default();
    OfferReview {
        terms: charge_terms(offer),
        price_rows: offer
            .components
            .iter()
            .map(|row| {
                let mut line = format!(
                    "{}: {}{period}",
                    row.label,
                    amount_rule_summary(&row.amount, &offer.currency)
                );
                if let Some(condition) = condition_summary(&row.condition) {
                    line.push_str(&format!(", when {condition}"));
                }
                line
            })
            .collect(),
        checkout: checkout_terms(offer),
    }
}

/// When a price row applies, or `None` for one that always does.
fn condition_summary(condition: &Condition) -> Option<String> {
    let joined = |conditions: &[Condition], word: &str| {
        let parts: Vec<_> = conditions.iter().filter_map(condition_summary).collect();
        (!parts.is_empty()).then(|| parts.join(word))
    };
    Some(match condition {
        Condition::Always => return None,
        Condition::All { conditions } => return joined(conditions, " and "),
        Condition::Any { conditions } => return joined(conditions, " or "),
        Condition::Not { condition } => {
            format!(
                "not ({})",
                condition_summary(condition).unwrap_or_else(|| "always".into())
            )
        }
        Condition::Present { input } => format!("{input} is given"),
        Condition::Equals { input, value } => format!("{input} is {}", plain(value)),
        Condition::NotEquals { input, value } => format!("{input} is not {}", plain(value)),
        Condition::GreaterThan { input, value } => {
            format!("{input} is greater than {}", plain(value))
        }
        Condition::GreaterThanOrEqual { input, value } => {
            format!("{input} is at least {}", plain(value))
        }
        Condition::LessThan { input, value } => format!("{input} is less than {}", plain(value)),
        Condition::LessThanOrEqual { input, value } => {
            format!("{input} is at most {}", plain(value))
        }
        Condition::In { input, values } => format!(
            "{input} is one of {}",
            values.iter().map(plain).collect::<Vec<_>>().join(", ")
        ),
        Condition::Contains { input, value } => format!("{input} contains {}", plain(value)),
    })
}

/// A condition's comparison value without JSON's quotes around text.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
