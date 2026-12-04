//! JDK installation from Adoptium Temurin.
//!
//! Metadata and checksums come from the Adoptium v3 API; the artifact is
//! downloaded through the shared [`Downloader`] and installed with the atomic
//! protocol from `docs/cache.md` §5.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::archive;
use crate::cache::AndxHome;
use crate::error::{Error, Result};
use crate::jdk::{JdkInstallation, JdkSource, parse_java_version, probe};
use crate::net::{Checksum, DownloadRequest, Downloader, Progress};
use crate::process::{CommandSpec, is_executable, run_capture, tool_in};

/// Base URL of the Adoptium API (overridable by the `jdk` mirror).
pub const ADOPTIUM_API: &str = "https://api.adoptium.net";

/// Adoptium asset metadata (only the fields andx needs).
#[derive(Debug, Deserialize)]
struct Asset {
    binary: Binary,
}

#[derive(Debug, Deserialize)]
struct Binary {
    package: PackageInfo,
}

#[derive(Debug, Deserialize)]
struct PackageInfo {
    link: String,
    checksum: String,
    name: String,
}

/// Returns the Adoptium `os`/`architecture` parameters for this host.
pub fn platform_params() -> Result<(&'static str, &'static str)> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "mac",
        "windows" => "windows",
        other => {
            return Err(
                Error::environment(format!("JDK download is unsupported on {other}"))
                    .why("only linux, macOS and Windows are mapped")
                    .hint("install a JDK manually and set JAVA_HOME"),
            );
        }
    };

    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "aarch64",
        other => {
            return Err(
                Error::environment(format!("JDK download is unsupported on {other}"))
                    .why("Adoptium exposes x64 and aarch64 only")
                    .hint("install a JDK manually and set JAVA_HOME"),
            );
        }
    };

    Ok((os, arch))
}

/// Metadata endpoint for a feature version.
pub fn metadata_url(base: &str, version: u32) -> Result<String> {
    let (os, arch) = platform_params()?;
    Ok(format!(
        "{base}/v3/assets/latest/{version}/hotspot?os={os}&architecture={arch}&image_type=jdk"
    ))
}

/// Parses the Adoptium JSON into `(url, checksum, file_name)`.
///
/// The `v3/assets/latest/{v}/ga` form documented in earlier drafts returns 404;
/// the verified endpoint is `.../latest/{v}/hotspot?...` (see toolchain.md §1).
pub fn parse_asset(json: &str) -> Result<(String, Checksum, String)> {
    let assets: Vec<Asset> = serde_json::from_str(json).map_err(|err| {
        Error::network("cannot read the Adoptium metadata")
            .why(err.to_string())
            .hint("the mirror may return a different document")
            .caused_by(err)
    })?;

    let asset = assets.into_iter().next().ok_or_else(|| {
        Error::network("Adoptium has no build for the requested JDK version")
            .why("the metadata array was empty")
            .hint("andx jdk list")
    })?;

    let checksum = Checksum::parse(&asset.binary.package.checksum)?;
    Ok((
        asset.binary.package.link,
        checksum,
        asset.binary.package.name,
    ))
}

/// Downloads and installs a JDK, returning the installed JDK.
///
/// With `[mirror] jdk` configured the mirror is tried first; unless
/// `strict_mirror` is set the official host is used as a fallback
/// (`networking.md` §7). The published sha256 is enforced on either path, so a
/// mirror cannot serve different bytes undetected.
pub fn install(
    downloader: &Downloader,
    home: &AndxHome,
    version: u32,
    mirror: Option<&str>,
    strict: bool,
    progress: &dyn Progress,
) -> Result<JdkInstallation> {
    let official_metadata = metadata_url(ADOPTIUM_API, version)?;
    let mut last_error: Option<Error> = None;

    for metadata_url in crate::config::global::candidate_urls(mirror, &official_metadata, strict) {
        let metadata =
            match downloader.fetch_text(&metadata_url, std::time::Duration::from_secs(6 * 3600)) {
                Ok(text) => text,
                Err(err) => {
                    last_error = Some(err);
                    continue;
                }
            };

        let (link, checksum, name) = parse_asset(&metadata)?;

        for candidate in crate::config::global::candidate_urls(mirror, &link, strict) {
            let request = DownloadRequest::new(candidate, format!("JDK {version} ({name})"))
                .with_checksum(checksum.clone());
            match downloader.fetch_with_progress(&request, progress) {
                Ok(archive_path) => return install_from_archive(home, version, &archive_path),
                Err(err) => last_error = Some(err),
            }
        }
    }

    Err(last_error.unwrap_or_else(|| {
        Error::network(format!("no download source available for JDK {version}"))
            .hint("check [mirror] jdk in the global config")
    }))
}

