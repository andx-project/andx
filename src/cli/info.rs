//! `andx info` — version, paths and configuration sources.

use crate::cache::{AndxHome, ENV_HOME};
use crate::cli::GlobalOptions;
use crate::config;
use crate::error::Result;
use crate::ui::Ui;

/// Executes `andx info`.
pub fn execute(ui: &Ui, _opts: &GlobalOptions) -> Result<()> {
    let home = AndxHome::resolve()?;

    ui.result(format!("andx {}", env!("CARGO_PKG_VERSION")));
    ui.result(format!("{} = {}", ENV_HOME, home.root().display()));
    ui.result(format!("toolchains: {}", home.toolchains().display()));
    ui.result(format!("cache:      {}", home.cache().display()));
    ui.result(format!("state:      {}", home.state().display()));

    let manifest_path = std::env::current_dir()
        .map(|dir| dir.join(config::MANIFEST_FILE))
        .unwrap_or_else(|_| config::MANIFEST_FILE.into());

    match config::load(&manifest_path) {
        Ok(manifest) => {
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
        Err(_) => {
            ui.result("project:    none (no andx.toml in the current directory)");
        }
    }

    Ok(())
}
