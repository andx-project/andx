//! Project template generation and managed-region syncing.
//!
//! Generated projects are ordinary Gradle projects: deleting andx still leaves a
//! project that builds with `./gradlew assembleDebug` (`docs/project-format.md`).
//!
//! Files carry `andx:managed-begin/end` markers. `andx init --sync` rewrites
//! only those regions, so dependencies and anything else the user adds survive.
//! A file whose markers were deleted is rebuilt from the template instead, with
//! the user-owned `dependencies` block carried over and the original backed up.

use std::path::{Path, PathBuf};

use crate::config::AndxManifest;
use crate::config::model::defaults;
use crate::error::{Error, Result};

pub mod discover;
pub mod import;
pub mod local_properties;

/// Files this module generates, relative to the project root.
pub const GENERATED_FILES: &[&str] = &[
    "settings.gradle.kts",
    "build.gradle.kts",
    "gradle.properties",
    "gradle/libs.versions.toml",
    "app/build.gradle.kts",
    "app/src/main/AndroidManifest.xml",
];

/// Marker style for a file type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comment {
    /// `//` for Kotlin scripts.
    Slash,
    /// `#` for TOML/properties.
    Hash,
}

impl Comment {
    fn prefix(self) -> &'static str {
        match self {
            Comment::Slash => "//",
            Comment::Hash => "#",
        }
    }
}

/// Wraps `body` in managed markers.
pub fn region(comment: Comment, name: &str, body: &str) -> String {
    let p = comment.prefix();
    format!("{p} andx:managed-begin {name}\n{body}{p} andx:managed-end {name}\n")
}

/// Replaces the managed region `name`, preserving everything outside it.
///
/// Returns the input unchanged when the markers are absent, so a user-modified
/// file is never silently destroyed. [`sync`] handles that case separately, by
/// rebuilding the file from the template and backing up the original.
pub fn replace_region(text: &str, comment: Comment, name: &str, body: &str) -> String {
    let p = comment.prefix();
    let begin = format!("{p} andx:managed-begin {name}");
    let end = format!("{p} andx:managed-end {name}");

    let Some(start) = text.find(&begin) else {
        return text.to_string();
    };
    let Some(end_offset) = text[start..].find(&end) else {
        return text.to_string();
    };
    let end_index = start + end_offset + end.len();

    // Keep the trailing newline structure intact.
    let tail_start = if text[end_index..].starts_with('\n') {
        end_index + 1
    } else {
        end_index
    };

    let mut out = String::with_capacity(text.len() + body.len());
    out.push_str(&text[..start]);
    out.push_str(&region(comment, name, body));
    out.push_str(&text[tail_start..]);
    out
}

/// The Kotlin source directory for an application id.
pub fn package_path(app_id: &str) -> PathBuf {
    let mut path = PathBuf::new();
    for segment in app_id.split('.') {
        path.push(segment);
    }
    path
}

/// `gradle.properties` contents.
pub fn gradle_properties() -> String {
    let body = "org.gradle.jvmargs=-Xmx2048m -Dfile.encoding=UTF-8\nandroid.useAndroidX=true\n";
    region(Comment::Hash, "properties", body)
}

/// `gradle/libs.versions.toml` contents.
pub fn version_catalog(manifest: &AndxManifest) -> String {
    let body = format!(
        r#"[versions]
agp = "{agp}"
kotlin = "{kotlin}"
composeBom = "{bom}"
activityCompose = "1.13.0"
coreKtx = "1.19.1"
lifecycleRuntimeKtx = "2.11.1"

[libraries]
androidx-core-ktx = {{ module = "androidx.core:core-ktx", version.ref = "coreKtx" }}
androidx-lifecycle-runtime-ktx = {{ module = "androidx.lifecycle:lifecycle-runtime-ktx", version.ref = "lifecycleRuntimeKtx" }}
androidx-activity-compose = {{ module = "androidx.activity:activity-compose", version.ref = "activityCompose" }}
androidx-compose-bom = {{ module = "androidx.compose:compose-bom", version.ref = "composeBom" }}
androidx-compose-ui = {{ module = "androidx.compose.ui:ui" }}
androidx-compose-ui-graphics = {{ module = "androidx.compose.ui:ui-graphics" }}
androidx-compose-material3 = {{ module = "androidx.compose.material3:material3" }}

[plugins]
android-application = {{ id = "com.android.application", version.ref = "agp" }}
compose-compiler = {{ id = "org.jetbrains.kotlin.plugin.compose", version.ref = "kotlin" }}
"#,
        agp = manifest.agp.version,
        kotlin = manifest.kotlin.effective_version(),
        bom = manifest.compose.bom,
    );
    region(Comment::Hash, "catalog", &body)
}

