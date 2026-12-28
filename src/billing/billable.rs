use std::future::Future;

use crate::CheckoutBuilder;
use crate::billing::{BillableKey, Subscription, SubscriptionBuilder, sync};
use crate::client::Byl;
use crate::data::{self, Customer, Invoice, PortalSession};
use crate::endpoints::{NewCustomer, PriceRef, SubscriptionFilters};

/// The model that pays, such as a user or a team.
///
/// Implement the identity; the rest is provided. Access checks read the local copy in
/// `byl_subscriptions`; the methods that create or sync call Byl through the container's
/// [`Byl`].
///
/// ```ignore
/// impl Billable for Team {
///     const BILLABLE_TYPE: &'static str = "team";
///
///     fn billable_id(&self) -> i64 {
///         self.id
///     }
///
///     fn byl_client_reference_id(&self) -> String {
///         self.public_id.clone()
///     }
///
///     fn byl_customer_name(&self) -> Option<String> {
///         Some(self.name.clone())
///     }
/// }
///
/// team.subscribed(None).await?;                       // any subscription that grants access
/// team.subscribed(Some("pro_monthly".into())).await?; // to this price
/// let checkout = team.new_subscription("starter_monthly").success_url(url).checkout().await?;
/// ```
pub trait Billable: Sync {
    /// The `billable_type` of its subscriptions, such as `"team"`. Keep it stable: it's stored.
    const BILLABLE_TYPE: &'static str;

    /// Its primary key.
    fn billable_id(&self) -> i64;

    /// Your id for the payer in Byl (`client_reference_id`): unique, stable, and what your
    /// [`BillableResolver`](crate::billing::BillableResolver) looks up. The primary key by default.
    fn byl_client_reference_id(&self) -> String {
        self.billable_id().to_string()
    }

    fn byl_customer_name(&self) -> Option<String> {
        None
    }

    fn byl_customer_email(&self) -> Option<String> {
        None
    }

    fn byl_customer_phone(&self) -> Option<String> {
        None
    }

    fn billable_key(&self) -> BillableKey {
        BillableKey::new(Self::BILLABLE_TYPE, self.billable_id())
    }

    /// Its subscriptions, newest first.
    fn byl_subscriptions(&self) -> impl Future<Output = laravel::Result<Vec<Subscription>>> + Send {
        async move {
            Subscription::query()
                .filter(Subscription::of(&self.billable_key()))
                .order_by(Subscription::byl_id.desc())
                .get()
                .await
        }
    }

    /// Its newest subscription that grants access, to `price` when given.
    fn byl_subscription(
        &self,
        price: Option<PriceRef>,
    ) -> impl Future<Output = laravel::Result<Option<Subscription>>> + Send {
        async move {
            let mut condition = Subscription::of(&self.billable_key()) & Subscription::is_valid();
            if let Some(price) = &price {
                condition &= Subscription::for_price(price);
            }

            Subscription::query()
                .filter(condition)
                .order_by(Subscription::byl_id.desc())
                .first()
                .await
        }
    }

    /// Whether it has a subscription that grants access (trialing, active or past due), to
    /// `price` when given.
    fn subscribed(&self, price: Option<PriceRef>) -> impl Future<Output = laravel::Result<bool>> + Send {
        async move { Ok(self.byl_subscription(price).await?.is_some()) }
    }

    fn subscribed_to_product(&self, product_id: i64) -> impl Future<Output = laravel::Result<bool>> + Send {
        async move {
            Subscription::query()
                .filter(
                    Subscription::of(&self.billable_key())
                        & Subscription::is_valid()
                        & Subscription::for_product(product_id),
                )
                .exists()
                .await
        }
    }

    fn on_trial(&self, price: Option<PriceRef>) -> impl Future<Output = laravel::Result<bool>> + Send {
        async move { Ok(self.byl_subscription(price).await?.is_some_and(|s| s.on_trial())) }
    }

    /// Canceled, with access until the period ends.
    fn on_grace_period(&self, price: Option<PriceRef>) -> impl Future<Output = laravel::Result<bool>> + Send {
        async move { Ok(self.byl_subscription(price).await?.is_some_and(|s| s.on_grace_period())) }
    }

    fn past_due(&self, price: Option<PriceRef>) -> impl Future<Output = laravel::Result<bool>> + Send {
        async move { Ok(self.byl_subscription(price).await?.is_some_and(|s| s.past_due())) }
    }

    /// It had a subscription (to `price` when given), but none grants access any more.
    fn subscription_ended(&self, price: Option<PriceRef>) -> impl Future<Output = laravel::Result<bool>> + Send {
        async move {
            if self.subscribed(price.clone()).await? {
                return Ok(false);
            }
            let mut condition = Subscription::of(&self.billable_key());
            if let Some(price) = &price {
                condition &= Subscription::for_price(price);
            }

            Subscription::query().filter(condition).exists().await
        }
    }

    /// Its Byl customer's id, from its subscriptions here.
    fn byl_customer_id(&self) -> impl Future<Output = laravel::Result<Option<i64>>> + Send {
        async move {
            Subscription::query()
                .filter(Subscription::of(&self.billable_key()) & Subscription::byl_customer_id.is_not_null())
                .order_by(Subscription::byl_id.desc())
                .value(Subscription::byl_customer_id)
                .await
                .map(Option::flatten)
        }
    }

