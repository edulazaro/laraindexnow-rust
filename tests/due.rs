mod common;

use std::io::Write;

use async_trait::async_trait;
use flate2::Compression;
use flate2::write::GzEncoder;
use laraindexnow::{IndexNowConfig, IndexNowServiceProvider, Page, Source};
use laravel::http::client;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

use common::{Post, url};

fn ago(hours: i64) -> Timestamp {
    laravel::now().timestamp().checked_sub(hours.hours()).expect("a date")
}

fn minutes_ago(minutes: i64) -> Timestamp {
    laravel::now()
        .timestamp()
        .checked_sub(minutes.minutes())
        .expect("a date")
}

fn ahead(hours: i64) -> Timestamp {
    laravel::now().timestamp().checked_add(hours.hours()).expect("a date")
}

fn scheduled() -> laraindexnow::Registration<Post> {
    laraindexnow::track::<Post>()
        .url_template("https://example.com/blog/{slug}")
        .when_holds("status", "published")
        .publishes_at("published_at")
        .changes_at("content_updated_at")
        .affects_urls(["https://example.com/blog"])
}

fn with_posts() -> Application {
    common::create(IndexNowServiceProvider::new().track(scheduled()))
}

async fn seed() -> laravel::Result<()> {
    create!(Post {
        slug: "fresh",
        title: "Fresh",
        status: "published",
        published_at: Some(ago(2))
    })
    .await?;
    create!(Post {
        slug: "old",
        title: "Old",
        status: "published",
        published_at: Some(ago(30))
    })
    .await?;
    create!(Post {
        slug: "later",
        title: "Later",
        status: "published",
        published_at: Some(ahead(2))
    })
    .await?;
    create!(Post {
        slug: "draft",
        title: "Draft",
        status: "draft",
        published_at: Some(ago(2))
    })
    .await?;
    create!(Post {
        slug: "edited",
        title: "Edited",
        status: "published",
        published_at: Some(ago(40)),
        content_updated_at: Some(minutes_ago(30)),
    })
    .await?;
    create!(Post {
        slug: "unscheduled",
        title: "Unscheduled",
        status: "published"
    })
    .await?;

    Ok(())
}

#[laravel::test(app = with_posts)]
async fn a_scheduled_model_is_announced_when_its_date_passes(app: Application) -> laravel::Result<()> {
    seed().await?;
    let http = client::fake();

    app.command("indexnow:due")
        .await
        .assert_successful()
        .assert_output_contains("Pages found");

    http.assert_sent(|request| {
        let list = request.data()["urlList"].clone();

        list.as_array().is_some_and(|urls| {
            let urls: Vec<&str> = urls.iter().filter_map(|url| url.as_str()).collect();

            urls.contains(&"https://example.com/blog/fresh")
                && urls.contains(&"https://example.com/blog/edited")
                && urls.contains(&"https://example.com/blog")
                && !urls.contains(&"https://example.com/blog/old")
                && !urls.contains(&"https://example.com/blog/later")
                && !urls.contains(&"https://example.com/blog/draft")
                && !urls.contains(&"https://example.com/blog/unscheduled")
        })
    });
    http.assert_sent_count(1);

    Ok(())
}

#[laravel::test(app = with_posts)]
async fn the_window_is_a_time_with_no_memory(app: Application) -> laravel::Result<()> {
    seed().await?;
    let fake = laraindexnow::fake().await?;

    app.command("indexnow:due --hours=1").await.assert_successful();
    fake.assert_not_submitted(&url("fresh"));
    fake.assert_submitted(&url("edited"));

    app.command("indexnow:due --hours=3").await.assert_successful();
    fake.assert_submitted(&url("fresh"));

    Ok(())
}

#[laravel::test(app = with_posts)]
async fn a_dry_run_lists_what_it_would_send(app: Application) -> laravel::Result<()> {
    seed().await?;
    let http = client::fake();

    app.command("indexnow:due --dry-run")
        .await
        .assert_successful()
        .assert_output_contains("Would submit")
        .assert_output_contains(&url("fresh"))
        .assert_output_contains(&url("edited"))
        .assert_output_contains("dry run")
        .assert_output_missing(&url("old"));

    http.assert_nothing_sent();

    Ok(())
}

