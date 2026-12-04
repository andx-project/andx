//! Global configuration: `ANDX_HOME/state/config.toml`.
//!
//! Holds environment-level settings that must not travel with a project
//! (`docs/networking.md` §7): toolchain mirrors, proxy overrides, offline
//! preference and the Gradle user home.
//!
//! Precedence (`docs/architecture.md` §6):
//! command-line flags > project `andx.toml` > this file > built-in defaults.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::cache::AndxHome;
use crate::error::{Error, Result};
use crate::net::{ProxyConfig, ProxyScheme};

/// Root of `config.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlobalConfig {
    /// Default offline behaviour when `--offline` is not passed.
    #[serde(default)]
    pub offline: bool,

    #[serde(default)]
    pub mirror: MirrorSection,

    #[serde(default)]
    pub proxy: ProxySection,

    #[serde(default)]
    pub gradle: GradleSection,

    /// Allow `http://` downloads. Only for tests and trusted local mirrors.
    #[serde(default)]
    pub insecure: bool,
}

/// `[mirror]`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MirrorSection {
    /// Base URL replacing `api.adoptium.net` (and the GitHub asset host).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jdk: Option<String>,

    /// Base URL replacing `services.gradle.org`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradle: Option<String>,

    /// Fallback Maven mirror used when a project does not define one.
    /// Written into generated projects, so it must cover Google Maven,
    /// Maven Central and the Gradle Plugin Portal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maven: Option<String>,

    /// When true, a failing mirror is an error instead of falling back.
    #[serde(default)]
    pub strict_mirror: bool,
}

/// `[proxy]` — overrides the environment variables when present.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxySection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub https: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socks5: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_proxy: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_cert: Option<PathBuf>,
}

impl ProxySection {
    pub fn is_empty(&self) -> bool {
        self.http.is_none()
            && self.https.is_none()
            && self.socks5.is_none()
            && self.no_proxy.is_none()
            && self.ca_cert.is_none()
    }

    /// Merges this section over the environment-derived settings.
    ///
    /// Values set here win; unset fields keep the environment value.
    pub fn over(&self, env: ProxyConfig) -> ProxyConfig {
        ProxyConfig {
            http: self.http.clone().or(env.http),
            https: self.https.clone().or(env.https),
            all: self.socks5.clone().or(env.all),
            no_proxy: self.no_proxy.clone().or(env.no_proxy),
            ca_cert: self.ca_cert.clone().or(env.ca_cert),
        }
    }
}

/// `[gradle]`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradleSection {
    /// Override `GRADLE_USER_HOME` (CI, isolated environments).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_home: Option<PathBuf>,
}

/// Where an effective proxy setting came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyOrigin {
    /// A `*_PROXY` environment variable.
    Environment,
    /// A key inside `[proxy]` in the global config.
    Config,
}

/// The proxy settings in effect, with the provenance of each value.
///
/// The report exists so `andx info` and `andx doctor` describe the same decision
/// the HTTP client makes; both read [`crate::net::ProxyConfig::selected`].
#[derive(Debug, Clone, Default)]
pub struct ProxyReport {
    /// The merged settings handed to the HTTP client.
    pub config: ProxyConfig,
    /// The URL that will be used: which field, the value, and where it came from.
    pub selected: Option<(ProxyScheme, String, ProxyOrigin)>,
    pub no_proxy: Option<(String, ProxyOrigin)>,
    pub ca_cert: Option<(PathBuf, ProxyOrigin)>,
    /// True when any `*_PROXY` variable was set.
    pub from_environment: bool,
}

impl ProxyReport {
    pub fn is_empty(&self) -> bool {
        self.selected.is_none()
    }

    /// True when the proxy comes from `[proxy]` alone.
    ///
    /// Gradle and `sdkmanager` read neither the config nor the environment
    /// (`docs/networking.md` §4), so this is the shape that surprises people.
    pub fn config_only(&self) -> bool {
        matches!(self.selected, Some((_, _, ProxyOrigin::Config))) && !self.from_environment
    }
}

