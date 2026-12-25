//! Whether the agent is there and how to reach it, from the same sources as the
//! user's other programs: /etc/ai/agent.toml ($AI_AGENT_CONFIG) and the
//! client secret.

use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use regex::Regex;

use super::redact::Redactor;
use crate::i18n::{tf, tr};

const DEFAULT_CONFIG: &str = "/etc/ai/agent.toml";
const CLIENT_SECRET: &str = "/etc/ai/client/goose-secret";
/// Exists while `ai-local on` is in force.
const LOCAL_FLAG: &str = "/run/ai-local/active";

const NEVER_READ: &[&str] = &[
    "/etc/shadow",
    "/etc/gshadow",
    "/etc/NetworkManager/system-connections",
    "/etc/ai/credentials",
    "/root",
    "/home/*/.ssh",
    "/home/*/.gnupg",
];

pub fn config_file() -> PathBuf {
    env::var_os("AI_AGENT_CONFIG")
        .filter(|p| !p.is_empty())
        .map_or_else(|| PathBuf::from(DEFAULT_CONFIG), PathBuf::from)
}

/// Is there an agent to offer? Never in the MCP edition.
pub fn installed() -> bool {
    !ferrite_mcp::edition::MCP_EDITION && config_file().is_file()
}

#[derive(Debug, Clone)]
pub struct Setup {
    /// ws://host:port/acp
    pub url: String,
    /// Who gets the questions; None: they are answered by this computer.
    pub provider: Option<String>,
    redact_keys: Vec<String>,
    redact_patterns: Vec<String>,
    never_read: Vec<Regex>,
}

impl Setup {
    pub fn load() -> Result<Self, String> {
        let path = config_file();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Self::parse(&text, Path::new(LOCAL_FLAG).exists())
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// `local`: `ai-local on` is in force.
    pub fn parse(text: &str, local: bool) -> Result<Self, String> {
        let config: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| e.message().to_string())?;
        let never_read = match list(&config, "never_read")? {
            Some(patterns) => patterns,
            None => NEVER_READ.iter().map(|p| p.to_string()).collect(),
        };
        let home = dirs::home_dir();
        Ok(Self {
            url: url(&config)?,
            provider: provider(&config, local)?,
            redact_keys: list(&config, "redact_keys")?.unwrap_or_default(),
            redact_patterns: list(&config, "redact_patterns")?.unwrap_or_default(),
            never_read: never_read
                .iter()
                .map(|p| path_rule(p, home.as_deref()))
                .collect::<Result<_, _>>()?,
        })
    }

    /// Is the agent on this computer?
    pub fn is_local(&self) -> bool {
        is_loopback(host_port(&self.url))
    }

    /// An error means that nothing may be sent.
    pub fn redactor(&self) -> Result<Redactor, String> {
        Redactor::new(&self.redact_keys, &self.redact_patterns).map_err(|p| {
            tf(
                "[privacy] redact_patterns has a rule that cannot be read: {p}",
                &[("p", &p)],
            )
        })
    }

    /// Is the file under [privacy] never_read?
    pub fn hides(&self, path: &Path) -> bool {
        let hidden = |p: &Path| {
            // Without doubled slashes and "." parts.
            let p: PathBuf = p.components().collect();
            let p = p.to_string_lossy();
            self.never_read.iter().any(|rule| rule.is_match(&p))
        };
        hidden(path) || fs::canonicalize(path).is_ok_and(|real| hidden(&real))
    }
}

fn section<'a>(config: &'a toml::Table, name: &str) -> Result<Option<&'a toml::Table>, String> {
    config
        .get(name)
        .map(|v| {
            v.as_table()
                .ok_or_else(|| tf("[{name}] must be a table", &[("name", &name)]))
        })
        .transpose()
}

fn string<'a>(table: Option<&'a toml::Table>, name: &str, key: &str) -> Result<&'a str, String> {
    match table.and_then(|t| t.get(key)) {
        None => Ok(""),
        Some(v) => v.as_str().ok_or_else(|| {
            tf(
                "[{name}] {key} must be a string",
                &[("name", &name), ("key", &key)],
            )
        }),
    }
}

fn list(config: &toml::Table, key: &str) -> Result<Option<Vec<String>>, String> {
    let Some(value) = section(config, "privacy")?.and_then(|p| p.get(key)) else {
        return Ok(None);
    };
    value
        .as_array()
        .and_then(|a| a.iter().map(|s| s.as_str().map(str::to_string)).collect())
        .map(Some)
        .ok_or_else(|| {
            tf(
                "[privacy] {key} must be a list of strings",
                &[("key", &key)],
            )
        })
}

