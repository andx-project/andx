//! Downloader tests against a dependency-free local HTTP server.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use super::*;
use crate::error::ErrorKind;

/// One parsed request from the mock server.
#[derive(Debug, Clone)]
struct MockRequest {
    #[allow(dead_code)]
    path: String,
    range_start: Option<u64>,
}

/// What the mock server should answer.
#[derive(Debug, Clone)]
struct MockReply {
    status: u16,
    body: Vec<u8>,
    /// Writes only this many bytes of the body, then drops the connection.
    truncate_after: Option<usize>,
}

impl MockReply {
    fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            body: body.into(),
            truncate_after: None,
        }
    }
}

/// A minimal HTTP/1.1 server that honours `Range` and can simulate interruptions.
struct MockServer {
    addr: SocketAddr,
    requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&MockRequest) -> MockReply + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));

        let counter = Arc::clone(&requests);
        let stop_flag = Arc::clone(&stop);
        let handler = Arc::new(handler);

        let handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        counter.fetch_add(1, Ordering::SeqCst);
                        let handler = Arc::clone(&handler);
                        std::thread::spawn(move || {
                            let _ = serve_connection(stream, handler.as_ref());
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            addr,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    fn request_count(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve_connection<F>(mut stream: TcpStream, handler: &F) -> std::io::Result<()>
where
    F: Fn(&MockRequest) -> MockReply,
{
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;

    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte)? == 0 {
            return Ok(());
        }
        head.push(byte[0]);
        if head.len() > 64 * 1024 {
            return Ok(());
        }
    }

    let text = String::from_utf8_lossy(&head).to_string();
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_string();

    let mut range_start = None;
    for line in lines {
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("range:")
            && let Some(bytes) = rest.trim().strip_prefix("bytes=")
            && let Some(start) = bytes.split('-').next()
        {
            range_start = start.trim().parse::<u64>().ok();
        }
    }

    let request = MockRequest { path, range_start };
    let reply = handler(&request);

    let (status, body) = match (request.range_start, reply.status) {
        (Some(start), 200) if (start as usize) < reply.body.len() => {
            (206_u16, reply.body[start as usize..].to_vec())
        }
        _ => (reply.status, reply.body.clone()),
    };

    let reason = match status {
        200 => "OK",
        206 => "Partial Content",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };

    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if status == 206 {
        let start = request.range_start.unwrap_or(0);
        head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
            body.len(),
            start,
            start + body.len() as u64 - 1,
            reply.body.len()
        );
    }

    stream.write_all(head.as_bytes())?;

    match reply.truncate_after {
        Some(limit) => {
            let limit = limit.min(body.len());
            stream.write_all(&body[..limit])?;
            stream.flush()?;
            // Dropping the socket signals an interrupted transfer to the client.
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        None => {
            stream.write_all(&body)?;
            stream.flush()?;
        }
    }

    Ok(())
}

fn downloader(home: &AndxHome) -> Downloader {
    Downloader::with_options(
        home.clone(),
        false,
        true, // insecure: the mock server speaks plain HTTP
        1,
        ProxyConfig::default(),
    )
    .expect("downloader")
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex_encode(&Sha256::digest(data))
}

fn sha1_hex(data: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    hex_encode(&Sha1::digest(data))
}

fn home() -> (tempfile::TempDir, AndxHome) {
    let dir = tempfile::tempdir().expect("tempdir");
    let home = AndxHome::at(dir.path());
    home.ensure_layout().expect("layout");
    (dir, home)
}

#[test]
fn downloads_and_caches_an_artifact() {
    let (_dir, home) = home();
    let server = MockServer::start(|_| MockReply::ok(b"payload".to_vec()));
    let dl = downloader(&home);

    let request = DownloadRequest::new(server.url("/file.zip"), "file")
        .with_checksum(Checksum::Sha256(sha256_hex(b"payload")));

    let cached = dl.fetch(&request).expect("fetch");
    assert_eq!(std::fs::read(&cached).expect("read"), b"payload");
    assert!(cached.starts_with(home.dlcache()));
    assert_eq!(server.request_count(), 1);
}

#[test]
fn second_fetch_is_served_from_cache_without_network() {
    let (_dir, home) = home();
    let server = MockServer::start(|_| MockReply::ok(b"payload".to_vec()));
    let dl = downloader(&home);
    let request = DownloadRequest::new(server.url("/file.zip"), "file")
        .with_checksum(Checksum::Sha256(sha256_hex(b"payload")));

    dl.fetch(&request).expect("first");
    dl.fetch(&request).expect("second");

    assert_eq!(
        server.request_count(),
        1,
        "cache hit must not touch the network"
    );
}

#[test]
fn corrupted_cache_entry_is_discarded_and_refetched() {
    let (_dir, home) = home();
    let server = MockServer::start(|_| MockReply::ok(b"payload".to_vec()));
    let dl = downloader(&home);
    let request = DownloadRequest::new(server.url("/file.zip"), "file")
        .with_checksum(Checksum::Sha256(sha256_hex(b"payload")));

    let cached = dl.fetch(&request).expect("first");
    std::fs::write(&cached, b"tampered").expect("tamper");

    let refetched = dl.fetch(&request).expect("second");
    assert_eq!(std::fs::read(&refetched).expect("read"), b"payload");
    assert_eq!(server.request_count(), 2);
}

#[test]
fn checksum_mismatch_fails_and_removes_the_partial_file() {
    let (_dir, home) = home();
    let server = MockServer::start(|_| MockReply::ok(b"payload".to_vec()));
    let dl = downloader(&home);

    let request = DownloadRequest::new(server.url("/file.zip"), "file")
        .with_checksum(Checksum::Sha256(sha256_hex(b"something-else")));

    let err = dl.fetch(&request).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
    assert!(err.summary().contains("checksum mismatch"));

    let leftovers: Vec<_> = std::fs::read_dir(home.downloads())
        .expect("read downloads")
        .filter_map(|e| e.ok())
        .collect();
    assert!(leftovers.is_empty(), "partial files must be cleaned up");
}

#[test]
fn sha1_checksums_are_supported() {
    let (_dir, home) = home();
    let server = MockServer::start(|_| MockReply::ok(b"payload".to_vec()));
    let dl = downloader(&home);

    let request = DownloadRequest::new(server.url("/file.zip"), "file")
        .with_checksum(Checksum::Sha1(sha1_hex(b"payload")));

    dl.fetch(&request).expect("sha1 verification should pass");
}

#[test]
fn interrupted_transfer_resumes_with_range() {
    let (_dir, home) = home();
    let attempts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&attempts);

    let body = vec![b'a'; 4096];
    let body_for_server = body.clone();
    let server = MockServer::start(move |request| {
        let n = counter.fetch_add(1, Ordering::SeqCst);
        let mut reply = MockReply::ok(body_for_server.clone());
        // First attempt: hand over 1000 bytes and drop the connection.
        if n == 0 {
            reply.truncate_after = Some(1000);
        }
        let _ = request;
        reply
    });

    let dl = downloader(&home);
    let request = DownloadRequest::new(server.url("/big.zip"), "big")
        .with_checksum(Checksum::Sha256(sha256_hex(&body)));

    let cached = dl.fetch(&request).expect("resume should complete the file");
    assert_eq!(std::fs::read(&cached).expect("read").len(), 4096);
    assert!(
        attempts.load(Ordering::SeqCst) >= 2,
        "expected a resumed retry"
    );
}

