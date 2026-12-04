//! Cross-platform subprocess execution.
//!
//! No shell is ever involved: arguments are passed as an array so paths with
//! spaces work and Windows needs no `cmd /c`. Environment variables are injected
//! per-command, never mutating the parent process (see `docs/architecture.md` §7).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use crate::error::{Error, Result};

/// Appends the platform executable suffix to a bare command name.
pub fn exe_name(name: &str) -> OsString {
    if cfg!(windows) && !name.ends_with(".exe") {
        OsString::from(format!("{name}.exe"))
    } else {
        OsString::from(name)
    }
}

/// Path of a tool inside a toolchain home (`bin/<name>`).
pub fn tool_in(home: &Path, name: &str) -> PathBuf {
    home.join("bin").join(exe_name(name))
}

/// Current `PATH` entries as absolute paths.
pub fn search_path() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|value| std::env::split_paths(&value).collect())
        .unwrap_or_default()
}

/// Locates an executable on `PATH` without spawning it.
pub fn which(name: &str) -> Option<PathBuf> {
    let target = exe_name(name);
    for dir in search_path() {
        let candidate = dir.join(&target);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// True when the path exists and (on Unix) carries an execute bit.
pub fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Makes a file executable where the platform has such a bit.
pub fn make_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(path).map_err(|err| Error::io(path, err))?;
        let mut perms = meta.permissions();
        let mode = perms.mode();
        // Keep the read/write bits, add execute wherever read is granted.
        let new_mode = mode | ((mode & 0o444) >> 2);
        if new_mode != mode {
            perms.set_mode(new_mode);
            std::fs::set_permissions(path, perms).map_err(|err| Error::io(path, err))?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// A fully described child process.
#[derive(Debug, Clone)]
pub struct CommandSpec {
    program: PathBuf,
    args: Vec<OsString>,
    envs: Vec<(OsString, OsString)>,
    removed_envs: Vec<OsString>,
    dir: Option<PathBuf>,
}

impl CommandSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            envs: Vec::new(),
            removed_envs: Vec::new(),
            dir: None,
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.envs.push((key.into(), value.into()));
        self
    }

    pub fn env_opt(self, key: impl Into<OsString>, value: Option<impl Into<OsString>>) -> Self {
        match value {
            Some(value) => self.env(key, value),
            None => self,
        }
    }

    pub fn env_remove(mut self, key: impl Into<OsString>) -> Self {
        self.removed_envs.push(key.into());
        self
    }

    pub fn current_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.dir = Some(dir.into());
        self
    }

    /// The program, arguments and injected environment (for helpers that need
    /// to drive stdin themselves).
    pub fn parts(&self) -> (PathBuf, Vec<OsString>, Vec<(OsString, OsString)>) {
        (self.program.clone(), self.args.clone(), self.envs.clone())
    }

    /// Renders the command for diagnostics, redacting nothing (no secrets here).
    pub fn display(&self) -> String {
        let mut parts = vec![self.program.display().to_string()];
        for arg in &self.args {
            parts.push(arg.to_string_lossy().to_string());
        }
        parts.join(" ")
    }

    fn to_command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args);

        for (key, value) in &self.envs {
            command.env(key, value);
        }
        for key in &self.removed_envs {
            command.env_remove(key);
        }
        if let Some(dir) = &self.dir {
            command.current_dir(dir);
        }

        command
    }
}

/// Captured result of a finished process.
#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
    pub command: String,
}

impl Output {
    pub fn succeeded(&self) -> bool {
        self.status.success()
    }

    /// Combined output, used when tools log to either stream.
    pub fn combined(&self) -> String {
        let mut text = self.stdout.clone();
        if !self.stderr.is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&self.stderr);
        }
        text
    }
}

/// Runs a command and captures both streams.
pub fn run_capture(spec: &CommandSpec) -> Result<Output> {
    let command_text = spec.display();
    let output = with_exec_retry(|| spec.to_command().output()).map_err(|err| {
        let summary = if err.kind() == std::io::ErrorKind::NotFound {
            format!("command not found: {}", spec.program.display())
        } else {
            format!("failed to run {}", spec.program.display())
        };
        Error::environment(summary)
            .why(err.to_string())
            .hint("check that the tool exists and is executable")
            .caused_by(err)
    })?;

    Ok(Output {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        command: command_text,
    })
}

/// Runs a command, forwarding its stdout/stderr to this process's streams.
pub fn run_inherit(spec: &CommandSpec) -> Result<ExitStatus> {
    let command_text = spec.display();
    let status = with_exec_retry(|| {
        spec.to_command()
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
    })
    .map_err(|err| {
        Error::build(format!("failed to run {command_text}"))
            .why(err.to_string())
            .caused_by(err)
    })?;
    Ok(status)
}

/// Runs `spec` with the child's stdout forwarded to our stderr.
///
/// `--json` reserves stdout for a single document, but streaming tools (Gradle,
/// adb, avdmanager) write progress there. Forwarding keeps that output visible
/// on the diagnostic stream without letting it corrupt the document.
pub fn run_inherit_stdout_to_stderr(spec: &CommandSpec) -> Result<ExitStatus> {
    let command_text = spec.display();
    let status = with_exec_retry(|| spawn_forwarding_stdout(spec)).map_err(|err| {
        Error::build(format!("failed to run {command_text}"))
            .why(err.to_string())
            .caused_by(err)
    })?;
    Ok(status)
}