    /// The details [`create_or_get_byl_customer`](Self::create_or_get_byl_customer) sends.
    fn byl_customer_details(&self) -> NewCustomer {
        NewCustomer {
            email: self.byl_customer_email(),
            name: self.byl_customer_name(),
            phone: self.byl_customer_phone(),
            client_reference_id: Some(self.byl_client_reference_id()),
        }
    }

    /// Creates its Byl customer, or updates the one with its reference: safe to call before every
    /// checkout, and it keeps the name and email current.
    fn create_or_get_byl_customer(&self) -> impl Future<Output = laravel::Result<Customer>> + Send {
        async move {
            let details = self.byl_customer_details();

            Ok(Byl::resolve().await?.customers().upsert(details).await?)
        }
    }

    /// Its Byl customer's id, creating the customer when none is known.
    fn byl_customer_id_or_create(&self) -> impl Future<Output = laravel::Result<i64>> + Send {
        async move {
            if let Some(id) = self.byl_customer_id().await? {
                return Ok(id);
            }

            self.create_or_get_byl_customer()
                .await?
                .id
                .ok_or_else(|| laravel::abort_with(502, "Byl created the customer without an id."))
        }
    }

    /// Its Byl customer, with the subscriptions that grant access.
    fn as_byl_customer(&self) -> impl Future<Output = laravel::Result<Customer>> + Send {
        async move {
            let byl = Byl::resolve().await?;
            let customer = match self.byl_customer_id().await? {
                Some(id) => byl.customers().find(id).await?,
                None => {
                    byl.customers()
                        .find_by_client_reference_id(&self.byl_client_reference_id())
                        .await?
                }
            };

            Ok(customer)
        }
    }

    /// Fetches all its subscriptions from Byl, ended ones included, and writes them here: after a
    /// missed webhook, or when the payer returns from a checkout.
    fn sync_byl_subscriptions(&self) -> impl Future<Output = laravel::Result<Vec<Subscription>>> + Send {
        async move {
            let byl = Byl::resolve().await?;
            let customer_id = match self.byl_customer_id().await? {
                Some(id) => Some(id),
                None => byl
                    .customers()
                    .find_by_client_reference_id_or_none(&self.byl_client_reference_id())
                    .await?
                    .and_then(|customer| customer.id),
            };
            let Some(customer_id) = customer_id else {
                return Ok(Vec::new());
            };

            let fetched_at = crate::now();
            let filters = SubscriptionFilters {
                customer_id: Some(customer_id),
                ..SubscriptionFilters::default()
            };
            let mut synced = Vec::new();
            for remote in byl.subscriptions().all(&filters).await? {
                if let Some(copy) = sync::record(&self.billable_key(), &remote, fetched_at).await? {
                    synced.push(copy);
                }
            }

            Ok(synced)
        }
    }

    /// Writes a subscription Byl returned as one of its own.
    fn record_byl_subscription(
        &self,
        remote: &data::Subscription,
    ) -> impl Future<Output = laravel::Result<Option<Subscription>>> + Send {
        async move { sync::record(&self.billable_key(), remote, crate::now()).await }
    }

    /// Starts a subscription to a price, by id or lookup key: through a checkout, or a free trial.
    fn new_subscription(&self, price: impl Into<PriceRef>) -> SubscriptionBuilder<'_, Self>
    where
        Self: Sized,
    {
        SubscriptionBuilder::new(self, price.into())
    }

    /// A one-off checkout for its customer:
    /// `team.checkout().await?.add_price_data(15000.0, "Shoes", 1, None).create().await?`.
    fn checkout(&self) -> impl Future<Output = laravel::Result<CheckoutBuilder>> + Send {
        async move {
            let customer_id = self.byl_customer_id_or_create().await?;

            Ok(Byl::resolve().await?.checkouts().builder().customer(customer_id))
        }
    }

    /// An invoice for its customer.
    fn invoice_for(
        &self,
        amount: f64,
        description: Option<&str>,
    ) -> impl Future<Output = laravel::Result<Invoice>> + Send {
        async move {
            let customer_id = self.byl_customer_id_or_create().await?;
            let invoice = crate::data::fields::compact([
                ("amount", serde_json::json!(amount)),
                ("description", serde_json::json!(description)),
                ("customer_id", serde_json::json!(customer_id)),
            ]);

            Ok(Byl::resolve().await?.invoices().create(invoice).await?)
        }
    }

    /// A billing portal session for its customer, valid for 30 minutes.
    fn billing_portal_session(&self) -> impl Future<Output = laravel::Result<PortalSession>> + Send {
        async move {
            let customer_id = self.byl_customer_id_or_create().await?;

            Ok(Byl::resolve()
                .await?
                .billing_portal()
                .create_session(customer_id)
                .await?)
        }
    }

    fn billing_portal_url(&self) -> impl Future<Output = laravel::Result<String>> + Send {
        async move {
            self.billing_portal_session()
                .await?
                .url
                .filter(|url| !url.is_empty())
                .ok_or_else(|| laravel::abort_with(502, "Byl created the billing portal session without a URL."))
        }
    }
}