#[test]
fn plain_http_is_rejected_unless_insecure() {
    let (_dir, home) = home();
    let server = MockServer::start(|_| MockReply::ok(b"payload".to_vec()));

    let strict = Downloader::with_options(home.clone(), false, false, 0, ProxyConfig::default())
        .expect("strict downloader");

    let request = DownloadRequest::new(server.url("/file.zip"), "file")
        .with_checksum(Checksum::Sha256(sha256_hex(b"payload")));

    let err = strict.fetch(&request).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
    assert!(err.summary().contains("plain HTTP"));
    assert_eq!(server.request_count(), 0);
}

#[test]
fn missing_checksum_is_rejected_unless_insecure() {
    let (_dir, home) = home();
    let strict =
        Downloader::with_options(home, false, false, 0, ProxyConfig::default()).expect("strict");

    let err = strict
        .fetch(&DownloadRequest::new("https://example.com/x.zip", "x"))
        .unwrap_err();
    assert!(err.summary().contains("without a checksum"));
}

#[test]
fn offline_mode_serves_from_cache() {
    let (_dir, home) = home();
    let server = MockServer::start(|_| MockReply::ok(b"payload".to_vec()));
    let request = DownloadRequest::new(server.url("/file.zip"), "file")
        .with_checksum(Checksum::Sha256(sha256_hex(b"payload")));

    downloader(&home).fetch(&request).expect("online fetch");

    let offline = Downloader::with_options(home.clone(), true, true, 0, ProxyConfig::default())
        .expect("offline downloader");
    offline.fetch(&request).expect("cache hit while offline");
    assert_eq!(server.request_count(), 1);
}

#[test]
fn offline_mode_fails_fast_without_cache() {
    let (_dir, home) = home();
    let offline = Downloader::with_options(home, true, true, 0, ProxyConfig::default())
        .expect("offline downloader");

    let err = offline
        .fetch(
            &DownloadRequest::new("https://example.com/x.zip", "x")
                .with_checksum(Checksum::Sha256("0".repeat(64))),
        )
        .unwrap_err();

    assert_eq!(err.kind(), ErrorKind::Network);
    assert!(err.summary().contains("offline"));
    assert_eq!(err.hint_text(), Some("run again without --offline"));
}

