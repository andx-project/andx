//! Online compatibility metadata — Strategy A (`docs/toolchain.md` §1.1).
//!
//! The built-in tables in [`crate::config::compat`] cover the versions this
//! binary was released with. This module adds rules for versions published
//! afterwards, and it is deliberately **optional and non-fatal**:
//!
//! - it is consulted only when a project pins a version the binary does not know;
//! - one fixed URL, one bounded attempt, no mirrors or candidate switching;
//! - any failure falls back to the last-known-good cache, then to the baseline;
//! - it can never override or relax a built-in row.
//!
//! The document is produced by andx's own release tooling (a reviewed workflow
//! in the andx repository), not assembled from upstream sources on the user's
//! machine: the client trusts exactly one host and one schema.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::cache::AndxHome;
use crate::config::compat::{self, MinorKeyMax, OnlineAgp, Supplement};
use crate::error::{Error, Result};
use crate::net::Downloader;

/// The only URL clients fetch; mirrors are never used for this document.
pub const URL: &str =
    "https://raw.githubusercontent.com/andx-project/andx/main/compat/compat-v1.json";

/// Schema version this binary understands.
pub const SCHEMA: u32 = 1;

/// Cache file name under `cache/metadata/`.
pub const FILE: &str = "compat-v1.json";

/// How long a cached document counts as fresh.
pub const TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Hard cap on the document size; anything larger is not a matrix.
pub const MAX_BYTES: usize = 256 * 1024;

/// Metadata is optional, so waiting longer than this buys nothing.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// How long to wait before retrying a refresh that failed.
///
/// Without this, a machine that is offline but was not told `--offline` would pay
/// the request timeout on every build, for every project that pins a version
/// newer than this binary.
pub const RETRY_AFTER: Duration = Duration::from_secs(60 * 60);

/// Marks the last failed refresh; never parsed, only aged.
const ATTEMPT_FILE: &str = "compat-v1.attempt";

/// Most rows a document may declare, in each table.
const MAX_ROWS: usize = 64;

/// A validated compatibility document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    /// When the data was generated, quoted in messages.
    pub generated_at: String,
    pub agp: Vec<OnlineAgp>,
    pub gradle_max_jdk: Vec<MinorKeyMax>,
}

