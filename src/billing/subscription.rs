use laravel::db::Condition;
use laravel::model::model;
use laravel::time::Timestamp;

use crate::CheckoutBuilder;
use crate::billing::{BillableKey, sync};
use crate::client::Byl;
use crate::data::{self, CreatedCheckout};
use crate::endpoints::PriceRef;
use crate::enums::SubscriptionStatus;

/// A copy of a Byl subscription, in `byl_subscriptions`, so access checks don't call Byl.
///
/// Byl holds the truth. Rows are written only from what Byl's API returns ([`sync`]), never from
/// a webhook's body, and a fetch that started earlier never overwrites a later one
/// (`fetched_at`), so a late or repeated event can't roll a row back.
#[model(table = "byl_subscriptions")]
pub struct Subscription {
    pub id: i64,
    /// The payer's kind, such as `team`: [`Billable::BILLABLE_TYPE`](crate::billing::Billable::BILLABLE_TYPE).
    pub billable_type: String,
    pub billable_id: i64,
    /// Byl's id for it: a newer subscription has a larger one.
    pub byl_id: i64,
    pub byl_customer_id: Option<i64>,
    pub product_id: Option<i64>,
    pub price_id: Option<i64>,
    /// The price's lookup key, such as `starter_monthly`.
    pub lookup_key: Option<String>,
    pub status: SubscriptionStatus,
    pub current_period_start: Option<Timestamp>,
    pub current_period_end: Option<Timestamp>,
    pub trial_ends_at: Option<Timestamp>,
    /// Set when cancelling was asked for, before the status turns `canceled` at the period's end.
    pub canceled_at: Option<Timestamp>,
    /// Made while the Byl project was in test mode, without a real payment.
    pub is_test: bool,
    /// When the fetch that wrote it started.
    pub fetched_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Subscription {
    /// The payer's subscriptions.
    pub fn of(key: &BillableKey) -> Condition {
        Subscription::billable_type.eq(&key.billable_type) & Subscription::billable_id.eq(key.billable_id)
    }

    /// Subscriptions that grant access: every status but `canceled`.
    pub fn is_valid() -> Condition {
        Subscription::status.ne(SubscriptionStatus::Canceled)
    }

    /// Subscriptions to a price, by id or lookup key.
    pub fn for_price(price: &PriceRef) -> Condition {
        match price {
            PriceRef::Id(id) => Subscription::price_id.eq(*id),
            PriceRef::LookupKey(key) => Subscription::lookup_key.eq(key.as_str()),
        }
    }

    pub fn for_product(product_id: i64) -> Condition {
        Subscription::product_id.eq(product_id)
    }

    pub fn billable_key(&self) -> BillableKey {
        BillableKey {
            billable_type: self.billable_type.clone(),
            billable_id: self.billable_id,
        }
    }

    /// Whether the payer has access: every status but `canceled`.
    pub fn valid(&self) -> bool {
        self.status.is_entitled()
    }

    pub fn active(&self) -> bool {
        self.status == SubscriptionStatus::Active
    }

    pub fn on_trial(&self) -> bool {
        self.status == SubscriptionStatus::Trialing
    }

    /// The period ended unpaid, but Byl's grace period keeps access.
    pub fn past_due(&self) -> bool {
        self.status == SubscriptionStatus::PastDue
    }

    /// Cancelling was asked for, whether or not the period has ended.
    pub fn canceled(&self) -> bool {
        self.canceled_at.is_some()
    }

    /// Canceled, but access holds until the period ends.
    pub fn on_grace_period(&self) -> bool {
        self.canceled() && self.valid()
    }

    /// Access ended.
    pub fn ended(&self) -> bool {
        self.status == SubscriptionStatus::Canceled
    }

    /// Whether it's for this price, by id or lookup key.
    pub fn has_price(&self, price: impl Into<PriceRef>) -> bool {
        match price.into() {
            PriceRef::Id(id) => self.price_id == Some(id),
            PriceRef::LookupKey(key) => self.lookup_key.as_deref() == Some(key.as_str()),
        }
    }

    /// Whole days until the period ends, `0` once it has.
    pub fn days_until_period_end(&self) -> Option<i64> {
        self.current_period_end.map(data::days_until)
    }

    /// The subscription as Byl has it now.
    pub async fn as_byl_subscription(&self) -> laravel::Result<data::Subscription> {
        Ok(Byl::resolve().await?.subscriptions().find(self.byl_id).await?)
    }

    /// Fetches the subscription from Byl and writes it here.
    pub async fn sync_from_byl(&mut self) -> laravel::Result<()> {
        let fetched_at = crate::now();
        let remote = self.as_byl_subscription().await?;

        self.sync_from(&remote, fetched_at).await
    }

    /// Writes what Byl returned, fetched at `fetched_at`, to this row and reloads it.
    pub async fn sync_from(&mut self, remote: &data::Subscription, fetched_at: Timestamp) -> laravel::Result<()> {
        if let Some(copy) = sync::record(&self.billable_key(), remote, fetched_at).await? {
            *self = copy;
        }

        Ok(())
    }

    /// Cancels at the period's end: access holds until then.
    pub async fn cancel(&mut self) -> laravel::Result<()> {
        let fetched_at = crate::now();
        let remote = Byl::resolve().await?.subscriptions().cancel(self.byl_id).await?;

        self.sync_from(&remote, fetched_at).await
    }

    /// Cancels at once: access ends now.
    pub async fn cancel_now(&mut self) -> laravel::Result<()> {
        let fetched_at = crate::now();
        let remote = Byl::resolve().await?.subscriptions().cancel_now(self.byl_id).await?;

        self.sync_from(&remote, fetched_at).await
    }

    /// Takes back a cancellation before the period ends.
    pub async fn resume(&mut self) -> laravel::Result<()> {
        let fetched_at = crate::now();
        let remote = Byl::resolve().await?.subscriptions().resume(self.byl_id).await?;

        self.sync_from(&remote, fetched_at).await
    }

    /// Switches to another price when the period ends (a downgrade, say): nothing is billed now.
    /// To switch at once, pay a [`swap_checkout`](Self::swap_checkout). Byl keeps the scheduled
    /// price: read it from [`as_byl_subscription`](Self::as_byl_subscription).
    pub async fn swap_at_period_end(&mut self, price: impl Into<PriceRef>) -> laravel::Result<()> {
        let fetched_at = crate::now();
        let remote = Byl::resolve()
            .await?
            .subscriptions()
            .schedule(self.byl_id, price)
            .await?;

        self.sync_from(&remote, fetched_at).await
    }

    /// Cancels a scheduled switch: it renews at its current price.
    pub async fn cancel_scheduled_swap(&mut self) -> laravel::Result<()> {
        let fetched_at = crate::now();
        let remote = Byl::resolve()
            .await?
            .subscriptions()
            .cancel_schedule(self.byl_id)
            .await?;

        self.sync_from(&remote, fetched_at).await
    }

    /// A checkout that renews it for `cycles` periods (3 on a monthly price is 3 months).
    pub async fn renew_checkout(&self, cycles: u32) -> laravel::Result<CreatedCheckout> {
        let price = self
            .lookup_key
            .clone()
            .map(PriceRef::LookupKey)
            .or(self.price_id.map(PriceRef::Id))
            .ok_or_else(|| laravel::abort_with(500, "The subscription has no price to renew."))?;

        Ok(self.checkout_builder(price, cycles).await?.create().await?)
    }

    /// A checkout that switches it to another price now. Byl credits what's left of the period,
    /// and the checkout must be paid within 24 hours.
    pub async fn swap_checkout(&self, price: impl Into<PriceRef>, cycles: u32) -> laravel::Result<CreatedCheckout> {
        Ok(self.checkout_builder(price.into(), cycles).await?.create().await?)
    }

    /// The checkout a renewal or switch starts from; add options before `create`.
    pub async fn checkout_builder(&self, price: PriceRef, cycles: u32) -> laravel::Result<CheckoutBuilder> {
        let customer_id = self
            .byl_customer_id
            .ok_or_else(|| laravel::abort_with(500, "The subscription has no Byl customer."))?;

        Ok(Byl::resolve()
            .await?
            .checkouts()
            .builder()
            .customer(customer_id)
            .subscription(self.byl_id)
            .add_price(price, cycles))
    }
}
