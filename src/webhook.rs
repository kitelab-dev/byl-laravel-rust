//! Byl's webhooks: the signature, the event, and the route that turns each one into events of the
//! application.

use hmac::{Hmac, KeyInit, Mac};
use laravel::cache;
use laravel::config::Section;
use laravel::container::Inject;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Value, json};
use sha2::Sha256;

use crate::billing::{Billables, SyncSubscription};
use crate::config::BylConfig;
use crate::data::fields::Fields;
use crate::data::{Checkout, Invoice, Payment, Product, Subscription};
use crate::enums::WebhookEventType;
use crate::events;

/// The header carrying the signature.
pub const SIGNATURE_HEADER: &str = "Byl-Signature";

/// The signature Byl sends with a body: hex HMAC-SHA256 of the raw body, keyed by the webhook's
/// secret.
pub fn sign(body: &[u8], secret: &str) -> String {
    hex::encode(mac(body, secret).finalize().into_bytes())
}

/// Whether `signature` is the body's, compared in constant time. An empty secret verifies nothing.
///
/// The signature covers no timestamp, so an old request may be replayed: treat a webhook as a
/// hint to fetch the object from Byl, as [`SyncSubscription`] does, rather than as its state.
pub fn verify(body: &[u8], signature: &str, secret: &str) -> bool {
    if secret.is_empty() {
        return false;
    }

    hex::decode(signature.trim()).is_ok_and(|signature| mac(body, secret).verify_slice(&signature).is_ok())
}

fn mac(body: &[u8], secret: &str) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes a key of any length");
    mac.update(body);

    mac
}

/// A webhook's body.
#[derive(Debug, Clone, PartialEq)]
pub struct WebhookEvent {
    pub id: Option<i64>,
    pub project_id: Option<i64>,
    /// Such as `invoice.paid`; [`kind`](Self::kind) for the known ones.
    pub event_type: String,
    /// What `data.object` is: `invoice`, `checkout`, `subscription`, `payment` or `product`; from the type's
    /// prefix when the event doesn't name it.
    pub object: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    payload: Value,
}

/// A webhook's object, read by its kind.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant, reason = "read once per event, not stored")]
pub enum Resource {
    Invoice(Invoice),
    Checkout(Checkout),
    Subscription(Subscription),
    Payment(Payment),
    Product(Product),
}

impl WebhookEvent {
    pub fn from_value(value: &Value) -> Self {
        let data = Fields(value);
        let event_type = data.string("type").unwrap_or_default();
        // Byl names the object; an event without the name has it in its type, such as `invoice.paid`.
        let object = data
            .string("object")
            .or_else(|| event_type.split_once('.').map(|(object, _)| object.to_owned()));
        Self {
            id: data.int("id"),
            project_id: data.int("project_id"),
            event_type,
            object,
            created_at: data.date("created_at"),
            updated_at: data.date("updated_at"),
            payload: value.clone(),
        }
    }

    /// The event's type when this version knows it.
    pub fn kind(&self) -> Option<WebhookEventType> {
        self.event_type.parse().ok()
    }

    pub fn is(&self, kind: WebhookEventType) -> bool {
        self.event_type == kind.as_str()
    }

    /// `data.object`, the object the event is about.
    pub fn object_data(&self) -> &Value {
        Fields(&self.payload).object("data.object").unwrap_or(&Value::Null)
    }

    pub fn invoice(&self) -> Invoice {
        Invoice::from_value(self.object_data())
    }

    pub fn checkout(&self) -> Checkout {
        Checkout::from_value(self.object_data())
    }

    pub fn subscription(&self) -> Subscription {
        Subscription::from_value(self.object_data())
    }

    pub fn payment(&self) -> Payment {
        Payment::from_value(self.object_data())
    }

    pub fn product(&self) -> Product {
        Product::from_value(self.object_data())
    }

    /// The object as the type its `object` names.
    pub fn resource(&self) -> Option<Resource> {
        Some(match self.object.as_deref()? {
            "invoice" => Resource::Invoice(self.invoice()),
            "checkout" => Resource::Checkout(self.checkout()),
            "subscription" => Resource::Subscription(self.subscription()),
            "payment" => Resource::Payment(self.payment()),
            "product" => Resource::Product(self.product()),
            _ => return None,
        })
    }

    /// The whole body.
    pub fn raw(&self) -> &Value {
        &self.payload
    }

    /// A field of the body by dot-separated path.
    pub fn get(&self, path: &str) -> Option<&Value> {
        Fields(&self.payload).get(path)
    }
}

impl serde::Serialize for WebhookEvent {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.payload.serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for WebhookEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from_value(&<Value as serde::Deserialize>::deserialize(
            deserializer,
        )?))
    }
}

/// The webhook route, `POST {BYL_WEBHOOK_PATH}`: point the webhook in Byl's dashboard at it.
///
/// It answers `404` while Byl isn't configured, and `401` to a body without the right signature.
/// A verified event dispatches [`WebhookReceived`](events::WebhookReceived) and its typed event,
/// such as [`InvoicePaid`](events::InvoicePaid); a failing listener makes it answer `500`, so Byl
/// sends the event again (up to 3 times). A `subscription.*` event also queues
/// [`SyncSubscription`] while a [`BillableResolver`](crate::billing::BillableResolver) is
/// registered. Byl waits only 5 seconds, so queue slow listeners.
pub async fn handle(
    config: Section<BylConfig>,
    billables: Inject<Billables>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    if !config.is_configured() {
        laravel::abort!(404);
    }

    let body = request.content().or_abort(400)?;
    let signature = request.header(SIGNATURE_HEADER).unwrap_or_default();
    if !verify(body, signature, config.webhook_secret.as_deref().unwrap_or_default()) {
        laravel::abort!(401, "Invalid signature.");
    }

    let Some(payload) = serde_json::from_slice::<Value>(body).ok().filter(Value::is_object) else {
        laravel::abort!(400, "The body isn't a JSON object.");
    };
    let event = WebhookEvent::from_value(&payload);

    if config.webhook_prevent_duplicates
        && let Some(id) = event.id
    {
        let key = format!("byl:webhook:{}:{id}", event.project_id.unwrap_or_default());
        if !cache::add(&key, true, std::time::Duration::from_secs(config.webhook_duplicate_ttl)).await? {
            return Ok(Json(json!({ "received": true, "duplicate": true })));
        }
    }

    if config.sync_webhooks
        && billables.is_registered()
        && event.object.as_deref() == Some("subscription")
        && let Some(byl_id) = event.subscription().id.filter(|id| *id > 0)
    {
        SyncSubscription { byl_id }.dispatch().await?;
    }

    events::dispatch(event).await?;

    Ok(Json(json!({ "received": true })))
}
