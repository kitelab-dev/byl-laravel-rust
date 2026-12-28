#![allow(dead_code)]

use laravel::Application;
use laravel::container::Registrar;
use laravel::foundation::{ApplicationBuilder, ServiceProvider};
use laravel::http::Request;
use laravel_byl::BylServiceProvider;
use laravel_byl::billing::{Billable, BillableKey, BillableResolver, Payer};
use laravel_byl::data;
use laravel_byl::http::subscribed;

/// A payer of the test application. References are `payer_{id}`; ids from 900 are deleted payers.
pub struct Account {
    pub id: i64,
}

impl Billable for Account {
    const BILLABLE_TYPE: &'static str = "account";

    fn billable_id(&self) -> i64 {
        self.id
    }

    fn byl_client_reference_id(&self) -> String {
        format!("payer_{}", self.id)
    }

    fn byl_customer_name(&self) -> Option<String> {
        Some(format!("Account {}", self.id))
    }

    fn byl_customer_email(&self) -> Option<String> {
        Some(format!("account{}@example.com", self.id))
    }
}

pub struct Accounts;

#[async_trait::async_trait]
impl BillableResolver for Accounts {
    async fn resolve(&self, client_reference_id: &str) -> laravel::Result<Payer> {
        let Some(id) = client_reference_id
            .strip_prefix("payer_")
            .and_then(|id| id.parse::<i64>().ok())
        else {
            return Ok(Payer::Unknown);
        };

        Ok(match id {
            900.. => Payer::Deleted,
            _ => Payer::Found(BillableKey::new(Account::BILLABLE_TYPE, id)),
        })
    }

    fn cancels(&self, remote: &data::Subscription) -> bool {
        remote.lookup_key.as_deref() == Some("starter_monthly")
    }

    async fn for_request(&self, request: &Request) -> laravel::Result<Option<BillableKey>> {
        Ok(request
            .header("x-account")
            .and_then(|id| id.parse().ok())
            .map(|id| BillableKey::new(Account::BILLABLE_TYPE, id)))
    }
}

/// The payers of [`Accounts`], without saying which subscriptions a sync may cancel.
struct AccountsWithoutCancels;

#[async_trait::async_trait]
impl BillableResolver for AccountsWithoutCancels {
    async fn resolve(&self, client_reference_id: &str) -> laravel::Result<Payer> {
        Accounts.resolve(client_reference_id).await
    }
}

/// Pages behind the `subscribed` middleware.
struct Pages;

impl ServiceProvider for Pages {
    fn register(&self, app: &mut Registrar) {
        app.routing().routes(|route| {
            route.get("/dashboard", page).middleware(subscribed(None));
            route.get("/pro", page).middleware(subscribed(Some("pro_monthly")));
        });
    }
}

async fn page() -> &'static str {
    "ok"
}

/// An application with Byl configured, its payers resolved by [`Accounts`].
pub fn configure() -> ApplicationBuilder {
    unconfigured().with_envs(laravel_byl::testing::ENV)
}

/// An application without Byl's settings.
pub fn unconfigured() -> ApplicationBuilder {
    with_billables(Accounts)
}

fn with_billables(resolver: impl BillableResolver) -> ApplicationBuilder {
    let byl = BylServiceProvider::new().billables(resolver);

    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(byl);
            providers.add(Pages);
        })
        .with_envs([
            ("APP_ENV", "testing"),
            ("DB_CONNECTION", "sqlite"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("CACHE_STORE", "memory"),
            ("QUEUE_CONNECTION", "sync"),
            ("SESSION_DRIVER", "memory"),
            ("BYL_TOKEN", ""),
            ("BYL_PROJECT_ID", ""),
            ("BYL_WEBHOOK_SECRET", ""),
        ])
        .refresh_database()
}

pub fn create() -> Application {
    configure().create()
}

/// An application with Byl configured, whose resolver doesn't define `cancels`.
pub fn create_without_cancels() -> Application {
    with_billables(AccountsWithoutCancels)
        .with_envs(laravel_byl::testing::ENV)
        .create()
}

pub fn create_unconfigured() -> Application {
    unconfigured().create()
}
