//! JDK detection.
//!
//! Detection order (`docs/toolchain.md` §3.1): `JAVA_HOME`, `PATH`, common
//! install locations, then andx-managed JDKs. Version acceptance is bounded
//! above by what the selected Gradle can run (§3.2).

use std::path::{Path, PathBuf};

pub mod install;

use crate::cache::AndxHome;
use crate::error::Error;
use crate::process::{CommandSpec, is_executable, run_capture, tool_in};

/// Where a JDK installation was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JdkSource {
    /// `JAVA_HOME` environment variable.
    JavaHome,
    /// `java` on `PATH`.
    Path,
    /// A conventional install directory (`/usr/lib/jvm/...`).
    CommonLocation,
    /// Installed by andx under `ANDX_HOME/toolchains/jdk/`.
    AndxManaged,
}

impl JdkSource {
    pub fn label(self) -> &'static str {
        match self {
            JdkSource::JavaHome => "JAVA_HOME",
            JdkSource::Path => "PATH",
            JdkSource::CommonLocation => "system",
            JdkSource::AndxManaged => "andx",
        }
    }
}

/// One detected JDK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JdkInstallation {
    /// JDK home (contains `bin/java`).
    pub home: PathBuf,
    /// Feature version, e.g. `21`.
    pub major: u32,
    /// Full version string as reported by `java -version`.
    pub full_version: String,
    pub source: JdkSource,
}

impl JdkInstallation {
    pub fn java(&self) -> PathBuf {
        tool_in(&self.home, "java")
    }

    pub fn javac(&self) -> PathBuf {
        tool_in(&self.home, "javac")
    }

    /// True when this JDK satisfies the manifest requirement.
    ///
    /// `required` is a feature version such as `"21"`, or `"system"` to accept
    /// any JDK in the supported range.
    pub fn satisfies(&self, required: &str, max_major: Option<u32>) -> bool {
        if let Some(max) = max_major
            && self.major > max
        {
            return false;
        }
        if required == "system" {
            return self.major >= MIN_SUPPORTED_MAJOR;
        }
        match required.parse::<u32>() {
            Ok(want) => self.major >= want,
            Err(_) => false,
        }
    }
}

/// Lowest JDK major any supported AGP accepts.
pub const MIN_SUPPORTED_MAJOR: u32 = 17;

/// Parses the major version out of `java -version` output.
///
/// Handles both `"21.0.1"` and the legacy `"1.8.0_392"` scheme.
pub fn parse_java_version(output: &str) -> Option<(u32, String)> {
    let start = output.find("version \"")? + "version \"".len();
    let rest = &output[start..];
    let end = rest.find('"')?;
    let version = &rest[..end];

    let mut parts = version.split(['.', '_', '-', '+']);
    let first = parts.next()?;

    if first == "1" {
        // Legacy: 1.8.0_392 -> major 8.
        let major = parts.next()?.parse::<u32>().ok()?;
        return Some((major, version.to_string()));
    }

    let major = first.parse::<u32>().ok()?;
    Some((major, version.to_string()))
}

/// Inputs for detection, injectable for hermetic tests.
#[derive(Debug, Clone, Default)]
pub struct DetectionContext {
    pub java_home: Option<PathBuf>,
    pub path_dirs: Vec<PathBuf>,
    pub common_dirs: Vec<PathBuf>,
    pub andx_jdk_dir: Option<PathBuf>,
}

impl DetectionContext {
    /// Builds a context from the real environment.
    pub fn from_env(home: &AndxHome) -> Self {
        let mut common_dirs = Vec::new();
        for base in [
            "/usr/lib/jvm",
            "/opt/java",
            "/Library/Java/JavaVirtualMachines",
        ] {
            let dir = PathBuf::from(base);
            if dir.is_dir() {
                common_dirs.push(dir);
            }
        }

        Self {
            java_home: std::env::var_os("JAVA_HOME")
                .map(PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty()),
            path_dirs: crate::process::search_path(),
            common_dirs,
            andx_jdk_dir: Some(home.toolchains().join("jdk")),
        }
    }
}

