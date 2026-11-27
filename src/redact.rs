//! Remove secrets and personal data before text goes to an LLM or into a dream.
//!
//! Built-in filters are named so each can be switched off (or, for the optional ones, on) in the
//! config. Most are regexes for token formats that vendors document; the formats follow the
//! default rules of gitleaks (MIT, <https://github.com/gitleaks/gitleaks>). Numbers that are easy
//! to confuse with other numbers (cards, IBANs) are confirmed by their checksum, like Presidio
//! does, and generic `key = value` matches skip values that are clearly not secrets.

use anyhow::{Result, bail};
use regex::{Captures, Regex, RegexBuilder};
use serde::Deserialize;

pub const MARK: &str = "[REDACTED]";

/// The `[redact]` table of the config.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct RedactCfg {
    /// Built-in filters to switch off: filter names, a group (`secrets`, `personal`) or `all`.
    pub off: Vec<String>,
    /// Optional built-in filters to switch on.
    pub on: Vec<String>,
    /// Your own regexes. The whole match is removed, or only the group named `s` if there is one.
    pub patterns: Vec<String>,
}

/// How much of a match is the secret: its length in bytes, or 0 when it is not one.
type Check = fn(&str) -> usize;

pub struct Filter {
    pub name: &'static str,
    pub group: &'static str,
    pub default_on: bool,
    pub about: &'static str,
    /// The match is removed, or only the group named `s` if the pattern has one.
    patterns: &'static [&'static str],
    check: Option<Check>,
}

const fn secret(name: &'static str, about: &'static str, patterns: &'static [&'static str]) -> Filter {
    Filter { name, group: "secrets", default_on: true, about, patterns, check: None }
}