/// Pure form of [`GlobalConfig::proxy_report`], so it can be tested without
/// mutating the process environment.
pub fn proxy_report_from(section: &ProxySection, env: ProxyConfig) -> ProxyReport {
    let from_environment = !env.is_empty();
    let config = section.over(env);

    let origin = |from_config: bool| {
        if from_config {
            ProxyOrigin::Config
        } else {
            ProxyOrigin::Environment
        }
    };

    let selected = config.selected().map(|(scheme, url)| {
        let from_config = match scheme {
            ProxyScheme::Https => section.https.is_some(),
            ProxyScheme::Http => section.http.is_some(),
            ProxyScheme::All => section.socks5.is_some(),
        };
        (scheme, url.to_string(), origin(from_config))
    });

    ProxyReport {
        selected,
        no_proxy: config
            .no_proxy
            .clone()
            .map(|value| (value, origin(section.no_proxy.is_some()))),
        ca_cert: config
            .ca_cert
            .clone()
            .map(|value| (value, origin(section.ca_cert.is_some()))),
        from_environment,
        config,
    }
}

impl GlobalConfig {
    /// Loads the global config, returning defaults when the file is absent.
    pub fn load(home: &AndxHome) -> Result<Self> {
        Self::load_from(&home.global_config())
    }

    /// Loads from an explicit path (testable).
    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.is_file() {
            return Ok(Self::default());
        }

        let text = std::fs::read_to_string(path).map_err(|err| Error::io(path, err))?;
        let config: Self = toml::from_str(&text).map_err(|err| {
            Error::config(format!("{} is not a valid andx config", path.display()))
                .why(err.to_string().trim().to_string())
                .hint("see docs/zh/networking.md §7 for the schema")
                .caused_by(err)
        })?;

        config.validate()?;
        Ok(config)
    }

    /// Persists the configuration.
    pub fn save(&self, home: &AndxHome) -> Result<()> {
        let path = home.global_config();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| Error::io(parent, err))?;
        }
        let text = toml::to_string_pretty(self)
            .map_err(|err| Error::internal("failed to serialize config.toml").caused_by(err))?;
        std::fs::write(&path, text).map_err(|err| Error::io(&path, err))
    }

    /// Rejects semantically invalid settings.
    pub fn validate(&self) -> Result<()> {
        for (key, value) in [
            ("mirror.jdk", &self.mirror.jdk),
            ("mirror.gradle", &self.mirror.gradle),
            ("mirror.maven", &self.mirror.maven),
        ] {
            if let Some(url) = value
                && !url.starts_with("https://")
            {
                return Err(Error::config(format!("[mirror] {key} must use https"))
                    .why(format!("`{url}` does not start with https://"))
                    .hint(format!(
                        "set [mirror] {key} = \"https://mirror.example.com\""
                    )));
            }
        }

        if let Some(ca) = &self.proxy.ca_cert
            && !ca.is_file()
        {
            return Err(
                Error::config("the configured CA certificate does not exist")
                    .why(format!("{} is not a file", ca.display()))
                    .hint("set [proxy] ca_cert to a PEM file"),
            );
        }

        Ok(())
    }

    /// Effective proxy settings: `[proxy]` over the process environment.
    pub fn resolve_proxy(&self) -> ProxyConfig {
        self.proxy_report().config
    }

    /// Effective proxy settings, with where each value came from.
    pub fn proxy_report(&self) -> ProxyReport {
        proxy_report_from(&self.proxy, ProxyConfig::from_env())
    }

    /// Effective offline flag given the command-line value.
    pub fn resolve_offline(&self, cli_offline: bool) -> bool {
        cli_offline || self.offline
    }

    /// Configured Gradle user home override (`[gradle] user_home`).
    ///
    /// Only a fallback: the `GRADLE_USER_HOME` environment variable wins, so a
    /// shell's `./gradlew` and `andx build` always agree when it is set
    /// (`docs/cache.md` §7).
    pub fn gradle_user_home(&self) -> Option<&Path> {
        self.gradle.user_home.as_deref()
    }

    /// Maven mirror for a generated project: project value wins.
    pub fn maven_mirror(&self, project_mirror: Option<&str>) -> Option<String> {
        project_mirror
            .map(str::to_string)
            .or_else(|| self.mirror.maven.clone())
    }
}

/// Which toolchain a mirror applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirrorKind {
    Jdk,
    Gradle,
}

/// Produces mirror-rewritten URLs with an official fallback.
///
/// `networking.md` §7: replace the host/prefix, keep the path so the published
/// checksum still applies. With `strict_mirror = true` the official URL is never
/// tried, so a mirror outage fails loudly instead of silently drifting.
pub fn candidate_urls(mirror: Option<&str>, official: &str, strict: bool) -> Vec<String> {
    match mirror {
        Some(base) if !base.trim().is_empty() => {
            let rewritten = rewrite_host(official, base);
            if strict {
                vec![rewritten]
            } else {
                vec![rewritten, official.to_string()]
            }
        }
        _ => vec![official.to_string()],
    }
}

