//! `andx.toml` data model.
//!
//! The manifest describes what the user cares about (project name, SDK levels,
//! toolchain versions) — not a mirror of the Gradle configuration. See
//! `docs/project-format.md` §2.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Verified version matrix snapshot (2026-12-02).
///
/// Verified by the Phase 1 pre-experiment: a minimal Compose project built with
/// exactly these versions. Refresh procedure: `docs/toolchain.md` §1. These
/// constants are baked into generated projects, so changing them is a
/// deliberate release decision.
pub mod defaults {
    /// Default `compileSdk` major API level.
    pub const COMPILE_SDK_MAJOR: u32 = 37;
    /// Default `compileSdk` minor API level (`37.2`), as required by current androidx.
    pub const COMPILE_SDK_MINOR: u32 = 2;
    /// Default `minSdk` (Compose Material3 requires at least 24).
    pub const MIN_SDK: u32 = 24;
    /// Default JDK feature version installed/managed by andx.
    pub const JDK_VERSION: &str = "21";
    /// Default Gradle version (current at snapshot time).
    pub const GRADLE_VERSION: &str = "9.9.3";
    /// Default Android Gradle Plugin version.
    pub const AGP_VERSION: &str = "9.5.3";
    /// Kotlin Gradle Plugin bundled with the default AGP; the Compose compiler
    /// plugin must match it exactly.
    pub const BUNDLED_KOTLIN: &str = "2.2.10";
    /// Default Jetpack Compose BOM.
    pub const COMPOSE_BOM: &str = "2026.11.01";
    /// Build-tools revision AGP 9.5.3 selects by default.
    ///
    /// Measured: a build with only build-tools 37.0.0 installed made AGP download
    /// 36.0.0 anyway. Pre-installing AGP's own default avoids that redundant
    /// ~60 MB download on a fresh machine.
    pub const BUILD_TOOLS: &str = "36.0.0";
}

/// Android API level, optionally carrying the minor version Android now ships
/// (`37` or `37.2`).
///
/// Accepts either form in `andx.toml`: `compile_sdk = 37` or
/// `compile_sdk = "37.2"`. A minor version of `0` is normalized to `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiLevel {
    major: u32,
    minor: Option<u32>,
}

impl ApiLevel {
    pub fn new(major: u32, minor: Option<u32>) -> Self {
        Self {
            major,
            minor: minor.filter(|m| *m != 0),
        }
    }

    pub fn major(self) -> u32 {
        self.major
    }

    pub fn minor(self) -> Option<u32> {
        self.minor
    }

    /// Parses `37` or `37.2`.
    pub fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        let mut parts = trimmed.split('.');
        let major = parts.next()?.parse::<u32>().ok()?;
        let minor = match parts.next() {
            Some(value) => Some(value.parse::<u32>().ok()?),
            None => None,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Self::new(major, minor))
    }

    /// The platform package name sdkmanager uses, e.g. `platforms;android-37.2`.
    pub fn platform_package(self) -> String {
        match self.minor {
            Some(minor) => format!("platforms;android-{}.{minor}", self.major),
            None => format!("platforms;android-{}", self.major),
        }
    }
}

impl fmt::Display for ApiLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.minor {
            Some(minor) => write!(f, "{}.{minor}", self.major),
            None => write!(f, "{}", self.major),
        }
    }
}

impl PartialOrd for ApiLevel {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ApiLevel {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.major
            .cmp(&other.major)
            .then(self.minor.unwrap_or(0).cmp(&other.minor.unwrap_or(0)))
    }
}

impl Serialize for ApiLevel {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.minor {
            Some(_) => serializer.serialize_str(&self.to_string()),
            None => serializer.serialize_u32(self.major),
        }
    }
}

