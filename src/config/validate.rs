//! Semantic validation of `andx.toml`.
//!
//! Structural problems (unknown keys, wrong types) are caught by serde; this
//! module enforces the meaning: legal ids, consistent SDK levels, a compatible
//! toolchain combination, and well-formed mirror/signing settings.

use crate::config::compat;
use crate::config::model::AndxManifest;
use crate::config::naming;
use crate::error::{Error, Result};

/// Validates a fully parsed manifest.
pub fn validate(manifest: &AndxManifest) -> Result<()> {
    let app_id = manifest.app_id();
    naming::validate_app_id(&app_id)?;

    validate_sdk_levels(manifest)?;
    validate_toolchain(manifest)?;
    validate_kotlin(manifest)?;
    validate_mirror(manifest)?;
    validate_signing(manifest)?;

    Ok(())
}

fn validate_sdk_levels(manifest: &AndxManifest) -> Result<()> {
    let android = &manifest.android;
    let min = android.min_sdk();
    let target = android.target_sdk();
    let compile = android.compile_sdk();

    if min > target.major() {
        return Err(
            Error::config(format!("minSdk {min} is higher than targetSdk {target}"))
                .why("an app cannot require a newer API than it targets")
                .hint(format!(
                    "set [android] min_sdk = {} or lower",
                    target.major()
                )),
        );
    }

    if target > compile {
        return Err(Error::config(format!(
            "targetSdk {target} is higher than compileSdk {compile}"
        ))
        .why("targetSdk must not exceed the API level the project compiles against")
        .fixable(format!("install platform {target}"))
        .hint(format!("andx sdk install {}", target.major())));
    }

    if let Some(build_tools) = &android.build_tools {
        let pattern_ok = build_tools
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
        if !pattern_ok || !build_tools.contains('.') {
            return Err(Error::config(format!(
                "`{build_tools}` is not a valid build-tools version"
            ))
            .why("build-tools versions look like `36.0.0`")
            .hint("remove [android] build_tools to use the default"));
        }
    }

    Ok(())
}

fn validate_toolchain(manifest: &AndxManifest) -> Result<()> {
    compat::check_combination(
        &manifest.agp.version,
        &manifest.gradle.version,
        &manifest.jdk.version,
        manifest.android.compile_sdk(),
    )
}

fn validate_kotlin(manifest: &AndxManifest) -> Result<()> {
    if let Some(version) = &manifest.kotlin.version {
        compat::parse_lenient(version).map_err(|err| {
            Error::config(format!("`{version}` is not a valid Kotlin version"))
                .why(err.to_string())
                .hint("remove [kotlin] version to use the Kotlin bundled with AGP")
        })?;
    }

    if !manifest.compose.enabled && !manifest.compose.bom.is_empty() {
        // Not an error: the BOM is simply unused when Compose is disabled.
        return Ok(());
    }

    Ok(())
}

fn validate_mirror(manifest: &AndxManifest) -> Result<()> {
    let Some(maven) = &manifest.mirror.maven else {
        return Ok(());
    };

    if !maven.starts_with("https://") {
        return Err(Error::config("the maven mirror must use https")
            .why(format!("`{maven}` does not start with https://"))
            .hint("set [mirror] maven = \"https://mirror.example.com/maven\""));
    }

    Ok(())
}

fn validate_signing(manifest: &AndxManifest) -> Result<()> {
    let Some(signing) = &manifest.signing else {
        return Ok(());
    };

    if signing.store_file.trim().is_empty() {
        return Err(Error::config("[signing] store_file must not be empty")
            .why("`andx build --release` needs a keystore to sign with")
            .hint("set [signing] store_file = \"release.keystore\""));
    }

    if signing.key_alias.trim().is_empty() {
        return Err(Error::config("[signing] key_alias must not be empty")
            .why("the keystore key alias identifies which key signs the APK")
            .hint("set [signing] key_alias = \"release\""));
    }

    for (key, value) in [
        ("store_password_env", &signing.store_password_env),
        (
            "key_password_env",
            signing
                .key_password_env
                .as_ref()
                .unwrap_or(&signing.store_password_env),
        ),
    ] {
        if value.trim().is_empty() {
            return Err(Error::config(format!("[signing] {key} must not be empty"))
                .why("passwords are read from environment variables, never from andx.toml")
                .hint(format!("set [signing] {key} = \"ANDX_STORE_PASSWORD\"")));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(text: &str) -> AndxManifest {
        toml::from_str(text).expect("parse")
    }

    #[test]
    fn minimal_manifest_is_valid() {
        validate(&manifest("[project]\nname = \"hello\"\n")).expect("valid");
    }

    #[test]
    fn min_sdk_above_target_is_rejected() {
        let err = validate(&manifest(
            "[project]\nname = \"hello\"\n[android]\nmin_sdk = 30\ntarget_sdk = 23\n",
        ))
        .unwrap_err();
        assert!(err.summary().contains("minSdk 30"));
    }

    #[test]
    fn target_above_compile_is_rejected() {
        let err = validate(&manifest(
            "[project]\nname = \"hello\"\n[android]\ntarget_sdk = 35\ncompile_sdk = 34\n",
        ))
        .unwrap_err();
        assert!(err.summary().contains("targetSdk 35"));
    }

    #[test]
    fn http_mirror_is_rejected() {
        let err = validate(&manifest(
            "[project]\nname = \"hello\"\n[mirror]\nmaven = \"http://mirror.example.com\"\n",
        ))
        .unwrap_err();
        assert!(err.summary().contains("https"));
    }

    #[test]
    fn empty_signing_alias_is_rejected() {
        let err = validate(&manifest(
            "[project]\nname = \"hello\"\n[signing]\nstore_file = \"k.keystore\"\nkey_alias = \"\"\nstore_password_env = \"A\"\n",
        ))
        .unwrap_err();
        assert!(err.summary().contains("key_alias"));
    }

    #[test]
    fn signing_config_is_accepted() {
        validate(&manifest(
            "[project]\nname = \"hello\"\n[signing]\nstore_file = \"k.keystore\"\nkey_alias = \"release\"\nstore_password_env = \"A\"\nkey_password_env = \"B\"\n",
        ))
        .expect("valid signing");
    }

    #[test]
    fn invalid_app_id_is_rejected() {
        let err = validate(&manifest(
            "[project]\nname = \"hello\"\napp_id = \"com.example.my-app\"\n",
        ))
        .unwrap_err();
        assert!(err.summary().contains("not a valid application id"));
    }

    #[test]
    fn bad_kotlin_version_is_rejected() {
        let err = validate(&manifest(
            "[project]\nname = \"hello\"\n[kotlin]\nversion = \"latest\"\n",
        ))
        .unwrap_err();
        assert!(err.summary().contains("Kotlin version"));
    }
}
