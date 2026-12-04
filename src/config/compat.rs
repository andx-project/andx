//! AGP ↔ Gradle ↔ JDK ↔ SDK compatibility rules.
//!
//! The table in this file is the **built-in baseline**: verified by a real build
//! on [`SNAPSHOT_DATE`] and shipped with every andx binary. Online metadata
//! (`crate::config::compat_online`, `docs/toolchain.md` §1.1) can add rules for
//! versions released after this binary, but never overrides or relaxes a
//! built-in row: the same binary must not judge a known combination differently
//! depending on what a machine happens to have cached.
//!
//! Two properties matter here and are easy to get wrong:
//!
//! - rows match an exact `major.minor` pair, so `9.50.0` does not match `9.5`;
//! - constraints that do not depend on AGP (Gradle ↔ JDK) are always applied,
//!   even when the AGP version is unknown.

use crate::config::model::ApiLevel;
use crate::error::{Error, Result};

/// Date the compatibility data below was last verified.
pub const SNAPSHOT_DATE: &str = "2026-12-02";

/// A version reduced to the pair the matrix is keyed by.
pub type MinorKey = (u64, u64);

/// One row of the compatibility matrix, matched by AGP `major.minor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompatEntry {
    /// AGP major/minor this row applies to, e.g. `(9, 5)`.
    pub agp: MinorKey,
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
        agp: (9, 5),
        min_gradle: "9.5.0",
        min_jdk: 17,
        max_api: 37,
    },
    CompatEntry {
        agp: (9, 4),
        min_gradle: "9.5.0",
        min_jdk: 17,
        max_api: 37,
    },
    CompatEntry {
        agp: (9, 3),
        min_gradle: "9.5.0",
        min_jdk: 17,
        max_api: 37,
    },
    CompatEntry {
        agp: (8, 13),
        min_gradle: "8.13",
        min_jdk: 17,
        max_api: 36,
    },
];

/// Gradle distributions and the highest JDK major they can run on.
///
/// A JDK newer than this makes Gradle refuse to start ("Unsupported class file
/// major version"), which is why `toolchain.md` §3.2 bounds the accepted JDK.
pub const GRADLE_MAX_JDK: &[MinorKeyMax] = &[
    ((9, 9), 25),
    ((9, 8), 25),
    ((9, 7), 25),
    ((9, 6), 25),
    ((9, 5), 24),
    ((9, 0), 24),
    ((8, 14), 24),
    ((8, 13), 23),
];

/// `(Gradle major.minor, highest JDK major)`.
pub type MinorKeyMax = (MinorKey, u32);

/// One AGP rule supplied by online metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlineAgp {
    pub version: String,
    pub min_gradle: String,
    pub min_jdk: u32,
    pub max_api: u32,
}

/// Rules that supplement the built-in baseline (`docs/toolchain.md` §1.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Supplement {
    pub agp: Vec<OnlineAgp>,
    pub gradle_max_jdk: Vec<MinorKeyMax>,
    /// When the source document was generated, quoted in messages.
    pub generated_at: String,
}

impl Supplement {
    /// The online rule for an AGP `major.minor`, if any.
    pub fn agp_row(&self, key: MinorKey) -> Option<&OnlineAgp> {
        self.agp
            .iter()
            .find(|rule| minor_key(&rule.version) == Some(key))
    }

    /// The online JDK ceiling for a Gradle `major.minor`, if any.
    pub fn max_jdk(&self, key: MinorKey) -> Option<u32> {
        self.gradle_max_jdk
            .iter()
            .find(|(candidate, _)| *candidate == key)
            .map(|(_, max)| *max)
    }
}

/// A version no rule covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unknown {
    /// `"AGP"` or `"Gradle"`.
    pub component: &'static str,
    pub version: String,
}

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.component, self.version)
    }
}

/// What could and could not be verified about a declared combination.
///
/// An empty [`Check::unknown`] means every constraint was checked. Unknown
/// versions are not errors: the user may be ahead of this release, and the
/// official tools decide (`docs/toolchain.md` §1.1 step 6).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Check {
    pub unknown: Vec<Unknown>,
}

impl Check {
    pub fn is_complete(&self) -> bool {
        self.unknown.is_empty()
    }
}

/// Where a rule came from, quoted in the error's "why" line.
#[derive(Debug, Clone, Copy)]
enum Origin<'a> {
    Builtin,
    Online(&'a str),
}

