//! Typed, deterministic pricing for commerce-v2 offers.
//!
//! New offers use validated inputs, explicit conditions, and integer
//! minor-unit amounts. This is the only product pricing engine.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use chrono::{NaiveDate, NaiveDateTime};
use serde_json::Value;

use super::{
    contracts::{
        is_variable_key, AmountRule, BillingScheme, Condition, MoneyBreakdown, Offer, OfferMode,
        PackageRounding, PricingPreview, PricingPreviewRequest, PricingTier, QuantityRule,
        RecurringInterval, ResolvedComponent, VariableDefinition, VariableKind, VariableVisibility,
        COMMERCE_SCHEMA_VERSION,
    },
    money::{normalize_currency, Decimal},
};

const MAX_CONDITION_DEPTH: usize = 32;
const MAX_ORDER_QUANTITY: u64 = 1_000_000;

/// Longest text a customer may enter in one offer input, and so the largest
/// `maximum_length` an offer write may declare. An input that declares none
/// gets this one.
pub(crate) const MAX_TEXT_LENGTH: usize = 4096;

/// Longest free trial an offer may give, in days: Stripe's own limit.
pub(crate) const MAX_TRIAL_DAYS: u32 = 730;

/// The most `interval`s an offer may leave between two charges. Stripe
/// accepts a billing period of up to three years.
pub(crate) const fn max_interval_count(interval: RecurringInterval) -> u32 {
    match interval {
        RecurringInterval::Day => 3 * 365,
        RecurringInterval::Week => 3 * 52,
        RecurringInterval::Month => 3 * 12,
        RecurringInterval::Year => 3,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PricingError {
    pub code: &'static str,
    /// What the refusal is about. For a refused customer input, its key. For
    /// a definition [`validate_offer_definition`] refuses, the one member of
    /// the offer definition the message is about: `name`, `interval_count`,
    /// `checkout.trial_days`, `variables.{key}.maximum`,
    /// `components.{key}.amount`. A problem with a key itself names its row
    /// by position instead, `components[1].key`. A message leaves out what it
    /// is about ("must not be negative") only when both offer editors have a
    /// field for that member to show it at.
    pub field: Option<String>,
    pub message: String,
}

impl PricingError {
    pub(super) fn new(code: &'static str, field: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            code,
            field: field.map(str::to_string),
            message: message.into(),
        }
    }
}

impl fmt::Display for PricingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.field {
            Some(field) => write!(formatter, "{field}: {}", self.message),
            None => formatter.write_str(&self.message),
        }
    }
}

impl std::error::Error for PricingError {}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ValidatedValue {
    Number(Decimal),
    Integer(i64),
    Boolean(bool),
    Date(NaiveDate),
    DateTime(NaiveDateTime),
    Select(String),
    MultiSelect(Vec<String>),
    Text(String),
}

impl ValidatedValue {
    fn normalized_json(&self) -> Value {
        match self {
            Self::Number(value) => Value::String(value.canonical()),
            Self::Integer(value) => Value::Number((*value).into()),
            Self::Boolean(value) => Value::Bool(*value),
            Self::Date(value) => Value::String(value.format("%Y-%m-%d").to_string()),
            Self::DateTime(value) => Value::String(value.format("%Y-%m-%dT%H:%M").to_string()),
            Self::Select(value) | Self::Text(value) => Value::String(value.clone()),
            Self::MultiSelect(values) => {
                Value::Array(values.iter().cloned().map(Value::String).collect())
            }
        }
    }

