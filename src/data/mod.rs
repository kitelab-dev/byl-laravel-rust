//! What Byl's API and webhooks return. Each type is read leniently from the JSON, keeps that JSON
//! in [`raw`](Customer::raw) for fields this version doesn't cover, and serializes back to it.

use std::collections::BTreeMap;

use laravel::http::Redirect;
use laravel::time::Timestamp;
use serde_json::Value;

use crate::enums::{
    CheckoutMode, CheckoutStatus, InvoiceStatus, PaymentMethodType, PaymentStatus, PriceType, RecurringInterval,
    SubscriptionStatus,
};

pub(crate) mod fields;

use fields::Fields;

/// Serialize as the raw JSON and deserialize through `from_value`, so the types travel through
/// queues and events unchanged.
macro_rules! data {
    ($($name:ident),+ $(,)?) => {$(
        impl $name {
            /// The JSON Byl sent, for fields this version doesn't cover.
            pub fn raw(&self) -> &Value {
                &self.raw
            }

            /// A field of the raw JSON by dot-separated path, `None` when missing or `null`.
            pub fn get(&self, path: &str) -> Option<&Value> {
                Fields(&self.raw).get(path)
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.raw.serialize(serializer)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = <Value as serde::Deserialize>::deserialize(deserializer)?;

                Ok(Self::from_value(&value))
            }
        }
    )+};
}

data!(
    Checkout,
    CheckoutItem,
    CouponCode,
    CreatedCheckout,
    CreatedPayment,
    Customer,
    DeletedInvoice,
    Invoice,
    Payment,
    PaymentMethod,
    PortalSession,
    Price,
    Product,
    ScheduledPrice,
    Subscription,
);

/// A redirect to one of Byl's hosted pages: checkout, invoice or billing portal.
fn redirect(url: Option<&str>) -> Redirect {
    // An empty target makes the redirect a `500`, which is what a page without a URL deserves.
    Redirect::to(url.unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Product {
    pub id: Option<i64>,
    pub name: Option<String>,
    pub client_reference_id: Option<String>,
    pub metadata: BTreeMap<String, String>,
    raw: Value,
}

impl Product {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            id: data.int("id"),
            name: data.string("name"),
            client_reference_id: data.string("client_reference_id"),
            metadata: data.metadata("metadata"),
            raw: value.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Price {
    pub id: Option<i64>,
    pub kind: Option<PriceType>,
    pub unit_amount: Option<f64>,
    pub recurring_interval: Option<RecurringInterval>,
    pub recurring_interval_count: Option<i64>,
    /// The name your code uses for the price, such as `starter_monthly`.
    pub lookup_key: Option<String>,
    pub product: Option<Product>,
    pub metadata: BTreeMap<String, String>,
    raw: Value,
}

impl Price {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            id: data.int("id"),
            kind: data.parse("type"),
            unit_amount: data.number("unit_amount"),
            recurring_interval: data.parse("recurring_interval"),
            recurring_interval_count: data.int("recurring_interval_count"),
            lookup_key: data.string("lookup_key"),
            product: data.object("product").map(Product::from_value),
            metadata: data.metadata("metadata"),
            raw: value.clone(),
        }
    }

    pub fn is_recurring(&self) -> bool {
        self.kind.is_some_and(PriceType::is_recurring)
    }
}

/// A price a subscription switches to when its period ends (`scheduled_price`): the payer keeps
/// the current plan until then, and the next renewal is billed at this price.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledPrice {
    pub price: Price,
    pub starts_at: Option<Timestamp>,
    /// Whether the next period was already paid at this price.
    pub paid: bool,
    raw: Value,
}