pub const FILTERS: &[Filter] = &[
    secret(
        "private-key",
        "PEM private keys (SSH, TLS, PGP)",
        &[
            r"(?s)-----BEGIN[ A-Z0-9_-]{0,100}PRIVATE KEY(?: BLOCK)?-----(?:.*?-----END[ A-Z0-9_-]{0,100}PRIVATE KEY(?: BLOCK)?-----|[A-Za-z0-9+/=\s\\]{16,})",
        ],
    ),
    secret(
        "ai-key",
        "Anthropic, OpenAI, Hugging Face, Perplexity and other sk- keys",
        &[
            r"\bsk-ant-[A-Za-z0-9_-]{16,}",
            r"\bsk-(?:proj|svcacct|admin)-[A-Za-z0-9_-]{20,}",
            r"\bsk-[A-Za-z0-9]{20,}",
            r"\bhf_[A-Za-z0-9]{30,}",
            r"\bpplx-[A-Za-z0-9]{40,}",
        ],
    ),
    secret(
        "cloud-key",
        "AWS access key ids, Google API keys and OAuth secrets, Azure client secrets",
        &[
            r"\b(?:A3T[A-Z0-9]|AKIA|ASIA|ABIA|ACCA)[A-Z2-7]{16}\b",
            r"\bAIza[\w-]{35}",
            r"\bya29\.[\w-]{20,}",
            r"\bGOCSPX-[\w-]{28}",
            r#"(?:^|[\\'"`\s>=:(,])(?P<s>[A-Za-z0-9_~.]{3}\dQ~[A-Za-z0-9_~.-]{31,34})(?:$|[\\'"`\s<),])"#,
        ],
    ),
    secret(
        "git-token",
        "GitHub and GitLab tokens",
        &[
            r"\bgh[pousr]_[A-Za-z0-9]{36,}",
            r"\bgithub_pat_\w{22,}",
            r"\bgl(?:pat|rt|dt|ptt|soat|cbt|ft|imt|agent|oas|ffct)-[\w-]{20,}",
        ],
    ),
    secret(
        "chat-token",
        "Slack tokens and webhooks, Telegram bot tokens, Discord webhooks",
        &[
            r"\bxox[abposre]-[A-Za-z0-9-]{10,}",
            r"(?i)\bxapp-\d-[A-Z0-9]+-\d+-[a-z0-9]+",
            r"(?:https?://)?hooks\.slack\.com/(?:services|workflows|triggers)/[A-Za-z0-9+/]{20,}",
            r"\b\d{8,10}:AA[A-Za-z0-9_-]{33}\b",
            r"(?:https?://)?discord(?:app)?\.com/api/webhooks/\d+/[\w-]{20,}",
        ],
    ),
    secret(
        "payment-key",
        "Stripe keys and webhook secrets",
        &[r"\b(?:sk|rk)_(?:test|live|prod)_[A-Za-z0-9]{10,99}", r"\bwhsec_[A-Za-z0-9]{24,}"],
    ),
    secret(
        "package-token",
        "npm, PyPI and crates.io tokens",
        &[r"\bnpm_[A-Za-z0-9]{36}", r"\bpypi-AgEIcHlwaS5vcmc[\w-]{50,}", r"\bcio[A-Za-z0-9]{32}\b"],
    ),
    secret(
        "mail-key",
        "SendGrid, Twilio and Mailgun keys",
        &[r"\bSG\.[A-Za-z0-9=_.-]{66}", r"\bSK[0-9a-fA-F]{32}\b", r"\bkey-[a-f0-9]{32}\b"],
    ),
    secret(
        "infra-token",
        "DigitalOcean, Fly, Heroku, Vault, Terraform, Pulumi, Doppler, Databricks, PlanetScale, OpenShift, age, 1Password",
        &[
            r"\bdo[opr]_v1_[a-f0-9]{64}",
            r"\bfo1_[\w-]{43}",
            r"\bHRKU-[A-Za-z0-9_-]{30,}",
            r"\bhv[sb]\.[\w-]{24,}",
            r"\b[A-Za-z0-9]{14}\.atlasv1\.[A-Za-z0-9_=-]{60,70}",
            r"\bpul-[a-f0-9]{40}",
            r"\bdp\.(?:pt|st|ct|sa|scim|audit)\.[A-Za-z0-9]{40,44}",
            r"\bdapi[a-f0-9]{32}(?:-\d)?",
            r"\bpscale_(?:tkn|pw|oauth)_[\w=.-]{32,64}",
            r"\bsha256~[\w-]{43}",
            r"AGE-SECRET-KEY-1[QPZRY9X8GF2TVDW0S3JN54KHCE6MUA7L]{58}",
            r"\bops_eyJ[A-Za-z0-9+/]{60,}={0,3}",
        ],
    ),
    secret(
        "saas-token",
        "Linear, Notion, Postman, Shopify, Grafana, Sentry, Atlassian, Figma, Airtable, New Relic",
        &[
            r"\blin_api_[A-Za-z0-9]{40}",
            r"\bntn_[A-Za-z0-9]{40,}",
            r"\bPMAK-[A-Fa-f0-9]{24}-[A-Fa-f0-9]{34}",
            r"\bshp(?:at|ss|ca|pa)_[a-fA-F0-9]{32}",
            r"\bgl(?:sa|c)_[A-Za-z0-9+/_]{32,}={0,3}",
            r"\bsntry[us]_[A-Za-z0-9+/=_]{40,}",
            r"\bATATT3[A-Za-z0-9_=-]{60,}",
            r"\bfigd_[\w-]{40,}",
            r"\bpat[A-Za-z0-9]{14}\.[a-f0-9]{64}",
            r"\bNRAK-[A-Z0-9]{27}",
        ],
    ),
    secret("jwt", "JSON Web Tokens", &[r"\bey[A-Za-z0-9]{17,}\.ey[A-Za-z0-9/_-]{17,}\.(?:[A-Za-z0-9/_-]{10,}={0,2})?"]),
    Filter {
        name: "auth-header",
        group: "secrets",
        default_on: true,
        about: "Authorization: Bearer/Basic values and X-Api-Key style headers",
        patterns: &[
            r"(?i)\b(?:bearer|basic)\s+(?P<s>[A-Za-z0-9._~+/=-]{16,})",
            r#"(?i)\bx-(?:[a-z]+-)?(?:api-?)?(?:key|token)\b["']?\s*[:=]\s*["']?(?P<s>[\w=~@.+/-]{8,})"#,
        ],
        check: Some(looks_random),
    },
    secret(
        "url-password",
        "passwords in URLs (scheme://user:password@host) and in curl -u user:password",
        &[
            r"//[^/\s:@]+:(?P<s>[^/\s:@]{4,})@",
            r#"\bcurl\b[^\n]*?\s(?:-u|--user)[ =]["']?[^\s:"']+:(?P<s>[^\s"']{3,})"#,
        ],
    ),
    Filter {
        name: "assignment",
        group: "secrets",
        default_on: true,
        about: "values assigned to names like password, secret, token, api_key (password=..., \"token\": \"...\")",
        patterns: &[
            r#"(?i)\b[A-Za-z0-9_.-]{0,40}(?:password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|auth[_-]?key|private[_-]?key|credentials?)(?:[_-]?(?:key|token|secret|value|string|b64|base64))?\b["']?\s*(?::=|=>|[:=])\s*["']?(?P<s>[^\s"',;]{6,})"#,
        ],
        check: Some(plausible_secret),
    },
    Filter {
        name: "credit-card",
        group: "personal",
        default_on: true,
        about: "payment card numbers (Visa, Mastercard, Amex, Discover) that pass the Luhn check",
        patterns: &[r"\b(?:4\d{3}|5[1-5]\d{2}|2[2-7]\d{2}|3[47]\d{2}|6011|65\d{2})(?:[ -]?\d){11,12}\b"],
        check: Some(luhn),
    },
    Filter {
        name: "iban",
        group: "personal",
        default_on: true,
        about: "bank account numbers (IBAN) with a valid checksum",
        patterns: &[r"\b[A-Z]{2}\d{2}(?:[A-Z0-9]{11,30}|(?: [A-Z0-9]{4}){2,7}(?: [A-Z0-9]{1,3})?)\b"],
        check: Some(iban),
    },
    Filter {
        name: "email",
        group: "personal",
        default_on: false,
        about: "email addresses",
        patterns: &[r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b"],
        check: Some(email),
    },
    Filter {
        name: "phone",
        group: "personal",
        default_on: false,
        about: "phone numbers in international form (+49 ...)",
        patterns: &[r"\+[1-9]\d{0,2}(?:[ ./-]?\(?\d{1,5}\)?){2,6}"],
        check: Some(phone),
    },
    Filter {
        name: "ip-address",
        group: "personal",
        default_on: false,
        about: "IPv4 addresses (except 127.0.0.1 and 0.0.0.0)",
        patterns: &[r"\b(?:\d{1,3}\.){3}\d{1,3}\b"],
        check: Some(ipv4),
    },
];

/// A token rather than a word: has a digit, or mixes upper and lower case.
fn looks_random(s: &str) -> usize {
    let digit = s.chars().any(|c| c.is_ascii_digit());
    let mixed = s.chars().any(|c| c.is_ascii_uppercase()) && s.chars().any(|c| c.is_ascii_lowercase());
    if digit || mixed { s.len() } else { 0 }
}

/// A value after `password=` that could be a secret: not a placeholder, a type name, a variable
/// reference or a function call.
fn plausible_secret(s: &str) -> usize {
    const WORDS: [&str; 16] = [
        "true",
        "false",
        "null",
        "none",
        "nil",
        "undefined",
        "string",
        "number",
        "boolean",
        "required",
        "optional",
        "redacted",
        "[redacted]",
        "<redacted>",
        "changeme",
        "example",
    ];
    const REFS: [&str; 17] = [
        "$",
        "{",
        "<",
        "%",
        "process.env",
        "os.environ",
        "os.getenv",
        "env.",
        "env[",
        "self.",
        "this.",
        "secrets.",
        "vars.",
        "var.",
        "config.",
        "args.",
        "req.",
    ];
    let lower = s.to_lowercase();
    let first = s.chars().next().unwrap_or(' ');
    let reject = WORDS.contains(&lower.as_str())
        || REFS.iter().any(|r| lower.starts_with(r))
        || s.contains('(')
        || s.chars().all(|c| c == first);
    if reject { 0 } else { s.len() }
}

fn luhn(s: &str) -> usize {
    let digits: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| if i % 2 == 1 { if d * 2 > 9 { d * 2 - 9 } else { d * 2 } } else { *d })
        .sum();
    if matches!(digits.len(), 15 | 16) && sum % 10 == 0 { s.len() } else { 0 }
}

