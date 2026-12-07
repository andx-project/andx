//! The resolve / ensure phases from `docs/architecture.md` §3.
//!
//! A command declares what it needs (JDK, SDK, Gradle version); this module
//! locates them, installing missing pieces when allowed, and produces the exact
//! paths and environment a subprocess must run with.

use std::path::PathBuf;

use crate::android_sdk::{self, Package, SdkInstallation, SdkRoot};
use crate::cache::AndxHome;
use crate::config::compat;
use crate::config::compat_online;
use crate::config::model::AndxManifest;
use crate::error::{Error, Result};
use crate::jdk::{self, DetectionContext, JdkInstallation};
use crate::net::{Downloader, PercentProgress};
use crate::ui::Ui;

/// Behaviour switches derived from command-line options and global config.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub offline: bool,
    pub no_install: bool,
    pub verbose: bool,
    /// Proxy settings after `[proxy]` is merged over the environment.
    pub proxy: crate::net::ProxyConfig,
    /// Allow plain-HTTP downloads (tests and trusted local mirrors only).
    pub insecure: bool,
    /// Toolchain mirrors from the global config.
    pub jdk_mirror: Option<String>,
    pub gradle_mirror: Option<String>,
    pub strict_mirror: bool,
    /// `[gradle] user_home` — a fallback for `GRADLE_USER_HOME`.
    pub gradle_user_home: Option<PathBuf>,
}

impl Options {
    /// True when andx may download and install components.
    pub fn may_install(&self) -> bool {
        !self.no_install && !self.offline
    }

    /// The Gradle user home every child process must use.
    ///
    /// Shared with `./gradlew` on purpose: dependencies downloaded by
    /// `andx build` are then already there for the wrapper, and vice versa
    /// (`docs/cache.md` §7).
    pub fn gradle_user_home(&self) -> Result<PathBuf> {
        Ok(crate::gradle::wrapper::user_gradle_home(self.gradle_user_home.as_deref())?.path)
    }

    /// The JVM system properties every Java child (Gradle, sdkmanager) needs
    /// so that `[proxy]` reaches them too (`docs/networking.md` §4.1).
    pub fn java_proxy(&self) -> crate::gradle::JvmProperties {
        crate::gradle::JvmProperties::from_proxy(&self.proxy)
    }

    /// Builds a downloader configured with this invocation's network settings.
    pub fn downloader(&self, home: &AndxHome) -> Result<Downloader> {
        Downloader::with_options(
            home.clone(),
            self.offline,
            self.insecure,
            crate::net::DEFAULT_RETRIES,
            self.proxy.clone(),
        )
    }
}

/// Fully resolved toolchain for one command.
#[derive(Debug, Clone)]
pub struct Environment {
    pub home: AndxHome,
    pub jdk: JdkInstallation,
    pub sdk: SdkInstallation,
    /// Directory used as `ANDROID_SDK_HOME` (holds `.android/debug.keystore`).
    pub android_user_home: PathBuf,
    /// Directory used as `GRADLE_USER_HOME` — the wrapper's home, shared.
    pub gradle_user_home: PathBuf,
    /// Effective proxy, exported to children that read the environment.
    pub proxy: crate::net::ProxyConfig,
}

impl Environment {
    /// `JAVA_HOME` for child processes.
    pub fn java_home(&self) -> &std::path::Path {
        &self.jdk.home
    }

    /// `ANDROID_HOME` for child processes.
    pub fn android_home(&self) -> &std::path::Path {
        self.sdk.root.path()
    }

    /// Environment pairs injected into Gradle, adb and SDK tools.
    pub fn env_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = self
            .sdk
            .root
            .env_pairs(&self.jdk.home, &self.android_user_home);
        // Gradle needs a writable user home for its native libraries, its
        // dependency cache and the wrapper distributions. Pointing it at the
        // user's own `~/.gradle` keeps `andx build` and `./gradlew` in sync.
        pairs.push((
            "GRADLE_USER_HOME".to_string(),
            self.gradle_user_home.display().to_string(),
        ));
        // Gradle ignores these, but `android sdk` and other HTTP(S)_PROXY-aware
        // tools need them when the proxy comes from `[proxy]` alone.
        pairs.extend(self.proxy.env_pairs());
        pairs
    }
}

