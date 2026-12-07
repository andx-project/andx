//! The single network entry point: proxy, retry, resume, checksum, cache.
//!
//! Every component that fetches bytes (JDK, Gradle, Android SDK metadata and
//! archives) goes through [`Downloader`], so proxy handling, retry policy,
//! verification and the on-disk cache exist in exactly one place. See
//! `docs/networking.md`.

use std::fs::{File, OpenOptions};
use std::io::{IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::blocking::{Client, Response};
use reqwest::header::RANGE;
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::cache::{AndxHome, url_key};
use crate::error::{Error, Result};

/// Default number of retries after the first attempt.
pub const DEFAULT_RETRIES: u32 = 3;

/// Connect timeout; large files are bounded by retries instead.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Expected digest of a downloaded artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checksum {
    Sha256(String),
    Sha1(String),
}

impl Checksum {
    /// Guesses the algorithm from the digest length (64 = sha256, 40 = sha1).
    pub fn parse(value: &str) -> Result<Self> {
        let normalized = value.trim().to_ascii_lowercase();
        match normalized.len() {
            64 if normalized.chars().all(|c| c.is_ascii_hexdigit()) => {
                Ok(Checksum::Sha256(normalized))
            }
            40 if normalized.chars().all(|c| c.is_ascii_hexdigit()) => {
                Ok(Checksum::Sha1(normalized))
            }
            _ => Err(Error::config(format!("`{value}` is not a valid checksum"))
                .why("checksums are 40 hex chars (sha1) or 64 hex chars (sha256)")),
        }
    }

    fn algorithm(&self) -> &'static str {
        match self {
            Checksum::Sha256(_) => "sha256",
            Checksum::Sha1(_) => "sha1",
        }
    }

    fn expected(&self) -> &str {
        match self {
            Checksum::Sha256(v) | Checksum::Sha1(v) => v,
        }
    }

    /// Computes the digest of a file and compares it.
    fn matches_file(&self, path: &Path) -> Result<bool> {
        let actual = digest_file(path, self)?;
        Ok(actual == self.expected())
    }
}

fn digest_file(path: &Path, checksum: &Checksum) -> Result<String> {
    let mut file = File::open(path).map_err(|err| Error::io(path, err))?;
    let mut buffer = vec![0_u8; 64 * 1024];

    let hex = match checksum {
        Checksum::Sha256(_) => {
            let mut hasher = Sha256::new();
            loop {
                let read = file.read(&mut buffer).map_err(|err| Error::io(path, err))?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
            }
            hex_encode(&hasher.finalize())
        }
        Checksum::Sha1(_) => {
            let mut hasher = Sha1::new();
            loop {
                let read = file.read(&mut buffer).map_err(|err| Error::io(path, err))?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
            }
            hex_encode(&hasher.finalize())
        }
    };
    Ok(hex)
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Receives transfer progress. Implemented by the UI layer.
pub trait Progress: Send + Sync {
    fn start(&self, label: &str, total: Option<u64>);
    fn advance(&self, downloaded: u64, total: Option<u64>);
    fn finish(&self);

    /// Free-form notice (mirror fallback, retry, …). Ignored by default.
    fn note(&self, _message: &str) {}
}

/// A progress sink that ignores everything (tests, `--quiet`).
pub struct NoProgress;

impl Progress for NoProgress {
    fn start(&self, _label: &str, _total: Option<u64>) {}
    fn advance(&self, _downloaded: u64, _total: Option<u64>) {}
    fn finish(&self) {}
}

/// Proxy settings resolved from the environment and global configuration.
#[derive(Debug, Clone, Default)]
pub struct ProxyConfig {
    pub http: Option<String>,
    pub https: Option<String>,
    pub all: Option<String>,
    pub no_proxy: Option<String>,
    pub ca_cert: Option<PathBuf>,
}

/// Which configured proxy URL applies.
///
/// The three fields are tried in a fixed order, independent of the target
/// scheme (`docs/networking.md` §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyScheme {
    Https,
    Http,
    All,
}

