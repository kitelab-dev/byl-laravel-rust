//! The events a verified webhook dispatches: [`WebhookReceived`] for every one, then the typed
//! event of a type this version knows. Each carries the [`WebhookEvent`] for the rest of the body.
//!
//! They derive `Queueable`, so a listener may be `#[listener(queued)]`.

use laravel::event::Event;
use laravel::queue::Queueable;

use crate::data::{Checkout, Invoice, Payment, Product, Subscription};
use crate::enums::WebhookEventType;
use crate::webhook::WebhookEvent;

/// Every verified webhook, whatever its type.
#[derive(Debug, Clone, Event, Queueable)]
pub struct WebhookReceived {
    pub event: WebhookEvent,
}

macro_rules! typed_events {
    ($($(#[$meta:meta])* $name:ident($field:ident: $ty:ty);)+) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, Event, Queueable)]
        pub struct $name {
            pub $field: $ty,
            pub event: WebhookEvent,
        }
    )+};
}

typed_events! {
    /// `invoice.paid`.
    InvoicePaid(invoice: Invoice);
    /// `invoice.void`.
    InvoiceVoided(invoice: Invoice);
    /// `checkout.completed`: paid. A bank transfer is paid only once the merchant confirms it.
    CheckoutCompleted(checkout: Checkout);
    /// `checkout.expired`.
    CheckoutExpired(checkout: Checkout);
    /// `subscription.created`.
    SubscriptionCreated(subscription: Subscription);
    /// `subscription.updated`.
    SubscriptionUpdated(subscription: Subscription);
    /// `subscription.renewed`: the next period was paid.
    SubscriptionRenewed(subscription: Subscription);
    /// `subscription.renewal_due`: the period ends soon; Byl reminds the payer.
    SubscriptionRenewalDue(subscription: Subscription);
    /// `subscription.past_due`: the period ended unpaid.
    SubscriptionPastDue(subscription: Subscription);
    /// `subscription.canceled`: access ended.
    SubscriptionCanceled(subscription: Subscription);
    /// `subscription.grace_ending`: the grace days after an unpaid period are running out.
    SubscriptionGraceEnding(subscription: Subscription);
    /// `subscription.winback_due`: a while after it ended, time to invite the payer back.
    SubscriptionWinbackDue(subscription: Subscription);
    /// `payment.awaiting_verification`: the payer reported a bank transfer. Nothing is paid until
    /// you confirm it, so grant nothing yet.
    PaymentAwaitingVerification(payment: Payment);
    /// `payment.verification_due`: a reported bank transfer still waits for confirmation.
    PaymentVerificationDue(payment: Payment);
}

/// `product.stock_low`: after a sale the product has 5 or fewer left, none, or was oversold
/// (`remaining_stock` below zero).
#[derive(Debug, Clone, Event, Queueable)]
pub struct ProductStockLow {
    pub product: Product,
    pub remaining_stock: Option<i64>,
    pub event: WebhookEvent,
}

/// Dispatches [`WebhookReceived`] and the event's typed event, in that order.
pub(crate) async fn dispatch(event: WebhookEvent) -> laravel::Result<()> {
    WebhookReceived { event: event.clone() }.dispatch().await?;

    use WebhookEventType as Type;
    let Some(kind) = event.kind() else {
        return Ok(());
    };
    match kind {
        Type::Test => {}
        Type::InvoicePaid => {
            InvoicePaid {
                invoice: event.invoice(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::InvoiceVoid => {
            InvoiceVoided {
                invoice: event.invoice(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::CheckoutCompleted => {
            CheckoutCompleted {
                checkout: event.checkout(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::CheckoutExpired => {
            CheckoutExpired {
                checkout: event.checkout(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::SubscriptionCreated => {
            SubscriptionCreated {
                subscription: event.subscription(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::SubscriptionUpdated => {
            SubscriptionUpdated {
                subscription: event.subscription(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::SubscriptionRenewed => {
            SubscriptionRenewed {
                subscription: event.subscription(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::SubscriptionRenewalDue => {
            SubscriptionRenewalDue {
                subscription: event.subscription(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::SubscriptionPastDue => {
            SubscriptionPastDue {
                subscription: event.subscription(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::SubscriptionCanceled => {
            SubscriptionCanceled {
                subscription: event.subscription(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::SubscriptionGraceEnding => {
            SubscriptionGraceEnding {
                subscription: event.subscription(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::SubscriptionWinbackDue => {
            SubscriptionWinbackDue {
                subscription: event.subscription(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::ProductStockLow => {
            ProductStockLow {
                product: event.product(),
                remaining_stock: crate::data::fields::Fields(event.object_data()).int("stock"),
                event,
            }
            .dispatch()
            .await?
        }
        Type::PaymentAwaitingVerification => {
            PaymentAwaitingVerification {
                payment: event.payment(),
                event,
            }
            .dispatch()
            .await?
        }
        Type::PaymentVerificationDue => {
            PaymentVerificationDue {
                payment: event.payment(),
                event,
            }
            .dispatch()
            .await?
        }
    }

    Ok(())
}
