//! Command-line interface: clap tree and dispatch.
//!
//! The command surface follows `docs/cli-design.md` §2. Global options are
//! declared once on [`Cli`] and are accepted after the subcommand as well.

pub mod build;
pub mod cache;
pub mod doctor;
pub mod emulator;
pub mod info;
pub mod init;
pub mod jdk;
pub mod run;
pub mod sdk;

use clap::{Parser, Subcommand};

use crate::config::global::{ProxyOrigin, ProxyReport};
use crate::error::Result;
use crate::ui::{ColorChoice, Ui};

/// andx — Android development, the simple way.
#[derive(Debug, Parser)]
#[command(
    name = "andx",
    version,
    about = "Android development toolchain manager",
    long_about = "andx orchestrates the official Android toolchain (JDK, Android SDK, Gradle) \
so you can create, build and run Android apps without installing Android Studio.",
    propagate_version = true
)]
pub struct Cli {
    /// Disallow all network access.
    #[arg(long, global = true)]
    pub offline: bool,

    /// Do not install missing components; fail instead.
    #[arg(long, global = true)]
    pub no_install: bool,

    /// Verbose output (stream subprocess output).
    #[arg(long, short = 'v', global = true)]
    pub verbose: bool,

    /// Automatically accept all prompts.
    #[arg(long, short = 'y', global = true)]
    pub yes: bool,

    /// Colorize output.
    #[arg(long, global = true, value_name = "WHEN", default_value = "auto")]
    pub color: ColorChoice,

