//! `POST /b/products/api/admin/products/check` and its seller twin: would the
//! create endpoints accept this product and its first offer?
//!
//! The product wizard asks before each step moves on and before it saves
//! anything, so its fields are held to the server's own rules and a value the
//! server refuses is known before a draft exists.

use wafer_run::{context::Context, InputStream, Message, OutputStream};

use super::{
    offers::OfferAccess,
    product::{slug_is_claimed, verify_group, verify_product_owner},
    seller_policy,
};
use crate::{
    blocks::{
        crud,
        products::{
            contracts::{
                check_product_slug, ProductCheckProblem, ProductCheckRequest, ProductCheckResponse,
            },
            money, offer_summary, repo,
        },
    },
    http::{err_bad_request, err_unauthenticated, ok_json},
    util::RecordExt,
};

pub(super) async fn handle(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
    access: OfferAccess,
) -> OutputStream {
    match check(ctx, msg, input, access).await {
        Ok(response) => ok_json(&response),
        Err(response) => response,
    }
}

/// `Err` is a refusal that belongs to no one field: a full catalog, a
/// template the policy bans, a failed read.
async fn check(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
    access: OfferAccess,
) -> Result<ProductCheckResponse, OutputStream> {
    let seller = matches!(access, OfferAccess::Owner);
    let user_id = msg.user_id();
    if seller && user_id.is_empty() {
        return Err(err_unauthenticated("Not authenticated"));
    }
    let raw = input
        .collect_to_bytes()
        .await
        .map_err(OutputStream::error)?;
    let request: ProductCheckRequest = serde_json::from_slice(&raw)
        .map_err(|error| err_bad_request(&format!("Invalid body: {error}")))?;

    // Whose web addresses the slug must be unique among: the existing
    // product's owner, or the owner a create on this tier would write.
    let product_id = request.product_id.as_deref();
    let (owner_kind, owner_id) = match product_id {
        Some(id) => {
            let row = if seller {
                verify_product_owner(ctx, id, user_id).await?
            } else {
                repo::products::get(ctx, id)
                    .await
                    .map_err(|e| crud::db_error(e, "Product not found", "Database error"))?
            };
            (
                row.str_field("owner_kind").to_string(),
                row.str_field("owner_id").to_string(),
            )
        }
        None if seller => {
            seller_policy::ensure_product_capacity(ctx, user_id).await?;
            ("user".to_string(), user_id.to_string())
        }
        None => ("platform".to_string(), String::new()),
    };

    let mut problems = Vec::new();
    let mut problem = |field: String, message: &str| {
        problems.push(ProductCheckProblem {
            field,
            message: sentence(message),
        });
    };

    let slug = request.product.slug.as_deref().unwrap_or_default();
    if let Err(message) = check_product_slug(slug) {
        problem("product.slug".to_string(), &message);
    } else if !slug.is_empty()
        && slug_is_claimed(ctx, (&owner_kind, &owner_id), slug, product_id)
            .await
            .map_err(|e| crud::db_error_internal(e, "Database error"))?
    {
        problem(
            "product.slug".to_string(),
            &crud::TakenKey::new("product", "web address", slug).conflict_message(),
        );
    }

    let mut product_currency_refused = false;
    // A seller's blank currency takes the platform default; an administrator's
    // is refused like any other value that is not a code.
    if let Some(currency) = request
        .product
        .currency
        .as_deref()
        .filter(|currency| !(seller && currency.is_empty()))
    {
        if let Some(message) = currency_refusal(ctx, currency, seller).await? {
            product_currency_refused = true;
            problem("product.currency".to_string(), message);
        }
    }
    if seller {
        verify_group(ctx, request.product.group_id.as_deref(), user_id).await?;
        // The seller policy's other fields. The currency has been answered
        // for above, at its own field.
        let mut columns = request.product.into_columns();
        columns.remove("currency");
        seller_policy::validate_product_fields(ctx, &columns).await?;
    }

    let mut review = None;
    if let Some(definition) = &request.offer {
        match repo::offers::check_definition(definition) {
            Err(error) => {
                let field = match &error.field {
                    Some(field) => format!("offer.{field}"),
                    None => "offer".to_string(),
                };
                problem(field, &error.message);
            }
            Ok(offer) => match currency_refusal(ctx, &offer.currency, seller).await? {
                // One field sets both currencies in the wizard; do not say
                // the same thing twice.
                Some(_) if product_currency_refused => {}
                Some(message) => problem("offer.currency".to_string(), message),
                None => review = Some(offer_summary::review(&offer)),
            },
        }
    }
    Ok(ProductCheckResponse { problems, review })
}

async fn currency_refusal(
    ctx: &dyn Context,
    currency: &str,
    seller: bool,
) -> Result<Option<&'static str>, OutputStream> {
    if seller {
        seller_policy::currency_refusal(ctx, currency).await
    } else {
        Ok(money::normalize_currency(currency).err())
    }
}

/// A rule's message as a sentence to show beside a field: "must be a whole
/// number" as "Must be a whole number."
fn sentence(message: &str) -> String {
    let mut chars = message.chars();
    let mut text: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    };
    if !text.ends_with(['.', '?', '!']) {
        text.push('.');
    }
    text
}