/// `settings.gradle.kts` contents.
pub fn settings_script(manifest: &AndxManifest) -> String {
    let (plugin_repos, dep_repos) = match &manifest.mirror.maven {
        Some(mirror) => (
            format!(
                "        maven {{\n            url = uri(\"{mirror}\")\n        }}\n        google()\n        mavenCentral()\n        gradlePluginPortal()\n"
            ),
            format!(
                "        maven {{\n            url = uri(\"{mirror}\")\n        }}\n        google()\n        mavenCentral()\n"
            ),
        ),
        None => (
            "        google()\n        mavenCentral()\n        gradlePluginPortal()\n".to_string(),
            "        google()\n        mavenCentral()\n".to_string(),
        ),
    };

    let body = format!(
        r#"pluginManagement {{
    repositories {{
{plugin_repos}    }}
}}

dependencyResolutionManagement {{
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {{
{dep_repos}    }}
}}
"#
    );

    format!(
        "{}\nrootProject.name = \"{}\"\ninclude(\":app\")\n",
        region(Comment::Slash, "settings", &body),
        manifest.project.name
    )
}

/// Root `build.gradle.kts` contents.
pub fn root_build_script() -> String {
    let body = r#"plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.compose.compiler) apply false
}
"#;
    region(Comment::Slash, "root-plugins", body)
}

/// `app/build.gradle.kts` contents.
///
/// The `android {}` block is managed; the dependency block is user-owned and only
/// seeded on first generation.
pub fn app_build_script(manifest: &AndxManifest) -> String {
    let android = &manifest.android;
    let compile = android.compile_sdk();
    let target = android.target_sdk();

    let minor_line = match compile.minor() {
        Some(minor) => format!("    compileSdkMinor = {minor}\n"),
        None => String::new(),
    };

    let compose_plugin = if manifest.compose.enabled {
        "    alias(libs.plugins.compose.compiler)\n"
    } else {
        ""
    };

    let signing_block = match &manifest.signing {
        Some(signing) => format!(
            r#"    signingConfigs {{
        create("release") {{
            // `store_file` is documented as relative to the project root, and
            // this script lives in `app/`, so anchor it explicitly.
            storeFile = rootProject.file("{store_file}")
            storePassword = System.getenv("{store_env}")
            keyAlias = "{alias}"
            keyPassword = System.getenv("{key_env}")
        }}
    }}

    buildTypes {{
        release {{
            signingConfig = signingConfigs.getByName("release")
        }}
    }}

"#,
            store_file = signing.store_file,
            store_env = signing.store_password_env,
            alias = signing.key_alias,
            key_env = signing.effective_key_password_env(),
        ),
        None => String::new(),
    };

    let compose_features = if manifest.compose.enabled {
        "    buildFeatures {\n        compose = true\n    }\n\n"
    } else {
        ""
    };

    let managed = format!(
        r#"plugins {{
    alias(libs.plugins.android.application)
{compose_plugin}}}

