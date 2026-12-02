#![allow(dead_code)]

use laraindexnow::{IndexNowConfig, IndexNowServiceProvider};
use laravel::foundation::ApplicationBuilder;
use laravel::model::model;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

/// A model to track. Its table is created by `tests/database/migrations`, which is read at
/// compile time: touch `tests/common/mod.rs` after adding a migration.
#[model]
pub struct Post {
    pub id: i64,
    pub slug: String,
    pub title: String,
    #[default]
    pub status: String,
    #[default]
    pub published: bool,
    #[default]
    pub indexed: bool,
    #[default]
    pub views: i64,
    #[default]
    pub comment_count: i64,
    pub published_at: Option<Timestamp>,
    pub content_updated_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The URL of a post, as the registrations in these tests resolve it.
pub fn url(slug: &str) -> String {
    format!("https://example.com/blog/{slug}")
}

/// An application that submits in the `testing` environment, to a key at `example.com`, with the
/// queue off so a write goes straight to the fake.
pub fn configure(provider: IndexNowServiceProvider) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_URL", "https://example.com"),
            ("CACHE_STORE", "memory"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("DB_CONNECTION", "sqlite"),
            ("QUEUE_CONNECTION", "sync"),
        ])
        .with_migrations(laravel::db::migrations!("tests/database/migrations"))
        .with_providers(move |providers| {
            providers.add(provider.clone());
        })
        .with_config(|config, _| {
            let indexnow = config.section_mut::<IndexNowConfig>();

            indexnow.environments = vec!["testing".to_owned()];
            indexnow.key = Some("abcdef0123456789".to_owned());
            indexnow.queue.enabled = false;
        })
        .refresh_database()
}

pub fn create(provider: IndexNowServiceProvider) -> Application {
    configure(provider).create()
}

/// An application that tracks nothing.
pub fn plain() -> Application {
    create(IndexNowServiceProvider::new())
}

/// An application with the queue switched on.
pub fn queued() -> Application {
    configure(IndexNowServiceProvider::new())
        .with_config(|config, _| {
            config.section_mut::<IndexNowConfig>().queue.enabled = true;
        })
        .create()
}

/// An application serving two domains, one key each.
pub fn two_domains() -> Application {
    configure(IndexNowServiceProvider::new())
        .with_config(|config, _| {
            let indexnow = config.section_mut::<IndexNowConfig>();

            indexnow.key = None;
            indexnow.keys.insert("example.com".to_owned(), "comcomcom".to_owned());
            indexnow.keys.insert("example.org".to_owned(), "orgorgorg".to_owned());
        })
        .create()
}

/// An application whose environment is not one submissions are allowed in.
pub fn guarded() -> Application {
    configure(IndexNowServiceProvider::new())
        .with_config(|config, _| {
            config.section_mut::<IndexNowConfig>().environments = vec!["production".to_owned()];
        })
        .create()
}

/// An application with the master switch off.
pub fn killed() -> Application {
    configure(IndexNowServiceProvider::new())
        .with_config(|config, _| {
            config.section_mut::<IndexNowConfig>().enabled = false;
        })
        .create()
}

/// An application whose key file is hosted outside the root of the domain.
pub fn located() -> Application {
    configure(IndexNowServiceProvider::new())
        .with_config(|config, _| {
            config.section_mut::<IndexNowConfig>().key_location =
                Some("https://example.com/keys/abcdef0123456789.txt".to_owned());
        })
        .create()
}

/// An application with the queue on and a buffer that fills after two URLs.
pub fn tiny_buffer() -> Application {
    configure(IndexNowServiceProvider::new())
        .with_config(|config, _| {
            let indexnow = config.section_mut::<IndexNowConfig>();

            indexnow.queue.enabled = true;
            indexnow.buffer.max_urls = 2;
        })
        .create()
}

/// An application that serves no key file.
pub fn without_key_route() -> Application {
    configure(IndexNowServiceProvider::new())
        .with_config(|config, _| {
            config.section_mut::<IndexNowConfig>().serve_key_file = false;
        })
        .create()
}

/// An application with no key yet, reachable at a local address with a port, with its files in a
/// directory of its own.
pub fn keyless(base: &std::path::Path) -> Application {
    std::fs::create_dir_all(base.join("public")).expect("a public directory");

    configure(IndexNowServiceProvider::new())
        .with_env("APP_URL", "http://localhost:8000")
        .with_env("APP_BASE_PATH", base.to_string_lossy().to_string())
        .with_config(|config, _| {
            config.section_mut::<IndexNowConfig>().key = None;
        })
        .create()
}

/// An application with a key already configured, reachable at a local address with a port, with its
/// files in a directory of its own.
pub fn keyed(base: &std::path::Path) -> Application {
    std::fs::create_dir_all(base.join("public")).expect("a public directory");

    configure(IndexNowServiceProvider::new())
        .with_env("APP_URL", "http://localhost:8000")
        .with_env("APP_BASE_PATH", base.to_string_lossy().to_string())
        .with_config(|config, _| {
            config.section_mut::<IndexNowConfig>().key = Some("keptkeptkeptkept".to_owned());
        })
        .create()
}
