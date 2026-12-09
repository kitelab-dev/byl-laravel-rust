//! Test helpers, behind the `testing` feature: a fake Byl API that answers every endpoint with a
//! realistic body and records the requests, factories for Byl's JSON, and signed webhooks.
//!
//! ```ignore
//! let app = configure().with_envs(byl_laravel::testing::ENV).create();
//! let byl = byl_laravel::testing::fake();
//!
//! app.post("/teams/1/checkout").await.assert_redirect();
//!
//! byl.assert_checkout_created(|body| body["items"][0]["price"] == "starter_monthly");
//! ```

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use laravel::http::client::{self, FakeHandler, HttpFake, Request};
use laravel::time::ToSpan;
use serde_json::{Map, Value, json};

use crate::enums::WebhookEventType;
use crate::webhook::{SIGNATURE_HEADER, sign};

pub const TOKEN: &str = "byl-test-token";
pub const PROJECT_ID: &str = "1";
pub const WEBHOOK_SECRET: &str = "byl-test-webhook-secret";

/// The environment that turns Byl on in a test application, without retries:
/// `.with_envs(byl_laravel::testing::ENV)`.
pub const ENV: [(&str, &str); 4] = [
    ("BYL_TOKEN", TOKEN),
    ("BYL_PROJECT_ID", PROJECT_ID),
    ("BYL_WEBHOOK_SECRET", WEBHOOK_SECRET),
    ("BYL_RETRY_TIMES", "1"),
];

/// Fakes Byl's API in this test. Keep the handle alive while the test runs.
pub fn fake() -> BylFake {
    BylFake::on(client::fake())
}

/// A request the application sent to Byl.
#[derive(Clone, Debug)]
pub struct Recorded {
    pub method: String,
    /// The path after the project, without the query: `subscriptions/4/cancel`.
    pub path: String,
    pub project_id: String,
    pub url: String,
    /// The JSON body, or the query of a `GET`.
    pub payload: Value,
}

struct Stub {
    method: String,
    path: String,
    status: u16,
    body: Value,
}

#[derive(Default)]
struct State {
    stubs: Vec<Stub>,
    sequence: AtomicI64,
}

/// The fake from [`fake`]. Stubs added with [`respond`](Self::respond) win over the defaults,
/// the latest first.
pub struct BylFake {
    http: HttpFake,
    state: Arc<Mutex<State>>,
}

impl BylFake {
    /// Fakes Byl on an HTTP fake of your own, which may fake other hosts too.
    pub fn on(http: HttpFake) -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let handler_state = Arc::clone(&state);
        let handler = move |request: &Request| -> FakeHandler { respond(&handler_state, request) };