/// Detects every usable JDK, most authoritative first.
///
/// Duplicates (same home) are collapsed. Broken installations are skipped rather
/// than reported as errors: detection must never fail because one candidate is
/// malformed.
pub fn detect(context: &DetectionContext) -> Vec<JdkInstallation> {
    let mut found: Vec<JdkInstallation> = Vec::new();

    let push = |home: PathBuf, source: JdkSource, found: &mut Vec<JdkInstallation>| {
        let home = normalize(home);
        if found.iter().any(|j| j.home == home) {
            return;
        }
        if let Some(install) = probe(&home, source) {
            found.push(install);
        }
    };

    // 1. JAVA_HOME
    if let Some(home) = &context.java_home {
        push(home.clone(), JdkSource::JavaHome, &mut found);
    }

    // 2. `java` on PATH (resolve the real home via the binary location)
    for dir in &context.path_dirs {
        let java = dir.join(crate::process::exe_name("java"));
        if is_executable(&java)
            && let Some(home) = resolve_home_from_binary(&java)
        {
            push(home, JdkSource::Path, &mut found);
        }
    }

    // 3. Common install locations (each immediate child is a candidate home)
    for base in &context.common_dirs {
        if !base.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(base) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        children.sort();
        for child in children {
            if child.is_dir() {
                push(child.clone(), JdkSource::CommonLocation, &mut found);
                // macOS bundles JDKs as <name>.jdk/Contents/Home
                let mac_home = child.join("Contents").join("Home");
                if mac_home.is_dir() {
                    push(mac_home, JdkSource::CommonLocation, &mut found);
                }
            }
        }
    }

    // 4. andx-managed JDKs
    if let Some(dir) = &context.andx_jdk_dir
        && let Ok(entries) = std::fs::read_dir(dir)
    {
        let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        children.sort();
        for child in children {
            if child.is_dir() {
                push(child, JdkSource::AndxManaged, &mut found);
            }
        }
    }

    found
}

fn normalize(path: PathBuf) -> PathBuf {
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// Follows `<home>/bin/java` back to the JDK home.
fn resolve_home_from_binary(java: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(java).ok()?;
    // <home>/bin/java -> <home>
    let bin = real.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    bin.parent().map(Path::to_path_buf)
}

/// Runs `<home>/bin/java -version` and interprets the result.
pub fn probe(home: &Path, source: JdkSource) -> Option<JdkInstallation> {
    let java = tool_in(home, "java");
    if !is_executable(&java) {
        return None;
    }

    let spec = CommandSpec::new(&java).arg("-version");
    let output = run_capture(&spec).ok()?;
    let text = output.combined();
    let (major, full_version) = parse_java_version(&text)?;

    Some(JdkInstallation {
        home: home.to_path_buf(),
        major,
        full_version,
        source,
    })
}

/// Chooses the best JDK for a requirement.
///
/// Prefers andx-managed installs, then `JAVA_HOME`, then `PATH`, then system
/// locations, and finally the lowest satisfying version (most conservative).
pub fn select<'a>(
    candidates: &'a [JdkInstallation],
    required: &str,
    max_major: Option<u32>,
) -> Option<&'a JdkInstallation> {
    let mut matching: Vec<&JdkInstallation> = candidates
        .iter()
        .filter(|j| j.satisfies(required, max_major))
        .collect();

    matching.sort_by(|a, b| {
        let rank = |source: JdkSource| match source {
            JdkSource::AndxManaged => 0,
            JdkSource::JavaHome => 1,
            JdkSource::Path => 2,
            JdkSource::CommonLocation => 3,
        };
        rank(a.source)
            .cmp(&rank(b.source))
            .then(a.major.cmp(&b.major))
    });

    matching.first().copied()
}