    fn decimal(&self) -> Option<Decimal> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Integer(value) => Some(Decimal::from_integer(*value)),
            _ => None,
        }
    }

    fn scalar(&self) -> Option<&str> {
        match self {
            Self::Select(value) | Self::Text(value) => Some(value),
            _ => None,
        }
    }

    fn equals_json(&self, expected: &Value) -> Result<bool, String> {
        match self {
            Self::Number(actual) => {
                Ok(actual.compare(Decimal::from_json(expected)?)? == Ordering::Equal)
            }
            Self::Integer(actual) => expected
                .as_i64()
                .map(|expected| actual == &expected)
                .ok_or_else(|| "comparison value must be an integer".to_string()),
            Self::Boolean(actual) => expected
                .as_bool()
                .map(|expected| actual == &expected)
                .ok_or_else(|| "comparison value must be a boolean".to_string()),
            Self::Date(actual) => expected
                .as_str()
                .ok_or_else(|| "comparison value must be a date".to_string())
                .and_then(|expected| {
                    NaiveDate::parse_from_str(expected, "%Y-%m-%d")
                        .map(|expected| actual == &expected)
                        .map_err(|_| "comparison value must use YYYY-MM-DD".to_string())
                }),
            Self::DateTime(actual) => expected
                .as_str()
                .ok_or_else(|| "comparison value must be a date and time".to_string())
                .and_then(|expected| {
                    NaiveDateTime::parse_from_str(expected, "%Y-%m-%dT%H:%M")
                        .map(|expected| actual == &expected)
                        .map_err(|_| "comparison value must use YYYY-MM-DDTHH:MM".to_string())
                }),
            Self::Select(actual) | Self::Text(actual) => expected
                .as_str()
                .map(|expected| actual == expected)
                .ok_or_else(|| "comparison value must be text".to_string()),
            Self::MultiSelect(actual) => {
                let expected = expected
                    .as_array()
                    .ok_or_else(|| "comparison value must be a text array".to_string())?
                    .iter()
                    .map(|value| {
                        value
                            .as_str()
                            .map(str::to_string)
                            .ok_or_else(|| "comparison value must be a text array".to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(actual == &expected)
            }
        }
    }

    fn ordered_json(&self, expected: &Value) -> Result<Ordering, String> {
        match self {
            Self::Number(actual) => actual.compare(Decimal::from_json(expected)?),
            Self::Integer(actual) => expected
                .as_i64()
                .map(|expected| actual.cmp(&expected))
                .ok_or_else(|| "comparison value must be an integer".to_string()),
            Self::Date(actual) => expected
                .as_str()
                .ok_or_else(|| "comparison value must be a date".to_string())
                .and_then(|expected| {
                    NaiveDate::parse_from_str(expected, "%Y-%m-%d")
                        .map(|expected| actual.cmp(&expected))
                        .map_err(|_| "comparison value must use YYYY-MM-DD".to_string())
                }),
            Self::DateTime(actual) => expected
                .as_str()
                .ok_or_else(|| "comparison value must be a date and time".to_string())
                .and_then(|expected| {
                    NaiveDateTime::parse_from_str(expected, "%Y-%m-%dT%H:%M")
                        .map(|expected| actual.cmp(&expected))
                        .map_err(|_| "comparison value must use YYYY-MM-DDTHH:MM".to_string())
                }),
            _ => Err("ordered comparison requires a number, date, or date and time".to_string()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ValidatedInputs {
    values: BTreeMap<String, ValidatedValue>,
}

impl ValidatedInputs {
    pub fn normalized(&self) -> BTreeMap<String, Value> {
        self.values
            .iter()
            .map(|(key, value)| (key.clone(), value.normalized_json()))
            .collect()
    }
}

fn invalid_input(definition: &VariableDefinition, message: impl Into<String>) -> PricingError {
    PricingError::new("invalid_input", Some(&definition.key), message)
}

fn validate_bounds(definition: &VariableDefinition, value: Decimal) -> Result<(), PricingError> {
    let bad_definition = |message: String| {
        PricingError::new(
            "invalid_offer",
            Some(&definition.key),
            format!("invalid variable definition: {message}"),
        )
    };
    let minimum = definition
        .minimum
        .as_deref()
        .map(Decimal::parse)
        .transpose()
        .map_err(bad_definition)?;
    let maximum = definition
        .maximum
        .as_deref()
        .map(Decimal::parse)
        .transpose()
        .map_err(bad_definition)?;
    if let Some(minimum) = minimum {
        let comparison = value
            .compare(minimum)
            .map_err(|message| invalid_input(definition, message))?;
        if comparison == Ordering::Less {
            return Err(invalid_input(definition, "is below the minimum"));
        }
    }
    if let Some(maximum) = maximum {
        let comparison = value
            .compare(maximum)
            .map_err(|message| invalid_input(definition, message))?;
        if comparison == Ordering::Greater {
            return Err(invalid_input(definition, "is above the maximum"));
        }
    }
    if let Some(step) = definition.step.as_deref() {
        let step = Decimal::parse(step).map_err(bad_definition)?;
        let base = minimum.unwrap_or(Decimal::from_integer(0));
        if !value.is_step_from(base, step).map_err(bad_definition)? {
            return Err(invalid_input(
                definition,
                "does not align to the configured step",
            ));
        }
    }
    Ok(())
}

fn validate_date_bounds(
    definition: &VariableDefinition,
    value: NaiveDate,
) -> Result<(), PricingError> {
    let parse = |raw: &str| {
        NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|_| {
            PricingError::new(
                "invalid_offer",
                Some(&definition.key),
                "date bounds must use YYYY-MM-DD",
            )
        })
    };
    if definition
        .minimum
        .as_deref()
        .map(parse)
        .transpose()?
        .is_some_and(|minimum| value < minimum)
    {
        return Err(invalid_input(definition, "is before the minimum date"));
    }
    if definition
        .maximum
        .as_deref()
        .map(parse)
        .transpose()?
        .is_some_and(|maximum| value > maximum)
    {
        return Err(invalid_input(definition, "is after the maximum date"));
    }
    Ok(())
}

fn validate_date_time_bounds(
    definition: &VariableDefinition,
    value: NaiveDateTime,
) -> Result<(), PricingError> {
    let parse = |raw: &str| {
        NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M").map_err(|_| {
            PricingError::new(
                "invalid_offer",
                Some(&definition.key),
                "date-time bounds must use YYYY-MM-DDTHH:MM",
            )
        })
    };
    if definition
        .minimum
        .as_deref()
        .map(parse)
        .transpose()?
        .is_some_and(|minimum| value < minimum)
    {
        return Err(invalid_input(
            definition,
            "is before the minimum date and time",
        ));
    }
    if definition
        .maximum
        .as_deref()
        .map(parse)
        .transpose()?
        .is_some_and(|maximum| value > maximum)
    {
        return Err(invalid_input(
            definition,
            "is after the maximum date and time",
        ));
    }
    Ok(())
}

fn parse_input(
    definition: &VariableDefinition,
    value: &Value,
) -> Result<ValidatedValue, PricingError> {
    match definition.kind {
        VariableKind::Number => {
            let value =
                Decimal::from_json(value).map_err(|message| invalid_input(definition, message))?;
            validate_bounds(definition, value)?;
            Ok(ValidatedValue::Number(value))
        }
        VariableKind::Integer => {
            let value = value
                .as_i64()
                .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
                .ok_or_else(|| invalid_input(definition, "must be an integer"))?;
            validate_bounds(definition, Decimal::from_integer(value))?;
            Ok(ValidatedValue::Integer(value))
        }
        VariableKind::Boolean => value
            .as_bool()
            .map(ValidatedValue::Boolean)
            .ok_or_else(|| invalid_input(definition, "must be a boolean")),
        VariableKind::Date => {
            let raw = value
                .as_str()
                .ok_or_else(|| invalid_input(definition, "must be a date"))?;
            let value = NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .map_err(|_| invalid_input(definition, "must use YYYY-MM-DD"))?;
            validate_date_bounds(definition, value)?;
            Ok(ValidatedValue::Date(value))
        }
        VariableKind::DateTime => {
            let raw = value
                .as_str()
                .ok_or_else(|| invalid_input(definition, "must be a date and time"))?;
            let value = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M")
                .map_err(|_| invalid_input(definition, "must use YYYY-MM-DDTHH:MM"))?;
            validate_date_time_bounds(definition, value)?;
            Ok(ValidatedValue::DateTime(value))
        }
        VariableKind::Select => {
            let value = value
                .as_str()
                .ok_or_else(|| invalid_input(definition, "must be one text option"))?;
            if !definition
                .allowed_values
                .iter()
                .any(|allowed| allowed == value)
            {
                return Err(invalid_input(definition, "is not an allowed option"));
            }
            Ok(ValidatedValue::Select(value.to_string()))
        }
        VariableKind::MultiSelect => {
            let values = value
                .as_array()
                .ok_or_else(|| invalid_input(definition, "must be an array of options"))?;
            let mut parsed = Vec::with_capacity(values.len());
            let mut unique = BTreeSet::new();
            for value in values {
                let value = value
                    .as_str()
                    .ok_or_else(|| invalid_input(definition, "must contain text options"))?;
                if !definition
                    .allowed_values
                    .iter()
                    .any(|allowed| allowed == value)
                {
                    return Err(invalid_input(
                        definition,
                        format!("{value:?} is not an allowed option"),
                    ));
                }
                if !unique.insert(value.to_string()) {
                    return Err(invalid_input(
                        definition,
                        format!("{value:?} is duplicated"),
                    ));
                }
                parsed.push(value.to_string());
            }
            Ok(ValidatedValue::MultiSelect(parsed))
        }
        VariableKind::Text => {
            let value = value
                .as_str()
                .ok_or_else(|| invalid_input(definition, "must be text"))?;
            let maximum = definition
                .maximum_length
                .unwrap_or(MAX_TEXT_LENGTH)
                .min(MAX_TEXT_LENGTH);
            if value.chars().count() > maximum {
                return Err(invalid_input(
                    definition,
                    format!("must be at most {maximum} characters"),
                ));
            }
            Ok(ValidatedValue::Text(value.to_string()))
        }
    }
}

/// Who supplied the raw pricing inputs being validated.
///
/// Public callers (the storefront pricing preview and direct checkout) may
/// only supply customer-visible variables; on those paths a hidden or
/// admin-only variable always evaluates from its configured default.
/// Management callers (owner and admin previews, preset validation, and
/// checkout via a preset whose values were validated at save time) may
/// supply any variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputScope {
    Public,
    Management,
}

/// The definition-level rules for an offer's variables, keyed by `key`:
/// every key matches [`VARIABLE_KEY_PATTERN`](super::contracts::VARIABLE_KEY_PATTERN), no key repeats, and every
/// `select` or `multi_select` variable has allowed values.
///
/// The one place those rules live. [`validate_offer`] applies them, so an
/// offer write that breaks one is refused with a 400 instead of being saved
/// and then refused by every preview and checkout; [`validate_inputs`]
/// applies them too, because it is public and reads `definitions` by key.
pub(crate) fn validate_variable_definitions(
    definitions: &[VariableDefinition],
) -> Result<BTreeMap<&str, &VariableDefinition>, PricingError> {
    let mut by_key = BTreeMap::new();
    for (index, definition) in definitions.iter().enumerate() {
        if !is_variable_key(&definition.key) {
            return Err(PricingError::new(
                "invalid_offer",
                Some(&format!("variables[{index}].key")),
                format!(
                    "the key {:?} may contain only letters, numbers, and underscores",
                    definition.key
                ),
            ));
        }
        if by_key.insert(definition.key.as_str(), definition).is_some() {
            return Err(PricingError::new(
                "invalid_offer",
                Some(&format!("variables[{index}].key")),
                format!(
                    "the key {:?} is used by an earlier customer input",
                    definition.key
                ),
            ));
        }
        if matches!(
            definition.kind,
            VariableKind::Select | VariableKind::MultiSelect
        ) && definition.allowed_values.is_empty()
        {
            return Err(PricingError::new(
                "invalid_offer",
                Some(&format!("variables.{}.allowed_values", definition.key)),
                "select variables require allowed values",
            ));
        }
    }
    Ok(by_key)
}

pub fn validate_inputs(
    definitions: &[VariableDefinition],
    raw: &BTreeMap<String, Value>,
    scope: InputScope,
) -> Result<ValidatedInputs, PricingError> {
    let by_key = validate_variable_definitions(definitions)?;
    for key in raw.keys() {
        let Some(definition) = by_key.get(key.as_str()) else {
            return Err(PricingError::new(
                "unknown_input",
                Some(key),
                "input is not defined by the offer",
            ));
        };
        if scope == InputScope::Public && definition.visibility != VariableVisibility::Public {
            return Err(PricingError::new(
                "restricted_input",
                Some(key),
                "input is not customer-editable",
            ));
        }
    }
    let mut values = BTreeMap::new();
    for definition in definitions {
        match raw
            .get(&definition.key)
            .or(definition.default_value.as_ref())
        {
            Some(value) => {
                values.insert(definition.key.clone(), parse_input(definition, value)?);
            }
            None if definition.required => {
                return Err(PricingError::new(
                    "missing_input",
                    Some(&definition.key),
                    "input is required",
                ));
            }
            None => {}
        }
    }
    Ok(ValidatedInputs { values })
}

fn input<'a>(inputs: &'a ValidatedInputs, key: &str) -> Result<&'a ValidatedValue, PricingError> {
    inputs.values.get(key).ok_or_else(|| {
        PricingError::new(
            "condition_input_missing",
            Some(key),
            "condition references an input with no value",
        )
    })
}

