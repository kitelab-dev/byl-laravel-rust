//! Middleware.

use laravel::config::Section;
use laravel::container::Inject;
use laravel::http::{Next, Redirect, Request, Response, middleware};
use laravel::prelude::*;
use serde_json::json;

use crate::billing::{Billables, Subscription};
use crate::config::BylConfig;
use crate::endpoints::PriceRef;

const SUBSCRIPTION_REQUIRED: &str = "Энэ хуудсанд хандахын тулд захиалга шаардлагатай.";

/// Lets a request through only when its payer, from
/// [`BillableResolver::for_request`](crate::billing::BillableResolver::for_request), has a
/// subscription that grants access: any with `subscribed(None)`, or to a price, by id or lookup
/// key, with `subscribed(Some("pro_monthly"))`.
///
/// Others get a `403`, or are redirected to `BYL_SUBSCRIBED_REDIRECT` when it's set and the
/// request doesn't want JSON.
#[middleware]
pub async fn subscribed(
    config: Section<BylConfig>,
    billables: Inject<Billables>,
    request: Request,
    next: Next,
    price: Option<&'static str>,
) -> laravel::Result<Response> {
    let key = match billables.resolver() {
        Some(resolver) => resolver.for_request(&request).await?,
        None => None,
    };

    let allowed = match key {
        Some(key) => {
            let mut condition = Subscription::of(&key) & Subscription::is_valid();
            if let Some(price) = price {
                condition &= Subscription::for_price(&PriceRef::from(price));
            }
            Subscription::query().filter(condition).exists().await?
        }
        None => false,
    };
    if allowed {
        return Ok(next.run(request).await);
    }

    if request.wants_json() {
        return Ok(Json(json!({ "message": SUBSCRIPTION_REQUIRED }))
            .with_status(403)
            .into_response());
    }
    match &config.subscribed_redirect {
        Some(target) if !target.is_empty() => Ok(Redirect::to(target.clone()).into_response()),
        _ => laravel::abort!(403, SUBSCRIPTION_REQUIRED),
    }
}
