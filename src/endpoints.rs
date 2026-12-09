//! The API's endpoints, grouped as Byl's documentation groups them.

use serde::Serialize;
use serde_json::{Value, json};

use crate::CheckoutBuilder;
use crate::client::{Byl, data};
use crate::data::fields::compact;
use crate::data::{
    Checkout, CreatedCheckout, CreatedPayment, Customer, DeletedInvoice, Invoice, Page, Payment, PortalSession,
    Subscription,
};
use crate::enums::{PaymentMethodType, SubscriptionStatus};
use crate::error::{Error, Result};

/// A price, by its Byl id or its lookup key (such as `starter_monthly`). A string of digits is an
/// id, as the PHP SDK reads it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum PriceRef {
    Id(i64),
    LookupKey(String),
}

impl PriceRef {
    /// The request field Byl expects: `price_id` for an id, `price` for a lookup key.
    pub(crate) fn parameter(&self) -> (&'static str, Value) {
        match self {
            PriceRef::Id(id) => ("price_id", json!(id)),
            PriceRef::LookupKey(key) => ("price", json!(key)),
        }
    }
}

impl From<i64> for PriceRef {
    fn from(id: i64) -> Self {
        PriceRef::Id(id)
    }
}

impl From<&str> for PriceRef {
    fn from(price: &str) -> Self {
        price
            .parse()
            .map_or_else(|_| PriceRef::LookupKey(price.to_owned()), PriceRef::Id)
    }
}

impl From<String> for PriceRef {
    fn from(price: String) -> Self {
        PriceRef::from(price.as_str())
    }
}

impl From<&String> for PriceRef {
    fn from(price: &String) -> Self {
        PriceRef::from(price.as_str())
    }
}

impl std::fmt::Display for PriceRef {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PriceRef::Id(id) => write!(formatter, "{id}"),
            PriceRef::LookupKey(key) => formatter.write_str(key),
        }
    }
}

/// Percent-encodes a value as one path segment.
pub(crate) fn segment(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// Checkouts: <https://byl.mn/docs/api/checkouts>.
pub struct Checkouts<'a>(pub(crate) &'a Byl);

impl Checkouts<'_> {
    /// Creates a checkout from a [`CheckoutBuilder`] or any JSON body. Byl returns its id and page.
    pub async fn create(&self, checkout: impl Serialize) -> Result<CreatedCheckout> {
        Ok(CreatedCheckout::from_value(data(
            &self.0.post("checkouts", checkout).await?,
        )))
    }

    /// A fluent builder for the checkout's body:
    ///
    /// ```no_run
    /// # async fn example(byl: &byl_laravel::Byl) -> byl_laravel::Result<()> {
    /// let checkout = byl
    ///     .checkouts()
    ///     .builder()
    ///     .success_url("https://example.com/thanks")
    ///     .add_price("starter_monthly", 1)
    ///     .customer(12)
    ///     .create()
    ///     .await?;
    /// # Ok(()) }
    /// ```
    pub fn builder(&self) -> CheckoutBuilder {
        CheckoutBuilder::new(self.0.clone())
    }

    pub async fn find(&self, id: i64) -> Result<Checkout> {
        Ok(Checkout::from_value(data(
            &self.0.get(&format!("checkouts/{id}"), ()).await?,
        )))
    }
}

/// A customer to create or update: `email`, `name`, `phone`, `client_reference_id`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct NewCustomer {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    /// Your id for the payer. With it, creating is an upsert.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_reference_id: Option<String>,
}

/// Customers: <https://byl.mn/docs/api/customers>.
pub struct Customers<'a>(pub(crate) &'a Byl);

impl Customers<'_> {
    /// Creates a customer. With a `client_reference_id` it updates the customer that has it
    /// instead, so it's safe to call before every checkout.
    pub async fn create(&self, customer: impl Serialize) -> Result<Customer> {
        Ok(Customer::from_value(data(&self.0.post("customers", customer).await?)))
    }

    /// [`create`](Self::create), named for what it does with a `client_reference_id`.
    pub async fn upsert(&self, customer: impl Serialize) -> Result<Customer> {
        self.create(customer).await
    }

    /// The customer, with the subscriptions that grant access.
    pub async fn find(&self, id: i64) -> Result<Customer> {
        Ok(Customer::from_value(data(
            &self.0.get(&format!("customers/{id}"), ()).await?,
        )))
    }

    /// The customer with your id; [`Error::NotFound`] without one.
    pub async fn find_by_client_reference_id(&self, client_reference_id: &str) -> Result<Customer> {
        let path = format!("customers/by-client-reference-id/{}", segment(client_reference_id));

        Ok(Customer::from_value(data(&self.0.get(&path, ()).await?)))
    }

    pub async fn find_by_client_reference_id_or_none(&self, client_reference_id: &str) -> Result<Option<Customer>> {
        none_if_missing(self.find_by_client_reference_id(client_reference_id).await)
    }
}

