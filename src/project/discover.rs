//! Read-only inspection of an existing Android Gradle project.
//!
//! `andx init .` imports a project instead of generating one
//! (`docs/project-format.md` §6). Imported projects keep Gradle as the source of
//! truth, so this module only *reads*: it never writes, and it never repairs.
//!
//! The supported subset is deliberately narrow. Anything outside it is reported
//! as an error naming the file and the reason, never guessed: reading a version
//! wrong would make andx install the wrong toolchain.

use std::path::{Path, PathBuf};

use crate::config::model::{ApiLevel, defaults};
use crate::error::{Error, Result};

/// Files that identify a Gradle build, in Kotlin DSL order.
const SETTINGS_FILES: &[&str] = &["settings.gradle.kts", "settings.gradle"];
/// Version catalog locations, project root first.
const CATALOG_FILES: &[&str] = &["gradle/libs.versions.toml", "libs.versions.toml"];
/// Gradle wrapper properties, relative to the project root.
const WRAPPER_PROPERTIES: &str = "gradle/wrapper/gradle-wrapper.properties";

/// What andx could read from an existing project.
///
/// Every version is optional here: a project may legitimately hide one behind
/// `buildSrc`, and import should still be able to tell the user *what* it found.
/// Building requires the values andx needs, which is enforced by
/// [`crate::project::import::effective_manifest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    /// `rootProject.name`, or the directory name when the settings file omits it.
    pub name: String,
    /// Gradle module that applies `com.android.application`.
    pub application_module: String,
    /// `applicationId`, when declared.
    pub application_id: Option<String>,
    /// `compileSdk` (minor version included when `compileSdkMinor` is present).
    pub compile_sdk: Option<ApiLevel>,
    /// `minSdk`.
    pub min_sdk: Option<u32>,
    /// `targetSdk`.
    pub target_sdk: Option<ApiLevel>,
    /// Android Gradle Plugin version.
    pub agp: Option<String>,
    /// Gradle version from the wrapper properties.
    pub gradle: Option<String>,
    /// Explicit Kotlin version, when the project declares one.
    pub kotlin: Option<String>,
}

/// Inspects `dir`, which must already be a Gradle Android project.
pub fn detect(dir: &Path) -> Result<Detected> {
    let (settings_path, settings) = read_settings(dir)?;

    let name = assignment(&settings, "rootProject.name")
        .or_else(|| {
            dir.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .filter(|name| !name.trim().is_empty())
        })
        .ok_or_else(|| {
            Error::project("cannot determine the project name")
                .why("the settings file has no rootProject.name and the directory has no name")
                .hint("add `rootProject.name = \"my-app\"` to settings.gradle.kts")
        })?;

    let module = application_module(dir, &settings, &settings_path)?;
    let script_path = module_script(dir, &module)?;
    let script = read(&script_path)?;

    let compile_major = assignment(&script, "compileSdk")
        .or_else(|| assignment(&script, "compileSdkVersion"))
        .and_then(|value| value.parse::<u32>().ok());
    let compile_minor =
        assignment(&script, "compileSdkMinor").and_then(|value| value.parse::<u32>().ok());
    let compile_sdk = compile_major.map(|major| ApiLevel::new(major, compile_minor));

    let min_sdk = assignment(&script, "minSdk")
        .or_else(|| assignment(&script, "minSdkVersion"))
        .and_then(|value| value.parse::<u32>().ok());

    let target_sdk = assignment(&script, "targetSdk")
        .or_else(|| assignment(&script, "targetSdkVersion"))
        .and_then(|value| ApiLevel::parse(&value));

    let (catalog_agp, catalog_kotlin) = catalog_versions(dir);
    let agp = catalog_agp.or_else(|| plugin_version(&script, "com.android.application"));

    Ok(Detected {
        name,
        application_module: module,
        application_id: assignment(&script, "applicationId")
            .or_else(|| assignment(&script, "namespace")),
        compile_sdk,
        min_sdk,
        target_sdk,
        agp,
        gradle: wrapper_version(dir),
        kotlin: catalog_kotlin,
    })
}

