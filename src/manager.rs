use std::sync::{Arc, Mutex, PoisonError};

use laravel::container::Registrar;
use laravel::event::dispatch;
use laravel::model::Model;
use laravel::queue;
use laravel::time::ToSpan;

use crate::config::{Driver, IndexNowConfig, LogMode};
use crate::events::{SubmissionFailed, UrlsSubmitted};
use crate::jobs::{FlushBuffer, SubmitUrls};
use crate::keys::KeyRepository;
use crate::record::Record;
use crate::result::SubmissionResult;
use crate::source::Source;
use crate::submitter::{Fake, HttpSubmitter, NullSubmitter, Submitter};
use crate::support::{Dedupe, UrlBuffer, config, store};
use crate::tracked::Registry;

tokio::task_local! {
    static PAUSED: bool;
}

/// Something that can be submitted: one URL, or a list of them.
pub trait IntoUrls {
    /// The URLs, as owned strings.
    fn into_urls(self) -> Vec<String>;
}

impl IntoUrls for &str {
    fn into_urls(self) -> Vec<String> {
        vec![self.to_owned()]
    }
}

impl IntoUrls for String {
    fn into_urls(self) -> Vec<String> {
        vec![self]
    }
}

impl IntoUrls for &String {
    fn into_urls(self) -> Vec<String> {
        vec![self.clone()]
    }
}

impl<S: AsRef<str>> IntoUrls for Vec<S> {
    fn into_urls(self) -> Vec<String> {
        self.iter().map(|url| url.as_ref().to_owned()).collect()
    }
}

impl<S: AsRef<str>> IntoUrls for &[S] {
    fn into_urls(self) -> Vec<String> {
        self.iter().map(|url| url.as_ref().to_owned()).collect()
    }
}

impl<S: AsRef<str>, const N: usize> IntoUrls for [S; N] {
    fn into_urls(self) -> Vec<String> {
        self.iter().map(|url| url.as_ref().to_owned()).collect()
    }
}

/// The IndexNow service: guards, buffer, deduplication, transport and sources.
///
/// It is a container singleton, so a handler takes an `Inject<IndexNow>`, and the free functions
/// of the crate root (`indexnow::submit`, `indexnow::submit_now`, ...) resolve it for you.
pub struct IndexNow {
    registry: Arc<Registry>,
    sources: Mutex<Vec<Arc<dyn Source>>>,
    fake: Mutex<Option<Fake>>,
}

/// The URLs of one host, at most as many as the protocol allows in one request.
const CHUNK: usize = 10_000;

impl IndexNow {
    pub(crate) fn new(registry: Arc<Registry>, sources: Vec<Arc<dyn Source>>) -> Self {
        Self {
            registry,
            sources: Mutex::new(sources),
            fake: Mutex::new(None),
        }
    }

