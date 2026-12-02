mod common;

use laraindexnow::{IndexNow, RetryableSubmission, SubmissionFailed, UrlsSubmitted};
use laravel::http::client;
use laravel::testing::prelude::*;

use common::{plain, url};

fn urls(count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("https://example.com/page-{index}"))
        .collect()
}

#[laravel::test(app = plain)]
async fn a_submission_posts_the_protocols_json_body(_app: Application) -> laravel::Result<()> {
    let http = client::fake();

    let results = laraindexnow::submit_now([url("one"), url("two")]).await?;

    assert_eq!(results.len(), 1);
    assert!(results[0].successful);
    assert_eq!(results[0].status, Some(200));

    http.assert_sent(|request| {
        request.url() == "https://api.indexnow.org/indexnow"
            && request.data()["host"] == "example.com"
            && request.data()["key"] == "abcdef0123456789"
            && request.data()["urlList"] == json!([url("one"), url("two")])
            && request.data().get("keyLocation").is_none()
    });

    Ok(())
}

#[laravel::test(app = common::located)]
async fn a_configured_key_location_travels_with_the_body(_app: Application) -> laravel::Result<()> {
    let http = client::fake();

    laraindexnow::submit_now(url("one")).await?;

    http.assert_sent(|request| request.data()["keyLocation"] == "https://example.com/keys/abcdef0123456789.txt");

    Ok(())
}

#[laravel::test(app = plain)]
async fn urls_of_hosts_that_are_not_allowed_are_dropped(_app: Application) -> laravel::Result<()> {
    let http = client::fake();

    let results = laraindexnow::submit_now([
        url("one"),
        "https://elsewhere.test/page".to_owned(),
        "ftp://example.com/page".to_owned(),
        "not a url".to_owned(),
        "  ".to_owned(),
    ])
    .await?;

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].urls, vec![url("one")]);
    http.assert_sent_count(1);

    Ok(())
}

#[laravel::test(app = common::two_domains)]
async fn urls_are_grouped_per_host_with_their_own_key(_app: Application) -> laravel::Result<()> {
    let http = client::fake();

    let results = laraindexnow::submit_now([
        "https://example.com/a",
        "https://example.org/b",
        "https://example.com/c",
        "https://unknown.test/d",
    ])
    .await?;

    assert_eq!(results.len(), 2);

    http.assert_sent(|request| {
        request.data()["host"] == "example.com"
            && request.data()["key"] == "comcomcom"
            && request.data()["urlList"] == json!(["https://example.com/a", "https://example.com/c"])
    });
    http.assert_sent(|request| {
        request.data()["host"] == "example.org"
            && request.data()["key"] == "orgorgorg"
            && request.data()["urlList"] == json!(["https://example.org/b"])
    });

    Ok(())
}

#[laravel::test(app = plain)]
async fn a_host_is_sent_in_chunks_of_ten_thousand(_app: Application) -> laravel::Result<()> {
    let http = client::fake();

    let results = laraindexnow::submit_now(urls(10_001)).await?;

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].count(), 10_000);
    assert_eq!(results[1].count(), 1);
    http.assert_sent_count(2);

    Ok(())
}

#[laravel::test(app = plain)]
async fn the_endpoints_answers_are_mapped_to_results(_app: Application) -> laravel::Result<()> {
    for (status, successful) in [(200, true), (202, true), (400, false), (403, false), (422, false)] {
        let _http = client::fake().with("api.indexnow.org/*", status);

        let results = laraindexnow::submit_now(url(&format!("status-{status}"))).await?;

        assert_eq!(results[0].successful, successful, "status {status}");
        assert_eq!(results[0].status, Some(status));
        assert_eq!(results[0].failed(), !successful);
    }

    Ok(())
}

#[laravel::test(app = plain)]
async fn a_rejected_key_says_where_it_has_to_be_readable(_app: Application) -> laravel::Result<()> {
    let _http = client::fake().with("api.indexnow.org/*", 403);

    let results = laraindexnow::submit_now(url("one")).await?;

    assert!(results[0].message.contains("https://example.com/abcdef0123456789.txt"));
    assert!(results[0].message.contains("indexnow:verify"));

    Ok(())
}

#[laravel::test(app = plain)]
async fn a_rate_limit_is_retryable_and_carries_the_retry_after(_app: Application) -> laravel::Result<()> {
    let _http = client::fake().with(
        "api.indexnow.org/*",
        client::response().status(429).header("retry-after", "42"),
    );

    let error = laraindexnow::submit_now(url("one")).await.unwrap_err();
    let retryable = error
        .downcast_ref::<RetryableSubmission>()
        .expect("a retryable failure");

    assert_eq!(retryable.retry_after, Some(42));
    assert_eq!(retryable.host, "example.com");

    Ok(())
}

