//! Project configuration: the `andx.toml` model, defaults, and validation.
//!
//! Loading a manifest is the first half of the *resolve* phase described in
//! `docs/architecture.md` §3.

pub mod compat;
pub mod compat_online;
pub mod global;
pub mod model;
pub mod naming;
pub mod validate;

use std::path::Path;

use crate::error::{Error, Result};

pub use model::{
    AgpSection, AndroidSection, AndxManifest, ComposeSection, GradleSection, JdkSection,
    KotlinSection, MirrorSection, ProjectSection, SigningSection,
};

/// File name of the project manifest.
pub const MANIFEST_FILE: &str = "andx.toml";

/// Parses manifest text, attaching `origin` to any error for context.
pub fn parse_str(text: &str, origin: impl AsRef<str>) -> Result<AndxManifest> {
    let origin = origin.as_ref();
    let manifest: AndxManifest = toml::from_str(text).map_err(|err| {
        Error::config(format!("{origin} is not a valid andx manifest"))
            .why(err.to_string().trim().to_string())
            .hint("see docs/zh/project-format.md §2 for the schema")
            .caused_by(err)
    })?;

    validate::validate(&manifest)?;

    Ok(manifest)
}

/// Loads and validates a manifest from disk.
pub fn load(path: impl AsRef<Path>) -> Result<AndxManifest> {
    let path = path.as_ref();
    let text = std::fs::read_to_string(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            Error::project(format!("no {} found in this directory", MANIFEST_FILE))
                .why(format!("{} does not exist", path.display()))
                .hint("andx init hello")
                .caused_by(err)
        } else {
            Error::io(path, err)
        }
    })?;

    parse_str(&text, path.display().to_string())
}

/// Serializes and writes a manifest, creating parent directories as needed.
pub fn save(path: impl AsRef<Path>, manifest: &AndxManifest) -> Result<()> {
    let path = path.as_ref();
    let text = toml::to_string_pretty(manifest)
        .map_err(|err| Error::internal("failed to serialize andx.toml").caused_by(err))?;

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
    }

    std::fs::write(path, text).map_err(|err| Error::io(path, err))
}

/// Rewrites only the top-level `andx_version` key.
///
/// `andx.toml` belongs to the user, so this edits the one line in place instead
/// of re-serializing: comments, key order and spacing all survive, which
/// [`save`] would not preserve.
pub fn set_andx_version(text: &str, version: &str) -> String {
    let assignment = format!("andx_version = \"{version}\"");
    let mut out = String::with_capacity(text.len() + assignment.len() + 2);
    let mut replaced = false;

    for line in text.lines() {
        if !replaced {
            if is_andx_version_key(line) {
                out.push_str(&assignment);
                out.push('\n');
                replaced = true;
                continue;
            }
            // No key yet: place it above the first section, in the top-level
            // region, so a leading comment block stays where the user wrote it.
            if line.trim_start().starts_with('[') {
                out.push_str(&assignment);
                out.push_str("\n\n");
                replaced = true;
            }
        }
        out.push_str(line);
        out.push('\n');
    }

    // `lines()` drops a trailing newline; do not invent one the user never had.
    if !text.is_empty() && !text.ends_with('\n') {
        out.pop();
    }

    if !replaced {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&assignment);
        out.push('\n');
    }

    out
}

/// Whether `line` assigns the top-level `andx_version` key.
fn is_andx_version_key(line: &str) -> bool {
    match line.trim_start().strip_prefix("andx_version") {
        // Rejects `andx_version_extra = 1`: the remainder must be the `=`.
        Some(rest) => rest.trim_start().starts_with('='),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_andx_version_replaces_the_key_and_keeps_everything_else() {
        let text = "# my notes\nandx_version = \"0.1.0\"\n\n[project]\nname = \"hello\"\n";
        let updated = set_andx_version(text, "9.9.9");

        assert_eq!(
            updated,
            "# my notes\nandx_version = \"9.9.9\"\n\n[project]\nname = \"hello\"\n"
        );
        // The result must still be a valid manifest.
        let parsed = parse_str(&updated, "andx.toml").expect("valid");
        assert_eq!(parsed.andx_version.as_deref(), Some("9.9.9"));
    }

    #[test]
    fn set_andx_version_inserts_the_key_when_it_is_absent() {
        let text = "[project]\nname = \"hello\"\n";
        let updated = set_andx_version(text, "1.2.3");

        assert_eq!(
            updated,
            "andx_version = \"1.2.3\"\n\n[project]\nname = \"hello\"\n"
        );
        let parsed = parse_str(&updated, "andx.toml").expect("valid");
        assert_eq!(parsed.andx_version.as_deref(), Some("1.2.3"));
    }

    #[test]
    fn set_andx_version_does_not_touch_a_similar_key() {
        let text = "andx_version_extra = 1\n[project]\nname = \"hello\"\n";
        let updated = set_andx_version(text, "1.2.3");

        assert!(updated.contains("andx_version = \"1.2.3\""), "{updated}");
        assert!(updated.contains("andx_version_extra = 1"), "{updated}");
    }

    #[test]
    fn set_andx_version_preserves_a_missing_trailing_newline() {
        let text = "andx_version = \"0.1.0\"\n[project]\nname = \"hello\"";
        let updated = set_andx_version(text, "2.0.0");

        assert!(updated.ends_with("name = \"hello\""), "{updated:?}");
        assert!(
            updated.starts_with("andx_version = \"2.0.0\"\n"),
            "{updated:?}"
        );
    }

    #[test]
    fn parse_reports_syntax_errors_with_origin() {
        let err = parse_str("[project\nname = ", "andx.toml").unwrap_err();
        assert!(err.summary().contains("andx.toml"));
        assert!(err.why_text().is_some());
    }

    #[test]
    fn parse_rejects_semantically_invalid_manifests() {
        let err = parse_str(
            "[project]\nname = \"hello\"\n[agp]\nversion = \"9.5.3\"\n[gradle]\nversion = \"8.0\"\n",
            "andx.toml",
        )
        .unwrap_err();
        assert!(err.summary().contains("requires Gradle"));
    }

    #[test]
    fn two_component_versions_are_accepted() {
        let manifest = parse_str(
            "[project]\nname = \"hello\"\n[agp]\nversion = \"9.5\"\n[gradle]\nversion = \"9.9\"\n",
            "andx.toml",
        )
        .expect("two-component versions are valid");
        assert_eq!(manifest.gradle.version, "9.9");
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(MANIFEST_FILE);
        let manifest: AndxManifest =
            toml::from_str("[project]\nname = \"hello\"\n").expect("parse");

        save(&path, &manifest).expect("save");
        let loaded = load(&path).expect("load");

        assert_eq!(loaded.project.name, "hello");
        assert_eq!(loaded.android.compile_sdk().to_string(), "37.2");
    }

    #[test]
    fn missing_manifest_is_a_project_error_with_a_hint() {
        let dir = tempfile::tempdir().expect("tempdir");
        let err = load(dir.path().join(MANIFEST_FILE)).unwrap_err();
        assert_eq!(err.kind(), crate::error::ErrorKind::Project);
        assert_eq!(err.hint_text(), Some("andx init hello"));
    }
}