    /// Everything tracked.
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Register a source for `indexnow:due`.
    pub fn add_source(&self, source: impl Source + 'static) {
        self.sources
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::new(source));
    }

    /// The sources `indexnow:due` reads: the ones registered in code, the tracked models with
    /// `publishes_at`, and the sitemaps listed in the configuration.
    pub fn sources(&self) -> Vec<Arc<dyn Source>> {
        let config = config();
        let mut sources: Vec<Arc<dyn Source>> = self.sources.lock().unwrap_or_else(PoisonError::into_inner).clone();

        if config.sources.models {
            for tracked in self.registry.tracked() {
                if tracked.publish_column().is_some() {
                    sources.push(Arc::new(crate::sources::ModelSource::new(Arc::clone(tracked))));
                }
            }
        }

        for sitemap in &config.sources.sitemaps {
            sources.push(Arc::new(crate::sources::SitemapSource::new(sitemap.clone())));
        }

        sources
    }

    /// The key repository for the current configuration.
    pub fn keys(&self) -> KeyRepository {
        KeyRepository::from_config(&config(), &laravel::config().app.url)
    }

    /// Whether submissions may happen: the master switch is on and the environment is one of the
    /// configured ones.
    pub fn enabled(&self) -> bool {
        let config = config();

        if !config.enabled {
            return false;
        }

        config.environments.is_empty()
            || config
                .environments
                .iter()
                .any(|environment| environment == laravel::config().app.env.as_str())
    }

    /// Whether [`without_submissions`] is in effect.
    pub fn paused(&self) -> bool {
        PAUSED.try_with(|paused| *paused).unwrap_or(false)
    }

    /// Replace the transport with one that records what would have been submitted, and bypass the
    /// queue so assertions work without a worker.
    ///
    /// The environment guard still applies. Allow the `testing` environment in your test's
    /// configuration, or nothing is recorded.
    pub fn fake(&self) -> Fake {
        let fake = Fake::default();

        *self.fake.lock().unwrap_or_else(PoisonError::into_inner) = Some(fake.clone());

        fake
    }

    /// Buffer URLs and let the queue send them, or send them now when the queue is disabled.
    ///
    /// # Errors
    ///
    /// Fails when the cache or the queue does.
    pub async fn submit(&self, urls: impl IntoUrls) -> laravel::Result<()> {
        let urls = self.prepare(urls.into_urls(), false).await?;

        if urls.is_empty() {
            return Ok(());
        }

        if !self.queue_enabled() {
            self.send_inline(urls).await?;

            return Ok(());
        }

        let buffered = UrlBuffer::from_config(&config())?.push(&urls).await?;

        self.schedule_flush(buffered >= config().buffer.max_urls.max(1)).await
    }

    /// Send URLs inline and return what the endpoint said, ignoring the queue.
    ///
    /// # Errors
    ///
    /// Fails with a [`RetryableSubmission`](crate::RetryableSubmission) (reachable through `downcast_ref`) when the endpoint
    /// rate limits or errors, and with the cache's error when the cache fails.
    pub async fn submit_now(&self, urls: impl IntoUrls, force: bool) -> laravel::Result<Vec<SubmissionResult>> {
        let urls = self.prepare(urls.into_urls(), force).await?;

        if urls.is_empty() {
            return Ok(Vec::new());
        }

        self.send_inline(urls).await
    }

    /// Submit the URL of a tracked record, resolved from its registrations, plus the URLs its
    /// write affects.
    ///
    /// # Errors
    ///
    /// Fails when a registration has no URL resolver, or when [`submit`](Self::submit) does.
    pub async fn submit_model<M: Model>(&self, model: &M) -> laravel::Result<()> {
        let record = Record::of(model);
        let mut urls: Vec<String> = Vec::new();

        for registration in self.registry.for_model::<M>() {
            urls.extend(registration.url_of(model, &record)?);
            urls.extend(registration.affected_urls(model));
        }

        urls.dedup();

        self.submit(urls).await
    }

    /// Hand whatever waits in the buffer to the queue, one job per host and chunk. Returns how
    /// many URLs were handed over.
    ///
    /// # Errors
    ///
    /// Fails when the cache or the queue does.
    pub async fn flush(&self) -> laravel::Result<usize> {
        let config = config();
        let urls = Dedupe::from_config(&config)?
            .filter(UrlBuffer::from_config(&config)?.pull().await?)
            .await?;

        if urls.is_empty() {
            return Ok(0);
        }

        if !self.queue_enabled() {
            let count = urls.len();
            self.send_inline(urls).await?;

            return Ok(count);
        }

        let count = urls.len();

        for (host, chunk) in batches(urls) {
            self.dispatch_job(SubmitUrls { host, urls: chunk }, 0).await?;
        }

        Ok(count)
    }

    /// Send whatever waits in the buffer right now, inline.
    ///
    /// # Errors
    ///
    /// Fails when the cache does, or with a [`RetryableSubmission`](crate::RetryableSubmission).
    pub async fn flush_now(&self) -> laravel::Result<Vec<SubmissionResult>> {
        let config = config();
        let urls = Dedupe::from_config(&config)?
            .filter(UrlBuffer::from_config(&config)?.pull().await?)
            .await?;

        if urls.is_empty() {
            return Ok(Vec::new());
        }

        self.send_inline(urls).await
    }

    /// How many URLs wait in the buffer.
    ///
    /// # Errors
    ///
    /// Fails when the cache does.
    pub async fn buffered(&self) -> laravel::Result<usize> {
        UrlBuffer::from_config(&config())?.count().await
    }

    /// Send one batch of one host through the transport, then log it, mark it for deduplication
    /// and dispatch the events.
    ///
    /// # Errors
    ///
    /// Fails with a [`RetryableSubmission`](crate::RetryableSubmission) when retrying may help, after logging it and
    /// dispatching [`SubmissionFailed`].
    pub async fn send_batch(&self, host: &str, urls: &[String]) -> laravel::Result<SubmissionResult> {
        let config = config();

        let result = match self.submitter(&config).submit(host, urls).await {
            Ok(result) => result,
            Err(retryable) => {
                let failure = SubmissionResult::failure(host, urls, None, retryable.message.clone());

                log(&config, &failure);
                dispatch(SubmissionFailed {
                    result: failure,
                    error: Some(retryable.message.clone()),
                })
                .await?;

                return Err(laravel::Error::new(503, retryable));
            }
        };

        log(&config, &result);

        if result.successful {
            Dedupe::from_config(&config)?.mark(&result.urls).await?;
            dispatch(UrlsSubmitted { result: result.clone() }).await?;
        } else if result.failed() {
            dispatch(SubmissionFailed {
                result: result.clone(),
                error: None,
            })
            .await?;
        }

        Ok(result)
    }

    pub(crate) async fn release_marker(&self) -> laravel::Result<()> {
        let config = config();

        store(config.buffer.store.as_deref())?.forget(&marker(&config)).await?;

        Ok(())
    }

    /// Clean, validate, allow-list and deduplicate URLs. Nothing is returned when submissions are
    /// disabled or paused.
    async fn prepare(&self, urls: Vec<String>, force: bool) -> laravel::Result<Vec<String>> {
        if !self.enabled() || self.paused() {
            return Ok(Vec::new());
        }

        let keys = self.keys();
        let mut valid: Vec<String> = Vec::new();

        for url in urls {
            let url = url.trim().to_owned();

            if url.is_empty() || valid.contains(&url) {
                continue;
            }

            let Ok(parsed) = url::Url::parse(&url) else {
                continue;
            };

            if !matches!(parsed.scheme(), "http" | "https") {
                continue;
            }

            if !parsed.host_str().is_some_and(|host| keys.allows(host)) {
                continue;
            }

            valid.push(url);
        }

        if force {
            return Ok(valid);
        }

        Dedupe::from_config(&config())?.filter(valid).await
    }

    async fn send_inline(&self, urls: Vec<String>) -> laravel::Result<Vec<SubmissionResult>> {
        let mut results = Vec::new();

        for (host, chunk) in batches(urls) {
            results.push(self.send_batch(&host, &chunk).await?);
        }

        Ok(results)
    }

    fn submitter(&self, config: &IndexNowConfig) -> Arc<dyn Submitter> {
        if let Some(fake) = self.fake.lock().unwrap_or_else(PoisonError::into_inner).clone() {
            return Arc::new(fake);
        }

        match config.driver {
            Driver::Null => Arc::new(NullSubmitter),
            Driver::Http => Arc::new(HttpSubmitter::new(self.keys(), config.endpoint.clone(), config.timeout)),
        }
    }

    fn faking(&self) -> bool {
        self.fake.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    fn queue_enabled(&self) -> bool {
        !self.faking() && config().queue.enabled
    }

    async fn schedule_flush(&self, immediate: bool) -> laravel::Result<()> {
        let config = config();
        let marker = marker(&config);
        let cache = store(config.buffer.store.as_deref())?;
        let delay = config.buffer.delay;

        if immediate {
            cache.forget(&marker).await?;

            return self.dispatch_job(FlushBuffer, 0).await;
        }

        if cache.add(&marker, true, (delay.max(1) as i64).seconds()).await? {
            self.dispatch_job(FlushBuffer, delay).await?;
        }

        Ok(())
    }

    async fn dispatch_job<J: queue::Job>(&self, job: J, delay: u64) -> laravel::Result<()> {
        let config = config();
        let mut pending = queue::dispatch(job);

        if let Some(connection) = &config.queue.connection {
            pending = pending.on_connection(connection.clone());
        }

        if let Some(queue) = &config.queue.queue {
            pending = pending.on_queue(queue.clone());
        }

        if delay > 0 {
            pending = pending.delay((delay as i64).seconds());
        }

        pending.await?;

        Ok(())
    }

    /// Register the manager in the container. Called by the service provider.
    pub(crate) fn register(app: &mut Registrar, registry: Arc<Registry>, sources: Vec<Arc<dyn Source>>) {
        app.singleton(move |_app| {
            let registry = Arc::clone(&registry);
            let sources = sources.clone();

            async move { Ok(IndexNow::new(registry, sources)) }
        });
    }
}

