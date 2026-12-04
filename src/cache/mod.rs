//! `~/.andx` layout, path derivation and cross-process locking.
//!
//! Everything andx installs lives under a single root so no environment
//! variable (`JAVA_HOME`, `ANDROID_HOME`, …) ever needs to be set by the user.
//! The root is overridable with `ANDX_HOME`, which tests rely on for hermetic
//! environments. See `docs/cache.md` §2–§6.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use fs2::FileExt;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

/// Environment variable overriding the andx root.
pub const ENV_HOME: &str = "ANDX_HOME";

/// Default root directory name under the user's home.
const DEFAULT_DIR_NAME: &str = ".andx";

/// Resolved andx root plus every path derived from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndxHome {
    root: PathBuf,
}

impl AndxHome {
    /// Resolves the root from `ANDX_HOME`, falling back to `~/.andx`.
    pub fn resolve() -> Result<Self> {
        let from_env = std::env::var_os(ENV_HOME);
        Self::resolve_from(from_env)
    }

    /// Pure resolution helper, separated for testability.
    pub fn resolve_from(andx_home: Option<std::ffi::OsString>) -> Result<Self> {
        if let Some(value) = andx_home {
            let path = PathBuf::from(value);
            if path.as_os_str().is_empty() {
                return Err(Error::config(format!("{ENV_HOME} is empty"))
                    .why("an empty root cannot hold the toolchain")
                    .hint("unset ANDX_HOME to use ~/.andx"));
            }
            return Ok(Self { root: path });
        }

        let dirs = directories::BaseDirs::new().ok_or_else(|| {
            Error::environment("cannot determine the user home directory")
                .why("neither ANDX_HOME nor a platform home directory is available")
                .hint(format!("set {ENV_HOME} to a writable directory"))
        })?;

        Ok(Self {
            root: dirs.home_dir().join(DEFAULT_DIR_NAME),
        })
    }

    /// Uses an explicit root (tests, `--home` overrides).
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `toolchains/` — version-isolated installations.
    pub fn toolchains(&self) -> PathBuf {
        self.root.join("toolchains")
    }

    /// `toolchains/jdk/<version>/`
    pub fn jdk(&self, version: &str) -> PathBuf {
        self.toolchains().join("jdk").join(version)
    }

    /// `toolchains/gradle/<version>/`
    pub fn gradle(&self, version: &str) -> PathBuf {
        self.toolchains().join("gradle").join(version)
    }

    /// Older releases used `<root>/gradle` as Gradle's own user home.
    ///
    /// Gradle now shares the user's `~/.gradle` (`docs/cache.md` §7), so this
    /// directory is unused and `cache clean` reclaims it. It is never the
    /// effective Gradle home unless someone configures it that way.
    pub fn legacy_gradle_home(&self) -> PathBuf {
        self.root.join("gradle")
    }

    /// `toolchains/android-sdk/` — the SDK root passed as `ANDROID_HOME`.
    pub fn android_sdk(&self) -> PathBuf {
        self.toolchains().join("android-sdk")
    }

    /// `downloads/` — in-flight transfers (`.part` files).
    pub fn downloads(&self) -> PathBuf {
        self.root.join("downloads")
    }

