//! `andx emulator` — list, create and start AVDs.

use crate::android_sdk::{self, Package, SdkRoot, emulator};
use crate::cache::AndxHome;
use crate::cli::{EmulatorCommand, GlobalOptions};
use crate::error::{Error, Result};
use crate::jdk::{self, DetectionContext};
use crate::toolchain;
use crate::ui::Ui;

/// Executes `andx emulator <command>`.
pub fn execute(ui: &Ui, opts: &GlobalOptions, command: EmulatorCommand) -> Result<()> {
    match command {
        EmulatorCommand::List => list(ui),
        EmulatorCommand::Create { name } => create(ui, opts, &name),
        EmulatorCommand::Start { name } => start(ui, opts, &name),
    }
}

fn options(opts: &GlobalOptions, home: &AndxHome) -> Result<toolchain::Options> {
    opts.toolchain_options(home)
}

/// Resolves the SDK, bootstrapping the command-line tools when permitted.
fn resolve_sdk(
    ui: &Ui,
    opts: &GlobalOptions,
    home: &AndxHome,
) -> Result<android_sdk::SdkInstallation> {
    if let Some(root) = android_sdk::env_sdk_root()
        && let Some(cli) = android_sdk::SdkCli::detect(root.path())
    {
        return Ok(android_sdk::SdkInstallation {
            root,
            cli: Some(cli),
            source: android_sdk::SdkSource::Environment,
        });
    }

    let root = SdkRoot::at(home.android_sdk());
    if let Some(cli) = android_sdk::SdkCli::detect(root.path()) {
        return Ok(android_sdk::SdkInstallation {
            root,
            cli: Some(cli),
            source: android_sdk::SdkSource::AndxManaged,
        });
    }

    if !options(opts, home)?.may_install() {
        return Err(
            Error::environment("no Android SDK with command-line tools found")
                .why("avdmanager needs the command-line tools")
                .fixable("downloads them")
                .hint("andx sdk install 37.2"),
        );
    }

    ui.step(1, 2, "downloading Android command-line tools");
    let downloader = options(opts, home)?.downloader(home)?;
    let cli = android_sdk::bootstrap(&downloader, home, &root)?;
    Ok(android_sdk::SdkInstallation {
        root,
        cli: Some(cli),
        source: android_sdk::SdkSource::AndxManaged,
    })
}

fn jdk_home(home: &AndxHome) -> Result<std::path::PathBuf> {
    let context = DetectionContext::from_env(home);
    let found = jdk::detect(&context);
    jdk::select(&found, "system", None)
        .map(|jdk| jdk.home.clone())
        .ok_or_else(|| jdk::unsatisfied_error("system", None, &found))
}

fn list(ui: &Ui) -> Result<()> {
    let home = AndxHome::resolve()?;
    let sdk = resolve_sdk(
        ui,
        &GlobalOptions {
            offline: false,
            no_install: true,
            verbose: false,
            yes: false,
        },
        &home,
    )?;

    let java = jdk_home(&home)?;
    let avds = emulator::list(&sdk, &java, &home.state())?;

    if ui.json() {
        let emulators: Vec<serde_json::Value> = avds
            .iter()
            .map(|avd| serde_json::json!({ "name": avd.name, "target": avd.target }))
            .collect();
        ui.emit_json(&crate::json::success(
            "emulator",
            serde_json::json!({ "avds": emulators }),
        ));
        return Ok(());
    }

    if avds.is_empty() {
        ui.info("no emulators defined");
        ui.info("create one: andx emulator create andx_pixel");
        return Ok(());
    }

    for avd in avds {
        if avd.target.is_empty() {
            ui.result(avd.name);
        } else {
            ui.result(format!("{}  ({})", avd.name, avd.target));
        }
    }
    Ok(())
}

fn create(ui: &Ui, opts: &GlobalOptions, name: &str) -> Result<()> {
    let home = AndxHome::resolve()?;
    let sdk = resolve_sdk(ui, opts, &home)?;
    let java = jdk_home(&home)?;
    let user_home = home.state();

    let options = options(opts, &home)?;
    if !options.may_install() {
        ui.warn("offline: the system image must already be installed");
    }

    let created = emulator::create(
        &sdk,
        name,
        emulator::DEFAULT_API,
        &java,
        &user_home,
        |image: &Package| {
            ui.step(1, 2, format!("installing {}", image.display_name()));
            android_sdk::install_packages(
                &sdk,
                &java,
                &user_home,
                std::slice::from_ref(image),
                &options.proxy,
                true,
                &|message| ui.debug(message),
            )
            .map(|_| ())
        },
    )?;

    ui.success(format!("created emulator {}", created.name));
    ui.info(format!(
        "start it with: andx emulator start {}",
        created.name
    ));
    Ok(())
}

fn start(ui: &Ui, _opts: &GlobalOptions, name: &str) -> Result<()> {
    let home = AndxHome::resolve()?;
    let sdk = resolve_sdk(
        ui,
        &GlobalOptions {
            offline: false,
            no_install: true,
            verbose: false,
            yes: false,
        },
        &home,
    )?;

    let java = jdk_home(&home)?;
    let existing = emulator::list(&sdk, &java, &home.state())?;
    if !existing.iter().any(|avd| avd.name == name) {
        return Err(Error::device(format!("emulator `{name}` does not exist"))
            .why("no AVD has that name")
            .fixable(format!("creates it with: andx emulator create {name}"))
            .hint(format!("andx emulator create {name}")));
    }

    ui.step(1, 2, format!("starting {name}"));
    let adb = sdk.root.adb();
    let device = emulator::start(
        &sdk,
        name,
        &adb,
        &java,
        &home.state(),
        std::time::Duration::from_secs(300),
    )?;

    ui.success(format!("emulator {} is ready", device.serial));
    Ok(())
}
