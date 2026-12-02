mod common;

use laraindexnow::IndexNowServiceProvider;
use laravel::model::create;
use laravel::testing::prelude::*;

use common::Post;

fn app() -> Application {
    common::create(
        IndexNowServiceProvider::new().track(
            laraindexnow::track::<Post>()
                .url_template("https://example.com/blog/{slug}")
                .when_holds("status", "published"),
        ),
    )
}

#[laravel::test(app = app)]
async fn publishing_a_post_submits_its_url(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    create!(Post {
        slug: "one",
        title: "One",
        status: "published"
    })
    .await?;

    fake.assert_submitted("https://example.com/blog/one");

    Ok(())
}