fn iban_ok(s: &str) -> bool {
    let compact: String = s.chars().filter(|c| *c != ' ').collect();
    if !(15..=34).contains(&compact.len()) {
        return false;
    }
    let (head, tail) = compact.split_at(4);
    let mut rem = 0u32;
    for c in tail.chars().chain(head.chars()) {
        let v = match c {
            '0'..='9' => c as u32 - '0' as u32,
            'A'..='Z' => c as u32 - 'A' as u32 + 10,
            _ => return false,
        };
        rem = if v > 9 { (rem * 100 + v) % 97 } else { (rem * 10 + v) % 97 };
    }
    rem == 1
}

/// The longest prefix of the match that is a valid IBAN: the pattern may have run into the
/// next upper-case word.
fn iban(s: &str) -> usize {
    let mut end = s.len();
    loop {
        if iban_ok(&s[..end]) {
            return end;
        }
        match s[..end].rfind(' ') {
            Some(i) => end = i,
            None => return 0,
        }
    }
}

fn email(s: &str) -> usize {
    let local = s.split('@').next().unwrap_or("").to_lowercase();
    if local == "git" || local.contains("noreply") { 0 } else { s.len() }
}

fn phone(s: &str) -> usize {
    let digits = s.chars().filter(char::is_ascii_digit).count();
    if (9..=15).contains(&digits) { s.trim_end_matches(['(', ' ', '.', '/', '-']).len() } else { 0 }
}

