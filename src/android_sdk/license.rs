//! SDK license acceptance.
//!
//! Pre-writing the acceptance hashes avoids an interactive `sdkmanager
//! --licenses` session. Per the Phase 0 review and `docs/security.md` §7 the
//! first acceptance is confirmed with the user once, then recorded.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::android_sdk::SdkRoot;
use crate::error::{Error, Result};

/// License files and the hashes each may contain.
///
/// `android-sdk-license` was verified against a real cmdline-tools 23.0 run:
/// the tool writes a single hash (`24333f8a…`). The other two are historic
/// public hashes retained because older tool revisions look for them.
pub const KNOWN_LICENSES: &[(&str, &[&str])] = &[
    (
        "android-sdk-license",
        &[
            "24333f8a63b6825ea9c5514f83c2829b004d1fee",
            "8933bad161af4178b1185d1a37fbf41ea5269c55",
            "d56f5187479451eabf01fb78af6dfcb131a6481e",
        ],
    ),
    (
        "android-sdk-preview-license",
        &[
            "84831b9409646a918e30573bab4c9c91346d8abd",
            "504667f4c0de7af1a06de9f4b1727b84351f2910",
        ],
    ),
];

/// Licenses that must be accepted for an ordinary (stable) SDK install.
///
/// The preview license is only needed for preview packages, so its absence must
/// not fail `andx doctor` — a real cmdline-tools 23.0 run writes only
/// `android-sdk-license`.
pub const REQUIRED_LICENSES: &[&str] = &["android-sdk-license"];

/// Result of inspecting an SDK's license state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LicenseStatus {
    pub accepted: bool,
    pub present_files: Vec<String>,
    pub missing_files: Vec<String>,
}

/// Writes every known acceptance hash into `<sdk>/licenses/`.
///
/// Idempotent. The directory is created with restrictive permissions because it
/// records a legal acceptance (`docs/security.md` §6).
pub fn accept_all(sdk_root: &SdkRoot) -> Result<()> {
    let dir = sdk_root.licenses();
    std::fs::create_dir_all(&dir).map_err(|err| Error::io(&dir, err))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }

    for (name, hashes) in KNOWN_LICENSES {
        let path = dir.join(name);
        let body = format!("{}\n", hashes.join("\n"));
        std::fs::write(&path, body).map_err(|err| Error::io(&path, err))?;
    }

    Ok(())
}

/// Checks whether the acceptance files exist and are non-empty.
pub fn status(sdk_root: &SdkRoot) -> LicenseStatus {
    let dir = sdk_root.licenses();
    let mut present = Vec::new();
    let mut missing = Vec::new();

    for (name, _) in KNOWN_LICENSES {
        let path = dir.join(name);
        let ok = std::fs::metadata(&path)
            .map(|m| m.len() > 0)
            .unwrap_or(false);
        if ok {
            present.push((*name).to_string());
        } else {
            missing.push((*name).to_string());
        }
    }

    let accepted = !missing
        .iter()
        .any(|name| REQUIRED_LICENSES.contains(&name.as_str()));

    LicenseStatus {
        accepted,
        present_files: present,
        missing_files: missing,
    }
}

/// Persistent record of when andx accepted licenses on the user's behalf.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AcceptanceRecord {
    /// RFC 3339 timestamp of the most recent acceptance.
    pub accepted_at: String,
    /// andx version that performed the acceptance.
    pub andx_version: String,
    /// License files written.
    pub licenses: Vec<String>,
}

impl AcceptanceRecord {
    pub fn new(licenses: Vec<String>) -> Self {
        Self {
            accepted_at: now_rfc3339(),
            andx_version: env!("CARGO_PKG_VERSION").to_string(),
            licenses,
        }
    }
}

/// Reads a previously written acceptance record, if any.
pub fn read_record(path: &Path) -> Option<AcceptanceRecord> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Persists the acceptance record.
pub fn write_record(path: &Path, record: &AcceptanceRecord) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
    }
    let text = serde_json::to_string_pretty(record)
        .map_err(|err| Error::internal("failed to serialize license record").caused_by(err))?;
    std::fs::write(path, text).map_err(|err| Error::io(path, err))
}

/// True when a record exists and the licenses are still on disk.
pub fn already_recorded(record_path: &Path, sdk_root: &SdkRoot) -> bool {
    read_record(record_path).is_some() && status(sdk_root).accepted
}

fn now_rfc3339() -> String {
    // Avoid a chrono dependency: derive an RFC 3339 UTC timestamp from the
    // system clock with plain arithmetic.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;

    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);

    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Converts days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_all_writes_every_known_license() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sdk = SdkRoot::at(dir.path());

        accept_all(&sdk).expect("accept");

        for (name, hashes) in KNOWN_LICENSES {
            let body = std::fs::read_to_string(sdk.licenses().join(name)).expect("read");
            for hash in *hashes {
                assert!(body.contains(hash), "{name} should contain {hash}");
            }
        }
    }

    #[test]
    fn accept_all_is_idempotent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sdk = SdkRoot::at(dir.path());
        accept_all(&sdk).expect("first");
        accept_all(&sdk).expect("second");
        assert!(status(&sdk).accepted);
    }

    #[test]
    fn status_reports_missing_licenses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sdk = SdkRoot::at(dir.path());

        let initial = status(&sdk);
        assert!(!initial.accepted);
        assert_eq!(initial.missing_files.len(), KNOWN_LICENSES.len());

        accept_all(&sdk).expect("accept");
        let after = status(&sdk);
        assert!(after.accepted);
        assert!(after.missing_files.is_empty());
    }

    #[test]
    fn only_the_required_license_gates_acceptance() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sdk = SdkRoot::at(dir.path());
        std::fs::create_dir_all(sdk.licenses()).expect("mkdir");

        // Write only the main SDK license, as a real cmdline-tools run does.
        std::fs::write(
            sdk.licenses().join("android-sdk-license"),
            "24333f8a63b6825ea9c5514f83c2829b004d1fee\n",
        )
        .expect("write");

        let status = status(&sdk);
        assert!(status.accepted, "preview license must not be required");
        assert_eq!(status.missing_files, vec!["android-sdk-preview-license"]);
    }

    #[test]
    fn empty_license_file_is_not_accepted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sdk = SdkRoot::at(dir.path());
        accept_all(&sdk).expect("accept");
        std::fs::write(sdk.licenses().join("android-sdk-license"), b"").expect("truncate");

        assert!(!status(&sdk).accepted);
    }

    #[test]
    fn record_round_trips_and_gates_reacceptance() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sdk = SdkRoot::at(dir.path());
        let record_path = dir.path().join("state/licenses-accepted.json");

        assert!(!already_recorded(&record_path, &sdk));

        accept_all(&sdk).expect("accept");
        let record = AcceptanceRecord::new(vec!["android-sdk-license".to_string()]);
        write_record(&record_path, &record).expect("write");

        let loaded = read_record(&record_path).expect("read");
        assert_eq!(loaded.andx_version, env!("CARGO_PKG_VERSION"));
        assert!(already_recorded(&record_path, &sdk));
    }

    #[test]
    fn timestamps_are_rfc3339_utc() {
        let stamp = now_rfc3339();
        assert!(stamp.ends_with('Z'), "got {stamp}");
        assert_eq!(stamp.len(), 20, "got {stamp}");
        assert_eq!(&stamp[4..5], "-");
        assert_eq!(&stamp[10..11], "T");
    }

    #[test]
    fn civil_dates_convert_correctly() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_000), (2022, 1, 8));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
    }
}