        Self {
            http: http.with("/api/v1/projects/*", handler),
            state,
        }
    }

    /// The underlying HTTP fake.
    pub fn http(&self) -> &HttpFake {
        &self.http
    }

    /// Answers `method path` (`*` matches anything) with `{ "data": data }`.
    pub fn respond(&self, method: &str, path: &str, data: Value) -> &Self {
        self.respond_with(method, path, 200, json!({ "data": data }))
    }

    /// Answers `method path` with this status and whole body.
    pub fn respond_with(&self, method: &str, path: &str, status: u16, body: Value) -> &Self {
        self.state.lock().expect("the fake's state").stubs.insert(
            0,
            Stub {
                method: method.to_uppercase(),
                path: path.trim_matches('/').to_owned(),
                status,
                body,
            },
        );
        self
    }

    /// Answers `method path` with an error status, and Byl's `{ "message" }` unless `body` has one.
    pub fn respond_with_error(&self, method: &str, path: &str, status: u16, body: Value) -> &Self {
        let body = match body {
            Value::Object(map) if !map.is_empty() => Value::Object(map),
            _ => json!({ "message": "Byl API error." }),
        };

        self.respond_with(method, path, status, body)
    }

    /// The requests sent to Byl, filtered by method and path pattern when given.
    pub fn recorded(&self, method: Option<&str>, path: Option<&str>) -> Vec<Recorded> {
        self.http
            .sent()
            .iter()
            .filter_map(record)
            .filter(|record| method.is_none_or(|method| record.method.eq_ignore_ascii_case(method)))
            .filter(|record| path.is_none_or(|path| matches(path.trim_matches('/'), &record.path)))
            .collect()
    }

    #[track_caller]
    pub fn assert_sent(&self, method: &str, path: &str) -> &Self {
        self.assert_sent_where(method, path, |_| true)
    }

    /// Asserts a request to `method path` whose payload passes `check`.
    #[track_caller]
    pub fn assert_sent_where(&self, method: &str, path: &str, check: impl Fn(&Value) -> bool) -> &Self {
        let sent = self.recorded(Some(method), Some(path));
        assert!(
            sent.iter().any(|record| check(&record.payload)),
            "Byl got no matching [{method} {path}] request; it got: {:?}",
            self.summary()
        );
        self
    }

    #[track_caller]
    pub fn assert_not_sent(&self, method: &str, path: &str) -> &Self {
        assert!(
            self.recorded(Some(method), Some(path)).is_empty(),
            "Byl got a [{method} {path}] request"
        );
        self
    }

    #[track_caller]
    pub fn assert_nothing_sent(&self) -> &Self {
        assert!(self.summary().is_empty(), "Byl got requests: {:?}", self.summary());
        self
    }

    #[track_caller]
    pub fn assert_sent_count(&self, count: usize) -> &Self {
        assert_eq!(
            self.recorded(None, None).len(),
            count,
            "requests to Byl: {:?}",
            self.summary()
        );
        self
    }

    /// Asserts a request to `method path` of another project.
    #[track_caller]
    pub fn assert_sent_for_project(&self, project_id: &str, method: &str, path: &str) -> &Self {
        assert!(
            self.recorded(Some(method), Some(path))
                .iter()
                .any(|record| record.project_id == project_id),
            "Byl got no [{method} {path}] request for project {project_id}"
        );
        self
    }

    #[track_caller]
    pub fn assert_invoice_created(&self, check: impl Fn(&Value) -> bool) -> &Self {
        self.assert_sent_where("POST", "invoices", check)
    }

    #[track_caller]
    pub fn assert_checkout_created(&self, check: impl Fn(&Value) -> bool) -> &Self {
        self.assert_sent_where("POST", "checkouts", check)
    }

    #[track_caller]
    pub fn assert_customer_created(&self, check: impl Fn(&Value) -> bool) -> &Self {
        self.assert_sent_where("POST", "customers", check)
    }

    #[track_caller]
    pub fn assert_trial_started(&self, check: impl Fn(&Value) -> bool) -> &Self {
        self.assert_sent_where("POST", "subscriptions", check)
    }

    #[track_caller]
    pub fn assert_subscription_canceled(&self, id: i64) -> &Self {
        self.assert_sent("POST", &format!("subscriptions/{id}/cancel"))
    }

    #[track_caller]
    pub fn assert_subscription_resumed(&self, id: i64) -> &Self {
        self.assert_sent("POST", &format!("subscriptions/{id}/resume"))
    }

    #[track_caller]
    pub fn assert_price_scheduled(&self, id: i64) -> &Self {
        self.assert_sent("POST", &format!("subscriptions/{id}/schedule"))
    }

    #[track_caller]
    pub fn assert_schedule_canceled(&self, id: i64) -> &Self {
        self.assert_sent("DELETE", &format!("subscriptions/{id}/schedule"))
    }

    #[track_caller]
    pub fn assert_payment_created(&self, check: impl Fn(&Value) -> bool) -> &Self {
        self.assert_sent_where("POST", "payments", check)
    }

    #[track_caller]
    pub fn assert_bank_transfer_confirmed(&self, payment_id: &str) -> &Self {
        self.assert_sent("POST", &format!("payments/{payment_id}/bank-transfer/confirm"))
    }

    #[track_caller]
    pub fn assert_bank_transfer_rejected(&self, payment_id: &str) -> &Self {
        self.assert_sent("POST", &format!("payments/{payment_id}/bank-transfer/reject"))
    }

    #[track_caller]
    pub fn assert_portal_session_created(&self, check: impl Fn(&Value) -> bool) -> &Self {
        self.assert_sent_where("POST", "billing-portal/sessions", check)
    }

    fn summary(&self) -> Vec<String> {
        self.recorded(None, None)
            .iter()
            .map(|record| format!("{} {}", record.method, record.path))
            .collect()
    }
}

