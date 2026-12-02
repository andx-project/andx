//! Hardcoded AGP ↔ Gradle ↔ JDK ↔ SDK compatibility data.
//!
//! Per the Phase 0 review (conclusion 16) this table is baked into the binary
//! with an explicit snapshot date; remote metadata is a Phase 2 concern. The
//! values below were verified by the Phase 1 pre-experiment (real build, see
//! `docs/toolchain.md` §1) on the date in [`SNAPSHOT_DATE`].

use crate::error::{Error, Result};

/// Date the compatibility data below was last verified.
pub const SNAPSHOT_DATE: &str = "2026-12-02";

/// One row of the compatibility matrix, matched by AGP version prefix.
#[derive(Debug, Clone, Copy)]
pub struct CompatEntry {
    /// AGP version prefix this row applies to, e.g. `"9.5"`.
    pub agp_prefix: &'static str,
    /// Lowest Gradle version the AGP accepts.
    pub min_gradle: &'static str,
    /// Lowest JDK major the AGP accepts.
    pub min_jdk: u32,
    /// Highest Android API level the AGP can compile against.
    pub max_api: u32,
}

/// Verified compatibility rows, newest first.
pub const MATRIX: &[CompatEntry] = &[
    CompatEntry {
        agp_prefix: "9.5",
        min_gradle: "9.5.0",
        min_jdk: 17,
        max_api: 37,
    },
    CompatEntry {
        agp_prefix: "9.4",
        min_gradle: "9.5.0",
        min_jdk: 17,
        max_api: 37,
    },
    CompatEntry {
        agp_prefix: "9.3",
        min_gradle: "9.5.0",
        min_jdk: 17,
        max_api: 37,
    },
    CompatEntry {
        agp_prefix: "8.13",
        min_gradle: "8.13",
        min_jdk: 17,
        max_api: 36,
    },
];

/// Gradle distributions and the highest JDK major they can run on.
///
/// A JDK newer than this makes Gradle refuse to start ("Unsupported class file
/// major version"), which is why `toolchain.md` §3.2 bounds the accepted JDK.
pub const GRADLE_MAX_JDK: &[(&str, u32)] = &[
    ("9.9", 25),
    ("9.8", 25),
    ("9.7", 25),
    ("9.6", 25),
    ("9.5", 24),
    ("9.0", 24),
    ("8.14", 24),
    ("8.13", 23),
];

/// Looks up the matrix row matching an AGP version.
pub fn lookup(agp_version: &str) -> Option<&'static CompatEntry> {
    MATRIX
        .iter()
        .find(|entry| agp_version.starts_with(entry.agp_prefix))
}

/// Highest JDK major usable to run the given Gradle version.
pub fn max_jdk_for_gradle(gradle_version: &str) -> Option<u32> {
    GRADLE_MAX_JDK
        .iter()
        .find(|(prefix, _)| gradle_version.starts_with(prefix))
        .map(|(_, max)| *max)
}

fn parse_semver(value: &str, what: &str) -> Result<semver::Version> {
    parse_lenient(value).map_err(|err| {
        Error::config(format!("`{value}` is not a valid {what} version"))
            .why(err.to_string())
            .hint(format!(
                "use a full version like {}",
                crate::config::model::defaults::AGP_VERSION
            ))
    })
}

/// Parses a version, padding missing components (`9.9` → `9.9.0`).
///
/// Users write Gradle versions as `9.9` or Android API levels as bare numbers,
/// so a strict three-component semver would reject realistic input.
pub fn parse_lenient(value: &str) -> std::result::Result<semver::Version, semver::Error> {
    let trimmed = value.trim();
    let normalized = match trimmed.split('.').count() {
        1 => format!("{trimmed}.0.0"),
        2 => format!("{trimmed}.0"),
        _ => trimmed.to_string(),
    };
    semver::Version::parse(&normalized)
}