/// Replaces the scheme/host of `url` with `base`, preserving the path.
pub fn rewrite_host(url: &str, base: &str) -> String {
    let base = base.trim_end_matches('/');
    match url.split_once("://") {
        Some((_, rest)) => match rest.find('/') {
            Some(index) => format!("{base}{}", &rest[index..]),
            None => base.to_string(),
        },
        None => url.to_string(),
    }
}

impl GlobalConfig {
    /// Mirror base for a toolchain kind.
    pub fn mirror_for(&self, kind: MirrorKind) -> Option<&str> {
        match kind {
            MirrorKind::Jdk => self.mirror.jdk.as_deref(),
            MirrorKind::Gradle => self.mirror.gradle.as_deref(),
        }
    }

    /// Ordered candidate URLs for a toolchain artifact.
    pub fn urls_for(&self, kind: MirrorKind, official: &str) -> Vec<String> {
        candidate_urls(self.mirror_for(kind), official, self.mirror.strict_mirror)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_yields_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = GlobalConfig::load_from(&dir.path().join("config.toml")).expect("load");
        assert!(!config.offline);
        assert!(config.mirror.jdk.is_none());
        assert!(config.proxy.is_empty());
        assert!(!config.mirror.strict_mirror);
    }

    #[test]
    fn parses_a_full_config() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ca = dir.path().join("corp-ca.pem");
        std::fs::write(&ca, b"-----BEGIN CERTIFICATE-----").expect("ca");