/// Reads the settings file, rejecting anything but a Gradle project.
fn read_settings(dir: &Path) -> Result<(PathBuf, String)> {
    for name in SETTINGS_FILES {
        let path = dir.join(name);
        if path.is_file() {
            let text = read(&path)?;
            return Ok((path, text));
        }
    }

    Err(
        Error::project("this directory is not an Android Gradle project")
            .why(format!("none of {} exist here", SETTINGS_FILES.join(", ")))
            .hint("run `andx init <name>` to create a new project"),
    )
}

/// Finds the single module applying the Android application plugin.
fn application_module(dir: &Path, settings: &str, settings_path: &Path) -> Result<String> {
    let mut modules = included_modules(settings);
    if modules.is_empty() {
        // Older projects rely on convention and include `:app` only implicitly.
        modules.push(defaults::APPLICATION_MODULE.to_string());
    }

    let aliases = android_application_aliases(dir);
    let mut applications = Vec::new();
    let mut groovy_only = Vec::new();

    for module in &modules {
        let base = module_dir(dir, module);
        let kotlin = base.join("build.gradle.kts");
        if kotlin.is_file() {
            let script = read(&kotlin)?;
            if applies_android_application(&script, &aliases) {
                applications.push(module.clone());
            }
        } else if base.join("build.gradle").is_file() {
            groovy_only.push(module.clone());
        }
    }

    match applications.as_slice() {
        [only] => Ok(only.clone()),
        [] if !groovy_only.is_empty() => Err(groovy_dsl_error(&groovy_only)),
        [] => Err(Error::project("no Android application module found")
            .why(format!(
                "{} includes {}, but none of them apply the com.android.application plugin",
                settings_path.display(),
                modules.join(", ")
            ))
            .hint("andx imports projects with one com.android.application module")),
        many => Err(
            Error::project("this project has more than one Android application module")
                .why(format!("found: {}", many.join(", ")))
                .hint("andx cannot tell which module to build; run ./gradlew directly"),
        ),
    }
}

/// The Groovy DSL is out of scope; say so instead of reporting "not Android".
fn groovy_dsl_error(modules: &[String]) -> Error {
    Error::project(format!("{} uses the Groovy DSL", modules.join(", ")))
        .why("andx reads Kotlin DSL build scripts only")
        .hint("migrate the module to build.gradle.kts, or run ./gradlew directly")
}

/// Modules named by `include(...)` in a settings file.
fn included_modules(settings: &str) -> Vec<String> {
    let mut modules = Vec::new();
    let mut rest = settings;

    while let Some(start) = rest.find("include(") {
        rest = &rest[start + "include(".len()..];
        let end = rest.find(')').unwrap_or(rest.len());
        let arguments = &rest[..end];
        rest = &rest[end..];

        for literal in quoted_values(arguments) {
            let module = literal.trim_start_matches(':').trim();
            if !module.is_empty() && !modules.iter().any(|seen| seen == module) {
                modules.push(module.to_string());
            }
        }
    }

    modules
}

/// Directory of a Gradle module (`""` means the root project).
fn module_dir(dir: &Path, module: &str) -> PathBuf {
    if module.is_empty() {
        dir.to_path_buf()
    } else {
        dir.join(module)
    }
}

/// Build script path for `module`, rejecting the Groovy DSL.
fn module_script(dir: &Path, module: &str) -> Result<PathBuf> {
    let base = module_dir(dir, module);

    let kotlin = base.join("build.gradle.kts");
    if kotlin.is_file() {
        return Ok(kotlin);
    }

    if base.join("build.gradle").is_file() {
        return Err(groovy_dsl_error(&[module.to_string()]));
    }

    Err(Error::project(format!(
        "cannot find the build script for module `{module}`"
    ))
    .why(format!(
        "neither {}/build.gradle.kts nor {module}/build.gradle exists",
        kotlin.display()
    ))
    .hint("check the include(...) entries in settings.gradle.kts"))
}