    /// `cache/` — pure cache, safe to delete at any time.
    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }

    /// `cache/metadata/` — repository XML/JSON with a TTL.
    pub fn metadata(&self) -> PathBuf {
        self.cache().join("metadata")
    }

    /// `cache/dlcache/` — verified archives.
    pub fn dlcache(&self) -> PathBuf {
        self.cache().join("dlcache")
    }

    /// `state/` — user state that must not be deleted casually.
    pub fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    /// `state/config.toml` — global configuration (mirrors, proxy, offline).
    pub fn global_config(&self) -> PathBuf {
        self.state().join("config.toml")
    }

    /// `state/licenses-accepted.json`
    pub fn licenses_accepted(&self) -> PathBuf {
        self.state().join("licenses-accepted.json")
    }

    /// `state/last-error.log`
    pub fn last_error_log(&self) -> PathBuf {
        self.state().join("last-error.log")
    }

    /// `tmp/` — staging area for atomic installs.
    pub fn tmp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// Directory holding lock files.
    pub fn locks(&self) -> PathBuf {
        self.tmp().join("locks")
    }

    /// Creates the full directory layout (idempotent).
    pub fn ensure_layout(&self) -> Result<()> {
        for dir in [
            self.toolchains(),
            self.downloads(),
            self.metadata(),
            self.dlcache(),
            self.state(),
            self.tmp(),
            self.locks(),
        ] {
            std::fs::create_dir_all(&dir).map_err(|err| Error::io(&dir, err))?;
        }
        Ok(())
    }

    /// Removes leftovers from interrupted installs inside `tmp/`.
    ///
    /// Returns the number of entries removed. Lock files are preserved.
    pub fn clean_staging(&self) -> Result<usize> {
        let tmp = self.tmp();
        if !tmp.exists() {
            return Ok(0);
        }

        let locks = self.locks();
        let mut removed = 0;
        let entries = std::fs::read_dir(&tmp).map_err(|err| Error::io(&tmp, err))?;
        for entry in entries {
            let entry = entry.map_err(|err| Error::io(&tmp, err))?;
            let path = entry.path();
            if path == locks {
                continue;
            }
            let result = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            if result.is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Clears everything that can be rebuilt: downloads, metadata, cached
    /// archives and staging leftovers.
    ///
    /// Toolchains and user state are never touched (`docs/cache.md` §3). The
    /// layout shells survive, and so do lock files, so two processes cannot both
    /// start an install mid-clean.
    ///
    /// `gradle_user_home` is the home Gradle actually uses; the legacy
    /// `<root>/gradle` directory is only removed when it is something else.
    pub fn clean_caches(&self, gradle_user_home: &Path) -> Result<Cleaned> {
        let mut cleaned = Cleaned::default();
        let locks = self.locks();

        // `tmp/` holds in-flight staging; the lock files inside it must stay.
        clear_children(&self.tmp(), Some(&locks), &mut cleaned)?;

        for dir in [self.downloads(), self.metadata(), self.dlcache()] {
            clear_children(&dir, None, &mut cleaned)?;
        }

        // Anything else that ended up under `cache/` is ours to drop too.
        for entry in std::fs::read_dir(self.cache())
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_else(|_| vec![])
        {
            if entry == self.metadata() || entry == self.dlcache() {
                continue;
            }
            remove_entry(&entry, &mut cleaned)?;
        }

        // Gradle's user home used to live inside the andx root. That data is
        // pure cache (Gradle rebuilds it), so it belongs to this command — but
        // never delete it while it is the home Gradle is actually using.
        let legacy = self.legacy_gradle_home();
        if legacy.is_dir() && legacy != gradle_user_home {
            let bytes = path_size(&legacy);
            std::fs::remove_dir_all(&legacy).map_err(|err| Error::io(&legacy, err))?;
            cleaned.bytes += bytes;
            cleaned.legacy_gradle_home = true;
        }

        // `ensure_layout` expects these to exist, so recreate the empty shells.
        self.ensure_layout()?;
        Ok(cleaned)
    }

    /// Lock files currently held by another process.
    ///
    /// Used by destructive commands: deleting a `.part` file another andx is
    /// writing, or a toolchain it is installing, corrupts that install.
    pub fn active_locks(&self) -> Result<Vec<PathBuf>> {
        let dir = self.locks();
        if !dir.exists() {
            return Ok(Vec::new());
        }

        let mut active = Vec::new();
        let entries = std::fs::read_dir(&dir).map_err(|err| Error::io(&dir, err))?;
        for entry in entries {
            let entry = entry.map_err(|err| Error::io(&dir, err))?;
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "lock") {
                continue;
            }
            let file = match OpenOptions::new().read(true).write(true).open(&path) {
                Ok(file) => file,
                Err(_) => continue,
            };
            // Held elsewhere → the lock cannot be taken; otherwise release it.
            if file.try_lock_exclusive().is_err() {
                active.push(path);
            } else {
                let _ = fs2::FileExt::unlock(&file);
            }
        }

        Ok(active)
    }
}

