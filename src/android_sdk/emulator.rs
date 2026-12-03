//! AVD management through `avdmanager` and `emulator`.
//!
//! Phase 1 only needs enough to make `andx run` viable on a clean machine: list
//! AVDs, create one (installing its system image), start it and wait for boot.

use std::path::{Path, PathBuf};

use crate::android_sdk::adb::{self, Device};
use crate::android_sdk::{Package, SdkInstallation};
use crate::error::{Error, Result};
use crate::process::{CommandSpec, is_executable, run_capture, tool_in};

/// System image used by `andx emulator create`.
pub const DEFAULT_API: &str = "android-36";
/// Tag of the default system image.
pub const DEFAULT_TAG: &str = "google_apis";
/// ABI of the default system image.
pub const DEFAULT_ABI: &str = "x86_64";

/// True when a graphical display is available for the emulator window.
pub fn has_display() -> bool {
    if cfg!(target_os = "linux") {
        std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
    } else {
        true
    }
}

/// True when the host can run hardware-accelerated emulators.
pub fn kvm_available() -> bool {
    if cfg!(target_os = "linux") {
        Path::new("/dev/kvm").exists()
    } else {
        // macOS uses Hypervisor.framework; Windows uses WHPX. Both are assumed
        // present unless the emulator itself reports otherwise.
        true
    }
}

/// A discovered AVD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Avd {
    pub name: String,
    /// Target, e.g. `android-36`.
    pub target: String,
}

/// Parses `avdmanager list avd` output.
///
/// The tool prints a human-oriented table; only `Name:` and `Target:` matter.
pub fn parse_avd_list(output: &str) -> Vec<Avd> {
    let mut avds = Vec::new();
    let mut current: Option<String> = None;

    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix("Name:") {
            if let Some(previous) = current.take() {
                avds.push(Avd {
                    name: previous,
                    target: String::new(),
                });
            }
            current = Some(name.trim().to_string());
        } else if let Some(target) = trimmed.strip_prefix("Target:") {
            if let Some(name) = current.take() {
                avds.push(Avd {
                    name,
                    target: target.trim().to_string(),
                });
            }
        } else if let Some(target) = trimmed.strip_prefix("Based on:") {
            // Older layouts print `Based on: ... (API level 36)`.
            if let Some(last) = avds.last_mut()
                && last.target.is_empty()
            {
                last.target = target.trim().to_string();
            }
        }
    }

    if let Some(name) = current {
        avds.push(Avd {
            name,
            target: String::new(),
        });
    }

    avds
}

/// Path of `avdmanager` for this SDK.
pub fn avdmanager(sdk: &SdkInstallation) -> Result<PathBuf> {
    let path = tool_in(&sdk.root.cmdline_tools(), "avdmanager");
    if is_executable(&path) {
        Ok(path)
    } else {
        Err(Error::environment("avdmanager is not available")
            .why(format!("{} is missing", path.display()))
            .fixable("installs the command-line tools")
            .hint("andx sdk install 37.2"))
    }
}

/// Lists AVDs known to the SDK.
///
/// avdmanager resolves `~/.android/avd` from the JVM's `user.home`, so the SDK
/// environment (notably `ANDROID_USER_HOME`) must be injected or andx would look
/// in the wrong directory than the one `create` used.
pub fn list(sdk: &SdkInstallation, java_home: &Path, android_user_home: &Path) -> Result<Vec<Avd>> {
    let spec = with_env(
        CommandSpec::new(avdmanager(sdk)?).args(["list", "avd"]),
        sdk,
        java_home,
        android_user_home,
    );
    let output = run_capture(&spec)?;
    if !output.succeeded() {
        return Err(Error::device("failed to list AVDs")
            .why(output.combined().trim().to_string())
            .hint("andx doctor"));
    }
    Ok(parse_avd_list(&output.stdout))
}

/// Creates an AVD, installing the system image first if needed.
pub fn create(
    sdk: &SdkInstallation,
    name: &str,
    api: &str,
    java_home: &Path,
    android_user_home: &Path,
    install_image: impl Fn(&Package) -> Result<()>,
) -> Result<Avd> {
    let image = Package::system_image(api, DEFAULT_TAG, DEFAULT_ABI);

    if !image.is_installed(sdk.root.path()) {
        install_image(&image)?;
    }

    let spec = CommandSpec::new(avdmanager(sdk)?)
        .args(["create", "avd", "-n", name, "-k"])
        .arg(image.legacy_name())
        .args(["-d", "pixel_6", "--force"]);

    let spec = with_env(spec, sdk, java_home, android_user_home);

    // avdmanager asks "Do you wish to create a custom hardware profile?".
    let output = run_with_input(&spec, "no\n")?;
    if !output.succeeded() {
        return Err(Error::device("failed to create the emulator")
            .why(tail(&output.combined(), 8))
            .hint("andx emulator list"));
    }

    Ok(Avd {
        name: name.to_string(),
        target: api.to_string(),
    })
}