/// An invoice to create: `amount` is required.
#[derive(Clone, Debug, Default, Serialize)]
pub struct NewInvoice {
    pub amount: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Open it for payment at once (the default), or leave it a draft.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_advance: Option<bool>,
    /// `YYYY-MM-DD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub customer_id: Option<i64>,
    /// Your id for it, such as an order number, up to 48 characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_reference_id: Option<String>,
}

/// Invoices: <https://byl.mn/docs/api/invoices>.
pub struct Invoices<'a>(pub(crate) &'a Byl);

impl Invoices<'_> {
    pub async fn create(&self, invoice: impl Serialize) -> Result<Invoice> {
        Ok(Invoice::from_value(data(&self.0.post("invoices", invoice).await?)))
    }

    /// An invoice for an amount, with an optional description.
    pub async fn create_for(&self, amount: f64, description: Option<&str>, auto_advance: bool) -> Result<Invoice> {
        self.create(compact([
            ("amount", json!(amount)),
            ("description", json!(description)),
            ("auto_advance", json!(auto_advance)),
        ]))
        .await
    }

    pub async fn find(&self, id: i64) -> Result<Invoice> {
        Ok(Invoice::from_value(data(
            &self.0.get(&format!("invoices/{id}"), ()).await?,
        )))
    }

    /// The latest invoice with your id; [`Error::NotFound`] without one.
    pub async fn find_by_client_reference_id(&self, client_reference_id: &str) -> Result<Invoice> {
        let path = format!("invoices/by-client-reference-id/{}", segment(client_reference_id));

        Ok(Invoice::from_value(data(&self.0.get(&path, ()).await?)))
    }

    pub async fn find_by_client_reference_id_or_none(&self, client_reference_id: &str) -> Result<Option<Invoice>> {
        none_if_missing(self.find_by_client_reference_id(client_reference_id).await)
    }

    /// Voids an unpaid invoice: it takes no payment afterwards.
    pub async fn void(&self, id: i64) -> Result<Invoice> {
        Ok(Invoice::from_value(data(
            &self.0.post(&format!("invoices/{id}/void"), json!({})).await?,
        )))
    }

    pub async fn delete(&self, id: i64) -> Result<DeletedInvoice> {
        Ok(DeletedInvoice::from_value(data(
            &self.0.delete(&format!("invoices/{id}")).await?,
        )))
    }
}

/// Payments and bank transfers: <https://byl.mn/docs/api/bank-transfers>.
pub struct Payments<'a>(pub(crate) &'a Byl);

impl Payments<'_> {
    /// Starts paying an invoice on your own page: show QPay's [`qr_text`](CreatedPayment::qr_text)
    /// or [`deeplinks`](CreatedPayment::deeplinks), or send the payer to Golomt's
    /// [`redirect_url`](CreatedPayment::redirect_url).
    pub async fn create(&self, invoice_id: i64, method: PaymentMethodType) -> Result<CreatedPayment> {
        let response = self
            .0
            .post(
                "payments",
                json!({ "invoice_id": invoice_id, "method": method.as_str() }),
            )
            .await?;

        Ok(CreatedPayment::from_value(&response))
    }

    /// Confirms a bank transfer reached the account, which pays its checkout or invoice and sends
    /// the usual webhooks. `received_amount` is what the statement shows; when it differs from what
    /// was expected Byl refuses unless `acknowledge_mismatch`.
    pub async fn confirm_bank_transfer(
        &self,
        payment_id: &str,
        received_amount: f64,
        acknowledge_mismatch: bool,
    ) -> Result<Payment> {
        let path = format!("payments/{}/bank-transfer/confirm", segment(payment_id));
        let body = json!({ "received_amount": received_amount, "acknowledge_mismatch": acknowledge_mismatch });

        Ok(Payment::from_value(data(&self.0.post(&path, body).await?)))
    }

    /// Rejects a bank transfer that never arrived. The payer sees `reason` (up to 255 characters).
    pub async fn reject_bank_transfer(&self, payment_id: &str, reason: &str) -> Result<Payment> {
        let path = format!("payments/{}/bank-transfer/reject", segment(payment_id));

        Ok(Payment::from_value(data(
            &self.0.post(&path, json!({ "reason": reason })).await?,
        )))
    }
}

/// Filters for [`Subscriptions::list`].
#[derive(Clone, Debug, Default, Serialize)]
pub struct SubscriptionFilters {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub customer_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_id: Option<i64>,
    /// A lookup key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<SubscriptionStatus>,
}