fn marker(config: &IndexNowConfig) -> String {
    format!("{}:scheduled", config.buffer.key)
}

fn log(config: &IndexNowConfig, result: &SubmissionResult) {
    if config.log != LogMode::Log {
        return;
    }

    if result.successful {
        tracing::info!(
            host = %result.host,
            urls = result.count(),
            status = result.status,
            "IndexNow: {}",
            result.message
        );
    } else {
        tracing::warn!(
            host = %result.host,
            urls = result.count(),
            status = result.status,
            "IndexNow failed: {}",
            result.message
        );
    }
}

/// Group URLs by host, in the order the hosts first appear, in chunks the protocol allows.
fn batches(urls: Vec<String>) -> Vec<(String, Vec<String>)> {
    let mut grouped: Vec<(String, Vec<String>)> = Vec::new();

    for url in urls {
        let Some(host) = url::Url::parse(&url)
            .ok()
            .and_then(|parsed| parsed.host_str().map(str::to_lowercase))
        else {
            continue;
        };

        match grouped.iter_mut().find(|(existing, _)| *existing == host) {
            Some((_, hosts)) => hosts.push(url),
            None => grouped.push((host, vec![url])),
        }
    }

    grouped
        .into_iter()
        .flat_map(|(host, urls)| {
            urls.chunks(CHUNK)
                .map(|chunk| (host.clone(), chunk.to_vec()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Run a future without submitting anything, such as an import, a seeder or a backfill.
///
/// Model events fired inside are observed but discarded. Work spawned with `tokio::spawn` is not
/// covered.
pub async fn without_submissions<F: Future>(future: F) -> F::Output {
    PAUSED.scope(true, future).await
}