/// The SDK root a build uses: an explicit `ANDROID_HOME`, else the managed one.
///
/// Returns the root and whether it came from the environment. Shared with
/// commands that must report the SDK location without installing anything
/// (`andx init` writes it into `local.properties`).
pub fn sdk_root(home: &AndxHome) -> (SdkRoot, bool) {
    match android_sdk::env_sdk_root() {
        Some(root) => (root, true),
        None => (SdkRoot::at(home.android_sdk()), false),
    }
}

/// Ensures a usable JDK, installing Adoptium Temurin when permitted.
pub fn ensure_jdk(
    home: &AndxHome,
    manifest: &AndxManifest,
    options: &Options,
    ui: &Ui,
    install: bool,
) -> Result<JdkInstallation> {
    let required = manifest.jdk.version.as_str();
    let max_major = compat::max_jdk_for_gradle(&manifest.gradle.version);

    let context = DetectionContext::from_env(home);
    let found = jdk::detect(&context);

    if let Some(jdk) = jdk::select(&found, required, max_major) {
        ui.debug(format!(
            "using JDK {} from {}",
            jdk.full_version,
            jdk.source.label()
        ));
        return Ok(jdk.clone());
    }

    if !install || !options.may_install() {
        return Err(jdk::unsatisfied_error(required, max_major, &found));
    }

    let version: u32 = required.parse().map_err(|_| {
        Error::config(format!("`{required}` is not a JDK feature version"))
            .why("[jdk] version accepts a feature version like \"21\" or \"system\"")
            .hint("set [jdk] version = \"21\"")
    })?;

    ui.step(
        1,
        1,
        format!("downloading JDK {version} (Adoptium Temurin)"),
    );
    let downloader = options.downloader(home)?;
    let progress = PercentProgress::new(format!("JDK {version}"), !options.verbose);

    let installed = install_jdk_with_fallback(&downloader, home, options, version, &progress)?;
    ui.success(format!("JDK {} installed", installed.full_version));
    Ok(installed)
}

fn install_jdk_with_fallback(
    downloader: &Downloader,
    home: &AndxHome,
    options: &Options,
    version: u32,
    progress: &dyn crate::net::Progress,
) -> Result<JdkInstallation> {
    // Project-level [mirror] only covers Maven; the JDK mirror lives in the
    // global config (networking.md §7).
    let mirror = options.jdk_mirror.as_deref();

    match jdk::install::install(
        downloader,
        home,
        version,
        mirror,
        options.strict_mirror,
        progress,
    ) {
        Ok(installed) => Ok(installed),
        Err(err) if err.kind() == crate::error::ErrorKind::Network => {
            Err(err.hint("check your network or configure [mirror] jdk in the global config"))
        }
        Err(err) => Err(err),
    }
}

