use laravel::config::Section;

/// Byl's settings, read from the environment. Override a field in `src/app.rs` with
/// `config.section_mut::<BylConfig>()`.
///
/// Byl is on when the project's API token, its id and the webhook's secret are all set
/// ([`is_configured`](Self::is_configured)). Until then the webhook route answers `404` and
/// [`Byl`](crate::Byl) refuses to send requests.
#[derive(Debug, Clone, Section)]
pub struct BylConfig {
    /// An API token from <https://byl.mn/user/api-tokens>, with write access for checkouts,
    /// invoices and subscriptions.
    #[env("BYL_TOKEN")]
    pub token: Option<String>,
    /// The project every endpoint belongs to. Reach another one with [`Byl::project`](crate::Byl::project).
    #[env("BYL_PROJECT_ID")]
    pub project_id: Option<String>,
    #[env("BYL_BASE_URL", default = "https://byl.mn")]
    pub base_url: String,
    /// The key Byl signs webhooks with, shown on the webhook's page in Byl's dashboard.
    #[env("BYL_WEBHOOK_SECRET")]
    pub webhook_secret: Option<String>,
    /// Seconds one attempt may take.
    #[env("BYL_TIMEOUT", default = 15)]
    pub timeout: u64,
    /// Attempts per request, the first included. Only failures worth repeating are retried:
    /// see [`Byl`](crate::Byl).
    #[env("BYL_RETRY_TIMES", default = 2)]
    pub retry_times: u32,
    /// Milliseconds between attempts.
    #[env("BYL_RETRY_SLEEP", default = 250)]
    pub retry_sleep: u64,
    /// Registers the webhook route, [`webhook::handle`](crate::webhook::handle), at `webhook_path`.
    /// Turn it off to mount the handler on a route of your own.
    #[env("BYL_WEBHOOK_ROUTE_ENABLED", default = true)]
    pub webhook_route_enabled: bool,
    #[env("BYL_WEBHOOK_PATH", default = "byl/webhook")]
    pub webhook_path: String,
    /// Byl resends a webhook that failed up to 3 times. With this on, an event id seen within
    /// `webhook_duplicate_ttl` seconds is acknowledged without dispatching its events again.
    #[env("BYL_WEBHOOK_PREVENT_DUPLICATES", default = false)]
    pub webhook_prevent_duplicates: bool,
    #[env("BYL_WEBHOOK_DUPLICATE_TTL", default = 86400)]
    pub webhook_duplicate_ttl: u64,
    /// Queues [`SyncSubscription`](crate::billing::SyncSubscription) for every `subscription.*`
    /// webhook while a [`BillableResolver`](crate::billing::BillableResolver) is registered.
    #[env("BYL_SYNC_WEBHOOKS", default = true)]
    pub sync_webhooks: bool,
    /// Where the [`subscribed`](crate::http::subscribed) middleware sends a visitor without a
    /// subscription. Without it they get a `403`.
    #[env("BYL_SUBSCRIBED_REDIRECT")]
    pub subscribed_redirect: Option<String>,
}

impl BylConfig {
    /// Whether the token, the project and the webhook secret are all set.
    pub fn is_configured(&self) -> bool {
        filled(&self.token) && filled(&self.project_id) && filled(&self.webhook_secret)
    }
}

pub(crate) fn filled(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|value| !value.trim().is_empty())
}
