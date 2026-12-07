//! `andx doctor` — environment and project health check.
//!
//! Follows the checklist in `docs/toolchain.md` §7. Every failing item carries
//! the fix command, and the command exits non-zero so scripts can gate on it.
//!
//! Each row is recorded as data as well as printed, so `--json` reports exactly
//! what the terminal shows instead of a second, drifting description.

use serde_json::json;

use crate::android_sdk;
use crate::cache::AndxHome;
use crate::cli::{GlobalOptions, describe_proxy, proxy_document};
use crate::config::{self, AndxManifest};
use crate::error::{Error, Result};
use crate::jdk::{self, DetectionContext};
use crate::project;
use crate::toolchain;
use crate::ui::Ui;

/// Column width of the check name, matching the original fixed-width layout.
const NAME_WIDTH: usize = 16;

/// Outcome of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Ok,
    Warn,
    Info,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Info => "info",
        }
    }
}

/// One report row.
struct Check {
    name: String,
    status: Status,
    detail: String,
}

/// Prints rows and keeps them for the JSON document.
struct Report<'a> {
    ui: &'a Ui,
    checks: Vec<Check>,
    /// Tags of the checks that make the report fail.
    problems: Vec<&'static str>,
    /// Which compatibility rules were used, and what they could not verify.
    compat: Option<serde_json::Value>,
    /// The proxy in effect, or null when connecting directly.
    proxy: Option<serde_json::Value>,
}

impl<'a> Report<'a> {
    fn new(ui: &'a Ui) -> Self {
        Self {
            ui,
            checks: Vec::new(),
            problems: Vec::new(),
            compat: None,
            proxy: None,
        }
    }

    fn ok(&mut self, name: &str, detail: impl Into<String>) {
        self.push(Status::Ok, name, detail);
    }

    fn warn(&mut self, name: &str, detail: impl Into<String>) {
        self.push(Status::Warn, name, detail);
    }

    fn info(&mut self, name: &str, detail: impl Into<String>) {
        self.push(Status::Info, name, detail);
    }

    /// Warns and remembers that the report must fail.
    fn problem(&mut self, tag: &'static str, name: &str, detail: impl Into<String>) {
        self.warn(name, detail);
        self.problems.push(tag);
    }

    fn push(&mut self, status: Status, name: &str, detail: impl Into<String>) {
        let detail = detail.into();
        let line = format!("{name:<NAME_WIDTH$}{detail}");
        match status {
            Status::Ok => self.ui.success(line.clone()),
            Status::Warn => self.ui.warn(line.clone()),
            Status::Info => self.ui.info(line.clone()),
        }
        self.checks.push(Check {
            name: name.to_string(),
            status,
            detail,
        });
    }

    /// The `--json` payload for this report.
    fn document(&self, passed: bool) -> serde_json::Value {
        let checks: Vec<serde_json::Value> = self
            .checks
            .iter()
            .map(|check| {
                json!({
                    "name": check.name,
                    "status": check.status.label(),
                    "detail": check.detail,
                })
            })
            .collect();

        json!({
            "passed": passed,
            "problems": self.problems,
            "checks": checks,
            "compatibility": self.compat,
            "proxy": self.proxy,
        })
    }
}