android {{
    namespace = "{app_id}"
    compileSdk = {compile_major}
{minor_line}
    defaultConfig {{
        applicationId = "{app_id}"
        minSdk = {min_sdk}
        targetSdk = {target}
        versionCode = 1
        versionName = "1.0"
    }}

{signing_block}{compose_features}    compileOptions {{
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }}
}}
"#,
        app_id = manifest.app_id(),
        compile_major = compile.major(),
        min_sdk = android.min_sdk(),
        target = target.major(),
    );

    let dependencies = r#"dependencies {
    // Add your dependencies here; andx never rewrites this block.
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.material3)
}
"#;

    format!(
        "{}\n{}",
        region(Comment::Slash, "android-config", &managed),
        dependencies
    )
}

/// `app/src/main/AndroidManifest.xml` contents.
pub fn manifest_xml(manifest: &AndxManifest) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android">

    <application
        android:label="{name}">
        <activity
            android:name=".MainActivity"
            android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>

</manifest>
"#,
        name = manifest.project.name
    )
}

/// Main activity source, showing the greeting from `TARGET.md`.
pub fn main_activity(manifest: &AndxManifest) -> String {
    format!(
        r#"package {app_id}

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier

class MainActivity : ComponentActivity() {{
    override fun onCreate(savedInstanceState: Bundle?) {{
        super.onCreate(savedInstanceState)
        setContent {{
            MaterialTheme {{
                Surface(modifier = Modifier.fillMaxSize()) {{
                    Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {{
                        Text("Hello, andx!")
                    }}
                }}
            }}
        }}
    }}
}}
"#,
        app_id = manifest.app_id()
    )
}

/// Planned file contents, relative path → text.
pub fn render_all(manifest: &AndxManifest) -> Vec<(PathBuf, String)> {
    let source = PathBuf::from("app/src/main/kotlin")
        .join(package_path(&manifest.app_id()))
        .join("MainActivity.kt");

    vec![
        (
            PathBuf::from("settings.gradle.kts"),
            settings_script(manifest),
        ),
        (PathBuf::from("build.gradle.kts"), root_build_script()),
        (PathBuf::from("gradle.properties"), gradle_properties()),
        (
            PathBuf::from("gradle/libs.versions.toml"),
            version_catalog(manifest),
        ),
        (
            PathBuf::from("app/build.gradle.kts"),
            app_build_script(manifest),
        ),
        (
            PathBuf::from("app/src/main/AndroidManifest.xml"),
            manifest_xml(manifest),
        ),
        (source, main_activity(manifest)),
    ]
}

/// Files andx owns: produced by `init`, rewritten by `--sync`.
///
/// Every entry carries managed markers, except when the file is missing entirely
/// or a user removed them — both of which [`managed_drift`] reports and [`sync`]
/// repairs from the template (`docs/project-format.md` §4).
const SYNCABLE: &[&str] = &[
    "settings.gradle.kts",
    "build.gradle.kts",
    "gradle.properties",
    "gradle/libs.versions.toml",
    "app/build.gradle.kts",
];

/// How a project file disagrees with `andx.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drift {
    /// The managed region still exists but renders differently.
    Stale,
    /// The file exists, but its `andx:managed-begin/end` markers are gone.
    MarkersMissing,
    /// A file andx generates is no longer on disk.
    Missing,
}

impl Drift {
    /// Short phrase used in diagnostics.
    pub fn describe(self) -> &'static str {
        match self {
            Drift::Stale => "still holds a configuration generated from an older andx.toml",
            Drift::MarkersMissing => "lost its andx:managed-begin/end markers",
            Drift::Missing => "is missing",
        }
    }
}

/// One drifted file plus why it drifted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drifted {
    /// Path relative to the project root.
    pub path: PathBuf,
    /// What kind of disagreement was found.
    pub kind: Drift,
}

impl Drifted {
    /// `"<path> <description>"`, for a human-readable error line.
    pub fn summary(&self) -> String {
        format!("{} {}", self.path.display(), self.kind.describe())
    }
}