impl ProxyScheme {
    /// The field name this comes from inside `[proxy]`.
    pub fn field(self) -> &'static str {
        match self {
            ProxyScheme::Https => "https",
            ProxyScheme::Http => "http",
            ProxyScheme::All => "socks5",
        }
    }

    /// The environment variable this comes from.
    pub fn env_var(self) -> &'static str {
        match self {
            ProxyScheme::Https => "HTTPS_PROXY",
            ProxyScheme::Http => "HTTP_PROXY",
            ProxyScheme::All => "ALL_PROXY",
        }
    }
}

impl ProxyConfig {
    /// Reads `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` (either case).
    ///
    /// Lowercase wins, following Linux convention; supporting both is harmless
    /// on macOS and Windows where only uppercase is common.
    pub fn from_env() -> Self {
        Self {
            http: read_env(&["http_proxy", "HTTP_PROXY"]),
            https: read_env(&["https_proxy", "HTTPS_PROXY"]),
            all: read_env(&["all_proxy", "ALL_PROXY"]),
            no_proxy: read_env(&["no_proxy", "NO_PROXY"]),
            ca_cert: None,
        }
    }

    /// The URL that will actually be used, and which field supplied it.
    ///
    /// One rule for the HTTP client *and* for `andx info`/`doctor`, so the
    /// report cannot drift from the behaviour. `HTTPS_PROXY` wins first and the
    /// choice ignores the target scheme on purpose: andx only downloads over
    /// https, and a host that exports just `HTTP_PROXY` (still a common setup)
    /// would otherwise lose its proxy.
    pub fn selected(&self) -> Option<(ProxyScheme, &str)> {
        if let Some(url) = &self.https {
            return Some((ProxyScheme::Https, url));
        }
        if let Some(url) = &self.http {
            return Some((ProxyScheme::Http, url));
        }
        self.all.as_deref().map(|url| (ProxyScheme::All, url))
    }

    /// The proxy as JVM system properties, or `None` when connecting directly.
    ///
    /// Gradle and `sdkmanager` never look at `HTTP(S)_PROXY`; they read
    /// `System.getProperty("https.proxyHost")` and friends, so the values have to
    /// be passed as `-D` (`docs/networking.md` §4.1).
    pub fn for_java(&self) -> Option<JavaProxy> {
        let (scheme, url) = self.selected()?;
        let parsed = reqwest::Url::parse(url).ok()?;
        let host = parsed.host_str()?.to_string();
        let port = parsed.port().or_else(|| match parsed.scheme() {
            "http" => Some(80),
            "https" => Some(443),
            "socks5" | "socks5h" => Some(1080),
            _ => None,
        })?;

        let mut proxy = JavaProxy::default();

        match scheme {
            // Java has a single SOCKS switch; whether Gradle's HTTP client
            // honours it is up to the client, so this stays best-effort.
            ProxyScheme::All => {
                proxy.visible.push(("socksProxyHost".to_string(), host));
                proxy
                    .visible
                    .push(("socksProxyPort".to_string(), port.to_string()));
            }
            // A proxy for https traffic is also the setting for http, and
            // Gradle reads both independently.
            ProxyScheme::Https | ProxyScheme::Http => {
                for prefix in ["http", "https"] {
                    proxy
                        .visible
                        .push((format!("{prefix}.proxyHost"), host.clone()));
                    proxy
                        .visible
                        .push((format!("{prefix}.proxyPort"), port.to_string()));
                }
            }
        }

        // Credentials must never reach argv: they would show up in `ps` and in
        // the `command:` line andx prints when Gradle fails.
        let user = parsed.username();
        if !user.is_empty() {
            let password = parsed.password().unwrap_or_default();
            for prefix in ["http", "https"] {
                proxy
                    .secret
                    .push((format!("{prefix}.proxyUser"), user.to_string()));
                proxy
                    .secret
                    .push((format!("{prefix}.proxyPassword"), password.to_string()));
            }
        }

        if let Some(hosts) = self.no_proxy.as_deref().and_then(java_non_proxy_hosts) {
            for prefix in ["http", "https"] {
                proxy
                    .visible
                    .push((format!("{prefix}.nonProxyHosts"), hosts.clone()));
            }
        }

        Some(proxy)
    }