/// Executes `andx doctor`.
pub fn execute(ui: &Ui, opts: &GlobalOptions) -> Result<()> {
    let home = AndxHome::resolve()?;
    // A present-but-unusable manifest is reported as a failing check: silently
    // pretending the directory is not a project would hide the real problem.
    let (manifest, manifest_error) = match load_manifest() {
        Ok(manifest) => (manifest, None),
        Err(err) => (None, Some(err)),
    };
    // An imported project keeps its versions in the Gradle files, and `build`
    // re-reads them on every run. Without the same step here, doctor would
    // validate the defaults instead of the combination the project really uses.
    let (manifest, versions_error) = match manifest {
        Some(manifest) if manifest.is_imported() => match imported_versions(&manifest) {
            Ok(effective) => (Some(effective), None),
            Err(err) => (Some(manifest), Some(err)),
        },
        other => (other, None),
    };
    let options = opts.toolchain_options(&home)?;
    let proxy = config::global::GlobalConfig::load(&home)?.proxy_report();
    let mut report = Report::new(ui);

    ui.info("andx environment");

    if let Some(err) = &manifest_error {
        report_problem(&mut report, ui, "andx.toml", "andx.toml", err);
    }
    if let Some(err) = &versions_error {
        report_problem(&mut report, ui, "versions", "versions", err);
    }

    // OS
    report.ok(
        "OS",
        format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
    );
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
        Some(found) => report.ok(
            "JDK",
            format!(
                "{} ({}, from {})",
                found.full_version,
                found.major,
                found.source.label()
            ),
        ),
        None => {
            let detail = if jdks.is_empty() {
                "no JDK found".to_string()
            } else {
                jdks.iter()
                    .map(|j| format!("{} (JDK {})", j.full_version, j.major))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            report.problem(
                "JDK",
                "JDK",
                format!("missing (needs {required_jdk}; {detail})"),
            );
            ui.info("  andx can install it: run andx build");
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
            report.ok("Android SDK", sdk.root.path().display().to_string());
            let summary = android_sdk::installed_summary(&sdk.root);

            // With a project, name the platform AGP will look for
            // (`android-37.0`), not whichever directory sorts last: "installed
            // android-37.2" next to "missing Android platform 37" reads like a
            // contradiction even though both rows are true.
            match manifest.as_ref() {
                Some(manifest) => {
                    let needed =
                        android_sdk::package::Package::platform(manifest.android.compile_sdk());
                    if needed.is_installed(sdk.root.path()) {
                        report.ok(
                            "Platform",
                            format!(
                                "{} (compileSdk {})",
                                needed.name(),
                                manifest.android.compile_sdk()
                            ),
                        );
                    } else {
                        report.problem(
                            "platform",
                            "Platform",
                            format!(
                                "missing {} (installed: {})",
                                needed.name(),
                                if summary.platforms.is_empty() {
                                    "none".to_string()
                                } else {
                                    summary.platforms.join(", ")
                                }
                            ),
                        );
                    }
                }
                None => match summary.platforms.last() {
                    Some(platform) => report.ok("Platform", platform.clone()),
                    None => report.problem("platform", "Platform", "none installed"),
                },
            }

            match summary.build_tools.last() {
                Some(tools) => report.ok("Build Tools", tools.clone()),
                None => report.problem("build-tools", "Build Tools", "none installed"),
            }

            if summary.platform_tools {
                report.ok("Platform Tools", "adb present");
            } else {
                report.problem("platform-tools", "Platform Tools", "adb missing");
            }

            let licenses = android_sdk::license::status(&sdk.root);
            if licenses.accepted {
                report.ok("licenses", "accepted");
            } else {
                report.problem(
                    "licenses",
                    "licenses",
                    format!("missing {}", licenses.missing_files.join(", ")),
                );
            }

            match &sdk.cli {
                Some(cli) if cli.is_modern() => report.ok("SDK CLI", "android sdk"),
                Some(_) => report.warn("SDK CLI", "sdkmanager is deprecated"),
                None => report.warn("SDK CLI", "missing"),
            }
        }
        None => {
            report.problem("sdk", "Android SDK", "not installed");
            ui.info("  andx can install it: run andx build");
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
                report.ok("Gradle", format!("{} (managed)", m.gradle.version));
            } else if opts.offline {
                report.problem(
                    "gradle",
                    "Gradle",
                    format!("{} not installed (offline)", m.gradle.version),
                );
            } else {
                report.ok(
                    "Gradle",
                    format!("{} (will be downloaded)", m.gradle.version),
                );
            }
        }
        None => report.info("Gradle", "unknown (no project)"),
    }

    // Project checks
    if let Some(manifest) = &manifest {
        ui.info("");
        ui.info("Project");
        report.ok("compileSdk", manifest.android.compile_sdk().to_string());
        report.ok("minSdk", manifest.android.min_sdk().to_string());
        report.ok("AGP", manifest.agp.version.clone());
        report.ok("Kotlin", manifest.kotlin.effective_version().to_string());

        if let Some(sdk) = &sdk {
            let missing: Vec<String> = android_sdk::package::build_packages(manifest)
                .iter()
                .filter(|p| !p.is_installed(sdk.root.path()))
                .map(|p| p.display_name())
                .collect();
            if missing.is_empty() {
                report.ok("SDK components", "all present");
            } else {
                report.problem(
                    "sdk-components",
                    "SDK components",
                    format!("missing {}", missing.join(", ")),
                );
            }
        }

        // The built-in rules answer for known versions without a request; online
        // metadata is consulted only for a version this release cannot judge.
        match toolchain::verify_compatibility(manifest, &home, &options) {
            Ok(compatibility) => {
                let origin = format!("{}: {}", compatibility.source, compatibility.snapshot);
                if compatibility.unknown.is_empty() {
                    report.ok(
                        "compatibility",
                        format!("AGP/Gradle/JDK/compileSdk consistent ({origin})"),
                    );
                } else {
                    report.warn(
                        "compatibility",
                        format!(
                            "not pre-validated: {} ({origin})",
                            compatibility.unknown.join(", ")
                        ),
                    );
                    ui.info(format!("  {}", toolchain::Compatibility::GAP_EXPLANATION));
                }
                if compatibility.stale {
                    report.warn("compat data", "cached copy is past its refresh interval");
                }
                report.compat = Some(json!({
                    "source": compatibility.source,
                    "snapshot": compatibility.snapshot,
                    "stale": compatibility.stale,
                    "unknown": compatibility.unknown,
                    "verified": compatibility.unknown.is_empty(),
                }));
            }
            Err(err) => {
                // A violation is one failing check, not a reason to stop
                // reporting the rest of the environment.
                report.problem("compatibility", "compatibility", err.summary().to_string());
                if let Some(why) = err.why_text() {
                    ui.info(format!("  {why}"));
                }
                if let Some(hint) = err.hint_text() {
                    ui.info(format!("  {hint}"));
                }
                report.compat = Some(json!({
                    // A rejection may come from either source (the error's `why`
                    // names it), so no source is claimed here.
                    "verified": false,
                    "violation": err.summary(),
                }));
            }
        }
    }

    // Proxy
    if proxy.is_empty() {
        report.info("proxy", "none (direct)");
    } else {
        report.ok("proxy", describe_proxy(&proxy));
        ui.debug(
            "Gradle receives the proxy as -D properties, and children that read the \
             environment get HTTPS_PROXY; a manually run ./gradlew needs \
             gradle.properties instead",
        );
    }
    report.proxy = Some(proxy_document(&proxy));

    // Network
    ui.info("");
    if opts.offline {
        report.info("Network", "OFFLINE (skipped)");
    } else {
        report.info("Network", "reachability is checked on demand");
    }

    let passed = report.problems.is_empty();
    if passed {
        ui.success("PASS");
        if ui.json() {
            ui.emit_json(&crate::json::success("doctor", report.document(true)));
        }
        return Ok(());
    }

    let err = Error::environment(format!(
        "FAIL ({} problem(s): {})",
        report.problems.len(),
        report.problems.join(", ")
    ))
    .why("see the warnings above for the exact fix")
    .fixable("andx build installs missing components automatically")
    .hint("andx build");

    // The failure document still carries the checks: a script that gates on the
    // exit code wants to know which rows failed, not just that something did.
    if ui.json() {
        ui.emit_json(&crate::json::failure_with(
            "doctor",
            &err,
            report.document(false),
        ));
    }

    Err(err)
}

