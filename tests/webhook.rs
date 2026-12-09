mod common;

use common::Account;
use laravel::testing::prelude::*;
use laravel::{event, queue};
use laravel_byl::billing::{Billable, SyncSubscription};
use laravel_byl::enums::WebhookEventType;
use laravel_byl::events::{InvoicePaid, ProductStockLow, SubscriptionUpdated, WebhookReceived};
use laravel_byl::testing::{self, FakeWebhook, factories};
use laravel_byl::webhook::{sign, verify};
use serde_json::json;

#[test]
fn signatures_are_hex_hmac_sha256_of_the_body() {
    let signature = sign(b"{\"id\":1}", "secret");

    assert_eq!(signature.len(), 64);
    assert!(verify(b"{\"id\":1}", &signature, "secret"));
    assert!(!verify(b"{\"id\":2}", &signature, "secret"));
    assert!(!verify(b"{\"id\":1}", &signature, "other"));
    assert!(!verify(b"{\"id\":1}", "zz", "secret"));
    assert!(!verify(b"{\"id\":1}", &sign(b"{\"id\":1}", ""), ""));
}

#[laravel::test(app = common::create_unconfigured)]
async fn without_byl_there_is_no_webhook(app: Application) {
    let events = event::fake();

    FakeWebhook::invoice_paid(json!({})).send(&app).await.assert_not_found();

    events.assert_nothing_dispatched();
}

#[laravel::test(app = common::create)]
async fn a_bad_signature_is_refused(app: Application) {
    let events = event::fake();
    let webhook = FakeWebhook::invoice_paid(json!({}));

    for signature in [String::new(), "zz".to_owned(), webhook.signature_with("another secret")] {
        app.post("/byl/webhook")
            .header("content-type", "application/json")
            .header("byl-signature", signature)
            .body(webhook.body())
            .await
            .assert_unauthorized();
    }

    events.assert_nothing_dispatched();
}

#[laravel::test(app = common::create)]
async fn an_oversized_body_is_refused(app: Application) {
    let webhook = FakeWebhook::make("invoice.paid", "invoice", json!({ "padding": "x".repeat(70 * 1024) }));

    assert_eq!(webhook.send(&app).await.status(), 413);
}

#[laravel::test(app = common::create)]
async fn an_event_dispatches_its_typed_event(app: Application) {
    let events = event::fake();

    FakeWebhook::invoice_paid(json!({ "id": 71, "amount": "500.00" }))
        .send(&app)
        .await
        .assert_ok()
        .assert_json(json!({ "received": true }));

    events.assert_dispatched_where::<WebhookReceived>(|received| received.event.event_type == "invoice.paid");
    events.assert_dispatched_where::<InvoicePaid>(|paid| {
        paid.invoice.id == Some(71) && paid.invoice.amount == Some(500.0) && paid.invoice.is_paid()
    });
}

#[laravel::test(app = common::create)]
async fn an_unknown_event_is_received_without_a_typed_one(app: Application) {
    let events = event::fake();

    FakeWebhook::make("invoice.refunded", "invoice", json!({ "id": 1 }))
        .send(&app)
        .await
        .assert_ok();

    events.assert_dispatched_times::<WebhookReceived>(1);
    events.assert_not_dispatched::<InvoicePaid>();
}

#[laravel::test(app = common::create)]
async fn stock_low_carries_what_is_left(app: Application) {
    let events = event::fake();

    FakeWebhook::product_stock_low(json!({ "stock": -2 }))
        .send(&app)
        .await
        .assert_ok();

    events.assert_dispatched_where::<ProductStockLow>(|low| {
        low.remaining_stock == Some(-2) && low.product.name.as_deref() == Some("Starter")
    });
}

#[laravel::test(app = common::create)]
async fn a_subscription_event_queues_a_sync(app: Application) {
    let queue = queue::fake();

    FakeWebhook::subscription(WebhookEventType::SubscriptionUpdated, json!({ "id": 44 }))
        .send(&app)
        .await
        .assert_ok();

    queue.assert_pushed_where::<SyncSubscription>(|job| job.byl_id == 44);
}

#[laravel::test(app = common::create)]
async fn the_sync_writes_what_byl_says_now_not_the_event(app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    byl.respond(
        "GET",
        "subscriptions/44",
        factories::subscription_of("payer_5", json!({ "id": 44, "status": "past_due" })),
    );
    let events = event::fake().only::<SubscriptionUpdated>();

    let webhook = FakeWebhook::subscription(
        WebhookEventType::SubscriptionUpdated,
        json!({ "id": 44, "status": "active", "customer": { "id": 12, "client_reference_id": "payer_5" } }),
    );
    webhook.send(&app).await.assert_ok();

    let account = Account { id: 5 };
    let subscription = account.byl_subscription(None).await?.expect("the copy");
    assert!(subscription.past_due());
    assert_eq!(subscription.byl_customer_id, Some(12));
    events.assert_dispatched_where::<SubscriptionUpdated>(|updated| updated.subscription.is_active());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_subscription_byl_lost_is_skipped(app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    byl.respond_with_error("GET", "subscriptions/44", 404, json!({}));

    FakeWebhook::subscription(WebhookEventType::SubscriptionUpdated, json!({ "id": 44 }))
        .send(&app)
        .await
        .assert_ok();

    assert!(Account { id: 5 }.byl_subscriptions().await?.is_empty());

    Ok(())
}

fn without_duplicates() -> Application {
    common::configure()
        .with_env("BYL_WEBHOOK_PREVENT_DUPLICATES", "true")
        .create()
}

#[laravel::test(app = without_duplicates)]
async fn a_resent_event_is_dispatched_once_when_asked(app: Application) {
    let events = event::fake();
    let webhook = FakeWebhook::invoice_paid(json!({})).with_event_id(501);

    webhook.send(&app).await.assert_ok();
    webhook
        .send(&app)
        .await
        .assert_ok()
        .assert_json(json!({ "received": true, "duplicate": true }));

    events.assert_dispatched_times::<InvoicePaid>(1);
}

fn custom_path() -> Application {
    common::configure().with_env("BYL_WEBHOOK_PATH", "/hooks/byl/").create()
}

#[laravel::test(app = custom_path)]
async fn the_path_is_configurable(app: Application) {
    let webhook = FakeWebhook::invoice_paid(json!({}));

    webhook.send_to(&app, "/hooks/byl").await.assert_ok();
    webhook.send(&app).await.assert_not_found();
}

#[laravel::test(app = common::create)]
async fn an_event_without_its_object_name_reads_it_from_its_type(app: Application) {
    let queue = queue::fake();
    let mut webhook = FakeWebhook::subscription(WebhookEventType::SubscriptionCanceled, json!({ "id": 45 })).payload();
    webhook.as_object_mut().expect("an object").remove("object");
    let body = webhook.to_string();

    app.post("/byl/webhook")
        .header("content-type", "application/json")
        .header("byl-signature", sign(body.as_bytes(), testing::WEBHOOK_SECRET))
        .body(body)
        .await
        .assert_ok();

    queue.assert_pushed_where::<SyncSubscription>(|job| job.byl_id == 45);
}