/// Installs an already-verified JDK archive into `ANDX_HOME/toolchains/jdk/<v>`.
pub fn install_from_archive(
    home: &AndxHome,
    version: u32,
    archive_path: &Path,
) -> Result<JdkInstallation> {
    let target = home.jdk(&version.to_string());
    if is_executable(&tool_in(&target, "java")) {
        return probe(&target, JdkSource::AndxManaged).ok_or_else(|| {
            Error::environment(format!("JDK {version} is installed but unusable"))
                .why(format!(
                    "{} does not run",
                    tool_in(&target, "java").display()
                ))
                .hint(format!("remove {} and retry", target.display()))
        });
    }

    home.ensure_layout()?;
    let staging = home
        .tmp()
        .join(format!("install-jdk-{version}-{}", std::process::id()));
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(|err| Error::io(&staging, err))?;
    }

    let result = (|| {
        archive::extract_auto(archive_path, &staging, archive::DEFAULT_SIZE_CAP)?;

        // Archives contain exactly one top-level JDK directory.
        let extracted = single_directory(&staging)?;
        validate_jdk(&extracted, version)?;

        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
        }
        if target.exists() {
            return Ok(target.clone());
        }
        std::fs::rename(&extracted, &target).map_err(|err| Error::io(&target, err))?;
        Ok::<PathBuf, Error>(target.clone())
    })();

    let _ = std::fs::remove_dir_all(&staging);
    let target = result?;

    probe(&target, JdkSource::AndxManaged).ok_or_else(|| {
        Error::environment(format!(
            "JDK {version} was installed but cannot be executed"
        ))
        .why(format!(
            "{} does not run",
            tool_in(&target, "java").display()
        ))
        .hint("run andx doctor")
    })
}

/// Returns the single sub-directory inside a freshly extracted staging dir.
fn single_directory(staging: &Path) -> Result<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(staging)
        .map_err(|err| Error::io(staging, err))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();

    match dirs.len() {
        1 => Ok(dirs.remove(0)),
        0 => Err(Error::network("the JDK archive has an unexpected layout")
            .why("it contains no top-level directory")
            .hint("report this as a bug")),
        _ => Err(Error::network("the JDK archive has an unexpected layout")
            .why(format!("it contains {} top-level directories", dirs.len()))
            .hint("report this as a bug")),
    }
}

