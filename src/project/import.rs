//! `andx init .` — import an existing Android project.
//!
//! Importing is additive: andx writes exactly one file (`andx.toml`) and touches
//! nothing else. The project's Gradle files stay the source of truth, so every
//! build re-reads the versions from them instead of copying them into the
//! manifest where they would silently go stale
//! (`docs/project-format.md` §6).

use std::path::{Path, PathBuf};

use crate::config::model::{AndxManifest, ProjectMode};
use crate::config::{self, naming};
use crate::error::{Error, Result};

use super::discover::{self, Detected};

/// What `andx init .` found and intends to write.
#[derive(Debug, Clone)]
pub struct ImportPlan {
    /// Everything andx could read from the project.
    pub detected: Detected,
    /// The manifest that will be written.
    pub manifest: AndxManifest,
    /// Problems worth reporting that do not block the import itself.
    pub warnings: Vec<String>,
}

/// Inspects `dir` and prepares the manifest, without writing anything.
pub fn plan(dir: &Path) -> Result<ImportPlan> {
    let manifest_path = dir.join(config::MANIFEST_FILE);
    if manifest_path.exists() {
        return Err(
            Error::project(format!("{} already exists", manifest_path.display()))
                .why("this project has already been initialised")
                .hint("andx build"),
        );
    }

    let detected = discover::detect(dir)?;
    let name = project_name(dir, &detected.name)?;

    let mut manifest = crate::project::default_manifest(&name);
    // The manifest documents the project; it does not own the versions. Keeping
    // them out means editing Gradle later never requires `--sync`.
    manifest.project = crate::config::model::ProjectSection {
        name,
        app_id: detected.application_id.clone(),
        mode: ProjectMode::Imported,
        application_module: Some(detected.application_module.clone()),
    };

    let mut warnings = Vec::new();
    for (label, value, hint) in [
        (
            "Android Gradle Plugin",
            &detected.agp,
            "declare it in gradle/libs.versions.toml or in the module's plugins block",
        ),
        (
            "Gradle",
            &detected.gradle,
            "add gradle/wrapper/gradle-wrapper.properties with distributionUrl",
        ),
    ] {
        if value.is_none() {
            warnings.push(format!("cannot determine the {label} version yet; {hint}"));
        }
    }
    if detected.compile_sdk.is_none() {
        warnings.push(
            "cannot determine compileSdk yet; set it in the module's android block".to_string(),
        );
    }

    Ok(ImportPlan {
        detected,
        manifest,
        warnings,
    })
}

/// Writes the manifest, refusing to overwrite anything.
pub fn write_manifest(dir: &Path, manifest: &AndxManifest) -> Result<PathBuf> {
    let path = dir.join(config::MANIFEST_FILE);
    let text = render(manifest);

    // Never write a manifest andx itself would reject.
    let parsed: AndxManifest = toml::from_str(&text)
        .map_err(|err| Error::internal("generated an invalid andx.toml").caused_by(err))?;
    config::validate::validate(&parsed)?;

    std::fs::write(&path, text).map_err(|err| Error::io(&path, err))?;
    Ok(path)
}

/// The effective manifest for a build.
///
/// Managed projects return their manifest unchanged. Imported projects have
/// their toolchain versions replaced with what the Gradle files say right now,
/// which is why an imported `andx.toml` never needs syncing after a Gradle edit.
pub fn effective_manifest(dir: &Path, manifest: &AndxManifest) -> Result<AndxManifest> {
    if !manifest.is_imported() {
        return Ok(manifest.clone());
    }

    let detected = discover::detect(dir)?;
    let mut effective = manifest.clone();

    effective.gradle.version = detected.gradle.ok_or_else(|| {
        missing("the Gradle version")
            .why("gradle/wrapper/gradle-wrapper.properties does not declare a distributionUrl")
            .hint("add gradle/wrapper/gradle-wrapper.properties, or run ./gradlew once")
    })?;
    effective.agp.version = detected.agp.ok_or_else(|| {
        missing("the Android Gradle Plugin version")
            .why(format!(
                "nothing in {} or gradle/libs.versions.toml states it",
                detected.application_module
            ))
            .hint("declare agp in gradle/libs.versions.toml, or pin the plugin version")
    })?;
    effective.android.compile_sdk = Some(detected.compile_sdk.ok_or_else(|| {
        missing("compileSdk")
            .why(format!(
                "{}/build.gradle.kts has no compileSdk assignment",
                detected.application_module
            ))
            .hint("set compileSdk in the module's android block")
    })?);
    effective.android.min_sdk = detected.min_sdk;
    effective.android.target_sdk = detected.target_sdk;
    effective.kotlin.version = detected.kotlin;

    config::validate::validate(&effective)?;
    Ok(effective)
}

fn missing(what: &str) -> Error {
    Error::project(format!("cannot determine {what}"))
}

/// Normalises the Gradle project name into a legal andx project name.
fn project_name(dir: &Path, gradle_name: &str) -> Result<String> {
    if let Ok(name) = naming::normalize_project_name(gradle_name) {
        return Ok(name);
    }

    let fallback = dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "app".to_string());

    naming::normalize_project_name(&fallback).map_err(|_| {
        Error::project(format!("cannot derive a project name from `{gradle_name}`"))
            .why("andx project names must start with a letter and contain only a-z, 0-9 and _")
            .hint("set rootProject.name in settings.gradle.kts to a name like `my_app`")
    })
}