impl ScheduledPrice {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            price: Price::from_value(value),
            starts_at: data.date("starts_at"),
            paid: data.bool("paid"),
            raw: value.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Customer {
    pub id: Option<i64>,
    pub name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    /// Your id for the payer, unique within the project.
    pub client_reference_id: Option<String>,
    /// The subscriptions that grant access; only a `GET` of the customer includes them.
    pub subscriptions: Vec<Subscription>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    raw: Value,
}

impl Customer {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            id: data.int("id"),
            name: data.string("name"),
            email: data.string("email"),
            phone: data.string("phone"),
            client_reference_id: data.string("client_reference_id"),
            subscriptions: data.objects("subscriptions").map(Subscription::from_value).collect(),
            created_at: data.date("created_at"),
            updated_at: data.date("updated_at"),
            raw: value.clone(),
        }
    }

    /// Whether any of its subscriptions grants access.
    pub fn is_subscribed(&self) -> bool {
        self.subscriptions.iter().any(Subscription::is_entitled)
    }

    pub fn subscription_for_product(&self, product_id: i64) -> Option<&Subscription> {
        self.subscriptions
            .iter()
            .find(|subscription| subscription.product_id == Some(product_id))
    }

    pub fn subscription_for_price(&self, price_id: i64) -> Option<&Subscription> {
        self.subscriptions
            .iter()
            .find(|subscription| subscription.price_id == Some(price_id))
    }

    pub fn subscription_for_lookup_key(&self, lookup_key: &str) -> Option<&Subscription> {
        self.subscriptions
            .iter()
            .find(|subscription| subscription.lookup_key.as_deref() == Some(lookup_key))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Subscription {
    pub id: Option<i64>,
    pub status: Option<SubscriptionStatus>,
    pub project_id: Option<i64>,
    pub customer_id: Option<i64>,
    pub product_id: Option<i64>,
    pub price_id: Option<i64>,
    pub lookup_key: Option<String>,
    pub current_period_start: Option<Timestamp>,
    pub current_period_end: Option<Timestamp>,
    pub trial_ends_at: Option<Timestamp>,
    /// Set when cancelling was asked for: before the status turns `canceled` when it waits for
    /// the period's end.
    pub canceled_at: Option<Timestamp>,
    /// Made while the Byl project was in test mode, without a real payment.
    pub is_test: bool,
    pub customer: Option<Box<Customer>>,
    pub price: Option<Price>,
    pub product: Option<Product>,
    pub scheduled_price: Option<ScheduledPrice>,
    /// Until when an unpaid renewal keeps access after the period ended.
    pub grace_ends_at: Option<Timestamp>,
    /// Byl's own answer to whether the payer keeps access, when it sends one.
    pub entitled: Option<bool>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    raw: Value,
}

impl Subscription {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        // A webhook carries the product next to the price; the API nests it under the price.
        let product = data.object("product").or_else(|| data.object("price.product"));
        // Starting a trial with a lookup key may echo it as `price` instead of a price object.
        let lookup_key = data
            .string("price.lookup_key")
            .or_else(|| data.string("lookup_key"))
            .or_else(|| {
                data.get("price")
                    .and_then(Value::as_str)
                    .filter(|price| price.parse::<f64>().is_err())
                    .map(str::to_owned)
            });

        Self {
            id: data.int("id"),
            status: data.parse("status"),
            project_id: data.int("project_id"),
            customer_id: data.int_of(&["customer_id", "customer.id"]),
            product_id: data
                .int("product_id")
                .or_else(|| product.and_then(|product| Fields(product).int("id"))),
            price_id: data.int_of(&["price_id", "price.id"]),
            lookup_key,
            current_period_start: data.date("current_period_start"),
            current_period_end: data.date("current_period_end"),
            trial_ends_at: data.date("trial_ends_at"),
            canceled_at: data.date("canceled_at"),
            is_test: data.bool("is_test"),
            customer: data
                .object("customer")
                .map(|customer| Box::new(Customer::from_value(customer))),
            price: data.object("price").map(Price::from_value),
            product: product.map(Product::from_value),
            scheduled_price: data
                .object("scheduled_price")
                .filter(|scheduled| scheduled.as_object().is_some_and(|object| !object.is_empty()))
                .map(ScheduledPrice::from_value),
            grace_ends_at: data.date("grace_ends_at"),
            entitled: data.optional_bool("entitled"),
            created_at: data.date("created_at"),
            updated_at: data.date("updated_at"),
            raw: value.clone(),
        }
    }

    /// Whether the payer should have access: Byl's `entitled` when sent (it accounts for an ended
    /// period and grace days before the status changes), else every status but `canceled`.
    pub fn is_entitled(&self) -> bool {
        self.entitled
            .or_else(|| self.status.map(SubscriptionStatus::is_entitled))
            .unwrap_or(false)
    }

    pub fn has_scheduled_price(&self) -> bool {
        self.scheduled_price.is_some()
    }

    /// Whether the period ended unpaid but the grace days still keep access.
    pub fn in_grace_period(&self) -> bool {
        let now = crate::now();

        self.grace_ends_at.is_some_and(|grace| grace > now) && self.current_period_end.is_some_and(|end| end < now)
    }

    pub fn is_active(&self) -> bool {
        self.status == Some(SubscriptionStatus::Active)
    }

    pub fn on_trial(&self) -> bool {
        self.status == Some(SubscriptionStatus::Trialing)
    }

    pub fn is_past_due(&self) -> bool {
        self.status == Some(SubscriptionStatus::PastDue)
    }

    pub fn is_canceled(&self) -> bool {
        self.status == Some(SubscriptionStatus::Canceled)
    }

    /// Cancelling was asked for, but the period hasn't ended: access holds until it does.
    pub fn cancel_requested(&self) -> bool {
        self.canceled_at.is_some() && !self.is_canceled()
    }

    /// Whole days until the period ends, `0` once it has.
    pub fn days_until_period_end(&self) -> Option<i64> {
        self.current_period_end.map(days_until)
    }
}