/// Catalog plugin aliases that resolve to `com.android.application`.
///
/// AGP's own templates apply the plugin as `alias(libs.plugins.android.application)`
/// rather than by id, so the catalog is what tells andx which alias is the
/// Android application plugin.
fn android_application_aliases(dir: &Path) -> Vec<String> {
    let Some(plugins) = catalog_plugins(dir) else {
        return Vec::new();
    };

    plugins
        .iter()
        .filter(|(_, id)| *id == "com.android.application")
        .map(|(alias, _)| format!("libs.plugins.{}", alias.replace('-', ".")))
        .collect()
}

/// `plugins` table of the version catalog as `(alias, plugin id)` pairs.
fn catalog_plugins(dir: &Path) -> Option<Vec<(String, String)>> {
    for name in CATALOG_FILES {
        let Ok(text) = std::fs::read_to_string(dir.join(name)) else {
            continue;
        };
        let Ok(value) = toml::from_str::<toml::Value>(&text) else {
            continue;
        };
        // A catalog without a `plugins` table simply has no aliases to resolve.
        let table = value.get("plugins").and_then(toml::Value::as_table)?;
        return Some(
            table
                .iter()
                .filter_map(|(alias, entry)| {
                    let id = entry.get("id")?.as_str()?;
                    Some((alias.clone(), id.to_string()))
                })
                .collect(),
        );
    }
    None
}

/// True when a build script applies `com.android.application`.
fn applies_android_application(script: &str, aliases: &[String]) -> bool {
    let text = strip_comments(script);
    text.contains("com.android.application")
        || aliases.iter().any(|alias| text.contains(alias.as_str()))
}

/// AGP and Kotlin versions from the version catalog.
fn catalog_versions(dir: &Path) -> (Option<String>, Option<String>) {
    for name in CATALOG_FILES {
        let path = dir.join(name);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = toml::from_str::<toml::Value>(&text) else {
            continue;
        };
        let versions = value.get("versions");
        let read = |key: &str| {
            versions
                .and_then(|table| table.get(key))
                .and_then(toml::Value::as_str)
                .map(str::to_string)
        };
        return (read("agp"), read("kotlin"));
    }
    (None, None)
}

/// Gradle version declared by the wrapper.
fn wrapper_version(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(WRAPPER_PROPERTIES)).ok()?;
    version_from_distribution_url(&text)
}

/// Extracts `9.9.3` from `distributionUrl=.../gradle-9.9.3-bin.zip`.
fn version_from_distribution_url(properties: &str) -> Option<String> {
    let url = properties
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix("distributionUrl"))?
        .trim_start()
        .strip_prefix('=')?
        .trim();

    let file = url.rsplit('/').next()?;
    // Some projects write `gradle-9.9.3-bin.zip`, others `gradle-9.9.3-all.zip`.
    let version = file.strip_prefix("gradle-")?;
    let version = version
        .strip_suffix("-bin.zip")
        .or_else(|| version.strip_suffix("-all.zip"))
        .or_else(|| version.strip_suffix(".zip"))?;

    Some(version.to_string())
}

/// Literal on the right-hand side of `key = ...`, ignoring comments.
///
/// Matches `compileSdk = 37`, `applicationId = "com.example"`, and the same
/// assignments inside a one-line DSL block such as `android { compileSdk = 36 }`.
/// The key must be a whole word and be followed by `=`, so `minSdkVersion` is
/// never mistaken for `minSdk`, nor `compileSdkMinor` for `compileSdk`.
fn assignment(text: &str, key: &str) -> Option<String> {
    let text = strip_comments(text);
    let mut from = 0;

    while let Some(offset) = text[from..].find(key) {
        let start = from + offset;
        let ends = start + key.len();

        let starts_word = text[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'));

        if starts_word
            && let Some(rest) = text[ends..].trim_start().strip_prefix('=')
            && let Some(value) = literal(rest.trim())
        {
            return Some(value);
        }

        from = ends;
    }

    None
}

/// Version declared next to `id("<plugin>")`.
///
/// Only the `version "x"` / `version("x")` forms count: `versionCode` and
/// `versionName` follow the plugin id in a normal module script and must not be
/// reported as the plugin version.
fn plugin_version(script: &str, plugin: &str) -> Option<String> {
    let text = strip_comments(script);
    let needle = format!("\"{plugin}\"");
    let mut from = 0;

    while let Some(offset) = text[from..].find(&needle) {
        let start = from + offset + needle.len();
        from = start;

        let Some(rest) = text[start..].trim_start().strip_prefix("version") else {
            continue;
        };
        let rest = rest.trim_start();
        let argument = rest.strip_prefix('(').map_or(rest, str::trim_start);

        if argument.starts_with('"')
            && let Some(value) = literal(argument)
        {
            return Some(value);
        }
    }

    None
}

/// String literal or bare token (`37`, `37.2`) at the start of `text`.
fn literal(text: &str) -> Option<String> {
    if let Some(rest) = text.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some(rest[..end].to_string());
    }

    let token: String = text
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .collect();

    (!token.is_empty()).then_some(token)
}