fn url(config: &toml::Table) -> Result<String, String> {
    let goose = section(config, "goose")?;
    let host = match string(goose, "goose", "host")? {
        "" => "127.0.0.1",
        host => host,
    };
    if host.contains(|c: char| c.is_whitespace() || c.is_control() || "/\\@?#".contains(c)) {
        return Err(tr("[goose] host must be a host name or an IP address").into());
    }
    let port = match goose.and_then(|g| g.get("port")) {
        None => 3284,
        Some(v) => v
            .as_integer()
            .filter(|p| (1..=65535).contains(p))
            .ok_or_else(|| tr("[goose] port must be a number 1-65535"))?,
    };
    // An IPv6 address goes in brackets in a URL.
    Ok(if host.contains(':') && !host.starts_with('[') {
        format!("ws://[{host}]:{port}/acp")
    } else {
        format!("ws://{host}:{port}/acp")
    })
}

fn provider(config: &toml::Table, local: bool) -> Result<Option<String>, String> {
    let table = section(config, "provider")?;
    // The agent's own default.
    let kind = match string(table, "provider", "type")? {
        "" => "anthropic",
        kind => kind,
    };
    let base_url = string(table, "provider", "base_url")?;
    if local {
        return Ok(None);
    }
    if base_url.is_empty() {
        return Ok(match kind {
            "local" => None,
            "anthropic" => Some("Anthropic".into()),
            other => Some(other.into()),
        });
    }
    let host = host_port(base_url);
    Ok(match host {
        "" => Some(kind.into()),
        h if is_loopback(h) => None,
        h => Some(h.into()),
    })
}

/// host[:port] of a URL, without any user name and password.
fn host_port(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    // A backslash ends the host too, as browsers and goose read URLs.
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or("");
    authority.rsplit_once('@').map_or(authority, |(_, h)| h)
}

fn is_loopback(host_port: &str) -> bool {
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|name| {
        host_port
            .strip_prefix(name)
            .is_some_and(|rest| match rest.strip_prefix(':') {
                Some(port) => port.chars().all(|c| c.is_ascii_digit()),
                None => rest.is_empty(),
            })
    })
}

/// A never_read pattern as a regex: `*` is any text, `/` included, `?` one
/// character, and everything below a match is matched too. A `[...]` class
/// matches any one character, which can only hide more.
fn path_rule(pattern: &str, home: Option<&Path>) -> Result<Regex, String> {
    let unusable = || {
        tf(
            "[privacy] never_read has a path that cannot be used: {pattern}",
            &[("pattern", &pattern)],
        )
    };
    let full = match pattern.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            let home = home.and_then(Path::to_str).ok_or_else(unusable)?;
            format!("{}{rest}", home.trim_end_matches('/'))
        }
        _ => pattern.to_string(),
    };
    if !full.starts_with('/') {
        return Err(unusable());
    }
    let mut rule = String::from("(?s)^");
    let mut chars = full.trim_end_matches('/').chars();
    while let Some(c) = chars.next() {
        match c {
            '*' => rule.push_str(".*"),
            '?' => rule.push('.'),
            '[' if chars.as_str().contains(']') => {
                chars.by_ref().find(|&c| c == ']');
                rule.push('.');
            }
            c => rule.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
        }
    }
    rule.push_str("(?:/.*)?$");
    Regex::new(&rule).map_err(|_| unusable())
}

/// The secret goose asks for: $AI_ACP_SECRET or the file readable by ai-users.
pub fn secret() -> Result<String, String> {
    if let Ok(s) = env::var("AI_ACP_SECRET") {
        if !s.trim().is_empty() {
            return Ok(s.trim().to_string());
        }
    }
    let text = fs::read_to_string(CLIENT_SECRET).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => {
            tr("You are not in the group ai-users. Run: sudo usermod -aG \
             ai-users $USER, then log out and in again.")
            .to_string()
        }
        ErrorKind::NotFound => tf(
            "The agent is not installed: {file} is missing. Run system/install-agent.sh \
             as root.",
            &[("file", &CLIENT_SECRET)],
        ),
        _ => format!("{CLIENT_SECRET}: {e}"),
    })?;
    match text.trim() {
        "" => Err(tf(
            "{file} is empty. Run system/install-agent.sh again as root.",
            &[("file", &CLIENT_SECRET)],
        )),
        s => Ok(s.to_string()),
    }
}

/// The user's locale without encoding and modifier, e.g. sv_SE.
pub fn locale() -> Option<String> {
    locale_from(|name| env::var(name).ok())
}