#[laravel::test(app = with_posts)]
async fn the_hours_have_to_be_a_whole_number_of_at_least_one(app: Application) {
    app.command("indexnow:due --hours=0")
        .await
        .assert_failed()
        .assert_error_output_contains("at least 1");
}

#[laravel::test(app = common::guarded)]
async fn outside_the_configured_environments_it_does_nothing_and_succeeds(app: Application) {
    let http = client::fake();

    app.command("indexnow:due")
        .await
        .assert_successful()
        .assert_error_output_contains("disabled in this environment");

    http.assert_nothing_sent();
}

#[laravel::test(app = with_posts)]
async fn a_url_the_observer_already_sent_is_held_by_the_deduplication_window(app: Application) -> laravel::Result<()> {
    create!(Post {
        slug: "fresh",
        title: "Fresh",
        status: "published",
        published_at: Some(ago(2))
    })
    .await?;
    let http = client::fake();

    laraindexnow::submit_now(url("fresh")).await?;
    http.assert_sent_count(1);

    app.command("indexnow:due").await.assert_successful();

    // Only the listing is new.
    http.assert_sent(|request| request.data()["urlList"] == json!(["https://example.com/blog"]));

    Ok(())
}

#[laravel::test(app = with_posts)]
async fn a_failing_submission_makes_the_command_fail(app: Application) -> laravel::Result<()> {
    create!(Post {
        slug: "fresh",
        title: "Fresh",
        status: "published",
        published_at: Some(ago(2))
    })
    .await?;
    let _http = client::fake().with("api.indexnow.org/*", 403);

    app.command("indexnow:due").await.assert_failed();

    Ok(())
}

fn sitemap_app() -> Application {
    common::create(IndexNowServiceProvider::new().sitemap("https://example.com/sitemap.xml"))
}

fn urlset(entries: &[(&str, Option<Timestamp>)]) -> String {
    let body: String = entries
        .iter()
        .map(|(loc, lastmod)| match lastmod {
            Some(lastmod) => format!("<url><loc>{loc}</loc><lastmod>{lastmod}</lastmod></url>"),
            None => format!("<url><loc>{loc}</loc></url>"),
        })
        .collect();

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">{body}</urlset>"#
    )
}

#[laravel::test(app = sitemap_app)]
async fn a_sitemap_is_read_by_lastmod_only(app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;
    let _http = client::fake().with(
        "example.com/sitemap.xml",
        urlset(&[
            ("https://example.com/new", Some(ago(1))),
            ("https://example.com/old", Some(ago(48))),
            ("https://example.com/undated", None),
            ("https://example.com/future", Some(ahead(5))),
            ("ftp://example.com/odd", Some(ago(1))),
        ]),
    );

    app.command("indexnow:due").await.assert_successful();

    fake.assert_submitted("https://example.com/new");
    fake.assert_submitted_count(1);

    Ok(())
}

#[laravel::test(app = sitemap_app)]
async fn a_sitemap_with_a_date_only_lastmod_is_read(app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;
    let today = laravel::now().date();
    let body = format!(r#"<urlset><url><loc>https://example.com/today</loc><lastmod>{today}</lastmod></url></urlset>"#);
    let _http = client::fake().with("example.com/sitemap.xml", body);

    app.command("indexnow:due --hours=48").await.assert_successful();

    fake.assert_submitted("https://example.com/today");

    Ok(())
}

#[laravel::test(app = sitemap_app)]
async fn a_sitemap_index_is_followed(app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;
    let _http = client::fake()
        .with(
            "example.com/sitemap.xml",
            r#"<sitemapindex xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
                 <sitemap><loc>https://example.com/posts.xml</loc></sitemap>
                 <sitemap><loc>https://example.com/pages.xml</loc></sitemap>
                 <sitemap><loc>https://example.com/sitemap.xml</loc></sitemap>
               </sitemapindex>"#,
        )
        .with(
            "example.com/posts.xml",
            urlset(&[("https://example.com/post", Some(ago(1)))]),
        )
        .with(
            "example.com/pages.xml",
            urlset(&[("https://example.com/page", Some(ago(2)))]),
        );

    app.command("indexnow:due").await.assert_successful();

    fake.assert_submitted("https://example.com/post");
    fake.assert_submitted("https://example.com/page");

    Ok(())
}

#[laravel::test(app = sitemap_app)]
async fn a_gzip_sitemap_is_read_as_it_is_stored(app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());

    encoder.write_all(urlset(&[("https://example.com/zipped", Some(ago(1)))]).as_bytes())?;

    let _http = client::fake().with(
        "example.com/sitemap.xml",
        client::response()
            .header("content-type", "application/gzip")
            .body(encoder.finish()?),
    );

    app.command("indexnow:due").await.assert_successful();

    fake.assert_submitted("https://example.com/zipped");

    Ok(())
}