/// All `"..."` literals in `text`.
fn quoted_values(text: &str) -> Vec<String> {
    text.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// Drops `//` line comments that are not inside a string literal.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let mut in_string = false;
        let mut cut = line.len();
        let bytes: Vec<char> = line.chars().collect();
        let mut index = 0;
        while index < bytes.len() {
            let c = bytes[index];
            if c == '"' {
                in_string = !in_string;
            } else if !in_string && c == '/' && bytes.get(index + 1) == Some(&'/') {
                cut = index;
                break;
            }
            index += 1;
        }
        out.extend(line.chars().take(cut));
        out.push('\n');
    }
    out
}

/// Reads a file, mapping IO errors to the four-part error contract.
fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|err| Error::io(path, err))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, contents).expect("write");
    }

    /// A minimal but realistic Kotlin DSL Android project.
    fn fixture(root: &Path) {
        write(
            root,
            "settings.gradle.kts",
            r#"pluginManagement { repositories { google() } }
dependencyResolutionManagement { repositories { google() } }
rootProject.name = "existing-app"
include(":app")
"#,
        );
        write(
            root,
            "gradle/libs.versions.toml",
            r#"[versions]
agp = "9.5.3"
kotlin = "2.2.10"

[plugins]
android-application = { id = "com.android.application", version.ref = "agp" }
"#,
        );
        write(
            root,
            "gradle/wrapper/gradle-wrapper.properties",
            "distributionBase=GRADLE_USER_HOME\ndistributionUrl=https\\://services.gradle.org/distributions/gradle-9.9.3-bin.zip\n",
        );
        write(
            root,
            "app/build.gradle.kts",
            r#"plugins {
    alias(libs.plugins.android.application)
}

android {
    namespace = "com.example.existing"
    compileSdk = 37
    compileSdkMinor = 2

    defaultConfig {
        applicationId = "com.example.existing"
        minSdk = 24
        targetSdk = 37
    }
}
"#,
        );
    }

    #[test]
    fn detects_a_conventional_android_project() {
        let dir = tempfile::tempdir().expect("tempdir");
        fixture(dir.path());

        let found = detect(dir.path()).expect("detect");
        assert_eq!(found.name, "existing-app");
        assert_eq!(found.application_module, "app");
        assert_eq!(
            found.application_id.as_deref(),
            Some("com.example.existing")
        );
        assert_eq!(found.compile_sdk, Some(ApiLevel::new(37, Some(2))));
        assert_eq!(found.min_sdk, Some(24));
        assert_eq!(found.target_sdk, Some(ApiLevel::new(37, None)));
        assert_eq!(found.agp.as_deref(), Some("9.5.3"));
        assert_eq!(found.gradle.as_deref(), Some("9.9.3"));
        assert_eq!(found.kotlin.as_deref(), Some("2.2.10"));
    }

    #[test]
    fn detects_a_module_with_a_custom_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        fixture(dir.path());
        std::fs::remove_file(dir.path().join("settings.gradle.kts")).expect("remove");
        std::fs::rename(dir.path().join("app"), dir.path().join("mobile")).expect("rename");
        write(
            dir.path(),
            "settings.gradle.kts",
            "rootProject.name = \"existing-app\"\ninclude(\":mobile\")\n",
        );

        let found = detect(dir.path()).expect("detect");
        assert_eq!(found.application_module, "mobile");
    }

    #[test]
    fn a_directory_without_settings_is_not_a_project() {
        let dir = tempfile::tempdir().expect("tempdir");
        let err = detect(dir.path()).unwrap_err();
        assert_eq!(err.kind(), crate::error::ErrorKind::Project);
        assert!(err.summary().contains("not an Android Gradle project"));
    }

    #[test]
    fn a_library_only_project_has_no_application_module() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(
            dir.path(),
            "settings.gradle.kts",
            "rootProject.name = \"lib\"\ninclude(\":core\")\n",
        );
        write(
            dir.path(),
            "core/build.gradle.kts",
            "plugins { id(\"com.android.library\") }\n",
        );

        let err = detect(dir.path()).unwrap_err();
        assert!(err.summary().contains("no Android application module"));
    }

    #[test]
    fn two_application_modules_are_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(
            dir.path(),
            "settings.gradle.kts",
            "rootProject.name = \"two\"\ninclude(\":one\", \":two\")\n",
        );
        for module in ["one", "two"] {
            write(
                dir.path(),
                &format!("{module}/build.gradle.kts"),
                "plugins { id(\"com.android.application\") }\n",
            );
        }

        let err = detect(dir.path()).unwrap_err();
        assert!(
            err.summary()
                .contains("more than one Android application module")
        );
    }

    #[test]
    fn the_groovy_dsl_is_reported_not_guessed() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(
            dir.path(),
            "settings.gradle.kts",
            "rootProject.name = \"groovy\"\ninclude(\":app\")\n",
        );
        write(
            dir.path(),
            "app/build.gradle",
            "plugins { id 'com.android.application' }\n",
        );

        let err = detect(dir.path()).unwrap_err();
        assert!(err.summary().contains("Groovy DSL"), "{err:?}");
    }

    #[test]
    fn missing_versions_stay_none_instead_of_defaulting() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(
            dir.path(),
            "settings.gradle.kts",
            "rootProject.name = \"bare\"\ninclude(\":app\")\n",
        );
        write(
            dir.path(),
            "app/build.gradle.kts",
            "plugins { id(\"com.android.application\") }\nandroid { compileSdk = 36 }\n",
        );

        let found = detect(dir.path()).expect("detect");
        assert!(found.agp.is_none(), "AGP must not be invented");
        assert!(found.gradle.is_none(), "Gradle must not be invented");
        assert_eq!(found.min_sdk, None);
        assert_eq!(found.compile_sdk, Some(ApiLevel::new(36, None)));
    }

    #[test]
    fn comments_do_not_supply_values() {
        let text = "// compileSdk = 36\ncompileSdk = 35\n";
        assert_eq!(assignment(text, "compileSdk").as_deref(), Some("35"));
    }

    #[test]
    fn similar_keys_are_not_matched() {
        let text = "minSdkVersion = 21\n";
        assert_eq!(assignment(text, "minSdk"), None);
        assert_eq!(assignment(text, "minSdkVersion").as_deref(), Some("21"));
    }

    #[test]
    fn distribution_url_forms_are_understood() {
        assert_eq!(
            version_from_distribution_url(
                "distributionUrl=https\\://services.gradle.org/distributions/gradle-9.9.3-bin.zip"
            )
            .as_deref(),
            Some("9.9.3")
        );
        assert_eq!(
            version_from_distribution_url("distributionUrl=https\\://x/gradle-8.14-all.zip")
                .as_deref(),
            Some("8.14")
        );
        assert_eq!(version_from_distribution_url("distributionUrl="), None);
    }

    #[test]
    fn include_parsing_handles_several_forms() {
        assert_eq!(
            included_modules("include(\":app\")"),
            vec!["app".to_string()]
        );
        assert_eq!(
            included_modules("include(\":one\", \":two\")"),
            vec!["one".to_string(), "two".to_string()]
        );
        assert_eq!(
            included_modules("include(\n  \":lib:core\",\n  \":app\",\n)"),
            vec!["lib:core".to_string(), "app".to_string()]
        );
        assert!(included_modules("rootProject.name = \"x\"").is_empty());
    }
}
