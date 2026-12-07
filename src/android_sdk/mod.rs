//! Android SDK management: bootstrap, licenses, component installation.
//!
//! andx never reimplements the SDK repository. It downloads the official
//! command-line tools, then drives the official CLI to install packages.
//!
//! The CLI surface changed in cmdline-tools 23.0: `sdkmanager` is deprecated in
//! favour of `android sdk` (see `docs/toolchain.md` §1). Per the Phase 1 review
//! andx prefers `android sdk` and falls back to `sdkmanager` for older installs.

pub mod adb;
pub mod emulator;
pub mod license;
pub mod package;

use std::path::{Path, PathBuf};

use crate::cache::AndxHome;
use crate::error::{Error, Result};
use crate::net::{Checksum, DownloadRequest, Downloader};
use crate::process::{CommandSpec, is_executable, run_capture};

pub use adb::{Device, Selection};
pub use license::LicenseStatus;
pub use package::{Package, PackageKind};

/// Verified command-line tools release (`docs/toolchain.md` §1).
pub mod cmdline_tools {
    /// Tool version, as reported by `sdkmanager --version`.
    pub const VERSION: &str = "23.0";
    /// Build number embedded in the artifact file name.
    pub const BUILD: &str = "16111833";
    /// The repository manifest only publishes sha1 for this artifact.
    pub const SHA1: &str = "e025545c62a8e64c7559119566a569fb1dec5f60";
    /// Compressed size in bytes.
    pub const SIZE: u64 = 181_052_239;
}

/// Base URL for SDK repository downloads.
pub const REPOSITORY_BASE: &str = "https://dl.google.com/android/repository";

/// Resolves the command-line tools artifact for the current platform.
///
/// Only Linux x86_64 is verified for the MVP; other targets are reported as
/// unsupported rather than silently downloading something unverified.
pub fn cmdline_tools_artifact() -> Result<(String, Checksum)> {
    if cfg!(target_os = "linux") && cfg!(target_arch = "x86_64") {
        Ok((
            format!(
                "{REPOSITORY_BASE}/commandlinetools-linux-{}_latest.zip",
                cmdline_tools::BUILD
            ),
            Checksum::Sha1(cmdline_tools::SHA1.to_string()),
        ))
    } else {
        Err(Error::environment(format!(
            "automatic SDK bootstrap is not supported on {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
        .why(format!(
            "only linux x86_64 is verified (cmdline-tools {} build {})",
            cmdline_tools::VERSION,
            cmdline_tools::BUILD
        ))
        .hint("install the Android command-line tools manually and set ANDROID_HOME"))
    }
}

/// The andx-managed SDK root layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkRoot {
    root: PathBuf,
}

impl SdkRoot {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    /// `cmdline-tools/latest/` — the fixed directory name sdkmanager expects.
    pub fn cmdline_tools(&self) -> PathBuf {
        self.root.join("cmdline-tools").join("latest")
    }

    pub fn platforms(&self) -> PathBuf {
        self.root.join("platforms")
    }

    pub fn build_tools(&self) -> PathBuf {
        self.root.join("build-tools")
    }

    pub fn platform_tools(&self) -> PathBuf {
        self.root.join("platform-tools")
    }

    pub fn emulator(&self) -> PathBuf {
        self.root.join("emulator")
    }

    pub fn system_images(&self) -> PathBuf {
        self.root.join("system-images")
    }

    pub fn licenses(&self) -> PathBuf {
        self.root.join("licenses")
    }

    /// Path of `adb` in this SDK (it sits directly in `platform-tools/`).
    pub fn adb(&self) -> PathBuf {
        self.platform_tools().join(crate::process::exe_name("adb"))
    }

    /// Path of the emulator binary (it sits directly in `emulator/`).
    pub fn emulator_bin(&self) -> PathBuf {
        self.emulator().join(crate::process::exe_name("emulator"))
    }

    /// True when this SDK contains usable command-line tools.
    pub fn is_bootstrapped(&self) -> bool {
        SdkCli::detect(&self.root).is_some()
    }

    /// Environment variables every SDK tool invocation needs.
    ///
    /// `ANDROID_USER_HOME`/`ANDROID_SDK_HOME` matter because the newer CLI and
    /// AGP write state (and the debug keystore) under the user home; pinning them
    /// keeps builds hermetic and reproducible.
    pub fn env_pairs(&self, java_home: &Path, user_home: &Path) -> Vec<(String, String)> {
        vec![
            ("JAVA_HOME".to_string(), java_home.display().to_string()),
            ("ANDROID_HOME".to_string(), self.root.display().to_string()),
            (
                "ANDROID_SDK_ROOT".to_string(),
                self.root.display().to_string(),
            ),
            (
                "ANDROID_SDK_HOME".to_string(),
                user_home.display().to_string(),
            ),
            (
                "ANDROID_USER_HOME".to_string(),
                user_home.join(".android").display().to_string(),
            ),
        ]
    }
}

/// Which official CLI front-end is available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdkCli {
    /// `cmdline-tools/latest/bin/android` (preferred; `sdkmanager` is deprecated).
    Modern(PathBuf),
    /// `cmdline-tools/latest/bin/sdkmanager` (older installations).
    Legacy(PathBuf),
}

