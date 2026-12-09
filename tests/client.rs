mod common;

use byl_laravel::data::Subscription;
use byl_laravel::enums::{InvoiceStatus, PaymentMethodType, SubscriptionStatus};
use byl_laravel::testing::{self, factories};
use byl_laravel::{Byl, Error, NewCustomer, SubscriptionFilters};
use laravel::http::client;
use laravel::testing::prelude::*;
use serde_json::json;

#[laravel::test(app = common::create)]
async fn requests_carry_the_token_and_the_project(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();

    Byl::resolve().await?.invoices().find(71).await?;

    byl.http().assert_sent(|request| {
        request.url() == "https://byl.mn/api/v1/projects/1/invoices/71"
            && request.has_header("authorization", "Bearer byl-test-token")
            && request.has_header("accept", "application/json")
    });

    Ok(())
}

#[laravel::test(app = common::create)]
async fn another_project_and_token(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();

    Byl::resolve()
        .await?
        .project(2)
        .with_token("other")
        .invoices()
        .find(71)
        .await?;

    byl.assert_sent_for_project("2", "GET", "invoices/71");
    byl.http()
        .assert_sent(|request| request.has_header("authorization", "Bearer other"));

    Ok(())
}

#[laravel::test(app = common::create_unconfigured)]
async fn without_a_token_nothing_is_sent(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();

    let error = Byl::resolve().await?.invoices().find(71).await.unwrap_err();

    assert!(matches!(error, Error::NotConfigured("BYL_PROJECT_ID")));
    byl.assert_nothing_sent();

    Ok(())
}