    /// The proxy as the environment variables child tools read.
    ///
    /// Gradle ignores them, but `android sdk` and anything else that speaks
    /// `HTTP(S)_PROXY` picks them up, so a `[proxy]`-only setup still installs
    /// packages (`docs/networking.md` §4.1).
    pub fn env_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        if let Some((scheme, url)) = self.selected() {
            let name = match scheme {
                // andx only downloads https; an http:// proxy URL is still the
                // thing to use for https requests, which is what HTTPS_PROXY means.
                ProxyScheme::Https | ProxyScheme::Http => "HTTPS_PROXY",
                ProxyScheme::All => "ALL_PROXY",
            };
            pairs.push((name.to_string(), url.to_string()));
        }
        if let Some(no_proxy) = &self.no_proxy
            && !no_proxy.trim().is_empty()
            && !pairs.is_empty()
        {
            pairs.push(("NO_PROXY".to_string(), no_proxy.clone()));
        }
        pairs
    }

    /// True when no proxy is configured.
    pub fn is_empty(&self) -> bool {
        self.https.is_none() && self.http.is_none() && self.all.is_none()
    }
}

/// Proxy settings expressed as the JVM system properties Java tools read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JavaProxy {
    /// Safe to put on a command line: visible in `ps` and in error messages.
    pub visible: Vec<(String, String)>,
    /// Carries a credential; must travel through the environment instead.
    pub secret: Vec<(String, String)>,
}

impl JavaProxy {
    pub fn is_empty(&self) -> bool {
        self.visible.is_empty() && self.secret.is_empty()
    }
}

/// Converts a `NO_PROXY` list to Java's `nonProxyHosts` format.
///
/// Java joins patterns with `|`, understands `*` but has no notion of ports or
/// CIDR ranges, so a port suffix is stripped and CIDR entries are dropped (they
/// still apply to andx's own downloader).
fn java_non_proxy_hosts(list: &str) -> Option<String> {
    let patterns: Vec<String> = list
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .filter_map(|entry| {
            if entry == "*" {
                return Some("*".to_string());
            }
            if entry.contains('/') {
                return None; // CIDR: not expressible for the JVM
            }
            let host = without_port(entry)?;
            let domain_and_below = host.starts_with('.');
            let host = host.trim_start_matches('.');
            if host.is_empty() {
                return None;
            }
            // A leading dot means "this domain and everything below it", which
            // Java spells as a wildcard pattern.
            Some(if domain_and_below {
                format!("*.{host}")
            } else {
                host.to_string()
            })
        })
        .collect();

    if patterns.is_empty() {
        None
    } else {
        Some(patterns.join("|"))
    }
}

/// Drops a `:port` suffix Java cannot match on. Returns `None` for shapes it
/// would be wrong to guess at (a bare IPv6 address).
fn without_port(entry: &str) -> Option<String> {
    if let Some(rest) = entry.strip_prefix('[') {
        // `[::1]:8080` → `[::1]`
        let (head, tail) = rest.split_once(']')?;
        let tail = tail.trim_start_matches(':');
        if tail.is_empty() || tail.chars().all(|c| c.is_ascii_digit()) {
            return Some(format!("[{head}]"));
        }
        return None;
    }

    match entry.rsplit_once(':') {
        Some((host, port))
            if !host.contains(':')
                && !port.is_empty()
                && port.chars().all(|c| c.is_ascii_digit()) =>
        {
            Some(host.to_string())
        }
        Some(_) => None,
        None => Some(entry.to_string()),
    }
}

