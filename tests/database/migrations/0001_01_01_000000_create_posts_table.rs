use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("posts", |table| {
            table.id();
            table.string("slug");
            table.string("title");
            table.string("status").default("draft");
            table.boolean("published").default(false);
            table.boolean("indexed").default(false);
            table.big_integer("views").default(0);
            table.big_integer("comment_count").default(0);
            table.timestamp("published_at").nullable();
            table.timestamp("content_updated_at").nullable();
            table.timestamps();
        })
        .await
}
