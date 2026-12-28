use laravel::config::Section;
use laravel::console::{Console, command};

use crate::billing;
use crate::config::BylConfig;

/// Pull every subscription of the Byl project into `byl_subscriptions`, catching up on missed
/// webhooks. Schedule it daily, or call `billing::sync_all` from a task of your own.
#[command("byl:sync-subscriptions")]
pub async fn sync_subscriptions(
    /// Also cancel, in Byl and at once, the entitled subscriptions of deleted payers that the resolver's `cancels`
    /// allows: none by default. Only against production's database: cancelling can't be undone.
    #[arg(long)]
    cancel_orphans: bool,
    config: Section<BylConfig>,
    console: &mut Console,
) -> laravel::Result<u8> {
    if !config.is_configured() {
        console.error("Byl is not configured: set BYL_TOKEN, BYL_PROJECT_ID and BYL_WEBHOOK_SECRET.");

        return Ok(1);
    }

    let synced = billing::sync_all(cancel_orphans).await?;
    console.info(format!("Synced {synced} subscriptions from Byl."));

    Ok(0)
}