#[laravel::test(app = sitemap_app)]
async fn a_sitemap_that_cannot_be_read_fails_the_command(app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;
    let _http = client::fake().with("example.com/sitemap.xml", 500);

    app.command("indexnow:due")
        .await
        .assert_failed()
        .assert_error_output_contains("failed");

    fake.assert_nothing_submitted();

    let _http = client::fake().with("example.com/sitemap.xml", "<html><body>nope</body></html>");

    app.command("indexnow:due")
        .await
        .assert_failed()
        .assert_error_output_contains("neither a <urlset> nor a <sitemapindex>");

    Ok(())
}

fn configured_sitemap_app() -> Application {
    common::configure(IndexNowServiceProvider::new())
        .with_config(|config, _| {
            config
                .section_mut::<IndexNowConfig>()
                .sources
                .sitemaps
                .push("https://example.com/sitemap.xml".to_owned());
        })
        .create()
}

#[laravel::test(app = configured_sitemap_app)]
async fn a_sitemap_from_the_configuration_works_too(app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;
    let _http = client::fake().with(
        "example.com/sitemap.xml",
        urlset(&[("https://example.com/configured", Some(ago(1)))]),
    );

    app.command("indexnow:due").await.assert_successful();

    fake.assert_submitted("https://example.com/configured");

    Ok(())
}

struct Docs;

#[async_trait]
impl Source for Docs {
    async fn changed_since(&self, since: Timestamp) -> laravel::Result<Vec<Page>> {
        let recent = ago(1);

        Ok(if recent >= since {
            vec![Page::new("https://example.com/docs/intro", recent)]
        } else {
            Vec::new()
        })
    }
}

fn custom_source_app() -> Application {
    common::create(IndexNowServiceProvider::new().source(Docs))
}

#[laravel::test(app = custom_source_app)]
async fn a_custom_source_is_asked_for_what_changed(app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    app.command("indexnow:due").await.assert_successful();

    fake.assert_submitted("https://example.com/docs/intro");

    Ok(())
}

#[laravel::test(app = common::plain)]
async fn a_source_can_be_registered_while_the_application_runs(app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    laraindexnow::source(Docs).await?;
    laraindexnow::sitemap("https://example.com/sitemap.xml").await?;

    assert_eq!(laraindexnow::sources().await?.len(), 2);

    let _http = client::fake().with("example.com/sitemap.xml", urlset(&[]));

    app.command("indexnow:due").await.assert_successful();
    fake.assert_submitted("https://example.com/docs/intro");

    Ok(())
}

#[laravel::test(app = with_posts)]
async fn a_post_whose_date_has_not_come_is_not_submitted_on_save(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    let mut later = create!(Post {
        slug: "later",
        title: "Later",
        status: "published",
        published_at: Some(ahead(2))
    })
    .await?;
    create!(Post {
        slug: "undated",
        title: "Undated",
        status: "published"
    })
    .await?;

    fake.assert_nothing_submitted();

    update!(later {
        published_at: Some(ago(1))
    })
    .await?;

    fake.assert_submitted(&url("later"));

    Ok(())
}

#[laravel::test(app = with_posts)]
async fn sync_leaves_out_posts_whose_date_has_not_come(app: Application) -> laravel::Result<()> {
    seed().await?;

    app.command("indexnow:sync post --dry-run")
        .await
        .assert_successful()
        .assert_output_contains(&url("fresh"))
        .assert_output_contains(&url("old"))
        .assert_output_missing(&url("later"))
        .assert_output_missing(&url("unscheduled"))
        .assert_output_missing(&url("draft"));

    Ok(())
}