pub(crate) fn days_until(end: Timestamp) -> i64 {
    let seconds = end.as_second() - crate::now().as_second();

    (seconds / 86_400).max(0)
}

#[derive(Debug, Clone, PartialEq)]
pub struct CouponCode {
    pub code: Option<String>,
    pub coupon_name: Option<String>,
    pub discount_amount: Option<f64>,
    pub redeemed_at: Option<Timestamp>,
    raw: Value,
}

impl CouponCode {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            code: data.string("code"),
            coupon_name: data.string("coupon_name"),
            discount_amount: data.number("discount_amount"),
            redeemed_at: data.date("redeemed_at"),
            raw: value.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckoutItem {
    pub id: Option<i64>,
    pub price_id: Option<i64>,
    pub product_name: Option<String>,
    pub quantity: Option<i64>,
    pub amount_unit: Option<f64>,
    pub amount_subtotal: Option<f64>,
    pub amount_total: Option<f64>,
    pub price: Option<Price>,
    raw: Value,
}

impl CheckoutItem {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        // A webhook carries the product on the item; the API nests it under the price.
        let product = data.object("product").or_else(|| data.object("price.product"));
        Self {
            id: data.int("id"),
            price_id: data.int_of(&["price_id", "price.id"]),
            product_name: data
                .string("product_name")
                .or_else(|| product.and_then(|product| Fields(product).string("name"))),
            quantity: data.int("quantity"),
            amount_unit: data.number("amount_unit"),
            amount_subtotal: data.number("amount_subtotal"),
            amount_total: data.number("amount_total"),
            price: data.object("price").map(Price::from_value),
            raw: value.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Checkout {
    pub id: Option<i64>,
    /// The hosted checkout page.
    pub url: Option<String>,
    pub client_reference_id: Option<String>,
    pub mode: Option<CheckoutMode>,
    pub status: Option<CheckoutStatus>,
    pub expires_at: Option<Timestamp>,
    pub amount_subtotal: Option<f64>,
    pub amount_total: Option<f64>,
    pub customer_id: Option<i64>,
    pub customer_email: Option<String>,
    pub phone_number: Option<String>,
    pub is_guest: bool,
    pub allow_promotion_codes: bool,
    pub payment_method: Option<String>,
    pub success_url: Option<String>,
    pub cancel_url: Option<String>,
    pub items: Vec<CheckoutItem>,
    pub coupon_codes: Vec<CouponCode>,
    pub open_amount: bool,
    pub min_amount: Option<f64>,
    pub max_amount: Option<f64>,
    pub preset_amounts: Vec<f64>,
    /// The custom fields asked for and, once completed, the payer's answers (`value`).
    pub custom_fields: Vec<Value>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    raw: Value,
}

impl Checkout {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            id: data.int("id"),
            url: data.string("url"),
            client_reference_id: data.string("client_reference_id"),
            mode: data.parse("mode"),
            status: data.parse("status"),
            expires_at: data.date("expires_at"),
            amount_subtotal: data.number("amount_subtotal"),
            amount_total: data.number("amount_total"),
            customer_id: data.int_of(&["customer_id", "customer.id"]),
            customer_email: data.string_of(&["customer_email", "customer.email"]),
            phone_number: data.string("phone_number"),
            is_guest: data.bool("is_guest"),
            allow_promotion_codes: data.bool("allow_promotion_codes"),
            payment_method: data.string("payment_method"),
            success_url: data.string("success_url"),
            cancel_url: data.string("cancel_url"),
            items: data.objects("items").map(CheckoutItem::from_value).collect(),
            coupon_codes: data.objects("coupon_codes").map(CouponCode::from_value).collect(),
            open_amount: data.bool("open_amount"),
            min_amount: data.number("min_amount"),
            max_amount: data.number("max_amount"),
            preset_amounts: data
                .get("preset_amounts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(fields::number)
                .collect(),
            custom_fields: data.objects("custom_fields").cloned().collect(),
            created_at: data.date("created_at"),
            updated_at: data.date("updated_at"),
            raw: value.clone(),
        }
    }

    pub fn is_complete(&self) -> bool {
        self.status.is_some_and(CheckoutStatus::is_complete)
    }

    /// Waiting for the merchant to confirm a bank transfer: not paid, so grant nothing yet.
    pub fn is_pending(&self) -> bool {
        self.status.is_some_and(CheckoutStatus::is_pending)
    }

    pub fn is_expired(&self) -> bool {
        self.status == Some(CheckoutStatus::Expired)
    }

    /// The payer's answer to the custom field with this key.
    pub fn custom_field_value(&self, key: &str) -> Option<String> {
        self.custom_fields
            .iter()
            .find(|field| Fields(field).string("key").as_deref() == Some(key))
            .and_then(|field| Fields(field).string("value"))
    }

    /// The total of the promotion codes the payer used.
    pub fn discount_total(&self) -> f64 {
        self.coupon_codes
            .iter()
            .filter_map(|coupon| coupon.discount_amount)
            .sum()
    }

    /// Sends the visitor to the checkout page.
    pub fn redirect(&self) -> Redirect {
        redirect(self.url.as_deref())
    }
}

/// What creating a checkout returns: its id and page. [`Checkouts::find`](crate::Checkouts::find)
/// has the rest.
#[derive(Debug, Clone, PartialEq)]
pub struct CreatedCheckout {
    pub id: Option<i64>,
    pub url: Option<String>,
    raw: Value,
}

impl CreatedCheckout {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            id: data.int("id"),
            url: data.string("url"),
            raw: value.clone(),
        }
    }

