//! `andx jdk` — inspect and manage JDK installations.

use crate::cache::AndxHome;
use crate::cli::{GlobalOptions, JdkCommand};
use crate::error::{Error, Result};
use crate::jdk::{self, DetectionContext, JdkSource};
use crate::net::PercentProgress;
use crate::ui::Ui;

/// Executes `andx jdk <command>`.
pub fn execute(ui: &Ui, opts: &GlobalOptions, command: JdkCommand) -> Result<()> {
    match command {
        JdkCommand::List => list(ui),
        JdkCommand::Install { feature } => install(ui, opts, &feature),
        JdkCommand::Uninstall { feature } => uninstall(ui, opts, &feature),
    }
}

fn home() -> Result<AndxHome> {
    AndxHome::resolve()
}

fn list(ui: &Ui) -> Result<()> {
    let home = home()?;
    let context = DetectionContext::from_env(&home);
    let found = jdk::detect(&context);

    if ui.json() {
        let jdks: Vec<serde_json::Value> = found
            .iter()
            .map(|jdk| {
                serde_json::json!({
                    "major": jdk.major,
                    "version": jdk.full_version,
                    "source": jdk.source.label(),
                    "home": jdk.home.display().to_string(),
                })
            })
            .collect();
        ui.emit_json(&crate::json::success(
            "jdk",
            serde_json::json!({ "jdks": jdks }),
        ));
        return Ok(());
    }

    if found.is_empty() {
        ui.info("no JDK found");
        ui.info("install one: andx jdk install 21");
        return Ok(());
    }

    for jdk in found {
        ui.result(format!(
            "JDK {}  {}  [{}]",
            jdk.major,
            jdk.full_version,
            jdk.source.label()
        ));
        ui.result(format!("  {}", jdk.home.display()));
    }
    Ok(())
}

fn install(ui: &Ui, opts: &GlobalOptions, version: &str) -> Result<()> {
    let feature: u32 = version.parse().map_err(|_| {
        Error::config(format!("`{version}` is not a JDK feature version"))
            .why("expected a number such as 21")
            .hint("andx jdk install 21")
    })?;

    let home = home()?;
    let options = opts.toolchain_options(&home)?;

    if !options.may_install() {
        return Err(Error::environment("cannot install a JDK offline")
            .why("`--offline` or `--no-install` was given")
            .hint("run without --offline"));
    }

    let downloader = options.downloader(&home)?;
    let progress = PercentProgress::new(format!("JDK {feature}"), !opts.verbose);

    ui.step(1, 2, format!("downloading JDK {feature}"));
    let installed = jdk::install::install(
        &downloader,
        &home,
        feature,
        options.jdk_mirror.as_deref(),
        options.strict_mirror,
        &progress,
    )?;

    ui.step(2, 2, "validating the installation");
    let mut record = installed.clone();
    record.source = JdkSource::AndxManaged;
    ui.success(format!(
        "JDK {} installed at {}",
        record.full_version,
        record.home.display()
    ));
    Ok(())
}

fn uninstall(ui: &Ui, opts: &GlobalOptions, version: &str) -> Result<()> {
    let home = home()?;
    let target = home.jdk(version);

    if !target.is_dir() {
        return Err(
            Error::environment(format!("andx has no managed JDK {version}"))
                .why(format!("{} does not exist", target.display()))
                .hint("andx jdk list"),
        );
    }

    if !opts.yes {
        return Err(Error::environment(format!(
            "refusing to delete {} without confirmation",
            target.display()
        ))
        .why("managed JDKs may be shared by several projects")
        .hint(format!("andx jdk uninstall {version} --yes")));
    }

    std::fs::remove_dir_all(&target).map_err(|err| Error::io(&target, err))?;
    ui.success(format!("JDK {version} removed"));
    Ok(())
}
