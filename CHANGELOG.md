# Changelog

## 0.3.1

- `BillableResolver::cancels` says which subscriptions of a deleted payer a sync that cancels orphans may cancel. Define
  it when the Byl project also sells other products: without it, `byl:sync-subscriptions --cancel-orphans` still cancels
  all of them.
- `Billable::billing_portal_url` fails with a `502` when Byl returns no URL, instead of returning an empty one.

## 0.3.0

- Requires `laravel-rust` 0.7.

## 0.2.0

- Requires `laravel-rust` 0.4.

## 0.1.0

First release, at parity with the PHP package `kitelab-dev/byl-laravel` 0.2.0.

- `Byl` client: invoices, checkouts (with a builder), customers, subscriptions, payments and bank transfers,
  the billing portal; retries that never repeat a write Byl may have done.
- Typed data for Byl's objects, read leniently and keeping the raw JSON.
- Signed webhook route with throttling and a body limit, `WebhookReceived` and a typed event per event type,
  optional duplicate suppression.
- `Billable` and `BillableResolver`: local `byl_subscriptions` for access checks, kept current by
  `SyncSubscription` (re-fetches what a webhook names) and `byl:sync-subscriptions`, ordered by fetch time.
- `subscribed` middleware.
- `testing` feature: `BylFake`, factories and `FakeWebhook`.
