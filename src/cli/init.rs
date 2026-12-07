//! `andx init` — create a new Android project (or sync managed regions).

use std::path::{Path, PathBuf};

use crate::cache::AndxHome;
use crate::cli::GlobalOptions;
use crate::config::{self, AndxManifest, naming};
use crate::error::{Error, Result};
use crate::gradle;
use crate::project;
use crate::toolchain;
use crate::ui::Ui;

/// Executes `andx init [name] [--sync]`.
pub fn execute(ui: &Ui, opts: &GlobalOptions, name: Option<String>, sync: bool) -> Result<()> {
    let cwd = std::env::current_dir()
        .map_err(|err| Error::project("cannot read the current directory").caused_by(err))?;

    if sync {
        return run_sync(ui, opts, &cwd);
    }

    // `andx init .` imports an existing Android project instead of creating one.
    if name.as_deref() == Some(".") {
        return run_import(ui, &cwd);
    }

    let raw_name = match name {
        Some(name) => name,
        None => derive_name_from(&cwd)?,
    };

    let normalized = naming::normalize_project_name(&raw_name)?;
    let target = cwd.join(&normalized);

    if target.exists() && !target.is_dir() {
        return Err(Error::project(format!(
            "{} already exists and is not a directory",
            target.display()
        ))
        .hint(format!("andx init {normalized}-app")));
    }

    let manifest = project::default_manifest(&normalized);
    config::validate::validate(&manifest)?;

    std::fs::create_dir_all(&target).map_err(|err| Error::io(&target, err))?;

    let written = project::generate(&target, &manifest)?;
    config::save(target.join(config::MANIFEST_FILE), &manifest)?;

    ui.success(format!(
        "created {} ({} files)",
        target.display(),
        written.len() + 1
    ));
    ui.info(format!("app id: {}", manifest.app_id()));
    ui.info(format!(
        "compileSdk {} / minSdk {}",
        manifest.android.compile_sdk(),
        manifest.android.min_sdk()
    ));

    generate_wrapper(ui, opts, &target, &manifest)?;
    record_existing_sdk(ui, &target);

    ui.success("next step: cd into the project and run `andx build`");
    Ok(())
}

fn run_sync(ui: &Ui, opts: &GlobalOptions, cwd: &Path) -> Result<()> {
    let manifest_path = cwd.join(config::MANIFEST_FILE);
    let manifest = config::load(&manifest_path)?;

    // `andx_version` records the version that last wrote the managed regions, so
    // syncing has to refresh it: otherwise `andx build` keeps warning that the
    // project is stale no matter how often the user runs this.
    let current = env!("CARGO_PKG_VERSION");
    if manifest.andx_version.as_deref() != Some(current) {
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|err| Error::io(&manifest_path, err))?;
        let updated = config::set_andx_version(&text, current);
        if updated != text {
            std::fs::write(&manifest_path, &updated)
                .map_err(|err| Error::io(&manifest_path, err))?;
            ui.info(format!("andx_version = \"{current}\" in andx.toml"));
        }
    }

    let changed = project::sync(cwd, &manifest)?;

    // Synchronising is the only way an existing project can pick up the
    // pre-seeded distribution, so offer it here too. Everything below is local
    // (a cached archive and a filesystem link), so this stays offline-safe.
    if let Ok(home) = AndxHome::resolve()
        && let Ok(options) = opts.toolchain_options(&home)
    {
        seed_wrapper_cache(ui, &home, &manifest, &options);
    }
    record_existing_sdk(ui, cwd);

    if changed.is_empty() {
        ui.success("project files are already up to date");
        return Ok(());
    }

    for path in &changed {
        ui.info(format!("updated {}", path.display()));
    }
    ui.success(format!("{} file(s) updated", changed.len()));
    Ok(())
}

/// `andx init .` — take over an existing Android project without touching it.
///
/// Only `andx.toml` is written; the Gradle files stay the source of truth
/// (`docs/project-format.md` §6).
fn run_import(ui: &Ui, cwd: &Path) -> Result<()> {
    let plan = project::import::plan(cwd)?;
    let path = project::import::write_manifest(cwd, &plan.manifest)?;
    let detected = &plan.detected;

    ui.success(format!("imported {} ({})", cwd.display(), path.display()));
    ui.info(format!(
        "application module: {}",
        detected.application_module
    ));
    if let Some(app_id) = &detected.application_id {
        ui.info(format!("app id: {app_id}"));
    }
    if let Some(compile) = detected.compile_sdk {
        ui.info(format!("compileSdk {compile}"));
    }
    if let Some(agp) = &detected.agp {
        ui.info(format!("AGP {agp}"));
    }
    if let Some(gradle) = &detected.gradle {
        ui.info(format!("Gradle {gradle}"));
    }

    for warning in &plan.warnings {
        ui.warn(warning);
    }

    ui.info("mode: imported (your Gradle files are not modified)");
    ui.success("next step: andx build");
    Ok(())
}

