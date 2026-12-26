//! `POST /b/products/api/admin/products/check` and its seller twin: would the
//! create endpoints accept this product and its first offer?
//!
//! The product wizard asks before each step moves on and before it saves
//! anything, so its fields are held to the server's own rules and a value the
//! server refuses is known before a draft exists.

use chrono::Utc;
use wafer_core::clients::database as db;
use wafer_run::{context::Context, InputStream, Message, OutputStream};

use super::{
    offers::OfferAccess,
    product::{slug_holder, verify_group, verify_product_owner},
    seller_policy,
};
use crate::{
    blocks::{
        crud,
        products::{
            contracts::{
                check_product_slug, ProductCheckProblem, ProductCheckRequest, ProductCheckResponse,
                ProductStatus,
            },
            money, offer_summary, repo,
        },
    },
    http::{err_bad_request, err_unauthenticated, ok_json},
    ui::components,
    util::{wire_str, RecordExt},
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
        None if seller => ("user".to_string(), user_id.to_string()),
        None => ("platform".to_string(), String::new()),
    };

    let mut problems = Vec::new();
    let mut problem = |field: String, message: &str, draft: Option<&db::Record>| {
        problems.push(ProductCheckProblem {
            field,
            message: sentence(message),
            draft_id: draft.map(|draft| draft.id.clone()),
            draft_created_at: draft.map(|draft| draft.str_field("created_at").to_string()),
        });
    };

    let slug = request.product.slug.as_deref().unwrap_or_default();
    let mut own_draft = false;
    if let Err(message) = check_product_slug(slug) {
        problem("product.slug".to_string(), &message, None);
    } else if !slug.is_empty() {
        let holder = slug_holder(ctx, (&owner_kind, &owner_id), slug, product_id)
            .await
            .map_err(|e| crud::db_error_internal(e, "Database error"))?;
        if let Some(holder) = holder {
            // Only the caller's own draft is named: it may be one they do not
            // know about, left by a create whose answer never arrived. Its age
            // tells that one from a draft they made earlier.
            own_draft = holder.str_field("created_by") == user_id
                && holder.str_field("status") == wire_str(&ProductStatus::Draft);
            if own_draft {
                let when = components::when(holder.str_field("created_at"), Utc::now());
                problem(
                    "product.slug".to_string(),
                    &format!(
                        "that web address is already used by one of your drafts, created {when}"
                    ),
                    Some(&holder),
                );
            } else {
                problem(
                    "product.slug".to_string(),
                    &crud::TakenKey::new("product", "web address", slug).conflict_message(),
                    None,
                );
            }
        }
    }
    // A draft the caller may carry on with is part of what fills the
    // catalog, so its problem is answered before a full one is.
    if seller && product_id.is_none() && !own_draft {
        seller_policy::ensure_product_capacity(ctx, user_id).await?;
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
            problem("product.currency".to_string(), message, None);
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
            // One field sets both currencies in the wizard; do not say the
            // same thing twice.
            Err(error)
                if product_currency_refused && error.field.as_deref() == Some("currency") => {}
            Err(error) => {
                let field = match &error.field {
                    Some(field) => format!("offer.{field}"),
                    None => "offer".to_string(),
                };
                problem(field, &error.message, None);
            }
            Ok(offer) => match currency_refusal(ctx, &offer.currency, seller).await? {
                Some(_) if product_currency_refused => {}
                Some(message) => problem("offer.currency".to_string(), message, None),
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