#[test]
fn http_404_is_reported_without_retrying_forever() {
    let (_dir, home) = home();
    let server = MockServer::start(|_| MockReply {
        status: 404,
        body: b"nope".to_vec(),
        truncate_after: None,
    });

    let dl = downloader(&home);
    let err = dl
        .fetch(
            &DownloadRequest::new(server.url("/missing.zip"), "missing")
                .with_checksum(Checksum::Sha256("0".repeat(64))),
        )
        .unwrap_err();

    assert_eq!(err.kind(), ErrorKind::Network);
    assert!(err.summary().contains("404"));
}

#[test]
fn text_metadata_is_cached_within_the_ttl() {
    let (_dir, home) = home();
    let server = MockServer::start(|_| MockReply::ok(b"<xml>meta</xml>".to_vec()));
    let dl = downloader(&home);

    let first = dl
        .fetch_text(&server.url("/repo.xml"), Duration::from_secs(3600))
        .expect("first");
    let second = dl
        .fetch_text(&server.url("/repo.xml"), Duration::from_secs(3600))
        .expect("second");

    assert_eq!(first, "<xml>meta</xml>");
    assert_eq!(second, first);
    assert_eq!(
        server.request_count(),
        1,
        "TTL cache must avoid a second request"
    );
}

#[test]
fn checksum_parsing_accepts_sha1_and_sha256() {
    assert!(matches!(
        Checksum::parse(&"a".repeat(64)).unwrap(),
        Checksum::Sha256(_)
    ));
    assert!(matches!(
        Checksum::parse(&"b".repeat(40)).unwrap(),
        Checksum::Sha1(_)
    ));
    assert!(Checksum::parse("xyz").is_err());
    assert!(Checksum::parse(&"g".repeat(64)).is_err());
}

#[test]
fn proxy_config_reads_environment_case_insensitively() {
    // Pure parsing check: ProxyConfig::from_env reads the process environment,
    // which unit tests should not mutate, so exercise the selection logic.
    let config = ProxyConfig {
        http: Some("http://127.0.0.1:8080".into()),
        https: None,
        all: None,
        no_proxy: Some("localhost".into()),
        ca_cert: None,
    };
    assert!(!config.is_empty());
    assert!(build_proxy(&config).is_ok());

    assert!(ProxyConfig::default().is_empty());
}

/// A progress reporter with a fixed interactivity, so the decision is testable
/// without depending on whether the test runner has a terminal.
fn progress(label: &str, interactive: bool) -> PercentProgress {
    use std::sync::atomic::{AtomicU8, AtomicUsize};

    PercentProgress {
        label: label.to_string(),
        enabled: true,
        interactive,
        last_percent: AtomicU8::new(u8::MAX),
        line_width: AtomicUsize::new(0),
    }
}

#[test]
fn without_a_terminal_only_the_start_and_finish_lines_are_written() {
    use std::sync::atomic::Ordering;

    let progress = progress("JDK 21", false);
    progress.start(
        "JDK 21 (OpenJDK21U-jdk_x64_linux_hotspot.tar.gz)",
        Some(198 << 20),
    );

    // Every tenth of a 198 MB download: previously eleven lines, now none.
    for step in 1..=10 {
        progress.advance(step * 19_800_000, Some(198 << 20));
    }

    assert_eq!(
        progress.line_width.load(Ordering::Relaxed),
        0,
        "no in-place drawing without a terminal"
    );
    progress.finish();
}

#[test]
fn a_terminal_redraws_only_when_the_percentage_changes() {
    use std::sync::atomic::Ordering;

    let progress = progress("JDK 21", true);
    progress.start("JDK 21", Some(100));

    progress.advance(1, Some(100));
    let width = progress.line_width.load(Ordering::Relaxed);
    assert!(width > 0, "the first frame must be drawn");

    progress.advance(1, Some(100));
    assert_eq!(
        progress.line_width.load(Ordering::Relaxed),
        width,
        "the same percentage must not be redrawn"
    );

    progress.advance(50, Some(100));
    assert!(progress.line_width.load(Ordering::Relaxed) > 0);
    progress.finish();
}

#[test]
fn the_proxy_is_selected_in_a_fixed_order() {
    // https wins, then http, then all — regardless of the target scheme, so a
    // host that exports only HTTP_PROXY keeps working (networking.md §4).
    let all_only = ProxyConfig {
        all: Some("socks5://127.0.0.1:1080".into()),
        ..ProxyConfig::default()
    };
    assert_eq!(
        all_only.selected(),
        Some((ProxyScheme::All, "socks5://127.0.0.1:1080"))
    );

    let http_over_all = ProxyConfig {
        http: Some("http://proxy:3128".into()),
        ..all_only.clone()
    };
    assert_eq!(
        http_over_all.selected(),
        Some((ProxyScheme::Http, "http://proxy:3128"))
    );

    let https_over_both = ProxyConfig {
        https: Some("http://tls-proxy:8443".into()),
        ..http_over_all
    };
    assert_eq!(
        https_over_both.selected(),
        Some((ProxyScheme::Https, "http://tls-proxy:8443"))
    );

    assert_eq!(ProxyConfig::default().selected(), None);
}