fn record(request: &Request) -> Option<Recorded> {
    let url = request.url();
    let (_, rest) = url.split_once("/api/v1/projects/")?;
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (project_id, path) = rest.split_once('/').unwrap_or((rest, ""));
    let payload = match request.body() {
        [] => query(url),
        _ => request.data(),
    };

    Some(Recorded {
        method: request.method().as_str().to_owned(),
        path: path.trim_matches('/').to_owned(),
        project_id: project_id.to_owned(),
        url: url.to_owned(),
        payload,
    })
}

fn query(url: &str) -> Value {
    let Some((_, query)) = url.split_once('?') else {
        return json!({});
    };
    let pairs = query.split('&').map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (decode(key), Value::String(decode(&value.replace('+', " "))))
    });

    Value::Object(pairs.collect())
}

/// Whether `path` matches `pattern`, where `*` matches any run of characters.
fn matches(pattern: &str, path: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = path.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    if parts.is_empty() {
        return rest.is_empty();
    }
    for (index, part) in parts.iter().enumerate() {
        if index == parts.len() - 1 {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }

    true
}

fn respond(state: &Mutex<State>, request: &Request) -> FakeHandler {
    let Some(sent) = record(request) else {
        return client::response().status(404).into();
    };
    let state = state.lock().expect("the fake's state");
    if let Some(stub) = state
        .stubs
        .iter()
        .find(|stub| stub.method == sent.method && matches(&stub.path, &sent.path))
    {
        return client::response().status(stub.status).json(stub.body.clone()).into();
    }

    let next = || state.sequence.fetch_add(1, Ordering::Relaxed) + 1001;
    let (status, body) = default_response(&sent, next);

    client::response().status(status).json(body).into()
}

fn default_response(sent: &Recorded, next: impl Fn() -> i64) -> (u16, Value) {
    let segments: Vec<&str> = sent.path.split('/').collect();
    let id = |from_end: usize| {
        let segment = segments
            .get(segments.len().wrapping_sub(1 + from_end))
            .copied()
            .unwrap_or_default();
        segment.parse::<i64>().map_or_else(|_| json!(segment), |id| json!(id))
    };
    let reference = || decode(segments.last().copied().unwrap_or_default());
    let payload = &sent.payload;
    let data = |status: u16, value: Value| (status, json!({ "data": value }));

    match (sent.method.as_str(), segments.as_slice()) {
        ("POST", ["invoices"]) => data(201, factories::invoice(with_id(payload, next()))),
        ("GET", ["invoices", "by-client-reference-id", _]) => data(
            200,
            factories::invoice(json!({ "id": next(), "status": "open", "client_reference_id": reference() })),
        ),
        ("GET", ["invoices", _]) => data(200, factories::invoice(json!({ "id": id(0), "status": "open" }))),
        ("POST", ["invoices", _, "void"]) => data(200, factories::invoice(json!({ "id": id(1), "status": "void" }))),
        ("DELETE", ["invoices", _]) => data(200, json!({ "id": id(0), "deleted_at": now() })),
        ("POST", ["checkouts"]) => data(201, factories::created_checkout(next())),
        ("GET", ["checkouts", _]) => data(200, factories::checkout(json!({ "id": id(0) }))),
        ("POST", ["customers"]) => data(201, factories::customer(with_id(payload, next()))),
        ("GET", ["customers", "by-client-reference-id", _]) => data(
            200,
            factories::customer(json!({ "id": next(), "client_reference_id": reference() })),
        ),
        ("GET", ["customers", _]) => data(200, factories::customer(json!({ "id": id(0) }))),
        ("GET", ["subscriptions"]) => (
            200,
            json!({ "data": [], "meta": { "current_page": 1, "last_page": 1, "per_page": 25, "total": 0 } }),
        ),
        ("POST", ["subscriptions"]) => data(201, factories::trialing(with_id(payload, next()))),
        ("GET", ["subscriptions", _]) => data(200, factories::subscription(json!({ "id": id(0) }))),
        ("POST", ["subscriptions", _, "cancel"]) => {
            let mut overrides = json!({ "id": id(1), "canceled_at": now() });
            if payload["mode"] == "immediately" {
                overrides["status"] = json!("canceled");
            }
            data(200, factories::subscription(overrides))
        }
        ("POST", ["subscriptions", _, "resume"]) => data(
            200,
            factories::subscription(json!({ "id": id(1), "canceled_at": null })),
        ),
        ("POST", ["subscriptions", _, "schedule"]) => {
            let mut price = json!({});
            if let Some(price_id) = payload.get("price_id") {
                price["id"] = price_id.clone();
            }
            if let Some(lookup_key) = payload.get("price") {
                price["lookup_key"] = lookup_key.clone();
            }
            data(200, factories::with_scheduled_price(json!({ "id": id(1) }), price))
        }
        ("DELETE", ["subscriptions", _, "schedule"]) => data(200, factories::subscription(json!({ "id": id(1) }))),
        ("POST", ["payments"]) => (200, created_payment(payload)),
        ("POST", ["payments", _, "bank-transfer", "confirm"]) => {
            data(200, factories::paid_payment(json!({ "id": decode(segments[1]) })))
        }
        ("POST", ["payments", _, "bank-transfer", "reject"]) => data(
            200,
            factories::payment_awaiting_verification(json!({ "id": decode(segments[1]), "status": "failed" })),
        ),
        ("POST", ["billing-portal", "sessions"]) => data(
            201,
            json!({
                "url": format!("https://byl.mn/h/billing-portal/{}", next()),
                "expires_at": later(30.minutes()),
            }),
        ),
        _ => (
            404,
            json!({ "message": format!("BylFake has no default for [{} {}].", sent.method, sent.path) }),
        ),
    }
}

fn created_payment(payload: &Value) -> Value {
    let method = payload["method"].as_str().unwrap_or("qpay");
    let mut payment = factories::payment_for_invoice(json!({
        "id": "01a25409-5371-7204-8195-f72e983ae2f8",
        "driver": method,
        "payable": { "type": "invoice", "id": payload["invoice_id"] },
    }));
    if method != "bank_transfer" {
        payment["reference"] = Value::Null;
        payment["bank_name"] = Value::Null;
        payment["account_number"] = Value::Null;
    }

    json!({
        "data": payment,
        "redirect_url": (method == "golomt").then_some("https://ecommerce.golomtbank.com/payment/mn/fake"),
        "gateway_response": (method == "qpay").then(|| json!({
            "qr_text": "fake-qr-text",
            "qr_image": "ZmFrZS1xci1pbWFnZQ==",
            "urls": [],
        })),
    })
}

fn with_id(payload: &Value, id: i64) -> Value {
    let mut value = payload.clone();
    if !value.is_object() {
        value = json!({});
    }
    value["id"] = json!(id);
    value
}

fn decode(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(byte) = segment
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            decoded.push(byte);
            index += 3;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }

    String::from_utf8_lossy(&decoded).into_owned()
}