/// Generates the Gradle wrapper so the project stays usable without andx.
fn generate_wrapper(
    ui: &Ui,
    opts: &GlobalOptions,
    target: &Path,
    manifest: &AndxManifest,
) -> Result<()> {
    let home = AndxHome::resolve()?;
    let options = opts.toolchain_options(&home)?;

    if !options.may_install() {
        ui.warn("skipping the Gradle wrapper (offline or --no-install)");
        ui.info("run `andx build` later to generate it");
        return Ok(());
    }

    // A wrapper needs a JDK and a Gradle distribution but not the Android SDK.
    let jdk = toolchain::ensure_jdk(&home, manifest, &options, ui, true)?;
    let downloader = options.downloader(&home)?;
    let progress = gradle::progress(opts.verbose);
    let gradle_bin = gradle::ensure_distribution(
        &downloader,
        &home,
        &manifest.gradle.version,
        options.gradle_mirror.as_deref(),
        options.strict_mirror,
        &progress,
    )?;

    ui.step(1, 1, "generating the Gradle wrapper");
    // The wrapper task starts a Gradle daemon; give it the same user home the
    // build will use so nothing lands in a second, unused cache.
    let env = vec![
        ("JAVA_HOME".to_string(), jdk.home.display().to_string()),
        (
            "GRADLE_USER_HOME".to_string(),
            options.gradle_user_home()?.display().to_string(),
        ),
    ];
    gradle::generate_wrapper(
        &gradle_bin,
        target,
        &manifest.gradle.version,
        &env,
        &options.java_proxy(),
    )?;
    ui.success("Gradle wrapper generated");

    seed_wrapper_cache(ui, &home, manifest, &options);
    Ok(())
}

/// Records `sdk.dir` when an SDK is already installed.
///
/// Detection only: creating a project must never download an SDK just to write
/// one line. When nothing is installed the first `andx build` records it.
fn record_existing_sdk(ui: &Ui, project_dir: &Path) {
    let Ok(home) = AndxHome::resolve() else {
        return;
    };

    // Same root a build would pick, but detection only: creating a project must
    // never download an SDK just to write one line.
    let (root, _explicit) = toolchain::sdk_root(&home);
    if crate::android_sdk::SdkCli::detect(root.path()).is_none() {
        ui.debug("no SDK installed yet; the first build records sdk.dir");
        return;
    }

    match project::local_properties::write_sdk_dir(project_dir, root.path()) {
        Ok(true) => ui.info(format!(
            "sdk.dir:    {} ({})",
            root.path().display(),
            project::local_properties::FILE
        )),
        Ok(false) => {}
        Err(err) => ui.warn(format!(
            "could not record sdk.dir for ./gradlew: {}",
            err.summary()
        )),
    }
}

/// Pre-places the verified distribution where `./gradlew` looks for it.
///
/// Without this the wrapper downloads the very archive andx already fetched and
/// verified, so a project builds through andx but not through Gradle alone when
/// the network is slow or absent (`docs/toolchain.md` §5.2). Never fatal — the
/// project is already usable by the time this runs.
fn seed_wrapper_cache(
    ui: &Ui,
    home: &AndxHome,
    manifest: &AndxManifest,
    options: &toolchain::Options,
) {
    let version = &manifest.gradle.version;
    let Some(archive) = gradle::cached_archive(
        home,
        version,
        options.gradle_mirror.as_deref(),
        options.strict_mirror,
    ) else {
        ui.debug("the Gradle archive is not cached; ./gradlew will download it once");
        return;
    };

    let url = gradle::distribution_url(version);
    let seeded = options
        .gradle_user_home()
        .and_then(|user_home| gradle::wrapper::seed(&user_home, &url, &archive));

    match seeded {
        Ok(gradle::wrapper::Outcome::AlreadySeeded) => {
            ui.debug("./gradlew already has this Gradle distribution");
        }
        Ok(outcome) => {
            ui.success(format!("pre-placed Gradle {version} for ./gradlew"));
            if let Some(path) = outcome.path() {
                ui.debug(format!("archive: {}", path.display()));
            }
        }
        Err(err) => ui.warn(format!(
            "could not pre-place the Gradle distribution for ./gradlew: {}",
            err.summary()
        )),
    }
}

/// Uses the current directory name when `andx init` is called without a name.
fn derive_name_from(dir: &Path) -> Result<String> {
    dir.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| {
            Error::project("cannot infer a project name from the current directory")
                .hint("andx init hello")
        })
}

/// Convenience for tests: the manifest `andx init` would write.
pub fn planned_manifest(name: &str) -> Result<AndxManifest> {
    let normalized = naming::normalize_project_name(name)?;
    let manifest = project::default_manifest(&normalized);
    config::validate::validate(&manifest)?;
    Ok(manifest)
}

/// Path of the project directory `andx init <name>` would create.
pub fn planned_directory(base: &Path, name: &str) -> Result<PathBuf> {
    Ok(base.join(naming::normalize_project_name(name)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planned_manifest_is_valid_and_normalized() {
        let manifest = planned_manifest("My-App").expect("valid");
        assert_eq!(manifest.project.name, "my_app");
        assert_eq!(manifest.app_id(), "com.example.my_app");
    }

    #[test]
    fn illegal_names_are_rejected_before_touching_disk() {
        assert!(planned_manifest("2fa").is_err());
        assert!(planned_manifest("").is_err());
    }

    #[test]
    fn planned_directory_uses_the_normalized_name() {
        let dir = planned_directory(Path::new("/tmp"), "Hello World").expect("path");
        assert_eq!(dir, Path::new("/tmp/hello_world"));
    }
}