    /// Sends the visitor to the checkout page.
    pub fn redirect(&self) -> Redirect {
        redirect(self.url.as_deref())
    }
}

/// A way an invoice can be paid (`invoice.payment_methods`).
#[derive(Debug, Clone, PartialEq)]
pub struct PaymentMethod {
    pub id: Option<i64>,
    pub kind: Option<PaymentMethodType>,
    pub driver: Option<String>,
    raw: Value,
}

impl PaymentMethod {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            id: data.int("id"),
            kind: data.parse("type"),
            driver: data.string("driver"),
            raw: value.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Invoice {
    pub id: Option<i64>,
    pub status: Option<InvoiceStatus>,
    pub amount: Option<f64>,
    pub description: Option<String>,
    pub customer_id: Option<i64>,
    pub number: Option<String>,
    pub project_id: Option<i64>,
    /// The hosted payment page.
    pub url: Option<String>,
    pub due_date: Option<Timestamp>,
    pub customer: Option<Customer>,
    /// Your id for it, such as an order number.
    pub client_reference_id: Option<String>,
    pub payments: Vec<Payment>,
    pub payment_methods: Vec<PaymentMethod>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    raw: Value,
}

impl Invoice {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            id: data.int("id"),
            status: data.parse("status"),
            amount: data.number("amount"),
            description: data.string("description"),
            customer_id: data.int("customer_id"),
            number: data.string("number"),
            project_id: data.int("project_id"),
            url: data.string("url"),
            due_date: data.date("due_date"),
            customer: data.object("customer").map(Customer::from_value),
            client_reference_id: data.string("client_reference_id"),
            payments: data.objects("payments").map(Payment::from_value).collect(),
            payment_methods: data.objects("payment_methods").map(PaymentMethod::from_value).collect(),
            created_at: data.date("created_at"),
            updated_at: data.date("updated_at"),
            raw: value.clone(),
        }
    }

    pub fn is_paid(&self) -> bool {
        self.status.is_some_and(InvoiceStatus::is_paid)
    }

    pub fn is_void(&self) -> bool {
        self.status == Some(InvoiceStatus::Void)
    }

    /// Sends the visitor to the invoice's payment page.
    pub fn redirect(&self) -> Redirect {
        redirect(self.url.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeletedInvoice {
    pub id: Option<i64>,
    pub deleted_at: Option<Timestamp>,
    raw: Value,
}

impl DeletedInvoice {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            id: data.int("id"),
            deleted_at: data.date("deleted_at"),
            raw: value.clone(),
        }
    }
}