/// Removes every child of `dir`, keeping the directory itself.
fn clear_children(dir: &Path, skip: Option<&Path>, cleaned: &mut Cleaned) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }

    let entries = std::fs::read_dir(dir).map_err(|err| Error::io(dir, err))?;
    for entry in entries {
        let entry = entry.map_err(|err| Error::io(dir, err))?;
        let path = entry.path();
        if skip.is_some_and(|skip| path == skip) {
            continue;
        }
        remove_entry(&path, cleaned)?;
    }

    Ok(())
}

/// Removes one file or directory tree, accumulating what was reclaimed.
fn remove_entry(path: &Path, cleaned: &mut Cleaned) -> Result<()> {
    let bytes = path_size(path);
    let result = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };

    match result {
        Ok(()) => {
            cleaned.bytes += bytes;
            cleaned.entries += 1;
            Ok(())
        }
        Err(err) => Err(Error::io(path, err)),
    }
}

/// What [`AndxHome::clean_caches`] removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cleaned {
    /// Total bytes reclaimed.
    pub bytes: u64,
    /// Number of cache entries removed.
    pub entries: usize,
    /// Whether the legacy `<root>/gradle` home was removed as well.
    pub legacy_gradle_home: bool,
}

impl Cleaned {
    /// `12.3 MB` style size for reports.
    pub fn human_bytes(&self) -> String {
        human_bytes(self.bytes)
    }
}

/// Recursive size of a file or directory.
pub fn path_size(path: &Path) -> u64 {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if metadata.is_file() {
        return metadata.len();
    }
    if !metadata.is_dir() {
        return 0;
    }

    let mut total = 0;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            total += path_size(&entry.path());
        }
    }
    total
}

/// Renders a byte count with one decimal place in the largest fitting unit.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [(&str, u64); 4] = [
        ("GB", 1024 * 1024 * 1024),
        ("MB", 1024 * 1024),
        ("KB", 1024),
        ("B", 1),
    ];

    for (unit, scale) in UNITS {
        if bytes >= scale {
            let value = bytes as f64 / scale as f64;
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{value:.1} {unit}")
            };
        }
    }

    "0 B".to_string()
}