#[laravel::test(app = common::create)]
async fn invoices(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let invoices = Byl::resolve().await?;
    let invoices = invoices.invoices();

    let invoice = invoices.create_for(15000.0, Some("Order #5"), true).await?;
    assert_eq!(invoice.status, Some(InvoiceStatus::Open));
    assert_eq!(invoice.amount, Some(15000.0));
    byl.assert_invoice_created(|body| {
        body == &json!({ "amount": 15000.0, "description": "Order #5", "auto_advance": true })
    });

    let found = invoices.find_by_client_reference_id("order/5 x").await?;
    assert_eq!(found.client_reference_id.as_deref(), Some("order/5 x"));
    byl.assert_sent("GET", "invoices/by-client-reference-id/order%2F5%20x");

    assert!(invoices.void(5).await?.is_void());
    assert_eq!(invoices.delete(5).await?.id, Some(5));
    byl.assert_sent("POST", "invoices/5/void")
        .assert_sent("DELETE", "invoices/5");

    byl.respond_with_error("GET", "invoices/by-client-reference-id/*", 404, json!({}));
    assert!(invoices.find_by_client_reference_id_or_none("missing").await?.is_none());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn customers(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let client = Byl::resolve().await?;

    let customer = client
        .customers()
        .upsert(NewCustomer {
            email: Some("bat@example.mn".into()),
            client_reference_id: Some("team_1".into()),
            ..NewCustomer::default()
        })
        .await?;

    assert_eq!(customer.email.as_deref(), Some("bat@example.mn"));
    assert_eq!(customer.client_reference_id.as_deref(), Some("team_1"));
    byl.assert_customer_created(|body| body == &json!({ "email": "bat@example.mn", "client_reference_id": "team_1" }));

    byl.respond(
        "GET",
        "customers/12",
        factories::customer(json!({ "id": 12, "subscriptions": [factories::subscription(json!({}))] })),
    );
    let customer = client.customers().find(12).await?;
    assert!(customer.is_subscribed());
    assert!(customer.subscription_for_lookup_key("starter_monthly").is_some());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn checkouts_from_the_builder(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();

    let checkout = Byl::resolve()
        .await?
        .checkouts()
        .builder()
        .success_url("https://example.com/done")
        .add_price("starter_monthly", 3)
        .add_price(17, 1)
        .add_price_data(15000.0, "Shoes", 2, None)
        .discount(1000.0, "Welcome")
        .custom_field(byl_laravel::CustomField::dropdown("Size", ["S", "M"]).key("size"))
        .customer(12)
        .subscription(4)
        .create()
        .await?;

    assert!(
        checkout
            .url
            .as_deref()
            .is_some_and(|url| url.starts_with("https://byl.mn/h/checkout/"))
    );
    byl.assert_checkout_created(|body| {
        body == &json!({
            "success_url": "https://example.com/done",
            "customer_id": 12,
            "subscription_id": 4,
            "items": [
                { "price": "starter_monthly", "quantity": 3 },
                { "price_id": 17, "quantity": 1 },
                { "price_data": { "unit_amount": 15000.0, "product_data": { "name": "Shoes" } }, "quantity": 2 },
            ],
            "discounts": [{ "amount": 1000.0, "description": "Welcome" }],
            "custom_fields": [{
                "key": "size",
                "label": "Size",
                "type": "dropdown",
                "optional": false,
                "dropdown": { "options": [{ "label": "S" }, { "label": "M" }] },
            }],
        })
    });

    Ok(())
}

#[laravel::test(app = common::create)]
async fn subscriptions(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let client = Byl::resolve().await?;
    let subscriptions = client.subscriptions();

    let trial = subscriptions.start_trial(12, "starter_monthly", 7).await?;
    assert!(trial.on_trial());
    assert_eq!(trial.lookup_key.as_deref(), Some("starter_monthly"));
    byl.assert_trial_started(|body| body == &json!({ "customer_id": 12, "price": "starter_monthly", "trial_days": 7 }));

    assert!(subscriptions.cancel(4).await?.cancel_requested());
    assert!(subscriptions.cancel_now(4).await?.is_canceled());
    byl.assert_sent_where("POST", "subscriptions/4/cancel", |body| {
        body == &json!({ "mode": "immediately" })
    });
    assert!(subscriptions.resume(4).await?.canceled_at.is_none());
    byl.assert_subscription_resumed(4);

    let scheduled = subscriptions.schedule(4, "99").await?;
    assert!(scheduled.has_scheduled_price());
    byl.assert_sent_where("POST", "subscriptions/4/schedule", |body| {
        body == &json!({ "price_id": 99 })
    });
    subscriptions.cancel_schedule(4).await?;
    byl.assert_schedule_canceled(4);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn listing_every_page(_app: Application) -> laravel::Result<()> {
    let page = |page: i64, status: &str| {
        json!({
            "data": [factories::subscription(json!({ "id": page, "status": status }))],
            "meta": { "current_page": page, "last_page": 2, "per_page": 1, "total": 2 },
        })
    };
    let http = client::fake()
        .with("*/subscriptions?*page=1*", page(1, "active"))
        .with("*/subscriptions?*page=2*", page(2, "canceled"));

    let filters = SubscriptionFilters {
        status: Some(SubscriptionStatus::Active),
        ..SubscriptionFilters::default()
    };
    let all: Vec<Subscription> = Byl::resolve().await?.subscriptions().all(&filters).await?;

    assert_eq!(all.iter().map(|s| s.id).collect::<Vec<_>>(), [Some(1), Some(2)]);
    http.assert_sent_count(2);
    http.assert_sent(|request| request.url().contains("status=active"));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn payments_and_bank_transfers(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let client = Byl::resolve().await?;

    let created = client.payments().create(71, PaymentMethodType::Qpay).await?;
    assert_eq!(created.qr_text().as_deref(), Some("fake-qr-text"));
    assert!(created.payment.is_for_invoice());
    byl.assert_payment_created(|body| body == &json!({ "invoice_id": 71, "method": "qpay" }));

    let paid = client
        .payments()
        .confirm_bank_transfer("abc-1", 150000.0, false)
        .await?;
    assert!(paid.is_paid());
    byl.assert_bank_transfer_confirmed("abc-1");

    let rejected = client.payments().reject_bank_transfer("abc-1", "Never arrived").await?;
    assert!(!rejected.is_paid());
    byl.assert_bank_transfer_rejected("abc-1");

    let session = client.billing_portal().create_session(12).await?;
    assert!(!session.is_expired());
    byl.assert_portal_session_created(|body| body == &json!({ "customer_id": 12 }));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn errors_carry_what_byl_said(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let client = Byl::resolve().await?;

    byl.respond_with_error("GET", "invoices/1", 404, json!({}));
    assert!(client.invoices().find(1).await.unwrap_err().is_not_found());

    byl.respond_with_error(
        "POST",
        "checkouts",
        422,
        json!({ "message": "The price is invalid.", "errors": { "items.0.price_id": ["The price is invalid."] } }),
    );
    let error = client.checkouts().create(json!({})).await.unwrap_err();
    assert!(error.is_validation());
    assert!(error.is_invalid("items.0.price_id"));
    assert_eq!(error.first_error(), Some("The price is invalid."));
    assert_eq!(error.to_string(), "Byl responded 422: The price is invalid.");

    byl.respond_with_error(
        "POST",
        "subscriptions/4/cancel",
        409,
        json!({ "message": "Canceled.", "error": "already_canceled" }),
    );
    let error = client.subscriptions().cancel(4).await.unwrap_err();
    assert!(error.is_conflict());
    assert_eq!(error.code(), Some("already_canceled"));

    Ok(())
}

fn retrying() -> Application {
    common::configure().with_env("BYL_RETRY_TIMES", "3").create()
}

#[laravel::test(app = retrying)]
async fn reads_are_retried_and_writes_only_when_byl_did_nothing(_app: Application) -> laravel::Result<()> {
    let http = client::fake()
        .with(
            "*/invoices/1",
            client::sequence()
                .push(client::failed_connection())
                .push(503)
                .push(json!({ "data": { "id": 1 } })),
        )
        .with(
            "*/checkouts",
            client::sequence()
                .push(client::failed_connection())
                .when_empty(json!({ "data": { "id": 2 } })),
        );
    let byl = Byl::resolve().await?;

    assert_eq!(byl.invoices().find(1).await?.id, Some(1));
    assert!(byl.checkouts().create(json!({})).await.unwrap_err().is_connection());
    http.assert_sent_count(4);

    Ok(())
}
