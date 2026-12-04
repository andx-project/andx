//! Unified error model.
//!
//! Every error carries the four pieces required by `docs/cli-design.md` §4:
//! what happened, why, whether andx can fix it, and what to do next.
//! The exit code is derived from [`ErrorKind`] (see `docs/cli-design.md` §5).

use std::fmt;
use std::path::{Path, PathBuf};

pub type Result<T> = std::result::Result<T, Error>;

/// Error category. Determines the rendered style and the process exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// A system component is missing or has the wrong version.
    Environment,
    /// Download, proxy, TLS or checksum failure.
    Network,
    /// `andx.toml` or global configuration problem.
    Config,
    /// Not an Android project, template conflict, existing files.
    Project,
    /// Gradle/AGP build failure.
    Build,
    /// No device, install failure, launch failure.
    Device,
    /// A bug in andx itself.
    Internal,
}

impl ErrorKind {
    /// Stable machine-readable name used by `--json`.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorKind::Environment => "environment",
            ErrorKind::Network => "network",
            ErrorKind::Config => "config",
            ErrorKind::Project => "project",
            ErrorKind::Build => "build",
            ErrorKind::Device => "device",
            ErrorKind::Internal => "internal",
        }
    }

    /// Process exit code for this category.
    pub fn exit_code(self) -> i32 {
        match self {
            ErrorKind::Environment | ErrorKind::Config | ErrorKind::Project | ErrorKind::Device => {
                1
            }
            ErrorKind::Internal => 2,
            ErrorKind::Build => 3,
            ErrorKind::Network => 4,
        }
    }
}

/// Whether andx can resolve the error on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// andx can fix it; the string describes the action (e.g. "downloads ~60 MB").
    Automatic(String),
    /// The user must act.
    Manual,
}

impl Fix {
    pub fn is_automatic(&self) -> bool {
        matches!(self, Fix::Automatic(_))
    }
}

/// A user-facing error with actionable context.
#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    /// One-sentence description of what happened.
    summary: String,
    /// Root cause with evidence (path, version, exit code).
    why: Option<String>,
    /// Whether andx can repair it automatically.
    fix: Fix,
    /// A copy-pasteable next command.
    hint: Option<String>,
    /// Underlying cause, preserved for `--verbose` and logs.
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl Error {
    pub fn new(kind: ErrorKind, summary: impl Into<String>) -> Self {
        Self {
            kind,
            summary: summary.into(),
            why: None,
            fix: Fix::Manual,
            hint: None,
            source: None,
        }
    }

    pub fn environment(summary: impl Into<String>) -> Self {
        Self::new(ErrorKind::Environment, summary)
    }

    pub fn network(summary: impl Into<String>) -> Self {
        Self::new(ErrorKind::Network, summary)
    }

    pub fn config(summary: impl Into<String>) -> Self {
        Self::new(ErrorKind::Config, summary)
    }

    pub fn project(summary: impl Into<String>) -> Self {
        Self::new(ErrorKind::Project, summary)
    }

    pub fn build(summary: impl Into<String>) -> Self {
        Self::new(ErrorKind::Build, summary)
    }

    pub fn device(summary: impl Into<String>) -> Self {
        Self::new(ErrorKind::Device, summary)
    }

    pub fn internal(summary: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, summary)
    }

    /// Explains the root cause, ideally with evidence.
    pub fn why(mut self, why: impl Into<String>) -> Self {
        self.why = Some(why.into());
        self
    }

    /// States that andx can fix this automatically, describing the action.
    pub fn fixable(mut self, action: impl Into<String>) -> Self {
        self.fix = Fix::Automatic(action.into());
        self
    }

    /// Suggests the next command the user should run.
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Attaches the underlying error for diagnostics.
    pub fn caused_by(mut self, source: impl std::error::Error + Send + Sync + 'static) -> Self {
        self.source = Some(Box::new(source));
        self
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub fn summary(&self) -> &str {
        &self.summary
    }

    pub fn why_text(&self) -> Option<&str> {
        self.why.as_deref()
    }

    pub fn fix(&self) -> &Fix {
        &self.fix
    }

    pub fn hint_text(&self) -> Option<&str> {
        self.hint.as_deref()
    }

    pub fn source_error(&self) -> Option<&(dyn std::error::Error + Send + Sync)> {
        self.source.as_deref().map(|e| e as _)
    }

    /// Exit code for this error.
    pub fn exit_code(&self) -> i32 {
        self.kind.exit_code()
    }

    /// The same four parts the human renderer prints, for `--json`.
    pub fn to_json(&self) -> serde_json::Value {
        let (fixable, fix) = match &self.fix {
            Fix::Automatic(action) => (true, Some(action.as_str())),
            Fix::Manual => (false, None),
        };

        serde_json::json!({
            "kind": self.kind.as_str(),
            "summary": self.summary,
            "why": self.why,
            "fixable": fixable,
            "fix": fix,
            "hint": self.hint,
            "exit_code": self.exit_code(),
        })
    }

    /// Wraps an I/O failure with the affected path as evidence.
    pub fn io(path: impl AsRef<Path>, err: std::io::Error) -> Self {
        let path = path.as_ref().to_path_buf();
        let summary = format!("I/O operation failed: {}", err);
        Error::internal(summary)
            .why(format!("path: {}", path.display()))
            .caused_by(err)
    }

    /// A file was expected at `path` but is missing.
    pub fn missing_file(kind: ErrorKind, path: impl AsRef<Path>) -> Self {
        let path: PathBuf = path.as_ref().to_path_buf();
        Error::new(kind, format!("required file not found: {}", path.display()))
            .why(String::from("the file does not exist or is not readable"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.summary)?;
        if let Some(why) = &self.why {
            write!(f, " ({why})")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|e| e as &(dyn std::error::Error + 'static))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_follow_the_documented_table() {
        assert_eq!(Error::environment("x").exit_code(), 1);
        assert_eq!(Error::config("x").exit_code(), 1);
        assert_eq!(Error::project("x").exit_code(), 1);
        assert_eq!(Error::device("x").exit_code(), 1);
        assert_eq!(Error::internal("x").exit_code(), 2);
        assert_eq!(Error::build("x").exit_code(), 3);
        assert_eq!(Error::network("x").exit_code(), 4);
    }

    #[test]
    fn builder_populates_all_four_parts() {
        let err = Error::environment("SDK platform-36 is not installed")
            .why("platforms/android-36 is missing from the SDK")
            .fixable("downloads about 60 MB")
            .hint("andx build");

        assert_eq!(err.kind(), ErrorKind::Environment);
        assert_eq!(err.summary(), "SDK platform-36 is not installed");
        assert!(err.why_text().is_some());
        assert!(err.fix().is_automatic());
        assert_eq!(err.hint_text(), Some("andx build"));
    }

    #[test]
    fn display_keeps_summary_and_why() {
        let err = Error::network("checksum mismatch").why("expected abc, got def");
        let text = err.to_string();
        assert!(text.contains("checksum mismatch"));
        assert!(text.contains("expected abc, got def"));
    }
}
