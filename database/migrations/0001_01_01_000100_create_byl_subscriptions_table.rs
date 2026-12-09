use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("byl_subscriptions", |table| {
            table.id();
            table.string("billable_type").length(64);
            table.big_integer("billable_id");
            table.big_integer("byl_id").unique();
            table.big_integer("byl_customer_id").nullable();
            table.big_integer("product_id").nullable();
            table.big_integer("price_id").nullable();
            table.string("lookup_key").length(200).nullable();
            table.string("status").length(16);
            table.timestamp("current_period_start").nullable();
            table.timestamp("current_period_end").nullable();
            table.timestamp("trial_ends_at").nullable();
            table.timestamp("canceled_at").nullable();
            table.boolean("is_test").default(false);
            table.timestamp("fetched_at");
            table.timestamps();
            table.index(["billable_type", "billable_id", "status"]);
            table.index("lookup_key");
        })
        .await
}
