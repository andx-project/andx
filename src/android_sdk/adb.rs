//! `adb` and `aapt` wrappers.
//!
//! Only the operations andx needs: list devices, install an APK, read the
//! launcher component out of an APK, and start it. andx never reimplements adb
//! (`docs/architecture.md` §2).

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::process::{CommandSpec, run_capture};

/// One device reported by `adb devices`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub serial: String,
    /// `device`, `offline`, `unauthorized`, …
    pub state: String,
}

impl Device {
    /// True when the device is ready to receive installs.
    pub fn is_ready(&self) -> bool {
        self.state == "device"
    }

    pub fn is_emulator(&self) -> bool {
        self.serial.starts_with("emulator-")
    }
}

/// Parses `adb devices` output.
pub fn parse_devices(output: &str) -> Vec<Device> {
    output
        .lines()
        .skip(1) // "List of devices attached"
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('*') {
                return None;
            }
            let mut parts = line.split_whitespace();
            let serial = parts.next()?.to_string();
            let state = parts.next()?.to_string();
            Some(Device { serial, state })
        })
        .collect()
}

/// Device selection outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Exactly one usable device.
    Single(Device),
    /// Several usable devices; the user must choose.
    Ambiguous(Vec<Device>),
    /// Nothing usable.
    None,
}

/// Selects a device from an explicit serial or the discovered list.
///
/// With multiple ready devices and no `--device`, andx refuses to guess: installing
/// onto the wrong device is harder to explain than asking for a serial.
pub fn select_device(devices: &[Device], requested: Option<&str>) -> Selection {
    if let Some(serial) = requested {
        return match devices.iter().find(|d| d.serial == serial) {
            Some(device) if device.is_ready() => Selection::Single(device.clone()),
            Some(_) => Selection::None,
            None => Selection::None,
        };
    }

    let ready: Vec<Device> = devices.iter().filter(|d| d.is_ready()).cloned().collect();

    match ready.len() {
        0 => Selection::None,
        1 => Selection::Single(ready.into_iter().next().expect("len checked")),
        _ => Selection::Ambiguous(ready),
    }
}

/// Lists devices via `adb devices`.
pub fn list_devices(adb: &Path) -> Result<Vec<Device>> {
    let output = run_capture(&CommandSpec::new(adb).args(["devices"]))?;
    if !output.succeeded() {
        return Err(Error::device("`adb devices` failed")
            .why(output.combined().trim().to_string())
            .hint("check that adb is installed: andx sdk doctor"));
    }
    Ok(parse_devices(&output.stdout))
}

/// Asks adb for a device's live state (`device`, `offline`, `unauthorized`).
///
/// `adb devices` can still list a device that just disappeared, so the state is
/// re-checked before andx relies on it.
pub fn get_state(adb: &Path, serial: &str) -> Result<String> {
    let output = run_capture(&CommandSpec::new(adb).args(["-s", serial, "get-state"]))?;
    if output.succeeded() {
        Ok(output.stdout.trim().to_string())
    } else {
        Ok(String::from("offline"))
    }
}

/// Verifies a device is reachable before installing anything on it.
pub fn ensure_ready(adb: &Path, serial: &str) -> Result<()> {
    let state = get_state(adb, serial)?;
    if state == "device" {
        return Ok(());
    }

    Err(
        Error::device(format!("device `{serial}` is not ready ({state})"))
            .why("adb still lists the device, but it is not accepting commands")
            .hint("reconnect the device, or run andx run again once it is back"),
    )
}

/// Installs `apk` on `serial`.
pub fn install(adb: &Path, serial: &str, apk: &Path) -> Result<()> {
    let output = run_capture(
        &CommandSpec::new(adb)
            .args(["-s", serial, "install", "-r", "-t"])
            .arg(apk),
    )?;

    // adb exits 0 even for some failures; the "Success" marker is authoritative.
    if output.succeeded() && output.stdout.contains("Success") {
        return Ok(());
    }

    Err(Error::device("failed to install the APK")
        .why(tail(&output.combined(), 8))
        .hint("check available storage and that the device is unlocked"))
}

/// Starts the launcher activity on `serial`.
pub fn start_activity(adb: &Path, serial: &str, component: &str) -> Result<()> {
    let output = run_capture(
        &CommandSpec::new(adb).args(["-s", serial, "shell", "am", "start", "-n", component]),
    )?;

    if output.succeeded() && !output.combined().contains("Error") {
        return Ok(());
    }

    Err(Error::device("failed to start the application")
        .why(tail(&output.combined(), 6))
        .hint("check the device log: adb logcat"))
}