/// Starts an AVD in the background and waits for it to finish booting.
pub fn start(
    sdk: &SdkInstallation,
    name: &str,
    adb_bin: &Path,
    java_home: &Path,
    android_user_home: &Path,
    timeout: std::time::Duration,
) -> Result<Device> {
    if !kvm_available() {
        return Err(Error::device("hardware acceleration (KVM) is not available")
            .why("/dev/kvm is missing, so the emulator cannot start")
            .hint("enable virtualization, or connect a physical device and use andx run --device <serial>"));
    }

    let emulator = sdk.root.emulator_bin();
    if !is_executable(&emulator) {
        return Err(Error::environment("the emulator is not installed")
            .why(format!("{} is missing", emulator.display()))
            .fixable("installs it")
            .hint("andx sdk install 37.2"));
    }

    let mut command = std::process::Command::new(&emulator);
    command
        .args(["-avd", name])
        .args(["-no-audio", "-no-boot-anim"]);

    // Without a display (SSH, CI, containers) the emulator needs -no-window or
    // it exits immediately trying to open a surface.
    if !has_display() {
        command.arg("-no-window");
    }

    // Keep the emulator's output: discarding it turns "exits with 127" (a
    // missing shared library, usually) into an unexplainable failure.
    let log_path = std::env::temp_dir().join(format!("andx-emulator-{name}.log"));
    command.stdin(std::process::Stdio::null());
    match (
        std::fs::File::create(&log_path),
        std::fs::File::create(&log_path),
    ) {
        (Ok(out), Ok(err)) => {
            command.stdout(std::process::Stdio::from(out));
            command.stderr(std::process::Stdio::from(err));
        }
        _ => {
            command.stdout(std::process::Stdio::null());
            command.stderr(std::process::Stdio::null());
        }
    }
    for (key, value) in sdk.root.env_pairs(java_home, android_user_home) {
        command.env(key, value);
    }

    // The emulator binary may still be open for writing right after an install.
    let mut child = crate::process::with_exec_retry(|| command.spawn()).map_err(|err| {
        Error::device("failed to start the emulator")
            .why(err.to_string())
            .caused_by(err)
    })?;

    // Give the emulator a moment to register with adb.
    std::thread::sleep(std::time::Duration::from_secs(2));

    if let Some(status) = child
        .try_wait()
        .map_err(|err| Error::device("emulator process error").caused_by(err))?
        && !status.success()
    {
        let detail = std::fs::read_to_string(&log_path)
            .map(|text| tail(&text, 8))
            .unwrap_or_default();
        let why = if detail.is_empty() {
            format!("exit status: {status}")
        } else {
            format!("exit status: {status}\n{detail}")
        };
        return Err(Error::device("the emulator exited immediately")
            .why(why)
            .hint(format!("emulator output: {}", log_path.display())));
    }

    let serial = wait_for_emulator_serial(adb_bin, timeout)?;
    adb::wait_for_boot(adb_bin, &serial, timeout)?;

    Ok(Device {
        serial,
        state: "device".to_string(),
    })
}

/// Polls `adb devices` until an emulator appears.
fn wait_for_emulator_serial(adb_bin: &Path, timeout: std::time::Duration) -> Result<String> {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if let Ok(devices) = adb::list_devices(adb_bin)
            && let Some(device) = devices.iter().find(|d| d.is_emulator() && d.is_ready())
        {
            return Ok(device.serial.clone());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    Err(Error::device("the emulator did not register with adb")
        .why(format!("timed out after {}s", timeout.as_secs()))
        .hint("check that adb is on PATH and the emulator started"))
}

fn with_env(
    mut spec: CommandSpec,
    sdk: &SdkInstallation,
    java_home: &Path,
    android_user_home: &Path,
) -> CommandSpec {
    for (key, value) in sdk.root.env_pairs(java_home, android_user_home) {
        spec = spec.env(key, value);
    }
    spec
}

/// Runs a captured command feeding `input` to stdin.
fn run_with_input(spec: &CommandSpec, input: &str) -> Result<crate::process::Output> {
    use std::io::Write;

    let (program, args, envs) = spec.parts();
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }

    let mut child = crate::process::with_exec_retry(|| command.spawn()).map_err(|err| {
        Error::environment("failed to run the SDK tool")
            .why(err.to_string())
            .caused_by(err)
    })?;

    if let Some(stdin) = child.stdin.as_mut() {
        let _ = stdin.write_all(input.as_bytes());
    }

    let output = child.wait_with_output().map_err(|err| {
        Error::environment("failed to run the SDK tool")
            .why(err.to_string())
            .caused_by(err)
    })?;

    Ok(crate::process::Output {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        command: spec.display(),
    })
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"
Available Android Virtual Devices:
    Name: pixel_api_36
  Device: pixel_6 (Google)
         (no skin provided)
    Path: /home/u/.android/avd/pixel_api_36.avd
  Target: android-36 (Google APIs)
    Tag/ABI: google_apis/x86_64
  Sdcard: 512M
---------
    Name: old_avd
  Target: android-30 (Google APIs)
"#;

    #[test]
    fn parses_avd_list() {
        let avds = parse_avd_list(LIST);
        assert_eq!(avds.len(), 2);
        assert_eq!(avds[0].name, "pixel_api_36");
        assert_eq!(avds[0].target, "android-36 (Google APIs)");
        assert_eq!(avds[1].name, "old_avd");
        assert_eq!(avds[1].target, "android-30 (Google APIs)");
    }

    #[test]
    fn empty_avd_list_is_parsed() {
        assert!(parse_avd_list("Available Android Virtual Devices:\n").is_empty());
    }

    #[test]
    fn name_without_target_is_still_listed() {
        let avds = parse_avd_list("    Name: lonely\n");
        assert_eq!(avds.len(), 1);
        assert_eq!(avds[0].name, "lonely");
        assert!(avds[0].target.is_empty());
    }

    #[test]
    fn display_detection_does_not_panic() {
        let _ = has_display();
        let _ = kvm_available();
    }

    #[test]
    fn default_image_matches_the_verified_components() {
        let image = Package::system_image(DEFAULT_API, DEFAULT_TAG, DEFAULT_ABI);
        assert_eq!(
            image.legacy_name(),
            "system-images;android-36;google_apis;x86_64"
        );
    }
}