/// Hides any `user:password@` in a URL, for anything a human will read.
///
/// `andx info`, `andx doctor` and error messages must never echo a proxy
/// password, so they print the `scheme://host:port` form instead
/// (`docs/security.md` §9).
pub fn redact_credentials(url: &str) -> String {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return url.to_string();
    };
    if parsed.username().is_empty() && parsed.password().is_none() {
        return url.to_string();
    }
    let host = parsed.host_str().unwrap_or_default();
    match parsed.port() {
        Some(port) => format!("{}://{host}:{port}", parsed.scheme()),
        None => format!("{}://{host}", parsed.scheme()),
    }
}

fn read_env(names: &[&str]) -> Option<String> {
    for name in names {
        if let Ok(value) = std::env::var(name)
            && !value.trim().is_empty()
        {
            return Some(value);
        }
    }
    None
}

/// Request for one artifact.
#[derive(Debug, Clone)]
pub struct DownloadRequest {
    /// Source URL (must be https unless insecure mode is enabled).
    pub url: String,
    /// Human-readable label used for progress output.
    pub label: String,
    /// Expected checksum; absent checksums are rejected unless insecure.
    pub checksum: Option<Checksum>,
}

impl DownloadRequest {
    pub fn new(url: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            label: label.into(),
            checksum: None,
        }
    }

    pub fn with_checksum(mut self, checksum: Checksum) -> Self {
        self.checksum = Some(checksum);
        self
    }

    pub fn with_checksum_opt(mut self, checksum: Option<Checksum>) -> Self {
        self.checksum = checksum;
        self
    }
}

/// Shared downloader: one HTTP client, one cache, one retry policy.
pub struct Downloader {
    client: Client,
    home: AndxHome,
    offline: bool,
    allow_insecure: bool,
    retries: u32,
}

impl std::fmt::Debug for Downloader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Downloader")
            .field("home", &self.home.root())
            .field("offline", &self.offline)
            .field("allow_insecure", &self.allow_insecure)
            .field("retries", &self.retries)
            .finish()
    }
}

impl Downloader {
    /// Builds a downloader for the given root.
    pub fn new(home: AndxHome, offline: bool) -> Result<Self> {
        Self::with_options(
            home,
            offline,
            false,
            DEFAULT_RETRIES,
            ProxyConfig::from_env(),
        )
    }

    /// Full constructor, used by tests and by configuration code.
    pub fn with_options(
        home: AndxHome,
        offline: bool,
        allow_insecure: bool,
        retries: u32,
        proxy: ProxyConfig,
    ) -> Result<Self> {
        let mut builder = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            // Large artifacts (SDK zips, emulator images) need no overall cap.
            .timeout(None)
            .user_agent(concat!("andx/", env!("CARGO_PKG_VERSION")));

        if !proxy.is_empty() {
            builder = builder.proxy(build_proxy(&proxy)?);
        }

        if let Some(ca) = &proxy.ca_cert {
            let pem = std::fs::read(ca).map_err(|err| Error::io(ca, err))?;
            let cert = reqwest::Certificate::from_pem(&pem).map_err(|err| {
                Error::config(format!("cannot read CA certificate {}", ca.display()))
                    .why(err.to_string())
                    .hint("point [proxy] ca_cert at a PEM file")
                    .caused_by(err)
            })?;
            builder = builder.add_root_certificate(cert);
        }

        let client = builder.build().map_err(|err| {
            Error::network("failed to initialize the HTTP client")
                .why(err.to_string())
                .caused_by(err)
        })?;

        Ok(Self {
            client,
            home,
            offline,
            allow_insecure,
            retries,
        })
    }

    pub fn is_offline(&self) -> bool {
        self.offline
    }

    pub fn home(&self) -> &AndxHome {
        &self.home
    }