/// Resolves the versions an imported project actually builds with.
fn imported_versions(manifest: &AndxManifest) -> Result<AndxManifest> {
    let directory = std::env::current_dir()
        .map_err(|err| Error::project("cannot read the current directory").caused_by(err))?;
    project::import::effective_manifest(&directory, manifest)
}

/// Records an error as a failing row and prints its full explanation.
///
/// Doctor never aborts on a project problem: the environment checks are still
/// worth reporting, and a script gating on the exit code learns the tag.
fn report_problem(report: &mut Report<'_>, ui: &Ui, tag: &'static str, name: &str, err: &Error) {
    report.problem(tag, name, err.summary().to_string());
    if let Some(why) = err.why_text() {
        ui.info(format!("  {why}"));
    }
    if let Some(hint) = err.hint_text() {
        ui.info(format!("  {hint}"));
    }
}

/// Loads the project manifest when the current directory is a project.
///
/// `Ok(None)` means "not a project"; `Err` means the manifest exists but cannot
/// be used, which doctor reports instead of ignoring.
fn load_manifest() -> Result<Option<AndxManifest>> {
    let Some(directory) = std::env::current_dir().ok() else {
        return Ok(None);
    };
    let path = directory.join(config::MANIFEST_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    config::load(&path).map(Some)
}

/// Re-exported for the run/emulator commands' pre-flight checks.
pub fn gradle_available(home: &AndxHome, manifest: &AndxManifest) -> bool {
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