/// Writes a fresh project into `dir`, refusing to clobber an existing project.
pub fn generate(dir: &Path, manifest: &AndxManifest) -> Result<Vec<PathBuf>> {
    let files = render_all(manifest);

    let conflicts: Vec<&PathBuf> = files
        .iter()
        .map(|(path, _)| path)
        .filter(|path| dir.join(path).exists())
        .collect();

    if !conflicts.is_empty() {
        return Err(Error::project(format!(
            "cannot create the project: {} already exists",
            conflicts[0].display()
        ))
        .why(format!("{} file(s) would be overwritten", conflicts.len()))
        .hint(format!(
            "choose another directory, or run `andx init --sync` inside {}",
            dir.display()
        )));
    }

    let mut written = Vec::new();
    for (relative, contents) in files {
        let target = dir.join(&relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
        }
        std::fs::write(&target, contents).map_err(|err| Error::io(&target, err))?;
        written.push(relative);
    }

    Ok(written)
}

/// Rewrites managed regions in place, backing up each changed file.
///
/// Repairs three cases, so a project never gets stuck: a stale managed region is
/// rewritten surgically, and a deleted file or deleted markers are regenerated
/// from the template. The `dependencies` block stays user-owned throughout.
pub fn sync(dir: &Path, manifest: &AndxManifest) -> Result<Vec<PathBuf>> {
    let mut changed = Vec::new();

    for relative in SYNCABLE {
        let path = dir.join(relative);

        // Nothing to preserve: a missing file is simply regenerated.
        if !path.is_file() {
            let Some(contents) = rendered_file(relative, manifest) else {
                continue;
            };
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
            }
            std::fs::write(&path, contents).map_err(|err| Error::io(&path, err))?;
            changed.push(PathBuf::from(relative));
            continue;
        }

        let existing = std::fs::read_to_string(&path).map_err(|err| Error::io(&path, err))?;

        // Without markers there is no region to splice, so rebuild the file.
        let updated = if markers_present(&existing, relative) {
            updated_file(relative, &existing, manifest)
        } else {
            rebuilt_file(relative, &existing, manifest).unwrap_or_else(|| existing.clone())
        };

        if updated != existing {
            let backup = path.with_extension("andx-bak");
            std::fs::write(&backup, &existing).map_err(|err| Error::io(&backup, err))?;
            std::fs::write(&path, updated).map_err(|err| Error::io(&path, err))?;
            changed.push(PathBuf::from(relative));
        }
    }

    Ok(changed)
}

/// Managed files that no longer match `andx.toml` (read-only).
///
/// `docs/project-format.md` §4: `andx build` reports drift instead of silently
/// building with a stale configuration — a `[signing]` section added to
/// `andx.toml` after `andx init` would otherwise never reach Gradle.
///
/// A deleted file or deleted markers count as drift too: both leave the build
/// using files andx no longer controls, and both are repairable by `--sync`.
pub fn managed_drift(dir: &Path, manifest: &AndxManifest) -> Result<Vec<Drifted>> {
    let mut drifted = Vec::new();

    for relative in SYNCABLE {
        let path = dir.join(relative);

        if !path.is_file() {
            drifted.push(Drifted {
                path: PathBuf::from(relative),
                kind: Drift::Missing,
            });
            continue;
        }

        let existing = std::fs::read_to_string(&path).map_err(|err| Error::io(&path, err))?;

        if !markers_present(&existing, relative) {
            drifted.push(Drifted {
                path: PathBuf::from(relative),
                kind: Drift::MarkersMissing,
            });
            continue;
        }

        if updated_file(relative, &existing, manifest) != existing {
            drifted.push(Drifted {
                path: PathBuf::from(relative),
                kind: Drift::Stale,
            });
        }
    }

    Ok(drifted)
}

/// The marker comment style and region name a file uses.
fn managed_region(relative: &str) -> Option<(Comment, &'static str)> {
    match relative {
        "gradle/libs.versions.toml" => Some((Comment::Hash, "catalog")),
        "gradle.properties" => Some((Comment::Hash, "properties")),
        "settings.gradle.kts" => Some((Comment::Slash, "settings")),
        "build.gradle.kts" => Some((Comment::Slash, "root-plugins")),
        "app/build.gradle.kts" => Some((Comment::Slash, "android-config")),
        _ => None,
    }
}

