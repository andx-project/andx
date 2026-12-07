# andx Networking Design

> Status: Phase 0 review approved (2026-12-02)
> Related docs: [cache.md](cache.md), [security.md](security.md)

## 1. Goals

Network access is a **first-class citizen**. Android development is heavily network-dependent (Google Maven, Maven Central, dl.google.com, Adoptium, services.gradle.org), and direct Google access must not be assumed.

All components (JDK/Gradle/SDK/metadata) obtain content **only through one unified Downloader**.

## 2. Tech Choices

- **HTTP client: `reqwest` (blocking mode) + `rustls`**.
  - The MVP CLI is a sequential flow; no tokio needed; the blocking API keeps complexity low.
  - rustls avoids an OpenSSL system dependency (static-linking friendly, consistent across platforms).
  - features: `blocking`, `rustls-tls`, `socks` (SOCKS5), `json` (Adoptium API).
- Exactly one place makes network requests, making proxy/retry/verify/test-doubling a single point of change.

## 3. Downloader API

```rust
pub struct DownloadOptions<'a> {
    pub url: &'a str,
    pub expected_sha256: Option<&'a str>,  // or sha1
    pub destination: &'a Path,             // final file path (.part managed internally)
    pub label: &'a str,                    // progress display name
    pub max_retries: u32,                  // default 3
}

pub struct Downloader {
    client: reqwest::blocking::Client,
    cache: PathBuf,                        // ~/.andx/cache/dlcache
    progress: Arc<dyn ProgressReporter>,   // injected by the ui module
}
```

Behavior:

1. Cache hit at `cache/dlcache/<hash>` with valid checksum → copy directly, zero network (usable offline).
2. Otherwise download to `downloads/<hash>.part` (`.part` suffix avoids mistaking it for complete).
3. On retry with an existing `.part`, send `Range: bytes=<downloaded>-` to resume; if the server replies 200 (no Range support), restart from scratch. Resume is the default path for 1 GB+ emulator system images.
4. After download, verify checksum → move into `cache/dlcache/` → return the cached path.
5. Verification failure → delete `.part`, raise `NetworkError(ChecksumMismatch)` (with expected/actual values).

## 4. Proxy

- **Explicitly read environment variables** and build `reqwest::Proxy` (reqwest does not read them automatically; assembly is manual):
  - `HTTP_PROXY` / `http_proxy`
  - `HTTPS_PROXY` / `https_proxy`
  - `ALL_PROXY` / `all_proxy` (generic, incl. SOCKS5: `socks5://host:port`)
  - `NO_PROXY` / `no_proxy` (domain list, mapped to `Proxy::no_proxy`; **only consulted when a proxy is configured**)
- Both cases are read, lowercase preferred (Linux convention; macOS/Windows usually uppercase only — supporting both is harmless).
- **Selection rule**: a fixed order `HTTPS_PROXY` → `HTTP_PROXY` → `ALL_PROXY`, first non-empty value wins, **independent of the target URL's scheme**. andx only downloads over https, and plenty of environments still export just `HTTP_PROXY`; matching strictly by scheme would cut those users off. `andx info` and `andx doctor` print the result of this exact rule (with its source), so the report cannot drift from the behaviour.
- Global config can override field by field: `[proxy] http` / `https` / `socks5` / `no_proxy` / `ca_cert`. Unset fields keep the environment value. `ca_cert` adds a trusted root and applies to direct and proxied traffic alike.

### 4.1 Which child processes get the proxy

andx does not only use the proxy itself; it hands it to its children. Java tools (Gradle, `sdkmanager`) **ignore** `HTTP(S)_PROXY` entirely (measured: dependency resolution still went direct with the variables exported) and only read JVM system properties, so the two paths are handled separately:

| Who downloads | How it gets the proxy |
|---|---|
| andx itself | `[proxy]` / `*_PROXY` |
| Gradle (AGP / Compose dependencies) | andx injects `-Dhttps.proxyHost` / `-Dhttps.proxyPort` / `-D…nonProxyHosts` |
| `android sdk` (cmdline-tools 23+) | andx exports `HTTPS_PROXY` / `ALL_PROXY` / `NO_PROXY` to the child |
| Legacy `sdkmanager` (Java) | ❌ reads neither, and cannot be injected (known limitation) |
| A `./gradlew` you run yourself | ❌ bypasses andx; configure `gradle.properties` |

Details:

- `no_proxy` is converted to Java's `nonProxyHosts` format: `|`-separated, with a leading dot turned into a `*.` wildcard (`.corp.example` → `*.corp.example`); **port suffixes are stripped and CIDR entries dropped**, because Java supports neither.
- Credentials in the proxy URL (`http://user:pass@host:port`) travel as `proxyUser`/`proxyPassword` through `GRADLE_OPTS` rather than the command line, so a password never shows in `ps` or in the `command:` line printed on failure.
- SOCKS5 is **best-effort** for Gradle: Java has a single `socksProxyHost`, and whether Gradle's HTTP client honours it depends on the client.
- Only when you run `./gradlew` yourself do you need:

```properties
# ~/.gradle/gradle.properties
systemProp.https.proxyHost=proxy.corp.example
systemProp.https.proxyPort=8080
systemProp.https.nonProxyHosts=localhost|*.corp.example
systemProp.http.proxyHost=proxy.corp.example
systemProp.http.proxyPort=8080
```

A MITM proxy also needs the **JDK** to trust the corporate CA (`[proxy] ca_cert` only covers andx): import it with `keytool -importcert` or give Gradle `-Djavax.net.ssl.trustStore=...`.

## 5. Timeout & Retry