fn ipv4(s: &str) -> usize {
    let ok = s.split('.').all(|o| o.parse::<u16>().is_ok_and(|n| n <= 255));
    if ok && s != "127.0.0.1" && s != "0.0.0.0" { s.len() } else { 0 }
}

/// Which built-in filters are on with this config. Unknown names are errors.
pub fn enabled(cfg: &RedactCfg) -> Result<Vec<&'static Filter>> {
    let known = |n: &String| n == "all" || FILTERS.iter().any(|f| f.name == n || f.group == n);
    if let Some(bad) = cfg.off.iter().chain(cfg.on.iter()).find(|n| !known(n)) {
        let names: Vec<&str> = FILTERS.iter().map(|f| f.name).collect();
        bail!("redact: no filter named \"{bad}\" (filters: {}; groups: secrets, personal, all)", names.join(", "));
    }
    let hit = |list: &[String], f: &Filter| list.iter().any(|n| n == "all" || n == f.name || n == f.group);
    Ok(FILTERS.iter().filter(|f| (f.default_on || hit(&cfg.on, f)) && !hit(&cfg.off, f)).collect())
}

/// Token formats are ASCII, and ASCII-only `\w`, `\d` and `\b` compile many times faster than
/// their Unicode versions. Patterns that could then match half a character stay Unicode.
fn builtin(pattern: &str) -> Regex {
    RegexBuilder::new(pattern)
        .unicode(false)
        .build()
        .or_else(|_| Regex::new(pattern))
        .expect("built-in redaction pattern")
}

struct Rule {
    re: Regex,
    check: Option<Check>,
}

/// The compiled filters of one config.
pub struct Redactor {
    rules: Vec<Rule>,
}

impl std::fmt::Debug for Redactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Redactor({} patterns)", self.rules.len())
    }
}

impl Redactor {
    pub fn new(cfg: &RedactCfg) -> Result<Redactor> {
        let mut rules = Vec::new();
        for f in enabled(cfg)? {
            for p in f.patterns {
                rules.push(Rule { re: builtin(p), check: f.check });
            }
        }
        for p in &cfg.patterns {
            let re = Regex::new(p).map_err(|e| anyhow::anyhow!("redact pattern {p:?}: {e}"))?;
            rules.push(Rule { re, check: None });
        }
        Ok(Redactor { rules })
    }

    /// Replace every secret by `[REDACTED]`, keeping what is around it (`password=[REDACTED]`).
    pub fn apply(&self, text: &str) -> String {
        let mut out = text.to_string();
        for rule in &self.rules {
            let replaced = rule.re.replace_all(&out, |c: &Captures| {
                let whole = c.get(0).expect("group 0");
                let s = c.name("s").unwrap_or(whole);
                let n = rule.check.map_or(s.len(), |check| check(s.as_str()));
                if n == 0 {
                    return whole.as_str().to_string();
                }
                let at = s.start() - whole.start();
                format!("{}{MARK}{}", &whole.as_str()[..at], &whole.as_str()[at + n..])
            });
            out = replaced.into_owned();
        }
        out
    }
}