/// Stable short key for a URL, used as a cache file name.
///
/// `cache.md` §2 specifies `<sha256(url)[:12]>`; 16 hex chars are kept to make
/// accidental collisions negligible without hurting readability.
pub fn url_key(url: &str) -> String {
    let digest = Sha256::digest(url.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest.iter() {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex[..16].to_string()
}

/// An exclusive advisory lock held for the duration of an install.
#[derive(Debug)]
pub struct FileLock {
    file: File,
    path: PathBuf,
}

impl FileLock {
    /// Acquires an exclusive lock, blocking until it is available.
    pub fn acquire(home: &AndxHome, name: &str) -> Result<Self> {
        let path = Self::path_for(home, name)?;
        let file = Self::open(&path)?;
        file.lock_exclusive().map_err(|err| Error::io(&path, err))?;
        Ok(Self { file, path })
    }

    /// Tries to acquire the lock without blocking.
    pub fn try_acquire(home: &AndxHome, name: &str) -> Result<Option<Self>> {
        let path = Self::path_for(home, name)?;
        let file = Self::open(&path)?;
        match file.try_lock_exclusive() {
            Ok(()) => Ok(Some(Self { file, path })),
            Err(_) => Ok(None),
        }
    }

    fn path_for(home: &AndxHome, name: &str) -> Result<PathBuf> {
        let dir = home.locks();
        std::fs::create_dir_all(&dir).map_err(|err| Error::io(&dir, err))?;
        Ok(dir.join(format!("{name}.lock")))
    }

    fn open(path: &Path) -> Result<File> {
        OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)
            .map_err(|err| Error::io(path, err))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_comes_from_andx_home() {
        let home = AndxHome::resolve_from(Some("/tmp/custom-andx".into())).expect("resolve");
        assert_eq!(home.root(), Path::new("/tmp/custom-andx"));
    }

    #[test]
    fn empty_andx_home_is_rejected() {
        let err = AndxHome::resolve_from(Some("".into())).unwrap_err();
        assert!(err.summary().contains(ENV_HOME));
    }

    #[test]
    fn paths_are_derived_from_the_root() {
        let home = AndxHome::at("/root");
        assert_eq!(home.toolchains(), Path::new("/root/toolchains"));
        assert_eq!(home.jdk("21"), Path::new("/root/toolchains/jdk/21"));
        assert_eq!(
            home.gradle("9.9.3"),
            Path::new("/root/toolchains/gradle/9.9.3")
        );
        assert_eq!(
            home.android_sdk(),
            Path::new("/root/toolchains/android-sdk")
        );
        assert_eq!(home.downloads(), Path::new("/root/downloads"));
        assert_eq!(home.dlcache(), Path::new("/root/cache/dlcache"));
        assert_eq!(home.metadata(), Path::new("/root/cache/metadata"));
        assert_eq!(home.global_config(), Path::new("/root/state/config.toml"));
        assert_eq!(
            home.last_error_log(),
            Path::new("/root/state/last-error.log")
        );
        assert_eq!(home.tmp(), Path::new("/root/tmp"));
    }

    #[test]
    fn ensure_layout_creates_every_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());

        home.ensure_layout().expect("layout");

        for path in [
            home.toolchains(),
            home.downloads(),
            home.metadata(),
            home.dlcache(),
            home.state(),
            home.tmp(),
            home.locks(),
        ] {
            assert!(path.is_dir(), "{} should exist", path.display());
        }
    }

    #[test]
    fn ensure_layout_is_idempotent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("first");
        home.ensure_layout().expect("second");
    }

    #[test]
    fn clean_staging_keeps_locks_and_removes_leftovers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        let leftover = home.tmp().join("install-jdk-21-999");
        std::fs::create_dir_all(&leftover).expect("leftover");
        let stray = home.tmp().join("partial.part");
        std::fs::write(&stray, b"x").expect("stray");

        let removed = home.clean_staging().expect("clean");
        assert_eq!(removed, 2);
        assert!(!leftover.exists());
        assert!(!stray.exists());
        assert!(home.locks().is_dir(), "locks must survive cleaning");
    }

    #[test]
    fn url_key_is_stable_and_distinct() {
        let a = url_key("https://example.com/a.zip");
        let b = url_key("https://example.com/a.zip");
        let c = url_key("https://example.com/b.zip");

        assert_eq!(a, b, "same URL must hash identically");
        assert_ne!(a, c, "different URLs must differ");
        assert_eq!(a.len(), 16);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn exclusive_lock_blocks_a_second_holder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        let first = FileLock::try_acquire(&home, "jdk-21").expect("first");
        assert!(first.is_some());

        let second = FileLock::try_acquire(&home, "jdk-21").expect("second");
        assert!(second.is_none(), "lock must be exclusive");

        drop(first);
        let third = FileLock::try_acquire(&home, "jdk-21").expect("third");
        assert!(third.is_some(), "lock must be released on drop");
    }

    #[test]
    fn different_resources_lock_independently() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        let a = FileLock::try_acquire(&home, "jdk-21").expect("a");
        let b = FileLock::try_acquire(&home, "gradle-9.9.3").expect("b");
        assert!(a.is_some() && b.is_some());
    }
}