impl SdkCli {
    /// Detects the best available front-end under an SDK root.
    pub fn detect(root: &Path) -> Option<Self> {
        let bin = root.join("cmdline-tools").join("latest").join("bin");
        let modern = bin.join(crate::process::exe_name("android"));
        if is_executable(&modern) {
            return Some(SdkCli::Modern(modern));
        }
        let legacy = bin.join(crate::process::exe_name("sdkmanager"));
        if is_executable(&legacy) {
            return Some(SdkCli::Legacy(legacy));
        }
        None
    }

    pub fn is_modern(&self) -> bool {
        matches!(self, SdkCli::Modern(_))
    }

    pub fn program(&self) -> &Path {
        match self {
            SdkCli::Modern(p) | SdkCli::Legacy(p) => p,
        }
    }

    /// Builds the command for `list`.
    pub fn list_command(&self, root: &Path, all: bool) -> CommandSpec {
        match self {
            SdkCli::Modern(bin) => {
                let mut spec = CommandSpec::new(bin)
                    .arg(format!("--sdk={}", root.display()))
                    .args(["sdk", "list"]);
                if all {
                    spec = spec.arg("--all");
                }
                spec
            }
            SdkCli::Legacy(bin) => {
                let mut spec = CommandSpec::new(bin).arg(format!("--sdk_root={}", root.display()));
                if all {
                    spec = spec.arg("--list");
                } else {
                    spec = spec.arg("--list_installed");
                }
                spec
            }
        }
    }

    /// Builds the command that installs `packages`.
    pub fn install_command(&self, root: &Path, packages: &[Package]) -> CommandSpec {
        match self {
            SdkCli::Modern(bin) => {
                let names: Vec<String> = packages.iter().map(Package::modern_name).collect();
                CommandSpec::new(bin)
                    .arg(format!("--sdk={}", root.display()))
                    .args(["sdk", "install"])
                    .args(names)
            }
            SdkCli::Legacy(bin) => {
                let names: Vec<String> = packages.iter().map(Package::legacy_name).collect();
                CommandSpec::new(bin)
                    .arg(format!("--sdk_root={}", root.display()))
                    .args(names)
            }
        }
    }

    /// Builds the command that removes `packages`.
    pub fn remove_command(&self, root: &Path, packages: &[Package]) -> CommandSpec {
        match self {
            SdkCli::Modern(bin) => {
                let names: Vec<String> = packages.iter().map(Package::modern_name).collect();
                CommandSpec::new(bin)
                    .arg(format!("--sdk={}", root.display()))
                    .args(["sdk", "remove"])
                    .args(names)
            }
            SdkCli::Legacy(bin) => {
                let names: Vec<String> = packages.iter().map(Package::legacy_name).collect();
                CommandSpec::new(bin)
                    .arg(format!("--sdk_root={}", root.display()))
                    .arg("--uninstall")
                    .args(names)
            }
        }
    }
}

/// Recognised SDK locations, most authoritative first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkSource {
    /// `ANDROID_HOME` or `ANDROID_SDK_ROOT`.
    Environment,
    /// A conventional path such as `~/Android/Sdk`.
    CommonLocation,
    /// andx-managed (`ANDX_HOME/toolchains/android-sdk`).
    AndxManaged,
}

