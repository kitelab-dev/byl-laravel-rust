//! Subscription billing: a local copy of the payers' Byl subscriptions, the [`Billable`] trait for
//! the model that pays, and keeping the copy current from webhooks and Byl's API.
//!
//! The application tells the crate who its payers are with a [`BillableResolver`], given to
//! [`BylServiceProvider::billables`](crate::BylServiceProvider::billables).

use std::sync::Arc;

use laravel::http::Request;
use serde::{Deserialize, Serialize};

use crate::data;

mod billable;
mod builder;
mod subscription;
pub(crate) mod sync;

pub use billable::Billable;
pub use builder::SubscriptionBuilder;
pub use subscription::Subscription;
pub use sync::{SyncSubscription, record, sync, sync_all};

/// A payer: a row of one of the application's tables.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BillableKey {
    pub billable_type: String,
    pub billable_id: i64,
}

impl BillableKey {
    pub fn new(billable_type: impl Into<String>, billable_id: i64) -> Self {
        Self {
            billable_type: billable_type.into(),
            billable_id,
        }
    }
}

/// Who a Byl customer's `client_reference_id` is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payer {
    Found(BillableKey),
    /// One of yours that no longer exists, such as a deleted team. A sync that cancels orphans
    /// cancels those of its subscriptions that [`BillableResolver::cancels`] allows: none by default.
    Deleted,
    /// Not one of yours, such as a customer made by hand in Byl's dashboard: left alone.
    Unknown,
}

/// Maps Byl customers to the application's payers.
///
/// ```ignore
/// struct Teams;
///
/// #[async_trait::async_trait]
/// impl BillableResolver for Teams {
///     async fn resolve(&self, client_reference_id: &str) -> laravel::Result<Payer> {
///         if !client_reference_id.starts_with("team_") {
///             return Ok(Payer::Unknown);
///         }
///         Ok(match Team::first_where(Team::public_id.eq(client_reference_id)).await? {
///             Some(team) => Payer::Found(team.billable_key()),
///             None => Payer::Deleted,
///         })
///     }
///
///     // Only for a sync that cancels orphans.
///     fn cancels(&self, remote: &data::Subscription) -> bool {
///         matches!(remote.lookup_key.as_deref(), Some("starter_monthly" | "pro_monthly"))
///     }
/// }
/// ```
#[async_trait::async_trait]
pub trait BillableResolver: Send + Sync + 'static {
    /// The payer whose [`byl_client_reference_id`](Billable::byl_client_reference_id) this is.
    async fn resolve(&self, client_reference_id: &str) -> laravel::Result<Payer>;

    /// Whether a sync that cancels orphans may cancel this subscription of a deleted payer. None by default, as the
    /// Byl project may sell other things too and cancelling can't be undone: return `true` for your own prices.
    fn cancels(&self, remote: &data::Subscription) -> bool {
        let _ = remote;

        false
    }

    /// The payer a request acts for, which the [`subscribed`](crate::http::subscribed) middleware
    /// checks. Without one, the middleware refuses.
    async fn for_request(&self, request: &Request) -> laravel::Result<Option<BillableKey>> {
        let _ = request;

        Ok(None)
    }
}

/// The application's [`BillableResolver`], when it registered one. In the container.
#[derive(Clone, Default)]
pub struct Billables(Option<Arc<dyn BillableResolver>>);

impl Billables {
    pub(crate) fn new(resolver: Option<Arc<dyn BillableResolver>>) -> Self {
        Self(resolver)
    }

    pub fn is_registered(&self) -> bool {
        self.0.is_some()
    }

    pub fn resolver(&self) -> Option<&dyn BillableResolver> {
        self.0.as_deref()
    }
}
