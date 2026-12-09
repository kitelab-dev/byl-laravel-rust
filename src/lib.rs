#![doc = include_str!("../README.md")]

pub mod billing;
mod checkout;
mod client;
pub mod config;
mod console;
pub mod data;
mod endpoints;
pub mod enums;
mod error;
pub mod events;
pub mod http;
mod provider;
#[cfg(feature = "testing")]
pub mod testing;
pub mod webhook;

pub use checkout::{AdjustableQuantity, CheckoutBuilder, CustomField, CustomFieldType};
pub use client::Byl;
pub use config::BylConfig;
pub use console::sync_subscriptions;
pub use endpoints::{
    BillingPortal, Checkouts, Customers, Invoices, NewCustomer, NewInvoice, Payments, PriceRef, SubscriptionFilters,
    Subscriptions,
};
pub use error::{ApiError, Error, Result};
pub use provider::BylServiceProvider;

/// The application's time, which a test may have moved, or the system's outside an application,
/// so data types work anywhere.
pub(crate) fn now() -> laravel::time::Timestamp {
    match laravel::context::Context::current() {
        Some(_) => laravel::now().timestamp(),
        None => laravel::time::Timestamp::now(),
    }
}