/// Ensures a bootstrapped SDK containing the packages the project needs.
///
/// Resolution rule (deliberate, see docs/toolchain.md §4.1): an SDK the user
/// explicitly points at with `ANDROID_HOME`/`ANDROID_SDK_ROOT` is honoured;
/// otherwise andx uses its own managed root. Auto-discovering `~/Android/Sdk`
/// and writing into it would silently modify an Android Studio installation.
pub fn ensure_sdk(
    home: &AndxHome,
    manifest: &AndxManifest,
    options: &Options,
    ui: &Ui,
) -> Result<SdkInstallation> {
    let (root, explicit) = sdk_root(home);

    let sdk = if let Some(cli) = android_sdk::SdkCli::detect(root.path()) {
        SdkInstallation {
            root,
            cli: Some(cli),
            source: if explicit {
                android_sdk::SdkSource::Environment
            } else {
                android_sdk::SdkSource::AndxManaged
            },
        }
    } else {
        if !options.may_install() {
            let reason = if options.offline {
                "andx is offline, so it will not download the command-line tools"
            } else {
                "--no-install was given, so andx will not download the command-line tools"
            };
            return Err(Error::environment(format!(
                "the Android SDK at {} has no command-line tools",
                root.path().display()
            ))
            .why(format!(
                "no android or sdkmanager binary under cmdline-tools/latest/bin; {reason}"
            ))
            .hint(if options.offline {
                "run again without --offline"
            } else {
                "run again without --no-install"
            }));
        }

        ui.step(1, 3, "downloading Android command-line tools");
        let downloader = options.downloader(home)?;
        let cli = android_sdk::bootstrap(&downloader, home, &root)?;
        ui.success(format!(
            "command-line tools installed ({})",
            if cli.is_modern() {
                "android sdk"
            } else {
                "sdkmanager"
            }
        ));

        SdkInstallation {
            root,
            cli: Some(cli),
            source: android_sdk::SdkSource::AndxManaged,
        }
    };

    let needed = android_sdk::package::build_packages(manifest);
    let missing: Vec<Package> = needed
        .iter()
        .filter(|p| !p.is_installed(sdk.root.path()))
        .cloned()
        .collect();

    if missing.is_empty() {
        return Ok(sdk);
    }

    if !options.may_install() {
        let first = &missing[0];
        return Err(
            Error::environment(format!("{} is not installed", first.display_name()))
                .why(format!(
                    "andx.toml requires it, but it is missing from {}",
                    sdk.root.path().display()
                ))
                .fixable("installs it automatically")
                .hint(format!("andx sdk install {}", first.version_hint())),
        );
    }

    ui.step(2, 3, "installing SDK packages");
    let installed = android_sdk::install_packages(
        &sdk,
        &ensure_sdk_jdk_present(home, manifest)?,
        &home.state(),
        &missing,
        &options.proxy,
        true,
        &|message| ui.debug(message),
    )?;

    if !installed.is_empty() {
        ui.success(format!(
            "installed {}",
            installed
                .iter()
                .map(Package::display_name)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    Ok(sdk)
}

/// The JDK used to run SDK tools (sdkmanager needs a working JVM).
///
/// Detection only: installing is handled by `ensure_jdk` earlier in the
/// pipeline so a single download decision governs the whole command.
fn ensure_sdk_jdk_present(home: &AndxHome, manifest: &AndxManifest) -> Result<PathBuf> {
    let context = DetectionContext::from_env(home);
    let found = jdk::detect(&context);
    let max_major = compat::max_jdk_for_gradle(&manifest.gradle.version);
    let required = manifest.jdk.version.as_str();
    jdk::select(&found, required, max_major)
        .map(|jdk| jdk.home.clone())
        .ok_or_else(|| jdk::unsatisfied_error(required, max_major, &found))
}

/// Resolves everything an execute-phase command needs.
pub fn resolve(
    manifest: &AndxManifest,
    home: AndxHome,
    options: &Options,
    ui: &Ui,
) -> Result<Environment> {
    let jdk = ensure_jdk(&home, manifest, options, ui, true)?;
    let sdk = ensure_sdk(&home, manifest, options, ui)?;

    Ok(Environment {
        android_user_home: home.state(),
        gradle_user_home: options.gradle_user_home()?,
        proxy: options.proxy.clone(),
        home,
        jdk,
        sdk,
    })
}

/// What the compatibility check could verify for a project.
#[derive(Debug, Clone)]
pub struct Compatibility {
    /// `builtin`, `cache` or `network`: where the rules came from.
    pub source: &'static str,
    /// Generation date of the data in effect.
    pub snapshot: String,
    /// True when a cached document was used past its refresh interval.
    pub stale: bool,
    /// Versions andx could not pre-validate; empty when fully covered.
    pub unknown: Vec<String>,
}

impl Compatibility {
    /// One clause explaining a gap, shown after [`Compatibility::gap`].
    pub const GAP_EXPLANATION: &'static str =
        "newer than this andx release; Gradle and AGP decide (docs/toolchain.md §1.1)";

    /// The versions andx could not pre-validate, as a warning sentence.
    pub fn gap(&self) -> Option<String> {
        (!self.unknown.is_empty())
            .then(|| format!("andx cannot pre-validate {}", self.unknown.join(", ")))
    }
}

/// Validates AGP ↔ Gradle ↔ JDK ↔ compileSdk for a project.
///
/// Built-in rules run first and decide alone whenever they cover the declared
/// versions. Online metadata is consulted only for a version this release has
/// never seen, and only to *add* rules (`docs/toolchain.md` §1.1). A version
/// that remains unknown is a warning, never a failure: the official tools are
/// the authority for combinations andx cannot know yet.
///
/// Rendering is the caller's job, so `build` and `doctor` can say the same thing
/// in the form their output already uses.
pub fn verify_compatibility(
    manifest: &AndxManifest,
    home: &AndxHome,
    options: &Options,
) -> Result<Compatibility> {
    let agp = manifest.agp.version.as_str();
    let gradle = manifest.gradle.version.as_str();
    let jdk = manifest.jdk.version.as_str();
    let compile_sdk = manifest.android.compile_sdk();

    // A known violation is reported from the built-in tables alone, so no
    // request is ever made for a combination this release can already judge.
    let baseline = compat::check_with(agp, gradle, jdk, compile_sdk, None)?;

    let resolution = match options.downloader(home) {
        Ok(downloader) => compat_online::resolve(
            home,
            !baseline.is_complete(),
            &downloader,
            &compat_online::Options::default(),
        ),
        // An unbuildable HTTP client only costs the supplement, not the check.
        Err(_) => compat_online::Resolution::builtin(),
    };

    let supplement = resolution.supplement();
    let check = compat::check_with(agp, gradle, jdk, compile_sdk, supplement.as_ref())?;

    Ok(Compatibility {
        source: resolution.source.as_str(),
        snapshot: resolution.snapshot(),
        stale: resolution.stale,
        unknown: check.unknown.iter().map(ToString::to_string).collect(),
    })
}

/// Reports whether every required SDK package is already present.
pub fn sdk_packages_complete(sdk: &SdkInstallation, manifest: &AndxManifest) -> bool {
    android_sdk::package::build_packages(manifest)
        .iter()
        .all(|p| p.is_installed(sdk.root.path()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jdk::JdkSource;

    fn manifest(text: &str) -> AndxManifest {
        toml::from_str(text).expect("parse")
    }

    #[test]
    fn options_gate_installation() {
        let allowed = Options::default();
        assert!(allowed.may_install());

        let offline = Options {
            offline: true,
            ..allowed.clone()
        };
        assert!(!offline.may_install());

        let no_install = Options {
            no_install: true,
            ..allowed
        };
        assert!(!no_install.may_install());
    }

    #[test]
    fn sdk_completeness_checks_all_required_packages() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = SdkRoot::at(dir.path());
        let manifest = manifest("[project]\nname = \"hello\"\n");

        let sdk = SdkInstallation {
            root: root.clone(),
            cli: None,
            source: android_sdk::SdkSource::AndxManaged,
        };
        assert!(!sdk_packages_complete(&sdk, &manifest));

        std::fs::create_dir_all(root.platforms().join("android-37.2")).expect("platform");
        std::fs::create_dir_all(root.build_tools().join("36.0.0")).expect("build-tools");
        std::fs::create_dir_all(root.platform_tools()).expect("platform-tools");
        std::fs::write(root.adb(), b"adb").expect("adb");

        assert!(sdk_packages_complete(&sdk, &manifest));
    }

    #[test]
    fn environment_injects_documented_variables() {
        let home = AndxHome::at("/andx");
        let env = Environment {
            android_user_home: PathBuf::from("/andx/state"),
            gradle_user_home: PathBuf::from("/home/user/.gradle"),
            proxy: crate::net::ProxyConfig {
                https: Some("http://proxy.corp:3128".into()),
                no_proxy: Some("localhost".into()),
                ..crate::net::ProxyConfig::default()
            },
            home,
            jdk: JdkInstallation {
                home: PathBuf::from("/jdk21"),
                major: 21,
                full_version: "21.0.1".into(),
                source: JdkSource::AndxManaged,
            },
            sdk: SdkInstallation {
                root: SdkRoot::at("/sdk"),
                cli: None,
                source: android_sdk::SdkSource::AndxManaged,
            },
        };

        let pairs = env.env_pairs();
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
                .unwrap_or("")
        };

        assert_eq!(get("JAVA_HOME"), "/jdk21");
        assert_eq!(get("ANDROID_HOME"), "/sdk");
        assert_eq!(get("ANDROID_SDK_ROOT"), "/sdk");
        // Children that read the environment get the proxy; Gradle ignores these
        // and takes the `-D` properties instead (`docs/networking.md` §4.1).
        assert_eq!(get("HTTPS_PROXY"), "http://proxy.corp:3128");
        assert_eq!(get("NO_PROXY"), "localhost");
        assert_eq!(get("ANDROID_SDK_HOME"), "/andx/state");
        assert_eq!(get("ANDROID_USER_HOME"), "/andx/state/.android");
        assert_eq!(get("GRADLE_USER_HOME"), "/home/user/.gradle");
    }
}