    /// Returns the cached archive for `url`, downloading it when necessary.
    ///
    /// Follows the atomic protocol from `docs/cache.md` §5 steps 1–4:
    /// cache hit → `.part` download (with Range resume) → verify → promote.
    pub fn fetch(&self, request: &DownloadRequest) -> Result<PathBuf> {
        self.fetch_with_progress(request, &NoProgress)
    }

    /// Same as [`Downloader::fetch`] with progress reporting.
    pub fn fetch_with_progress(
        &self,
        request: &DownloadRequest,
        progress: &dyn Progress,
    ) -> Result<PathBuf> {
        self.validate_request(request)?;
        self.home.ensure_layout()?;

        let key = url_key(&request.url);
        let cached = self.home.dlcache().join(&key);

        if cached.is_file() {
            match self.verify(&cached, request)? {
                VerifyOutcome::Ok => return Ok(cached),
                VerifyOutcome::Mismatch { .. } => {
                    // A corrupted cache entry must never be handed out.
                    std::fs::remove_file(&cached).map_err(|err| Error::io(&cached, err))?;
                }
            }
        }

        if self.offline {
            return Err(Error::network(format!(
                "{} is not cached and andx is offline",
                request.label
            ))
            .why(format!("no verified copy at {}", cached.display()))
            .hint("run again without --offline"));
        }

        let part = self.home.downloads().join(format!("{key}.part"));
        self.transfer(request, &part, progress)?;

        match self.verify(&part, request)? {
            VerifyOutcome::Ok => {}
            VerifyOutcome::Mismatch { expected, actual } => {
                let _ = std::fs::remove_file(&part);
                return Err(
                    Error::network(format!("checksum mismatch for {}", request.label))
                        .why(format!(
                            "expected {} {}, got {actual}",
                            request
                                .checksum
                                .as_ref()
                                .map(|c| c.algorithm())
                                .unwrap_or("?"),
                            expected
                        ))
                        .hint("retry; if it persists the mirror may be serving a different build"),
                );
            }
        }

        promote(&part, &cached)?;
        Ok(cached)
    }