    /// Emit one JSON document on stdout (see docs/cli-design.md §10).
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

impl Command {
    /// Stable name used in `--json` documents and error output.
    pub fn name(&self) -> &'static str {
        match self {
            Command::Init { .. } => "init",
            Command::Build { .. } => "build",
            Command::Run { .. } => "run",
            Command::Doctor => "doctor",
            Command::Info => "info",
            Command::Sdk { .. } => "sdk",
            Command::Cache { .. } => "cache",
            Command::Jdk { .. } => "jdk",
            Command::Emulator { .. } => "emulator",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a new Android project.
    Init {
        /// Project name (defaults to the current directory name).
        name: Option<String>,

        /// Regenerate managed Gradle regions from andx.toml.
        #[arg(long)]
        sync: bool,
    },

    /// Build the project.
    Build {
        /// Build a signed release APK (requires [signing] in andx.toml).
        #[arg(long)]
        release: bool,
    },

    /// Build, install and launch on a device or emulator.
    Run {
        /// Target a specific device serial.
        #[arg(long, value_name = "SERIAL")]
        device: Option<String>,
    },

    /// Check the environment and project health.
    Doctor,

    /// Show version, paths and configuration sources.
    Info,

    /// Manage Android SDK components.
    Sdk {
        #[command(subcommand)]
        command: SdkCommand,
    },

    /// Manage the andx cache.
    Cache {
        #[command(subcommand)]
        command: CacheCommand,
    },

    /// Manage JDK installations.
    Jdk {
        #[command(subcommand)]
        command: JdkCommand,
    },

    /// Manage Android emulators (AVDs).
    Emulator {
        #[command(subcommand)]
        command: EmulatorCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum SdkCommand {
    /// List installed and available SDK components.
    List,
    /// Install a platform and its matching build-tools.
    Install {
        /// API level, e.g. 36.
        api: String,
    },
    /// Remove an installed platform, build-tools or system image.
    Uninstall {
        /// Package, e.g. `36`, `platforms;android-36`, `build-tools;36.0.0`.
        package: String,
    },
    /// Update installed components.
    Update,
    /// Check SDK integrity (licenses, key components).
    Doctor,
}

#[derive(Debug, Subcommand)]
pub enum CacheCommand {
    /// Delete downloaded archives and caches; toolchains and state are kept.
    Clean,
}

#[derive(Debug, Subcommand)]
pub enum JdkCommand {
    /// List available and installed JDKs.
    List,
    /// Install a specific JDK feature version.
    Install {
        /// Feature version, e.g. 21.
        #[arg(value_name = "VERSION")]
        feature: String,
    },
    /// Uninstall an andx-managed JDK.
    Uninstall {
        /// Feature version, e.g. 21.
        #[arg(value_name = "VERSION")]
        feature: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum EmulatorCommand {
    /// List available AVDs.
    List,
    /// Create an AVD (installs the system image if needed).
    Create {
        /// AVD name.
        name: String,
    },
    /// Start an AVD and wait until it has booted.
    Start {
        /// AVD name.
        name: String,
    },
}

/// Global options resolved from the command line.
#[derive(Debug, Clone)]
pub struct GlobalOptions {
    pub offline: bool,
    pub no_install: bool,
    pub verbose: bool,
    pub yes: bool,
}

impl GlobalOptions {
    /// Resolves the toolchain options for this invocation, reading the global
    /// config (`docs/architecture.md` §6 precedence).
    pub fn toolchain_options(
        &self,
        home: &crate::cache::AndxHome,
    ) -> crate::error::Result<crate::toolchain::Options> {
        let config = crate::config::global::GlobalConfig::load(home)?;
        Ok(crate::toolchain::Options {
            offline: config.resolve_offline(self.offline),
            no_install: self.no_install,
            verbose: self.verbose,
            proxy: config.resolve_proxy(),
            insecure: config.insecure,
            jdk_mirror: config.mirror.jdk.clone(),
            gradle_mirror: config.mirror.gradle.clone(),
            strict_mirror: config.mirror.strict_mirror,
            gradle_user_home: config.gradle_user_home().map(std::path::Path::to_path_buf),
        })
    }
}

impl Cli {
    /// Builds the terminal reporter for this invocation.
    pub fn ui(&self) -> Ui {
        Ui::from_options(self.color, self.verbose, self.json)
    }

    pub fn global(&self) -> GlobalOptions {
        GlobalOptions {
            offline: self.offline,
            no_install: self.no_install,
            verbose: self.verbose,
            yes: self.yes,
        }
    }
}

/// `from $HTTPS_PROXY` / `from [proxy] https`, naming where a value came from.
pub fn describe_origin(origin: ProxyOrigin, env_var: &str, key: &str) -> String {
    match origin {
        ProxyOrigin::Environment => format!("from ${env_var}"),
        ProxyOrigin::Config => format!("from [proxy] {key}"),
    }
}

/// One-line description of the proxy in effect, shared by `info` and `doctor`.
///
/// Reads the same selection the HTTP client uses, so the two cannot disagree.
pub fn describe_proxy(report: &ProxyReport) -> String {
    let Some((scheme, url, origin)) = &report.selected else {
        return "none (direct)".to_string();
    };
    // Never echo a password into the terminal.
    let shown = crate::net::redact_credentials(url);
    format!(
        "{shown} ({}; {})",
        scheme.field(),
        describe_origin(*origin, scheme.env_var(), scheme.field())
    )
}

/// The `--json` shape of the proxy settings, shared by `info` and `doctor`.
pub fn proxy_document(report: &ProxyReport) -> serde_json::Value {
    let Some((scheme, url, origin)) = &report.selected else {
        return serde_json::Value::Null;
    };
    serde_json::json!({
        "url": crate::net::redact_credentials(url),
        "scheme": scheme.field(),
        "origin": match origin {
            ProxyOrigin::Environment => "environment",
            ProxyOrigin::Config => "config",
        },
        "no_proxy": report.no_proxy.as_ref().map(|(value, _)| value.clone()),
        "ca_cert": report
            .ca_cert
            .as_ref()
            .map(|(path, _)| path.display().to_string()),
    })
}

/// Executes the parsed command.
pub fn execute(cli: Cli) -> Result<()> {
    let ui = cli.ui();
    let opts = cli.global();
    let command = cli.command.name();

    let result = match cli.command {
        Command::Init { name, sync } => init::execute(&ui, &opts, name, sync),
        Command::Build { release } => build::execute(&ui, &opts, release),
        Command::Run { device } => run::execute(&ui, &opts, device),
        Command::Doctor => doctor::execute(&ui, &opts),
        Command::Info => info::execute(&ui, &opts),
        Command::Sdk { command } => sdk::execute(&ui, &opts, command),
        Command::Cache { command } => cache::execute(&ui, &opts, command),
        Command::Jdk { command } => jdk::execute(&ui, &opts, command),
        Command::Emulator { command } => emulator::execute(&ui, &opts, command),
    };

    // Exactly one document per invocation: a command that defines no payload
    // still owes a parser something, and failures are described here unless the
    // command already wrote a richer document (doctor reports its own checks).
    if ui.json_pending() {
        match &result {
            Ok(()) => ui.emit_json(&crate::json::success(
                command,
                serde_json::Value::Object(serde_json::Map::new()),
            )),
            Err(err) => ui.emit_json(&crate::json::failure(command, err)),
        }
    }

    result
}
