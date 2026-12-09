use std::sync::Arc;

use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::middleware::{LimitBody, Throttle};

use crate::billing::{BillableResolver, Billables};
use crate::config::BylConfig;
use crate::webhook;

laravel::db::migrations!(fn migrations = "database/migrations");

/// Registers Byl in an application: `providers.add(BylServiceProvider::new())` in `src/app.rs`.
///
/// It adds [`BylConfig`], the [`Byl`](crate::Byl) client, the `byl_subscriptions` migration, the
/// webhook route, the [`SyncSubscription`](crate::billing::SyncSubscription) job and the
/// `byl:sync-subscriptions` command. Give it a [`BillableResolver`] with
/// [`billables`](Self::billables) to keep subscriptions in sync from webhooks.
#[derive(Clone)]
pub struct BylServiceProvider {
    resolver: Option<Arc<dyn BillableResolver>>,
    migrations: bool,
}

impl BylServiceProvider {
    pub fn new() -> Self {
        Self {
            resolver: None,
            migrations: true,
        }
    }

    /// How Byl customers map to the application's payers.
    pub fn billables(mut self, resolver: impl BillableResolver) -> Self {
        self.resolver = Some(Arc::new(resolver));
        self
    }

    /// Leaves out the `byl_subscriptions` migration, for an application that only takes payments.
    pub fn without_migrations(mut self) -> Self {
        self.migrations = false;
        self
    }
}

impl Default for BylServiceProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ServiceProvider for BylServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.discover(env!("CARGO_CRATE_NAME"));
        app.instance(Billables::new(self.resolver.clone()));
        if self.migrations {
            app.migrations().add(migrations());
        }

        let config = app.config().section::<BylConfig>();
        if config.webhook_route_enabled {
            let path = format!("/{}", config.webhook_path.trim_matches('/'));
            app.routing().routes(move |route| {
                // Anyone may post before the signature is checked, and Byl's events are a few kilobytes.
                route.post(&path, webhook::handle).middleware((
                    Throttle::per_minute(120).bucket("byl-webhook"),
                    LimitBody::bytes(64 * 1024),
                ));
            });
        }
    }
}