impl<'de> Deserialize<'de> for ApiLevel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Integer(u32),
            // TOML parses a bare `37.2` as a float; accept it so users can write
            // either `compile_sdk = 37.2` or `compile_sdk = "37.2"`.
            Float(f64),
            Text(String),
        }

        match Raw::deserialize(deserializer)? {
            Raw::Integer(major) => Ok(ApiLevel::new(major, None)),
            Raw::Float(value) => {
                let text = format!("{value}");
                ApiLevel::parse(&text).ok_or_else(|| {
                    serde::de::Error::custom(format!(
                        "`{text}` is not a valid API level; use 37 or 37.2"
                    ))
                })
            }
            Raw::Text(text) => ApiLevel::parse(&text).ok_or_else(|| {
                serde::de::Error::custom(format!(
                    "`{text}` is not an API level; use 37 or \"37.2\""
                ))
            }),
        }
    }
}

/// Root of `andx.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AndxManifest {
    /// andx version that generated or last synced this project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub andx_version: Option<String>,

    pub project: ProjectSection,

    #[serde(default)]
    pub android: AndroidSection,

    #[serde(default)]
    pub jdk: JdkSection,

    #[serde(default)]
    pub gradle: GradleSection,

    #[serde(default)]
    pub agp: AgpSection,

    #[serde(default)]
    pub kotlin: KotlinSection,

    #[serde(default)]
    pub compose: ComposeSection,

    #[serde(default)]
    pub mirror: MirrorSection,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing: Option<SigningSection>,
}

/// `[project]`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSection {
    /// Project name; also used to derive the default `app_id`.
    pub name: String,

    /// Android application id, e.g. `com.example.hello`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
}

/// `[android]`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AndroidSection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_sdk: Option<u32>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_sdk: Option<ApiLevel>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compile_sdk: Option<ApiLevel>,

    /// Build-tools version; defaults to the revision AGP selects itself
    /// (`defaults::BUILD_TOOLS`), not one derived from `compile_sdk`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_tools: Option<String>,
}

impl AndroidSection {
    pub fn compile_sdk(&self) -> ApiLevel {
        self.compile_sdk.unwrap_or_else(|| {
            ApiLevel::new(
                defaults::COMPILE_SDK_MAJOR,
                Some(defaults::COMPILE_SDK_MINOR),
            )
        })
    }

    pub fn min_sdk(&self) -> u32 {
        self.min_sdk.unwrap_or(defaults::MIN_SDK)
    }

    /// `targetSdk` defaults to `compileSdk`.
    pub fn target_sdk(&self) -> ApiLevel {
        self.target_sdk.unwrap_or_else(|| self.compile_sdk())
    }

    /// Build-tools revision to install.
    ///
    /// Defaults to the revision AGP itself selects (see `defaults::BUILD_TOOLS`)
    /// rather than deriving it from `compileSdk`: AGP 9.5.3 wants 36.0.0 even when
    /// compiling against API 37, so deriving from the SDK level downloads the
    /// wrong package and makes AGP fetch its own default afterwards.
    pub fn build_tools(&self) -> String {
        self.build_tools
            .clone()
            .unwrap_or_else(|| defaults::BUILD_TOOLS.to_string())
    }
}

/// `[jdk]`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JdkSection {
    /// Feature version (`"21"`) or `"system"` to accept any suitable system JDK.
    #[serde(default = "default_jdk_version")]
    pub version: String,
}

fn default_jdk_version() -> String {
    defaults::JDK_VERSION.to_string()
}

impl Default for JdkSection {
    fn default() -> Self {
        Self {
            version: default_jdk_version(),
        }
    }
}

/// `[gradle]`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradleSection {
    #[serde(default = "default_gradle_version")]
    pub version: String,
}

fn default_gradle_version() -> String {
    defaults::GRADLE_VERSION.to_string()
}

impl Default for GradleSection {
    fn default() -> Self {
        Self {
            version: default_gradle_version(),
        }
    }
}

/// `[agp]`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgpSection {
    #[serde(default = "default_agp_version")]
    pub version: String,
}

fn default_agp_version() -> String {
    defaults::AGP_VERSION.to_string()
}

impl Default for AgpSection {
    fn default() -> Self {
        Self {
            version: default_agp_version(),
        }
    }
}

/// `[kotlin]`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KotlinSection {
    /// Explicit Kotlin version; `None` uses the KGP bundled with AGP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl KotlinSection {
    /// Kotlin version used for the Compose compiler plugin.
    pub fn effective_version(&self) -> &str {
        self.version.as_deref().unwrap_or(defaults::BUNDLED_KOTLIN)
    }
}

