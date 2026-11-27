//! The optional config file. dreamer works without one: accounts are found in the home directory.
//! A folder is marked for a dream by `dreams.<name>.folders` here or by a `.dreamer.toml` in it.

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
    /// Folders whose sessions go into this dream, with every folder below them. A `.dreamer.toml`
    /// in the same folder or a nearer one wins.
    pub folders: Vec<String>,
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

/// A folder as written in the config: `~` expanded, no trailing slash.
pub fn folder(f: &str) -> PathBuf {
    Path::new(&expand_home(f)).components().collect()
}

/// Changes to the config file. Comments, order and other keys stay as they are.
#[derive(Default, Debug)]
pub struct Edit {
    /// Folders to take out of every dream's `folders` first.
    pub remove: Vec<String>,
    /// Dream -> folders to add to its `folders`.
    pub add: BTreeMap<String, Vec<String>>,
    /// Dream -> its new `exclude_sources`.
    pub exclude: BTreeMap<String, Vec<String>>,
}

impl Edit {
    pub fn is_empty(&self) -> bool {
        self.remove.is_empty() && self.add.is_empty() && self.exclude.is_empty()
    }
}

fn dream_table<'a>(doc: &'a mut toml_edit::DocumentMut, name: &str) -> Result<&'a mut toml_edit::Table> {
    let dreams = doc.entry("dreams").or_insert_with(|| {
        let mut t = toml_edit::Table::new();
        t.set_implicit(true);
        toml_edit::Item::Table(t)
    });
    let dreams = dreams.as_table_mut().context("`dreams` in the config is not a table")?;
    dreams
        .entry(name)
        .or_insert(toml_edit::table())
        .as_table_mut()
        .with_context(|| format!("dreams.{name} is not a table"))
}

/// The config text with `e` applied.
pub fn edit(text: &str, e: &Edit) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = text.parse().context("parsing the config")?;
    let same = |a: &str, b: &str| folder(a) == folder(b);
    if let Some(dreams) = doc.get_mut("dreams").and_then(|d| d.as_table_like_mut()) {
        for (_, d) in dreams.iter_mut() {
            if let Some(list) = d.get_mut("folders").and_then(|f| f.as_array_mut()) {
                list.retain(|v| !v.as_str().is_some_and(|s| e.remove.iter().any(|r| same(s, r))));
            }
        }
    }
    for (dream, folders) in &e.add {
        let t = dream_table(&mut doc, dream)?;
        let list = t
            .entry("folders")
            .or_insert(toml_edit::value(toml_edit::Array::new()))
            .as_array_mut()
            .with_context(|| format!("dreams.{dream}.folders is not a list"))?;
        for f in folders {
            if !list.iter().any(|v| v.as_str().is_some_and(|s| same(s, f))) {
                list.push(f.as_str());
            }
        }
    }
    for (dream, sources) in &e.exclude {
        let t = dream_table(&mut doc, dream)?;
        t["exclude_sources"] = toml_edit::value(sources.iter().map(String::as_str).collect::<toml_edit::Array>());
    }
    let mut out = doc.to_string();
    if text.trim().is_empty() {
        out = format!(
            "# dreamer config. All keys and their defaults: config.example.toml in the dreamer repository.\n{out}"
        );
    }
    Ok(out)
}

/// Apply `e` to the config file at `path`, creating it when there is none.
pub fn write_edit(path: &Path, e: &Edit) -> Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let new = edit(&text, e).with_context(|| format!("editing {}", path.display()))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, new).with_context(|| format!("writing {}", path.display()))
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
            if let Some(f) = d.folders.iter().find(|f| !folder(f).is_absolute()) {
                bail!("dreams.{name}.folders: \"{f}\" is not an absolute path (or ~/...)");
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

    /// Each folder of `dreams.<name>.folders`, with the dreams that list it.
    pub fn folder_marks(&self) -> BTreeMap<PathBuf, Vec<String>> {
        let mut out: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
        for (name, d) in &self.dreams {
            for f in &d.folders {
                out.entry(folder(f)).or_default().push(name.clone());
            }
        }
        out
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

    #[test]
    fn edits_keep_the_rest_of_the_file() {
        let text =
            "# mine\nllm = [\"x\"]\n\n[dreams.work]\nremote = \"r\" # pushed\nfolders = [\"~/code\", \"/srv/old/\"]\n";
        let mut e = Edit { remove: vec!["/srv/old".into()], ..Default::default() };
        e.add.insert("work".into(), vec!["~/code".into(), "~/jobs".into()]);
        e.add.insert("home".into(), vec!["~".into()]);
        e.exclude.insert("home".into(), vec!["claude-work".into()]);
        let out = edit(text, &e).unwrap();
        assert!(out.starts_with("# mine\nllm = [\"x\"]\n\n[dreams.work]\nremote = \"r\" # pushed\n"), "{out}");
        assert!(out.contains("folders = [\"~/code\", \"~/jobs\"]"), "{out}");
        assert!(out.contains("[dreams.home]\nfolders = [\"~\"]\nexclude_sources = [\"claude-work\"]"), "{out}");
        assert!(!out.contains("[dreams]"), "{out}");
        let cfg: Config = toml::from_str(&out).unwrap();
        assert_eq!(cfg.dreams["work"].folders, ["~/code", "~/jobs"]);

        let fresh = edit("", &e).unwrap();
        assert!(fresh.starts_with("# dreamer config.") && toml::from_str::<Config>(&fresh).is_ok(), "{fresh}");
        // Moving a folder to another dream.
        let mut mv = Edit { remove: vec![format!("{}/code", home())], ..Default::default() };
        mv.add.insert("home".into(), vec!["~/code".into()]);
        let cfg: Config = toml::from_str(&edit(&out, &mv).unwrap()).unwrap();
        assert_eq!(
            (cfg.dreams["work"].folders.clone(), cfg.dreams["home"].folders.clone()),
            (vec!["~/jobs".to_string()], vec!["~".to_string(), "~/code".to_string()])
        );
    }

    #[test]
    fn folders_name_their_dreams() {
        let h = home_with(&[".claude/projects"]);
        let cfg: Config =
            toml::from_str("[dreams.a]\nfolders = [\"/x/\", \"/y\"]\n[dreams.b]\nfolders = [\"/x\"]\n").unwrap();
        let marks = cfg.prepare(h.path(), &[]).unwrap().folder_marks();
        assert_eq!(marks[Path::new("/x")], ["a", "b"]);
        assert_eq!(marks[Path::new("/y")], ["a"]);
        let relative: Config = toml::from_str("[dreams.a]\nfolders = [\"code\"]\n").unwrap();
        assert!(relative.prepare(h.path(), &[]).is_err());
    }
}
