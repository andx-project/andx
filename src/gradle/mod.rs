//! Gradle distribution management and invocation.
//!
//! andx owns the Gradle *distribution* (download, verify, install) and hands the
//! build to the real Gradle. The generated project still gets a standard wrapper
//! pointing at `services.gradle.org`, so deleting andx keeps the project usable
//! (`docs/toolchain.md` §5).

use std::path::{Path, PathBuf};

use crate::archive;
use crate::cache::{AndxHome, url_key};
use crate::error::{Error, Result};
use crate::net::{Checksum, DownloadRequest, Downloader, PercentProgress, Progress};
use crate::process::{CommandSpec, is_executable, run_capture, tool_in};

pub mod wrapper;

/// Base URL of the official distribution repository.
pub const DISTRIBUTIONS: &str = "https://services.gradle.org/distributions";

/// Download URL for a `-bin` distribution.
pub fn distribution_url(version: &str) -> String {
    format!("{DISTRIBUTIONS}/gradle-{version}-bin.zip")
}

/// URL of the published sha256 sidecar.
pub fn checksum_url(version: &str) -> String {
    format!("{DISTRIBUTIONS}/gradle-{version}-bin.zip.sha256")
}

/// Ensures the distribution for `version` is installed, returning `bin/gradle`.
///
/// A `[mirror] gradle` from the global config is tried first; unless
/// `strict_mirror` is set the official host is the fallback. The sha256 sidecar
/// is fetched from the same source as the archive, so mirror bytes are still
/// verified against a published digest.
pub fn ensure_distribution(
    downloader: &Downloader,
    home: &AndxHome,
    version: &str,
    mirror: Option<&str>,
    strict: bool,
    progress: &dyn Progress,
) -> Result<PathBuf> {
    let target = home.gradle(version);
    let binary = tool_in(&target, "gradle");
    if is_executable(&binary) {
        return Ok(binary);
    }

    home.ensure_layout()?;

    let mut last_error: Option<Error> = None;
    let mut mirror_failure: Option<(String, String)> = None;

    for checksum_url in candidates(mirror, &checksum_url(version), strict) {
        let checksum_text =
            match downloader.fetch_text(&checksum_url, std::time::Duration::from_secs(24 * 3600)) {
                Ok(text) => text,
                Err(err) => {
                    if is_mirror_url(mirror, &checksum_url) {
                        mirror_failure = Some((checksum_url.clone(), err.summary().to_string()));
                    }
                    last_error = Some(err);
                    continue;
                }
            };
        let checksum = parse_checksum(&checksum_text)?;

        for candidate in candidates(mirror, &distribution_url(version), strict) {
            let request = DownloadRequest::new(candidate.clone(), format!("Gradle {version}"))
                .with_checksum(checksum.clone());
            match downloader.fetch_with_progress(&request, progress) {
                Ok(archive_path) => {
                    if !is_mirror_url(mirror, &candidate)
                        && let Some((failed, reason)) = &mirror_failure
                    {
                        progress.note(&format!(
                            "mirror {failed} unusable ({reason}); using the official host"
                        ));
                    }
                    return install_from_archive(home, version, &archive_path);
                }
                Err(err) => {
                    if is_mirror_url(mirror, &candidate) {
                        mirror_failure = Some((candidate.clone(), err.summary().to_string()));
                    }
                    last_error = Some(err);
                }
            }
        }
    }

    Err(last_error.unwrap_or_else(|| {
        Error::network(format!("no download source available for Gradle {version}"))
            .hint("check [mirror] gradle in the global config")
    }))
}

/// Candidate URLs for a Gradle artifact, most specific first.
///
/// `[mirror] gradle` normally mirrors the official host, so andx swaps the host
/// and keeps `/distributions/<file>`. Public redistributors (Tencent, Huawei
/// Cloud, …) flatten the tree to `<base>/<file>` instead, so the flattened form
/// is offered as a second mirror candidate. Without it a 404 on the first form
/// falls silently through to the official host — exactly the host a mirror is
/// configured to avoid.
fn candidates(mirror: Option<&str>, official: &str, strict: bool) -> Vec<String> {
    let mut urls = crate::config::global::candidate_urls(mirror, official, strict);

    let Some(base) = mirror.map(str::trim).filter(|base| !base.is_empty()) else {
        return urls;
    };
    let Some(file) = official.rsplit('/').next().filter(|file| !file.is_empty()) else {
        return urls;
    };

    let flat = format!("{}/{}", base.trim_end_matches('/'), file);
    if !urls.iter().any(|url| url == &flat) {
        // The path-preserving form stays first; flattening is the fallback.
        urls.insert(1.min(urls.len()), flat);
    }
    urls
}

