//! `local.properties` — the SDK location Gradle finds on its own.
//!
//! `andx build` injects `ANDROID_HOME`, so builds through andx always locate the
//! SDK. Gradle alone does not: AGP looks for `sdk.dir` in `local.properties`
//! first and only then falls back to the environment, so a project without this
//! file fails with `SDK location not found` the moment it is built outside andx.
//!
//! The file is machine-local (its path differs per checkout), so it is neither a
//! managed region nor part of the template: andx maintains only the `sdk.dir`
//! entry and leaves every other key, comment and blank line alone.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// Name of the file, relative to the project root.
pub const FILE: &str = "local.properties";

/// The key AGP reads for the SDK location.
pub const SDK_DIR: &str = "sdk.dir";

/// Header written when andx creates the file.
const HEADER: &str = "\
# Machine-local settings, written by andx for Gradle.
# Do not commit this file: the SDK path differs on every machine.
";

/// Records `sdk` as `sdk.dir` in `<project_dir>/local.properties`.
///
/// Returns `true` when the file changed. Idempotent: an up-to-date value is left
/// untouched so repeated builds do not rewrite (or re-format) the file.
pub fn write_sdk_dir(project_dir: &Path, sdk: &Path) -> Result<bool> {
    let path = project_dir.join(FILE);
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(Error::io(&path, err)),
    };

    let entry = format!("{SDK_DIR}={}", escape(&sdk.display().to_string()));
    let updated = match existing.as_deref() {
        None => format!("{HEADER}{entry}\n"),
        Some(text) => replaced(text, &entry),
    };

    if existing.as_deref() == Some(updated.as_str()) {
        return Ok(false);
    }

    write_atomically(&path, &updated)?;
    Ok(true)
}

/// The value currently recorded, if any (used by tests and diagnostics).
pub fn recorded_sdk_dir(project_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(project_dir.join(FILE)).ok()?;
    text.lines().find(|line| is_sdk_dir_line(line)).map(|line| {
        let trimmed = line.trim_start();
        let rest = &trimmed[SDK_DIR.len()..];
        rest[1..].trim().to_string()
    })
}

/// Rewrites the `sdk.dir` line in place, or appends it when absent.
///
/// The first occurrence keeps its position (that is where the user or Android
/// Studio put it); any duplicates are dropped, since only the last one would be
/// meaningful to Gradle anyway.
fn replaced(text: &str, entry: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut written = false;

    for line in text.lines() {
        if is_sdk_dir_line(line) {
            if !written {
                lines.push(entry.to_string());
                written = true;
            }
            continue;
        }
        lines.push(line.to_string());
    }

    if !written {
        lines.push(entry.to_string());
    }

    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// True for `sdk.dir=…`, `sdk.dir = …` or `sdk.dir:…`.
fn is_sdk_dir_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed
        .strip_prefix(SDK_DIR)
        .is_some_and(|rest| rest.starts_with('=') || rest.starts_with(':'))
}

/// Escapes a value the way Java properties files require.
///
/// Windows SDK paths (`C:\Users\me\Sdk`) are the reason this exists.
fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ':' => out.push_str("\\:"),
            _ => out.push(ch),
        }
    }
    out
}

/// Writes through a sibling temp file, so a crash never leaves half a file.
fn write_atomically(path: &Path, contents: &str) -> Result<()> {
    let staging = path.with_extension("properties.tmp");
    std::fs::write(&staging, contents).map_err(|err| Error::io(&staging, err))?;
    std::fs::rename(&staging, path).map_err(|err| {
        let _ = std::fs::remove_file(&staging);
        Error::io(path, err)
    })
}