/// One attempt to pay. A bank transfer arrives through the `payment.awaiting_verification` and
/// `payment.verification_due` webhooks, with the payer's 6-digit `reference`; other drivers carry
/// their transaction id there. The id is a UUID.
#[derive(Debug, Clone, PartialEq)]
pub struct Payment {
    pub id: Option<String>,
    pub project_id: Option<i64>,
    pub status: Option<PaymentStatus>,
    pub driver: Option<String>,
    pub amount: Option<f64>,
    pub description: Option<String>,
    pub reference: Option<String>,
    pub bank_name: Option<String>,
    pub account_number: Option<String>,
    pub claimed_at: Option<Timestamp>,
    pub expires_at: Option<Timestamp>,
    pub customer_email: Option<String>,
    pub phone_number: Option<String>,
    pub is_test: bool,
    pub created_at: Option<Timestamp>,
    /// The checkout or invoice it pays: `type`, `id`, `url`, `status` and, for an invoice, `number`.
    pub payable: Option<Value>,
    raw: Value,
}

impl Payment {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        // Creating a payment returns the model, with the bank transfer's details in `driver_data`.
        Self {
            id: data.string("id"),
            project_id: data.int("project_id"),
            status: data.parse("status"),
            driver: data.string("driver"),
            amount: data.number("amount"),
            description: data.string("description"),
            reference: data.string_of(&["reference", "driver_data.reference", "transaction_id"]),
            bank_name: data.string_of(&["bank_name", "driver_data.bank_name"]),
            account_number: data.string_of(&["account_number", "driver_data.account_number"]),
            claimed_at: data.date_of(&["claimed_at", "driver_data.claimed_at"]),
            expires_at: data.date("expires_at"),
            customer_email: data.string("customer_email"),
            phone_number: data.string("phone_number"),
            is_test: data.bool("is_test"),
            created_at: data.date("created_at"),
            payable: data.object("payable").cloned(),
            raw: value.clone(),
        }
    }

    pub fn is_paid(&self) -> bool {
        self.status.is_some_and(PaymentStatus::is_paid)
    }

    /// Waiting for the merchant to confirm it.
    pub fn is_pending(&self) -> bool {
        self.status.is_some_and(PaymentStatus::is_pending)
    }

    pub fn is_bank_transfer(&self) -> bool {
        self.driver.as_deref() == Some("bank_transfer")
    }

    fn payable_field(&self, key: &str) -> Option<String> {
        self.payable.as_ref().and_then(|payable| Fields(payable).string(key))
    }

    /// `checkout` or `invoice`.
    pub fn payable_type(&self) -> Option<String> {
        self.payable_field("type")
            .or_else(|| Fields(&self.raw).string("payable_type"))
    }

    pub fn payable_id(&self) -> Option<String> {
        self.payable_field("id")
            .or_else(|| Fields(&self.raw).string("payable_id"))
    }

    pub fn payable_url(&self) -> Option<String> {
        self.payable_field("url")
    }

    pub fn payable_status(&self) -> Option<String> {
        self.payable_field("status")
    }

    /// The invoice's number; only an invoice has one.
    pub fn payable_number(&self) -> Option<String> {
        self.payable_field("number")
    }

    pub fn is_for_checkout(&self) -> bool {
        self.payable_type().as_deref() == Some("checkout")
    }

    pub fn is_for_invoice(&self) -> bool {
        self.payable_type().as_deref() == Some("invoice")
    }
}