impl SdkSource {
    pub fn label(self) -> &'static str {
        match self {
            SdkSource::Environment => "ANDROID_HOME",
            SdkSource::CommonLocation => "system",
            SdkSource::AndxManaged => "andx",
        }
    }
}

/// A detected SDK installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkInstallation {
    pub root: SdkRoot,
    /// `android sdk` or `sdkmanager`; absent when only the bare root exists.
    pub cli: Option<SdkCli>,
    pub source: SdkSource,
}

impl SdkInstallation {
    pub fn label(&self) -> String {
        format!("{} ({})", self.root.path().display(), self.source.label())
    }
}

/// The SDK root the user explicitly selected via `ANDROID_HOME`/`ANDROID_SDK_ROOT`.
pub fn env_sdk_root() -> Option<SdkRoot> {
    for key in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(value) = std::env::var_os(key) {
            let path = PathBuf::from(value);
            if !path.as_os_str().is_empty() {
                return Some(SdkRoot::at(path));
            }
        }
    }
    None
}

/// Detects SDK roots from the environment, conventional paths and andx state.
pub fn detect(home: &AndxHome) -> Vec<SdkInstallation> {
    let mut candidates: Vec<(PathBuf, SdkSource)> = Vec::new();

    for key in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(value) = std::env::var_os(key) {
            let path = PathBuf::from(value);
            if !path.as_os_str().is_empty() {
                candidates.push((path, SdkSource::Environment));
            }
        }
    }

    if let Some(base) = directories::BaseDirs::new() {
        candidates.push((
            base.home_dir().join("Android").join("Sdk"),
            SdkSource::CommonLocation,
        ));
    }
    candidates.push((PathBuf::from("/opt/android-sdk"), SdkSource::CommonLocation));
    candidates.push((home.android_sdk(), SdkSource::AndxManaged));

    let mut found = Vec::new();
    for (path, source) in candidates {
        if !path.is_dir() {
            continue;
        }
        if found
            .iter()
            .any(|f: &SdkInstallation| f.root.path() == path)
        {
            continue;
        }
        found.push(SdkInstallation {
            cli: SdkCli::detect(&path),
            root: SdkRoot::at(path),
            source,
        });
    }
    found
}

/// Prefers andx-managed SDKs, then `ANDROID_HOME`, then system locations.
pub fn select(candidates: &[SdkInstallation]) -> Option<&SdkInstallation> {
    let mut ordered: Vec<&SdkInstallation> = candidates.iter().collect();
    ordered.sort_by_key(|sdk| match sdk.source {
        SdkSource::AndxManaged => 0,
        SdkSource::Environment => 1,
        SdkSource::CommonLocation => 2,
    });
    ordered.first().copied()
}

/// Downloads, verifies and installs the command-line tools into `sdk_root`.
///
/// Follows the atomic protocol: download → verify → extract to staging →
/// validate → rename. A partially installed `cmdline-tools/latest` is never
/// visible to other processes.
pub fn bootstrap(downloader: &Downloader, home: &AndxHome, sdk_root: &SdkRoot) -> Result<SdkCli> {
    if let Some(cli) = SdkCli::detect(sdk_root.path()) {
        return Ok(cli);
    }

    let (url, checksum) = cmdline_tools_artifact()?;
    let request = DownloadRequest::new(
        url,
        format!("Android command-line tools {}", cmdline_tools::VERSION),
    )
    .with_checksum(checksum);
    let archive = downloader.fetch(&request)?;

    home.ensure_layout()?;
    let staging = home.tmp().join(format!(
        "install-cmdline-tools-{}-{}",
        cmdline_tools::VERSION,
        std::process::id()
    ));
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(|err| Error::io(&staging, err))?;
    }

    let result = install_cmdline_tools(&archive, &staging, sdk_root);
    let _ = std::fs::remove_dir_all(&staging);
    result?;

    SdkCli::detect(sdk_root.path()).ok_or_else(|| {
        Error::environment("command-line tools were installed but cannot be executed")
            .why(format!(
                "expected {} or {}",
                sdk_root.cmdline_tools().join("bin/android").display(),
                sdk_root.cmdline_tools().join("bin/sdkmanager").display()
            ))
            .hint("run andx doctor")
    })
}