fn ordered_comparison(
    inputs: &ValidatedInputs,
    key: &str,
    expected: &Value,
) -> Result<Ordering, PricingError> {
    input(inputs, key)?
        .ordered_json(expected)
        .map_err(|message| PricingError::new("invalid_condition", Some(key), message))
}

fn evaluate_condition_at(
    condition: &Condition,
    inputs: &ValidatedInputs,
    depth: usize,
) -> Result<bool, PricingError> {
    if depth > MAX_CONDITION_DEPTH {
        return Err(PricingError::new(
            "invalid_condition",
            None,
            "condition tree is too deeply nested",
        ));
    }
    match condition {
        Condition::Always => Ok(true),
        Condition::All { conditions } => {
            for condition in conditions {
                if !evaluate_condition_at(condition, inputs, depth + 1)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Condition::Any { conditions } => {
            for condition in conditions {
                if evaluate_condition_at(condition, inputs, depth + 1)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Condition::Not { condition } => Ok(!evaluate_condition_at(condition, inputs, depth + 1)?),
        Condition::Present { input: key } => Ok(inputs.values.contains_key(key)),
        Condition::Equals { input: key, value } | Condition::NotEquals { input: key, value } => {
            let equals = input(inputs, key)?
                .equals_json(value)
                .map_err(|message| PricingError::new("invalid_condition", Some(key), message))?;
            Ok(if matches!(condition, Condition::NotEquals { .. }) {
                !equals
            } else {
                equals
            })
        }
        Condition::GreaterThan { input: key, value } => {
            Ok(ordered_comparison(inputs, key, value)? == Ordering::Greater)
        }
        Condition::GreaterThanOrEqual { input: key, value } => Ok(matches!(
            ordered_comparison(inputs, key, value)?,
            Ordering::Greater | Ordering::Equal
        )),
        Condition::LessThan { input: key, value } => {
            Ok(ordered_comparison(inputs, key, value)? == Ordering::Less)
        }
        Condition::LessThanOrEqual { input: key, value } => Ok(matches!(
            ordered_comparison(inputs, key, value)?,
            Ordering::Less | Ordering::Equal
        )),
        Condition::In { input: key, values } => {
            for value in values {
                if input(inputs, key)?
                    .equals_json(value)
                    .map_err(|message| PricingError::new("invalid_condition", Some(key), message))?
                {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Condition::Contains { input: key, value } => {
            let expected = value.as_str().ok_or_else(|| {
                PricingError::new(
                    "invalid_condition",
                    Some(key),
                    "contains value must be text",
                )
            })?;
            match input(inputs, key)? {
                ValidatedValue::MultiSelect(values) => {
                    Ok(values.iter().any(|value| value == expected))
                }
                ValidatedValue::Text(value) => Ok(value.contains(expected)),
                _ => Err(PricingError::new(
                    "invalid_condition",
                    Some(key),
                    "contains requires text or multi-select input",
                )),
            }
        }
    }
}

pub fn evaluate_condition(
    condition: &Condition,
    inputs: &ValidatedInputs,
) -> Result<bool, PricingError> {
    evaluate_condition_at(condition, inputs, 0)
}

fn decimal_input(inputs: &ValidatedInputs, key: &str) -> Result<Decimal, PricingError> {
    input(inputs, key)?.decimal().ok_or_else(|| {
        PricingError::new(
            "invalid_offer",
            Some(key),
            "amount rule requires a numeric input",
        )
    })
}

fn whole_input(inputs: &ValidatedInputs, key: &str, model: &str) -> Result<u64, PricingError> {
    decimal_input(inputs, key)?.as_u64().ok_or_else(|| {
        PricingError::new(
            "invalid_input",
            Some(key),
            format!("{model} pricing requires a non-negative whole number"),
        )
    })
}

fn checked_tier_amount(
    units: u64,
    unit_amount_minor: i64,
    flat_amount_minor: i64,
) -> Result<i128, String> {
    (units as i128)
        .checked_mul(unit_amount_minor as i128)
        .and_then(|amount| amount.checked_add(flat_amount_minor as i128))
        .ok_or_else(|| "calculated amount is too large".to_string())
}

fn tiered_amount(
    inputs: &ValidatedInputs,
    key: &str,
    tiers: &[PricingTier],
    graduated: bool,
) -> Result<i64, PricingError> {
    let units = whole_input(inputs, key, if graduated { "graduated" } else { "volume" })?;
    let amount = if graduated {
        let mut previous = 0_u64;
        let mut total = 0_i128;
        for tier in tiers {
            let upper = tier.up_to.unwrap_or(u64::MAX);
            let tier_units = units.min(upper).saturating_sub(previous);
            if tier_units > 0 {
                total = total
                    .checked_add(
                        checked_tier_amount(
                            tier_units,
                            tier.unit_amount_minor,
                            tier.flat_amount_minor,
                        )
                        .map_err(|message| {
                            PricingError::new("amount_overflow", Some(key), message)
                        })?,
                    )
                    .ok_or_else(|| {
                        PricingError::new(
                            "amount_overflow",
                            Some(key),
                            "calculated amount is too large",
                        )
                    })?;
            }
            if units <= upper {
                break;
            }
            previous = upper;
        }
        total
    } else {
        let tier = tiers
            .iter()
            .find(|tier| tier.up_to.is_none_or(|upper| units <= upper))
            .ok_or_else(|| {
                PricingError::new(
                    "invalid_offer",
                    Some(key),
                    "volume tiers do not cover this input",
                )
            })?;
        checked_tier_amount(units, tier.unit_amount_minor, tier.flat_amount_minor)
            .map_err(|message| PricingError::new("amount_overflow", Some(key), message))?
    };
    i64::try_from(amount).map_err(|_| {
        PricingError::new(
            "amount_overflow",
            Some(key),
            "calculated amount is too large",
        )
    })
}

/// Resolve `input × unit_amount_minor`, rejecting a negative contribution so
/// a negative numeric input can never reduce a component's price — including
/// when a later step (like a flat base) would pull the sum back above zero.
fn per_unit_amount(
    inputs: &ValidatedInputs,
    key: &str,
    unit_amount_minor: i64,
) -> Result<i64, PricingError> {
    let amount = decimal_input(inputs, key)?
        .multiply_minor(unit_amount_minor)
        .map_err(|message| PricingError::new("invalid_input", Some(key), message))?;
    if amount < 0 {
        return Err(PricingError::new(
            "invalid_input",
            Some(key),
            "per-unit amounts must not be negative",
        ));
    }
    Ok(amount)
}

fn resolve_amount(rule: &AmountRule, inputs: &ValidatedInputs) -> Result<i64, PricingError> {
    let amount = match rule {
        AmountRule::Fixed { unit_amount_minor } => *unit_amount_minor,
        AmountRule::PerUnit {
            input: key,
            unit_amount_minor,
        } => per_unit_amount(inputs, key, *unit_amount_minor)?,
        AmountRule::FlatPlusPerUnit {
            base_amount_minor,
            input: key,
            unit_amount_minor,
        } => per_unit_amount(inputs, key, *unit_amount_minor)?
            .checked_add(*base_amount_minor)
            .ok_or_else(|| {
                PricingError::new(
                    "amount_overflow",
                    Some(key),
                    "calculated amount is too large",
                )
            })?,
        AmountRule::Lookup { input: key, prices } => {
            let selected = input(inputs, key)?.scalar().ok_or_else(|| {
                PricingError::new(
                    "invalid_offer",
                    Some(key),
                    "lookup amount requires select or text input",
                )
            })?;
            *prices.get(selected).ok_or_else(|| {
                PricingError::new(
                    "invalid_input",
                    Some(key),
                    "selected value has no configured price",
                )
            })?
        }
        AmountRule::Graduated { input: key, tiers } => tiered_amount(inputs, key, tiers, true)?,
        AmountRule::Volume { input: key, tiers } => tiered_amount(inputs, key, tiers, false)?,
        AmountRule::Package {
            input: key,
            units_per_package,
            package_amount_minor,
            rounding,
        } => {
            let units = whole_input(inputs, key, "package")?;
            let packages = match rounding {
                PackageRounding::Up => units
                    .checked_add(units_per_package.saturating_sub(1))
                    .and_then(|value| value.checked_div(*units_per_package)),
                PackageRounding::Exact if units % units_per_package == 0 => {
                    Some(units / units_per_package)
                }
                PackageRounding::Exact => {
                    return Err(PricingError::new(
                        "invalid_input",
                        Some(key),
                        "input must be an exact multiple of the package size",
                    ));
                }
            }
            .ok_or_else(|| {
                PricingError::new(
                    "amount_overflow",
                    Some(key),
                    "package quantity is too large",
                )
            })?;
            i64::try_from(
                (packages as i128)
                    .checked_mul(*package_amount_minor as i128)
                    .ok_or_else(|| {
                        PricingError::new(
                            "amount_overflow",
                            Some(key),
                            "calculated amount is too large",
                        )
                    })?,
            )
            .map_err(|_| {
                PricingError::new(
                    "amount_overflow",
                    Some(key),
                    "calculated amount is too large",
                )
            })?
        }
    };
    if amount < 0 {
        return Err(PricingError::new(
            "invalid_offer",
            None,
            "component amounts must not be negative",
        ));
    }
    Ok(amount)
}

fn resolve_quantity(rule: &QuantityRule, inputs: &ValidatedInputs) -> Result<u64, PricingError> {
    match rule {
        QuantityRule::Fixed { value } if *value > 0 => Ok(*value),
        QuantityRule::Fixed { .. } => Err(PricingError::new(
            "invalid_offer",
            None,
            "component quantity must be greater than zero",
        )),
        QuantityRule::FromInput {
            input: key,
            minimum,
            maximum,
        } => {
            let quantity = decimal_input(inputs, key)?.as_u64().ok_or_else(|| {
                PricingError::new(
                    "invalid_input",
                    Some(key),
                    "quantity must be a non-negative whole number",
                )
            })?;
            if quantity < *minimum || maximum.is_some_and(|maximum| quantity > maximum) {
                return Err(PricingError::new(
                    "invalid_input",
                    Some(key),
                    "quantity is outside the component bounds",
                ));
            }
            Ok(quantity)
        }
    }
}

fn condition_keys_exist(condition: &Condition, keys: &BTreeSet<&str>) -> bool {
    match condition {
        Condition::Always => true,
        Condition::All { conditions } | Condition::Any { conditions } => conditions
            .iter()
            .all(|condition| condition_keys_exist(condition, keys)),
        Condition::Not { condition } => condition_keys_exist(condition, keys),
        Condition::Present { input }
        | Condition::Equals { input, .. }
        | Condition::NotEquals { input, .. }
        | Condition::GreaterThan { input, .. }
        | Condition::GreaterThanOrEqual { input, .. }
        | Condition::LessThan { input, .. }
        | Condition::LessThanOrEqual { input, .. }
        | Condition::In { input, .. }
        | Condition::Contains { input, .. } => keys.contains(input.as_str()),
    }
}

fn validate_tiers(tiers: &[PricingTier]) -> Result<(), &'static str> {
    if tiers.is_empty() {
        return Err("tiers must not be empty");
    }
    let mut previous = 0_u64;
    for (index, tier) in tiers.iter().enumerate() {
        if tier.unit_amount_minor < 0 || tier.flat_amount_minor < 0 {
            return Err("tier amounts must not be negative");
        }
        let is_last = index + 1 == tiers.len();
        match tier.up_to {
            Some(upper) if upper > previous && !is_last => previous = upper,
            Some(_) if is_last => return Err("the final tier must be open ended"),
            Some(_) => return Err("tier bounds must be strictly increasing"),
            None if is_last => {}
            None => return Err("only the final tier may be open ended"),
        }
    }
    Ok(())
}

fn recurrence_matches(
    mode: OfferMode,
    interval: Option<RecurringInterval>,
    interval_count: u32,
    component: &super::contracts::OfferComponent,
) -> bool {
    match (mode, &component.recurrence) {
        (OfferMode::Payment, Some(_)) => false,
        (OfferMode::Subscription, Some(recurrence)) => {
            Some(recurrence.interval) == interval && recurrence.interval_count == interval_count
        }
        _ => true,
    }
}

fn validate_checkout_policy(offer: &Offer) -> Result<(), PricingError> {
    let policy = &offer.checkout;
    if policy.minimum_total_minor.is_some_and(|amount| amount < 0) {
        return Err(PricingError::new(
            "invalid_offer",
            Some("checkout.minimum_total_minor"),
            "the minimum item total must not be negative",
        ));
    }
    if policy.maximum_total_minor.is_some_and(|amount| amount <= 0) {
        return Err(PricingError::new(
            "invalid_offer",
            Some("checkout.maximum_total_minor"),
            "the maximum item total must be greater than zero",
        ));
    }
    if matches!(
        (policy.minimum_total_minor, policy.maximum_total_minor),
        (Some(minimum), Some(maximum)) if minimum > maximum
    ) {
        return Err(PricingError::new(
            "invalid_offer",
            Some("checkout.maximum_total_minor"),
            "the maximum item total must be greater than or equal to the minimum item total",
        ));
    }
    if policy.trial_days > MAX_TRIAL_DAYS {
        return Err(PricingError::new(
            "invalid_offer",
            Some("checkout.trial_days"),
            format!("trial days must not exceed {MAX_TRIAL_DAYS}"),
        ));
    }
    if (!policy.allowed_shipping_countries.is_empty() || !policy.shipping_options.is_empty())
        && !policy.collect_shipping_address
    {
        return Err(PricingError::new(
            "invalid_offer",
            Some("checkout.collect_shipping_address"),
            "shipping-address collection must be on to use shipping countries or rates",
        ));
    }
    if policy.allowed_shipping_countries.len() > 50 {
        return Err(PricingError::new(
            "invalid_offer",
            Some("checkout.allowed_shipping_countries"),
            "at most 50 shipping countries may be configured",
        ));
    }
    let mut countries = BTreeSet::new();
    for country in &policy.allowed_shipping_countries {
        let country = country.trim();
        if country.len() != 2 || !country.bytes().all(|byte| byte.is_ascii_alphabetic()) {
            return Err(PricingError::new(
                "invalid_offer",
                Some("checkout.allowed_shipping_countries"),
                "shipping countries must be two-letter country codes",
            ));
        }
        if !countries.insert(country.to_ascii_uppercase()) {
            return Err(PricingError::new(
                "invalid_offer",
                Some("checkout.allowed_shipping_countries"),
                "shipping countries must be unique",
            ));
        }
    }
    if policy.shipping_options.len() > 5 {
        return Err(PricingError::new(
            "invalid_offer",
            Some("checkout.shipping_options"),
            "Stripe Checkout supports at most five shipping options",
        ));
    }
    for (index, option) in policy.shipping_options.iter().enumerate() {
        let field = format!("checkout.shipping_options[{index}]");
        let display_name = option.display_name.trim();
        if display_name.is_empty() || display_name.chars().count() > 100 {
            return Err(PricingError::new(
                "invalid_offer",
                Some(&field),
                "shipping option names must contain between 1 and 100 characters",
            ));
        }
        if option.amount_minor < 0 {
            return Err(PricingError::new(
                "invalid_offer",
                Some(&field),
                "shipping amounts must not be negative",
            ));
        }
        let stripe_id = option.stripe_shipping_rate_id.trim();
        if !stripe_id.is_empty()
            && (!stripe_id.starts_with("shr_")
                || !stripe_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
        {
            return Err(PricingError::new(
                "invalid_offer",
                Some(&field),
                "Stripe shipping rate IDs must start with shr_",
            ));
        }
        if let Some(estimate) = &option.delivery_estimate {
            if estimate.minimum.is_none() && estimate.maximum.is_none() {
                return Err(PricingError::new(
                    "invalid_offer",
                    Some(&field),
                    "a delivery estimate needs a minimum or maximum",
                ));
            }
            if estimate.minimum == Some(0) || estimate.maximum == Some(0) {
                return Err(PricingError::new(
                    "invalid_offer",
                    Some(&field),
                    "delivery estimates must be greater than zero",
                ));
            }
            if matches!((estimate.minimum, estimate.maximum), (Some(min), Some(max)) if min > max) {
                return Err(PricingError::new(
                    "invalid_offer",
                    Some(&field),
                    "a delivery estimate's maximum must not be below its minimum",
                ));
            }
        }
    }
    Ok(())
}

pub fn validate_offer(offer: &Offer) -> Result<(), PricingError> {
    normalize_currency(&offer.currency)
        .map_err(|message| PricingError::new("invalid_offer", Some("currency"), message))?;
    let refuse = |member: &str, message: &str| {
        Err(PricingError::new("invalid_offer", Some(member), message))
    };
    if offer.version == 0 {
        return refuse("version", "the offer version must be at least 1");
    }
    if offer.interval_count == 0 {
        return refuse("interval_count", "must be at least 1");
    }
    if offer.components.is_empty() {
        return refuse("components", "an offer needs at least one price row");
    }
    match (offer.mode, offer.recurring_interval) {
        (OfferMode::Payment, Some(_)) => {
            return refuse(
                "recurring_interval",
                "a one-time offer must not have a billing interval",
            );
        }
        (OfferMode::Subscription, None) => {
            return refuse(
                "recurring_interval",
                "a subscription needs a billing interval",
            );
        }
        _ => {}
    }
    validate_checkout_policy(offer)?;
    let keys: BTreeSet<_> = validate_variable_definitions(&offer.variables)?
        .into_keys()
        .collect();
    let mut component_keys = BTreeSet::new();
    let mut has_tiered_amount = false;
    for (index, component) in offer.components.iter().enumerate() {
        let key = &component.key;
        let refuse = |member: &str, message: &str| {
            Err(PricingError::new(
                "invalid_offer",
                Some(&format!("components.{key}.{member}")),
                message,
            ))
        };
        if !component_keys.insert(key.as_str()) {
            return Err(PricingError::new(
                "invalid_offer",
                Some(&format!("components[{index}].key")),
                format!("the key {key:?} is used by an earlier price row"),
            ));
        }
        if !condition_keys_exist(&component.condition, &keys) {
            return refuse(
                "condition",
                "the condition refers to a customer input that does not exist",
            );
        }
        if !recurrence_matches(
            offer.mode,
            offer.recurring_interval,
            offer.interval_count,
            component,
        ) {
            return refuse(
                "recurrence",
                &format!("the billing interval of price row {key:?} must be the offer's own"),
            );
        }
        let negative = "must not be negative";
        let amount_input = match &component.amount {
            AmountRule::Fixed { unit_amount_minor } => {
                if *unit_amount_minor < 0 {
                    return refuse("amount", negative);
                }
                None
            }
            AmountRule::PerUnit {
                input,
                unit_amount_minor,
            } => {
                if *unit_amount_minor < 0 {
                    return refuse("amount", negative);
                }
                Some(input)
            }
            AmountRule::FlatPlusPerUnit {
                base_amount_minor,
                input,
                unit_amount_minor,
            } => {
                if *base_amount_minor < 0 {
                    return refuse("amount.base_amount_minor", negative);
                }
                if *unit_amount_minor < 0 {
                    return refuse("amount", negative);
                }
                Some(input)
            }
            AmountRule::Lookup { input, prices } => {
                if prices.is_empty() {
                    return refuse("amount.prices", "at least one lookup price is needed");
                }
                if prices.values().any(|price| *price < 0) {
                    return refuse("amount.prices", "lookup prices must not be negative");
                }
                Some(input)
            }
            AmountRule::Graduated { input, tiers } | AmountRule::Volume { input, tiers } => {
                if let Err(message) = validate_tiers(tiers) {
                    return refuse("amount.tiers", message);
                }
                has_tiered_amount = true;
                Some(input)
            }
            AmountRule::Package {
                input,
                units_per_package,
                package_amount_minor,
                ..
            } => {
                if *units_per_package == 0 {
                    return refuse("amount.units_per_package", "must be at least 1");
                }
                if *package_amount_minor < 0 {
                    return refuse("amount", negative);
                }
                Some(input)
            }
        };
        if let Some(input) = amount_input {
            let Some(variable) = offer
                .variables
                .iter()
                .find(|variable| variable.key == *input)
            else {
                return refuse("amount.input", "amount rule references an undefined input");
            };
            let kind_matches = match &component.amount {
                AmountRule::Lookup { .. } => {
                    matches!(variable.kind, VariableKind::Select | VariableKind::Text)
                }
                _ => matches!(variable.kind, VariableKind::Number | VariableKind::Integer),
            };
            if !kind_matches {
                return refuse(
                    "amount.input",
                    "amount rule references an incompatible input type",
                );
            }
        }
        if let QuantityRule::FromInput {
            input,
            minimum,
            maximum,
        } = &component.quantity
        {
            // Neither editor has fields for this rule, so the message names
            // the row.
            let refuse = |problem: &str| {
                refuse(
                    "quantity",
                    &format!("the quantity rule of price row {key:?} {problem}"),
                )
            };
            match offer
                .variables
                .iter()
                .find(|variable| variable.key == *input)
                .map(|variable| variable.kind)
            {
                None => return refuse("refers to a customer input that does not exist"),
                Some(VariableKind::Number | VariableKind::Integer) => {}
                Some(_) => return refuse("must refer to a number input"),
            }
            if *minimum == 0 {
                return refuse("must have a minimum of at least 1");
            }
            if maximum.is_some_and(|maximum| maximum < *minimum) {
                return refuse("must not have a maximum below its minimum");
            }
        }
    }
    if has_tiered_amount && !matches!(offer.billing_scheme, BillingScheme::Tiered) {
        return Err(PricingError::new(
            "invalid_offer",
            Some("billing_scheme"),
            "graduated and volume rules require the tiered billing scheme",
        ));
    }
    Ok(())
}

/// Everything an offer must satisfy to be written as a draft or published:
/// [`validate_offer`], plus the rules that keep an offer nobody can buy from
/// being saved.
///
/// Pricing applies only [`validate_offer`], because an offer published before
/// one of these rules existed may still be sellable: an optional input with
/// an impossible range is refused only when the customer fills it in.
pub(crate) fn validate_offer_definition(offer: &Offer) -> Result<(), PricingError> {
    validate_offer(offer)?;
    if let Some(interval) = offer.recurring_interval {
        let most = max_interval_count(interval);
        if offer.interval_count > most {
            return Err(PricingError::new(
                "invalid_offer",
                Some("interval_count"),
                format!("must be at most {most} for this billing interval"),
            ));
        }
    }
    for variable in &offer.variables {
        validate_variable_limits(variable)?;
    }
    // Pricing refuses a total of zero, so an offer whose every row is free
    // could be published and never bought.
    if !offer.components.iter().any(|row| can_charge(&row.amount)) {
        return Err(PricingError::new(
            "invalid_offer",
            offer
                .components
                .first()
                .map(|row| format!("components.{}.amount", row.key))
                .as_deref(),
            "must be greater than zero: checkout cannot sell a free offer",
        ));
    }
    Ok(())
}

/// Whether `amount` can come to more than zero for some customer input.
fn can_charge(amount: &AmountRule) -> bool {
    match amount {
        AmountRule::Fixed { unit_amount_minor }
        | AmountRule::PerUnit {
            unit_amount_minor, ..
        } => *unit_amount_minor > 0,
        AmountRule::FlatPlusPerUnit {
            base_amount_minor,
            unit_amount_minor,
            ..
        } => *base_amount_minor > 0 || *unit_amount_minor > 0,
        AmountRule::Lookup { prices, .. } => prices.values().any(|price| *price > 0),
        AmountRule::Graduated { tiers, .. } | AmountRule::Volume { tiers, .. } => tiers
            .iter()
            .any(|tier| tier.unit_amount_minor > 0 || tier.flat_amount_minor > 0),
        AmountRule::Package {
            package_amount_minor,
            ..
        } => *package_amount_minor > 0,
    }
}

/// Refuse a customer input whose limits no value can satisfy or that pricing
/// could not read, and a default value its own limits refuse.
///
/// Only the limits the input's kind uses are read, and a blank one is no
/// limit, which is how an offer read decodes the column.
fn validate_variable_limits(variable: &VariableDefinition) -> Result<(), PricingError> {
    let refuse = |member: &str, message: String| {
        PricingError::new(
            "invalid_offer",
            Some(&format!("variables.{}.{member}", variable.key)),
            message,
        )
    };
    let set = |limit: &Option<String>| limit.clone().filter(|raw| !raw.is_empty());
    let variable = &VariableDefinition {
        minimum: set(&variable.minimum),
        maximum: set(&variable.maximum),
        step: set(&variable.step),
        ..variable.clone()
    };
    match variable.kind {
        VariableKind::Number | VariableKind::Integer => {
            let whole = variable.kind == VariableKind::Integer;
            let parse = |member: &str, limit: &Option<String>| {
                limit
                    .as_deref()
                    .map(|raw| {
                        let value =
                            Decimal::parse(raw).map_err(|message| refuse(member, message))?;
                        if whole && !value.is_whole() {
                            return Err(refuse(member, "must be a whole number".to_string()));
                        }
                        Ok(value)
                    })
                    .transpose()
            };
            let minimum = parse("minimum", &variable.minimum)?;
            let maximum = parse("maximum", &variable.maximum)?;
            if let (Some(minimum), Some(maximum)) = (minimum, maximum) {
                let order = maximum
                    .compare(minimum)
                    .map_err(|message| refuse("maximum", message))?;
                if order == Ordering::Less {
                    return Err(refuse("maximum", BELOW_MINIMUM.to_string()));
                }
            }
            if let Some(step) = parse("step", &variable.step)? {
                let order = step
                    .compare(Decimal::from_integer(0))
                    .map_err(|message| refuse("step", message))?;
                if order != Ordering::Greater {
                    return Err(refuse("step", "must be greater than zero".to_string()));
                }
            }
        }
        VariableKind::Date => validate_ordered_limits(
            &refuse,
            variable,
            |raw| NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok(),
            "must be a date written YYYY-MM-DD",
        )?,
        VariableKind::DateTime => validate_ordered_limits(
            &refuse,
            variable,
            |raw| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M").ok(),
            "must be a date and time written YYYY-MM-DDTHH:MM",
        )?,
        VariableKind::Text => {
            if variable
                .maximum_length
                .is_some_and(|length| length == 0 || length > MAX_TEXT_LENGTH)
            {
                return Err(refuse(
                    "maximum_length",
                    format!("must be between 1 and {MAX_TEXT_LENGTH}"),
                ));
            }
        }
        VariableKind::Boolean | VariableKind::Select | VariableKind::MultiSelect => {}
    }
    if let Some(default) = &variable.default_value {
        parse_input(variable, default).map_err(|error| refuse("default_value", error.message))?;
    }
    Ok(())
}

const BELOW_MINIMUM: &str = "must not be below the minimum";

/// The date kinds' half of [`validate_variable_limits`]: both limits parse,
/// and the maximum is not before the minimum.
fn validate_ordered_limits<T: PartialOrd>(
    refuse: &impl Fn(&str, String) -> PricingError,
    variable: &VariableDefinition,
    parse: impl Fn(&str) -> Option<T>,
    grammar: &str,
) -> Result<(), PricingError> {
    let read = |member: &str, limit: &Option<String>| {
        limit
            .as_deref()
            .map(|raw| parse(raw).ok_or_else(|| refuse(member, grammar.to_string())))
            .transpose()
    };
    let minimum = read("minimum", &variable.minimum)?;
    let maximum = read("maximum", &variable.maximum)?;
    if matches!((&minimum, &maximum), (Some(minimum), Some(maximum)) if maximum < minimum) {
        return Err(refuse("maximum", BELOW_MINIMUM.to_string()));
    }
    Ok(())
}

pub fn evaluate_offer(
    offer: &Offer,
    request: &PricingPreviewRequest,
    scope: InputScope,
) -> Result<PricingPreview, PricingError> {
    validate_offer(offer)?;
    if request.offer_id != offer.id {
        return Err(PricingError::new(
            "offer_mismatch",
            Some("offer_id"),
            "request does not match the loaded offer",
        ));
    }
    if request.quantity == 0 || request.quantity > MAX_ORDER_QUANTITY {
        return Err(PricingError::new(
            "invalid_quantity",
            Some("quantity"),
            format!("quantity must be between 1 and {MAX_ORDER_QUANTITY}"),
        ));
    }
    let inputs = validate_inputs(&offer.variables, &request.inputs, scope)?;
    let mut ordered: Vec<_> = offer.components.iter().collect();
    ordered.sort_by(|left, right| {
        left.sort_order
            .cmp(&right.sort_order)
            .then_with(|| left.key.cmp(&right.key))
    });
    let mut subtotal = 0_i64;
    let mut components = Vec::with_capacity(ordered.len());
    for component in ordered {
        if !evaluate_condition(&component.condition, &inputs)? {
            components.push(ResolvedComponent {
                component_id: component.id.clone(),
                key: component.key.clone(),
                label: component.label.clone(),
                included: false,
                required: component.required,
                unit_amount_minor: 0,
                quantity: 0,
                total_amount_minor: 0,
                reason: "condition_not_met".to_string(),
            });
            continue;
        }
        let unit_amount = resolve_amount(&component.amount, &inputs)?;
        let component_quantity = resolve_quantity(&component.quantity, &inputs)?;
        let quantity = component_quantity
            .checked_mul(request.quantity)
            .ok_or_else(|| {
                PricingError::new(
                    "amount_overflow",
                    Some(&component.key),
                    "quantity is too large",
                )
            })?;
        let total = unit_amount
            .checked_mul(i64::try_from(quantity).map_err(|_| {
                PricingError::new(
                    "amount_overflow",
                    Some(&component.key),
                    "quantity is too large",
                )
            })?)
            .ok_or_else(|| {
                PricingError::new(
                    "amount_overflow",
                    Some(&component.key),
                    "calculated amount is too large",
                )
            })?;
        subtotal = subtotal.checked_add(total).ok_or_else(|| {
            PricingError::new(
                "amount_overflow",
                Some(&component.key),
                "offer total is too large",
            )
        })?;
        components.push(ResolvedComponent {
            component_id: component.id.clone(),
            key: component.key.clone(),
            label: component.label.clone(),
            included: true,
            required: component.required,
            unit_amount_minor: unit_amount,
            quantity,
            total_amount_minor: total,
            reason: "included".to_string(),
        });
    }
    if subtotal <= 0 {
        return Err(PricingError::new(
            "invalid_total",
            None,
            "offer total must be greater than zero",
        ));
    }
    if offer
        .checkout
        .minimum_total_minor
        .is_some_and(|minimum| subtotal < minimum)
    {
        return Err(PricingError::new(
            "total_below_minimum",
            Some("checkout.minimum_total_minor"),
            "evaluated item total is below the offer minimum",
        ));
    }
    if offer
        .checkout
        .maximum_total_minor
        .is_some_and(|maximum| subtotal > maximum)
    {
        return Err(PricingError::new(
            "total_above_maximum",
            Some("checkout.maximum_total_minor"),
            "evaluated item total is above the offer maximum",
        ));
    }
    Ok(PricingPreview {
        schema_version: COMMERCE_SCHEMA_VERSION,
        offer_id: offer.id.clone(),
        offer_version: offer.version,
        quantity: request.quantity,
        inputs: inputs.normalized(),
        components,
        amounts: MoneyBreakdown {
            currency: normalize_currency(&offer.currency).expect("validated currency"),
            subtotal_minor: subtotal,
            discount_minor: 0,
            tax_minor: 0,
            shipping_minor: 0,
            platform_fee_minor: 0,
            total_minor: subtotal,
        },
    })
}
