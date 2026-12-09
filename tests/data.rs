use byl_laravel::data::{Checkout, Invoice, Subscription};
use byl_laravel::enums::{CheckoutStatus, SubscriptionStatus};
use byl_laravel::testing::factories;
use serde_json::json;

#[test]
fn decimals_arrive_as_strings_and_dates_in_several_forms() {
    let invoice = Invoice::from_value(&json!({
        "id": "71",
        "amount": "150000.000000000000",
        "status": "paid",
        "due_date": "2026-12-31",
        "created_at": "2026-12-01 08:30:00",
        "updated_at": "2026-12-01T08:30:00+08:00",
    }));

    assert_eq!(invoice.id, Some(71));
    assert_eq!(invoice.amount, Some(150000.0));
    assert!(invoice.is_paid());
    assert_eq!(
        invoice.due_date.map(|at| at.to_string()).as_deref(),
        Some("2026-12-31T00:00:00Z")
    );
    assert_eq!(
        invoice.created_at.map(|at| at.to_string()).as_deref(),
        Some("2026-12-01T08:30:00Z")
    );
    assert_eq!(
        invoice.updated_at.map(|at| at.to_string()).as_deref(),
        Some("2026-12-01T00:30:00Z")
    );
}

#[test]
fn a_subscription_reads_its_price_product_and_customer() {
    let subscription = Subscription::from_value(&factories::subscription(json!({ "status": "past_due" })));

    assert_eq!(subscription.status, Some(SubscriptionStatus::PastDue));
    assert_eq!(
        (subscription.price_id, subscription.product_id, subscription.customer_id),
        (Some(3), Some(7), Some(12))
    );
    assert_eq!(subscription.lookup_key.as_deref(), Some("starter_monthly"));
    assert!(subscription.is_entitled() && subscription.is_past_due());
    assert!(
        subscription
            .days_until_period_end()
            .is_some_and(|days| (29..=30).contains(&days))
    );
}

#[test]
fn byl_s_entitled_wins_over_the_status() {
    let mut value = factories::subscription(json!({ "status": "past_due" }));
    value["entitled"] = json!(false);

    assert!(!Subscription::from_value(&value).is_entitled());
}

#[test]
fn unknown_values_and_missing_fields_read_as_none() {
    let subscription = Subscription::from_value(&json!({ "id": 4, "status": "paused", "price": null }));

    assert_eq!(subscription.id, Some(4));
    assert_eq!(subscription.status, None);
    assert_eq!(subscription.price_id, None);
    assert!(!subscription.is_entitled());
}

#[test]
fn a_checkout_keeps_its_raw_json() {
    let value = factories::completed_checkout(json!({ "id": 9, "extra": { "a": 1 } }));
    let checkout = Checkout::from_value(&value);

    assert_eq!(checkout.status, Some(CheckoutStatus::Complete));
    assert_eq!(checkout.items.len(), 1);
    assert_eq!(checkout.amount_total, Some(1000.0));
    assert_eq!(checkout.get("extra.a"), Some(&json!(1)));
    assert_eq!(serde_json::to_value(&checkout).unwrap(), value);
}
