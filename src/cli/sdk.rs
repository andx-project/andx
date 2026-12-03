//! `andx sdk` — list, install, update and inspect Android SDK components.

use crate::android_sdk::{self, Package, SdkRoot};
use crate::cache::AndxHome;
use crate::cli::{GlobalOptions, SdkCommand};
use crate::config::model::ApiLevel;
use crate::error::{Error, Result};
use crate::jdk::{self, DetectionContext};
use crate::toolchain;
use crate::ui::Ui;

pub fn execute(ui: &Ui, opts: &GlobalOptions, command: SdkCommand) -> Result<()> {
    match command {
        SdkCommand::List => list(ui, opts),
        SdkCommand::Install { api } => install(ui, opts, &api),
        SdkCommand::Update => update(ui, opts),
        SdkCommand::Doctor => doctor(ui, opts),
    }
}

fn home() -> Result<AndxHome> {
    AndxHome::resolve()
}

fn options(opts: &GlobalOptions, home: &AndxHome) -> Result<toolchain::Options> {
    opts.toolchain_options(home)
}

/// A JDK is required by the SDK CLI itself.
fn sdk_jdk(home: &AndxHome) -> Result<std::path::PathBuf> {
    let context = DetectionContext::from_env(home);
    let found = jdk::detect(&context);
    jdk::select(&found, "system", None)
        .map(|jdk| jdk.home.clone())
        .ok_or_else(|| jdk::unsatisfied_error("system", None, &found))
}

fn list(ui: &Ui, _opts: &GlobalOptions) -> Result<()> {
    let home = home()?;
    let candidates = android_sdk::detect(&home);

    if candidates.is_empty() {
        return Err(Error::environment("no Android SDK found")
            .why("andx looked at ANDROID_HOME, ~/Android/Sdk, /opt/android-sdk and ANDX_HOME")
            .fixable("installs the SDK command-line tools automatically")
            .hint("andx build"));
    }

    for candidate in &candidates {
        ui.result(format!("sdk: {}", candidate.label()));
        let summary = android_sdk::installed_summary(&candidate.root);

        ui.result(format!(
            "  platforms:      {}",
            join_or(&summary.platforms, "none")
        ));
        ui.result(format!(
            "  build-tools:    {}",
            join_or(&summary.build_tools, "none")
        ));
        ui.result(format!(
            "  platform-tools: {}",
            if summary.platform_tools {
                "installed"
            } else {
                "missing"
            }
        ));
        ui.result(format!(
            "  emulator:       {}",
            if summary.emulator {
                "installed"
            } else {
                "missing"
            }
        ));
        if !summary.system_images.is_empty() {
            ui.result(format!(
                "  system images:  {}",
                summary.system_images.join(", ")
            ));
        }
        ui.result(format!(
            "  cli:            {}",
            match &candidate.cli {
                Some(android_sdk::SdkCli::Modern(_)) => "android sdk",
                Some(android_sdk::SdkCli::Legacy(_)) => "sdkmanager (deprecated)",
                None => "missing",
            }
        ));
    }

    Ok(())
}