- Connect timeout: 30s (configurable).
- No hard overall read timeout (large files like the ~200 MB SDK zip), bounded by retry limits.
- Retry: default 3 attempts, exponential backoff (1s → 2s → 4s), only for retryable errors (connect failure, timeout, 5xx, checksum-failed rebuild).
- Checksum failures also retry (at most 1 extra attempt, preventing infinite loops).
- Progress: files over 5 MB show progress (indicatif optional; MVP prints percentage lines to avoid a new dependency).

## 6. Offline Mode

- Triggered by `--offline` flag or `ANDX_OFFLINE=1` environment variable.
- Behavior: skip all network requests; use `cache/dlcache` hits directly.
- Missing toolchains **fail fast**, with messages distinguishing "cache present but verification failed" from "never downloaded".
- `andx doctor` reports local state only and marks `OFFLINE`.

## 7. Mirrors

Mirror scopes:

- `jdk` / `gradle`: **global config only** (`~/.andx/state/config.toml`). Toolchain acquisition is environment behavior and does not travel with the project.
- `maven`: **global or project level**; project level goes in `andx.toml` under `[mirror] maven`. It applies to the generated settings.gradle.kts repository list and must stay reproducible with the project.

```toml
# global config.toml
[mirror]
jdk = "https://mirror.example.com/adoptium"
gradle = "https://mirror.example.com/gradle-dist"
maven = "https://mirror.example.com/maven/google"
```

- Mapping rule: Downloader does **host replacement** for `jdk`/`gradle` (host/prefix replaced with the mirror address, path preserved), keeping checksum semantics intact.
- **Flattened layouts** are supported too: public redistributors (Tencent Cloud, Huawei Cloud, …) serve `<base>/<file>` without the `/distributions/` segment, so andx appends a flattened candidate after the host-swap form. `[mirror] gradle = "https://mirrors.cloud.tencent.com/gradle"` therefore works directly; with `strict_mirror = true` only mirror forms are accepted.
- When a mirror is unusable and andx falls back to the official host, it prints `mirror <url> unusable (<reason>); using the official host`, so a configured-but-ineffective mirror is never silent.
- The Maven mirror is special: it applies to the **generated project's** `pluginManagement`/`dependencyResolutionManagement` repository list. When selecting a mirror, andx checks that it covers Google Maven, Maven Central, and the Gradle Plugin Portal together (the generated `pluginManagement` includes `gradlePluginPortal()`); incomplete coverage produces a warning explaining the consequence (plugin resolution still hits official sources and may be blocked by the network).
- Automatic fallback to official sources when the mirror is unreachable (unless `strict_mirror = true`).

## 8. Verification & Metadata Sources

| Artifact | URL | checksum source |
|---|---|---|
| JDK | `api.adoptium.net/v3/binary/...` | `sha256` from the `v3/assets/...` JSON |
| Gradle | `services.gradle.org/distributions/gradle-X-bin.zip` | sidecar `-bin.zip.sha256` |
| cmdline-tools | `dl.google.com/android/repository/commandlinetools-linux_latest.zip` | checksum for the matching build in `repository2-3.xml` |
| SDK components | handled internally by sdkmanager (`--sdk_root` install) | sdkmanager's own verification; andx trusts official behavior |
| Metadata files | repository XML/JSON | cached with a daily TTL, validated over HTTP |
| Compatibility matrix `compat-v1.json` | one fixed andx-controlled HTTPS URL | schema/field validation + atomic cache; built-in baseline fallback |

### 8.1 Compatibility-Matrix Metadata (Strategy A, delivered 2026-12-04)

- This metadata is read or refreshed only when an explicitly declared AGP or Gradle version is outside built-in coverage. Default projects and known combinations gain no network request.
- Exactly one fixed URL is requested (`compat/compat-v1.json` as published by this repository) through the shared `Downloader`, inheriting proxy, enterprise CA, and `--offline` behavior. No mirror, official-source fallback, or other candidate address is added.
- Unlike large toolchain archives, metadata has its own 10 s timeout, a single attempt, a 256 KiB size cap, and its own schema/field validation. Refresh failure is not a build error; degrade through the last-known-good cache to the built-in baseline as specified in toolchain.md §1.1.
- A failed refresh is not retried for an hour (marked by `cache/metadata/compat-v1.attempt`), so a machine that is offline without `--offline` does not stall on every build.
- `--offline` makes no request but permits fresh or stale valid cache reads. TTL controls refresh attempts only; it does not invalidate cached data.
- Maintainers verify the metadata using the recipe in toolchain.md §1, then publish it in this repository; clients never aggregate multiple upstream metadata sources themselves (a GitHub Action can draft the PR later, but review and a real build remain mandatory).
- Tests cover unreachable hosts, HTTP errors, timeouts, truncated JSON, unknown schemas, invalid versions, duplicate rows, oversized documents, stale offline caches, the retry backoff, and an empty cache after `cache clean`; every case falls back to the built-in baseline without damaging the old cache.

## 9. TLS & Certificates

- rustls + webpki-roots: system roots + bundled Mozilla roots (independent of distribution cert management, consistent across distros).
- Global config `[proxy] ca_cert` points to a custom CA (enterprise proxy scenarios).
- Plain-HTTP toolchain downloads are forbidden (`http://` always rejected unless explicitly configured `insecure = true` for testing).

## 10. Testing Strategy

- Downloader unit tests use local server doubles (`tiny_http`/`mockito`):
  - proxy env parsing (incl. NO_PROXY matching)
  - connection retry, checksum failure, timeout
  - offline cache hits, mirror fallback
  - checksum correct/incorrect/missing
- Integration tests (end of Phase 1) run one end-to-end pass against real reachable sources only.