/// Waits until `serial` has finished booting.
pub fn wait_for_boot(adb: &Path, serial: &str, timeout: std::time::Duration) -> Result<()> {
    let deadline = std::time::Instant::now() + timeout;

    run_capture(&CommandSpec::new(adb).args(["-s", serial, "wait-for-device"]))?;

    while std::time::Instant::now() < deadline {
        let output = run_capture(&CommandSpec::new(adb).args([
            "-s",
            serial,
            "shell",
            "getprop",
            "sys.boot_completed",
        ]))?;
        if output.stdout.trim() == "1" {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    Err(Error::device("the emulator did not finish booting")
        .why(format!("timed out after {}s", timeout.as_secs()))
        .hint("increase the timeout or start the emulator manually"))
}

/// Installed build-tools version directories, newest last.
fn build_tools_dirs(sdk_root: &Path) -> Vec<PathBuf> {
    let build_tools = sdk_root.join("build-tools");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&build_tools)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();

    // Newest version last: sort by the numeric components of the directory name.
    versions.sort_by_key(|path| {
        path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
            .split('.')
            .filter_map(|part| part.parse::<u32>().ok())
            .collect::<Vec<u32>>()
    });
    versions
}

/// Locates `aapt` in the newest installed build-tools.
pub fn aapt_binary(sdk_root: &Path) -> Option<PathBuf> {
    // build-tools places its binaries directly in the version directory
    // (`build-tools/37.0.0/aapt`), not under a `bin/` subdirectory.
    for dir in build_tools_dirs(sdk_root).iter().rev() {
        for name in ["aapt", "aapt2"] {
            let candidate = dir.join(crate::process::exe_name(name));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Locates `apksigner` in the newest installed build-tools.
///
/// Release builds are only accepted after this tool confirms the signature;
/// a filename is not evidence (`docs/security.md` §3).
pub fn apksigner_binary(sdk_root: &Path) -> Option<PathBuf> {
    build_tools_dirs(sdk_root)
        .iter()
        .rev()
        .map(|dir| dir.join(crate::process::exe_name("apksigner")))
        .find(|candidate| candidate.is_file())
}

/// Reads the launcher component (`package/activity`) from an APK.
///
/// Resolving it from the APK instead of hardcoding `MainActivity` keeps
/// `andx run` working after the user renames or moves the activity.
pub fn launcher_component(aapt: &Path, apk: &Path) -> Result<String> {
    let output = run_capture(&CommandSpec::new(aapt).args(["dump", "badging"]).arg(apk))?;

    if !output.succeeded() {
        return Err(Error::device("cannot read the APK manifest")
            .why(tail(&output.combined(), 6))
            .hint("rebuild the app: andx build"));
    }

    parse_launcher_component(&output.stdout).ok_or_else(|| {
        Error::device("the APK declares no launcher activity")
            .why("aapt reported no `launchable-activity` line")
            .hint("add a MAIN/LAUNCHER intent-filter to your activity")
    })
}

/// Extracts the launchable component from `aapt dump badging` output.
pub fn parse_launcher_component(badging: &str) -> Option<String> {
    let header = badging
        .lines()
        .find(|line| line.starts_with("launchable-activity:"))?;

    let name = header
        .split("name='")
        .nth(1)?
        .split('\'')
        .next()?
        .to_string();

    let package = badging
        .lines()
        .find(|line| line.starts_with("package:"))?
        .split("name='")
        .nth(1)?
        .split('\'')
        .next()?
        .to_string();

    Some(format!("{package}/{name}"))
}

/// Parses the package name from `aapt dump badging` output.
pub fn parse_package(badging: &str) -> Option<String> {
    badging
        .lines()
        .find(|line| line.starts_with("package:"))?
        .split("name='")
        .nth(1)?
        .split('\'')
        .next()
        .map(str::to_string)
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICES: &str = "List of devices attached\n\
emulator-5554\tdevice\n\
R58M12345\tunauthorized\n\
\n";

    #[test]
    fn finds_aapt_directly_in_the_build_tools_version_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sdk = dir.path();
        // Real layout: build-tools/<version>/aapt, with no bin/ subdirectory.
        for version in ["36.0.0", "37.0.0"] {
            let layout = sdk.join("build-tools").join(version);
            std::fs::create_dir_all(&layout).expect("mkdir");
            std::fs::write(layout.join(crate::process::exe_name("aapt")), b"aapt").expect("write");
        }

        let found = aapt_binary(sdk).expect("aapt should be found");
        assert_eq!(
            found,
            sdk.join("build-tools")
                .join("37.0.0")
                .join(crate::process::exe_name("aapt")),
            "the newest build-tools version must win"
        );
    }

    #[test]
    fn falls_back_to_aapt2_when_aapt_is_missing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let layout = dir.path().join("build-tools").join("37.0.0");
        std::fs::create_dir_all(&layout).expect("mkdir");
        std::fs::write(layout.join(crate::process::exe_name("aapt2")), b"aapt2").expect("write");

        let found = aapt_binary(dir.path()).expect("aapt2 should be used");
        assert!(found.ends_with(crate::process::exe_name("aapt2")));
    }

    #[test]
    fn finds_apksigner_in_the_newest_build_tools() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sdk = dir.path();
        for version in ["35.0.0", "36.0.0"] {
            let layout = sdk.join("build-tools").join(version);
            std::fs::create_dir_all(&layout).expect("mkdir");
            std::fs::write(layout.join(crate::process::exe_name("apksigner")), b"x")
                .expect("write");
        }

        let found = apksigner_binary(sdk).expect("apksigner should be found");
        assert!(found.ends_with("36.0.0/apksigner") || found.ends_with("36.0.0\\apksigner"));
    }

    #[test]
    fn no_build_tools_means_no_apksigner() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(apksigner_binary(dir.path()).is_none());
    }

    #[test]
    fn no_build_tools_means_no_aapt() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(aapt_binary(dir.path()).is_none());
    }

    #[test]
    fn parses_device_list() {
        let devices = parse_devices(DEVICES);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].serial, "emulator-5554");
        assert!(devices[0].is_ready());
        assert!(devices[0].is_emulator());
        assert_eq!(devices[1].state, "unauthorized");
        assert!(!devices[1].is_ready());
    }

    #[test]
    fn empty_device_list_is_parsed() {
        assert!(parse_devices("List of devices attached\n").is_empty());
        assert!(parse_devices("").is_empty());
    }

    #[test]
    fn single_ready_device_is_selected() {
        let devices = parse_devices(DEVICES);
        match select_device(&devices, None) {
            Selection::Single(device) => assert_eq!(device.serial, "emulator-5554"),
            other => panic!("expected a single device, got {other:?}"),
        }
    }

    #[test]
    fn multiple_ready_devices_are_ambiguous() {
        let devices =
            parse_devices("List of devices attached\nemulator-5554\tdevice\naaa\tdevice\n");
        match select_device(&devices, None) {
            Selection::Ambiguous(list) => assert_eq!(list.len(), 2),
            other => panic!("expected ambiguity, got {other:?}"),
        }
    }

    #[test]
    fn explicit_serial_wins() {
        let devices =
            parse_devices("List of devices attached\nemulator-5554\tdevice\naaa\tdevice\n");
        match select_device(&devices, Some("aaa")) {
            Selection::Single(device) => assert_eq!(device.serial, "aaa"),
            other => panic!("expected the requested device, got {other:?}"),
        }
    }

    #[test]
    fn unauthorized_devices_are_not_selectable() {
        let devices = parse_devices("List of devices attached\nR58M12345\tunauthorized\n");
        assert_eq!(select_device(&devices, None), Selection::None);
        assert_eq!(select_device(&devices, Some("R58M12345")), Selection::None);
    }

    #[test]
    fn unknown_serial_selects_nothing() {
        let devices = parse_devices(DEVICES);
        assert_eq!(select_device(&devices, Some("nope")), Selection::None);
    }

    #[test]
    fn parses_launcher_component_from_real_badging() {
        let badging = "package: name='com.example.hello' versionCode='1' versionName='1.0'\n\
sdkVersion:'24'\n\
targetSdkVersion:'37'\n\
launchable-activity: name='com.example.hello.MainActivity'  label='' icon=''\n";

        assert_eq!(
            launcher_component_from_text(badging),
            Some("com.example.hello/com.example.hello.MainActivity".to_string())
        );
        assert_eq!(parse_package(badging).as_deref(), Some("com.example.hello"));
    }

    #[test]
    fn apk_without_launcher_activity_is_detected() {
        let badging = "package: name='com.example.hello' versionCode='1'\n";
        assert_eq!(launcher_component_from_text(badging), None);
    }

    fn launcher_component_from_text(text: &str) -> Option<String> {
        parse_launcher_component(text)
    }
}