impl Default for Redactor {
    /// The filters that are on without a config.
    fn default() -> Self {
        Redactor::new(&RedactCfg::default()).expect("default filters")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test tokens are put together at run time so the source holds nothing that looks like a
    /// real credential to a secret scanner.
    fn t(parts: &[&str]) -> String {
        parts.concat()
    }

    fn cfg(off: &[&str], on: &[&str], patterns: &[&str]) -> RedactCfg {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect();
        RedactCfg { off: v(off), on: v(on), patterns: v(patterns) }
    }

    #[test]
    fn every_builtin_pattern_compiles_and_names_are_unique() {
        let all = Redactor::new(&cfg(&[], &["all"], &[])).unwrap();
        assert_eq!(all.rules.len(), FILTERS.iter().map(|f| f.patterns.len()).sum::<usize>());
        let mut names: Vec<&str> = FILTERS.iter().map(|f| f.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), FILTERS.len());
    }

    #[test]
    fn removes_vendor_tokens() {
        let r = Redactor::default();
        let a36 = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8";
        let hex64 = "0123456789abcdef".repeat(4);
        let tokens = [
            t(&["sk-", "ant-api03-", a36]),
            t(&["sk-", "proj-", a36]),
            t(&["sk-", a36]),
            t(&["hf", "_", a36]),
            t(&["AK", "IA", "ABCDEFGHIJKLMNOP"]),
            t(&["AI", "za", &a36[..35]]),
            t(&["gh", "p_", a36]),
            t(&["github", "_pat_", a36]),
            t(&["gl", "pat-", "abcdefghij0123456789"]),
            t(&["xo", "xb-", "1234567890-1234567890-", "abcdefghij"]),
            t(&["https://hooks.", "slack.com/services/", "T00000000/B00000000/abcdefghijklmnopqrstuvwx"]),
            t(&["123456789", ":AA", "abcdefghijklmnopqrstuvwxyz0123456"]),
            t(&["sk", "_live_", "abcdefghij0123456789"]),
            t(&["np", "m_", a36]),
            t(&["SG", ".", &"a".repeat(22), ".", &"b".repeat(43)]),
            t(&["do", "p_v1_", &hex64]),
            t(&["hv", "s.", a36]),
            t(&["lin", "_api_", &"a1".repeat(20)]),
            t(&["eyJhbGciOiJIUzI1NiIsInR5cCI6", ".", "eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFt", ".", "SflKxwRJSMeKKF2QT4fw"]),
        ];
        for tok in &tokens {
            assert_eq!(r.apply(&format!("use {tok} here")), "use [REDACTED] here", "{tok}");
        }
        let begin = |kind: &str| t(&["-----BEGIN ", kind, " PRIVATE", " KEY-----\n"]);
        let pem = t(&[&begin("OPENSSH"), "abc\n-----END OPENSSH PRIVATE", " KEY-----"]);
        assert_eq!(r.apply(&pem), "[REDACTED]");
        // A key that was cut off before its end line.
        let cut_off = t(&[&begin("RSA"), "MIIEpAIBAAKCAQEA7x9c\nq1w2e3r4"]);
        assert_eq!(r.apply(&cut_off), "[REDACTED]");
    }

    #[test]
    fn keeps_the_context_of_generic_secrets() {
        let r = Redactor::default();
        let header = t(&["-H 'X-Api", "-Key: abc123", "def456'"]);
        let curl = t(&["curl -u adm", "in:hunter22 https://x"]);
        let cases = [
            ("password: hunter2hunter2", "password: [REDACTED]"),
            ("{\"api_key\": \"abc123def456\"}", "{\"api_key\": \"[REDACTED]\"}"),
            ("export DB_PASSWORD='s3cr3t-pw'", "export DB_PASSWORD='[REDACTED]'"),
            ("client_secret_value = Zx9Yw8Vu7", "client_secret_value = [REDACTED]"),
            ("Authorization: Bearer abcdefghijklmnop1234", "Authorization: Bearer [REDACTED]"),
            (header.as_str(), "-H 'X-Api-Key: [REDACTED]'"),
            ("https://bob:s3cr3tpw@git.example.org/x", "https://bob:[REDACTED]@git.example.org/x"),
            (curl.as_str(), "curl -u admin:[REDACTED] https://x"),
        ];
        for (input, want) in cases {
            assert_eq!(r.apply(input), want, "{input}");
            assert_eq!(r.apply(want), want, "applying twice changes nothing: {want}");
        }
    }

