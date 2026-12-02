//! Project-name and application-id rules.
//!
//! `andx init my-app` must produce a legal Java package. Per the Phase 0
//! review (conclusion 13): lowercase the name and map `-` to `_`; if the result
//! is still illegal, fail with a suggested valid name instead of silently
//! generating something that will not compile.

use crate::error::{Error, Result};

/// Java keywords may not be used as package segments.
const JAVA_KEYWORDS: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "try",
    "void",
    "volatile",
    "while",
    "true",
    "false",
    "null",
];

/// Normalizes a user-supplied project name for filesystem and package use.
///
/// Lowercases, trims, and maps `-`, `.` and spaces to `_`. Returns an error
/// when the result cannot start a Java package segment.
pub fn normalize_project_name(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::config("project name must not be empty")
            .why("`andx init` needs a name to derive the directory and application id")
            .hint("andx init hello"));
    }

    let normalized: String = trimmed
        .chars()
        .map(|c| match c {
            '-' | '.' | ' ' => '_',
            other => other.to_ascii_lowercase(),
        })
        .collect();

    if let Err(reason) = check_segment(&normalized) {
        let suggestion = suggest_name(&normalized);
        return Err(
            Error::config(format!("`{raw}` cannot be used as a project name"))
                .why(reason)
                .hint(format!("andx init {suggestion}")),
        );
    }

    Ok(normalized)
}

/// Builds the default application id for a normalized project name.
pub fn default_app_id(normalized_name: &str) -> String {
    format!("com.example.{normalized_name}")
}

/// Validates a fully qualified application id.
pub fn validate_app_id(app_id: &str) -> Result<()> {
    if app_id.is_empty() {
        return Err(Error::config("application id must not be empty")
            .why("`app_id` is written to `namespace` and `applicationId`"));
    }

    let segments: Vec<&str> = app_id.split('.').collect();
    if segments.len() < 2 {
        return Err(
            Error::config(format!("`{app_id}` is not a valid application id"))
                .why("an application id needs at least two segments, e.g. com.example.app")
                .hint("set app_id = \"com.example.app\" in [project]"),
        );
    }

    for segment in &segments {
        if let Err(reason) = check_segment(segment) {
            return Err(
                Error::config(format!("`{app_id}` is not a valid application id"))
                    .why(format!("segment `{segment}`: {reason}"))
                    .hint("use lowercase letters, digits and underscores, starting with a letter"),
            );
        }
    }

    Ok(())
}

/// Checks one package segment against Java identifier rules.
fn check_segment(segment: &str) -> std::result::Result<(), String> {
    if segment.is_empty() {
        return Err("segment is empty".to_string());
    }

    let mut chars = segment.chars();
    let first = chars.next().expect("non-empty checked above");

    if first.is_ascii_digit() {
        return Err(String::from("segment starts with a digit"));
    }
    if !(first.is_ascii_lowercase() || first == '_') {
        return Err(format!("segment starts with `{first}`"));
    }
    for c in chars {
        if !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
            return Err(format!("segment contains `{c}`"));
        }
    }
    if JAVA_KEYWORDS.contains(&segment) {
        return Err(format!("`{segment}` is a Java keyword"));
    }

    Ok(())
}

/// Suggests a legal name by prefixing `app` when the name starts illegally.
fn suggest_name(normalized: &str) -> String {
    let sanitized: String = normalized
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();

    let sanitized = sanitized.trim_matches('_').to_string();
    if sanitized.is_empty() {
        return String::from("app");
    }

    let starts_legally = sanitized
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_');

    let candidate = if starts_legally {
        sanitized
    } else {
        format!("app_{sanitized}")
    };

    if JAVA_KEYWORDS.contains(&candidate.as_str()) {
        format!("app_{candidate}")
    } else {
        candidate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_name_is_lowercased() {
        assert_eq!(normalize_project_name("Hello").unwrap(), "hello");
    }

    #[test]
    fn dashes_become_underscores() {
        assert_eq!(normalize_project_name("my-app").unwrap(), "my_app");
        assert_eq!(normalize_project_name("my.app").unwrap(), "my_app");
        assert_eq!(normalize_project_name("my app").unwrap(), "my_app");
    }

    #[test]
    fn leading_digit_fails_with_suggestion() {
        let err = normalize_project_name("2fa").unwrap_err();
        assert!(err.hint_text().is_some());
        assert!(err.hint_text().unwrap().contains("app_2fa"));
    }

    #[test]
    fn empty_name_fails() {
        assert!(normalize_project_name("   ").is_err());
    }

    #[test]
    fn keyword_name_fails_with_suggestion() {
        let err = normalize_project_name("class").unwrap_err();
        assert!(err.hint_text().unwrap().contains("app_class"));
    }

    #[test]
    fn default_app_id_uses_example_domain() {
        assert_eq!(default_app_id("hello"), "com.example.hello");
    }

    #[test]
    fn valid_app_ids_pass() {
        for id in ["com.example.hello", "io.acme.my_app2", "a.b"] {
            assert!(validate_app_id(id).is_ok(), "{id} should be valid");
        }
    }

    #[test]
    fn invalid_app_ids_fail() {
        for id in [
            "hello",
            "com.example.my-app",
            "com.2example.x",
            "Com.Example.X",
            "com..x",
            "com.class.x",
        ] {
            assert!(validate_app_id(id).is_err(), "{id} should be invalid");
        }
    }
}