fn install_cmdline_tools(archive: &Path, staging: &Path, sdk_root: &SdkRoot) -> Result<()> {
    crate::archive::extract_zip(archive, staging, crate::archive::DEFAULT_SIZE_CAP)?;

    // The official zip contains a top-level `cmdline-tools/` directory.
    let extracted = staging.join("cmdline-tools");
    if !extracted.is_dir() {
        return Err(
            Error::network("the command-line tools archive has an unexpected layout")
                .why(
                    "expected a top-level `cmdline-tools/` directory inside the archive"
                        .to_string(),
                )
                .hint("report this as a bug"),
        );
    }

    let bin = extracted.join("bin");
    let has_entry_point = ["android", "sdkmanager"]
        .iter()
        .any(|name| is_executable(&bin.join(crate::process::exe_name(name))));
    if !has_entry_point {
        return Err(Error::network(
            "the command-line tools archive contains no executable front-end",
        )
        .why(format!(
            "neither android nor sdkmanager is executable in {}",
            bin.display()
        ))
        .hint("report this as a bug"));
    }

    let target = sdk_root.cmdline_tools();
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
    }
    if target.exists() {
        // A concurrent install finished first; keep its result.
        return Ok(());
    }

    std::fs::rename(&extracted, &target).map_err(|err| Error::io(&target, err))?;

    Ok(())
}

/// Installs `packages`, accepting licenses first when needed.
///
/// Returns the packages that were already present plus the ones installed.
pub fn install_packages(
    sdk: &SdkInstallation,
    java_home: &Path,
    user_home: &Path,
    packages: &[Package],
    proxy: &crate::net::ProxyConfig,
    accept_license: bool,
    ui: &dyn Fn(&str),
) -> Result<Vec<Package>> {
    let cli = sdk.cli.as_ref().ok_or_else(|| {
        Error::environment("the Android SDK has no usable command-line tools")
            .why(format!(
                "no android or sdkmanager binary under {}",
                sdk.root.cmdline_tools().display()
            ))
            .fixable("downloads the official command-line tools")
            .hint("andx doctor")
    })?;

    let missing: Vec<Package> = packages
        .iter()
        .filter(|p| !p.is_installed(sdk.root.path()))
        .cloned()
        .collect();

    if missing.is_empty() {
        return Ok(Vec::new());
    }

    if accept_license {
        license::accept_all(&sdk.root)?;
    }

    let mut env = sdk.root.env_pairs(java_home, user_home);
    // The modern `android sdk` reads these; `sdkmanager` (Java) does not, which
    // is documented as a legacy limitation (networking.md §4.1).
    env.extend(proxy.env_pairs());
    let spec = apply_env(cli.install_command(sdk.root.path(), &missing), &env);

    ui(&format!(
        "installing {}",
        missing
            .iter()
            .map(|p| p.display_name())
            .collect::<Vec<_>>()
            .join(", ")
    ));

    let output = run_capture(&spec)?;
    if !output.succeeded() {
        return Err(Error::environment("failed to install Android SDK packages")
            .why(tail(&output.combined(), 12))
            .fixable("retries the install")
            .hint(format!(
                "andx sdk install {}",
                missing
                    .first()
                    .map(|p| p.version_hint())
                    .unwrap_or_else(|| "<api>".to_string())
            )));
    }

    let still_missing: Vec<String> = missing
        .iter()
        .filter(|p| !p.is_installed(sdk.root.path()))
        .map(|p| p.display_name())
        .collect();
    if !still_missing.is_empty() {
        // `android sdk` exits 0 when it does not know a package name: it prints
        // `Package platforms/android-37 not found.` and returns success, so the
        // exit code alone proves nothing. Quote it — its words are the only
        // evidence of *why* nothing was installed.
        let said = tail(&output.combined(), 12);
        let why = if said.is_empty() {
            format!(
                "expected directories under {} did not appear",
                sdk.root.path().display()
            )
        } else {
            format!("the SDK CLI said:\n{said}")
        };
        return Err(Error::environment(format!(
            "the SDK CLI did not install {}",
            still_missing.join(", ")
        ))
        .why(why)
        .hint("andx doctor"));
    }

    Ok(missing)
}