fn install(ui: &Ui, opts: &GlobalOptions, api: &str) -> Result<()> {
    let level = ApiLevel::parse(api).ok_or_else(|| {
        Error::config(format!("`{api}` is not an Android API level"))
            .why("expected a level like 36 or 37.2")
            .hint("andx sdk install 37.2")
    })?;

    let home = home()?;
    let options = options(opts, &home)?;

    let sdk = match android_sdk::select(&android_sdk::detect(&home)).cloned() {
        Some(sdk) if sdk.root.is_bootstrapped() => sdk,
        _ => {
            if !options.may_install() {
                return Err(Error::environment("no bootstrapped Android SDK found")
                    .why("the SDK command-line tools are not installed")
                    .fixable("downloads them automatically")
                    .hint("andx sdk install 37.2"));
            }
            let root = SdkRoot::at(home.android_sdk());
            let downloader = options.downloader(&home)?;
            let cli = android_sdk::bootstrap(&downloader, &home, &root)?;
            ui.success("command-line tools installed");
            android_sdk::SdkInstallation {
                root,
                cli: Some(cli),
                source: android_sdk::SdkSource::AndxManaged,
            }
        }
    };

    let packages = android_sdk::package::packages_for_level(level);
    ui.info(format!(
        "installing {}",
        packages
            .iter()
            .map(Package::display_name)
            .collect::<Vec<_>>()
            .join(", ")
    ));

    let java = sdk_jdk(&home)?;
    let installed =
        android_sdk::install_packages(&sdk, &java, &home.state(), &packages, true, &|message| {
            ui.debug(message)
        })?;

    if installed.is_empty() {
        ui.success(format!("API {level} is already installed"));
    } else {
        ui.success(format!(
            "installed {}",
            installed
                .iter()
                .map(Package::display_name)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    Ok(())
}

fn update(ui: &Ui, opts: &GlobalOptions) -> Result<()> {
    let home = home()?;
    let options = options(opts, &home)?;
    let sdk = android_sdk::select(&android_sdk::detect(&home))
        .cloned()
        .filter(|sdk| sdk.root.is_bootstrapped())
        .ok_or_else(|| {
            Error::environment("no bootstrapped Android SDK found")
                .why("there is nothing to update")
                .hint("andx sdk install 37.2")
        })?;

    if !options.may_install() {
        ui.warn("skipping update (offline or --no-install)");
        return Ok(());
    }

    let cli = sdk.cli.as_ref().expect("checked above");
    let mut spec = match cli {
        android_sdk::SdkCli::Modern(bin) => crate::process::CommandSpec::new(bin)
            .arg(format!("--sdk={}", sdk.root.path().display()))
            .args(["sdk", "update"]),
        android_sdk::SdkCli::Legacy(bin) => crate::process::CommandSpec::new(bin)
            .arg(format!("--sdk_root={}", sdk.root.path().display()))
            .arg("--update"),
    };

    let java = sdk_jdk(&home)?;
    for (key, value) in sdk.root.env_pairs(&java, &home.state()) {
        spec = spec.env(key, value);
    }

    let output = crate::process::run_capture(&spec)?;
    if !output.succeeded() {
        return Err(Error::environment("failed to update the Android SDK")
            .why(
                output
                    .combined()
                    .lines()
                    .rev()
                    .take(8)
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .hint("andx doctor"));
    }

    ui.success("Android SDK updated");
    Ok(())
}

fn doctor(ui: &Ui, _opts: &GlobalOptions) -> Result<()> {
    let home = home()?;
    let candidates = android_sdk::detect(&home);
    let Some(sdk) = android_sdk::select(&candidates) else {
        return Err(Error::environment("no Android SDK found")
            .why("andx looked at ANDROID_HOME, ~/Android/Sdk, /opt/android-sdk and ANDX_HOME")
            .fixable("installs the SDK command-line tools automatically")
            .hint("andx build"));
    };

    let mut failures = 0;

    match &sdk.cli {
        Some(cli) if cli.is_modern() => ui.success("command-line tools: android sdk"),
        Some(_) => {
            ui.warn("command-line tools: sdkmanager is deprecated; updating is recommended");
        }
        None => {
            ui.warn("command-line tools: missing");
            failures += 1;
        }
    }

    let summary = android_sdk::installed_summary(&sdk.root);
    if summary.platforms.is_empty() {
        ui.warn("platforms: none installed");
        failures += 1;
    } else {
        ui.success(format!("platforms: {}", summary.platforms.join(", ")));
    }

    if summary.build_tools.is_empty() {
        ui.warn("build-tools: none installed");
        failures += 1;
    } else {
        ui.success(format!("build-tools: {}", summary.build_tools.join(", ")));
    }

    if summary.platform_tools {
        ui.success("platform-tools: adb present");
    } else {
        ui.warn("platform-tools: adb missing");
        failures += 1;
    }

    let licenses = android_sdk::license::status(&sdk.root);
    if licenses.accepted {
        ui.success("licenses: accepted");
        let optional: Vec<&String> = licenses
            .missing_files
            .iter()
            .filter(|name| !android_sdk::license::REQUIRED_LICENSES.contains(&name.as_str()))
            .collect();
        if !optional.is_empty() {
            ui.debug(format!("optional licenses not accepted: {optional:?}"));
        }
    } else {
        ui.warn(format!(
            "licenses: missing {}",
            licenses.missing_files.join(", ")
        ));
        failures += 1;
    }

    if failures == 0 {
        ui.success("SDK check passed");
        Ok(())
    } else {
        Err(
            Error::environment(format!("SDK check failed ({failures} problem(s))"))
                .why(format!("SDK root: {}", sdk.root.path().display()))
                .fixable("installs missing components")
                .hint("andx sdk install 37.2"),
        )
    }
}

fn join_or(values: &[String], fallback: &str) -> String {
    if values.is_empty() {
        fallback.to_string()
    } else {
        values.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_or_falls_back_when_empty() {
        assert_eq!(join_or(&[], "none"), "none");
        assert_eq!(join_or(&["a".into(), "b".into()], "none"), "a, b");
    }
}