impl Document {
    /// Parses and fully validates a document.
    ///
    /// Every rejection is an ordinary error: callers treat it as "no usable
    /// metadata" and keep whatever they already had.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_BYTES {
            return Err(invalid(format!(
                "document is {} bytes, above the {MAX_BYTES}-byte limit",
                bytes.len()
            )));
        }

        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|err| invalid(format!("not valid JSON: {err}")))?;

        // Checked before deserializing so a future schema reports itself as
        // unsupported instead of as a pile of unknown fields.
        let schema = value
            .get("schema")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| invalid("missing integer `schema`"))?;
        if schema != u64::from(SCHEMA) {
            return Err(invalid(format!(
                "unsupported schema {schema}; this andx understands schema {SCHEMA}"
            )));
        }

        let raw: RawDocument = serde_json::from_value(value)
            .map_err(|err| invalid(format!("unexpected shape: {err}")))?;

        if !looks_like_timestamp(&raw.generated_at) {
            return Err(invalid(format!(
                "`generated_at` is not a timestamp: {}",
                raw.generated_at
            )));
        }
        if raw.agp.len() > MAX_ROWS || raw.gradle_max_jdk.len() > MAX_ROWS {
            return Err(invalid(format!("more than {MAX_ROWS} rows in a table")));
        }

        let mut agp = Vec::with_capacity(raw.agp.len());
        for row in raw.agp {
            let key = compat::minor_key(&row.version)
                .ok_or_else(|| invalid(format!("`{}` is not a usable AGP version", row.version)))?;
            if compat::parse_lenient(&row.min_gradle).is_err() {
                return Err(invalid(format!(
                    "AGP {} declares an unusable min_gradle `{}`",
                    row.version, row.min_gradle
                )));
            }
            if !(1..=999).contains(&row.max_api) {
                return Err(invalid(format!(
                    "AGP {} declares an out-of-range max_api {}",
                    row.version, row.max_api
                )));
            }
            if !(8..=99).contains(&row.min_jdk) {
                return Err(invalid(format!(
                    "AGP {} declares an out-of-range min_jdk {}",
                    row.version, row.min_jdk
                )));
            }
            if agp
                .iter()
                .any(|existing: &OnlineAgp| compat::minor_key(&existing.version) == Some(key))
            {
                return Err(invalid(format!(
                    "duplicate rule for AGP {}.{}",
                    key.0, key.1
                )));
            }
            agp.push(OnlineAgp {
                version: row.version,
                min_gradle: row.min_gradle,
                min_jdk: row.min_jdk,
                max_api: row.max_api,
            });
        }

        let mut gradle_max_jdk = Vec::with_capacity(raw.gradle_max_jdk.len());
        for row in raw.gradle_max_jdk {
            let key = compat::minor_key(&row.version).ok_or_else(|| {
                invalid(format!("`{}` is not a usable Gradle version", row.version))
            })?;
            if !(8..=99).contains(&row.max_jdk) {
                return Err(invalid(format!(
                    "Gradle {} declares an out-of-range max_jdk {}",
                    row.version, row.max_jdk
                )));
            }
            if gradle_max_jdk
                .iter()
                .any(|(existing, _): &MinorKeyMax| *existing == key)
            {
                return Err(invalid(format!(
                    "duplicate rule for Gradle {}.{}",
                    key.0, key.1
                )));
            }
            gradle_max_jdk.push((key, row.max_jdk));
        }

        Ok(Self {
            generated_at: raw.generated_at,
            agp,
            gradle_max_jdk,
        })
    }

    /// The rules, in the shape [`compat::check_with`] consumes.
    pub fn supplement(&self) -> Supplement {
        Supplement {
            agp: self.agp.clone(),
            gradle_max_jdk: self.gradle_max_jdk.clone(),
            generated_at: self.generated_at.clone(),
        }
    }
}

/// Where the rules used for a check came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Only the tables compiled into the binary.
    Builtin,
    /// A cached document, possibly past its refresh interval.
    Cache,
    /// A document fetched during this run.
    Network,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Builtin => "builtin",
            Source::Cache => "cache",
            Source::Network => "network",
        }
    }
}

/// Outcome of looking for a supplement. Never an error: the fallback is data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub document: Option<Document>,
    pub source: Source,
    /// True when a cached document was used past its TTL.
    pub stale: bool,
}

impl Resolution {
    /// No document at all: the built-in baseline decides.
    pub fn builtin() -> Self {
        Self {
            document: None,
            source: Source::Builtin,
            stale: false,
        }
    }

    pub fn supplement(&self) -> Option<Supplement> {
        self.document.as_ref().map(Document::supplement)
    }

    /// Generation date of the data in effect, for display.
    pub fn snapshot(&self) -> String {
        self.document
            .as_ref()
            .map(|document| document.generated_at.clone())
            .unwrap_or_else(|| compat::SNAPSHOT_DATE.to_string())
    }
}

/// Tuning for [`resolve`], separate from the identity of the request.
#[derive(Debug, Clone)]
pub struct Options<'a> {
    pub url: &'a str,
    pub ttl: Duration,
    pub timeout: Duration,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            url: URL,
            ttl: TTL,
            timeout: TIMEOUT,
        }
    }
}

/// Path of the cached document.
pub fn cache_path(home: &AndxHome) -> PathBuf {
    home.metadata().join(FILE)
}