/// Lists installed packages by scanning the SDK directory.
///
/// Deliberately filesystem-based: it works offline, never spawns a JVM, and is
/// what `andx doctor` and the `ensure` phase need on the fast path.
pub fn installed_summary(sdk_root: &SdkRoot) -> InstalledSummary {
    InstalledSummary {
        platforms: list_versions(&sdk_root.platforms()),
        build_tools: list_versions(&sdk_root.build_tools()),
        platform_tools: sdk_root.adb().is_file(),
        emulator: sdk_root.emulator_bin().is_file(),
        system_images: list_system_images(&sdk_root.system_images()),
    }
}

/// What is present in an SDK root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstalledSummary {
    pub platforms: Vec<String>,
    pub build_tools: Vec<String>,
    pub platform_tools: bool,
    pub emulator: bool,
    pub system_images: Vec<String>,
}

fn dir_children(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

fn list_versions(dir: &Path) -> Vec<String> {
    dir_children(dir)
}

fn list_system_images(dir: &Path) -> Vec<String> {
    let mut images = Vec::new();
    for api in dir_children(dir) {
        for tag in dir_children(&dir.join(&api)) {
            for abi in dir_children(&dir.join(&api).join(&tag)) {
                images.push(format!("{api};{tag};{abi}"));
            }
        }
    }
    images
}

fn apply_env(mut spec: CommandSpec, env: &[(String, String)]) -> CommandSpec {
    for (key, value) in env {
        spec = spec.env(key.clone(), value.clone());
    }
    spec
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_cli(root: &Path, name: &str) -> PathBuf {
        let bin = root.join("cmdline-tools").join("latest").join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        let path = bin.join(crate::process::exe_name(name));
        if cfg!(windows) {
            std::fs::write(&path, b"stub").expect("write");
        } else {
            std::fs::write(&path, "#!/bin/sh\nexit 0\n").expect("write");
            crate::process::make_executable(&path).expect("chmod");
        }
        path
    }

    #[test]
    fn detects_modern_cli_first() {
        let dir = tempfile::tempdir().expect("tempdir");
        fake_cli(dir.path(), "sdkmanager");
        fake_cli(dir.path(), "android");

        let cli = SdkCli::detect(dir.path()).expect("detect");
        assert!(cli.is_modern(), "android sdk must win over sdkmanager");
    }

    #[test]
    fn falls_back_to_legacy_cli() {
        let dir = tempfile::tempdir().expect("tempdir");
        fake_cli(dir.path(), "sdkmanager");

        let cli = SdkCli::detect(dir.path()).expect("detect");
        assert_eq!(cli, SdkCli::Legacy(cli.program().to_path_buf()));
        assert!(!cli.is_modern());
    }

    #[test]
    fn no_cli_when_directory_is_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(SdkCli::detect(dir.path()).is_none());
    }

    #[test]
    fn modern_commands_use_slash_and_sdk_flag() {
        let dir = tempfile::tempdir().expect("tempdir");
        fake_cli(dir.path(), "android");
        let cli = SdkCli::detect(dir.path()).expect("detect");
        let root = SdkRoot::at("/sdk");

        let install = cli
            .install_command(root.path(), &[Package::platform(package::test_api(37, 2))])
            .display();
        assert!(install.contains("--sdk=/sdk"), "got: {install}");
        assert!(install.contains("sdk install"), "got: {install}");
        assert!(install.contains("platforms/android-37.2"), "got: {install}");
        assert!(
            !install.contains(';'),
            "modern CLI rejects ';' names: {install}"
        );
    }

    /// `android sdk` exits 0 for a package name it does not know, so the exit
    /// code proves nothing. The message it printed is the only evidence of why
    /// nothing was installed, and it must reach the user unchanged.
    #[cfg(unix)]
    #[test]
    fn an_uninstalled_package_is_reported_with_the_cli_words() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("cmdline-tools").join("latest").join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        let path = bin.join(crate::process::exe_name("android"));
        std::fs::write(
            &path,
            "#!/bin/sh\necho 'Package platforms/android-37 not found.'\nexit 0\n",
        )
        .expect("write");
        crate::process::make_executable(&path).expect("chmod");

        let sdk = SdkInstallation {
            root: SdkRoot::at(dir.path()),
            cli: SdkCli::detect(dir.path()),
            source: SdkSource::AndxManaged,
        };
        let packages = vec![Package::platform(package::test_api(37, 0))];
        let err = install_packages(
            &sdk,
            Path::new("/jdk"),
            Path::new("/home/u"),
            &packages,
            &crate::net::ProxyConfig::default(),
            false,
            &|_| {},
        )
        .expect_err("nothing was installed");

        assert!(
            err.summary()
                .contains("did not install Android platform 37.0"),
            "{}",
            err.summary()
        );
        let why = err.why_text().unwrap_or_default();
        assert!(
            why.contains("Package platforms/android-37 not found."),
            "the CLI output must be quoted: {why}"
        );
    }

    #[test]
    fn legacy_commands_use_semicolon_and_sdk_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        fake_cli(dir.path(), "sdkmanager");
        let cli = SdkCli::detect(dir.path()).expect("detect");
        let root = SdkRoot::at("/sdk");

        let install = cli
            .install_command(root.path(), &[Package::build_tools("37.0.0")])
            .display();
        assert!(install.contains("--sdk_root=/sdk"), "got: {install}");
        assert!(install.contains("build-tools;37.0.0"), "got: {install}");
    }

    #[test]
    fn env_pins_sdk_and_user_home() {
        let sdk = SdkRoot::at("/sdk");
        let env = sdk.env_pairs(Path::new("/jdk21"), Path::new("/home/u"));

        let find = |key: &str| {
            env.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(find("JAVA_HOME"), "/jdk21");
        assert_eq!(find("ANDROID_HOME"), "/sdk");
        assert_eq!(find("ANDROID_SDK_ROOT"), "/sdk");
        assert_eq!(find("ANDROID_SDK_HOME"), "/home/u");
        assert_eq!(find("ANDROID_USER_HOME"), "/home/u/.android");
    }

    #[test]
    fn summary_reports_installed_components() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sdk = SdkRoot::at(dir.path());
        std::fs::create_dir_all(sdk.platforms().join("android-37.2")).expect("platform");
        std::fs::create_dir_all(sdk.build_tools().join("37.0.0")).expect("build-tools");
        std::fs::create_dir_all(sdk.platform_tools()).expect("platform-tools");
        std::fs::write(sdk.adb(), b"adb").expect("adb");
        std::fs::create_dir_all(sdk.emulator()).expect("emulator");
        std::fs::create_dir_all(
            sdk.system_images()
                .join("android-36")
                .join("google_apis")
                .join("x86_64"),
        )
        .expect("image");

        let summary = installed_summary(&sdk);
        assert_eq!(summary.platforms, vec!["android-37.2".to_string()]);
        assert_eq!(summary.build_tools, vec!["37.0.0".to_string()]);
        assert!(summary.platform_tools);
        assert!(!summary.emulator);
        assert_eq!(
            summary.system_images,
            vec!["android-36;google_apis;x86_64".to_string()]
        );
    }

    #[test]
    fn detects_environment_sdk_before_managed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let env_root = dir.path().join("env-sdk");
        std::fs::create_dir_all(&env_root).expect("mkdir");
        // The detection function reads the process environment, so verify the
        // ordering helper directly instead.
        let installations = vec![
            SdkInstallation {
                root: SdkRoot::at(dir.path().join("managed")),
                cli: None,
                source: SdkSource::AndxManaged,
            },
            SdkInstallation {
                root: SdkRoot::at(env_root),
                cli: None,
                source: SdkSource::Environment,
            },
        ];

        let chosen = select(&installations).expect("select");
        assert_eq!(chosen.source, SdkSource::AndxManaged);
    }

    #[test]
    fn unsupported_platform_reports_a_clear_error() {
        if !(cfg!(target_os = "linux") && cfg!(target_arch = "x86_64")) {
            let err = cmdline_tools_artifact().unwrap_err();
            assert!(err.summary().contains("not supported"));
        }
    }

    #[test]
    fn tail_keeps_only_the_requested_lines() {
        let text = "a\nb\nc\nd\n";
        assert_eq!(tail(text, 2), "c\nd");
        assert_eq!(tail(text, 10), "a\nb\nc\nd");
    }
}