        let text = format!(
            r#"
offline = true

[mirror]
jdk = "https://mirror.example.com/adoptium"
gradle = "https://mirror.example.com/gradle"
maven = "https://mirror.example.com/maven"
strict_mirror = true

[proxy]
http = "http://proxy.example.com:8080"
https = "http://proxy.example.com:8080"
socks5 = "socks5://127.0.0.1:1080"
no_proxy = "localhost,127.0.0.1"
ca_cert = "{}"

[gradle]
user_home = "/var/cache/gradle"
"#,
            ca.display()
        );

        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).expect("write");

        let config = GlobalConfig::load_from(&path).expect("parse");
        assert!(config.offline);
        assert!(config.mirror.strict_mirror);
        assert_eq!(
            config.mirror.jdk.as_deref(),
            Some("https://mirror.example.com/adoptium")
        );
        assert_eq!(
            config.proxy.http.as_deref(),
            Some("http://proxy.example.com:8080")
        );
        assert_eq!(config.proxy.ca_cert.as_deref(), Some(ca.as_path()));
        assert_eq!(
            config.gradle.user_home.as_deref(),
            Some(Path::new("/var/cache/gradle"))
        );
    }

    #[test]
    fn missing_ca_certificate_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[proxy]\nca_cert = \"/nonexistent/ca.pem\"\n").expect("write");

        let err = GlobalConfig::load_from(&path).unwrap_err();
        assert!(err.summary().contains("CA certificate"));
    }

    #[test]
    fn rejects_http_mirrors() {
        let config = GlobalConfig {
            mirror: MirrorSection {
                jdk: Some("http://mirror.example.com".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        let err = config.validate().unwrap_err();
        assert!(err.summary().contains("must use https"));
    }

    #[test]
    fn the_proxy_report_names_where_each_value_came_from() {
        let section = ProxySection {
            https: Some("http://cfg:8080".into()),
            ..ProxySection::default()
        };
        let env = ProxyConfig {
            http: Some("http://env:3128".into()),
            no_proxy: Some("localhost".into()),
            ..ProxyConfig::default()
        };
        let report = proxy_report_from(&section, env);

        assert_eq!(
            report.selected.as_ref().map(|(s, u, _)| (*s, u.as_str())),
            Some((ProxyScheme::Https, "http://cfg:8080"))
        );
        assert_eq!(
            report.selected.as_ref().map(|(_, _, o)| *o),
            Some(ProxyOrigin::Config)
        );
        // An unset field keeps the environment value, and says so.
        assert_eq!(
            report.no_proxy.as_ref().map(|(v, o)| (v.as_str(), *o)),
            Some(("localhost", ProxyOrigin::Environment))
        );
        assert_eq!(report.config.http.as_deref(), Some("http://env:3128"));
        assert!(report.from_environment);
        assert!(
            !report.config_only(),
            "the environment also supplies a proxy"
        );
    }

    #[test]
    fn a_config_only_proxy_is_flagged_because_children_miss_it() {
        let section = ProxySection {
            https: Some("http://cfg:8080".into()),
            ..ProxySection::default()
        };
        let report = proxy_report_from(&section, ProxyConfig::default());

        assert!(report.selected.is_some());
        assert!(!report.from_environment);
        assert!(
            report.config_only(),
            "Gradle and sdkmanager would not see a [proxy]-only setting"
        );
    }

    #[test]
    fn no_proxy_anywhere_means_direct() {
        let report = proxy_report_from(&ProxySection::default(), ProxyConfig::default());
        assert!(report.is_empty());
        assert_eq!(report.selected, None);
        assert!(!report.config_only());
    }

    #[test]
    fn proxy_section_overrides_environment() {
        let env = ProxyConfig {
            http: Some("http://env:3128".to_string()),
            https: Some("http://env:3128".to_string()),
            all: Some("socks5://env:1080".to_string()),
            no_proxy: Some("localhost".to_string()),
            ca_cert: None,
        };

        let section = ProxySection {
            http: Some("http://config:8080".to_string()),
            ..Default::default()
        };

        let merged = section.over(env);
        assert_eq!(merged.http.as_deref(), Some("http://config:8080"));
        assert_eq!(merged.https.as_deref(), Some("http://env:3128"));
        assert_eq!(merged.all.as_deref(), Some("socks5://env:1080"));
    }

    #[test]
    fn offline_cli_flag_wins() {
        let config = GlobalConfig::default();
        assert!(!config.resolve_offline(false));
        assert!(config.resolve_offline(true));

        let offline_config = GlobalConfig {
            offline: true,
            ..Default::default()
        };
        assert!(offline_config.resolve_offline(false));
    }

    #[test]
    fn project_mirror_beats_global() {
        let config = GlobalConfig {
            mirror: MirrorSection {
                maven: Some("https://global.example.com/maven".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            config.maven_mirror(Some("https://project.example.com/maven")),
            Some("https://project.example.com/maven".to_string())
        );
        assert_eq!(
            config.maven_mirror(None),
            Some("https://global.example.com/maven".to_string())
        );
    }

    #[test]
    fn candidate_urls_prefers_mirror_then_official() {
        let urls = candidate_urls(
            Some("https://mirror.example.com/adoptium"),
            "https://api.adoptium.net/v3/binary/latest/21",
            false,
        );
        assert_eq!(urls.len(), 2);
        assert!(urls[0].starts_with("https://mirror.example.com/adoptium/"));
        assert!(urls[1].starts_with("https://api.adoptium.net/"));
    }

    #[test]
    fn strict_mirror_removes_the_fallback() {
        let urls = candidate_urls(
            Some("https://mirror.example.com/gradle"),
            "https://services.gradle.org/distributions/gradle-9.9.3-bin.zip",
            true,
        );
        assert_eq!(urls.len(), 1);
        assert!(urls[0].starts_with("https://mirror.example.com"));
    }

    #[test]
    fn no_mirror_means_official_only() {
        let urls = candidate_urls(None, "https://example.com/a", false);
        assert_eq!(urls, vec!["https://example.com/a".to_string()]);
    }

    #[test]
    fn rewrite_host_keeps_the_path() {
        assert_eq!(
            rewrite_host(
                "https://api.adoptium.net/v3/binary/x",
                "https://m.example.com/adoptium"
            ),
            "https://m.example.com/adoptium/v3/binary/x"
        );
    }

    #[test]
    fn config_round_trips_through_toml() {
        let config = GlobalConfig {
            offline: true,
            mirror: MirrorSection {
                jdk: Some("https://m.example.com/jdk".to_string()),
                strict_mirror: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let text = toml::to_string_pretty(&config).expect("serialize");
        let reparsed: GlobalConfig = toml::from_str(&text).expect("parse");
        assert!(reparsed.offline);
        assert!(reparsed.mirror.strict_mirror);
        assert_eq!(
            reparsed.mirror.jdk.as_deref(),
            Some("https://m.example.com/jdk")
        );
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "typo = 1\n").expect("write");
        let err = GlobalConfig::load_from(&path).unwrap_err();
        assert_eq!(err.kind(), crate::error::ErrorKind::Config);
    }
}