fn spawn_forwarding_stdout(spec: &CommandSpec) -> std::io::Result<ExitStatus> {
    let mut child = spec
        .to_command()
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;

    let mut stdout = child.stdout.take().expect("stdout was piped");
    let forward = std::thread::spawn(move || {
        let mut stderr = std::io::stderr();
        // A closed stderr must not be reported as a build failure.
        let _ = std::io::copy(&mut stdout, &mut stderr);
    });

    let status = child.wait();
    let _ = forward.join();
    status
}

/// Convenience wrapper for "run and capture, require success".
pub fn run_checked(spec: &CommandSpec) -> Result<Output> {
    let output = run_capture(spec)?;
    if output.succeeded() {
        Ok(output)
    } else {
        Err(Error::environment(format!(
            "{} exited with {}",
            spec.program.display(),
            output.status
        ))
        .why(output.stderr.trim().to_string())
        .caused_by(std::io::Error::other(output.command)))
    }
}

/// True when the given OS string is non-empty after trimming.
pub fn is_set(value: Option<&OsStr>) -> bool {
    value
        .map(|v| !v.to_string_lossy().trim().is_empty())
        .unwrap_or(false)
}

/// How many times a spawn is attempted before ETXTBSY is reported.
const EXEC_ATTEMPTS: u32 = 8;

/// `ETXTBSY`. The same value is used on Linux and macOS.
#[cfg(unix)]
const TEXT_FILE_BUSY: i32 = 26;

#[cfg(unix)]
fn is_text_file_busy(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(TEXT_FILE_BUSY)
}

#[cfg(not(unix))]
fn is_text_file_busy(_err: &std::io::Error) -> bool {
    false
}

/// Runs `attempt`, retrying briefly while the target binary is still being written.
///
/// `execve` returns ETXTBSY when any process still holds the file open for
/// writing. That is a race, not a broken installation: another thread may have
/// forked between `write()` and `exec()` (inheriting the descriptor until it
/// execs), or a concurrent andx process may be extracting the same toolchain.
/// Retrying turns a spurious failure into a short pause.
pub fn with_exec_retry<T, F>(mut attempt: F) -> std::io::Result<T>
where
    F: FnMut() -> std::io::Result<T>,
{
    let mut backoff = std::time::Duration::from_millis(5);
    let mut tries = 1;

    loop {
        match attempt() {
            Ok(value) => return Ok(value),
            Err(err) if is_text_file_busy(&err) && tries < EXEC_ATTEMPTS => {
                std::thread::sleep(backoff);
                backoff *= 2;
                tries += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_name_adds_suffix_only_on_windows() {
        let name = exe_name("java");
        if cfg!(windows) {
            assert_eq!(name, OsString::from("java.exe"));
        } else {
            assert_eq!(name, OsString::from("java"));
        }
    }

    #[test]
    fn capture_reads_stdout_and_status() {
        let spec = if cfg!(windows) {
            CommandSpec::new("cmd").args(["/c", "echo", "hello"])
        } else {
            CommandSpec::new("sh").args(["-c", "echo hello"])
        };
        let output = run_capture(&spec).expect("run");
        assert!(output.succeeded());
        assert!(output.stdout.contains("hello"));
    }

    #[test]
    fn missing_program_is_an_environment_error() {
        let err = run_capture(&CommandSpec::new("andx-definitely-not-installed")).unwrap_err();
        assert!(err.summary().contains("command not found"));
    }

    #[cfg(unix)]
    #[test]
    fn text_file_busy_is_retried_until_the_writer_lets_go() {
        use std::cell::Cell;

        let attempts = Cell::new(0);
        let result: std::io::Result<u8> = with_exec_retry(|| {
            attempts.set(attempts.get() + 1);
            if attempts.get() < 3 {
                Err(std::io::Error::from_raw_os_error(TEXT_FILE_BUSY))
            } else {
                Ok(7)
            }
        });

        assert_eq!(result.expect("retried"), 7);
        assert_eq!(attempts.get(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn text_file_busy_gives_up_and_surfaces_the_error() {
        let result: std::io::Result<u8> =
            with_exec_retry(|| Err(std::io::Error::from_raw_os_error(TEXT_FILE_BUSY)));

        let err = result.expect_err("must not retry forever");
        assert_eq!(err.raw_os_error(), Some(TEXT_FILE_BUSY));
    }

    #[test]
    fn other_spawn_errors_are_not_retried() {
        use std::cell::Cell;

        let attempts = Cell::new(0);
        let result: std::io::Result<u8> = with_exec_retry(|| {
            attempts.set(attempts.get() + 1);
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        });

        assert!(result.is_err());
        assert_eq!(attempts.get(), 1, "only ETXTBSY is worth retrying");
    }

    #[test]
    fn environment_is_injected_per_command() {
        let spec = if cfg!(windows) {
            CommandSpec::new("cmd")
                .args(["/c", "echo %ANDX_TEST_VALUE%"])
                .env("ANDX_TEST_VALUE", "injected")
        } else {
            CommandSpec::new("sh")
                .args(["-c", "printf %s \"$ANDX_TEST_VALUE\""])
                .env("ANDX_TEST_VALUE", "injected")
        };
        let output = run_capture(&spec).expect("run");
        assert!(output.stdout.contains("injected"));
    }

    #[test]
    fn nonzero_exit_is_reported_by_run_checked() {
        let spec = if cfg!(windows) {
            CommandSpec::new("cmd").args(["/c", "exit 3"])
        } else {
            CommandSpec::new("sh").args(["-c", "exit 3"])
        };
        let err = run_checked(&spec).unwrap_err();
        assert!(err.summary().contains("exited with"));
    }

    #[test]
    fn which_finds_yes_on_unix_like_systems() {
        if cfg!(windows) {
            return;
        }
        assert!(which("sh").is_some());
        assert!(which("definitely-not-a-real-binary-xyz").is_none());
    }
}
