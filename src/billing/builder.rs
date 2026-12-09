use serde::Serialize;
use serde_json::{Map, Value};

use crate::billing::{Billable, Subscription, sync};
use crate::client::Byl;
use crate::data::CreatedCheckout;
use crate::endpoints::PriceRef;

/// Starts a subscription for a [`Billable`]. Byl never charges on its own: a subscription begins
/// when its checkout is paid, or at once as a free trial.
#[must_use = "a subscription builder does nothing until `checkout` or `start_trial` is awaited"]
pub struct SubscriptionBuilder<'a, B: Billable + ?Sized> {
    billable: &'a B,
    price: PriceRef,
    cycles: u32,
    options: Map<String, Value>,
}

impl<'a, B: Billable> SubscriptionBuilder<'a, B> {
    pub(crate) fn new(billable: &'a B, price: PriceRef) -> Self {
        Self {
            billable,
            price,
            cycles: 1,
            options: Map::new(),
        }
    }

    /// Periods paid at once (3 on a monthly price is 3 months).
    pub fn cycles(mut self, cycles: u32) -> Self {
        self.cycles = cycles;
        self
    }

    pub fn success_url(self, url: impl Into<String>) -> Self {
        self.with("success_url", url.into())
    }

    pub fn cancel_url(self, url: impl Into<String>) -> Self {
        self.with("cancel_url", url.into())
    }

    pub fn allow_promotion_codes(self, allow: bool) -> Self {
        self.with("allow_promotion_codes", allow)
    }

    pub fn collect_phone_number(self, collect: bool) -> Self {
        self.with("phone_number_collection", collect)
    }

    pub fn collect_delivery_address(self, collect: bool) -> Self {
        self.with("delivery_address_collection", collect)
    }

    pub fn client_reference_id(self, client_reference_id: impl Into<String>) -> Self {
        self.with("client_reference_id", client_reference_id.into())
    }

    /// Any other field of the checkout.
    pub fn with(mut self, key: &str, value: impl Serialize) -> Self {
        self.options
            .insert(key.to_owned(), serde_json::to_value(value).unwrap_or(Value::Null));
        self
    }

    /// Creates the checkout that starts the subscription; send the payer to its `url`. Once it's
    /// paid, Byl creates the subscription and sends its webhook.
    pub async fn checkout(self) -> laravel::Result<CreatedCheckout> {
        let customer_id = self.billable.byl_customer_id_or_create().await?;
        let mut builder = Byl::resolve()
            .await?
            .checkouts()
            .builder()
            .customer(customer_id)
            .add_price(self.price, self.cycles);
        for (key, value) in &self.options {
            builder = builder.with(key, value);
        }

        Ok(builder.create().await?)
    }

    /// Starts a free trial of 1 to 365 days at once and writes it here. A customer gets one trial
    /// per product.
    pub async fn start_trial(self, days: u32) -> laravel::Result<Option<Subscription>> {
        let customer_id = self.billable.byl_customer_id_or_create().await?;
        let fetched_at = crate::now();
        let remote = Byl::resolve()
            .await?
            .subscriptions()
            .start_trial(customer_id, self.price, days)
            .await?;

        sync::record(&self.billable.billable_key(), &remote, fetched_at).await
    }
}