    /// Fetches a small text resource (repository XML, JSON metadata) with a TTL cache.
    pub fn fetch_text(&self, url: &str, ttl: Duration) -> Result<String> {
        if self.allow_insecure || url.starts_with("https://") {
            // ok
        } else {
            return Err(insecure_error(url));
        }

        self.home.ensure_layout()?;
        let key = url_key(url);
        let path = self.home.metadata().join(key);

        if let Ok(meta) = std::fs::metadata(&path)
            && let Ok(modified) = meta.modified()
            && modified.elapsed().map(|age| age < ttl).unwrap_or(false)
        {
            return std::fs::read_to_string(&path).map_err(|err| Error::io(&path, err));
        }

        if self.offline {
            return std::fs::read_to_string(&path).map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    Error::network(format!(
                        "metadata for {url} is not cached and andx is offline"
                    ))
                    .hint("run again without --offline")
                    .caused_by(err)
                } else {
                    Error::io(&path, err)
                }
            });
        }

        let body = self.get_text_with_retry(url)?;
        std::fs::write(&path, &body).map_err(|err| Error::io(&path, err))?;
        Ok(body)
    }

    /// Fetches small, optional metadata in one bounded attempt.
    ///
    /// Deliberately unlike [`Downloader::fetch_text`]: every caller of this
    /// method has a fallback (a cached copy or data compiled into the binary),
    /// so retries and an unbounded read would only delay the command
    /// (`docs/toolchain.md` §1.1).
    pub fn fetch_metadata(&self, url: &str, timeout: Duration, max_bytes: usize) -> Result<String> {
        if !self.allow_insecure && !url.starts_with("https://") {
            return Err(insecure_error(url));
        }

        let response = self
            .client
            .get(url)
            .timeout(timeout)
            .send()
            .and_then(|response| response.error_for_status())
            .map_err(|err| {
                Error::network(format!("failed to fetch {url}"))
                    .why(err.to_string())
                    .caused_by(err)
            })?;

        // `take` bounds the read even when the server sends no Content-Length.
        let mut body = Vec::new();
        response
            .take(max_bytes as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|err| {
                Error::network(format!("failed to read metadata from {url}"))
                    .why(err.to_string())
                    .caused_by(err)
            })?;

        if body.len() > max_bytes {
            return Err(Error::network(format!(
                "metadata from {url} exceeds the {max_bytes}-byte limit"
            ))
            .why("andx only trusts a bounded compatibility document"));
        }

        String::from_utf8(body).map_err(|err| {
            Error::network(format!("metadata from {url} is not UTF-8")).caused_by(err)
        })
    }

    fn validate_request(&self, request: &DownloadRequest) -> Result<()> {
        if !self.allow_insecure && !request.url.starts_with("https://") {
            return Err(insecure_error(&request.url));
        }
        if request.checksum.is_none() && !self.allow_insecure {
            return Err(Error::network(format!(
                "refusing to download {} without a checksum",
                request.label
            ))
            .why("an unverified toolchain download could be tampered with")
            .hint("report this as a bug; andx should always know the expected digest"));
        }
        Ok(())
    }

    fn verify(&self, path: &Path, request: &DownloadRequest) -> Result<VerifyOutcome> {
        let Some(checksum) = &request.checksum else {
            return Ok(VerifyOutcome::Ok);
        };
        if checksum.matches_file(path)? {
            Ok(VerifyOutcome::Ok)
        } else {
            Ok(VerifyOutcome::Mismatch {
                expected: checksum.expected().to_string(),
                actual: digest_file(path, checksum)?,
            })
        }
    }

    /// Downloads `request` into `part`, resuming an existing partial file.
    fn transfer(
        &self,
        request: &DownloadRequest,
        part: &Path,
        progress: &dyn Progress,
    ) -> Result<()> {
        if let Some(parent) = part.parent() {
            std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
        }

        let mut attempt = 0;
        loop {
            attempt += 1;
            match self.transfer_once(request, part, progress) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    if attempt > self.retries || !err.retryable {
                        return Err(err.error);
                    }
                    let backoff = Duration::from_secs(1_u64 << (attempt - 1).min(4));
                    std::thread::sleep(backoff);
                }
            }
        }
    }

    fn transfer_once(
        &self,
        request: &DownloadRequest,
        part: &Path,
        progress: &dyn Progress,
    ) -> std::result::Result<(), Retryable> {
        let existing = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);

        let mut http_request = self.client.get(&request.url);
        if existing > 0 {
            http_request = http_request.header(RANGE, format!("bytes={existing}-"));
        }

        let response = http_request.send().map_err(|err| Retryable {
            error: Error::network(format!("failed to download {}", request.label))
                .why(err.to_string())
                .hint("check your network and proxy settings, or set [mirror] in ~/.andx/state/config.toml")
                .caused_by(err),
            retryable: true,
        })?;

        let status = response.status();
        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && existing > 0 {
            // The partial file is already complete (or larger than the remote).
            return Ok(());
        }
        if !status.is_success() {
            let retryable = status.is_server_error()
                || status == reqwest::StatusCode::TOO_MANY_REQUESTS
                || status == reqwest::StatusCode::REQUEST_TIMEOUT;
            return Err(Retryable {
                error: Error::network(format!(
                    "failed to download {} (HTTP {status})",
                    request.label
                ))
                .why(format!("server responded with {status}"))
                .caused_by(status_error(status)),
                retryable,
            });
        }

        // 206 keeps the existing bytes; 200 means the server ignored Range.
        let resuming = status == reqwest::StatusCode::PARTIAL_CONTENT && existing > 0;
        let offset = if resuming { existing } else { 0 };

        let total = response.content_length().map(|len| len + offset);
        progress.start(&request.label, total);

        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .read(true)
            .truncate(false)
            .open(part)
            .map_err(|err| Retryable {
                error: Error::io(part, err),
                retryable: false,
            })?;

        if resuming {
            file.seek(SeekFrom::End(0)).map_err(|err| Retryable {
                error: Error::io(part, err),
                retryable: false,
            })?;
        } else {
            file.set_len(0).map_err(|err| Retryable {
                error: Error::io(part, err),
                retryable: false,
            })?;
            file.seek(SeekFrom::Start(0)).map_err(|err| Retryable {
                error: Error::io(part, err),
                retryable: false,
            })?;
        }

        let written =
            copy_body(response, &mut file, offset, total, progress).map_err(|err| Retryable {
                error: Error::network(format!("download of {} was interrupted", request.label))
                    .why(err.to_string())
                    .hint("andx resumes automatically; retry to continue")
                    .caused_by(err),
                retryable: true,
            })?;

        file.flush().map_err(|err| Retryable {
            error: Error::io(part, err),
            retryable: false,
        })?;

        if let Some(total) = total
            && written != total
        {
            return Err(Retryable {
                error: Error::network(format!(
                    "incomplete download of {} ({written} of {total} bytes)",
                    request.label
                ))
                .hint("retry to resume"),
                retryable: true,
            });
        }

        progress.finish();
        Ok(())
    }

    fn get_text_with_retry(&self, url: &str) -> Result<String> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self
                .client
                .get(url)
                .send()
                .and_then(|r| r.error_for_status())
            {
                Ok(response) => {
                    return response.text().map_err(|err| {
                        Error::network(format!("failed to read metadata from {url}"))
                            .why(err.to_string())
                            .caused_by(err)
                    });
                }
                Err(err) => {
                    if attempt > self.retries {
                        return Err(Error::network(format!("failed to fetch {url}"))
                            .why(err.to_string())
                            .hint("check your network and proxy settings, or set [mirror] in ~/.andx/state/config.toml")
                            .caused_by(err));
                    }
                    std::thread::sleep(Duration::from_secs(1_u64 << (attempt - 1).min(4)));
                }
            }
        }
    }
}