    #[test]
    fn leaves_text_that_only_looks_like_a_secret() {
        let r = Redactor::default();
        for text in [
            "the token lives in deploy/.env",
            "password = os.environ[\"DB_PASSWORD\"]",
            "token: string",
            "api_key=${API_KEY}",
            "secret: <your-secret>",
            "token = get_token(user)",
            "password: ********",
            "max_tokens: 100000",
            "input_tokens=8455123",
            "uses bearer authentication and basic troubleshooting",
            "ssh://git@git.example.org:2222/me/x.git",
            "started at 1795266479722 and order 4111111111111112",
            "ip 192.168.1.20, mail bob@example.org, call +49 89 1234567",
        ] {
            assert_eq!(r.apply(text), text);
        }
    }

    #[test]
    fn cards_and_ibans_need_a_valid_checksum() {
        let r = Redactor::default();
        assert_eq!(r.apply("card 4111 1111 1111 1111 exp"), "card [REDACTED] exp");
        assert_eq!(r.apply("amex 378282246310005."), "amex [REDACTED].");
        assert_eq!(r.apply("card 4111 1111 1111 1112 exp"), "card 4111 1111 1111 1112 exp");
        assert_eq!(r.apply("IBAN DE89 3704 0044 0532 0130 00 AND more"), "IBAN [REDACTED] AND more");
        assert_eq!(r.apply("pay GB82WEST12345698765432 now"), "pay [REDACTED] now");
        assert_eq!(r.apply("IBAN DE89 3704 0044 0532 0130 01"), "IBAN DE89 3704 0044 0532 0130 01");
    }

    #[test]
    fn optional_filters_are_off_until_switched_on() {
        let text = "ip 192.168.1.20 v1.2.3.400, mail bob@example.org git@github.com, call +49 89 1234567 now";
        let on = Redactor::new(&cfg(&[], &["personal"], &[])).unwrap();
        assert_eq!(on.apply(text), "ip [REDACTED] v1.2.3.400, mail [REDACTED] git@github.com, call [REDACTED] now");
        let only_mail = Redactor::new(&cfg(&[], &["email"], &[])).unwrap();
        assert!(only_mail.apply(text).contains("192.168.1.20") && !only_mail.apply(text).contains("bob@"));
    }

    #[test]
    fn filters_can_be_switched_off() {
        let secret = "password: hunter2hunter2";
        let gh = t(&["gh", "p_", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8"]);
        let one_off = Redactor::new(&cfg(&["assignment"], &[], &[])).unwrap();
        assert_eq!(one_off.apply(secret), secret);
        assert_eq!(one_off.apply(&gh), MARK);
        let group_off = Redactor::new(&cfg(&["secrets"], &[], &[])).unwrap();
        assert_eq!(group_off.apply(&gh), gh);
        assert_eq!(group_off.apply("4111 1111 1111 1111"), MARK);
        let all_off = Redactor::new(&cfg(&["all"], &[], &["CUST-\\d+"])).unwrap();
        assert_eq!(
            all_off.apply(&format!("{gh} 4111 1111 1111 1111 CUST-4711")),
            format!("{gh} 4111 1111 1111 1111 {MARK}")
        );
        assert!(enabled(&cfg(&["all"], &[], &[])).unwrap().is_empty());
    }

    #[test]
    fn own_patterns_and_mistakes() {
        let r = Redactor::new(&cfg(&[], &[], &["Kunden-\\d+", "order (?P<s>\\d{6}) for"])).unwrap();
        assert_eq!(r.apply("see Kunden-4711, order 123456 for bob"), "see [REDACTED], order [REDACTED] for bob");
        assert!(Redactor::new(&cfg(&[], &[], &["("])).is_err());
        let err = Redactor::new(&cfg(&["jwtt"], &[], &[])).err().unwrap().to_string();
        assert!(err.contains("no filter named \"jwtt\"") && err.contains("jwt"), "{err}");
    }
}
