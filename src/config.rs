//! The optional config file. dreamer works without one: accounts are found in the home directory
//! and `.dreamer.toml` files say which dream a folder's sessions belong to.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Topic files for subjects that are not projects; the digest picks one per session.
pub const CATEGORIES: [&str; 9] =
    ["software", "infrastructure", "hardware", "household", "family", "health", "finance", "learning", "other"];
pub const LLM_CONCURRENCY: usize = 3;
pub const LLM_TIMEOUT_SECONDS: u64 = 600;
pub const MAX_TRANSCRIPT_CHARS: usize = 80_000;

#[derive(Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Any command that reads a prompt on stdin and prints the answer.
    pub llm: Vec<String>,
    /// What is removed before text goes to the LLM or into a dream: built-in filters, switched
    /// off or on by name, and your own patterns.
    pub redact: crate::redact::RedactCfg,
    /// Git repository with one folder per dream.
    pub dreams_dir: String,
    /// Digests and the transcript index.
    pub state_dir: String,
    /// Sessions written to within this many minutes are still running and wait for the next run.
    pub settle_minutes: u64,
    /// Extra accounts: name -> config dir. `~/.claude*` and `~/.codex*` are found without this.
    pub sources: BTreeMap<String, String>,
    /// Per-dream settings; a dream needs no entry to exist.
    pub dreams: BTreeMap<String, DreamCfg>,
    /// All accounts: discovered ones plus `sources`.
    #[serde(skip)]
    pub accounts: Vec<Source>,
    /// The compiled `redact` settings; building them is the slow part of starting up.
    #[serde(skip)]
    pub(crate) redactor: Option<std::sync::Arc<crate::redact::Redactor>>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct DreamCfg {
    /// Git remote that this dream is pushed to; the dream folder is the repository root.
    pub remote: Option<String>,
    /// Branch on the remote. Default: main.
    pub branch: Option<String>,
    /// Accounts whose sessions never go into this dream.
    pub exclude_sources: Vec<String>,
}

/// One account: a Claude Code config dir (CLAUDE_CONFIG_DIR) or a CODEX_HOME.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub name: String,
    /// "claude" or "codex".
    pub kind: String,
    /// The config dir, e.g. ~/.claude.
    pub dir: String,
    /// Where the transcripts are: <dir>/projects or <dir>/sessions.
    pub paths: Vec<String>,
    /// Codex only: session_index.jsonl with thread titles.
    pub index: Option<String>,
}

impl Source {
    /// The account in `dir`, if it holds transcripts: `projects/` means Claude Code, `sessions/` Codex.
    pub fn detect(name: &str, dir: &Path) -> Option<Source> {
        let d = dir.to_string_lossy().trim_end_matches('/').to_string();
        let (kind, sub, index) = if dir.join("projects").is_dir() {
            ("claude", "projects", None)
        } else if dir.join("sessions").is_dir() {
            ("codex", "sessions", Some(format!("{d}/session_index.jsonl")))
        } else {
            return None;
        };
        Some(Source { name: name.into(), kind: kind.into(), paths: vec![format!("{d}/{sub}")], index, dir: d })
    }
}

impl Default for Config {
    fn default() -> Self {
        let llm = [
            "claude",
            "-p",
            "--model",
            "claude-sonnet-5-5",
            "--tools",
            "",
            "--no-session-persistence",
            "--strict-mcp-config",
        ];
        Config {
            llm: llm.map(String::from).to_vec(),
            redact: Default::default(),
            dreams_dir: "~/dreams".into(),
            state_dir: "~/.local/state/dreamer".into(),
            settle_minutes: 30,
            sources: BTreeMap::new(),
            dreams: BTreeMap::new(),
            accounts: vec![],
            redactor: None,
        }
    }
}

pub fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/".into())
}

pub fn expand_home(p: &str) -> String {
    if p == "~" {
        home()
    } else if let Some(rest) = p.strip_prefix("~/") {
        format!("{}/{}", home().trim_end_matches('/'), rest)
    } else {
        p.to_string()
    }
}

pub fn default_path() -> PathBuf {
    match std::env::var("DREAMER_CONFIG") {
        Ok(p) => PathBuf::from(expand_home(&p)),
        Err(_) => PathBuf::from(expand_home("~/.config/dreamer/config.toml")),
    }
}

