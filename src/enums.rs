//! The values Byl sends for statuses and kinds. A value this version doesn't know reads as `None`
//! on the data types; the raw string stays in their `raw()`.

use laravel::prelude::Enum;
use serde::{Deserialize, Serialize};

macro_rules! byl_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$variant_meta:meta])* $variant:ident = $value:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$variant_meta])* #[serde(rename = $value)] $variant),+
        }

        impl $name {
            /// The value Byl sends.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $value),+
                }
            }
        }

        impl std::str::FromStr for $name {
            type Err = UnknownValue;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value {
                    $($value => Ok(Self::$variant),)+
                    _ => Err(UnknownValue(value.to_owned())),
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

/// A value Byl sent that this version of the crate doesn't know.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown Byl value `{0}`")]
pub struct UnknownValue(pub String);

byl_enum!(CheckoutMode {
    Payment = "payment",
    Subscription = "subscription",
});

byl_enum!(CheckoutStatus {
    Open = "open",
    /// The payer reported a bank transfer the merchant hasn't confirmed: not paid yet.
    Pending = "pending",
    Complete = "complete",
    Expired = "expired",
});

impl CheckoutStatus {
    pub fn is_complete(self) -> bool {
        self == Self::Complete
    }

    pub fn is_pending(self) -> bool {
        self == Self::Pending
    }
}

byl_enum!(InvoiceStatus {
    Draft = "draft",
    Open = "open",
    Paid = "paid",
    Void = "void",
});

impl InvoiceStatus {
    pub fn is_paid(self) -> bool {
        self == Self::Paid
    }

    pub fn is_payable(self) -> bool {
        self == Self::Open
    }
}

byl_enum!(
    /// How a payment is made, chosen when creating one.
    PaymentMethodType {
        Qpay = "qpay",
        Golomt = "golomt",
        Pocket = "pocket",
        BankTransfer = "bank_transfer",
    }
);

byl_enum!(PaymentStatus {
    /// For a bank transfer: the merchant hasn't confirmed it yet.
    Pending = "pending",
    Paid = "paid",
    Failed = "failed",
    Refunded = "refunded",
});

impl PaymentStatus {
    pub fn is_paid(self) -> bool {
        self == Self::Paid
    }

    pub fn is_pending(self) -> bool {
        self == Self::Pending
    }
}

byl_enum!(PriceType {
    OneTime = "one_time",
    Recurring = "recurring",
});

impl PriceType {
    pub fn is_recurring(self) -> bool {
        self == Self::Recurring
    }
}

byl_enum!(RecurringInterval {
    Month = "month",
    Year = "year",
});

/// A subscription's status. Its database column is the same string, through [`Enum`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionStatus {
    Trialing,
    Active,
    /// The period ended unpaid, but Byl's grace period keeps the subscription going.
    PastDue,
    Canceled,
}

impl SubscriptionStatus {
    /// Whether the payer keeps access: every status but `canceled`, as Byl advises.
    pub fn is_entitled(self) -> bool {
        self != Self::Canceled
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trialing => "trialing",
            Self::Active => "active",
            Self::PastDue => "past_due",
            Self::Canceled => "canceled",
        }
    }
}

impl std::str::FromStr for SubscriptionStatus {
    type Err = UnknownValue;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(match value {
            "trialing" => Self::Trialing,
            "active" => Self::Active,
            "past_due" => Self::PastDue,
            "canceled" => Self::Canceled,
            _ => return Err(UnknownValue(value.to_owned())),
        })
    }
}

impl std::fmt::Display for SubscriptionStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

byl_enum!(
    /// The webhook event types this version knows. [`WebhookEvent::kind`](crate::webhook::WebhookEvent::kind)
    /// is `None` for others; their type is still in `event_type`.
    WebhookEventType {
        Test = "test",
        InvoicePaid = "invoice.paid",
        InvoiceVoid = "invoice.void",
        CheckoutCompleted = "checkout.completed",
        CheckoutExpired = "checkout.expired",
        SubscriptionCreated = "subscription.created",
        SubscriptionUpdated = "subscription.updated",
        SubscriptionRenewed = "subscription.renewed",
        SubscriptionRenewalDue = "subscription.renewal_due",
        SubscriptionPastDue = "subscription.past_due",
        SubscriptionCanceled = "subscription.canceled",
        SubscriptionGraceEnding = "subscription.grace_ending",
        SubscriptionWinbackDue = "subscription.winback_due",
        ProductStockLow = "product.stock_low",
        PaymentAwaitingVerification = "payment.awaiting_verification",
        PaymentVerificationDue = "payment.verification_due",
    }
);
