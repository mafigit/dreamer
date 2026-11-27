//! Find the transcripts of all providers. A metadata index in the state dir keeps unchanged files
//! from being parsed again.

use crate::config::{Config, home};
use crate::project::{extract_paths, focus};
use crate::sources::{Role, Session, SourceRef, claude, codex};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

const INDEX_VERSION: u32 = 3;

/// What dreamer knows about a session without reading its transcript again.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub key: String,
    pub provider: String,
    /// Name of the account. Older digests lack it; `provider` stands in.
    #[serde(default)]
    pub source: String,
    pub id: String,
    pub file: String,
    pub cwd: Option<String>,
    /// The subfolder of the cwd that the tools worked in most, if any.
    #[serde(default)]
    pub focus: Option<String>,
    pub title: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    /// Looked up on every run together with `local`.
    #[serde(default)]
    pub project: String,
    pub first_prompt: Option<String>,
    pub user_turns: usize,
    pub is_subagent: bool,
    /// size:mtime of the transcript when it was read.
    pub stat_key: String,
    pub mtime_ms: u64,
    /// The mark that applies (config folder or `.dreamer.toml`), looked up fresh on every run.
    #[serde(skip)]
    pub local: Option<crate::local::Local>,
}

impl Meta {
    /// Short reference used in dreams: provider plus the first 8 characters of the id.
    pub fn short_ref(&self) -> String {
        format!("{}:{}", self.provider, self.id.chars().take(8).collect::<String>())
    }

    /// The account name; digests from before accounts had names fall back to the provider.
    pub fn source_name(&self) -> &str {
        if self.source.is_empty() { &self.provider } else { &self.source }
    }

    /// Covered by a mark that does not say `skip`.
    pub fn is_read(&self) -> bool {
        self.local.as_ref().is_some_and(|l| !l.skip)
    }

    /// The dreams this session goes into.
    pub fn dreams(&self) -> Vec<String> {
        self.local.as_ref().filter(|l| !l.skip).map(|l| l.dreams()).unwrap_or_default()
    }