impl Origin<'_> {
    fn describe(self) -> String {
        match self {
            Origin::Builtin => {
                format!("compatibility data snapshot {SNAPSHOT_DATE} (see docs/toolchain.md §1)")
            }
            Origin::Online(generated) => format!(
                "online compatibility metadata generated {generated} (docs/toolchain.md §1.1)"
            ),
        }
    }
}

/// An AGP rule resolved from either source.
struct Rule<'a> {
    min_gradle: &'a str,
    min_jdk: u32,
    max_api: u32,
    origin: Origin<'a>,
}

/// Looks up the built-in matrix row matching an AGP version.
pub fn lookup(agp_version: &str) -> Option<&'static CompatEntry> {
    let key = minor_key(agp_version)?;
    MATRIX.iter().find(|entry| entry.agp == key)
}

/// Highest JDK major usable to run the given Gradle version.
pub fn max_jdk_for_gradle(gradle_version: &str) -> Option<u32> {
    let key = minor_key(gradle_version)?;
    GRADLE_MAX_JDK
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, max)| *max)
}

/// Reduces a version to `(major, minor)`, the key every table uses.
pub fn minor_key(version: &str) -> Option<MinorKey> {
    parse_lenient(version)
        .ok()
        .map(|parsed| (parsed.major, parsed.minor))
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

/// Validates a declared toolchain combination against the built-in baseline.
///
/// Unknown AGP versions are accepted (the user may be ahead of this release),
/// but every known constraint must hold. Callers that want to know *what* was
/// not verified use [`check_with`].
pub fn check_combination(
    agp_version: &str,
    gradle_version: &str,
    jdk_version: &str,
    compile_sdk: ApiLevel,
) -> Result<()> {
    check_with(agp_version, gradle_version, jdk_version, compile_sdk, None).map(|_| ())
}

/// Like [`check_combination`], optionally using online rules and reporting gaps.
pub fn check_with(
    agp_version: &str,
    gradle_version: &str,
    jdk_version: &str,
    compile_sdk: ApiLevel,
    supplement: Option<&Supplement>,
) -> Result<Check> {
    let agp = parse_semver(agp_version, "AGP")?;
    let gradle = parse_semver(gradle_version, "Gradle")?;
    let jdk = parse_jdk(jdk_version)?;

    let mut check = Check::default();

    // 1. Gradle ↔ JDK is independent of AGP: a Gradle that cannot start on the
    //    configured JDK fails every build, whether or not AGP is known.
    if let Some(jdk_major) = jdk {
        let key = (gradle.major, gradle.minor);
        let ceiling = max_jdk_for_gradle(gradle_version)
            .or_else(|| supplement.and_then(|rules| rules.max_jdk(key)));

        match ceiling {
            Some(max) if jdk_major > max => {
                return Err(Error::config(format!(
                    "Gradle {gradle} cannot run on JDK {jdk_major} (maximum is JDK {max})"
                ))
                .why("Gradle refuses to start when the JDK is newer than it supports")
                .fixable(format!("install JDK {max} or older"))
                // The ceiling itself, not the default: an online rule may
                // bound this Gradle below the default JDK.
                .hint(format!("set [jdk] version = \"{max}\" and run andx build")));
            }
            Some(_) => {}
            None => check.unknown.push(Unknown {
                component: "Gradle",
                version: gradle_version.to_string(),
            }),
        }
    }

    // 2. AGP row: built-in first, then online metadata.
    let key = (agp.major, agp.minor);
    match agp_rule(agp_version, key, supplement) {
        Some(rule) => check_agp_row(&agp, &gradle, &rule, compile_sdk, jdk)?,
        None => check.unknown.push(Unknown {
            component: "AGP",
            version: agp_version.to_string(),
        }),
    }

    Ok(check)
}

fn parse_jdk(value: &str) -> Result<Option<u32>> {
    if value == "system" {
        return Ok(None);
    }
    value.parse().map(Some).map_err(|_| {
        Error::config(format!("`{value}` is not a valid JDK version"))
            .why("[jdk] version accepts a feature version like \"21\" or \"system\"")
            .hint("set [jdk] version = \"21\"")
    })
}

fn agp_rule<'a>(
    agp_version: &str,
    key: MinorKey,
    supplement: Option<&'a Supplement>,
) -> Option<Rule<'a>> {
    if let Some(entry) = lookup(agp_version) {
        return Some(Rule {
            min_gradle: entry.min_gradle,
            min_jdk: entry.min_jdk,
            max_api: entry.max_api,
            origin: Origin::Builtin,
        });
    }

    // The built-in table is authoritative for the versions it covers, so this
    // branch can only be reached for a version andx has never seen.
    let supplement = supplement?;
    let rule = supplement.agp_row(key)?;
    Some(Rule {
        min_gradle: &rule.min_gradle,
        min_jdk: rule.min_jdk,
        max_api: rule.max_api,
        origin: Origin::Online(&supplement.generated_at),
    })
}