/// `[compose]`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeSection {
    #[serde(default = "default_compose_enabled")]
    pub enabled: bool,

    #[serde(default = "default_compose_bom")]
    pub bom: String,
}

fn default_compose_enabled() -> bool {
    true
}

fn default_compose_bom() -> String {
    defaults::COMPOSE_BOM.to_string()
}

impl Default for ComposeSection {
    fn default() -> Self {
        Self {
            enabled: default_compose_enabled(),
            bom: default_compose_bom(),
        }
    }
}

/// `[mirror]` — only `maven` is allowed at project level.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MirrorSection {
    /// Maven repository mirror written into the generated `settings.gradle.kts`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maven: Option<String>,
}

/// `[signing]` — optional release signing configuration.
///
/// Passwords are referenced through environment variables; andx never stores
/// or logs them in plaintext.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SigningSection {
    /// Keystore path relative to the project root.
    pub store_file: String,

    /// Key alias inside the keystore.
    pub key_alias: String,

    /// Environment variable holding the keystore password.
    pub store_password_env: String,

    /// Environment variable holding the key password (defaults to the store password).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_password_env: Option<String>,
}

impl SigningSection {
    /// Environment variable name for the key password.
    pub fn effective_key_password_env(&self) -> &str {
        self.key_password_env
            .as_deref()
            .unwrap_or(&self.store_password_env)
    }
}