    pub fn date(&self) -> String {
        self.ended_at.as_deref().or(self.started_at.as_deref()).unwrap_or("").chars().take(10).collect()
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Index {
    version: u32,
    files: BTreeMap<String, Meta>,
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(value)? + "\n")?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

pub fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn read_lossy(file: &Path) -> Result<String> {
    let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    Ok(String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

fn stat(file: &Path) -> Option<(String, u64)> {
    let m = std::fs::metadata(file).ok()?;
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
    Some((format!("{}:{mtime}", m.len()), mtime))
}

/// Parse one transcript and derive its title.
pub fn load(provider: &str, file: &Path, titles: &HashMap<String, String>) -> Result<Session> {
    let text = read_lossy(file)?;
    let mut s = match provider {
        claude::PROVIDER => claude::parse(file, &text),
        codex::PROVIDER => codex::parse(file, &text, titles),
        other => anyhow::bail!("unknown provider {other}"),
    };
    if s.title.is_none() {
        s.title = s
            .turns
            .iter()
            .find(|t| t.role == Role::User)
            .map(|t| t.text.lines().next().unwrap_or("").chars().take(80).collect());
    }
    Ok(s)
}

fn meta_of(s: &Session, file: &Path, stat_key: String, mtime_ms: u64) -> Meta {
    let first = s.turns.iter().find(|t| t.role == Role::User);
    let paths: Vec<String> = s.tool_inputs.iter().flat_map(|i| extract_paths(i)).collect();
    Meta {
        key: format!("{}:{}", s.provider, s.id),
        provider: s.provider.clone(),
        source: String::new(),
        id: s.id.clone(),
        file: file.to_string_lossy().into_owned(),
        cwd: s.cwd.clone(),
        focus: s.cwd.as_deref().and_then(|c| focus(c, &paths)),
        title: s.title.clone(),
        started_at: s.started_at.clone(),
        ended_at: s.ended_at.clone(),
        project: String::new(),
        first_prompt: first.map(|t| t.text.chars().take(500).collect()),
        user_turns: s.turns.iter().filter(|t| t.role == Role::User).count(),
        is_subagent: s.is_subagent,
        stat_key,
        mtime_ms,
        local: None,
    }
}

/// Codex thread titles of every Codex account.
pub fn titles(cfg: &Config) -> HashMap<String, String> {
    let mut all = HashMap::new();
    for s in cfg.accounts.iter().filter(|s| s.kind == codex::PROVIDER) {
        all.extend(codex::read_titles(s.index.as_deref()));
    }
    all
}

/// Metadata of every session, newest first, each with its mark and project. Leaves
/// out dreamer's own LLM runs, sessions without a user turn and subagent sessions.
pub fn list(cfg: &Config) -> Result<Vec<Meta>> {
    let index_file = cfg.state_dir().join("index.json");
    let old: Index = read_json(&index_file).filter(|i: &Index| i.version == INDEX_VERSION).unwrap_or_default();
    let titles = titles(cfg);
    let mut refs: Vec<SourceRef> = Vec::new();
    for src in &cfg.accounts {
        match src.kind.as_str() {
            claude::PROVIDER => refs.extend(claude::discover(src)),
            codex::PROVIDER => refs.extend(codex::discover(src)),
            _ => {}
        }
    }
    let mut files = BTreeMap::new();
    let mut parsed = 0;
    for r in refs {
        let Some((stat_key, mtime)) = stat(&r.file) else { continue };
        let key = r.file.to_string_lossy().into_owned();
        if let Some(hit) = old.files.get(&key).filter(|m| m.stat_key == stat_key && m.source == r.source) {
            files.insert(key, hit.clone());
            continue;
        }
        match load(r.provider, &r.file, &titles) {
            Ok(s) => {
                let mut m = meta_of(&s, &r.file, stat_key, mtime);
                m.is_subagent |= r.is_subagent;
                m.source = r.source.clone();
                files.insert(key, m);
                parsed += 1;
            }
            Err(e) => eprintln!("skip {}: {e:#}", r.file.display()),
        }
    }
    write_json(&index_file, &Index { version: INDEX_VERSION, files: files.clone() })?;
    if parsed > 0 {
        eprintln!("indexed {parsed} new or changed transcript(s)");
    }
    let state = cfg.state_dir();
    let own = |m: &Meta| m.cwd.as_deref().is_some_and(|c| Path::new(c).starts_with(&state));
    let mut finder = crate::local::Finder::new(cfg);
    let mut out: Vec<Meta> = files.into_values().filter(|m| !own(m) && m.user_turns > 0 && !m.is_subagent).collect();
    for m in &mut out {
        finder.apply(m);
        // A session whose folder is gone keeps what its digest remembers.
        if crate::local::folder_gone(m) {
            if let Some(r) = crate::digest::read(cfg, m) {
                if let Some(f) = &r.folder {
                    m.local = Some(f.local());
                    m.project = r.meta.project.clone();
                }
            }
        }
    }
    out.sort_by(|a, b| b.ended_at.cmp(&a.ended_at));
    Ok(out)
}

/// The transcript of a listed session.
pub fn load_meta(m: &Meta, titles: &HashMap<String, String>) -> Result<Session> {
    let mut s = load(&m.provider, &PathBuf::from(&m.file), titles)?;
    s.project = m.project.clone();
    Ok(s)
}

/// Project names for the digest prompt, so learnings about another repository land in its topic.
pub fn known_projects(metas: &[Meta]) -> Vec<String> {
    let mut names: Vec<String> =
        metas.iter().filter(|m| m.is_read()).map(|m| m.project.clone()).filter(|p| p != "general").collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names.truncate(200);
    names
}

/// Who an account is signed in as.
#[derive(Clone, Debug, PartialEq)]
pub struct Login {
    pub email: String,
    pub org: Option<String>,
    /// Stable id of the login: the account's uuid, or the email when there is none.
    pub id: String,
}

/// The login behind an account, when its config dir says so: Claude Code keeps it in `.claude.json`
/// (`~/.claude.json` for the default `~/.claude`, `<dir>/.claude.json` for a CLAUDE_CONFIG_DIR).
/// Accounts that use an API key or another provider have none. Codex keeps only tokens, which
/// dreamer does not read.
pub fn account_login(src: &crate::config::Source) -> Option<Login> {
    if src.kind != claude::PROVIDER {
        return None;
    }
    let dir = Path::new(&src.dir);
    let default = Path::new(&home()).join(".claude");
    let file = if dir == default { Path::new(&home()).join(".claude.json") } else { dir.join(".claude.json") };
    let v: serde_json::Value = read_json(&file)?;
    let a = v.get("oauthAccount")?;
    let text = |k: &str| a.get(k).and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(String::from);
    let email = text("emailAddress")?.to_lowercase();
    Some(Login { id: text("accountUuid").unwrap_or_else(|| email.clone()), org: text("organizationName"), email })
}

pub fn account_label(src: &crate::config::Source) -> Option<String> {
    let l = account_login(src)?;
    Some(match l.org {
        Some(org) => format!("{} ({org})", l.email),
        None => l.email,
    })
}