/// True when `url` points at the configured mirror rather than the official host.
fn is_mirror_url(mirror: Option<&str>, url: &str) -> bool {
    mirror
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .is_some_and(|base| url.starts_with(base.trim_end_matches('/')))
}

/// Parses a Gradle `.sha256` sidecar (`<hex>` or `<hex>  <file>`).
pub fn parse_checksum(text: &str) -> Result<Checksum> {
    let hex = text
        .split_whitespace()
        .next()
        .filter(|value| value.len() == 64 && value.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| {
            Error::network("the Gradle checksum file is malformed")
                .why(format!("unexpected contents: {}", text.trim()))
                .hint("retry; if it persists, the mirror may be broken")
        })?;
    Checksum::parse(hex)
}

/// Locates the verified archive for `version` in the download cache.
///
/// The cache is keyed by URL, so every source the downloader may have used is
/// checked. `None` means the archive was cleaned (or fetched by another andx);
/// callers treat that as "skip", never as an error.
pub fn cached_archive(
    home: &AndxHome,
    version: &str,
    mirror: Option<&str>,
    strict: bool,
) -> Option<PathBuf> {
    candidates(mirror, &distribution_url(version), strict)
        .into_iter()
        .map(|url| home.dlcache().join(url_key(&url)))
        .find(|path| path.is_file())
}

/// Installs a verified distribution archive into `ANDX_HOME/toolchains/gradle/<v>`.
pub fn install_from_archive(
    home: &AndxHome,
    version: &str,
    archive_path: &Path,
) -> Result<PathBuf> {
    let target = home.gradle(version);
    let binary = tool_in(&target, "gradle");
    if is_executable(&binary) {
        return Ok(binary);
    }

    home.ensure_layout()?;
    let staging = home
        .tmp()
        .join(format!("install-gradle-{version}-{}", std::process::id()));
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(|err| Error::io(&staging, err))?;
    }

    let result = (|| {
        archive::extract_zip(archive_path, &staging, archive::DEFAULT_SIZE_CAP)?;

        // The archive contains `gradle-<version>/`.
        let extracted = staging.join(format!("gradle-{version}"));
        let extracted = if extracted.is_dir() {
            extracted
        } else {
            single_directory(&staging)?
        };

        let candidate = tool_in(&extracted, "gradle");
        if !is_executable(&candidate) {
            return Err(Error::network(
                "the Gradle distribution contains no executable bin/gradle",
            )
            .why(format!("{} is missing", candidate.display()))
            .hint("report this as a bug"));
        }

        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
        }
        if !target.exists() {
            std::fs::rename(&extracted, &target).map_err(|err| Error::io(&target, err))?;
        }
        Ok(tool_in(&target, "gradle"))
    })();

    let _ = std::fs::remove_dir_all(&staging);
    result
}

fn single_directory(staging: &Path) -> Result<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(staging)
        .map_err(|err| Error::io(staging, err))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    match dirs.len() {
        1 => Ok(dirs.remove(0)),
        _ => Err(
            Error::network("the Gradle archive has an unexpected layout")
                .why(format!("found {} top-level directories", dirs.len()))
                .hint("report this as a bug"),
        ),
    }
}

/// Runs Gradle with `args` inside `project_dir`.
///
/// Output is inherited so the user sees Gradle's own progress; the exit status
/// is returned for the caller to map onto an andx exit code.
/// Extra JVM system properties for one Gradle invocation.
///
/// Java tools ignore `HTTP(S)_PROXY`, so a proxy has to arrive as `-D`. The
/// split matters: `visible` goes on the command line, while `secret` travels
/// through `GRADLE_OPTS` so a password never lands in argv, in `ps`, or in the
/// `command:` line printed when Gradle fails (`docs/networking.md` §4.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JvmProperties {
    pub visible: Vec<(String, String)>,
    pub secret: Vec<(String, String)>,
}