/// Returns the rules to use, fetching them only when they are needed.
///
/// `needed` is the caller's first-pass answer: the built-in tables already
/// cover the declared versions, so no request is made (`toolchain.md` §1.1).
pub fn resolve(
    home: &AndxHome,
    needed: bool,
    downloader: &Downloader,
    options: &Options<'_>,
) -> Resolution {
    if !needed {
        return Resolution::builtin();
    }

    let path = cache_path(home);
    let cached = read_cache(&path);

    if let Some((document, age)) = &cached
        && *age < options.ttl
    {
        return Resolution {
            document: Some(document.clone()),
            source: Source::Cache,
            stale: false,
        };
    }

    if downloader.is_offline() {
        return keep_cached(cached);
    }

    let attempted = home.metadata().join(ATTEMPT_FILE);
    if recently_attempted(&attempted) {
        return keep_cached(cached);
    }

    match downloader.fetch_metadata(options.url, options.timeout, MAX_BYTES) {
        Ok(bytes) => match Document::parse(bytes.as_bytes()) {
            Ok(document) => {
                // A failed write only costs a refetch next time.
                let _ = write_cache(&path, bytes.as_bytes());
                let _ = std::fs::remove_file(&attempted);
                Resolution {
                    document: Some(document),
                    source: Source::Network,
                    stale: false,
                }
            }
            Err(_) => {
                record_attempt(&attempted);
                keep_cached(cached)
            }
        },
        Err(_) => {
            record_attempt(&attempted);
            keep_cached(cached)
        }
    }
}

/// Whether a refresh failed recently enough that retrying would just stall.
fn recently_attempted(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .map(|age| age < RETRY_AFTER)
        .unwrap_or(false)
}

fn record_attempt(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, b"last refresh failed\n");
}

/// Falls back to the last-known-good document, then to the baseline.
fn keep_cached(cached: Option<(Document, Duration)>) -> Resolution {
    match cached {
        Some((document, _)) => Resolution {
            document: Some(document),
            source: Source::Cache,
            stale: true,
        },
        None => Resolution::builtin(),
    }
}

/// Reads the cached document and how old it is.
///
/// A corrupt cache entry is treated as absent; it is only replaced once a valid
/// document has been fetched, so a bad refresh can never delete good data.
fn read_cache(path: &Path) -> Option<(Document, Duration)> {
    let bytes = std::fs::read(path).ok()?;
    let document = Document::parse(&bytes).ok()?;
    let age = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        // An unreadable timestamp must not trigger a fetch storm.
        .unwrap_or(Duration::ZERO);
    Some((document, age))
}

/// Replaces the cache atomically, so readers never see a half-written file.
fn write_cache(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
    }
    // Per-process name: two concurrent refreshes must not truncate each other's
    // staging file before either gets to rename it.
    let staging = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&staging, bytes).map_err(|err| Error::io(&staging, err))?;
    std::fs::rename(&staging, path).map_err(|err| {
        let _ = std::fs::remove_file(&staging);
        Error::io(path, err)
    })
}

fn invalid(why: impl Into<String>) -> Error {
    Error::network("compatibility metadata is unusable")
        .why(why)
        .hint("andx keeps using the built-in compatibility matrix")
}

