mod common;

use laravel::http::client;
use laravel::testing::prelude::*;

use common::plain;

const KEY: &str = "abcdef0123456789";

#[laravel::test(app = plain)]
async fn the_key_file_is_served_by_the_application(app: Application) {
    app.get(format!("/{KEY}.txt"))
        .header("host", "example.com")
        .await
        .assert_ok()
        .assert_header("content-type", "text/plain; charset=utf-8")
        .assert_see(KEY);
}

#[laravel::test(app = plain)]
async fn another_key_is_not_a_file(app: Application) {
    app.get("/ffffffffffff.txt")
        .header("host", "example.com")
        .await
        .assert_not_found();
}

#[laravel::test(app = plain)]
async fn a_host_that_is_not_allowed_gets_no_key(app: Application) {
    app.get(format!("/{KEY}.txt"))
        .header("host", "elsewhere.test")
        .await
        .assert_not_found();
}

#[laravel::test(app = common::two_domains)]
async fn each_host_answers_with_its_own_key(app: Application) {
    app.get("/comcomcom.txt")
        .header("host", "example.com")
        .await
        .assert_ok()
        .assert_see("comcomcom");
    app.get("/orgorgorg.txt")
        .header("host", "example.org")
        .await
        .assert_ok()
        .assert_see("orgorgorg");

    app.get("/orgorgorg.txt")
        .header("host", "example.com")
        .await
        .assert_not_found();
    app.get("/comcomcom.txt")
        .header("host", "example.org")
        .await
        .assert_not_found();
}

#[laravel::test(app = common::without_key_route)]
async fn the_route_can_be_turned_off(app: Application) {
    app.get(format!("/{KEY}.txt"))
        .header("host", "example.com")
        .await
        .assert_not_found();
}

#[laravel::test(app = plain)]
async fn verify_reads_the_key_file_and_says_ok(app: Application) {
    let http = client::fake().with("example.com/*", KEY);

    app.command("indexnow:verify")
        .await
        .assert_successful()
        .assert_output_contains("example.com")
        .assert_output_contains("ok")
        .assert_output_contains(&format!("https://example.com/{KEY}.txt"));

    http.assert_sent(|request| request.url() == format!("https://example.com/{KEY}.txt"));
}

#[laravel::test(app = plain)]
async fn verify_catches_the_ways_a_key_file_goes_wrong(app: Application) {
    let _http = client::fake().with("example.com/*", "another-key");
    app.command("indexnow:verify")
        .await
        .assert_failed()
        .assert_output_contains("wrong contents")
        .assert_output_contains("expected [abcdef0123456789], found [another-key]");

    let _http = client::fake().with("example.com/*", 404);
    app.command("indexnow:verify")
        .await
        .assert_failed()
        .assert_output_contains("HTTP 404");

    let _http = client::fake().with("example.com/*", client::failed_connection());
    app.command("indexnow:verify")
        .await
        .assert_failed()
        .assert_output_contains("unreachable");
}

#[laravel::test(app = common::two_domains)]
async fn verify_checks_every_host_and_one_on_request(app: Application) {
    let http = client::fake()
        .with("example.com/comcomcom.txt", "comcomcom")
        .with("example.org/orgorgorg.txt", "wrong");

    app.command("indexnow:verify").await.assert_failed();
    http.assert_sent_count(2);

    app.command("indexnow:verify --host=example.com")
        .await
        .assert_successful();
    http.assert_sent_count(3);
}

fn on_a_local_port() -> Application {
    common::configure(laraindexnow::IndexNowServiceProvider::new())
        .with_env("APP_URL", "http://localhost:8000")
        .with_config(|config, _| {
            let indexnow = config.section_mut::<laraindexnow::IndexNowConfig>();

            indexnow.key = Some(KEY.to_owned());
        })
        .create()
}