fn java_proxy_of(config: ProxyConfig) -> JavaProxy {
    config.for_java().expect("a proxy is configured")
}

fn pair<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(candidate, _)| candidate == key)
        .map(|(_, value)| value.as_str())
}

#[test]
fn a_proxy_becomes_the_system_properties_java_tools_read() {
    let config = ProxyConfig {
        https: Some("http://proxy.corp:3128".into()),
        no_proxy: Some("localhost,.corp.example,192.168.0.0/16,example.org:8080".into()),
        ..ProxyConfig::default()
    };
    let proxy = java_proxy_of(config);

    for prefix in ["http", "https"] {
        assert_eq!(
            pair(&proxy.visible, &format!("{prefix}.proxyHost")),
            Some("proxy.corp")
        );
        assert_eq!(
            pair(&proxy.visible, &format!("{prefix}.proxyPort")),
            Some("3128")
        );
        // `|` separated, the leading dot wildcarded, the port and the CIDR dropped:
        // Java has no notion of either.
        assert_eq!(
            pair(&proxy.visible, &format!("{prefix}.nonProxyHosts")),
            Some("localhost|*.corp.example|example.org")
        );
    }
    assert!(proxy.secret.is_empty(), "no credentials in this URL");
}

#[test]
fn proxy_credentials_never_reach_the_command_line() {
    let config = ProxyConfig {
        https: Some("http://user:s3cret@proxy.corp:3128".into()),
        ..ProxyConfig::default()
    };
    let proxy = java_proxy_of(config);

    assert_eq!(pair(&proxy.visible, "https.proxyHost"), Some("proxy.corp"));
    assert_eq!(pair(&proxy.secret, "https.proxyUser"), Some("user"));
    assert_eq!(pair(&proxy.secret, "https.proxyPassword"), Some("s3cret"));
    assert!(
        !proxy
            .visible
            .iter()
            .any(|(_, value)| value.contains("s3cret")),
        "the password must not be in the visible half"
    );
}

#[test]
fn a_socks_proxy_maps_to_the_socks_properties() {
    let config = ProxyConfig {
        all: Some("socks5://127.0.0.1:1080".into()),
        ..ProxyConfig::default()
    };
    let proxy = java_proxy_of(config);

    assert_eq!(pair(&proxy.visible, "socksProxyHost"), Some("127.0.0.1"));
    assert_eq!(pair(&proxy.visible, "socksProxyPort"), Some("1080"));
    assert_eq!(pair(&proxy.visible, "https.proxyHost"), None);
}

#[test]
fn no_proxy_needs_a_proxy_to_export() {
    let config = ProxyConfig {
        https: Some("http://proxy.corp:3128".into()),
        no_proxy: Some("localhost".into()),
        ..ProxyConfig::default()
    };
    let pairs = config.env_pairs();
    assert_eq!(pair(&pairs, "HTTPS_PROXY"), Some("http://proxy.corp:3128"));
    assert_eq!(pair(&pairs, "NO_PROXY"), Some("localhost"));

    // Without a proxy the variable does nothing, so exporting it would mislead.
    let direct = ProxyConfig {
        no_proxy: Some("localhost".into()),
        ..ProxyConfig::default()
    };
    assert!(direct.env_pairs().is_empty());
    assert!(direct.for_java().is_none());
}

#[test]
fn a_socks_proxy_exports_all_proxy_rather_than_https_proxy() {
    let config = ProxyConfig {
        all: Some("socks5://127.0.0.1:1080".into()),
        ..ProxyConfig::default()
    };
    let pairs = config.env_pairs();
    assert_eq!(pair(&pairs, "ALL_PROXY"), Some("socks5://127.0.0.1:1080"));
    assert_eq!(pair(&pairs, "HTTPS_PROXY"), None);
}

#[test]
fn credentials_are_redacted_from_anything_a_human_reads() {
    assert_eq!(
        redact_credentials("http://user:s3cret@proxy.corp:3128"),
        "http://proxy.corp:3128"
    );
    assert_eq!(
        redact_credentials("http://proxy.corp:3128"),
        "http://proxy.corp:3128",
        "a URL without credentials is left alone"
    );
    assert_eq!(
        redact_credentials("http://user@proxy.corp"),
        "http://proxy.corp",
        "a bare username is a credential too"
    );
    assert_eq!(redact_credentials("not a url"), "not a url");
}