/// Accepts the `YYYY-MM-DD…` prefix every document must carry.
fn looks_like_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawDocument {
    schema: u32,
    generated_at: String,
    #[serde(default)]
    agp: Vec<RawAgp>,
    #[serde(default)]
    gradle_max_jdk: Vec<RawGradle>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawAgp {
    version: String,
    min_gradle: String,
    min_jdk: u32,
    max_api: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verified_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sources: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawGradle {
    version: String,
    max_jdk: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::net::ProxyConfig;

    const SAMPLE: &str = r#"{
        "schema": 1,
        "generated_at": "2026-12-10T00:00:00Z",
        "agp": [
            {"version": "9.6", "min_gradle": "9.9.0", "min_jdk": 17, "max_api": 38}
        ],
        "gradle_max_jdk": [
            {"version": "10.0", "max_jdk": 25}
        ]
    }"#;

    /// Minimal HTTP server returning one fixed reply and counting requests.
    struct Stub {
        url: String,
        requests: Arc<AtomicUsize>,
    }

    impl Stub {
        fn start(status_line: &'static str, body: Vec<u8>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let addr = listener.local_addr().expect("addr");
            let requests = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&requests);

            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { break };
                    counter.fetch_add(1, Ordering::SeqCst);
                    let mut scratch = [0_u8; 1024];
                    let _ = stream.read(&mut scratch);
                    let head = format!(
                        "{status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                    let _ = stream.flush();
                }
            });

            Self {
                url: format!("http://{addr}/compat-v1.json"),
                requests,
            }
        }

        fn requests(&self) -> usize {
            self.requests.load(Ordering::SeqCst)
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        home: AndxHome,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let home = AndxHome::at(dir.path().join("andx"));
            Self { _dir: dir, home }
        }

        fn downloader(&self, offline: bool) -> Downloader {
            Downloader::with_options(
                self.home.clone(),
                offline,
                true,
                // Retries must not delay a fallback path.
                0,
                ProxyConfig::default(),
            )
            .expect("downloader")
        }

        fn write_cache(&self, text: &str) {
            write_cache(&cache_path(&self.home), text.as_bytes()).expect("write cache");
        }
    }

    fn options(url: &str, ttl: Duration) -> Options<'_> {
        Options {
            url,
            ttl,
            timeout: Duration::from_secs(5),
        }
    }

    #[test]
    fn a_valid_document_is_understood() {
        let document = Document::parse(SAMPLE.as_bytes()).expect("parse");
        assert_eq!(document.generated_at, "2026-12-10T00:00:00Z");
        assert_eq!(document.agp.len(), 1);
        assert_eq!(document.gradle_max_jdk, vec![((10, 0), 25)]);

        let supplement = document.supplement();
        assert!(supplement.agp_row((9, 6)).is_some());
        assert_eq!(supplement.max_jdk((10, 0)), Some(25));
    }

    #[test]
    fn malformed_documents_are_rejected() {
        let cases = [
            ("not json", "not valid JSON"),
            ("{}", "missing integer `schema`"),
            (
                r#"{"schema": 2, "generated_at": "2026-12-10T00:00:00Z"}"#,
                "unsupported schema",
            ),
            (
                r#"{"schema": 1, "generated_at": "yesterday"}"#,
                "not a timestamp",
            ),
            (
                r#"{"schema": 1, "generated_at": "2026-12-10", "agp": [{"version": "nine", "min_gradle": "9.5.0", "min_jdk": 17, "max_api": 37}]}"#,
                "not a usable AGP version",
            ),
            (
                r#"{"schema": 1, "generated_at": "2026-12-10", "agp": [{"version": "9.6", "min_gradle": "9.9.0", "min_jdk": 17, "max_api": 5000}]}"#,
                "out-of-range max_api",
            ),
            (
                r#"{"schema": 1, "generated_at": "2026-12-10", "agp": [
                    {"version": "9.6", "min_gradle": "9.9.0", "min_jdk": 17, "max_api": 38},
                    {"version": "9.6.1", "min_gradle": "9.9.0", "min_jdk": 17, "max_api": 38}]}"#,
                "duplicate rule",
            ),
            (
                r#"{"schema": 1, "generated_at": "2026-12-10", "surprise": true}"#,
                "unexpected shape",
            ),
        ];

        for (text, expected) in cases {
            let err = Document::parse(text.as_bytes()).expect_err(text);
            assert!(
                err.why_text().unwrap_or_default().contains(expected),
                "{text} → {err:?}"
            );
        }
    }

    #[test]
    fn an_oversized_document_is_rejected() {
        let mut text = SAMPLE.to_string();
        text.push_str(&" ".repeat(MAX_BYTES));
        let err = Document::parse(text.as_bytes()).unwrap_err();
        assert!(
            err.why_text().unwrap_or_default().contains("limit"),
            "{err:?}"
        );
    }

    #[test]
    fn no_request_is_made_when_the_rules_are_not_needed() {
        let fixture = Fixture::new();
        let stub = Stub::start("HTTP/1.1 200 OK", SAMPLE.as_bytes().to_vec());

        let resolution = resolve(
            &fixture.home,
            false,
            &fixture.downloader(false),
            &options(&stub.url, TTL),
        );

        assert_eq!(resolution.source, Source::Builtin);
        assert_eq!(
            stub.requests(),
            0,
            "known versions must not touch the network"
        );
    }

    #[test]
    fn a_fresh_cache_is_used_without_a_request() {
        let fixture = Fixture::new();
        fixture.write_cache(SAMPLE);
        let stub = Stub::start("HTTP/1.1 200 OK", SAMPLE.as_bytes().to_vec());

        let resolution = resolve(
            &fixture.home,
            true,
            &fixture.downloader(false),
            &options(&stub.url, TTL),
        );

        assert_eq!(resolution.source, Source::Cache);
        assert!(!resolution.stale);
        assert_eq!(stub.requests(), 0);
    }

    #[test]
    fn offline_uses_a_stale_cache_rather_than_failing() {
        let fixture = Fixture::new();
        fixture.write_cache(SAMPLE);

        let resolution = resolve(
            &fixture.home,
            true,
            &fixture.downloader(true),
            &options(URL, Duration::ZERO),
        );

        assert_eq!(resolution.source, Source::Cache);
        assert!(resolution.stale);
        assert!(resolution.supplement().is_some());
    }

    #[test]
    fn offline_without_a_cache_falls_back_to_the_baseline() {
        let fixture = Fixture::new();

        let resolution = resolve(
            &fixture.home,
            true,
            &fixture.downloader(true),
            &options(URL, TTL),
        );

        assert_eq!(resolution.source, Source::Builtin);
        assert_eq!(resolution.snapshot(), compat::SNAPSHOT_DATE);
    }

    #[test]
    fn a_fetched_document_is_cached() {
        let fixture = Fixture::new();
        let stub = Stub::start("HTTP/1.1 200 OK", SAMPLE.as_bytes().to_vec());

        let resolution = resolve(
            &fixture.home,
            true,
            &fixture.downloader(false),
            &options(&stub.url, TTL),
        );

        assert_eq!(resolution.source, Source::Network);
        assert_eq!(stub.requests(), 1);

        let cached = std::fs::read(cache_path(&fixture.home)).expect("cache written");
        Document::parse(&cached).expect("cache holds a valid document");
    }

    #[test]
    fn a_bad_refresh_keeps_the_last_known_good_document() {
        let fixture = Fixture::new();
        fixture.write_cache(SAMPLE);
        let stub = Stub::start("HTTP/1.1 200 OK", b"{\"schema\": 1".to_vec());

        let resolution = resolve(
            &fixture.home,
            true,
            &fixture.downloader(false),
            &options(&stub.url, Duration::ZERO),
        );

        assert_eq!(resolution.source, Source::Cache);
        assert!(resolution.stale);

        let cached = std::fs::read(cache_path(&fixture.home)).expect("cache survives");
        assert_eq!(
            cached,
            SAMPLE.as_bytes(),
            "garbage must not replace good data"
        );
    }

    #[test]
    fn an_http_error_keeps_the_last_known_good_document() {
        let fixture = Fixture::new();
        fixture.write_cache(SAMPLE);
        let stub = Stub::start("HTTP/1.1 503 Service Unavailable", Vec::new());

        let resolution = resolve(
            &fixture.home,
            true,
            &fixture.downloader(false),
            &options(&stub.url, Duration::ZERO),
        );

        assert_eq!(resolution.source, Source::Cache);
        assert!(resolution.stale);
    }

    #[test]
    fn an_unreachable_host_degrades_quietly() {
        let fixture = Fixture::new();

        // Port 1 on loopback refuses connections immediately.
        let resolution = resolve(
            &fixture.home,
            true,
            &fixture.downloader(false),
            &options("http://127.0.0.1:1/compat-v1.json", TTL),
        );

        assert_eq!(resolution.source, Source::Builtin);
    }

    #[test]
    fn a_failed_refresh_is_not_retried_immediately() {
        let fixture = Fixture::new();
        let unreachable = options("http://127.0.0.1:1/compat-v1.json", TTL);
        let first = resolve(
            &fixture.home,
            true,
            &fixture.downloader(false),
            &unreachable,
        );
        assert_eq!(first.source, Source::Builtin);

        // The failed attempt is remembered, so the next build does not stall again.
        let stub = Stub::start("HTTP/1.1 200 OK", SAMPLE.as_bytes().to_vec());
        let second = resolve(
            &fixture.home,
            true,
            &fixture.downloader(false),
            &options(&stub.url, TTL),
        );
        assert_eq!(second.source, Source::Builtin);
        assert_eq!(stub.requests(), 0, "the retry must be backed off");
    }

    #[test]
    fn a_successful_refresh_clears_the_backoff() {
        let fixture = Fixture::new();
        let stub = Stub::start("HTTP/1.1 200 OK", SAMPLE.as_bytes().to_vec());

        resolve(
            &fixture.home,
            true,
            &fixture.downloader(false),
            &options(&stub.url, TTL),
        );

        let attempt = fixture.home.metadata().join(ATTEMPT_FILE);
        assert!(
            !attempt.exists(),
            "a success must not leave a backoff marker"
        );
    }

    #[test]
    fn a_duplicate_row_is_rejected_even_across_versions() {
        // `9.6` and `9.6.0` are the same matrix key.
        let text = r#"{"schema": 1, "generated_at": "2026-12-10", "gradle_max_jdk": [
            {"version": "10.0", "max_jdk": 25},
            {"version": "10.0.0", "max_jdk": 25}]}"#;
        let err = Document::parse(text.as_bytes()).unwrap_err();
        assert!(
            err.why_text().unwrap_or_default().contains("duplicate"),
            "{err:?}"
        );
    }

    #[test]
    fn online_rules_never_feed_the_template_defaults() {
        // A supplement is only ever consumed by validation. `andx init` reads the
        // constants in `config::model::defaults`, so a newer upstream release
        // cannot change generated projects without a new andx release. This test
        // pins that separation: if it fails, someone wired the two together.
        let document = Document::parse(SAMPLE.as_bytes()).expect("parse");
        let supplement = document.supplement();

        assert!(supplement.agp_row((9, 6)).is_some(), "the sample is newer");
        assert_eq!(
            crate::config::model::defaults::AGP_VERSION,
            "9.5.3",
            "template defaults must not follow online metadata"
        );
    }

    #[test]
    fn the_published_document_round_trips_through_the_downloader() {
        // Exercises the real file end-to-end: size limit, fetch, parse, cache.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("compat")
            .join(FILE);
        let published = std::fs::read(&path).expect("published document");
        let fixture = Fixture::new();
        let stub = Stub::start("HTTP/1.1 200 OK", published.clone());

        let resolution = resolve(
            &fixture.home,
            true,
            &fixture.downloader(false),
            &options(&stub.url, TTL),
        );

        assert_eq!(resolution.source, Source::Network);
        let document = resolution.document.expect("document");
        assert!(
            document.agp.iter().any(|rule| rule.version == "9.5"),
            "the default project's AGP line must be published"
        );
        assert_eq!(
            std::fs::read(cache_path(&fixture.home)).expect("cache"),
            published
        );
    }

    #[test]
    fn the_published_document_covers_the_builtin_baseline() {
        // Guards against the repository file drifting from the binary: every
        // built-in row must also be published, or a client older than the file
        // would see inconsistent data.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("compat")
            .join(FILE);
        let bytes = std::fs::read(&path).unwrap_or_else(|err| {
            panic!("cannot read {}: {err}", path.display());
        });
        let document = Document::parse(&bytes).expect("published document is valid");

        for entry in compat::MATRIX {
            let rule = document
                .agp
                .iter()
                .find(|rule| compat::minor_key(&rule.version) == Some(entry.agp))
                .unwrap_or_else(|| panic!("published document is missing AGP {:?}", entry.agp));
            assert_eq!(rule.min_gradle, entry.min_gradle, "AGP {:?}", entry.agp);
            assert_eq!(rule.min_jdk, entry.min_jdk, "AGP {:?}", entry.agp);
            assert_eq!(rule.max_api, entry.max_api, "AGP {:?}", entry.agp);
        }

        for (key, max) in compat::GRADLE_MAX_JDK {
            assert_eq!(
                document
                    .gradle_max_jdk
                    .iter()
                    .find(|(candidate, _)| candidate == key)
                    .map(|(_, max)| *max),
                Some(*max),
                "published document is missing Gradle {key:?}"
            );
        }
    }
}
