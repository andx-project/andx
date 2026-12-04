//! Pre-seeding the Gradle wrapper's distribution cache.
//!
//! `andx build` runs the andx-managed Gradle, but the generated project ships a
//! standard `./gradlew` pointing at `services.gradle.org`. Left alone the
//! wrapper downloads the very archive andx already fetched and verified, which
//! on a slow or offline network means the project builds through andx but not
//! through Gradle alone — exactly the promise of principle 5.
//!
//! Gradle's wrapper looks for an unpacked distribution under
//! `<GRADLE_USER_HOME>/wrapper/dists/<distName>/<hash>/`, where `distName` is
//! the archive file name without `.zip` and `hash` is the MD5 of the
//! distribution URL rendered in base 36 (`PathAssembler`). When the archive is
//! already sitting there, the wrapper unpacks it locally and never opens a
//! connection; only the `.ok` marker is missing, and Gradle writes that itself.
//!
//! Verified against Gradle 9.9.3: a wrapper whose `distributionUrl` pointed at
//! `https://127.0.0.1:9/…` still ran `./gradlew --version` successfully once the
//! archive was placed at the path computed here.
//!
//! andx deliberately places the archive only; unpacking, the `.ok` marker and
//! the lock file stay Gradle's business, so a partial andx write can never look
//! like a finished installation.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};

use crate::error::{Error, Result};

/// Where the wrapper keeps its distributions, relative to `GRADLE_USER_HOME`.
///
/// `andx init` generates both `distributionPath` and `zipStorePath` as this
/// value, so the extracted distribution and the archive share one directory.
pub const DISTS_SUBDIR: &str = "wrapper/dists";

/// Environment variable Gradle itself honours for its user home.
pub const ENV_GRADLE_USER_HOME: &str = "GRADLE_USER_HOME";

/// Result of [`seed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The wrapper already has this distribution (archive or marker present).
    AlreadySeeded,
    /// The archive was hard-linked into place — no bytes were copied.
    Linked(PathBuf),
    /// The archive was copied because the two paths are on different devices.
    Copied(PathBuf),
}

impl Outcome {
    /// True when this call put anything on disk.
    pub fn seeded(&self) -> bool {
        !matches!(self, Self::AlreadySeeded)
    }

    /// Path of the archive the wrapper will use.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::AlreadySeeded => None,
            Self::Linked(path) | Self::Copied(path) => Some(path),
        }
    }
}

/// Places `archive` where the wrapper for `distribution_url` expects it.
///
/// Idempotent: a wrapper that already has the archive, or the `.ok` marker
/// Gradle writes after unpacking, is left untouched.
pub fn seed(user_gradle_home: &Path, distribution_url: &str, archive: &Path) -> Result<Outcome> {
    let dir = dist_dir(user_gradle_home, distribution_url).ok_or_else(|| {
        Error::internal(format!(
            "`{distribution_url}` is not a Gradle distribution URL"
        ))
        .why("the wrapper names its cache directory after the archive file")
    })?;

    let file = archive_name(distribution_url).expect("checked by dist_dir");
    let target = dir.join(file);
    let marker = dir.join(format!("{file}.ok"));

    if marker.is_file() || target.is_file() {
        return Ok(Outcome::AlreadySeeded);
    }

    std::fs::create_dir_all(&dir).map_err(|err| Error::io(&dir, err))?;

    // Both paths normally live under the user's home, so the archive can be
    // shared instead of duplicated (up to ~200 MB per distribution).
    match std::fs::hard_link(archive, &target) {
        Ok(()) => Ok(Outcome::Linked(target)),
        Err(_) => {
            copy_atomically(archive, &target)?;
            Ok(Outcome::Copied(target))
        }
    }
}

/// Copies `from` to `to` via a sibling temp file so `to` is never partial.
fn copy_atomically(from: &Path, to: &Path) -> Result<()> {
    let staging = to.with_extension("seed");
    let result = std::fs::copy(from, &staging)
        .and_then(|_| std::fs::rename(&staging, to))
        .map(|_| ());
    if result.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    result.map_err(|err| Error::io(to, err))
}

/// `<GRADLE_USER_HOME>/wrapper/dists/<distName>/<hash>/`.
pub fn dist_dir(user_gradle_home: &Path, distribution_url: &str) -> Option<PathBuf> {
    let name = archive_name(distribution_url)?;
    let dist = name.strip_suffix(".zip")?;
    if dist.is_empty() {
        return None;
    }

    Some(
        user_gradle_home
            .join(DISTS_SUBDIR)
            .join(dist)
            .join(url_hash(distribution_url)),
    )
}