#[laravel::test(app = on_a_local_port)]
async fn verify_uses_the_scheme_and_port_of_the_application_url(app: Application) {
    let http = client::fake().with("localhost:8000/*", KEY);

    app.command("indexnow:verify").await.assert_successful();

    http.assert_sent(|request| request.url() == format!("http://localhost:8000/{KEY}.txt"));
}

#[laravel::test]
async fn key_generates_a_key_and_says_where_it_is_read() {
    let directory = std::env::temp_dir().join(format!("laraindexnow-key-{}", laravel::str::random(12)));
    let app = common::keyless(&directory);

    let result = app.command("indexnow:key").await;

    result.assert_successful().assert_output_contains("key = Some(\"");

    let printed = result.output();
    let key = printed
        .split("key = Some(\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("a printed key")
        .to_owned();

    assert_eq!(key.len(), 32);
    assert!(laraindexnow::KeyRepository::is_valid(&key));
    assert!(
        printed.contains(&format!("http://localhost:8000/{key}.txt")),
        "{printed}"
    );
    assert!(!directory.join("public").join(format!("{key}.txt")).exists());

    std::fs::remove_dir_all(directory).ok();
}

#[laravel::test]
async fn key_can_write_the_file_under_public_and_warns_about_old_ones() {
    let directory = std::env::temp_dir().join(format!("laraindexnow-key-{}", laravel::str::random(12)));
    let app = common::keyless(&directory);

    std::fs::write(directory.join("public/oldoldoldold.txt"), "oldoldoldold").expect("an old key file");
    std::fs::write(directory.join("public/robots.txt"), "User-agent: *").expect("a robots file");

    let result = app.command("indexnow:key --file --length=16").await;

    result
        .assert_successful()
        .assert_output_contains("Written")
        .assert_error_output_contains("There is already a key file at public/oldoldoldold.txt")
        .assert_error_output_missing("robots.txt");

    let printed = result.output();
    let key = printed
        .split("Written to public/")
        .nth(1)
        .and_then(|rest| rest.split(".txt").next())
        .expect("a written key file")
        .to_owned();

    assert_eq!(key.len(), 16);
    assert_eq!(
        std::fs::read_to_string(directory.join("public").join(format!("{key}.txt"))).unwrap(),
        key
    );

    std::fs::remove_dir_all(directory).ok();
}

#[laravel::test(app = plain)]
async fn key_leaves_an_existing_key_alone_unless_asked(app: Application) {
    app.command("indexnow:key")
        .await
        .assert_successful()
        .assert_error_output_contains("already has a key configured")
        .assert_output_missing("Key generated");
}

#[laravel::test]
async fn key_without_a_terminal_keeps_the_configured_key_and_can_still_write_its_file() {
    let directory = std::env::temp_dir().join(format!("laraindexnow-key-{}", laravel::str::random(12)));
    let app = common::keyed(&directory);

    app.command("indexnow:key --file")
        .await
        .assert_successful()
        .assert_error_output_contains("already has a key configured")
        .assert_output_contains("no terminal to confirm a new one")
        .assert_output_contains("Written to public/keptkeptkeptkept.txt")
        .assert_output_missing("Key generated");

    assert_eq!(
        std::fs::read_to_string(directory.join("public/keptkeptkeptkept.txt")).unwrap(),
        "keptkeptkeptkept"
    );

    std::fs::remove_dir_all(directory).ok();
}

#[laravel::test(app = plain)]
async fn key_without_the_file_option_says_how_to_write_the_configured_key(app: Application) {
    app.command("indexnow:key")
        .await
        .assert_successful()
        .assert_output_contains("Pass --file to write the configured key to public/.");
}

#[laravel::test(app = common::two_domains)]
async fn key_for_a_host_prints_the_keys_entry(app: Application) {
    app.command("indexnow:key --host=new.example.net")
        .await
        .assert_successful()
        .assert_output_contains("keys.insert(\"new.example.net\"")
        .assert_output_contains("https://new.example.net/");
}