/// What creating a payment returns: the payment, the card page to send the payer to (Golomt), and
/// the gateway's response, such as QPay's QR code.
#[derive(Debug, Clone, PartialEq)]
pub struct CreatedPayment {
    pub payment: Payment,
    pub redirect_url: Option<String>,
    pub gateway_response: Value,
    raw: Value,
}

impl CreatedPayment {
    /// Reads the whole response, not only its `data`.
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            payment: Payment::from_value(data.object("data").unwrap_or(&Value::Null)),
            redirect_url: data.string("redirect_url"),
            gateway_response: data.object("gateway_response").cloned().unwrap_or(Value::Null),
            raw: value.clone(),
        }
    }

    /// QPay's QR code as text.
    pub fn qr_text(&self) -> Option<String> {
        Fields(&self.gateway_response).string("qr_text")
    }

    /// QPay's QR code as a base64 PNG.
    pub fn qr_image(&self) -> Option<String> {
        Fields(&self.gateway_response).string("qr_image")
    }

    /// The banks' app links (`name`, `description`, `logo`, `link`).
    pub fn deeplinks(&self) -> Vec<Value> {
        Fields(&self.gateway_response).objects("urls").cloned().collect()
    }
}

/// A billing portal session, valid for 30 minutes: create one each time the payer opens it.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalSession {
    pub url: Option<String>,
    pub expires_at: Option<Timestamp>,
    raw: Value,
}

impl PortalSession {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        Self {
            url: data.string("url"),
            expires_at: data.date("expires_at"),
            raw: value.clone(),
        }
    }

    pub fn is_expired(&self) -> bool {
        self.expires_at.is_some_and(|expires| expires < crate::now())
    }

    /// Sends the visitor to the billing portal.
    pub fn redirect(&self) -> Redirect {
        redirect(self.url.as_deref())
    }
}

/// One page of a list.
#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub current_page: i64,
    pub last_page: i64,
    pub per_page: i64,
    pub total: i64,
    raw: Value,
}

impl<T> Page<T> {
    pub fn from_value(value: &Value, item: impl Fn(&Value) -> T) -> Self {
        let data = Fields(value);
        let items: Vec<T> = data.objects("data").map(item).collect();
        let count = i64::try_from(items.len()).unwrap_or(i64::MAX);

        Self {
            current_page: data.int("meta.current_page").unwrap_or(1),
            last_page: data.int("meta.last_page").unwrap_or(1),
            per_page: data.int("meta.per_page").unwrap_or(count),
            total: data.int("meta.total").unwrap_or(count),
            items,
            raw: value.clone(),
        }
    }

    pub fn has_more_pages(&self) -> bool {
        self.current_page < self.last_page
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn first(&self) -> Option<&T> {
        self.items.first()
    }

    /// The whole response, `meta` and `links` included.
    pub fn raw(&self) -> &Value {
        &self.raw
    }
}

impl<T> IntoIterator for Page<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

impl<'a, T> IntoIterator for &'a Page<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}