/// The complete template for a managed file.
fn rendered_file(relative: &str, manifest: &AndxManifest) -> Option<String> {
    match relative {
        "settings.gradle.kts" => Some(settings_script(manifest)),
        "build.gradle.kts" => Some(root_build_script()),
        "gradle.properties" => Some(gradle_properties()),
        "gradle/libs.versions.toml" => Some(version_catalog(manifest)),
        "app/build.gradle.kts" => Some(app_build_script(manifest)),
        _ => None,
    }
}

/// Whether both markers of a file's managed region are still there.
fn markers_present(text: &str, relative: &str) -> bool {
    let Some((comment, name)) = managed_region(relative) else {
        return true;
    };
    let p = comment.prefix();
    text.contains(&format!("{p} andx:managed-begin {name}"))
        && text.contains(&format!("{p} andx:managed-end {name}"))
}

/// Replaces the managed region of one file, leaving user content untouched.
fn updated_file(relative: &str, existing: &str, manifest: &AndxManifest) -> String {
    let (Some((comment, name)), Some(rendered)) =
        (managed_region(relative), rendered_file(relative, manifest))
    else {
        return existing.to_string();
    };

    replace_region(existing, comment, name, tail_of(&rendered, comment, name))
}

/// Rebuilds a whole file whose markers were removed.
///
/// The `dependencies` block in `app/build.gradle.kts` is the one thing andx never
/// owns, so it is carried over from the existing file when it can be found.
fn rebuilt_file(relative: &str, existing: &str, manifest: &AndxManifest) -> Option<String> {
    let rendered = rendered_file(relative, manifest)?;
    if relative != "app/build.gradle.kts" {
        return Some(rendered);
    }

    let (Some((start, end)), Some((user_start, user_end))) =
        (dependencies_span(&rendered), dependencies_span(existing))
    else {
        return Some(rendered);
    };

    let mut rebuilt = rendered;
    rebuilt.replace_range(start..end, &existing[user_start..user_end]);
    Some(rebuilt)
}

/// Byte span of the `dependencies { ... }` block, closing brace included.
///
/// The block ends at the first brace in column 0, which is how the template
/// (and Kotlin DSL by convention) closes it. Matching on `"\n}\n"` instead would
/// fail on a file whose last line has no trailing newline, and the caller would
/// then drop the user's dependencies.
fn dependencies_span(text: &str) -> Option<(usize, usize)> {
    let needle = "dependencies {";
    let start = text.find(needle)?;
    let rest = &text[start + needle.len()..];
    let end = rest.find("\n}").map_or(rest.len(), |offset| offset + 2);
    Some((start, start + needle.len() + end))
}

/// Extracts the inner body of a managed region from rendered text.
fn tail_of<'a>(rendered: &'a str, comment: Comment, name: &'a str) -> &'a str {
    let p = comment.prefix();
    let begin = format!("{p} andx:managed-begin {name}\n");
    let end = format!("{p} andx:managed-end {name}");

    let Some(start) = rendered.find(&begin) else {
        return rendered;
    };
    let body_start = start + begin.len();
    match rendered[body_start..].find(&end) {
        Some(offset) => &rendered[body_start..body_start + offset],
        None => &rendered[body_start..],
    }
}

/// The default manifest for `andx init <name>`.
pub fn default_manifest(name: &str) -> AndxManifest {
    let mut manifest: AndxManifest = toml::from_str(&format!("[project]\nname = \"{name}\"\n"))
        .expect("built-in template must parse");

    manifest.andx_version = Some(env!("CARGO_PKG_VERSION").to_string());
    manifest
}

/// True when the current andx's template constants differ from the manifest's.
pub fn template_is_stale(manifest: &AndxManifest) -> bool {
    manifest.andx_version.as_deref() != Some(env!("CARGO_PKG_VERSION"))
}

