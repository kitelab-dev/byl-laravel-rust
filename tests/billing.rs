mod common;

use common::Account;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel_byl::billing::{self, Billable, Subscription};
use laravel_byl::enums::SubscriptionStatus;
use laravel_byl::testing::{self, factories};
use laravel_byl::{PriceRef, data};
use serde_json::{Value, json};

fn remote(value: Value) -> data::Subscription {
    data::Subscription::from_value(&value)
}

async fn subscribe(account: &Account, overrides: Value) -> laravel::Result<Subscription> {
    let remote = remote(factories::subscription(overrides));

    Ok(account.record_byl_subscription(&remote).await?.expect("recorded"))
}

#[laravel::test(app = common::create)]
async fn a_recorded_subscription_grants_access(_app: Application) -> laravel::Result<()> {
    let account = Account { id: 1 };
    assert!(!account.subscribed(None).await?);

    let subscription = subscribe(&account, json!({ "id": 4 })).await?;

    assert_eq!(subscription.byl_id, 4);
    assert_eq!(subscription.billable_type, "account");
    assert_eq!(subscription.lookup_key.as_deref(), Some("starter_monthly"));
    assert_eq!(
        (
            subscription.byl_customer_id,
            subscription.product_id,
            subscription.price_id
        ),
        (Some(12), Some(7), Some(3))
    );
    assert!(account.subscribed(None).await?);
    assert!(account.subscribed(Some("starter_monthly".into())).await?);
    assert!(account.subscribed(Some(PriceRef::Id(3))).await?);
    assert!(!account.subscribed(Some("pro_monthly".into())).await?);
    assert!(account.subscribed_to_product(7).await?);
    assert!(!Account { id: 2 }.subscribed(None).await?);
    assert_eq!(account.byl_customer_id().await?, Some(12));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn states(_app: Application) -> laravel::Result<()> {
    let account = Account { id: 1 };

    let trial = subscribe(
        &account,
        json!({ "id": 1, "status": "trialing", "trial_ends_at": "2099-01-01T00:00:00Z" }),
    )
    .await?;
    assert!(trial.on_trial() && trial.valid());
    assert!(account.on_trial(None).await?);

    let grace = subscribe(&account, json!({ "id": 2, "canceled_at": "2026-01-01T00:00:00Z" })).await?;
    assert!(grace.on_grace_period() && grace.valid());

    let past_due = subscribe(&account, json!({ "id": 3, "status": "past_due" })).await?;
    assert!(past_due.past_due() && past_due.valid());

    let ended = subscribe(&Account { id: 2 }, json!({ "id": 5, "status": "canceled" })).await?;
    assert!(ended.ended() && !ended.valid());
    assert!(Account { id: 2 }.subscription_ended(None).await?);
    assert!(!account.subscription_ended(None).await?);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_older_fetch_never_overwrites_a_newer_one(_app: Application) -> laravel::Result<()> {
    let key = Account { id: 1 }.billable_key();
    let now = laravel::now().timestamp();
    let active = remote(factories::subscription(json!({ "id": 4, "status": "active" })));
    let past_due = remote(factories::subscription(json!({ "id": 4, "status": "past_due" })));

    billing::record(&key, &past_due, now).await?;
    let copy = billing::record(&key, &active, now - 1.minute())
        .await?
        .expect("the copy");

    assert_eq!(copy.status, SubscriptionStatus::PastDue);
    let copy = billing::record(&key, &active, now + 1.minute())
        .await?
        .expect("the copy");
    assert_eq!(copy.status, SubscriptionStatus::Active);
    assert_eq!(Subscription::query().count().await?, 1);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_missing_lookup_key_keeps_the_known_one_for_the_same_price(_app: Application) -> laravel::Result<()> {
    let account = Account { id: 1 };
    subscribe(&account, json!({ "id": 4 })).await?;

    let mut without_key = factories::subscription(json!({ "id": 4, "status": "past_due" }));
    without_key["price"]["lookup_key"] = Value::Null;
    let copy = account
        .record_byl_subscription(&remote(without_key))
        .await?
        .expect("the copy");

    assert_eq!(copy.lookup_key.as_deref(), Some("starter_monthly"));
    assert!(copy.past_due());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn sync_writes_to_the_resolved_payer(_app: Application) -> laravel::Result<()> {
    let now = laravel::now().timestamp();

    let found = billing::sync(
        &remote(factories::subscription_of("payer_7", json!({ "id": 4 }))),
        now,
        false,
    )
    .await?;
    assert_eq!(found.map(|copy| copy.billable_id), Some(7));

    let unknown = billing::sync(
        &remote(factories::subscription_of("someone", json!({ "id": 5 }))),
        now,
        false,
    )
    .await?;
    assert!(unknown.is_none());
    assert_eq!(Subscription::query().count().await?, 1);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn orphans_are_canceled_only_when_asked(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let now = laravel::now().timestamp();
    let orphan = remote(factories::subscription_of("payer_901", json!({ "id": 9 })));

    billing::sync(&orphan, now, false).await?;
    byl.assert_nothing_sent();

    billing::sync(&orphan, now, true).await?;
    byl.assert_sent_where("POST", "subscriptions/9/cancel", |body| body["mode"] == "immediately");

    let ended = remote(factories::subscription_of(
        "payer_901",
        json!({ "id": 10, "status": "canceled" }),
    ));
    billing::sync(&ended, now, true).await?;
    byl.assert_not_sent("POST", "subscriptions/10/cancel");

    byl.respond_with_error(
        "POST",
        "subscriptions/9/cancel",
        409,
        json!({ "message": "Already canceled." }),
    );
    billing::sync(&orphan, now, true).await?;
    assert_eq!(Subscription::query().count().await?, 0);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_deleted_payers_other_products_are_left_alone(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let another_product = json!({ "id": 11, "price": { "id": 8, "lookup_key": "coaching_monthly" } });
    let orphan = remote(factories::subscription_of("payer_901", another_product));

    billing::sync(&orphan, laravel::now().timestamp(), true).await?;

    byl.assert_nothing_sent();

    Ok(())
}

#[laravel::test(app = common::create_without_cancels)]
async fn no_orphan_is_canceled_until_the_resolver_allows_it(app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    byl.respond_with(
        "GET",
        "subscriptions",
        200,
        json!({
            "data": [
                factories::subscription_of("payer_1", json!({ "id": 1 })),
                factories::subscription_of("payer_901", json!({ "id": 2 })),
            ],
            "meta": { "last_page": 1 },
        }),
    );

    app.command("byl:sync-subscriptions --cancel-orphans")
        .await
        .assert_successful()
        .assert_error_output_contains("Synced 2 subscriptions");

    assert!(Account { id: 1 }.subscribed(None).await?);
    assert!(byl.recorded(Some("POST"), None).is_empty());

    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_command_syncs_every_page(app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    byl.respond_with(
        "GET",
        "subscriptions",
        200,
        json!({
            "data": [
                factories::subscription_of("payer_1", json!({ "id": 1 })),
                factories::subscription_of("payer_901", json!({ "id": 2 })),
            ],
            "meta": { "last_page": 1 },
        }),
    );

    app.command("byl:sync-subscriptions")
        .await
        .assert_successful()
        .assert_error_output_contains("Synced 2 subscriptions");

    assert!(Account { id: 1 }.subscribed(None).await?);
    byl.assert_not_sent("POST", "subscriptions/2/cancel");

    app.command("byl:sync-subscriptions --cancel-orphans")
        .await
        .assert_successful();
    byl.assert_subscription_canceled(2);

    Ok(())
}

#[laravel::test(app = common::create_unconfigured)]
async fn the_command_needs_byl(app: Application) {
    app.command("byl:sync-subscriptions")
        .await
        .assert_failed()
        .assert_error_output_contains("Byl is not configured");
}

#[laravel::test(app = common::create)]
async fn sync_from_byl_pulls_the_payers_subscriptions(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    byl.respond(
        "GET",
        "customers/by-client-reference-id/payer_3",
        factories::customer(json!({ "id": 33, "client_reference_id": "payer_3" })),
    );
    byl.respond_with(
        "GET",
        "subscriptions",
        200,
        json!({
            "data": [factories::subscription(json!({ "id": 8, "customer": { "id": 33 } }))],
            "meta": { "current_page": 1, "last_page": 1, "per_page": 25, "total": 1 },
        }),
    );

    let synced = Account { id: 3 }.sync_byl_subscriptions().await?;

    assert_eq!(synced.len(), 1);
    assert_eq!(synced[0].byl_customer_id, Some(33));
    byl.assert_sent_where("GET", "subscriptions", |query| query["customer_id"] == "33");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn new_subscriptions_go_through_a_checkout_or_a_trial(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let account = Account { id: 4 };

    let checkout = account
        .new_subscription("pro_monthly")
        .cycles(3)
        .success_url("https://example.com/billing")
        .checkout()
        .await?;

    assert!(checkout.url.is_some());
    byl.assert_customer_created(|body| {
        body == &json!({ "client_reference_id": "payer_4", "name": "Account 4", "email": "account4@example.com" })
    });
    byl.assert_checkout_created(|body| {
        body["items"] == json!([{ "price": "pro_monthly", "quantity": 3 }])
            && body["success_url"] == "https://example.com/billing"
            && body["customer_id"].is_i64()
    });

    let trial = account
        .new_subscription("pro_monthly")
        .start_trial(7)
        .await?
        .expect("the trial");
    assert!(trial.on_trial());
    assert_eq!(trial.lookup_key.as_deref(), Some("pro_monthly"));
    assert!(account.subscribed(Some("pro_monthly".into())).await?);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_known_customer_is_not_created_again(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let account = Account { id: 1 };
    subscribe(&account, json!({ "id": 4 })).await?;

    account.billing_portal_url().await?;
    account.invoice_for(5000.0, Some("Setup")).await?;

    byl.assert_not_sent("POST", "customers");
    byl.assert_portal_session_created(|body| body == &json!({ "customer_id": 12 }));
    byl.assert_invoice_created(|body| body == &json!({ "amount": 5000.0, "description": "Setup", "customer_id": 12 }));

    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_billing_portal_without_a_url_is_an_error(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let account = Account { id: 1 };
    subscribe(&account, json!({ "id": 4 })).await?;

    for session in [json!({}), json!({ "url": "" })] {
        byl.respond("POST", "billing-portal/sessions", session);

        let error = account.billing_portal_url().await.expect_err("no URL");

        assert_eq!(error.status(), 502);
    }

    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_subscription_changes_through_byl(_app: Application) -> laravel::Result<()> {
    let byl = testing::fake();
    let mut subscription = subscribe(&Account { id: 1 }, json!({ "id": 4 })).await?;

    subscription.cancel().await?;
    assert!(subscription.on_grace_period());
    subscription.resume().await?;
    assert!(subscription.canceled_at.is_none());
    subscription.cancel_now().await?;
    assert!(subscription.ended());
    byl.assert_subscription_canceled(4).assert_subscription_resumed(4);

    let stored = Subscription::query()
        .filter(Subscription::byl_id.eq(4))
        .first()
        .await?
        .expect("the row");
    assert_eq!(stored.status, SubscriptionStatus::Canceled);

    subscription.swap_at_period_end("basic_monthly").await?;
    byl.assert_sent_where("POST", "subscriptions/4/schedule", |body| {
        body == &json!({ "price": "basic_monthly" })
    });

    subscription.renew_checkout(2).await?;
    byl.assert_checkout_created(|body| body["subscription_id"] == 4 && body["items"][0]["quantity"] == 2);

    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_middleware_needs_a_subscription(app: Application) -> laravel::Result<()> {
    app.get("/dashboard").await.assert_forbidden();
    app.get("/dashboard").header("x-account", "1").await.assert_forbidden();
    app.get("/dashboard")
        .header("x-account", "1")
        .header("accept", "application/json")
        .await
        .assert_forbidden()
        .assert_json(json!({ "message": "Энэ хуудсанд хандахын тулд захиалга шаардлагатай." }));

    subscribe(&Account { id: 1 }, json!({ "id": 4 })).await?;

    app.get("/dashboard").header("x-account", "1").await.assert_ok();
    app.get("/pro").header("x-account", "1").await.assert_forbidden();

    Ok(())
}

fn redirecting() -> Application {
    common::configure()
        .with_env("BYL_SUBSCRIBED_REDIRECT", "/pricing")
        .create()
}

#[laravel::test(app = redirecting)]
async fn the_middleware_can_redirect(app: Application) {
    app.get("/dashboard")
        .header("x-account", "1")
        .await
        .assert_redirect_to("/pricing");
}