fn now() -> String {
    crate::now().to_string()
}

fn later(span: laravel::time::Span) -> String {
    crate::now()
        .to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
        .checked_add(span)
        .map_or_else(|_| now(), |at| at.timestamp().to_string())
}

fn earlier(span: laravel::time::Span) -> String {
    later(span.negate())
}

/// `base` with the fields of `overrides` replacing its own.
fn merge(mut base: Value, overrides: Value) -> Value {
    if let (Some(base), Value::Object(overrides)) = (base.as_object_mut(), overrides) {
        base.extend(overrides);
    }
    base
}

/// Byl's JSON for its objects, as its API and webhooks send them: amounts as strings, dates in
/// ISO 8601, the price, product and customer as objects of their own. Pass `json!({})` for the
/// defaults, or the fields to replace.
pub mod factories {
    use super::*;

    pub fn subscription(overrides: Value) -> Value {
        let mut subscription = merge(
            json!({
                "id": 4,
                "price": {
                    "id": 3,
                    "type": "recurring",
                    "lookup_key": "starter_monthly",
                    "unit_amount": 30000,
                    "recurring_interval": "month",
                    "recurring_interval_count": 1,
                    "metadata": {},
                },
                "status": "active",
                "is_test": false,
                "product": { "id": 7, "name": "Starter", "client_reference_id": null, "metadata": {} },
                "customer": {
                    "id": 12,
                    "name": "Bat-Erdene",
                    "email": "customer@example.mn",
                    "client_reference_id": null,
                },
                "created_at": earlier(30.days()),
                "project_id": 1,
                "updated_at": now(),
                "canceled_at": null,
                "trial_ends_at": null,
                "current_period_end": later(30.days()),
                "current_period_start": earlier(2.days()),
                "scheduled_price": null,
                "grace_ends_at": null,
            }),
            overrides,
        );
        if subscription.get("entitled").is_none_or(Value::is_null) {
            subscription["entitled"] = json!(subscription["status"] != "canceled");
        }

        subscription
    }

