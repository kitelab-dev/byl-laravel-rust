//! Writing Byl's subscriptions into `byl_subscriptions`.

use laravel::config::Section;
use laravel::container::Inject;
use laravel::db;
use laravel::model::{create, update};
use laravel::queue::{Queueable, job};
use laravel::time::Timestamp;

use crate::billing::{BillableKey, Billables, Payer, Subscription};
use crate::client::Byl;
use crate::config::BylConfig;
use crate::data;
use crate::endpoints::SubscriptionFilters;
use crate::enums::SubscriptionStatus;
use crate::error::Error;

/// Writes a subscription Byl returned, from a fetch started at `fetched_at`, as the payer's row.
/// Returns the row, unchanged when it already holds a fetch that started later, and `None` for a
/// subscription without an id.
pub async fn record(
    key: &BillableKey,
    remote: &data::Subscription,
    fetched_at: Timestamp,
) -> laravel::Result<Option<Subscription>> {
    let Some(byl_id) = remote.id else {
        return Ok(None);
    };
    let status = remote.status.unwrap_or(SubscriptionStatus::Canceled);

    db::transaction(async |_| {
        let copy = Subscription::query()
            .filter(Subscription::byl_id.eq(byl_id))
            .lock_for_update()
            .first()
            .await?;

        let Some(mut copy) = copy else {
            let created = create!(Subscription {
                billable_type: key.billable_type.as_str(),
                billable_id: key.billable_id,
                byl_id,
                byl_customer_id: remote.customer_id,
                product_id: remote.product_id,
                price_id: remote.price_id,
                lookup_key: remote.lookup_key.clone(),
                status,
                current_period_start: remote.current_period_start,
                current_period_end: remote.current_period_end,
                trial_ends_at: remote.trial_ends_at,
                canceled_at: remote.canceled_at,
                is_test: remote.is_test,
                fetched_at,
            })
            .await?;

            return Ok(Some(created));
        };
        if copy.fetched_at > fetched_at {
            return Ok(Some(copy));
        }

        // Some responses leave the lookup key out: keep the known one, unless the price changed.
        let lookup_key = match &remote.lookup_key {
            None if remote.price_id.is_none() || remote.price_id == copy.price_id => copy.lookup_key.clone(),
            lookup_key => lookup_key.clone(),
        };
        update!(copy {
            billable_type: key.billable_type.as_str(),
            billable_id: key.billable_id,
            byl_customer_id: remote.customer_id.or(copy.byl_customer_id),
            product_id: remote.product_id.or(copy.product_id),
            price_id: remote.price_id.or(copy.price_id),
            lookup_key,
            status,
            current_period_start: remote.current_period_start,
            current_period_end: remote.current_period_end,
            trial_ends_at: remote.trial_ends_at,
            canceled_at: remote.canceled_at,
            is_test: remote.is_test,
            fetched_at,
        })
        .await?;

        Ok(Some(copy))
    })
    .await
}

/// Writes a subscription Byl returned to the row of the payer its customer's
/// `client_reference_id` names, through the registered [`BillableResolver`](crate::billing::BillableResolver).
///
/// With `cancel_orphans`, an entitled subscription whose payer was deleted is canceled in Byl at
/// once, so Byl stops reminding them to pay, if the resolver's
/// [`cancels`](crate::billing::BillableResolver::cancels) allows it, which it doesn't by default.
/// Cancelling can't be undone: pass it only where the database is production's, never from a copy
/// of it.
pub async fn sync(
    remote: &data::Subscription,
    fetched_at: Timestamp,
    cancel_orphans: bool,
) -> laravel::Result<Option<Subscription>> {
    let billables = laravel::resolve::<Billables>().await?;
    let Some(resolver) = billables.resolver() else {
        return Ok(None);
    };
    let Some(reference) = remote
        .customer
        .as_ref()
        .and_then(|customer| customer.client_reference_id.as_deref())
        .filter(|reference| !reference.is_empty())
    else {
        return Ok(None);
    };

    match resolver.resolve(reference).await? {
        Payer::Found(key) => record(&key, remote, fetched_at).await,
        Payer::Deleted if cancel_orphans && remote.is_entitled() => {
            let Some(byl_id) = remote.id else {
                return Ok(None);
            };
            if !resolver.cancels(remote) {
                tracing::info!(
                    byl_subscription_id = byl_id,
                    "left the Byl subscription of a deleted payer alone: the resolver's `cancels` doesn't allow it"
                );
                return Ok(None);
            }
            match Byl::resolve().await?.subscriptions().cancel_now(byl_id).await {
                Ok(_) => tracing::info!(
                    byl_subscription_id = byl_id,
                    "canceled the Byl subscription of a deleted payer"
                ),
                Err(error) if error.is_conflict() => {}
                Err(error) => return Err(error.into()),
            }

            Ok(None)
        }
        Payer::Deleted | Payer::Unknown => Ok(None),
    }
}

/// Writes every subscription of the Byl project, catching up on missed webhooks, and returns how
/// many there were. See [`sync`] for `cancel_orphans`.
pub async fn sync_all(cancel_orphans: bool) -> laravel::Result<u64> {
    let byl = Byl::resolve().await?;
    let mut synced = 0;
    let mut page = 1;
    loop {
        let fetched_at = crate::now();
        let result = byl.subscriptions().list(&SubscriptionFilters::default(), page).await?;
        for remote in &result {
            sync(remote, fetched_at, cancel_orphans).await?;
            synced += 1;
        }
        if !result.has_more_pages() {
            return Ok(synced);
        }
        page += 1;
    }
}

/// Fetches one subscription from Byl and writes its row, after a webhook said it changed. The
/// webhook's body is never written: Byl neither orders nor dedupes events. Running it twice is
/// harmless.
#[derive(Debug, Clone, Queueable)]
pub struct SyncSubscription {
    pub byl_id: i64,
}

#[job(
    name = "laravel_byl::billing::SyncSubscription",
    tries = 5,
    backoff = [10.seconds(), 1.minutes(), 5.minutes(), 30.minutes()]
)]
impl SyncSubscription {
    async fn handle(self, config: Section<BylConfig>, byl: Inject<Byl>) -> laravel::Result<()> {
        if !config.is_configured() {
            return Ok(());
        }

        let fetched_at = crate::now();
        let remote = match byl.subscriptions().find(self.byl_id).await {
            Ok(remote) => remote,
            Err(Error::NotFound) => {
                tracing::warn!(byl_subscription_id = self.byl_id, "Byl has no such subscription");
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };

        sync(&remote, fetched_at, false).await.map(drop)
    }
}
