//! `andx info` — version, paths and configuration sources.

use serde_json::{Value, json};

use crate::cache::{AndxHome, ENV_HOME};
use crate::cli::GlobalOptions;
use crate::cli::{describe_origin, describe_proxy};
use crate::config;
use crate::error::Result;
use crate::json;
use crate::ui::Ui;

/// Executes `andx info`.
pub fn execute(ui: &Ui, _opts: &GlobalOptions) -> Result<()> {
    let home = AndxHome::resolve()?;
    let config = config::global::GlobalConfig::load(&home)?;

    // Shared with `./gradlew` on purpose, so name the rule that produced it.
    let gradle_home = crate::gradle::wrapper::user_gradle_home(config.gradle_user_home()).ok();

    let manifest_path = std::env::current_dir()
        .map(|dir| dir.join(config::MANIFEST_FILE))
        .unwrap_or_else(|_| config::MANIFEST_FILE.into());
    let manifest = config::load(&manifest_path).ok();

    ui.result(format!("andx {}", env!("CARGO_PKG_VERSION")));
    ui.result(format!("{} = {}", ENV_HOME, home.root().display()));
    ui.result(format!("toolchains: {}", home.toolchains().display()));
    ui.result(format!("cache:      {}", home.cache().display()));
    ui.result(format!("state:      {}", home.state().display()));

    if let Some(gradle_home) = &gradle_home {
        ui.result(format!(
            "gradle:     {} ({})",
            gradle_home.path.display(),
            gradle_home.source.label()
        ));
    }

    let proxy = config.proxy_report();
    ui.result(format!("proxy:      {}", describe_proxy(&proxy)));
    // `NO_PROXY` only takes effect alongside a proxy, so showing it on a direct
    // connection would suggest a setting that is doing nothing.
    if let Some((value, origin)) = &proxy.no_proxy
        && !proxy.is_empty()
    {
        ui.result(format!(
            "no_proxy:   {value} ({})",
            describe_origin(*origin, "NO_PROXY", "no_proxy")
        ));
    }
    if let Some((path, origin)) = &proxy.ca_cert {
        ui.result(format!(
            "ca_cert:    {} ({})",
            path.display(),
            describe_origin(*origin, "ca_cert", "ca_cert")
        ));
    }

    match &manifest {
        Some(manifest) => {
            ui.result(format!("project:    {}", manifest_path.display()));
            ui.result(format!("  name:        {}", manifest.project.name));
            ui.result(format!("  app id:      {}", manifest.app_id()));
            ui.result(format!(
                "  compileSdk:  {} (minSdk {})",
                manifest.android.compile_sdk(),
                manifest.android.min_sdk()
            ));
            ui.result(format!(
                "  toolchain:   AGP {} / Gradle {} / JDK {}",
                manifest.agp.version, manifest.gradle.version, manifest.jdk.version
            ));
            if manifest.mirror.maven.is_some() {
                ui.result("  mirror:      project-level maven mirror configured");
            }
        }
        None => {
            ui.result("project:    none (no andx.toml in the current directory)");
        }
    }

    if ui.json() {
        ui.emit_json(&json::success(
            "info",
            document(
                &home,
                gradle_home.as_ref(),
                &proxy,
                manifest.as_ref(),
                &manifest_path,
            ),
        ));
    }

    Ok(())
}

/// The `--json` payload, mirroring the human lines above.
fn document(
    home: &AndxHome,
    gradle_home: Option<&crate::gradle::wrapper::GradleHome>,
    proxy: &crate::config::global::ProxyReport,
    manifest: Option<&config::AndxManifest>,
    manifest_path: &std::path::Path,
) -> Value {
    let project = manifest.map(|manifest| {
        json!({
            "file": manifest_path.display().to_string(),
            "name": manifest.project.name,
            "app_id": manifest.app_id(),
            "compile_sdk": manifest.android.compile_sdk().to_string(),
            "min_sdk": manifest.android.min_sdk(),
            "gradle": manifest.gradle.version,
            "agp": manifest.agp.version,
            "jdk": manifest.jdk.version,
            "mode": if manifest.is_imported() { "imported" } else { "managed" },
            "maven_mirror": manifest.mirror.maven,
        })
    });

    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "andx_home": home.root().display().to_string(),
        "toolchains": home.toolchains().display().to_string(),
        "cache": home.cache().display().to_string(),
        "state": home.state().display().to_string(),
        "gradle_home": gradle_home.map(|g| g.path.display().to_string()),
        "gradle_home_source": gradle_home.map(|g| g.source.label()),
        "proxy": crate::cli::proxy_document(proxy),
        "project": project,
    })
}