/// Reports why no JDK satisfies the requirement, for an actionable error.
pub fn unsatisfied_error(
    required: &str,
    max_major: Option<u32>,
    found: &[JdkInstallation],
) -> Error {
    let installed = if found.is_empty() {
        String::from("no JDK was found on this system")
    } else {
        let list: Vec<String> = found
            .iter()
            .map(|j| format!("{} (JDK {})", j.full_version, j.major))
            .collect();
        format!("found: {}", list.join(", "))
    };

    let requirement = match max_major {
        Some(max) if required == "system" => format!("JDK {MIN_SUPPORTED_MAJOR} to JDK {max}"),
        Some(max) => format!("JDK {required} (at most JDK {max})"),
        None => format!("JDK {required}"),
    };

    Error::environment(format!("{requirement} is required but not available"))
        .why(installed)
        .fixable("downloads Adoptium Temurin automatically")
        .hint("andx build")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_fake_jdk(root: &Path, major_output: &str) -> PathBuf {
        let home = root.to_path_buf();
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).expect("bin");

        let java = bin.join(if cfg!(windows) { "java.exe" } else { "java" });

        if cfg!(windows) {
            std::fs::write(&java, b"stub").expect("java");
            return home;
        }

        let script = format!("#!/bin/sh\necho '{major_output}' 1>&2\nexit 0\n");
        std::fs::write(&java, script).expect("java");
        crate::process::make_executable(&java).expect("chmod");
        home
    }

    #[test]
    fn parses_modern_version_output() {
        let text = "openjdk version \"21.0.1\" 2023-10-17\nOpenJDK Runtime Environment";
        assert_eq!(parse_java_version(text), Some((21, "21.0.1".into())));
    }

    #[test]
    fn parses_jdk_25_output() {
        let text = "java version \"25.0.1\" 2025-10-21 LTS";
        assert_eq!(parse_java_version(text), Some((25, "25.0.1".into())));
    }

    #[test]
    fn parses_legacy_1_8_scheme() {
        let text = "java version \"1.8.0_392\"";
        assert_eq!(parse_java_version(text), Some((8, "1.8.0_392".into())));
    }

    #[test]
    fn rejects_unparseable_output() {
        assert_eq!(parse_java_version("garbage"), None);
        assert_eq!(parse_java_version(""), None);
    }

    #[test]
    fn satisfies_checks_lower_and_upper_bounds() {
        let jdk = JdkInstallation {
            home: PathBuf::from("/jdk21"),
            major: 21,
            full_version: "21.0.1".into(),
            source: JdkSource::AndxManaged,
        };

        assert!(jdk.satisfies("21", None));
        assert!(jdk.satisfies("17", None), "newer than required is fine");
        assert!(!jdk.satisfies("25", None), "older than required is not");
        assert!(
            !jdk.satisfies("21", Some(17)),
            "above the Gradle ceiling is not"
        );
        assert!(jdk.satisfies("system", Some(25)));
        assert!(!jdk.satisfies("system", Some(17)));
        assert!(!jdk.satisfies("not-a-version", None));
    }

    #[test]
    fn detection_prefers_andx_managed_installs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let managed_root = dir.path().join("managed");
        write_fake_jdk(&managed_root.join("21"), "openjdk version \"21.0.9\"");
        let system_root = dir.path().join("system");
        write_fake_jdk(&system_root.join("jdk-25"), "openjdk version \"25.0.1\"");

        let context = DetectionContext {
            java_home: None,
            path_dirs: vec![],
            common_dirs: vec![system_root],
            andx_jdk_dir: Some(managed_root),
        };

        let found = detect(&context);
        assert_eq!(found.len(), 2, "got {found:?}");

        let selected = select(&found, "21", None).expect("select");
        assert_eq!(selected.source, JdkSource::AndxManaged);
        assert_eq!(selected.major, 21);
    }

    #[test]
    fn detection_skips_broken_installations() {
        let dir = tempfile::tempdir().expect("tempdir");
        let broken = dir.path().join("broken").join("21");
        std::fs::create_dir_all(broken.join("bin")).expect("bin");

        let context = DetectionContext {
            common_dirs: vec![dir.path().join("broken")],
            ..Default::default()
        };

        assert!(detect(&context).is_empty());
    }

    #[test]
    fn select_returns_none_when_nothing_matches() {
        let jdk = JdkInstallation {
            home: PathBuf::from("/jdk11"),
            major: 11,
            full_version: "11.0.2".into(),
            source: JdkSource::CommonLocation,
        };
        assert!(select(&[jdk], "21", None).is_none());
    }

    #[test]
    fn unsatisfied_error_is_actionable() {
        let err = unsatisfied_error("21", Some(25), &[]);
        assert!(err.summary().contains("JDK 21"));
        assert!(err.fix().is_automatic());
        assert!(err.hint_text().is_some());
    }
}