/// Path of the file inside a project (for messages and tests).
pub fn path_in(project_dir: &Path) -> PathBuf {
    project_dir.join(FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> tempfile::TempDir {
        tempfile::tempdir().expect("tempdir")
    }

    #[test]
    fn creates_the_file_with_a_header_and_the_sdk_path() {
        let dir = project();
        assert!(write_sdk_dir(dir.path(), Path::new("/sdk")).expect("write"));

        let text = std::fs::read_to_string(path_in(dir.path())).expect("read");
        assert!(text.contains("sdk.dir=/sdk"), "got:\n{text}");
        assert!(text.contains("Do not commit"), "the header warns about VCS");
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn keeps_everything_the_user_added() {
        let dir = project();
        let path = path_in(dir.path());
        std::fs::write(&path, "# my notes\nndk.dir=/ndk\nsdk.dir=/old\nextra=1\n").expect("seed");

        assert!(write_sdk_dir(dir.path(), Path::new("/sdk")).expect("write"));

        let text = std::fs::read_to_string(&path).expect("read");
        assert_eq!(
            text, "# my notes\nndk.dir=/ndk\nsdk.dir=/sdk\nextra=1\n",
            "only the sdk.dir line may change"
        );
    }

    #[test]
    fn appends_the_key_when_it_is_absent() {
        let dir = project();
        let path = path_in(dir.path());
        std::fs::write(&path, "ndk.dir=/ndk\n").expect("seed");

        write_sdk_dir(dir.path(), Path::new("/sdk")).expect("write");
        let text = std::fs::read_to_string(&path).expect("read");
        assert_eq!(text, "ndk.dir=/ndk\nsdk.dir=/sdk\n");
    }

    #[test]
    fn an_up_to_date_value_is_not_rewritten() {
        let dir = project();
        assert!(write_sdk_dir(dir.path(), Path::new("/sdk")).expect("first"));
        assert!(
            !write_sdk_dir(dir.path(), Path::new("/sdk")).expect("second"),
            "a matching value must not touch the file"
        );
    }

    #[test]
    fn a_moved_sdk_updates_the_recorded_path() {
        let dir = project();
        write_sdk_dir(dir.path(), Path::new("/old")).expect("first");
        assert!(write_sdk_dir(dir.path(), Path::new("/new")).expect("second"));
        assert_eq!(
            recorded_sdk_dir(dir.path()).as_deref(),
            Some("/new"),
            "the file must follow the SDK andx actually used"
        );
    }

    #[test]
    fn windows_paths_are_escaped_the_java_way() {
        let dir = project();
        write_sdk_dir(dir.path(), Path::new(r"C:\Users\me\Sdk")).expect("write");
        let text = std::fs::read_to_string(path_in(dir.path())).expect("read");
        assert!(
            text.contains(r"sdk.dir=C\:\\Users\\me\\Sdk"),
            "got:\n{text}"
        );
    }

    #[test]
    fn a_file_without_a_trailing_newline_is_normalised() {
        let dir = project();
        let path = path_in(dir.path());
        std::fs::write(&path, "ndk.dir=/ndk").expect("seed");

        write_sdk_dir(dir.path(), Path::new("/sdk")).expect("write");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "ndk.dir=/ndk\nsdk.dir=/sdk\n"
        );
    }

    #[test]
    fn an_empty_file_becomes_a_valid_one() {
        let dir = project();
        let path = path_in(dir.path());
        std::fs::write(&path, "").expect("seed");

        write_sdk_dir(dir.path(), Path::new("/sdk")).expect("write");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "sdk.dir=/sdk\n"
        );
    }

    #[test]
    fn a_colon_assignment_is_recognised() {
        let dir = project();
        let path = path_in(dir.path());
        std::fs::write(&path, "sdk.dir:/old\n").expect("seed");

        write_sdk_dir(dir.path(), Path::new("/sdk")).expect("write");
        assert_eq!(recorded_sdk_dir(dir.path()).as_deref(), Some("/sdk"));
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "sdk.dir=/sdk\n"
        );
    }

    #[test]
    fn sdk_prefixed_keys_are_not_mistaken_for_the_sdk_dir() {
        let dir = project();
        let path = path_in(dir.path());
        std::fs::write(&path, "sdk.dir.extra=/keep\n").expect("seed");

        write_sdk_dir(dir.path(), Path::new("/sdk")).expect("write");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("sdk.dir.extra=/keep"), "got:\n{text}");
        assert!(text.contains("sdk.dir=/sdk"), "got:\n{text}");
    }
}