enum VerifyOutcome {
    Ok,
    Mismatch { expected: String, actual: String },
}

struct Retryable {
    error: Error,
    retryable: bool,
}

fn insecure_error(url: &str) -> Error {
    Error::network(format!("refusing to download over plain HTTP: {url}"))
        .why("toolchain downloads must use https to prevent tampering")
        .hint("use an https URL or a trusted mirror")
}

fn status_error(status: reqwest::StatusCode) -> std::io::Error {
    std::io::Error::other(format!("HTTP {status}"))
}

fn build_proxy(config: &ProxyConfig) -> Result<reqwest::Proxy> {
    let (_, selected) = config.selected().expect("caller checked is_empty");

    let mut proxy = reqwest::Proxy::all(selected).map_err(|err| {
        Error::config(format!(
            "invalid proxy URL `{}`",
            redact_credentials(selected)
        ))
        .why(err.to_string())
        .hint("expected a URL like http://host:port or socks5://host:port")
        .caused_by(err)
    })?;

    if let Some(no_proxy) = &config.no_proxy {
        proxy = proxy.no_proxy(reqwest::NoProxy::from_string(no_proxy));
    }

    Ok(proxy)
}

/// Copies the response body into `file`, reporting progress.
fn copy_body(
    mut response: Response,
    file: &mut File,
    offset: u64,
    total: Option<u64>,
    progress: &dyn Progress,
) -> std::io::Result<u64> {
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut written = offset;

    loop {
        let read = response.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])?;
        written += read as u64;
        progress.advance(written, total);
    }

    Ok(written)
}