fn locale_from(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    let value = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| var(name).filter(|v| !v.is_empty()))?;
    let name = value.split(['.', '@']).next().unwrap_or("");
    (!matches!(name, "" | "C" | "POSIX")).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Setup {
        Setup::parse(text, false).unwrap()
    }

    #[test]
    fn address() {
        assert_eq!(parse("").url, "ws://127.0.0.1:3284/acp");
        assert_eq!(
            parse("[goose]\nmode = \"approve\"\nhost = \"::1\"\nport = 3299\n").url,
            "ws://[::1]:3299/acp"
        );
        for bad in [
            "port = \"x\"",
            "port = 0",
            "port = 70000",
            "host = 1",
            "host = \"a/b\"",
        ] {
            assert!(
                Setup::parse(&format!("[goose]\n{bad}\n"), false).is_err(),
                "{bad}"
            );
        }
        assert!(Setup::parse("goose = 1", false).is_err());
        assert!(Setup::parse("[", false).is_err());
    }

    #[test]
    fn provider_hosts() {
        let of = |kind: &str, base: &str| {
            parse(&format!(
                "[provider]\ntype = \"{kind}\"\nbase_url = '{base}'\n"
            ))
            .provider
        };
        assert_eq!(parse("").provider.as_deref(), Some("Anthropic"));
        assert_eq!(of("anthropic", "").as_deref(), Some("Anthropic"));
        assert_eq!(of("local", ""), None);
        for base in [
            "http://127.0.0.1:8080",
            "http://localhost",
            "http://[::1]:80/v1",
            "http://u:p@localhost:1",
        ] {
            assert_eq!(of("openai-compatible", base), None, "{base}");
            assert_eq!(of("local", base), None, "{base}");
        }
        for (base, host) in [
            ("http://localhost.example.com/v1", "localhost.example.com"),
            ("http://localhost@evil.example", "evil.example"),
            ("http://evil.example\\@localhost", "evil.example"),
            ("http://evil.example?@localhost", "evil.example"),
            (
                "https://key:s3cret@api.example.com:8443/x",
                "api.example.com:8443",
            ),
            ("http://127.0.0.1.example.com", "127.0.0.1.example.com"),
        ] {
            assert_eq!(
                of("openai-compatible", base).as_deref(),
                Some(host),
                "{base}"
            );
            assert_eq!(of("local", base).as_deref(), Some(host), "{base}");
        }
        assert_eq!(
            of("openai-compatible", "").as_deref(),
            Some("openai-compatible")
        );
        assert!(Setup::parse("[provider]\ntype = \"anthropic\"\n", true)
            .unwrap()
            .provider
            .is_none());
        assert!(Setup::parse("[provider]\ntype = 3\n", false).is_err());
        assert!(Setup::parse("[provider]\nbase_url = 3\n", false).is_err());
    }

    #[test]
    fn privacy_rules() {
        // The rule that system/ai/agent.toml ships with.
        let s = parse("[privacy]\nredact_patterns = ['\\b(19|20)?\\d{6}[-+]\\d{4}\\b']\n");
        assert_eq!(
            s.redactor().unwrap().redact("pnr 19900101-1234."),
            "pnr [REDACTED]."
        );
        // Python's lookbehind does not exist here: refuse, do not skip.
        assert!(parse("[privacy]\nredact_patterns = ['(?<=x)y']\n")
            .redactor()
            .is_err());
        for bad in [
            "redact_keys = 'x'",
            "redact_patterns = [1]",
            "never_read = {}",
            "never_read = ['secrets']",
            "never_read = ['~bob/x']",
        ] {
            assert!(
                Setup::parse(&format!("[privacy]\n{bad}\n"), false).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn never_read() {
        let s = parse("");
        for hidden in [
            "/etc/shadow",
            "/etc//shadow",
            "/root/x/y",
            "/home/bob/.ssh",
            "/home/bob/.ssh/id_ed25519",
            "/etc/NetworkManager/system-connections/home.nmconnection",
        ] {
            assert!(s.hides(Path::new(hidden)), "{hidden}");
        }
        for open in [
            "/etc/shadow.bak",
            "/rootfs/x",
            "/home/bob/notes",
            "/home/bob/.sshx",
        ] {
            assert!(!s.hides(Path::new(open)), "{open}");
        }
        let s = parse("[privacy]\nnever_read = ['~/private', '/srv/k?y/', '/a/*.pem']\n");
        let home = dirs::home_dir().unwrap();
        assert!(s.hides(&home.join("private/a.txt")));
        assert!(s.hides(Path::new("/srv/key/x")));
        assert!(s.hides(Path::new("/a/b/c.pem")));
        assert!(!s.hides(Path::new("/srv/keey")));
        assert!(!s.hides(Path::new("/etc/shadow")));
    }

    #[test]
    fn never_read_follows_links() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        fs::create_dir(real.join("secret")).unwrap();
        fs::write(real.join("secret/key"), "x").unwrap();
        std::os::unix::fs::symlink(real.join("secret/key"), real.join("link")).unwrap();
        let s = parse(&format!(
            "[privacy]\nnever_read = ['{}/secret']\n",
            real.display()
        ));
        assert!(s.hides(&real.join("link")));
    }

    #[test]
    fn locales() {
        let of = |vars: &[(&str, &str)]| {
            locale_from(|n| {
                vars.iter()
                    .find(|(k, _)| *k == n)
                    .map(|(_, v)| v.to_string())
            })
        };
        assert_eq!(of(&[("LANG", "sv_SE.UTF-8")]).as_deref(), Some("sv_SE"));
        assert_eq!(
            of(&[
                ("LC_ALL", ""),
                ("LC_MESSAGES", "de_DE@euro"),
                ("LANG", "sv_SE")
            ])
            .as_deref(),
            Some("de_DE")
        );
        assert_eq!(of(&[("LC_ALL", "C.UTF-8"), ("LANG", "sv_SE")]), None);
        assert_eq!(of(&[("LANG", "POSIX")]), None);
        assert_eq!(of(&[]), None);
    }
}