/// A dream name is a folder name and part of Git tags.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Accounts in `home`: every `.claude*` folder with `projects/` and `.codex*` folder with
/// `sessions/`, named after the folder without its dot (`.claude-work` is `claude-work`).
pub fn discover(home: &Path) -> Vec<Source> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(home) else { return out };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(bare) = name.strip_prefix('.') else { continue };
        let kind = if bare.starts_with("claude") {
            "claude"
        } else if bare.starts_with("codex") {
            "codex"
        } else {
            continue;
        };
        out.extend(Source::detect(bare, &e.path()).filter(|s| s.kind == kind));
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

impl Config {
    /// Defaults, overlaid with the file when it exists.
    pub fn load(path: &Path) -> Result<Config> {
        let cfg: Config = if path.exists() {
            let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
            toml::from_str(&text)
                .with_context(|| format!("parsing {} (all keys: config.example.toml)", path.display()))?
        } else {
            Config::default()
        };
        let env_dirs: Vec<String> =
            ["CLAUDE_CONFIG_DIR", "CODEX_HOME"].iter().filter_map(|v| std::env::var(v).ok()).collect();
        cfg.prepare(Path::new(&home()), &env_dirs)
    }

    /// Expand paths, find the accounts and check names.
    pub fn prepare(mut self, home: &Path, env_dirs: &[String]) -> Result<Config> {
        self.dreams_dir = expand_home(&self.dreams_dir);
        self.state_dir = expand_home(&self.state_dir);
        if self.llm.is_empty() {
            bail!("llm must name a command");
        }
        self.redactor = Some(std::sync::Arc::new(crate::redact::Redactor::new(&self.redact)?));
        let mut accounts = discover(home);
        for d in env_dirs {
            let dir = PathBuf::from(expand_home(d));
            if accounts.iter().any(|a| Path::new(&a.dir) == dir) {
                continue;
            }
            let name = dir.file_name().map(|n| n.to_string_lossy().trim_start_matches('.').to_string());
            accounts.extend(name.and_then(|n| Source::detect(&n, &dir)));
        }
        for (name, dir) in &self.sources {
            let dir = PathBuf::from(expand_home(dir));
            let Some(s) = Source::detect(name, &dir) else {
                bail!("sources.{name}: {} has neither projects/ nor sessions/", dir.display());
            };
            accounts.retain(|a| a.dir != s.dir && a.name != s.name);
            accounts.push(s);
        }
        accounts.sort_by(|a, b| a.name.cmp(&b.name));
        self.accounts = accounts;
        for (name, d) in &self.dreams {
            if !valid_name(name) {
                bail!("dreams.{name}: names may only use letters, digits, - and _");
            }
            for s in &d.exclude_sources {
                if self.source(s).is_none() {
                    let known: Vec<&str> = self.accounts.iter().map(|a| a.name.as_str()).collect();
                    bail!("dreams.{name}.exclude_sources: no account named \"{s}\" (found: {})", known.join(", "));
                }
            }
        }
        Ok(self)
    }

    /// The filters for this config, compiled once.
    pub fn redactor(&self) -> Result<std::sync::Arc<crate::redact::Redactor>> {
        match &self.redactor {
            Some(r) => Ok(r.clone()),
            None => Ok(std::sync::Arc::new(crate::redact::Redactor::new(&self.redact)?)),
        }
    }

    pub fn source(&self, name: &str) -> Option<&Source> {
        self.accounts.iter().find(|s| s.name == name)
    }

    /// The settings of a dream; defaults when the config does not mention it.
    pub fn dream(&self, name: &str) -> DreamCfg {
        self.dreams.get(name).cloned().unwrap_or_default()
    }

    pub fn state_dir(&self) -> PathBuf {
        PathBuf::from(&self.state_dir)
    }