#[laravel::test(app = plain)]
async fn server_errors_and_dead_connections_are_retryable(_app: Application) -> laravel::Result<()> {
    let _http = client::fake().with("api.indexnow.org/*", 503);

    let error = laraindexnow::submit_now(url("one")).await.unwrap_err();
    assert!(error.downcast_ref::<RetryableSubmission>().is_some());

    let _http = client::fake().with("api.indexnow.org/*", client::failed_connection());

    let error = laraindexnow::submit_now(url("two")).await.unwrap_err();
    let retryable = error
        .downcast_ref::<RetryableSubmission>()
        .expect("a retryable failure");
    assert!(retryable.message.contains("Could not reach the IndexNow endpoint"));
    assert_eq!(retryable.retry_after, None);

    Ok(())
}

#[laravel::test(app = plain)]
async fn the_events_carry_the_result(_app: Application) -> laravel::Result<()> {
    let events = laravel::event::fake();
    let _http = client::fake().with("api.indexnow.org/*", 200);

    laraindexnow::submit_now(url("one")).await?;

    events.assert_dispatched::<UrlsSubmitted>();
    events.assert_not_dispatched::<SubmissionFailed>();

    let _http = client::fake().with("api.indexnow.org/*", 403);

    laraindexnow::submit_now(url("two")).await?;

    events.assert_dispatched::<SubmissionFailed>();

    Ok(())
}

#[laravel::test(app = common::guarded)]
async fn nothing_is_sent_outside_the_configured_environments(_app: Application) -> laravel::Result<()> {
    let http = client::fake();

    assert!(laraindexnow::submit_now(url("one")).await?.is_empty());
    laraindexnow::submit(url("two")).await?;

    http.assert_nothing_sent();

    Ok(())
}

#[laravel::test(app = common::killed)]
async fn the_master_switch_stops_everything(_app: Application) -> laravel::Result<()> {
    let http = client::fake();

    assert!(laraindexnow::submit_now(url("one")).await?.is_empty());

    http.assert_nothing_sent();

    Ok(())
}

#[laravel::test(app = plain)]
async fn the_same_url_is_not_submitted_twice_within_the_window(_app: Application) -> laravel::Result<()> {
    let http = client::fake();

    assert_eq!(laraindexnow::submit_now(url("one")).await?.len(), 1);
    assert!(laraindexnow::submit_now(url("one")).await?.is_empty());
    http.assert_sent_count(1);

    // Another URL is not held back by the first one.
    assert_eq!(
        laraindexnow::submit_now([url("one"), url("two")]).await?[0].urls,
        vec![url("two")]
    );

    Ok(())
}

#[laravel::test(app = plain)]
async fn force_ignores_the_window(app: Application) -> laravel::Result<()> {
    let http = client::fake();
    let manager = app.resolve::<IndexNow>().await;

    manager.submit_now(url("one"), false).await?;
    manager.submit_now(url("one"), true).await?;

    http.assert_sent_count(2);

    Ok(())
}

#[laravel::test(app = plain)]
async fn a_failed_submission_is_not_remembered(_app: Application) -> laravel::Result<()> {
    let _http = client::fake().with("api.indexnow.org/*", 403);
    laraindexnow::submit_now(url("one")).await?;

    let http = client::fake();
    assert_eq!(laraindexnow::submit_now(url("one")).await?.len(), 1);
    http.assert_sent_count(1);

    Ok(())
}

#[laravel::test(app = plain)]
async fn nothing_is_submitted_without_submissions(_app: Application) -> laravel::Result<()> {
    let http = client::fake();

    laraindexnow::without_submissions(async { laraindexnow::submit_now(url("one")).await }).await?;

    http.assert_nothing_sent();

    assert_eq!(laraindexnow::submit_now(url("one")).await?.len(), 1);

    Ok(())
}

#[laravel::test(app = plain)]
async fn the_fake_records_instead_of_sending(_app: Application) -> laravel::Result<()> {
    let http = client::fake();
    let fake = laraindexnow::fake().await?;

    fake.assert_nothing_submitted();

    laraindexnow::submit([url("one"), url("two")]).await?;

    fake.assert_submitted(&url("one"));
    fake.assert_not_submitted(&url("three"));
    fake.assert_submitted_count(2);
    fake.assert_submitted_where(|submitted| submitted.ends_with("two"));
    http.assert_nothing_sent();

    fake.reset();
    fake.assert_nothing_submitted();

    Ok(())
}

#[laravel::test(app = common::guarded)]
async fn the_fake_does_not_lift_the_environment_guard(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    laraindexnow::submit(url("one")).await?;

    fake.assert_nothing_submitted();

    Ok(())
}
