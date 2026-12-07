//! SDK package naming.
//!
//! The two CLI front-ends disagree on separators: `sdkmanager` uses
//! `platforms;android-36` while `android sdk` only accepts
//! `platforms/android-36` (verified in the Phase 1 experiment). Users never see
//! either form — they ask for an API level.

use std::path::{Path, PathBuf};

use crate::config::model::{AndxManifest, ApiLevel};

/// Package families andx knows how to install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageKind {
    Platform,
    BuildTools,
    PlatformTools,
    Emulator,
    SystemImage,
}

impl PackageKind {
    /// Directory name under the SDK root (also the modern CLI prefix).
    fn dir(self) -> &'static str {
        match self {
            PackageKind::Platform => "platforms",
            PackageKind::BuildTools => "build-tools",
            PackageKind::PlatformTools => "platform-tools",
            PackageKind::Emulator => "emulator",
            PackageKind::SystemImage => "system-images",
        }
    }

    fn has_version_suffix(self) -> bool {
        matches!(
            self,
            PackageKind::Platform | PackageKind::BuildTools | PackageKind::SystemImage
        )
    }
}

/// One SDK package, e.g. `platforms;android-37.2`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    kind: PackageKind,
    name: String,
}

impl Package {
    fn new(kind: PackageKind, name: impl Into<String>) -> Self {
        Self {
            kind,
            name: name.into(),
        }
    }

    /// `platforms;android-37.2` — the legacy `sdkmanager` spelling.
    pub fn platform(api: ApiLevel) -> Self {
        Package::new(
            PackageKind::Platform,
            api.platform_package().replace("platforms;", ""),
        )
    }

    /// `build-tools;37.0.0`
    pub fn build_tools(version: impl Into<String>) -> Self {
        Package::new(PackageKind::BuildTools, version)
    }

    /// `platform-tools` (adb, fastboot)
    pub fn platform_tools() -> Self {
        Package::new(PackageKind::PlatformTools, "")
    }

    /// `emulator`
    pub fn emulator() -> Self {
        Package::new(PackageKind::Emulator, "")
    }

    /// `system-images;android-36;google_apis;x86_64`
    pub fn system_image(api: &str, tag: &str, abi: &str) -> Self {
        Package::new(PackageKind::SystemImage, format!("{api};{tag};{abi}"))
    }

    pub fn kind(&self) -> PackageKind {
        self.kind
    }

    /// Raw package name without the family prefix, e.g. `android-37.0`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Name as the legacy CLI expects it.
    pub fn legacy_name(&self) -> String {
        if self.kind.has_version_suffix() {
            format!("{};{}", self.kind.dir(), self.name)
        } else {
            self.kind.dir().to_string()
        }
    }

    /// Name as `android sdk` expects it (slash-separated, no `;`).
    pub fn modern_name(&self) -> String {
        if self.kind.has_version_suffix() {
            format!("{}/{}", self.kind.dir(), self.name.replace(';', "/"))
        } else {
            self.kind.dir().to_string()
        }
    }

    /// Human-facing name used in progress and error messages.
    pub fn display_name(&self) -> String {
        match self.kind {
            PackageKind::Platform => {
                format!("Android platform {}", self.name.replace("android-", ""))
            }
            PackageKind::BuildTools => format!("build-tools {}", self.name),
            PackageKind::PlatformTools => "platform-tools".to_string(),
            PackageKind::Emulator => "emulator".to_string(),
            PackageKind::SystemImage => format!("system image {}", self.name.replace(';', "/")),
        }
    }

    /// Short value used in "run andx sdk install <x>" hints.
    pub fn version_hint(&self) -> String {
        match self.kind {
            PackageKind::Platform => self.name.replace("android-", ""),
            PackageKind::BuildTools => self.name.clone(),
            _ => self.kind.dir().to_string(),
        }
    }

    /// True when the package is present under `sdk_root`.
    ///
    /// Filesystem-based on purpose: `andx doctor` must work offline and without
    /// starting a JVM.
    pub fn is_installed(&self, sdk_root: &Path) -> bool {
        match self.kind {
            PackageKind::PlatformTools => sdk_root
                .join(self.kind.dir())
                .join(crate::process::exe_name("adb"))
                .is_file(),
            PackageKind::Emulator => sdk_root
                .join(self.kind.dir())
                .join(crate::process::exe_name("emulator"))
                .is_file(),
            _ => self.install_dir(sdk_root).is_some_and(|path| path.is_dir()),
        }
    }