impl JvmProperties {
    /// The properties for an effective proxy; empty when connecting directly.
    pub fn from_proxy(proxy: &crate::net::ProxyConfig) -> Self {
        match proxy.for_java() {
            Some(java) => Self {
                visible: java.visible,
                secret: java.secret,
            },
            None => Self::default(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.visible.is_empty() && self.secret.is_empty()
    }

    /// `-Dkey=value` arguments, safe to show.
    pub fn args(&self) -> Vec<String> {
        self.visible
            .iter()
            .map(|(key, value)| format!("-D{key}={value}"))
            .collect()
    }

    /// `GRADLE_OPTS` carrying the secret properties.
    ///
    /// Appends to whatever the caller inherited: replacing it would silently drop
    /// the user's own JVM options.
    pub fn gradle_opts(&self, inherited: Option<&str>) -> Option<String> {
        if self.secret.is_empty() {
            return None;
        }
        let mut opts = inherited.unwrap_or_default().trim().to_string();
        for (key, value) in &self.secret {
            if !opts.is_empty() {
                opts.push(' ');
            }
            opts.push_str(&format!("-D{key}={value}"));
        }
        Some(opts)
    }
}

pub fn invoke(
    gradle_bin: &Path,
    project_dir: &Path,
    args: &[String],
    env: &[(String, String)],
    properties: &JvmProperties,
    offline: bool,
    stdout_to_stderr: bool,
) -> Result<std::process::ExitStatus> {
    let mut spec = CommandSpec::new(gradle_bin)
        .current_dir(project_dir)
        .args(args.iter().map(String::as_str));

    if offline {
        spec = spec.arg("--offline");
    }
    for (key, value) in env {
        spec = spec.env(key.clone(), value.clone());
    }

    // Proxy as JVM properties: Gradle reads system properties, not the env.
    let property_args = properties.args();
    if !property_args.is_empty() {
        spec = spec.args(property_args.iter().map(String::as_str));
    }
    if let Some(opts) = properties.gradle_opts(std::env::var("GRADLE_OPTS").ok().as_deref()) {
        spec = spec.env("GRADLE_OPTS", opts);
    }

    // `--json` keeps stdout for the document; Gradle's task log goes to stderr.
    let status = if stdout_to_stderr {
        crate::process::run_inherit_stdout_to_stderr(&spec)?
    } else {
        crate::process::run_inherit(&spec)?
    };
    if status.success() {
        Ok(status)
    } else {
        Err(Error::build(format!("Gradle failed ({status})"))
            .why(format!("command: {}", spec.display()))
            .hint("fix the reported Gradle error and retry"))
    }
}

/// Generates `gradlew`, `gradle/wrapper/` using the managed distribution.
pub fn generate_wrapper(
    gradle_bin: &Path,
    project_dir: &Path,
    version: &str,
    env: &[(String, String)],
    properties: &JvmProperties,
) -> Result<()> {
    let mut spec = CommandSpec::new(gradle_bin)
        .current_dir(project_dir)
        .arg("wrapper")
        .args(["--gradle-version", version, "--distribution-type", "bin"])
        // andx already downloaded this distribution and verified its sha256, so
        // Gradle's own URL validation is redundant — and it is fragile: it
        // re-resolves services.gradle.org (which redirects to GitHub) inside a
        // fresh JVM, which fails on networks where andx's downloader still
        // succeeds (measured in the cold container e2e).
        .arg("--no-validate-url");

    for (key, value) in env {
        spec = spec.env(key.clone(), value.clone());
    }
    let property_args = properties.args();
    if !property_args.is_empty() {
        spec = spec.args(property_args.iter().map(String::as_str));
    }
    if let Some(opts) = properties.gradle_opts(std::env::var("GRADLE_OPTS").ok().as_deref()) {
        spec = spec.env("GRADLE_OPTS", opts);
    }

    let output = run_capture(&spec)?;
    if !output.succeeded() {
        return Err(Error::build("failed to generate the Gradle wrapper")
            .why(tail(&output.combined(), 10))
            .hint("run again with --verbose to see the full Gradle output"));
    }

    let wrapper = project_dir.join("gradlew");
    if !wrapper.is_file() {
        return Err(Error::build("the Gradle wrapper was not created")
            .why(format!("{} does not exist", wrapper.display()))
            .hint("report this as a bug"));
    }

    crate::process::make_executable(&wrapper)?;
    Ok(())
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Progress reporter for distribution downloads.
pub fn progress(verbose: bool) -> PercentProgress {
    PercentProgress::new("Gradle", !verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_follow_the_official_layout() {
        assert_eq!(
            distribution_url("9.9.3"),
            "https://services.gradle.org/distributions/gradle-9.9.3-bin.zip"
        );
        assert_eq!(
            checksum_url("9.9.3"),
            "https://services.gradle.org/distributions/gradle-9.9.3-bin.zip.sha256"
        );
    }

    #[test]
    fn parses_bare_and_decorated_checksums() {
        let hex = "4f2135b741f272acc88c168a52202a0a63fceee0cd61ee753da79694cd2b1e4b";
        assert!(parse_checksum(hex).is_ok());
        assert!(parse_checksum(&format!("{hex}  gradle-9.9.3-bin.zip")).is_ok());
        assert!(parse_checksum(&format!("{hex}\n")).is_ok());
    }

    #[test]
    fn mirror_candidates_include_the_flattened_layout() {
        let official = distribution_url("9.9.3");
        let urls = candidates(Some("https://mirror.example.com/gradle"), &official, false);

        assert_eq!(
            urls,
            vec![
                // host swap, official path preserved (corporate mirrors)
                "https://mirror.example.com/gradle/distributions/gradle-9.9.3-bin.zip".to_string(),
                // flattened layout (Tencent, Huawei Cloud, …)
                "https://mirror.example.com/gradle/gradle-9.9.3-bin.zip".to_string(),
                official,
            ]
        );
    }

    #[test]
    fn strict_mirrors_never_fall_back_to_the_official_host() {
        let official = distribution_url("9.9.3");
        let urls = candidates(Some("https://mirror.example.com/gradle"), &official, true);

        assert_eq!(urls.len(), 2);
        assert!(
            urls.iter()
                .all(|url| url.starts_with("https://mirror.example.com"))
        );
    }

    #[test]
    fn plain_https_mirrors_get_one_rewritten_candidate() {
        // A base with no path component keeps the official path, and the
        // flattened form differs only by dropping `/distributions`.
        let official = distribution_url("9.9.3");
        let urls = candidates(Some("https://cache.example.com"), &official, false);
        assert_eq!(
            urls[0],
            "https://cache.example.com/distributions/gradle-9.9.3-bin.zip"
        );
        assert_eq!(urls[1], "https://cache.example.com/gradle-9.9.3-bin.zip");
        assert_eq!(urls[2], official);
    }

    #[test]
    fn without_a_mirror_only_the_official_host_is_used() {
        let official = distribution_url("9.9.3");
        assert_eq!(candidates(None, &official, false), vec![official]);
    }

    #[test]
    fn mirror_urls_are_recognised_for_fallback_reporting() {
        let mirror = Some("https://mirror.example.com/gradle");
        assert!(is_mirror_url(
            mirror,
            "https://mirror.example.com/gradle/gradle-9.9.3-bin.zip"
        ));
        assert!(!is_mirror_url(mirror, &distribution_url("9.9.3")));
        assert!(!is_mirror_url(None, "https://mirror.example.com/x"));
    }

    #[test]
    fn rejects_malformed_checksums() {
        assert!(parse_checksum("").is_err());
        assert!(parse_checksum("too-short").is_err());
        assert!(parse_checksum(&"z".repeat(64)).is_err());
    }

    #[test]
    fn installs_the_distribution_and_finds_the_binary() {
        if cfg!(windows) {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        let archive_path = dir.path().join("gradle-9.9.3-bin.zip");
        let script = "#!/bin/sh\necho 'Gradle 9.9.3'\n";
        let file = std::fs::File::create(&archive_path).expect("create");
        let mut writer = zip::ZipWriter::new(file);
        let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
        writer
            .start_file("gradle-9.9.3/bin/gradle", options)
            .expect("start");
        std::io::Write::write_all(&mut writer, script.as_bytes()).expect("write");
        writer.finish().expect("finish");

        let binary = install_from_archive(&home, "9.9.3", &archive_path).expect("install");
        assert_eq!(binary, home.gradle("9.9.3").join("bin").join("gradle"));
        assert!(is_executable(&binary), "bin/gradle must be executable");
    }

    #[test]
    fn rejects_an_archive_without_a_gradle_binary() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        let archive_path = dir.path().join("gradle-bad-bin.zip");
        let file = std::fs::File::create(&archive_path).expect("create");
        let mut writer = zip::ZipWriter::new(file);
        let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
        writer
            .start_file("gradle-bad/README.txt", options)
            .expect("start");
        std::io::Write::write_all(&mut writer, b"nothing here").expect("write");
        writer.finish().expect("finish");

        let err = install_from_archive(&home, "bad", &archive_path).unwrap_err();
        assert!(
            err.summary().contains("no executable bin/gradle"),
            "got: {err}"
        );
        assert!(!home.gradle("bad").exists());
    }

    #[test]
    fn proxy_properties_are_split_between_argv_and_gradle_opts() {
        let config = crate::net::ProxyConfig {
            https: Some("http://user:pw@proxy.corp:3128".into()),
            ..crate::net::ProxyConfig::default()
        };
        let props = JvmProperties::from_proxy(&config);

        assert!(
            props
                .args()
                .iter()
                .any(|a| a == "-Dhttps.proxyHost=proxy.corp")
        );
        assert!(props.args().iter().any(|a| a == "-Dhttps.proxyPort=3128"));
        assert!(
            !props.args().iter().any(|a| a.contains("pw")),
            "the password must not reach argv: {:?}",
            props.args()
        );

        // The secret half is appended to whatever the caller inherited.
        let opts = props.gradle_opts(Some("-Xmx1g")).expect("credentials");
        assert!(
            opts.starts_with("-Xmx1g "),
            "inherited options survive: {opts}"
        );
        assert!(opts.contains("-Dhttps.proxyPassword=pw"), "{opts}");
    }

    #[test]
    fn without_a_proxy_gradle_gets_nothing() {
        let props = JvmProperties::from_proxy(&crate::net::ProxyConfig::default());
        assert!(props.is_empty());
        assert!(props.args().is_empty());
        assert_eq!(props.gradle_opts(None), None);
    }
}