/// Last path segment of the URL, e.g. `gradle-9.9.3-bin.zip`.
fn archive_name(distribution_url: &str) -> Option<&str> {
    distribution_url
        .rsplit('/')
        .next()
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

/// Gradle's cache directory name for a distribution URL: MD5 in base 36.
pub fn url_hash(distribution_url: &str) -> String {
    let digest = Md5::digest(distribution_url.as_bytes());
    let mut value = u128::from_be_bytes(digest.into());
    if value == 0 {
        return "0".to_string();
    }

    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::with_capacity(25);
    while value > 0 {
        out.push(DIGITS[(value % 36) as usize]);
        value /= 36;
    }
    out.reverse();
    String::from_utf8(out).expect("base-36 digits are ASCII")
}

/// Where a resolved Gradle user home came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GradleHomeSource {
    /// `GRADLE_USER_HOME` in the environment — also what `./gradlew` reads.
    Environment,
    /// `[gradle] user_home` in the global config.
    Config,
    /// The platform default, `~/.gradle`.
    Default,
}

impl GradleHomeSource {
    /// Short label for `andx info`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Environment => "GRADLE_USER_HOME",
            Self::Config => "[gradle] user_home",
            Self::Default => "default",
        }
    }
}

/// A Gradle user home together with the rule that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GradleHome {
    pub path: PathBuf,
    pub source: GradleHomeSource,
}

/// The Gradle user home for this invocation.
///
/// The environment wins, then `[gradle] user_home` from the global config, then
/// the platform default. Ordering the environment first keeps one invariant: a
/// shell's `./gradlew` and `andx build` agree whenever `GRADLE_USER_HOME` is
/// set, because both read the same variable (`docs/cache.md` §7).
pub fn user_gradle_home(configured: Option<&Path>) -> Result<GradleHome> {
    let from_env = std::env::var_os(ENV_GRADLE_USER_HOME);
    let home_dir = directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf());
    resolve_user_gradle_home(from_env, configured, home_dir.as_deref()).ok_or_else(|| {
        Error::environment("cannot determine the Gradle user home directory")
            .why("GRADLE_USER_HOME is unset, no [gradle] user_home is configured, and the platform home directory is unavailable")
            .hint("export GRADLE_USER_HOME=/some/writable/directory")
    })
}