/// Convenience accessor for the default Compose BOM.
pub fn default_bom() -> &'static str {
    defaults::COMPOSE_BOM
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(name: &str) -> AndxManifest {
        default_manifest(name)
    }

    #[test]
    fn package_path_joins_id_segments() {
        assert_eq!(
            package_path("com.example.hello"),
            PathBuf::from("com/example/hello")
        );
    }

    #[test]
    fn generated_app_script_pins_the_verified_sdk_levels() {
        let script = app_build_script(&manifest("hello"));
        assert!(script.contains("namespace = \"com.example.hello\""));
        assert!(script.contains("compileSdk = 37"));
        assert!(script.contains("compileSdkMinor = 2"));
        assert!(script.contains("minSdk = 24"));
        assert!(script.contains("targetSdk = 37"));
        assert!(script.contains("alias(libs.plugins.compose.compiler)"));
    }

    #[test]
    fn catalog_matches_the_agp_bundled_kotlin() {
        let catalog = version_catalog(&manifest("hello"));
        assert!(catalog.contains("agp = \"9.5.3\""));
        assert!(catalog.contains("kotlin = \"2.2.10\""));
        assert!(catalog.contains("composeBom = \"2026.11.01\""));
    }

    #[test]
    fn generated_scripts_carry_managed_markers() {
        let m = manifest("hello");
        assert!(app_build_script(&m).contains("// andx:managed-begin android-config"));
        assert!(settings_script(&m).contains("// andx:managed-begin settings"));
        assert!(gradle_properties().contains("# andx:managed-begin properties"));
    }

    #[test]
    fn region_replacement_preserves_user_content() {
        let original = "before\n\
// andx:managed-begin x\n\
old body\n\
// andx:managed-end x\n\
dependencies {\n    implementation(\"user:lib:1.0\")\n}\n";

        let updated = replace_region(original, Comment::Slash, "x", "new body\n");

        assert!(updated.contains("new body"));
        assert!(!updated.contains("old body"));
        assert!(updated.contains("user:lib:1.0"), "user block must survive");
        assert!(updated.starts_with("before\n"));
    }

    #[test]
    fn region_replacement_is_a_noop_without_markers() {
        let original = "just user content\n";
        let updated = replace_region(original, Comment::Slash, "x", "new");
        assert_eq!(updated, original);
    }

    #[test]
    fn generate_writes_every_file_and_creates_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest("hello");

        let written = generate(dir.path(), &m).expect("generate");
        assert!(written.len() >= 6);
        assert!(
            dir.path()
                .join("app/src/main/kotlin/com/example/hello/MainActivity.kt")
                .is_file()
        );
        assert!(dir.path().join("gradle/libs.versions.toml").is_file());
    }

    #[test]
    fn generate_refuses_to_overwrite_existing_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest("hello");
        generate(dir.path(), &m).expect("first");

        let err = generate(dir.path(), &m).unwrap_err();
        assert_eq!(err.kind(), crate::error::ErrorKind::Project);
        assert!(err.hint_text().is_some());
    }

    #[test]
    fn sync_updates_managed_regions_and_keeps_dependencies() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest("hello");
        generate(dir.path(), &m).expect("generate");

        // Simulate a user adding a dependency and bumping a managed value.
        let app = dir.path().join("app/build.gradle.kts");
        let text = std::fs::read_to_string(&app).expect("read");
        let text = text.replace(
            "    implementation(libs.androidx.core.ktx)",
            "    implementation(libs.androidx.core.ktx)\n    implementation(\"com.squareup.okhttp3:okhttp:5.0.0\")",
        );
        std::fs::write(&app, &text).expect("write");

        let mut bumped = m.clone();
        bumped.android.min_sdk = Some(26);
        let changed = sync(dir.path(), &bumped).expect("sync");

        assert!(changed.iter().any(|p| p.ends_with("app/build.gradle.kts")));
        let updated = std::fs::read_to_string(&app).expect("read");
        assert!(
            updated.contains("minSdk = 26"),
            "managed value should update"
        );
        assert!(updated.contains("okhttp"), "user dependency must survive");
        assert!(app.with_extension("andx-bak").is_file(), "backup expected");
    }

    #[test]
    fn sync_reports_nothing_when_already_current() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest("hello");
        generate(dir.path(), &m).expect("generate");

        let changed = sync(dir.path(), &m).expect("sync");
        assert!(changed.is_empty(), "changed: {changed:?}");
    }

    #[test]
    fn default_manifest_records_the_generating_version() {
        let m = manifest("hello");
        assert_eq!(m.andx_version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
        assert!(!template_is_stale(&m));

        let mut older = m.clone();
        older.andx_version = Some("0.0.1".to_string());
        assert!(template_is_stale(&older));
    }

    #[test]
    fn mirror_is_written_into_settings_when_configured() {
        let mut m = manifest("hello");
        m.mirror.maven = Some("https://mirror.example.com/maven".to_string());

        let settings = settings_script(&m);
        assert!(settings.contains("https://mirror.example.com/maven"));
        assert!(settings.contains("gradlePluginPortal()"));
    }

    #[test]
    fn signing_config_is_emitted_only_when_configured() {
        let m = manifest("hello");
        assert!(!app_build_script(&m).contains("signingConfigs"));

        let mut signed = m.clone();
        signed.signing = Some(crate::config::SigningSection {
            store_file: "release.keystore".to_string(),
            key_alias: "release".to_string(),
            store_password_env: "ANDX_STORE_PASSWORD".to_string(),
            key_password_env: None,
        });
        let script = app_build_script(&signed);
        assert!(script.contains("signingConfigs"));
        assert!(script.contains("System.getenv(\"ANDX_STORE_PASSWORD\")"));
        assert!(script.contains("release.keystore"));
        assert!(
            script.contains("System.getenv(\"ANDX_STORE_PASSWORD\")"),
            "key password defaults to the store password"
        );
        assert!(
            script.contains("rootProject.file(\"release.keystore\")"),
            "store_file is relative to the project root, not to app/"
        );
    }

    #[test]
    fn managed_drift_is_empty_right_after_generate() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest("hello");
        generate(dir.path(), &m).expect("generate");

        let drift = managed_drift(dir.path(), &m).expect("drift");
        assert!(drift.is_empty(), "drift: {drift:?}");
    }

    #[test]
    fn managed_drift_detects_a_changed_manifest() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest("hello");
        generate(dir.path(), &m).expect("generate");

        // Adding [signing] after init must be reported, not silently ignored.
        let mut signed = m.clone();
        signed.signing = Some(crate::config::SigningSection {
            store_file: "release.keystore".to_string(),
            key_alias: "release".to_string(),
            store_password_env: "ANDX_STORE_PASSWORD".to_string(),
            key_password_env: None,
        });

        let drift = managed_drift(dir.path(), &signed).expect("drift");
        assert!(
            drift
                .iter()
                .any(|d| d.path.ends_with("app/build.gradle.kts") && d.kind == Drift::Stale),
            "drift: {drift:?}"
        );
    }

    #[test]
    fn managed_drift_ignores_user_owned_content() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest("hello");
        generate(dir.path(), &m).expect("generate");

        let app = dir.path().join("app/build.gradle.kts");
        let text = std::fs::read_to_string(&app).expect("read");
        std::fs::write(
            &app,
            text.replace(
                "    implementation(libs.androidx.core.ktx)",
                "    implementation(libs.androidx.core.ktx)\n    implementation(\"com.squareup.okhttp3:okhttp:5.0.0\")",
            ),
        )
        .expect("write");

        let drift = managed_drift(dir.path(), &m).expect("drift");
        assert!(
            drift.is_empty(),
            "edits outside managed regions are not drift: {drift:?}"
        );
    }

    #[test]
    fn rendered_files_are_all_coverable_by_sync() {
        for path in GENERATED_FILES {
            let is_managed = SYNCABLE.contains(path)
                || path.ends_with("AndroidManifest.xml")
                || path.ends_with("MainActivity.kt");
            assert!(
                is_managed,
                "{path} is neither synced nor knowingly user-owned"
            );
        }
    }

    #[test]
    fn a_deleted_managed_file_is_reported_and_restored() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest("hello");
        generate(dir.path(), &m).expect("generate");

        let properties = dir.path().join("gradle.properties");
        std::fs::remove_file(&properties).expect("remove");

        let drift = managed_drift(dir.path(), &m).expect("drift");
        assert_eq!(
            drift,
            vec![Drifted {
                path: PathBuf::from("gradle.properties"),
                kind: Drift::Missing,
            }],
            "a deleted managed file must be reported"
        );

        let changed = sync(dir.path(), &m).expect("sync");
        assert_eq!(changed, vec![PathBuf::from("gradle.properties")]);
        assert!(properties.is_file(), "sync must recreate the file");
        assert!(
            managed_drift(dir.path(), &m).expect("drift").is_empty(),
            "the project must be current after syncing"
        );
        assert!(
            !dir.path().join("gradle.andx-bak").exists(),
            "a file that did not exist cannot be backed up"
        );
    }

    #[test]
    fn deleted_markers_are_reported_as_drift() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest("hello");
        generate(dir.path(), &m).expect("generate");

        let app = dir.path().join("app/build.gradle.kts");
        std::fs::write(&app, without_markers(&app)).expect("write");

        let drift = managed_drift(dir.path(), &m).expect("drift");
        assert_eq!(
            drift,
            vec![Drifted {
                path: PathBuf::from("app/build.gradle.kts"),
                kind: Drift::MarkersMissing,
            }],
            "removing the markers must be reported, not treated as a user edit"
        );
    }

    #[test]
    fn sync_restores_deleted_markers_and_keeps_dependencies() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest("hello");
        generate(dir.path(), &m).expect("generate");

        let app = dir.path().join("app/build.gradle.kts");
        let custom = without_markers(&app).replace(
            "    implementation(libs.androidx.core.ktx)",
            "    implementation(libs.androidx.core.ktx)\n    implementation(\"com.squareup.okhttp3:okhttp:5.0.0\")",
        );
        std::fs::write(&app, &custom).expect("write");

        let changed = sync(dir.path(), &m).expect("sync");
        assert_eq!(changed, vec![PathBuf::from("app/build.gradle.kts")]);

        let restored = std::fs::read_to_string(&app).expect("read");
        assert!(
            restored.contains("// andx:managed-begin android-config")
                && restored.contains("// andx:managed-end android-config"),
            "sync must put the markers back: {restored}"
        );
        assert!(
            restored.contains("com.squareup.okhttp3:okhttp"),
            "the user-owned dependencies block must survive: {restored}"
        );
        assert!(
            dir.path().join("app/build.gradle.andx-bak").is_file(),
            "the rewritten file must be backed up"
        );
        assert!(
            managed_drift(dir.path(), &m).expect("drift").is_empty(),
            "the project must be current after syncing"
        );
    }

    /// Reads a generated file and drops its `andx:managed-*` marker lines.
    fn without_markers(path: &Path) -> String {
        let text = std::fs::read_to_string(path).expect("read");
        let mut stripped: String = text
            .lines()
            .filter(|line| !line.contains("andx:managed-"))
            .collect::<Vec<_>>()
            .join("\n");
        stripped.push('\n');
        stripped
    }

    #[test]
    fn marker_rebuild_keeps_dependencies_without_a_trailing_newline() {
        // An editor that strips the final newline must not cost the user their
        // dependencies: the block is located by its closing brace, not by "\n}\n".
        let m = manifest("hello");
        let existing = "plugins {\n    alias(libs.plugins.android.application)\n}\n\ndependencies {\n    implementation(\"user:lib:1.0\")\n}";
        let rebuilt = rebuilt_file("app/build.gradle.kts", existing, &m).expect("rebuilt");
        assert!(
            rebuilt.contains("implementation(\"user:lib:1.0\")"),
            "user dependency dropped:\n{rebuilt}"
        );
        assert!(
            !rebuilt.contains("libs.androidx.core.ktx)"),
            "template dependencies leaked"
        );
    }
}
