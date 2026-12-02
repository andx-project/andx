//! `andx doctor` — environment and project health check.
//!
//! Follows the checklist in `docs/toolchain.md` §7. Every failing item carries
//! the fix command, and the command exits non-zero so scripts can gate on it.

use crate::android_sdk;
use crate::cache::AndxHome;
use crate::cli::GlobalOptions;
use crate::config::{self, AndxManifest};
use crate::error::{Error, Result};
use crate::gradle;
use crate::jdk::{self, DetectionContext};
use crate::toolchain;
use crate::ui::Ui;

/// Executes `andx doctor`.
pub fn execute(ui: &Ui, opts: &GlobalOptions) -> Result<()> {
    let home = AndxHome::resolve()?;
    let manifest = load_manifest();

    ui.info("andx environment");

    let mut problems: Vec<String> = Vec::new();

    // OS
    ui.success(format!(
        "OS              {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    if !(cfg!(target_os = "linux") && cfg!(target_arch = "x86_64")) {
        ui.warn("this platform is not verified yet (linux x86_64 is the MVP target)");
    }

    // JDK
    let (required_jdk, max_jdk) = match &manifest {
        Some(m) => (
            m.jdk.version.clone(),
            config::compat::max_jdk_for_gradle(&m.gradle.version),
        ),
        None => ("system".to_string(), None),
    };

    let context = DetectionContext::from_env(&home);
    let jdks = jdk::detect(&context);
    match jdk::select(&jdks, &required_jdk, max_jdk) {
        Some(found) => ui.success(format!(
            "JDK             {} ({}, from {})",
            found.full_version,
            found.major,
            found.source.label()
        )),
        None => {
            let detail = if jdks.is_empty() {
                "no JDK found".to_string()
            } else {
                jdks.iter()
                    .map(|j| format!("{} (JDK {})", j.full_version, j.major))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            ui.warn(format!(
                "JDK             missing (needs {required_jdk}; {detail})"
            ));
            ui.info("  andx can install it: run andx build");
            problems.push("JDK".to_string());
        }
    }

    // SDK
    let explicit_root = android_sdk::env_sdk_root();
    let sdk = explicit_root
        .clone()
        .filter(|root| android_sdk::SdkCli::detect(root.path()).is_some())
        .map(|root| android_sdk::SdkInstallation {
            cli: android_sdk::SdkCli::detect(root.path()),
            root,
            source: android_sdk::SdkSource::Environment,
        })
        .or_else(|| {
            let managed = android_sdk::SdkRoot::at(home.android_sdk());
            android_sdk::SdkCli::detect(managed.path()).map(|cli| android_sdk::SdkInstallation {
                root: managed,
                cli: Some(cli),
                source: android_sdk::SdkSource::AndxManaged,
            })
        });

    match &sdk {
        Some(sdk) => {
            ui.success(format!("Android SDK     {}", sdk.root.path().display()));
            let summary = android_sdk::installed_summary(&sdk.root);

            match summary.platforms.last() {
                Some(platform) => ui.success(format!("Platform        {platform}")),
                None => {
                    ui.warn("Platform        none installed");
                    problems.push("platform".to_string());
                }
            }

            match summary.build_tools.last() {
                Some(tools) => ui.success(format!("Build Tools     {tools}")),
                None => {
                    ui.warn("Build Tools     none installed");
                    problems.push("build-tools".to_string());
                }
            }

            if summary.platform_tools {
                ui.success("Platform Tools  adb present");
            } else {
                ui.warn("Platform Tools  adb missing");
                problems.push("platform-tools".to_string());
            }

            let licenses = android_sdk::license::status(&sdk.root);
            if licenses.accepted {
                ui.success("licenses        accepted");
            } else {
                ui.warn(format!(
                    "licenses        missing {}",
                    licenses.missing_files.join(", ")
                ));
                problems.push("licenses".to_string());
            }

            match &sdk.cli {
                Some(cli) if cli.is_modern() => ui.success("SDK CLI         android sdk"),
                Some(_) => ui.warn("SDK CLI         sdkmanager is deprecated"),
                None => ui.warn("SDK CLI         missing"),
            }
        }
        None => {
            ui.warn("Android SDK     not installed");
            ui.info("  andx can install it: run andx build");
            problems.push("sdk".to_string());
        }
    }

    // Gradle
    match &manifest {
        Some(m) => {
            let installed = crate::process::is_executable(&crate::process::tool_in(
                &home.gradle(&m.gradle.version),
                "gradle",
            ));
            if installed {
                ui.success(format!("Gradle          {} (managed)", m.gradle.version));
            } else if opts.offline {
                ui.warn(format!(
                    "Gradle          {} not installed (offline)",
                    m.gradle.version
                ));
                problems.push("gradle".to_string());
            } else {
                ui.success(format!(
                    "Gradle          {} (will be downloaded)",
                    m.gradle.version
                ));
            }
        }
        None => ui.info("Gradle          unknown (no project)"),
    }

    // Project checks
    if let Some(manifest) = &manifest {
        ui.info("");
        ui.info("Project");
        ui.success(format!(
            "compileSdk      {}",
            manifest.android.compile_sdk()
        ));
        ui.success(format!("minSdk          {}", manifest.android.min_sdk()));
        ui.success(format!("AGP             {}", manifest.agp.version));
        ui.success(format!(
            "Kotlin          {}",
            manifest.kotlin.effective_version()
        ));

        if let Some(sdk) = &sdk {
            let missing: Vec<String> = android_sdk::package::build_packages(manifest)
                .iter()
                .filter(|p| !p.is_installed(sdk.root.path()))
                .map(|p| p.display_name())
                .collect();
            if missing.is_empty() {
                ui.success("SDK components  all present");
            } else {
                ui.warn(format!("SDK components  missing {}", missing.join(", ")));
                problems.push("sdk-components".to_string());
            }
        }

        if config::compat::check_combination(
            &manifest.agp.version,
            &manifest.gradle.version,
            &manifest.jdk.version,
            manifest.android.compile_sdk(),
        )
        .is_ok()
        {
            ui.success("compatibility   AGP/Gradle/JDK/compileSdk consistent");
        } else {
            ui.warn("compatibility   mismatch (see andx build)");
            problems.push("compatibility".to_string());
        }
    }

    // Network
    ui.info("");
    if opts.offline {
        ui.info("Network         OFFLINE (skipped)");
    } else {
        ui.info("Network         reachability is checked on demand");
    }

    if problems.is_empty() {
        ui.success("PASS");
        Ok(())
    } else {
        Err(Error::environment(format!(
            "FAIL ({} problem(s): {})",
            problems.len(),
            problems.join(", ")
        ))
        .why("see the warnings above for the exact fix")
        .fixable("andx build installs missing components automatically")
        .hint("andx build"))
    }
}

/// Loads the project manifest when the current directory is a project.
fn load_manifest() -> Option<AndxManifest> {
    let path = std::env::current_dir().ok()?.join(config::MANIFEST_FILE);
    if !path.is_file() {
        return None;
    }
    config::load(&path).ok()
}

/// Re-exported for the run/emulator commands' pre-flight checks.
pub fn gradle_available(home: &AndxHome, manifest: &AndxManifest) -> bool {
    let binary = gradle::distribution_url(&manifest.gradle.version);
    let _ = binary;
    crate::process::is_executable(&crate::process::tool_in(
        &home.gradle(&manifest.gradle.version),
        "gradle",
    ))
}

/// Convenience wrapper used by commands that only need the resolved options.
pub fn toolchain_ready(
    ui: &Ui,
    opts: &GlobalOptions,
    home: &AndxHome,
) -> Result<toolchain::Options> {
    let _ = ui;
    opts.toolchain_options(home)
}
