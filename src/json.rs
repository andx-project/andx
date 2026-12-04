//! The `--json` output contract (`docs/cli-design.md` §10).
//!
//! Every invocation under `--json` writes exactly one JSON document to stdout,
//! success or failure, and nothing else. Progress, warnings and the human error
//! block keep going to stderr, so a parser only ever sees the document.
//!
//! The envelope is versioned because scripts outlive releases: a breaking change
//! bumps [`SCHEMA`], additive ones do not.

use serde_json::{Value, json};

use crate::error::Error;

/// Version of the document layout.
pub const SCHEMA: u32 = 1;

/// `{"schema":1,"command":"info","ok":true,"data":{…}}`
pub fn success(command: &str, data: Value) -> Value {
    json!({
        "schema": SCHEMA,
        "command": command,
        "ok": true,
        "data": data,
    })
}

/// `{"schema":1,"command":"build","ok":false,"error":{…}}`
pub fn failure(command: &str, error: &Error) -> Value {
    json!({
        "schema": SCHEMA,
        "command": command,
        "ok": false,
        "error": error.to_json(),
    })
}

/// A failure document that also carries what the command managed to produce.
///
/// `doctor` is the reason this exists: a failed run still reports every check,
/// and a script that gates on the exit code wants that detail.
pub fn failure_with(command: &str, error: &Error, data: Value) -> Value {
    json!({
        "schema": SCHEMA,
        "command": command,
        "ok": false,
        "error": error.to_json(),
        "data": data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_success_document_carries_the_schema_and_command() {
        let doc = success("info", json!({ "root": "/home/user/.andx" }));
        assert_eq!(doc["schema"], json!(SCHEMA));
        assert_eq!(doc["command"], json!("info"));
        assert_eq!(doc["ok"], json!(true));
        assert_eq!(doc["data"]["root"], json!("/home/user/.andx"));
        assert!(doc.get("error").is_none());
    }

    #[test]
    fn a_failure_document_has_no_data() {
        let err = Error::environment("SDK platform is missing")
            .why("platforms/android-37.2 does not exist")
            .fixable("downloads about 60 MB")
            .hint("andx build");

        let doc = failure("build", &err);
        assert_eq!(doc["ok"], json!(false));
        assert_eq!(doc["error"]["kind"], json!("environment"));
        assert_eq!(doc["error"]["exit_code"], json!(1));
        assert_eq!(doc["error"]["fixable"], json!(true));
        assert_eq!(doc["error"]["fix"], json!("downloads about 60 MB"));
        assert_eq!(doc["error"]["hint"], json!("andx build"));
        assert!(doc.get("data").is_none());
    }
}