/// Verifies the extracted JDK actually runs and reports the expected major.
fn validate_jdk(home: &Path, version: u32) -> Result<()> {
    let java = tool_in(home, "java");
    if !is_executable(&java) {
        return Err(
            Error::network("the JDK archive contains no executable bin/java")
                .why(format!("{} is missing or not executable", java.display()))
                .hint("report this as a bug"),
        );
    }

    let output = run_capture(&CommandSpec::new(&java).arg("-version"))?;
    let (major, full) = parse_java_version(&output.combined()).ok_or_else(|| {
        Error::network("the installed JDK does not report a version")
            .why(output.combined().trim().to_string())
            .hint("report this as a bug")
    })?;

    if major != version {
        return Err(Error::environment(format!(
            "downloaded JDK reports version {full}, expected {version}"
        ))
        .why("the mirror may serve a different release than its metadata claims")
        .hint("unset the [mirror] jdk override and retry"));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::global::candidate_urls;

    const SAMPLE: &str = r#"[
      {
        "binary": {
          "package": {
            "checksum": "bb8a93f9ae6e7a693b2b721e85dbeff26ae1a77447985a8d7afcdd9c7cf6222e",
            "link": "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_x64_linux_hotspot_21.0.13.1_2.tar.gz",
            "name": "OpenJDK21U-jdk_x64_linux_hotspot_21.0.13.1_2.tar.gz"
          },
          "architecture": "x64",
          "image_type": "jdk",
          "os": "linux"
        },
        "release_name": "jdk-21.0.13.1+2",
        "vendor": "eclipse"
      }
    ]"#;

    #[test]
    fn parses_the_real_asset_shape() {
        let (link, checksum, name) = parse_asset(SAMPLE).expect("parse");
        assert!(link.starts_with("https://github.com/adoptium/"));
        assert!(matches!(checksum, Checksum::Sha256(_)));
        assert_eq!(name, "OpenJDK21U-jdk_x64_linux_hotspot_21.0.13.1_2.tar.gz");
    }

    #[test]
    fn empty_asset_list_is_reported() {
        let err = parse_asset("[]").unwrap_err();
        assert!(err.summary().contains("no build"));
    }

    #[test]
    fn invalid_json_is_a_network_error() {
        let err = parse_asset("not json").unwrap_err();
        assert_eq!(err.kind(), crate::error::ErrorKind::Network);
    }

    #[test]
    fn bad_checksum_is_rejected() {
        let json = SAMPLE.replace(
            "bb8a93f9ae6e7a693b2b721e85dbeff26ae1a77447985a8d7afcdd9c7cf6222e",
            "nope",
        );
        assert!(parse_asset(&json).is_err());
    }

    #[test]
    fn metadata_url_matches_the_verified_endpoint() {
        let url = metadata_url(ADOPTIUM_API, 21).expect("url");
        assert!(url.contains("/v3/assets/latest/21/hotspot"), "got {url}");
        assert!(url.contains("image_type=jdk"), "got {url}");
    }

    #[test]
    fn mirror_candidates_keep_the_path_and_fall_back() {
        // networking.md §7: replace the host/prefix, preserve the path so the
        // published checksum still applies.
        let official = "https://github.com/release/x/y.zip";
        let urls = candidate_urls(Some("https://mirror.example.com/adoptium"), official, false);
        assert_eq!(
            urls[0],
            "https://mirror.example.com/adoptium/release/x/y.zip"
        );
        assert_eq!(urls[1], official);

        let strict = candidate_urls(Some("https://mirror.example.com/adoptium"), official, true);
        assert_eq!(strict.len(), 1);
        assert!(strict[0].starts_with("https://mirror.example.com"));
    }

    #[test]
    fn install_from_archive_places_a_valid_jdk() {
        if cfg!(windows) {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        // Build a fake JDK tarball whose bin/java reports 21.
        //
        // The name is the production shape on purpose: `Downloader::fetch`
        // returns `cache/dlcache/<hash>` with no extension, and dispatching on
        // that name rejected every JDK that had to be downloaded
        // (`unsupported archive format: fa348fb24ac7b275`).
        let archive_path = home.dlcache().join("fa348fb24ac7b275");
        let script = "#!/bin/sh\necho 'openjdk version \"21.0.9\"' 1>&2\nexit 0\n";
        let file = std::fs::File::create(&archive_path).expect("create");
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(script.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "jdk-21.0.9/bin/java", script.as_bytes())
            .expect("append");
        let encoder = builder.into_inner().expect("inner");
        encoder.finish().expect("finish");

        let installed = install_from_archive(&home, 21, &archive_path).expect("install");
        assert_eq!(installed.major, 21);
        assert_eq!(installed.source, JdkSource::AndxManaged);
        assert!(is_executable(&installed.java()));
        assert_eq!(installed.home, home.jdk("21"));
    }

    #[test]
    fn install_from_archive_rejects_a_version_mismatch() {
        if cfg!(windows) {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        let archive_path = dir.path().join("jdk.tar.gz");
        let script = "#!/bin/sh\necho 'openjdk version \"17.0.9\"' 1>&2\nexit 0\n";
        let file = std::fs::File::create(&archive_path).expect("create");
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(script.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "jdk-17.0.9/bin/java", script.as_bytes())
            .expect("append");
        let encoder = builder.into_inner().expect("inner");
        encoder.finish().expect("finish");

        let err = install_from_archive(&home, 21, &archive_path).unwrap_err();
        assert!(err.summary().contains("expected 21"), "got: {err}");
        assert!(!home.jdk("21").exists(), "failed installs must not appear");
    }
}
