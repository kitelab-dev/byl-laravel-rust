# laravel-byl

[Byl](https://byl.mn) billing for [Laravel for Rust](https://github.com/laravel/rust-framework): invoices,
checkouts, customers, subscriptions, payments and the billing portal, signed webhooks as typed events, and a
`Billable` trait that keeps a local copy of each payer's subscriptions for access checks.

It's the Rust counterpart of the [`kitelab-dev/byl-laravel`](https://github.com/kitelab-dev/byl-laravel) PHP
package, with the same API and the same defaults.

## Contents

- [Installation](#installation)
- [Configuration](#configuration)
- [The client](#the-client)
- [Invoices](#invoices)
- [Checkouts](#checkouts)
- [Customers](#customers)
- [Subscriptions](#subscriptions)
- [Billable](#billable)
- [Payments](#payments)
- [Billing portal](#billing-portal)
- [Webhooks](#webhooks)
- [Errors](#errors)
- [Testing](#testing)
- [License](#license)

## Installation

```toml
[dependencies]
laravel-byl = "0.3"
```

The crate uses the framework's database layer, built for MySQL by default. With another driver:

```toml
laravel-byl = { version = "0.3", default-features = false, features = ["database-postgres"] }
```

Register the provider in `src/app.rs`:

```rust,ignore
use laravel_byl::BylServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(BylServiceProvider::new().billables(TeamBillables));
    })
```

It adds the configuration, the `Byl` client, the `byl_subscriptions` migration (run `migrate`), the webhook
route, the `SyncSubscription` job and the `byl:sync-subscriptions` command. An application that only takes
payments may leave out the migration with `.without_migrations()` and the resolver.

## Configuration

| Key | Default | |
|---|---|---|
| `BYL_TOKEN` | | API token of the project |
| `BYL_PROJECT_ID` | | |
| `BYL_WEBHOOK_SECRET` | | The webhook's signing secret |
| `BYL_BASE_URL` | `https://byl.mn` | |
| `BYL_TIMEOUT` | `15` | Seconds |
| `BYL_RETRY_TIMES` | `2` | Attempts per request; `1` turns retries off |
| `BYL_RETRY_SLEEP` | `250` | Milliseconds between attempts |
| `BYL_WEBHOOK_ROUTE_ENABLED` | `true` | |
| `BYL_WEBHOOK_PATH` | `byl/webhook` | |
| `BYL_WEBHOOK_PREVENT_DUPLICATES` | `false` | Dispatch a resent event once (needs a shared cache) |
| `BYL_WEBHOOK_DUPLICATE_TTL` | `86400` | Seconds an event id is remembered |
| `BYL_SYNC_WEBHOOKS` | `true` | Queue a sync of the subscription a webhook names |
| `BYL_SUBSCRIBED_REDIRECT` | | Where the `subscribed` middleware sends a payer without one |

Byl counts as configured once the token, the project and the webhook secret are all set. Until then the
webhook route answers `404` and calls fail with `Error::NotConfigured`, so an application without Byl keeps
running.

## The client

Take the client from the container, in a handler or anywhere else:

```rust,ignore
use laravel_byl::Byl;

async fn show(byl: Inject<Byl>) -> laravel::Result<Json<Invoice>> {
    Ok(Json(byl.invoices().find(71).await?))
}

let byl = Byl::resolve().await?;
let other = byl.project(2).with_token(token); // another project
```

Reads (`GET`, `DELETE`) are retried on a connection failure, `429` and `5xx`. Writes are retried only on `429`
and `503`, when Byl did nothing, so a retried checkout is never created twice.

## Invoices

```rust,ignore
let invoices = byl.invoices();

let invoice = invoices.create_for(15000.0, Some("Order #5"), true).await?;
let invoice = invoices
    .create(NewInvoice { amount: 15000.0, client_reference_id: Some("order_5".into()), ..Default::default() })
    .await?;

invoices.find(71).await?;
invoices.find_by_client_reference_id("order_5").await?;
invoices.find_by_client_reference_id_or_none("order_5").await?; // None on 404
invoices.void(71).await?;
invoices.delete(71).await?;

invoice.url;          // send the payer here
invoice.is_paid();
invoice.redirect();   // a `Redirect` to the invoice
```

## Checkouts

```rust,ignore
let checkout = byl
    .checkouts()
    .builder()
    .success_url(url::route("orders.done", ())?)
    .cancel_url(url::route("cart", ())?)
    .add_price("starter_monthly", 1)        // a lookup key
    .add_price(17, 2)                       // a price id
    .add_price_data(15000.0, "Shoes", 1, None)
    .discount(1000.0, "Welcome")
    .allow_promotion_codes(true)
    .collect_phone_number(true)
    .custom_field(CustomField::text("Note").key("note").optional())
    .client_reference_id("order_5")
    .create()
    .await?;

return Ok(checkout.redirect());
```

`builder().open_amount(min, max, presets)` lets the payer choose the amount, and `with(key, value)` sets any other
field. `checkouts().create(json!({ ... }))` takes the body as is.

A finished checkout (`find`, or a webhook) has its items, coupon codes, totals and custom fields:
`checkout.custom_field_value("note")`, `checkout.discount_total()`, `checkout.is_complete()`.

## Customers

```rust,ignore
let customer = byl
    .customers()
    .upsert(NewCustomer {
        client_reference_id: Some("team_42".into()),
        name: Some("Acme".into()),
        email: Some("billing@acme.mn".into()),
        ..Default::default()
    })
    .await?;

byl.customers().find(12).await?;
byl.customers().find_by_client_reference_id("team_42").await?;

customer.is_subscribed();
customer.subscription_for_lookup_key("pro_monthly");
```

`upsert` creates the customer, or updates the one with the same `client_reference_id`.

## Subscriptions

Byl never charges on its own: a subscription starts when its checkout is paid, or at once as a free trial.

```rust,ignore
let subscriptions = byl.subscriptions();

subscriptions.list(&SubscriptionFilters { customer_id: Some(12), ..Default::default() }, 1).await?; // a page
subscriptions.all(&SubscriptionFilters::default()).await?;                                         // every page
subscriptions.find(4).await?;
subscriptions.for_customer(12).await?;
subscriptions.start_trial(12, "pro_monthly", 14).await?;

subscriptions.cancel(4).await?;       // at the period's end
subscriptions.cancel_now(4).await?;   // at once
subscriptions.resume(4).await?;
subscriptions.schedule(4, "basic_monthly").await?; // switch price from the next period
subscriptions.cancel_schedule(4).await?;
```

A price is a `PriceRef`: an id (`17`, `"17"`) or a lookup key (`"pro_monthly"`).

## Billable

Implement `Billable` on the model that pays, and a `BillableResolver` that finds it again from the
`client_reference_id` Byl sends back:

```rust,ignore
use laravel_byl::billing::{Billable, BillableKey, BillableResolver, Payer};

impl Billable for Team {
    const BILLABLE_TYPE: &'static str = "team";

    fn billable_id(&self) -> i64 {
        self.id
    }

    fn byl_client_reference_id(&self) -> String {
        format!("team_{}", self.id)
    }

    fn byl_customer_name(&self) -> Option<String> {
        Some(self.name.clone())
    }
}

struct TeamBillables;

#[async_trait::async_trait]
impl BillableResolver for TeamBillables {
    async fn resolve(&self, reference: &str) -> laravel::Result<Payer> {
        let Some(id) = reference.strip_prefix("team_").and_then(|id| id.parse().ok()) else {
            return Ok(Payer::Unknown);
        };

        Ok(match Team::find(id).await? {
            Some(team) => Payer::Found(team.billable_key()),
            None => Payer::Deleted,
        })
    }

    // For the `subscribed` middleware.
    async fn for_request(&self, request: &Request) -> laravel::Result<Option<BillableKey>> {
        Ok(current_team(request).await?.map(|team| team.billable_key()))
    }
}
```

### Access checks

These read `byl_subscriptions`, never Byl:

```rust,ignore
team.subscribed(None).await?;                        // trialing, active or past due
team.subscribed(Some("pro_monthly".into())).await?;  // to this price
team.subscribed_to_product(7).await?;
team.on_trial(None).await?;
team.on_grace_period(None).await?;                   // canceled, until the period ends
team.past_due(None).await?;
team.subscription_ended(None).await?;
team.byl_subscription(None).await?;                  // the newest that grants access
team.byl_subscriptions().await?;
```

Protect routes with the middleware; a payer without a subscription gets a `403`, or a redirect to
`BYL_SUBSCRIBED_REDIRECT`:

```rust,ignore
use laravel_byl::http::subscribed;

route.get("/dashboard", dashboard).middleware(subscribed(None));
route.get("/reports", reports).middleware(subscribed(Some("pro_monthly")));
```

### Starting a subscription

```rust,ignore
let checkout = team
    .new_subscription("pro_monthly")
    .cycles(3)                   // pay 3 months at once
    .success_url(success)
    .cancel_url(cancel)
    .checkout()
    .await?;

let trial = team.new_subscription("pro_monthly").start_trial(14).await?;
```

The customer is created on first use, with `byl_customer_name`, `_email` and `_phone`.

### Renewing, swapping, cancelling

```rust,ignore
let mut subscription = team.byl_subscription(None).await?.expect("subscribed");

subscription.renew_checkout(3).await?;                   // pay 3 more periods
subscription.swap_checkout("pro_monthly", 1).await?;     // pay for another price now
subscription.swap_at_period_end("basic_monthly").await?;
subscription.cancel_scheduled_swap().await?;
subscription.cancel().await?;
subscription.cancel_now().await?;
subscription.resume().await?;
subscription.sync_from_byl().await?;
```

Each writes what Byl answered to the row.

### Keeping the copy current

Rows are written only from what Byl's API returns. A webhook about a subscription queues `SyncSubscription`,
which fetches it again (5 tries, backing off from 10 seconds to 30 minutes) and writes it to the payer the
resolver names. A fetch that started earlier never overwrites a later one, so a late or repeated event can't
roll a row back.

To catch up on missed webhooks, schedule the command:

```rust,ignore
schedule.command("byl:sync-subscriptions").daily_at("03:30");
```

With `--cancel-orphans`, or `billing::sync_all(true)`, it also cancels, at once and in Byl, the entitled subscriptions
of payers the resolver reports `Payer::Deleted`. Run it so only against production's database: cancelling can't be
undone.

It cancels nothing until the resolver says which subscriptions are this application's, since the Byl project may sell
other things too. To opt in, define `cancels` in your `BillableResolver`:

```rust,ignore
fn cancels(&self, remote: &data::Subscription) -> bool {
    matches!(remote.lookup_key.as_deref(), Some("starter_monthly" | "pro_monthly"))
}
```

Return `true` to cancel all of them. Each one left alone is logged.

`team.sync_byl_subscriptions()` fetches one payer's subscriptions, such as when they return from a checkout.

## Payments

```rust,ignore
let created = byl.payments().create(71, PaymentMethodType::Qpay).await?;
created.qr_image();   // base64 PNG
created.qr_text();
created.deeplinks();  // bank apps
created.redirect_url; // Golomt's card page

byl.payments().confirm_bank_transfer(&payment_id, 150000.0, false).await?;
byl.payments().reject_bank_transfer(&payment_id, "The transfer never arrived.").await?;
```

## Billing portal

```rust,ignore
let session = byl.billing_portal().create_session(customer_id).await?; // valid 30 minutes
return Ok(session.redirect());

team.billing_portal_url().await?;
```

## Webhooks

Point the project's webhook at `https://your-app/byl/webhook`. The route checks the `Byl-Signature` header (an
HMAC-SHA256 of the body), allows 120 requests a minute and bodies up to 64 KB, and dispatches:

- `WebhookReceived` for every event, and
- a typed event: `InvoicePaid`, `InvoiceVoided`, `CheckoutCompleted`, `CheckoutExpired`,
  `SubscriptionCreated`, `SubscriptionUpdated`, `SubscriptionRenewed`, `SubscriptionRenewalDue`,
  `SubscriptionPastDue`, `SubscriptionCanceled`, `SubscriptionGraceEnding`, `SubscriptionWinbackDue`,
  `PaymentAwaitingVerification`, `PaymentVerificationDue` or `ProductStockLow`.

```rust,ignore
use laravel_byl::events::InvoicePaid;

#[listener]
async fn fulfil(event: Event<InvoicePaid>) -> laravel::Result<()> {
    let Some(reference) = &event.invoice.client_reference_id else { return Ok(()) };
    Order::mark_paid(reference).await
}
```

A webhook body is a signal, not the truth: before granting something that matters, fetch the object again
(`byl.invoices().find(id)`), as `SyncSubscription` does for subscriptions.

Byl resends an event that didn't get a `2xx`. Make listeners idempotent, or set
`BYL_WEBHOOK_PREVENT_DUPLICATES=true` to dispatch each event id once.

To receive webhooks on a route of your own, turn off `BYL_WEBHOOK_ROUTE_ENABLED` and call
`laravel_byl::webhook::verify(body, signature, secret)` and `WebhookEvent::from_value`.

## Errors

Calls return `laravel_byl::Error`, which converts into `laravel::Error` with `?` (as a `502`, or `503` when Byl
isn't configured):

```rust,ignore
match byl.checkouts().create(body).await {
    Err(error) if error.is_validation() => error.first_error(),       // Byl's 422
    Err(error) if error.is_invalid("items.0.price_id") => ...,
    Err(error) if error.is_conflict() => ...,                          // 409
    Err(error) if error.is_not_found() => ...,
    Err(error) if error.is_rate_limited() => error.retry_after(),
    Err(error) if error.is_connection() => ...,
    ...
}
```

## Testing

Enable the `testing` feature in your dev-dependencies:

```toml
[dev-dependencies]
laravel-byl = { version = "0.3", features = ["testing"] }
```

```rust,ignore
use laravel_byl::testing::{self, FakeWebhook, factories};

let app = configure().with_envs(testing::ENV).create();   // a token, project and secret
let byl = testing::fake();                                // every endpoint answers like Byl

app.post("/teams/1/checkout").await.assert_redirect();

byl.assert_checkout_created(|body| body["items"][0]["price"] == "pro_monthly");
byl.respond("GET", "subscriptions/4", factories::subscription(json!({ "status": "past_due" })));
byl.respond_with_error("POST", "checkouts", 422, json!({ "message": "The price is invalid." }));

FakeWebhook::invoice_paid(json!({ "id": 71 })).send(&app).await.assert_ok();
```

`factories` builds Byl's JSON for subscriptions, customers, invoices, checkouts and payments.

## License

MIT
