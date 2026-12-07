//! Terminal output: progress, warnings, errors, colors.
//!
//! Rules from `docs/cli-design.md` §6:
//! - stdout carries machine-readable results only;
//! - stderr carries progress, warnings, errors and streamed subprocess output;
//! - color is used only on a TTY and never when `--color never` is given.

use std::io::IsTerminal;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::ValueEnum;

use crate::error::{Error, Fix};
use crate::i18n::{Lang, Messages};

/// `--color` command-line choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}

impl ColorChoice {
    /// Resolves the choice against the actual terminal capabilities.
    pub fn enabled(self, is_tty: bool) -> bool {
        match self {
            ColorChoice::Always => true,
            ColorChoice::Never => false,
            ColorChoice::Auto => is_tty,
        }
    }
}

mod style {
    pub const RESET: &str = "\x1b[0m";
    pub const BOLD: &str = "\x1b[1m";
    pub const RED: &str = "\x1b[31m";
    pub const GREEN: &str = "\x1b[32m";
    pub const YELLOW: &str = "\x1b[33m";
    pub const DIM: &str = "\x1b[2m";
}

/// Terminal reporter shared by every command.
#[derive(Debug, Clone)]
pub struct Ui {
    lang: Lang,
    color: bool,
    verbose: bool,
    /// `--json`: stdout carries exactly one document and nothing else.
    json: bool,
    /// Set once a command emitted its document, so the dispatcher can fall back
    /// to an empty one instead of leaving stdout silent.
    emitted: Arc<AtomicBool>,
}

impl Ui {
    pub fn new(lang: Lang, color: bool, verbose: bool) -> Self {
        Self {
            lang,
            color,
            verbose,
            json: false,
            emitted: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Builds a `Ui` from the resolved command-line options.
    pub fn from_options(choice: ColorChoice, verbose: bool, json: bool) -> Self {
        let stdout_tty = std::io::stdout().is_terminal();
        let stderr_tty = std::io::stderr().is_terminal();
        let mut ui = Self::new(
            Lang::detect(),
            choice.enabled(stdout_tty && stderr_tty),
            verbose,
        );
        ui.json = json;
        ui
    }

    /// True when stdout is reserved for a single JSON document.
    pub fn json(&self) -> bool {
        self.json
    }

    /// Writes the invocation's JSON document to stdout.
    pub fn emit_json(&self, document: &serde_json::Value) {
        match serde_json::to_string(document) {
            Ok(text) => {
                println!("{text}");
                self.emitted.store(true, Ordering::Relaxed);
            }
            Err(err) => self.debug(format!("could not serialise the JSON document: {err}")),
        }
    }

    /// True when no document has been written yet (lets the dispatcher emit an
    /// empty one rather than leaving a parser with nothing to read).
    pub fn json_pending(&self) -> bool {
        self.json && !self.emitted.load(Ordering::Relaxed)
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    pub fn messages(&self) -> &'static Messages {
        self.lang.messages()
    }

    pub fn verbose(&self) -> bool {
        self.verbose
    }

    /// Flushes stdout before writing to stderr.
    ///
    /// Machine-readable results go to stdout (block-buffered when piped) while
    /// progress and warnings go to stderr (unbuffered). Without this flush the
    /// two streams interleave out of order, which makes reports like
    /// `andx doctor` read as nonsense.
    fn sync_streams() {
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("{code}{text}{}", style::RESET)
        } else {
            text.to_string()
        }
    }

    /// A machine-readable result line on stdout, e.g. the APK path.
    ///
    /// Silent under `--json`: the document carries the same information, and a
    /// stray line would make stdout unparseable.
    pub fn result(&self, text: impl AsRef<str>) {
        if !self.json {
            println!("{}", text.as_ref());
        }
    }

    /// Informational text on stdout.
    pub fn info(&self, text: impl AsRef<str>) {
        if !self.json {
            println!("{}", text.as_ref());
        }
    }

    /// A success line on stdout.
    pub fn success(&self, text: impl AsRef<str>) {
        if self.json {
            return;
        }
        let mark = self.paint(style::GREEN, "✓");
        println!("{mark} {}", text.as_ref());
    }

    /// A warning on stderr.
    pub fn warn(&self, text: impl AsRef<str>) {
        Self::sync_streams();
        let mark = self.paint(style::YELLOW, "!");
        eprintln!("{mark} {}", text.as_ref());
    }

    /// A progress step on stderr: `[1/4] Checking JDK...`.
    pub fn step(&self, index: usize, total: usize, text: impl AsRef<str>) {
        Self::sync_streams();
        let label = self.paint(style::DIM, &format!("[{index}/{total}]"));
        eprintln!("{label} {}", text.as_ref());
    }

    /// A diagnostic line shown only with `--verbose`.
    pub fn debug(&self, text: impl AsRef<str>) {
        if self.verbose {
            Self::sync_streams();
            let prefix = self.paint(style::DIM, "·");
            eprintln!("{prefix} {}", text.as_ref());
        }
    }

    /// Renders an error using the four-part format from `docs/cli-design.md` §4.
    pub fn error(&self, err: &Error) {
        Self::sync_streams();
        let messages = self.messages();
        let cross = self.paint(style::RED, "✗");
        eprintln!("{cross} {}", self.paint(style::BOLD, err.summary()));

        if let Some(why) = err.why_text() {
            // A `why` can quote a tool's own output; keep its continuation
            // lines aligned with the first instead of at the left margin.
            let mut lines = why.lines();
            eprintln!("  {}: {}", messages.why, lines.next().unwrap_or_default());
            for line in lines {
                eprintln!("    {line}");
            }
        }

        let (fix_label, fix_detail) = match err.fix() {
            Fix::Automatic(action) => (messages.can_fix_yes, action.as_str()),
            Fix::Manual => (messages.can_fix_no, ""),
        };
        if fix_detail.is_empty() {
            eprintln!("  {}: {fix_label}", messages.can_fix);
        } else {
            eprintln!("  {}: {fix_label} ({fix_detail})", messages.can_fix);
        }

        if let Some(hint) = err.hint_text() {
            eprintln!("  {}: {hint}", messages.next_step);
        }

        if self.verbose {
            if let Some(source) = err.source_error() {
                eprintln!(
                    "  {}",
                    self.paint(style::DIM, &format!("caused by: {source}"))
                );
            }
            eprintln!(
                "  {}",
                self.paint(style::DIM, &format!("kind: {:?}", err.kind()))
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_choice_resolution() {
        assert!(ColorChoice::Always.enabled(false));
        assert!(!ColorChoice::Never.enabled(true));
        assert!(ColorChoice::Auto.enabled(true));
        assert!(!ColorChoice::Auto.enabled(false));
    }

    #[test]
    fn plain_paint_without_color_matches_input() {
        let ui = Ui::new(Lang::En, false, false);
        assert_eq!(ui.paint(style::RED, "boom"), "boom");
    }

    #[test]
    fn paint_with_color_wraps_ansi_codes() {
        let ui = Ui::new(Lang::En, true, false);
        assert_eq!(ui.paint(style::RED, "boom"), "\x1b[31mboom\x1b[0m");
    }
}