/// Moves a verified `.part` file into the download cache atomically.
fn promote(part: &Path, cached: &Path) -> Result<()> {
    if let Some(parent) = cached.parent() {
        std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
    }

    // fsync before rename so a power loss cannot leave a truncated cache entry.
    if let Ok(file) = File::open(part) {
        let _ = file.sync_all();
    }

    match std::fs::rename(part, cached) {
        Ok(()) => Ok(()),
        Err(_) => {
            // Cross-device or Windows-in-use fallback: copy then remove.
            std::fs::copy(part, cached).map_err(|err| Error::io(cached, err))?;
            std::fs::remove_file(part).map_err(|err| Error::io(part, err))?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;

/// Progress for large downloads.
///
/// `networking.md` §5 asks for percentage output without a progress-bar
/// dependency. On a terminal the line is rewritten in place, so a 200 MB JDK
/// costs one line instead of eleven. When stderr is not a terminal (CI logs,
/// pipes, redirection) rewriting would be unreadable, so it prints the size once
/// and the completion once.
pub struct PercentProgress {
    label: String,
    enabled: bool,
    /// Rewrite a single line rather than appending to a scrolling log.
    interactive: bool,
    /// Last percentage drawn, so the same number is not redrawn.
    last_percent: std::sync::atomic::AtomicU8,
    /// Width of the last drawn line, used to erase a shorter replacement.
    line_width: std::sync::atomic::AtomicUsize,
}

impl PercentProgress {
    pub fn new(label: impl Into<String>, enabled: bool) -> Self {
        Self {
            label: label.into(),
            enabled,
            interactive: std::io::stderr().is_terminal(),
            last_percent: std::sync::atomic::AtomicU8::new(u8::MAX),
            line_width: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Draws `text` over the current line, blanking what the previous one left.
    fn draw(&self, text: &str) {
        use std::sync::atomic::Ordering;

        let line = format!("  {text}");
        let width = self.line_width.load(Ordering::Relaxed);
        let padding = width.saturating_sub(line.chars().count());

        let mut stderr = std::io::stderr();
        let _ = write!(stderr, "\r{line}{}", " ".repeat(padding));
        let _ = stderr.flush();
        self.line_width
            .store(line.chars().count(), Ordering::Relaxed);
    }
}

impl Progress for PercentProgress {
    fn start(&self, label: &str, total: Option<u64>) {
        if !self.enabled {
            return;
        }
        self.last_percent
            .store(0, std::sync::atomic::Ordering::Relaxed);

        // The request label names the artifact; later frames use the short one.
        match (self.interactive, total) {
            (true, Some(bytes)) => self.draw(&format!("{label}: 0% ({} MB)", bytes / 1_048_576)),
            (true, None) => self.draw(label),
            (false, Some(bytes)) => eprintln!("  {label}: {} MB", bytes / 1_048_576),
            (false, None) => eprintln!("  {label}"),
        }
    }

    fn advance(&self, downloaded: u64, total: Option<u64>) {
        // Without a terminal there is nothing to rewrite, and a line per
        // percent would be exactly the noise this replaced.
        if !self.enabled || !self.interactive {
            return;
        }
        let Some(total) = total.filter(|total| *total > 0) else {
            return;
        };

        let percent = (downloaded.saturating_mul(100) / total).min(100) as u8;
        let previous = self
            .last_percent
            .swap(percent, std::sync::atomic::Ordering::Relaxed);
        if previous == percent {
            return;
        }

        self.draw(&format!(
            "{}: {percent}% ({}/{} MB)",
            self.label,
            downloaded / 1_048_576,
            total / 1_048_576
        ));
    }

    fn finish(&self) {
        if !self.enabled {
            return;
        }
        if self.interactive {
            self.draw(&format!("{}: done", self.label));
            eprintln!();
        } else {
            eprintln!("  {}: done", self.label);
        }
    }

    fn note(&self, message: &str) {
        if !self.enabled {
            return;
        }
        // A notice must not be spliced into a half-written progress line.
        if self.interactive && self.line_width.load(std::sync::atomic::Ordering::Relaxed) > 0 {
            eprintln!();
            self.line_width
                .store(0, std::sync::atomic::Ordering::Relaxed);
        }
        eprintln!("  {message}");
    }
}