fn check_agp_row(
    agp: &semver::Version,
    gradle: &semver::Version,
    rule: &Rule<'_>,
    compile_sdk: ApiLevel,
    jdk: Option<u32>,
) -> Result<()> {
    let min_gradle = parse_semver(rule.min_gradle, "Gradle")?;
    if *gradle < min_gradle {
        return Err(Error::config(format!(
            "AGP {agp} requires Gradle {min_gradle} or newer, but Gradle {gradle} is configured"
        ))
        .why(rule.origin.describe())
        .fixable(format!("use Gradle {min_gradle} or newer"))
        // The rule's own minimum, not the default: an online rule for a newer
        // AGP may require a Gradle above the one this release ships with.
        .hint(format!("set [gradle] version = \"{min_gradle}\"")));
    }

    if compile_sdk.major() > rule.max_api {
        return Err(Error::config(format!(
            "compileSdk {compile_sdk} is newer than AGP {agp} supports (max API {})",
            rule.max_api
        ))
        .why(rule.origin.describe())
        // Lowering compileSdk is the fix; installing an older platform alone
        // changes nothing the build compiles against.
        .hint(format!(
            "set [android] compile_sdk = {} (andx sdk install {})",
            rule.max_api, rule.max_api
        )));
    }

    // JDK bounds only apply to a pinned feature version.
    if let Some(jdk) = jdk
        && jdk < rule.min_jdk
    {
        return Err(Error::config(format!(
            "AGP {agp} requires JDK {} or newer, but JDK {jdk} is configured",
            rule.min_jdk
        ))
        .why(rule.origin.describe())
        .fixable(format!("install JDK {}", rule.min_jdk))
        .hint(format!("andx jdk install {}", rule.min_jdk)));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(major: u32, minor: u32) -> ApiLevel {
        ApiLevel::new(major, Some(minor))
    }

    fn online(rules: &[(&str, &str, u32, u32)]) -> Supplement {
        Supplement {
            agp: rules
                .iter()
                .map(|(version, min_gradle, min_jdk, max_api)| OnlineAgp {
                    version: (*version).to_string(),
                    min_gradle: (*min_gradle).to_string(),
                    min_jdk: *min_jdk,
                    max_api: *max_api,
                })
                .collect(),
            gradle_max_jdk: Vec::new(),
            generated_at: "2026-12-10T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn default_combination_is_valid() {
        let check = check_with(
            "9.5.3",
            "9.9.3",
            crate::config::model::defaults::JDK_VERSION,
            api(37, 2),
            None,
        )
        .expect("defaults must be compatible");
        assert!(check.is_complete(), "{check:?}");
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
    fn unknown_agp_is_accepted_but_reported() {
        let check = check_with("12.0.0", "9.9.3", "21", api(37, 2), None)
            .expect("unknown AGP must not fail the build");
        assert_eq!(
            check.unknown,
            vec![Unknown {
                component: "AGP",
                version: "12.0.0".to_string()
            }]
        );
    }

    #[test]
    fn unknown_agp_still_enforces_the_gradle_jdk_ceiling() {
        // Regression: this returned early when AGP was unknown, so a Gradle that
        // cannot start on the configured JDK was reported as fine.
        let err = check_with("12.0.0", "9.5.0", "25", api(37, 2), None).unwrap_err();
        assert!(err.summary().contains("cannot run on JDK 25"), "{err}");
    }

    #[test]
    fn malformed_versions_are_rejected() {
        assert!(check_combination("nine", "9.9.3", "21", api(37, 2)).is_err());
        assert!(check_combination("9.5.3", "latest", "21", api(37, 2)).is_err());
        assert!(check_combination("9.5.3", "9.9.3", "twenty", api(37, 2)).is_err());
    }

    #[test]
    fn rows_match_the_exact_minor_version() {
        // `9.50.0` must not inherit the `9.5` row: prefix matching would.
        let check = check_with("9.50.0", "9.9.3", "21", api(37, 2), None).expect("accepted");
        assert_eq!(check.unknown.len(), 1, "{check:?}");
        assert_eq!(check.unknown[0].component, "AGP");

        assert!(lookup("9.5.3").is_some());
        assert!(lookup("9.5").is_some(), "two-component versions match");
        assert!(lookup("9.50.0").is_none());
        assert!(
            lookup("9.5.3-beta1").is_some(),
            "pre-release of a known line"
        );
    }

    #[test]
    fn online_rules_fill_a_gap() {
        let rules = online(&[("9.6", "9.9.0", 17, 38)]);
        let check = check_with("9.6.0", "9.9.3", "21", api(37, 2), Some(&rules))
            .expect("online rule makes the combination checkable");
        assert!(check.is_complete(), "{check:?}");

        let err = check_with("9.6.0", "9.5.0", "21", api(37, 2), Some(&rules)).unwrap_err();
        assert!(err.summary().contains("requires Gradle 9.9.0"), "{err}");
        assert!(
            err.why_text().unwrap_or_default().contains("online"),
            "an online rule must say where it came from: {err:?}"
        );
    }

    #[test]
    fn online_rules_cannot_relax_a_builtin_row() {
        // A tampered document claiming AGP 9.5 accepts Gradle 1.0 must not win:
        // if it did, Gradle 8.0 would pass even though the built-in table
        // requires 9.5.0.
        let rules = online(&[("9.5", "1.0.0", 0, 99)]);
        let err = check_with("9.5.3", "8.0.0", "21", api(37, 2), Some(&rules))
            .expect_err("builtin row keeps applying");
        assert!(err.summary().contains("requires Gradle 9.5.0"), "{err}");
        assert!(
            err.why_text().unwrap_or_default().contains("snapshot"),
            "the built-in rule must be attributed to the snapshot: {err:?}"
        );
    }

    #[test]
    fn hints_quote_the_rule_not_the_default() {
        // An online rule for a newer AGP can demand a Gradle above the one this
        // release ships with; suggesting the default would not fix anything.
        let mut rules = online(&[("9.6", "10.0.0", 25, 38)]);
        rules.gradle_max_jdk = vec![((9, 6), 22)];

        let err = check_with("9.6.0", "9.9.3", "21", api(37, 2), Some(&rules)).unwrap_err();
        assert_eq!(err.hint_text(), Some("set [gradle] version = \"10.0.0\""));

        let err = check_with("9.6.0", "10.0.0", "21", api(39, 0), Some(&rules)).unwrap_err();
        assert!(
            err.hint_text()
                .unwrap_or_default()
                .contains("compile_sdk = 38"),
            "{err:?}"
        );

        // Built-in ceiling: the hint names the ceiling, which the default may
        // exceed.
        let err = check_combination("9.5.3", "8.13", "25", api(36, 0)).unwrap_err();
        assert_eq!(
            err.hint_text(),
            Some("set [jdk] version = \"23\" and run andx build")
        );
    }

    #[test]
    fn online_rules_supply_a_jdk_ceiling() {
        let mut rules = online(&[]);
        rules.gradle_max_jdk = vec![((10, 0), 23)];
        let err = check_with("9.5.3", "10.0.0", "25", api(37, 2), Some(&rules)).unwrap_err();
        assert!(err.summary().contains("cannot run on JDK 25"), "{err}");
    }

    #[test]
    fn every_builtin_row_is_well_formed() {
        for entry in MATRIX {
            assert!(entry.max_api >= 1, "{entry:?}");
            assert!(entry.min_jdk >= 8, "{entry:?}");
            parse_semver(entry.min_gradle, "Gradle").expect("min_gradle parses");
            assert_eq!(
                lookup(&format!("{}.{}.0", entry.agp.0, entry.agp.1)),
                Some(entry)
            );
        }

        for (key, max) in GRADLE_MAX_JDK {
            assert!(*max >= 8, "{key:?}");
        }

        // Newest first: the first match wins, so a duplicate would shadow a row.
        let keys: Vec<MinorKey> = MATRIX.iter().map(|entry| entry.agp).collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(keys.len(), sorted.len(), "duplicate AGP rows: {keys:?}");
    }
}