impl AndxManifest {
    /// Derives the effective application id (`app_id` or `com.example.<name>`).
    pub fn app_id(&self) -> String {
        self.project
            .app_id
            .clone()
            .unwrap_or_else(|| format!("com.example.{}", self.project.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_manifest_gains_documented_defaults() {
        let manifest: AndxManifest = toml::from_str(
            r#"
            [project]
            name = "hello"
            "#,
        )
        .expect("parse minimal manifest");

        assert_eq!(manifest.android.compile_sdk(), ApiLevel::new(37, Some(2)));
        assert_eq!(manifest.android.compile_sdk().to_string(), "37.2");
        assert_eq!(manifest.android.min_sdk(), 24);
        assert_eq!(manifest.android.target_sdk().to_string(), "37.2");
        assert_eq!(manifest.android.build_tools(), "36.0.0");
        assert_eq!(manifest.jdk.version, "21");
        assert_eq!(manifest.gradle.version, "9.9.3");
        assert_eq!(manifest.agp.version, "9.5.3");
        assert!(manifest.kotlin.version.is_none());
        assert_eq!(manifest.kotlin.effective_version(), "2.2.10");
        assert!(manifest.compose.enabled);
        assert_eq!(manifest.compose.bom, "2026.11.01");
        assert!(manifest.mirror.maven.is_none());
        assert!(manifest.signing.is_none());
        assert_eq!(manifest.app_id(), "com.example.hello");
    }

    #[test]
    fn api_level_accepts_integer_and_string_forms() {
        let integer: AndxManifest =
            toml::from_str("[project]\nname = \"x\"\n[android]\ncompile_sdk = 36\n")
                .expect("integer");
        assert_eq!(integer.android.compile_sdk().to_string(), "36");

        let text: AndxManifest =
            toml::from_str("[project]\nname = \"x\"\n[android]\ncompile_sdk = \"37.2\"\n")
                .expect("string");
        assert_eq!(text.android.compile_sdk().to_string(), "37.2");
    }

    #[test]
    fn api_level_accepts_bare_float_form() {
        let manifest: AndxManifest =
            toml::from_str("[project]\nname = \"x\"\n[android]\ncompile_sdk = 37.2\n")
                .expect("float form parses");
        assert_eq!(manifest.android.compile_sdk().to_string(), "37.2");
        assert_eq!(manifest.android.compile_sdk().major(), 37);
        assert_eq!(manifest.android.compile_sdk().minor(), Some(2));
    }

    #[test]
    fn api_level_normalizes_zero_minor() {
        assert_eq!(ApiLevel::parse("37.0"), Some(ApiLevel::new(37, None)));
        assert_eq!(ApiLevel::parse("37.0").unwrap().to_string(), "37");
    }

    #[test]
    fn api_level_rejects_garbage() {
        assert_eq!(ApiLevel::parse("abc"), None);
        assert_eq!(ApiLevel::parse("37.2.1"), None);
        assert!(
            toml::from_str::<AndxManifest>(
                "[project]\nname = \"x\"\n[android]\ncompile_sdk = \"latest\"\n"
            )
            .is_err()
        );
    }

    #[test]
    fn api_level_orders_by_major_then_minor() {
        assert!(ApiLevel::new(37, None) < ApiLevel::new(37, Some(2)));
        assert!(ApiLevel::new(36, Some(1)) < ApiLevel::new(37, None));
    }

    #[test]
    fn platform_package_includes_minor_when_present() {
        assert_eq!(
            ApiLevel::new(37, Some(2)).platform_package(),
            "platforms;android-37.2"
        );
        assert_eq!(
            ApiLevel::new(36, None).platform_package(),
            "platforms;android-36"
        );
    }

    #[test]
    fn target_sdk_defaults_to_compile_sdk() {
        let manifest: AndxManifest = toml::from_str(
            r#"
            [project]
            name = "x"

            [android]
            compile_sdk = 34
            "#,
        )
        .expect("parse");
        assert_eq!(manifest.android.target_sdk().to_string(), "34");
        assert_eq!(manifest.android.build_tools(), "36.0.0");
    }

    #[test]
    fn explicit_values_are_preserved() {
        let manifest: AndxManifest = toml::from_str(
            r#"
            andx_version = "0.1.0"

            [project]
            name = "hello"
            app_id = "com.acme.hello"

            [android]
            min_sdk = 26
            target_sdk = 35
            compile_sdk = "37.2"
            build_tools = "37.0.0"

            [jdk]
            version = "system"

            [kotlin]
            version = "2.2.10"

            [compose]
            enabled = false

            [mirror]
            maven = "https://mirror.example.com/maven"

            [signing]
            store_file = "release.keystore"
            key_alias = "release"
            store_password_env = "ANDX_STORE_PASSWORD"
            key_password_env = "ANDX_KEY_PASSWORD"
            "#,
        )
        .expect("parse full manifest");

        assert_eq!(manifest.andx_version.as_deref(), Some("0.1.0"));
        assert_eq!(manifest.app_id(), "com.acme.hello");
        assert_eq!(manifest.android.min_sdk(), 26);
        assert_eq!(manifest.android.target_sdk().to_string(), "35");
        assert_eq!(
            manifest.android.build_tools(),
            "37.0.0",
            "an explicit build_tools value must win"
        );
        assert_eq!(manifest.jdk.version, "system");
        assert_eq!(manifest.kotlin.version.as_deref(), Some("2.2.10"));
        assert!(!manifest.compose.enabled);
        assert!(manifest.signing.is_some());
        assert_eq!(
            manifest
                .signing
                .as_ref()
                .unwrap()
                .effective_key_password_env(),
            "ANDX_KEY_PASSWORD"
        );
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let err = toml::from_str::<AndxManifest>(
            r#"
            [project]
            name = "hello"
            typo_key = "oops"
            "#,
        )
        .expect_err("unknown key must fail");
        assert!(err.to_string().contains("typo_key"));
    }

    #[test]
    fn missing_project_name_is_rejected() {
        let err = toml::from_str::<AndxManifest>(
            r#"
            [project]
            "#,
        )
        .expect_err("missing name must fail");
        assert!(err.to_string().contains("name"));
    }

    #[test]
    fn manifest_round_trips_through_toml() {
        let manifest: AndxManifest = toml::from_str(
            r#"
            [project]
            name = "hello"
            "#,
        )
        .expect("parse");
        let text = toml::to_string_pretty(&manifest).expect("serialize");
        let reparsed: AndxManifest = toml::from_str(&text).expect("reparse");
        assert_eq!(reparsed.project.name, "hello");
        assert_eq!(reparsed.android.compile_sdk(), ApiLevel::new(37, Some(2)));
    }
}