/// Pure resolution helper, separated for testability.
pub fn resolve_user_gradle_home(
    from_env: Option<OsString>,
    configured: Option<&Path>,
    home_dir: Option<&Path>,
) -> Option<GradleHome> {
    if let Some(value) = from_env {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() {
            return Some(GradleHome {
                path,
                source: GradleHomeSource::Environment,
            });
        }
    }
    if let Some(path) = configured.filter(|path| !path.as_os_str().is_empty()) {
        return Some(GradleHome {
            path: path.to_path_buf(),
            source: GradleHomeSource::Config,
        });
    }
    home_dir.map(|home| GradleHome {
        path: home.join(".gradle"),
        source: GradleHomeSource::Default,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://services.gradle.org/distributions/gradle-9.9.3-bin.zip";

    fn archive(dir: &Path) -> PathBuf {
        let path = dir.join("gradle-9.9.3-bin.zip");
        std::fs::write(&path, b"pk\x03\x04 pretend archive").expect("archive");
        path
    }

    #[test]
    fn hashes_match_a_real_gradle_cache_directory() {
        // Observed in `~/.gradle/wrapper/dists/gradle-8.9-bin/` on a machine
        // where Gradle 8.9's wrapper had run; the algorithm must not drift or
        // andx would seed a directory the wrapper never looks at.
        assert_eq!(
            url_hash("https://services.gradle.org/distributions/gradle-8.9-bin.zip"),
            "90cnw93cvbtalezasaz0blq0a"
        );
        // 128 bits of MD5 fit in at most 25 base-36 digits, and Gradle uses no
        // padding, so the length varies with the value.
        let hash = url_hash(URL);
        assert!(
            (24..=25).contains(&hash.len()) && hash.chars().all(|c| c.is_ascii_alphanumeric()),
            "unexpected hash shape: {hash}"
        );
    }

    #[test]
    fn dist_dir_follows_the_wrapper_layout() {
        let dir = dist_dir(Path::new("/home/user/.gradle"), URL).expect("dir");
        assert_eq!(
            dir,
            Path::new("/home/user/.gradle/wrapper/dists/gradle-9.9.3-bin").join(url_hash(URL))
        );
    }

    #[test]
    fn only_zip_urls_have_a_dist_directory() {
        assert!(dist_dir(Path::new("/g"), "https://x/gradle-9.9.3-bin").is_none());
        assert!(dist_dir(Path::new("/g"), "https://x/").is_none());
        assert!(dist_dir(Path::new("/g"), "https://x/.zip").is_none());
    }

    #[test]
    fn seeding_places_the_archive_under_the_hash_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = archive(dir.path());
        let home = dir.path().join("gradle-home");

        let outcome = seed(&home, URL, &source).expect("seed");
        assert!(outcome.seeded());

        let target = dist_dir(&home, URL)
            .expect("dir")
            .join("gradle-9.9.3-bin.zip");
        assert_eq!(outcome.path(), Some(target.as_path()));
        assert_eq!(
            std::fs::read(&target).expect("read"),
            std::fs::read(&source).expect("read source")
        );
    }

    #[cfg(unix)]
    #[test]
    fn seeding_shares_the_bytes_instead_of_copying_them() {
        use std::os::unix::fs::MetadataExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let source = archive(dir.path());
        let home = dir.path().join("gradle-home");

        let outcome = seed(&home, URL, &source).expect("seed");
        assert!(matches!(outcome, Outcome::Linked(_)), "got {outcome:?}");

        let target = outcome.path().expect("path");
        let (a, b) = (
            std::fs::metadata(&source).expect("source"),
            std::fs::metadata(target).expect("target"),
        );
        assert_eq!(a.ino(), b.ino(), "a hard link shares the inode");
        assert!(a.nlink() >= 2);
    }

    #[test]
    fn seeding_twice_is_a_no_op() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = archive(dir.path());
        let home = dir.path().join("gradle-home");

        assert!(seed(&home, URL, &source).expect("first").seeded());
        assert_eq!(
            seed(&home, URL, &source).expect("second"),
            Outcome::AlreadySeeded
        );
    }

    #[test]
    fn a_finished_install_is_never_rewritten() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = archive(dir.path());
        let home = dir.path().join("gradle-home");

        // Gradle marks a complete distribution with `<archive>.ok`.
        let target_dir = dist_dir(&home, URL).expect("dir");
        std::fs::create_dir_all(&target_dir).expect("dir");
        std::fs::write(target_dir.join("gradle-9.9.3-bin.zip.ok"), b"").expect("marker");

        assert_eq!(
            seed(&home, URL, &source).expect("seed"),
            Outcome::AlreadySeeded
        );
        assert!(!target_dir.join("gradle-9.9.3-bin.zip").exists());
    }

    #[test]
    fn the_environment_wins_over_the_home_directory() {
        let resolved = resolve_user_gradle_home(
            Some(OsString::from("/ci/gradle")),
            None,
            Some(Path::new("/home/user")),
        );
        assert_eq!(resolved.map(|h| h.path), Some(PathBuf::from("/ci/gradle")));
    }

    #[test]
    fn the_environment_wins_over_the_configured_home() {
        // A shell that exports GRADLE_USER_HOME must also govern andx, or
        // `andx build` and `./gradlew` would use different caches.
        let resolved = resolve_user_gradle_home(
            Some(OsString::from("/shell/gradle")),
            Some(Path::new("/configured/gradle")),
            Some(Path::new("/home/user")),
        );
        assert_eq!(
            resolved.map(|h| h.path),
            Some(PathBuf::from("/shell/gradle"))
        );
    }

    #[test]
    fn the_configured_home_covers_an_unset_environment() {
        let resolved = resolve_user_gradle_home(
            None,
            Some(Path::new("/configured/gradle")),
            Some(Path::new("/home/user")),
        );
        assert_eq!(
            resolved.map(|h| h.path),
            Some(PathBuf::from("/configured/gradle"))
        );
    }

    #[test]
    fn an_empty_environment_variable_falls_back_to_the_default() {
        let resolved =
            resolve_user_gradle_home(Some(OsString::new()), None, Some(Path::new("/home/user")));
        assert_eq!(
            resolved.map(|h| (h.path, h.source)),
            Some((
                PathBuf::from("/home/user/.gradle"),
                GradleHomeSource::Default
            ))
        );
    }

    #[test]
    fn without_a_home_directory_there_is_nothing_to_resolve() {
        assert_eq!(resolve_user_gradle_home(None, None, None), None);
    }
}