/// Renders the manifest for an imported project.
///
/// Written by hand rather than through `config::save` so the file explains
/// itself: this is the one place where the comment matters more than the keys.
fn render(manifest: &AndxManifest) -> String {
    let mut text = String::new();
    text.push_str(&format!(
        "andx_version = \"{}\"\n\n",
        manifest.andx_version.as_deref().unwrap_or("unknown")
    ));
    text.push_str(
        "# Imported project: your Gradle files are the source of truth.\n\
         # andx reads the versions from them on every run and never rewrites them,\n\
         # so editing Gradle does not require `andx init --sync`.\n",
    );
    text.push_str("[project]\n");
    text.push_str(&format!("name = \"{}\"\n", manifest.project.name));
    if let Some(app_id) = &manifest.project.app_id {
        text.push_str(&format!("app_id = \"{app_id}\"\n"));
    }
    text.push_str("mode = \"imported\"\n");
    if let Some(module) = &manifest.project.application_module {
        text.push_str(&format!("application_module = \"{module}\"\n"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(root: &Path) {
        let write = |relative: &str, contents: &str| {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, contents).expect("write");
        };

        write(
            "settings.gradle.kts",
            "rootProject.name = \"existing-app\"\ninclude(\":app\")\n",
        );
        write(
            "gradle/libs.versions.toml",
            "[versions]\nagp = \"9.5.3\"\n\n[plugins]\nandroid-application = { id = \"com.android.application\", version.ref = \"agp\" }\n",
        );
        write(
            "gradle/wrapper/gradle-wrapper.properties",
            "distributionUrl=https\\://services.gradle.org/distributions/gradle-9.9.3-bin.zip\n",
        );
        write(
            "app/build.gradle.kts",
            "plugins {\n    alias(libs.plugins.android.application)\n}\n\n\
             android {\n    namespace = \"com.example.existing\"\n    compileSdk = 36\n\n\
             \x20   defaultConfig {\n        applicationId = \"com.example.existing\"\n        minSdk = 24\n    }\n}\n",
        );
    }

    #[test]
    fn plan_records_the_project_without_owning_versions() {
        let dir = tempfile::tempdir().expect("tempdir");
        project(dir.path());

        let planned = plan(dir.path()).expect("plan");
        assert_eq!(planned.manifest.project.mode, ProjectMode::Imported);
        assert_eq!(
            planned.manifest.project.application_module.as_deref(),
            Some("app")
        );
        assert_eq!(planned.manifest.project.name, "existing_app");
        assert_eq!(
            planned.manifest.project.app_id.as_deref(),
            Some("com.example.existing")
        );
        // Versions stay out of the manifest: Gradle remains the source of truth.
        assert_eq!(
            planned.manifest.agp.version,
            crate::config::model::defaults::AGP_VERSION
        );
        assert!(planned.warnings.is_empty(), "{:?}", planned.warnings);
    }

    #[test]
    fn writing_twice_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        project(dir.path());

        let planned = plan(dir.path()).expect("plan");
        write_manifest(dir.path(), &planned.manifest).expect("write");

        let err = plan(dir.path()).unwrap_err();
        assert!(err.summary().contains("already exists"), "{err:?}");
    }

    #[test]
    fn the_written_manifest_is_valid_and_imported() {
        let dir = tempfile::tempdir().expect("tempdir");
        project(dir.path());

        let planned = plan(dir.path()).expect("plan");
        let path = write_manifest(dir.path(), &planned.manifest).expect("write");

        let loaded = config::load(&path).expect("reload");
        assert!(loaded.is_imported());
        assert_eq!(loaded.application_module(), "app");
    }

    #[test]
    fn effective_manifest_comes_from_the_gradle_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        project(dir.path());
        let planned = plan(dir.path()).expect("plan");

        let effective =
            effective_manifest(dir.path(), &planned.manifest).expect("effective manifest");
        assert_eq!(effective.agp.version, "9.5.3");
        assert_eq!(effective.gradle.version, "9.9.3");
        assert_eq!(effective.android.compile_sdk().to_string(), "36");
        assert_eq!(effective.android.min_sdk(), 24);
    }

    #[test]
    fn a_gradle_edit_is_picked_up_without_syncing() {
        let dir = tempfile::tempdir().expect("tempdir");
        project(dir.path());
        let planned = plan(dir.path()).expect("plan");

        // The user edits Gradle, not andx.toml.
        std::fs::write(
            dir.path().join("gradle/libs.versions.toml"),
            "[versions]\nagp = \"9.6.0\"\n\n[plugins]\nandroid-application = { id = \"com.android.application\", version.ref = \"agp\" }\n",
        )
        .expect("write");

        let effective =
            effective_manifest(dir.path(), &planned.manifest).expect("effective manifest");
        assert_eq!(effective.agp.version, "9.6.0");
    }

    #[test]
    fn an_unknown_agp_blocks_the_build_with_a_reason() {
        let dir = tempfile::tempdir().expect("tempdir");
        project(dir.path());
        // Keep the plugin alias (so the module is still recognised) but drop the
        // AGP version, which is what a buildSrc-based project looks like.
        std::fs::write(
            dir.path().join("gradle/libs.versions.toml"),
            "[plugins]\nandroid-application = { id = \"com.android.application\" }\n",
        )
        .expect("write");

        let planned = plan(dir.path()).expect("plan");
        let err = effective_manifest(dir.path(), &planned.manifest).unwrap_err();
        assert!(err.summary().contains("Android Gradle Plugin"), "{err:?}");
    }
}