    /// A subscription of the customer with this `client_reference_id`, for the billing sync.
    pub fn subscription_of(client_reference_id: &str, overrides: Value) -> Value {
        let mut subscription = subscription(overrides);
        subscription["customer"]["client_reference_id"] = json!(client_reference_id);
        subscription
    }

    /// A trial, as starting one returns it; a lookup key given as `price` lands on the price.
    pub fn trialing(overrides: Value) -> Value {
        let mut overrides = overrides;
        let days = overrides["trial_days"].as_i64().unwrap_or(14);
        let lookup_key = overrides["price"].as_str().map(str::to_owned);
        if let Some(map) = overrides.as_object_mut() {
            map.remove("trial_days");
            map.remove("customer_id");
            map.remove("price_id");
            if lookup_key.is_some() {
                map.remove("price");
            }
        }
        let mut trial = subscription(merge(
            json!({
                "status": "trialing",
                "current_period_start": now(),
                "current_period_end": later(days.days()),
                "trial_ends_at": later(days.days()),
            }),
            overrides,
        ));
        if let Some(lookup_key) = lookup_key {
            trial["price"]["lookup_key"] = json!(lookup_key);
        }

        trial
    }

    pub fn with_scheduled_price(overrides: Value, price: Value) -> Value {
        let mut subscription = subscription(overrides);
        subscription["scheduled_price"] = merge(
            json!({
                "id": 5,
                "type": "recurring",
                "unit_amount": 20000,
                "recurring_interval": "month",
                "recurring_interval_count": 1,
                "lookup_key": "basic_monthly",
                "metadata": {},
                "product": subscription["product"].clone(),
                "starts_at": subscription["current_period_end"].clone(),
                "paid": false,
            }),
            price,
        );
        subscription
    }

    pub fn customer(overrides: Value) -> Value {
        let mut overrides = overrides;
        if let Some(map) = overrides.as_object_mut() {
            let keep = [
                "id",
                "name",
                "email",
                "phone",
                "client_reference_id",
                "subscriptions",
                "created_at",
                "updated_at",
            ];
            map.retain(|key, _| keep.contains(&key.as_str()));
        }

        merge(
            json!({
                "id": 12,
                "name": "Bat-Erdene",
                "email": "customer@example.mn",
                "phone": null,
                "client_reference_id": null,
                "created_at": now(),
                "updated_at": now(),
            }),
            overrides,
        )
    }

    pub fn invoice(overrides: Value) -> Value {
        let id = overrides["id"].as_i64().unwrap_or(5708);
        let status = match overrides["auto_advance"] {
            Value::Bool(false) => "draft",
            _ => "open",
        };
        let mut overrides = overrides;
        if let Some(map) = overrides.as_object_mut() {
            map.remove("auto_advance");
        }

        merge(
            json!({
                "id": id,
                "status": status,
                "amount": 10,
                "description": null,
                "client_reference_id": null,
                "customer_id": null,
                "number": format!("TEST-{id:04}"),
                "project_id": 1,
                "url": format!("https://byl.mn/h/invoice/{id}/XN3GbRBxTslkMCeDj10CJtqlHiPfcmZ8"),
                "due_date": later(1.days()),
                "created_at": now(),
                "updated_at": now(),
            }),
            overrides,
        )
    }