    /// Directory holding the package, for the families stored as a plain folder.
    ///
    /// `None` for `platform-tools` and `emulator`: they are single directories
    /// that other parts of andx assume exist, so `andx sdk uninstall` refuses
    /// them rather than computing a path it would delete.
    pub fn install_dir(&self, sdk_root: &Path) -> Option<PathBuf> {
        match self.kind {
            PackageKind::Platform | PackageKind::BuildTools => {
                Some(sdk_root.join(self.kind.dir()).join(&self.name))
            }
            PackageKind::SystemImage => {
                let mut path = sdk_root.join(self.kind.dir());
                for part in self.name.split(';') {
                    path = path.join(part);
                }
                Some(path)
            }
            PackageKind::PlatformTools | PackageKind::Emulator => None,
        }
    }

    /// Parses a package the way the SDK CLIs print it.
    ///
    /// Accepts `platforms;android-36`, `platforms/android-36`,
    /// `build-tools;36.0.0`, `system-images;android-36;google_apis;x86_64`, and
    /// a bare API level (`36`, `37.2`) as a shorthand for a platform.
    pub fn parse(spec: &str) -> Option<Package> {
        let spec = spec.trim();
        if spec.is_empty() {
            return None;
        }

        let normalized = spec.replace('/', ";");
        let mut parts = normalized.split(';');
        let first = parts.next()?.trim();
        let rest: Vec<&str> = parts.map(str::trim).filter(|p| !p.is_empty()).collect();

        match first {
            "platforms" => {
                let name = rest.first()?;
                let api = ApiLevel::parse(name.strip_prefix("android-").unwrap_or(name))?;
                Some(Package::platform(api))
            }
            "build-tools" => Some(Package::build_tools(*rest.first()?)),
            "system-images" if rest.len() >= 3 => {
                Some(Package::new(PackageKind::SystemImage, rest.join(";")))
            }
            "platform-tools" => Some(Package::platform_tools()),
            "emulator" => Some(Package::emulator()),
            _ => ApiLevel::parse(first).map(Package::platform),
        }
    }
}

/// Packages required to build against `api` with `build_tools`.
///
/// This is the single place that decides the set — `andx build`, `andx doctor`
/// and `andx sdk install` all go through it, so they can never disagree about
/// which build-tools revision belongs to a given API level.
///
/// `emulator` and system images are *not* included: they are heavy and only
/// needed by `andx run` when no device is attached.
pub fn build_packages_for(api: ApiLevel, build_tools: &str) -> Vec<Package> {
    vec![
        Package::platform(api),
        Package::build_tools(build_tools),
        Package::platform_tools(),
    ]
}

/// Packages required to build the project described by `manifest`.
pub fn build_packages(manifest: &AndxManifest) -> Vec<Package> {
    let android = &manifest.android;
    build_packages_for(android.compile_sdk(), &android.build_tools())
}

/// Packages `andx sdk install <api>` installs.
///
/// The build-tools revision comes from `defaults::BUILD_TOOLS` (the revision
/// AGP picks itself), *not* from `api`'s major version: AGP 9.5.3 uses 36.0.0
/// even when compiling against API 37, so deriving `37.0.0` from the level
/// installed a package no build would ever use and then let AGP download its
/// own default on top of it.
pub fn packages_for_level(api: ApiLevel) -> Vec<Package> {
    build_packages_for(api, crate::config::model::defaults::BUILD_TOOLS)
}

