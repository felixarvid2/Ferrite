//! Remove secrets from text before it goes to the agent, and from there to a
//! language model. The rules are those of agent/src/ai_agent/redact.py in
//! felixarvid2/lfs, with [privacy] from /etc/ai/agent.toml, plus a few for
//! what is typed on a command line. Ported from felixarvid2/terminal.

use regex::Regex;

pub const REDACTED: &str = "[REDACTED]";

const KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "psk",
    "passphrase",
    "secret",
    "token",
    "api_key",
    "apikey",
    "api-key",
    "auth_key",
    "client_secret",
    "access_key",
    "private_key",
    "wep-key0",
    "wep-key1",
    "wep-key2",
    "wep-key3",
    "lösenord",
    "lösen",
    "pinkod",
];

#[derive(Debug, Clone)]
pub struct Redactor {
    /// Rule and replacement, in order.
    rules: Vec<(Regex, String)>,
    key_value: Vec<Regex>,
}

impl Redactor {
    /// Fails if one of the user's own patterns cannot be used: then nothing
    /// may be sent, rather than sent with a rule missing.
    pub fn new(extra_keys: &[String], extra_patterns: &[String]) -> Result<Self, String> {
        let re = |p: &str| Regex::new(p).map_err(|e| format!("built-in pattern: {e}"));
        let mut rules = vec![
            (
                re(
                    r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)",
                )?,
                "[REDACTED PRIVATE KEY]".to_string(),
            ),
            (
                re(r"(?i)\b(authorization\s*:\s*(?:bearer|basic|token)\s+)[^\s'\x22]+")?,
                format!("${{1}}{REDACTED}"),
            ),
            (
                re(r"(?i)([a-z][a-z0-9+.-]*://[^/\s:@]+:)[^@\s/]+@")?,
                format!("${{1}}{REDACTED}@"),
            ),
            (
                re(concat!(
                    r"\b(?:",
                    r"sk-ant-[A-Za-z0-9_\-]{10,}",  // Anthropic
                    r"|sk-[A-Za-z0-9_\-]{20,}",     // OpenAI-style
                    r"|gh[pousr]_[A-Za-z0-9]{20,}", // GitHub
                    r"|github_pat_[A-Za-z0-9_]{20,}",
                    r"|xox[abprs]-[A-Za-z0-9\-]{10,}", // Slack
                    r"|AKIA[0-9A-Z]{16}",              // AWS access key id
                    r"|eyJ[A-Za-z0-9_\-]{8,}\.eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}", // JWT
                    r")",
                ))?,
                REDACTED.to_string(),
            ),
            // Command lines: --password hunter2, curl -u user:hunter2
            (
                re(
                    r"(?i)(\s--?(?:password|passwd|passphrase|secret|token|api-?key|client-secret)\s+)(?:'[^'\n]*'|\x22[^\x22\n]*\x22|[^\s'\x22-][^\s]*)",
                )?,
                format!("${{1}}{REDACTED}"),
            ),
            (
                re(r"(\bcurl\b[^\n|;]*?\s(?:-u|--user)[\s=]*['\x22]?[^\s:'\x22]+:)[^\s'\x22]+")?,
                format!("${{1}}{REDACTED}"),
            ),
        ];
        for p in extra_patterns {
            let r = Regex::new(p).map_err(|_| p.clone())?;
            rules.push((r, REDACTED.to_string()));
        }