    /// What creating a checkout returns.
    pub fn created_checkout(id: i64) -> Value {
        json!({ "id": id, "url": format!("https://byl.mn/h/checkout/{id}/Yi7smBuk") })
    }

    pub fn checkout(overrides: Value) -> Value {
        let id = overrides["id"].as_i64().unwrap_or(13338);
        merge(
            json!({
                "id": id,
                "url": format!("https://byl.mn/h/checkout/{id}/Yi7smBuk"),
                "mode": "payment",
                "items": [],
                "status": "open",
                "customer": null,
                "is_guest": true,
                "created_at": now(),
                "expires_at": later(6.hours()),
                "project_id": 1,
                "updated_at": now(),
                "amount_total": "1000.000000000000",
                "coupon_codes": [],
                "phone_number": null,
                "customer_email": null,
                "amount_subtotal": "1000.000000000000",
                "subscription_id": null,
                "client_reference_id": null,
                "phone_number_collection": false,
                "delivery_address_collection": false,
            }),
            overrides,
        )
    }

    /// A paid checkout, as `checkout.completed` carries it.
    pub fn completed_checkout(overrides: Value) -> Value {
        checkout(merge(
            json!({
                "status": "complete",
                "is_guest": false,
                "customer": { "id": 12, "name": "Bat-Erdene", "client_reference_id": null },
                "customer_email": "customer@example.mn",
                "items": [{
                    "price": {
                        "id": 17,
                        "type": "recurring",
                        "lookup_key": "starter_monthly",
                        "unit_amount": 1000,
                        "recurring_interval": "month",
                        "recurring_interval_count": 1,
                    },
                    "product": { "id": 15, "name": "Product 1", "client_reference_id": null },
                    "quantity": 1,
                    "amount_unit": 1000,
                    "amount_total": 1000,
                    "amount_subtotal": 1000,
                    "adjustable_quantity": null,
                }],
            }),
            overrides,
        ))
    }

    /// A bank transfer waiting for the merchant (`pending`).
    pub fn payment(overrides: Value) -> Value {
        merge(
            json!({
                "id": "01a25409-5371-7204-8195-f72e983ae2f7",
                "project_id": 1,
                "status": "pending",
                "driver": "bank_transfer",
                "amount": "150000.000000000000",
                "description": "Order #1024",
                "reference": "482913",
                "bank_name": "Khan Bank",
                "account_number": "5001234567",
                "claimed_at": null,
                "expires_at": later(3.days()),
                "customer_email": null,
                "phone_number": null,
                "is_test": false,
                "created_at": now(),
                "payable": {
                    "type": "checkout",
                    "id": 13338,
                    "url": "https://byl.mn/h/checkout/13338/Yi7smBuk",
                    "status": "pending",
                },
            }),
            overrides,
        )
    }

    /// The payer reported the transfer; it waits for the merchant.
    pub fn payment_awaiting_verification(overrides: Value) -> Value {
        payment(merge(
            json!({ "status": "pending", "claimed_at": now(), "customer_email": "customer@example.mn" }),
            overrides,
        ))
    }

    /// The merchant confirmed the transfer.
    pub fn paid_payment(overrides: Value) -> Value {
        payment_awaiting_verification(merge(
            json!({
                "status": "paid",
                "payable": {
                    "type": "checkout",
                    "id": 13338,
                    "url": "https://byl.mn/h/checkout/13338/Yi7smBuk",
                    "status": "complete",
                },
            }),
            overrides,
        ))
    }

    pub fn payment_for_invoice(overrides: Value) -> Value {
        payment(merge(
            json!({
                "payable": {
                    "type": "invoice",
                    "id": 71,
                    "url": "https://byl.mn/h/invoice/71",
                    "status": "open",
                    "number": "INV-0071",
                },
            }),
            overrides,
        ))
    }
}

