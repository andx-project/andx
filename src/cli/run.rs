//! `andx run` — build, install and launch on a device or emulator.
//!
//! Device policy (Phase 0 review, conclusions 10 and 11):
//! - exactly one ready device → use it;
//! - several → list them and require `--device <serial>`;
//! - none → offer to create/start an emulator, or explain the options and exit 1.

use crate::android_sdk::adb::{self, Selection};
use crate::android_sdk::{Package, emulator};
use crate::cli::{GlobalOptions, build};
use crate::error::{Error, Result};
use crate::ui::Ui;

/// Name used when andx creates an emulator on the user's behalf.
pub const DEFAULT_AVD: &str = "andx_pixel";

/// Executes `andx run [--device <serial>]`.
pub fn execute(ui: &Ui, opts: &GlobalOptions, device: Option<String>) -> Result<()> {
    let built = build::ensure_and_build(ui, opts, false)?;
    let environment = &built.environment;
    let adb_bin = environment.sdk.root.adb();

    let devices = adb::list_devices(&adb_bin)?;
    let serial = match adb::select_device(&devices, device.as_deref()) {
        Selection::Single(found) => found.serial,
        Selection::Ambiguous(list) => {
            let serials: Vec<String> = list.iter().map(|d| d.serial.clone()).collect();
            return Err(Error::device(format!(
                "{} devices are connected; choose one",
                serials.len()
            ))
            .why(format!("available: {}", serials.join(", ")))
            .hint(format!("andx run --device {}", serials[0])));
        }
        Selection::None => handle_no_device(ui, opts, &built, device.as_deref())?,
    };

    // Guard against a device that vanished between listing and installing.
    adb::ensure_ready(&adb_bin, &serial)?;

    ui.step(1, 3, format!("installing on {serial}"));
    adb::install(&adb_bin, &serial, &built.apk)?;

    let aapt = adb::aapt_binary(environment.sdk.root.path()).ok_or_else(|| {
        Error::environment("aapt is not available")
            .why("no build-tools installation contains aapt")
            .fixable("installs build-tools")
            .hint("andx sdk install 37.2")
    })?;

    let component = adb::launcher_component(&aapt, &built.apk)?;

    ui.step(2, 3, format!("launching {component}"));
    adb::start_activity(&adb_bin, &serial, &component)?;
    ui.success(format!("running on {serial}"));
    Ok(())
}

/// Explains the options when nothing is connected, creating an emulator when allowed.
fn handle_no_device(
    ui: &Ui,
    opts: &GlobalOptions,
    built: &build::Built,
    requested: Option<&str>,
) -> Result<String> {
    if let Some(serial) = requested {
        return Err(Error::device(format!("device `{serial}` is not connected"))
            .why("`adb devices` does not list that serial as ready")
            .hint("andx run"));
    }

    let kvm = emulator::kvm_available();
    let can_create = !opts.offline && !opts.no_install && kvm;

    if !can_create {
        let reason = if !kvm {
            "hardware acceleration (KVM) is not available on this machine"
        } else if opts.offline {
            "andx is offline"
        } else {
            "--no-install was given"
        };

        return Err(Error::device("no Android device detected")
            .why(reason)
            .hint("connect a device with USB debugging, or start an emulator with `andx emulator start <name>`"));
    }

    if !opts.yes {
        return Err(Error::device("no Android device detected")
            .why("no emulator or physical device is connected")
            .fixable("creates and starts an emulator automatically")
            .hint("andx run --yes (or connect a device)"));
    }

    ui.step(1, 4, "no device found; creating an emulator");
    let jdk_home = built.environment.jdk.home.clone();
    let user_home = built.environment.android_user_home.clone();
    let sdk = built.environment.sdk.clone();
    let proxy = built.environment.proxy.clone();

    let existing = emulator::list(&sdk, &jdk_home, &user_home).unwrap_or_default();
    let name = if existing.iter().any(|a| a.name == DEFAULT_AVD) {
        DEFAULT_AVD.to_string()
    } else {
        let created = emulator::create(
            &sdk,
            DEFAULT_AVD,
            emulator::DEFAULT_API,
            &jdk_home,
            &user_home,
            |image: &Package| {
                crate::android_sdk::install_packages(
                    &sdk,
                    &jdk_home,
                    &user_home,
                    std::slice::from_ref(image),
                    &proxy,
                    true,
                    &|message| ui.debug(message),
                )
                .map(|_| ())
            },
        )?;
        ui.success(format!("created emulator {}", created.name));
        created.name
    };

    ui.step(2, 4, format!("starting {name}"));
    let device = emulator::start(
        &sdk,
        &name,
        &built.environment.sdk.root.adb(),
        &jdk_home,
        &user_home,
        std::time::Duration::from_secs(300),
    )?;
    ui.success(format!("emulator {} is ready", device.serial));
    Ok(device.serial)
}