/// Test helper for constructing an API level.
#[cfg(test)]
pub fn test_api(major: u32, minor: u32) -> ApiLevel {
    ApiLevel::new(major, Some(minor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_names_use_the_right_separator() {
        let package = Package::platform(test_api(37, 2));
        assert_eq!(package.legacy_name(), "platforms;android-37.2");
        assert_eq!(package.modern_name(), "platforms/android-37.2");
    }

    #[test]
    fn platform_without_minor_has_no_dot() {
        let package = Package::platform(ApiLevel::new(36, None));
        assert_eq!(package.legacy_name(), "platforms;android-36");
        assert_eq!(package.modern_name(), "platforms/android-36");
    }

    #[test]
    fn build_tools_names_are_versioned() {
        let package = Package::build_tools("37.0.0");
        assert_eq!(package.legacy_name(), "build-tools;37.0.0");
        assert_eq!(package.modern_name(), "build-tools/37.0.0");
    }

    #[test]
    fn unversioned_packages_have_a_bare_name() {
        assert_eq!(Package::platform_tools().legacy_name(), "platform-tools");
        assert_eq!(Package::platform_tools().modern_name(), "platform-tools");
        assert_eq!(Package::emulator().legacy_name(), "emulator");
    }

    #[test]
    fn system_image_nests_three_components() {
        let package = Package::system_image("android-36", "google_apis", "x86_64");
        assert_eq!(
            package.legacy_name(),
            "system-images;android-36;google_apis;x86_64"
        );
        assert_eq!(
            package.modern_name(),
            "system-images/android-36/google_apis/x86_64"
        );
    }

    #[test]
    fn installation_checks_the_filesystem() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();

        let platform = Package::platform(test_api(37, 2));
        assert!(!platform.is_installed(root));
        std::fs::create_dir_all(root.join("platforms/android-37.2")).expect("mkdir");
        assert!(platform.is_installed(root));

        let tools = Package::platform_tools();
        assert!(!tools.is_installed(root));
        std::fs::create_dir_all(root.join("platform-tools")).expect("mkdir");
        std::fs::write(root.join("platform-tools/adb"), b"adb").expect("write");
        assert!(tools.is_installed(root));

        let image = Package::system_image("android-36", "google_apis", "x86_64");
        assert!(!image.is_installed(root));
        std::fs::create_dir_all(root.join("system-images/android-36/google_apis/x86_64"))
            .expect("mkdir");
        assert!(image.is_installed(root));
    }

    #[test]
    fn build_packages_cover_platform_build_tools_and_adb() {
        let manifest: AndxManifest =
            toml::from_str("[project]\nname = \"hello\"\n").expect("parse");
        let packages = build_packages(&manifest);
        let names: Vec<String> = packages.iter().map(|p| p.legacy_name()).collect();

        assert!(names.contains(&"platforms;android-37.2".to_string()));
        assert!(names.contains(&"build-tools;36.0.0".to_string()));
        assert!(names.contains(&"platform-tools".to_string()));
        assert!(!names.iter().any(|n| n.starts_with("emulator")));
    }

    /// Regression: `andx sdk install 37.2` used to derive `build-tools;37.0.0`
    /// from the API level while `andx build` wanted `36.0.0`, so AGP downloaded
    /// its own default over the pre-installed package.
    #[test]
    fn sdk_install_agrees_with_what_a_build_installs() {
        let manifest: AndxManifest =
            toml::from_str("[project]\nname = \"hello\"\n").expect("parse");
        let build: Vec<String> = build_packages(&manifest)
            .iter()
            .map(Package::legacy_name)
            .collect();
        let install: Vec<String> = packages_for_level(manifest.android.compile_sdk())
            .iter()
            .map(Package::legacy_name)
            .collect();

        assert_eq!(install, build);
        assert!(install.contains(&"build-tools;36.0.0".to_string()));
        assert!(!install.contains(&"build-tools;37.0.0".to_string()));
    }

    #[test]
    fn sdk_install_keeps_the_requested_api_level() {
        let names: Vec<String> = packages_for_level(ApiLevel::new(34, None))
            .iter()
            .map(Package::legacy_name)
            .collect();

        assert!(names.contains(&"platforms;android-34".to_string()));
        assert!(names.contains(&"build-tools;36.0.0".to_string()));
    }

    #[test]
    fn an_explicit_build_tools_override_wins() {
        let manifest: AndxManifest =
            toml::from_str("[project]\nname = \"hello\"\n[android]\nbuild_tools = \"37.0.0\"\n")
                .expect("parse");
        let names: Vec<String> = build_packages(&manifest)
            .iter()
            .map(Package::legacy_name)
            .collect();

        assert!(names.contains(&"build-tools;37.0.0".to_string()));
    }

    #[test]
    fn display_names_are_human_readable() {
        assert_eq!(
            Package::platform(test_api(37, 2)).display_name(),
            "Android platform 37.2"
        );
        assert_eq!(
            Package::build_tools("37.0.0").display_name(),
            "build-tools 37.0.0"
        );
        assert_eq!(Package::platform(test_api(37, 2)).version_hint(), "37.2");
    }

    #[test]
    fn package_specs_parse_in_every_documented_form() {
        for spec in ["36", "platforms;android-36", "platforms/android-36"] {
            let package = Package::parse(spec).unwrap_or_else(|| panic!("{spec}"));
            assert_eq!(package.legacy_name(), "platforms;android-36", "{spec}");
        }

        assert_eq!(
            Package::parse("37.2").expect("bare level").legacy_name(),
            "platforms;android-37.2"
        );
        assert_eq!(
            Package::parse("build-tools;36.0.0")
                .expect("build-tools")
                .legacy_name(),
            "build-tools;36.0.0"
        );
        assert_eq!(
            Package::parse("system-images;android-36;google_apis;x86_64")
                .expect("system image")
                .install_dir(Path::new("/sdk"))
                .expect("dir"),
            Path::new("/sdk/system-images/android-36/google_apis/x86_64")
        );

        assert!(Package::parse("").is_none());
        assert!(Package::parse("nonsense").is_none());
    }

    #[test]
    fn shared_packages_have_no_removable_directory() {
        let sdk = Path::new("/sdk");
        assert_eq!(
            Package::build_tools("36.0.0").install_dir(sdk),
            Some(Path::new("/sdk/build-tools/36.0.0").to_path_buf())
        );
        assert_eq!(Package::platform_tools().install_dir(sdk), None);
        assert_eq!(Package::emulator().install_dir(sdk), None);
    }
}