/// A webhook body signed as Byl signs it.
///
/// ```ignore
/// let webhook = FakeWebhook::invoice_paid(json!({ "id": 71 }));
/// webhook.send(&app).await.assert_ok();
/// ```
#[derive(Clone, Debug)]
pub struct FakeWebhook {
    payload: Map<String, Value>,
}

impl FakeWebhook {
    /// Any event: its type, what its object is, and the object.
    pub fn make(event_type: &str, object_type: &str, object: Value) -> Self {
        let payload = json!({
            "id": 87,
            "project_id": 1,
            "type": event_type,
            "object": object_type,
            "data": { "object": object },
            "created_at": now(),
            "updated_at": now(),
        });

        Self {
            payload: payload.as_object().cloned().unwrap_or_default(),
        }
    }

    pub fn invoice_paid(invoice: Value) -> Self {
        let invoice = factories::invoice(merge(json!({ "status": "paid" }), invoice));

        Self::make(WebhookEventType::InvoicePaid.as_str(), "invoice", invoice)
    }

    pub fn checkout_completed(checkout: Value) -> Self {
        Self::make(
            WebhookEventType::CheckoutCompleted.as_str(),
            "checkout",
            factories::completed_checkout(checkout),
        )
    }

    pub fn subscription(kind: WebhookEventType, subscription: Value) -> Self {
        Self::make(kind.as_str(), "subscription", factories::subscription(subscription))
    }

    /// `payment.awaiting_verification` or `payment.verification_due`.
    pub fn payment(kind: WebhookEventType, payment: Value) -> Self {
        Self::make(
            kind.as_str(),
            "payment",
            factories::payment_awaiting_verification(payment),
        )
    }

    /// `product.stock_low`; `stock` is what's left.
    pub fn product_stock_low(product: Value) -> Self {
        let product = merge(
            json!({ "id": 7, "project_id": 1, "name": "Starter", "client_reference_id": null, "stock": 5 }),
            product,
        );

        Self::make(WebhookEventType::ProductStockLow.as_str(), "product", product)
    }

    pub fn with_event_id(mut self, id: i64) -> Self {
        self.payload.insert("id".into(), json!(id));
        self
    }

    pub fn with_project_id(mut self, project_id: i64) -> Self {
        self.payload.insert("project_id".into(), json!(project_id));
        self
    }

    pub fn payload(&self) -> Value {
        Value::Object(self.payload.clone())
    }

    /// The body as sent; the signature covers exactly these bytes.
    pub fn body(&self) -> String {
        self.payload().to_string()
    }

    /// The signature with the test secret, [`WEBHOOK_SECRET`].
    pub fn signature(&self) -> String {
        self.signature_with(WEBHOOK_SECRET)
    }

    pub fn signature_with(&self, secret: &str) -> String {
        sign(self.body().as_bytes(), secret)
    }

    /// The headers to send it with.
    pub fn headers(&self) -> [(&'static str, String); 2] {
        [
            ("content-type", "application/json".to_owned()),
            (SIGNATURE_HEADER, self.signature()),
        ]
    }

    /// Posts it to the webhook route at `BYL_WEBHOOK_PATH`'s default, `/byl/webhook`.
    pub async fn send(&self, app: &laravel::Application) -> laravel::testing::TestResponse {
        self.send_to(app, "/byl/webhook").await
    }

    pub async fn send_to(&self, app: &laravel::Application, path: &str) -> laravel::testing::TestResponse {
        use laravel::testing::prelude::*;

        app.post(path)
            .header("content-type", "application/json")
            .header(SIGNATURE_HEADER, self.signature())
            .body(self.body())
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn patterns_match_with_wildcards() {
        assert!(matches("subscriptions", "subscriptions"));
        assert!(!matches("subscriptions", "subscriptions/4"));
        assert!(matches("subscriptions/*", "subscriptions/4"));
        assert!(matches("subscriptions/*/cancel", "subscriptions/4/cancel"));
        assert!(!matches("subscriptions/*/cancel", "subscriptions/4/resume"));
        assert!(matches("*", "anything/at/all"));
    }
}
