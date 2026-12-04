//! `andx cache` — reclaim disk space without touching the toolchain.
//!
//! Only rebuildable data is removed (`docs/cache.md` §3): downloaded archives,
//! metadata caches and staging leftovers. Toolchains and user state stay. A
//! destructive command must not fight a concurrent install, so an active lock
//! aborts the clean instead of deleting a half-written archive.

use crate::cache::AndxHome;
use crate::cli::{CacheCommand, GlobalOptions};
use crate::error::{Error, Result};
use crate::ui::Ui;

pub fn execute(ui: &Ui, opts: &GlobalOptions, command: CacheCommand) -> Result<()> {
    match command {
        CacheCommand::Clean => clean(ui, opts),
    }
}

fn clean(ui: &Ui, _opts: &GlobalOptions) -> Result<()> {
    let home = AndxHome::resolve()?;
    let active = home.active_locks()?;
    if let Some(lock) = active.first() {
        let name = lock
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| lock.display().to_string());
        return Err(
            Error::environment("another andx process is using the cache")
                .why(format!(
                    "{} is locked ({name}); deleting its downloads would corrupt the install",
                    lock.display()
                ))
                .hint("wait for the running andx command to finish, then retry"),
        );
    }

    // Gradle's own home is the one exception we must not delete by accident:
    // the cleanup below removes the legacy `<root>/gradle`, which is identical
    // only for installs that never adopted the shared default.
    let config = crate::config::global::GlobalConfig::load(&home)?;
    let gradle_user_home =
        crate::gradle::wrapper::user_gradle_home(config.gradle_user_home())?.path;

    let cleaned = home.clean_caches(&gradle_user_home)?;
    ui.info(format!("cache root: {}", home.root().display()));

    if cleaned.bytes == 0 {
        ui.success("nothing to clean");
        ui.info("kept: toolchains/ and state/");
        return Ok(());
    }

    let mut removed = Vec::new();
    if cleaned.entries > 0 {
        removed.push(format!(
            "{} entr{}",
            cleaned.entries,
            if cleaned.entries == 1 { "y" } else { "ies" }
        ));
    }
    if cleaned.legacy_gradle_home {
        removed.push("the old andx Gradle cache".to_string());
    }

    ui.success(format!(
        "removed {} ({})",
        removed.join(" and "),
        cleaned.human_bytes()
    ));
    ui.info("kept: toolchains/ and state/");
    if cleaned.legacy_gradle_home {
        ui.info(format!(
            "Gradle now uses {} for every build, shared with ./gradlew",
            gradle_user_home.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn cleaning_reports_freed_space_and_keeps_the_toolchain() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        // A would-be toolchain and a user state file must both survive.
        let toolchain = home.jdk("21").join("bin");
        std::fs::create_dir_all(&toolchain).expect("mkdir");
        std::fs::write(toolchain.join("java"), b"jdk").expect("write");
        std::fs::write(home.licenses_accepted(), b"{}").expect("write");

        // Cache payload: a finished archive and an in-flight `.part` file.
        std::fs::write(home.dlcache().join("archive.zip"), vec![0u8; 4096]).expect("write");
        std::fs::write(home.downloads().join("partial.part"), vec![0u8; 1024]).expect("write");

        let cleaned = home
            .clean_caches(Path::new("/home/user/.gradle"))
            .expect("clean");
        assert_eq!(cleaned.bytes, 5120, "bytes: {}", cleaned.bytes);
        assert_eq!(cleaned.entries, 2);

        assert!(toolchain.join("java").is_file(), "toolchain must survive");
        assert!(home.licenses_accepted().is_file(), "state must survive");
        assert!(!home.dlcache().join("archive.zip").exists());
        assert!(!home.downloads().join("partial.part").exists());
        // The layout is restored so later commands still work.
        assert!(home.cache().is_dir() && home.downloads().is_dir());
    }

    #[test]
    fn an_empty_cache_cleans_zero_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        let cleaned = home
            .clean_caches(Path::new("/home/user/.gradle"))
            .expect("clean");
        assert_eq!(cleaned.entries, 0);
        assert_eq!(cleaned.bytes, 0);
    }

    #[test]
    fn a_held_lock_is_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        let held = crate::cache::FileLock::acquire(&home, "jdk-21").expect("lock");
        let active = home.active_locks().expect("active locks");
        assert_eq!(active.len(), 1, "{active:?}");
        assert!(active[0].ends_with("jdk-21.lock"));

        drop(held);
        assert!(home.active_locks().expect("active locks").is_empty());
    }

    #[test]
    fn the_legacy_gradle_home_is_reclaimed_once_it_is_unused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        // Everything an older andx version put under `<root>/gradle`.
        let legacy = home.legacy_gradle_home();
        std::fs::create_dir_all(legacy.join("caches/modules-2")).expect("mkdir");
        std::fs::write(legacy.join("caches/modules-2/agp.jar"), vec![0u8; 2048]).expect("write");

        let cleaned = home
            .clean_caches(Path::new("/home/user/.gradle"))
            .expect("clean");
        assert!(cleaned.legacy_gradle_home);
        assert_eq!(cleaned.bytes, 2048);
        assert!(!legacy.exists(), "the unused home must be gone");
    }

    #[test]
    fn a_gradle_home_that_is_still_in_use_is_never_deleted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AndxHome::at(dir.path());
        home.ensure_layout().expect("layout");

        let in_use = home.legacy_gradle_home();
        std::fs::create_dir_all(in_use.join("caches")).expect("mkdir");
        std::fs::write(in_use.join("caches/keep.jar"), b"x").expect("write");

        // Someone configured `[gradle] user_home` to point at it.
        let cleaned = home.clean_caches(&in_use).expect("clean");
        assert!(!cleaned.legacy_gradle_home);
        assert!(in_use.join("caches/keep.jar").is_file());
    }

    #[test]
    fn byte_sizes_are_human_readable() {
        assert_eq!(crate::cache::human_bytes(0), "0 B");
        assert_eq!(crate::cache::human_bytes(512), "512 B");
        assert_eq!(crate::cache::human_bytes(1536), "1.5 KB");
        assert_eq!(crate::cache::human_bytes(5 * 1024 * 1024), "5.0 MB");
    }
}