        let mut keys: Vec<String> = KEYS
            .iter()
            .copied()
            .chain(extra_keys.iter().map(String::as_str))
            .map(regex::escape)
            .collect();
        keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
        // key=value, key: value, JSON "key": "value". A plain space is not a
        // separator: "Failed password for user" must stay readable.
        let value = r#"("[^"\n]*"|'[^'\n]*'|[^\s,;}\]]+)"#;
        let key_value = vec![
            re(&format!(
                r#"(?i)(["']?\b(?:{})\b["']?\s*[=:]\s*){value}"#,
                keys.join("|")
            ))?,
            // Environment variables: GITHUB_TOKEN=…, PGPASSWORD=…
            re(&format!(
                r"(\b[A-Z0-9_]*(?:PASSWORD|PASSWD|PASSPHRASE|SECRET|TOKEN|API_?KEY|ACCESS_KEY|PRIVATE_KEY)=){value}"
            ))?,
        ];
        Ok(Self { rules, key_value })
    }

    pub fn redact(&self, text: &str) -> String {
        // The user's patterns come after the key=value rule in redact.py too,
        // but the order does not change what is removed.
        let mut text = text.to_string();
        for (re, with) in &self.rules {
            text = re.replace_all(&text, with.as_str()).into_owned();
        }
        for re in &self.key_value {
            text = re
                .replace_all(&text, |c: &regex::Captures| {
                    let group = |i| c.get(i).map_or("", |m| m.as_str());
                    let (whole, key, value) = (group(0), group(1), group(2));
                    if value
                        .trim_start_matches(['"', '\''])
                        .starts_with("[REDACTED")
                    {
                        return whole.to_string();
                    }
                    let quote = match value.chars().next() {
                        Some(q @ ('"' | '\'')) => q.to_string(),
                        _ => String::new(),
                    };
                    format!("{key}{quote}{REDACTED}{quote}")
                })
                .into_owned();
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(text: &str) -> String {
        Redactor::new(&[], &[]).unwrap().redact(text)
    }

    // The cases of agent/tests/test_redact.py.
    #[test]
    fn key_values() {
        assert_eq!(r("password=hunter2"), "password=[REDACTED]");
        assert_eq!(r("psk: 'abc def'"), "psk: '[REDACTED]'");
        assert_eq!(
            r(r#"{"api_key": "xyz", "user": "bob"}"#),
            r#"{"api_key": "[REDACTED]", "user": "bob"}"#
        );
        assert_eq!(
            r("WPA PSK=supersecret ssid=home"),
            "WPA PSK=[REDACTED] ssid=home"
        );
    }

    #[test]
    fn log_lines_stay_readable() {
        let line = "Failed password for invalid user bob from 10.0.0.5 port 4242 ssh2";
        assert_eq!(r(line), line);
        let line = "error: unexpected token `}` in src/main.rs:4";
        assert_eq!(r(line), line);
    }

    #[test]
    fn tokens_and_headers() {
        assert_eq!(
            r("key sk-ant-api03-abcdefghijklmnopqrstuvwxyz"),
            "key [REDACTED]"
        );
        assert!(!r("Authorization: Bearer abcdefghijklmnop").contains("abcdefghij"));
        assert_eq!(
            r("https://alice:s3cret@example.com/x"),
            "https://alice:[REDACTED]@example.com/x"
        );
        assert_eq!(r("AKIAABCDEFGHIJKLMNOP"), "[REDACTED]");
    }

    #[test]
    fn private_key_block() {
        let pem = "a\n-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\nBBBB\n-----END OPENSSH PRIVATE KEY-----\nb";
        assert_eq!(r(pem), "a\n[REDACTED PRIVATE KEY]\nb");
        // Output cut in the middle of a key.
        assert_eq!(
            r("-----BEGIN PRIVATE KEY-----\nAAAA"),
            "[REDACTED PRIVATE KEY]"
        );
    }

    #[test]
    fn extra_rules() {
        let custom = Redactor::new(&["pin".into()], &[r"\b\d{6}-\d{4}\b".into()]).unwrap();
        assert_eq!(custom.redact("pin=1234"), "pin=[REDACTED]");
        assert_eq!(
            custom.redact("personnummer 900101-1234"),
            "personnummer [REDACTED]"
        );
        assert_eq!(Redactor::new(&[], &["(".into()]).err().unwrap(), "(");
    }

    #[test]
    fn idempotent() {
        let once = r("password=hunter2 token: abc psk='x y'");
        assert_eq!(r(&once), once);
    }

    #[test]
    fn command_lines() {
        assert_eq!(
            r("export GITHUB_TOKEN=abc123"),
            "export GITHUB_TOKEN=[REDACTED]"
        );
        assert_eq!(r("PGPASSWORD='a b' psql"), "PGPASSWORD='[REDACTED]' psql");
        assert_eq!(
            r("mysql --password hunter2 db"),
            "mysql --password [REDACTED] db"
        );
        assert_eq!(r("tool --token \"a b\" -v"), "tool --token [REDACTED] -v");
        assert_eq!(
            r("curl -s -u bob:hunter2 https://x.se"),
            "curl -s -u bob:[REDACTED] https://x.se"
        );
        assert_eq!(
            r("curl -H 'Authorization: Bearer abc.def' https://x.se"),
            "curl -H 'Authorization: Bearer [REDACTED]' https://x.se"
        );
        assert_eq!(r("grep --token -v x"), "grep --token -v x");
    }

    #[test]
    fn swedish_keys() {
        assert_eq!(r("lösenord: hemligt"), "lösenord: [REDACTED]");
        assert_eq!(r("Lösen=abc123"), "Lösen=[REDACTED]");
        assert_eq!(r("PINKOD = 1234"), "PINKOD = [REDACTED]");
    }
}