    pub fn dreams_dir(&self) -> PathBuf {
        PathBuf::from(&self.dreams_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../config.example.toml");

    fn home_with(dirs: &[&str]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for d in dirs {
            std::fs::create_dir_all(tmp.path().join(d)).unwrap();
        }
        tmp
    }

    #[test]
    fn accounts_are_found_in_the_home_directory() {
        let h = home_with(&[
            ".claude/projects",
            ".claude-work/projects",
            ".codex/sessions",
            ".claude-old",
            ".cache/projects",
        ]);
        std::fs::write(h.path().join(".claude.json"), "{}").unwrap();
        let cfg = Config::default().prepare(h.path(), &[]).unwrap();
        let names: Vec<(&str, &str)> = cfg.accounts.iter().map(|s| (s.name.as_str(), s.kind.as_str())).collect();
        assert_eq!(names, [("claude", "claude"), ("claude-work", "claude"), ("codex", "codex")]);
        assert!(cfg.source("codex").unwrap().index.as_deref().unwrap().ends_with(".codex/session_index.jsonl"));
    }

    #[test]
    fn extra_sources_and_env_dirs_are_added() {
        let h = home_with(&[".claude/projects"]);
        let other = home_with(&["team/projects", "cx/sessions"]);
        let team = other.path().join("team").to_string_lossy().into_owned();
        let cx = other.path().join("cx").to_string_lossy().into_owned();
        let cfg: Config = toml::from_str(&format!("[sources]\nwork = \"{team}\"\n")).unwrap();
        let env = [cx, h.path().join(".claude").to_string_lossy().into_owned()];
        let cfg = cfg.prepare(h.path(), &env).unwrap();
        let names: Vec<&str> = cfg.accounts.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["claude", "cx", "work"]);
        let bad: Config = toml::from_str("[sources]\nx = \"/nonexistent\"\n").unwrap();
        assert!(bad.prepare(h.path(), &[]).is_err());
    }

    #[test]
    fn example_config_is_only_defaults_and_its_examples_parse() {
        let h = home_with(&[".claude/projects", ".claude-work/projects", "team/projects"]);
        let cfg = toml::from_str::<Config>(EXAMPLE).unwrap().prepare(h.path(), &[]).unwrap();
        let def = Config::default();
        assert_eq!((cfg.llm, cfg.settle_minutes), (def.llm, def.settle_minutes));
        assert!(cfg.redact.patterns.is_empty() && cfg.redact.off.is_empty() && cfg.redact.on.is_empty());
        assert!(cfg.sources.is_empty() && cfg.dreams.is_empty());

        // Examples are commented out as `#key = ...` (no space after the #).
        let on: String = EXAMPLE
            .lines()
            .map(|l| match l.strip_prefix('#') {
                Some(rest) if !rest.starts_with([' ', '#']) => rest,
                _ => l,
            })
            .collect::<Vec<_>>()
            .join("\n");
        // The example's second llm line would be a duplicate key.
        let on = on.replacen("llm = [\"codex\"", "#llm = [\"codex\"", 1);
        let on = on.replace("/opt/claude-team", &h.path().join("team").to_string_lossy());
        let cfg = toml::from_str::<Config>(&on).unwrap().prepare(h.path(), &[]).unwrap();
        assert_eq!((cfg.redact.off.len(), cfg.redact.on.len(), cfg.redact.patterns.len()), (1, 2, 1));
        assert!(cfg.dreams["work"].remote.is_some());
        assert_eq!(cfg.dreams["private"].exclude_sources, ["claude-work"]);
        assert!(cfg.source("claude-team").is_some());
    }

    #[test]
    fn mistakes_are_errors() {
        let h = home_with(&[".claude/projects"]);
        assert!(toml::from_str::<Config>("profiles = 1").is_err(), "unknown keys");
        let bad_name: Config = toml::from_str("[dreams.\"my dream\"]\n").unwrap();
        assert!(bad_name.prepare(h.path(), &[]).is_err());
        let bad_source: Config = toml::from_str("[dreams.work]\nexclude_sources = [\"nope\"]\n").unwrap();
        let err = bad_source.prepare(h.path(), &[]).unwrap_err().to_string();
        assert!(err.contains("found: claude"), "{err}");
        let bad_regex: Config = toml::from_str("[redact]\npatterns = [\"(\"]\n").unwrap();
        assert!(bad_regex.prepare(h.path(), &[]).is_err());
        let bad_filter: Config = toml::from_str("[redact]\noff = [\"nope\"]\n").unwrap();
        assert!(bad_filter.prepare(h.path(), &[]).is_err());
    }
}