/// Subscriptions: <https://byl.mn/docs/api/subscriptions>.
pub struct Subscriptions<'a>(pub(crate) &'a Byl);

impl Subscriptions<'_> {
    /// A page of the project's subscriptions, from 1.
    pub async fn list(&self, filters: &SubscriptionFilters, page: i64) -> Result<Page<Subscription>> {
        let mut query = serde_json::to_value(filters).unwrap_or_else(|_| json!({}));
        query["page"] = json!(page);
        let response = self.0.get("subscriptions", query).await?;

        let mut result = Page::from_value(&response, Subscription::from_value);
        if response.pointer("/meta/current_page").is_none_or(Value::is_null) {
            result.current_page = page;
        }

        Ok(result)
    }

    /// Every page of [`list`](Self::list).
    pub async fn all(&self, filters: &SubscriptionFilters) -> Result<Vec<Subscription>> {
        let mut subscriptions = Vec::new();
        let mut page = 1;
        loop {
            let result = self.list(filters, page).await?;
            let more = result.has_more_pages();
            subscriptions.extend(result);
            if !more {
                return Ok(subscriptions);
            }
            page += 1;
        }
    }

    pub async fn find(&self, id: i64) -> Result<Subscription> {
        Ok(Subscription::from_value(data(
            &self.0.get(&format!("subscriptions/{id}"), ()).await?,
        )))
    }

    /// The first page of a customer's subscriptions.
    pub async fn for_customer(
        &self,
        customer_id: i64,
        status: Option<SubscriptionStatus>,
    ) -> Result<Page<Subscription>> {
        let filters = SubscriptionFilters {
            customer_id: Some(customer_id),
            status,
            ..SubscriptionFilters::default()
        };

        self.list(&filters, 1).await
    }

    /// Starts a free trial of 1 to 365 days. A customer gets one trial per product.
    pub async fn start_trial(
        &self,
        customer_id: i64,
        price: impl Into<PriceRef>,
        trial_days: u32,
    ) -> Result<Subscription> {
        let (field, value) = price.into().parameter();
        let mut body = json!({ "customer_id": customer_id, "trial_days": trial_days });
        body[field] = value;

        Ok(Subscription::from_value(data(
            &self.0.post("subscriptions", body).await?,
        )))
    }

    /// Cancels at the period's end: access holds until then.
    pub async fn cancel(&self, id: i64) -> Result<Subscription> {
        self.cancel_with(id, json!({})).await
    }

    /// Cancels at once, ending access now.
    pub async fn cancel_now(&self, id: i64) -> Result<Subscription> {
        self.cancel_with(id, json!({ "mode": "immediately" })).await
    }

    async fn cancel_with(&self, id: i64, body: Value) -> Result<Subscription> {
        Ok(Subscription::from_value(data(
            &self.0.post(&format!("subscriptions/{id}/cancel"), body).await?,
        )))
    }

    /// Takes back a cancellation before the period ends.
    pub async fn resume(&self, id: i64) -> Result<Subscription> {
        Ok(Subscription::from_value(data(
            &self.0.post(&format!("subscriptions/{id}/resume"), json!({})).await?,
        )))
    }

    /// Switches to another recurring price when the current period ends: nothing is billed now,
    /// and the next renewal is billed at the new price. The subscription's own price cancels the
    /// switch. Byl refuses (`422`) for a trial, a subscription being canceled, one whose period
    /// ended, or one whose next period is already paid.
    pub async fn schedule(&self, id: i64, price: impl Into<PriceRef>) -> Result<Subscription> {
        let (field, value) = price.into().parameter();
        let path = format!("subscriptions/{id}/schedule");
        let mut body = json!({});
        body[field] = value;

        Ok(Subscription::from_value(data(&self.0.post(&path, body).await?)))
    }

    /// Cancels a scheduled switch: the subscription renews at its current price.
    pub async fn cancel_schedule(&self, id: i64) -> Result<Subscription> {
        Ok(Subscription::from_value(data(
            &self.0.delete(&format!("subscriptions/{id}/schedule")).await?,
        )))
    }
}

/// The billing portal: <https://byl.mn/docs/api/billing-portal>.
pub struct BillingPortal<'a>(pub(crate) &'a Byl);

impl BillingPortal<'_> {
    /// A portal session for the customer, valid for 30 minutes: create one each time they open it.
    pub async fn create_session(&self, customer_id: i64) -> Result<PortalSession> {
        let response = self
            .0
            .post("billing-portal/sessions", json!({ "customer_id": customer_id }))
            .await?;

        Ok(PortalSession::from_value(data(&response)))
    }
}

fn none_if_missing<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::NotFound) => Ok(None),
        Err(error) => Err(error),
    }
}