/// Validates a declared toolchain combination.
///
/// Unknown AGP versions are accepted (the user may be ahead of this release),
/// but every known constraint must hold.
pub fn check_combination(
    agp_version: &str,
    gradle_version: &str,
    jdk_version: &str,
    compile_sdk: crate::config::model::ApiLevel,
) -> Result<()> {
    let agp = parse_semver(agp_version, "AGP")?;
    let gradle = parse_semver(gradle_version, "Gradle")?;

    let Some(entry) = lookup(agp_version) else {
        return Ok(());
    };

    let min_gradle = parse_semver(entry.min_gradle, "Gradle")?;
    if gradle < min_gradle {
        return Err(Error::config(format!(
            "AGP {agp} requires Gradle {min_gradle} or newer, but Gradle {gradle} is configured"
        ))
        .why(format!(
            "compatibility data snapshot {SNAPSHOT_DATE} (see docs/toolchain.md §1)"
        ))
        .fixable(format!("use Gradle {min_gradle} or newer"))
        .hint(format!(
            "set [gradle] version = \"{}\"",
            crate::config::model::defaults::GRADLE_VERSION
        )));
    }

    if compile_sdk.major() > entry.max_api {
        return Err(Error::config(format!(
            "compileSdk {compile_sdk} is newer than AGP {agp} supports (max API {})",
            entry.max_api
        ))
        .why(format!(
            "compatibility data snapshot {SNAPSHOT_DATE} (see docs/toolchain.md §1)"
        ))
        .hint(format!("andx sdk install {}", entry.max_api)));
    }

    // JDK bounds only apply to a pinned feature version.
    if jdk_version != "system" {
        let jdk: u32 = jdk_version.parse().map_err(|_| {
            Error::config(format!("`{jdk_version}` is not a valid JDK version"))
                .why("[jdk] version accepts a feature version like \"21\" or \"system\"")
                .hint("set [jdk] version = \"21\"")
        })?;

        if jdk < entry.min_jdk {
            return Err(Error::config(format!(
                "AGP {agp} requires JDK {} or newer, but JDK {jdk} is configured",
                entry.min_jdk
            ))
            .fixable(format!("install JDK {}", entry.min_jdk))
            .hint(format!("andx jdk install {}", entry.min_jdk)));
        }

        if let Some(max_jdk) = max_jdk_for_gradle(gradle_version)
            && jdk > max_jdk
        {
            return Err(Error::config(format!(
                "Gradle {gradle} cannot run on JDK {jdk} (maximum is JDK {max_jdk})"
            ))
            .why("Gradle refuses to start when the JDK is newer than it supports")
            .fixable(format!("install JDK {max_jdk} or older"))
            .hint(format!(
                "set [jdk] version = \"{}\" and run andx build",
                crate::config::model::defaults::JDK_VERSION
            )));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(major: u32, minor: u32) -> crate::config::model::ApiLevel {
        crate::config::model::ApiLevel::new(major, Some(minor))
    }

    #[test]
    fn default_combination_is_valid() {
        check_combination("9.5.3", "9.9.3", "21", api(37, 2)).expect("defaults must be compatible");
    }

    #[test]
    fn gradle_below_minimum_is_rejected() {
        let err = check_combination("9.5.3", "9.0.0", "21", api(37, 2)).unwrap_err();
        assert!(err.summary().contains("requires Gradle"));
        assert!(err.fix().is_automatic());
    }

    #[test]
    fn compile_sdk_above_supported_api_is_rejected() {
        let err = check_combination("9.5.3", "9.9.3", "21", api(40, 0)).unwrap_err();
        assert!(err.summary().contains("compileSdk 40"));
    }

    #[test]
    fn jdk_below_agp_minimum_is_rejected() {
        let err = check_combination("9.5.3", "9.9.3", "11", api(37, 2)).unwrap_err();
        assert!(err.summary().contains("requires JDK"));
    }

    #[test]
    fn jdk_above_gradle_ceiling_is_rejected() {
        let err = check_combination("9.5.3", "9.5.0", "25", api(37, 2)).unwrap_err();
        assert!(err.summary().contains("cannot run on JDK 25"));
    }

    #[test]
    fn system_jdk_skips_version_bounds() {
        check_combination("9.5.3", "9.9.3", "system", api(37, 2))
            .expect("system JDK is unconstrained here");
    }

    #[test]
    fn unknown_agp_is_accepted() {
        check_combination("12.0.0", "9.9.3", "21", api(37, 2)).expect("unknown AGP falls through");
    }

    #[test]
    fn malformed_versions_are_rejected() {
        assert!(check_combination("nine", "9.9.3", "21", api(37, 2)).is_err());
        assert!(check_combination("9.5.3", "latest", "21", api(37, 2)).is_err());
        assert!(check_combination("9.5.3", "9.9.3", "twenty", api(37, 2)).is_err());
    }
}
