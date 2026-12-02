mod common;

use laraindexnow::jobs::{FlushBuffer, SubmitUrls};
use laraindexnow::{IndexNow, SubmissionFailed};
use laravel::http::client;
use laravel::queue;
use laravel::testing::prelude::*;

use common::{queued, tiny_buffer, url};

fn batch(slug: &str) -> SubmitUrls {
    SubmitUrls {
        host: "example.com".to_owned(),
        urls: vec![url(slug)],
    }
}

#[laravel::test(app = queued)]
async fn many_submissions_schedule_one_delayed_flush(app: Application) -> laravel::Result<()> {
    let jobs = queue::fake();
    let http = client::fake();

    laraindexnow::submit(url("one")).await?;
    laraindexnow::submit([url("two"), url("three")]).await?;
    laraindexnow::submit(url("one")).await?;

    jobs.assert_pushed_times::<FlushBuffer>(1);
    jobs.assert_pushed_where::<FlushBuffer>(|job| job.delay() == 60.seconds());
    jobs.assert_not_pushed::<SubmitUrls>();
    http.assert_nothing_sent();

    assert_eq!(app.resolve::<IndexNow>().await.buffered().await?, 3);

    Ok(())
}

#[laravel::test(app = queued)]
async fn the_flush_hands_each_host_to_a_job_and_opens_the_next_window(app: Application) -> laravel::Result<()> {
    let jobs = queue::fake();

    laraindexnow::submit([url("one"), url("two")]).await?;
    app.job(FlushBuffer).await.assert_succeeded();

    jobs.assert_pushed_where::<SubmitUrls>(|job| job.host == "example.com" && job.urls == vec![url("one"), url("two")]);
    assert_eq!(app.resolve::<IndexNow>().await.buffered().await?, 0);

    // The marker is gone, so the next submission schedules a second flush.
    laraindexnow::submit(url("three")).await?;
    jobs.assert_pushed_times::<FlushBuffer>(2);

    Ok(())
}

#[laravel::test(app = queued)]
async fn the_flush_skips_what_was_submitted_recently(app: Application) -> laravel::Result<()> {
    let jobs = queue::fake();
    let _http = client::fake();

    laraindexnow::submit([url("one"), url("two")]).await?;

    // `one` goes out inline while it waits in the buffer.
    app.resolve::<IndexNow>().await.submit_now(url("one"), true).await?;

    app.job(FlushBuffer).await.assert_succeeded();

    jobs.assert_pushed_where::<SubmitUrls>(|job| job.urls == vec![url("two")]);

    Ok(())
}

#[laravel::test(app = tiny_buffer)]
async fn a_full_buffer_flushes_without_waiting(_app: Application) -> laravel::Result<()> {
    let jobs = queue::fake();

    laraindexnow::submit([url("one"), url("two")]).await?;

    jobs.assert_pushed_where::<FlushBuffer>(|job| job.delay() == 0.seconds());

    Ok(())
}

#[laravel::test(app = queued)]
async fn a_batch_job_sends_its_urls(app: Application) {
    let http = client::fake();

    app.job(batch("one")).await.assert_succeeded();

    http.assert_sent(|request| request.data()["urlList"] == json!([url("one")]));
}

#[laravel::test(app = queued)]
async fn a_rate_limit_is_released_with_the_endpoints_retry_after(app: Application) {
    let _http = client::fake().with(
        "api.indexnow.org/*",
        client::response().status(429).header("retry-after", "42"),
    );

    app.job(batch("one")).await.assert_released_after(42.seconds());
}

#[laravel::test(app = queued)]
async fn a_server_error_fails_the_attempt_so_the_job_backs_off(app: Application) {
    let _http = client::fake().with("api.indexnow.org/*", 503);

    app.job(batch("one")).await.assert_failed();
}

#[laravel::test(app = queued)]
async fn a_dropped_connection_fails_the_attempt_so_the_job_backs_off(app: Application) {
    let _http = client::fake().with("api.indexnow.org/*", client::failed_connection());

    app.job(batch("one")).await.assert_failed();
}

#[laravel::test(app = queued)]
async fn the_last_attempt_fails_with_the_real_reason(app: Application) {
    let _http = client::fake().with(
        "api.indexnow.org/*",
        client::response().status(429).header("retry-after", "42"),
    );

    app.job(batch("one")).attempt(4).await.assert_failed();
}

#[laravel::test(app = queued)]
async fn a_rejected_key_is_never_retried(app: Application) -> laravel::Result<()> {
    let events = laravel::event::fake();
    let _http = client::fake().with("api.indexnow.org/*", 403);

    app.job(batch("one")).await.assert_succeeded();

    events.assert_dispatched::<SubmissionFailed>();

    Ok(())
}

#[laravel::test(app = queued)]
async fn the_flush_command_reports_an_empty_buffer(app: Application) {
    app.command("indexnow:flush")
        .await
        .assert_successful()
        .assert_error_output_contains("The buffer is empty.");
}

#[laravel::test(app = queued)]
async fn the_flush_command_sends_the_buffer_now(app: Application) -> laravel::Result<()> {
    let jobs = queue::fake();
    let http = client::fake();

    laraindexnow::submit([url("one"), url("two")]).await?;

    app.command("indexnow:flush")
        .await
        .assert_successful()
        .assert_output_contains("example.com (2 URLs)");

    http.assert_sent(|request| request.data()["urlList"] == json!([url("one"), url("two")]));
    jobs.assert_not_pushed::<SubmitUrls>();

    Ok(())
}

#[laravel::test(app = queued)]
async fn the_flush_command_can_hand_the_buffer_to_the_queue(app: Application) -> laravel::Result<()> {
    let jobs = queue::fake();
    let http = client::fake();

    laraindexnow::submit(url("one")).await?;

    app.command("indexnow:flush --queue")
        .await
        .assert_successful()
        .assert_error_output_contains("Queued 1 URL(s).");

    jobs.assert_pushed::<SubmitUrls>();
    http.assert_nothing_sent();

    Ok(())
}
