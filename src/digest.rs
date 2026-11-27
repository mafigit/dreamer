//! One LLM call per session turns a transcript into a digest: summary, category and learnings. Digests are cached in the state dir and outlive the transcripts they came from.

use crate::condense::condense;
use crate::config::{CATEGORIES, Config, LLM_CONCURRENCY, LLM_TIMEOUT_SECONDS, MAX_TRANSCRIPT_CHARS};
use crate::llm;
use crate::pool;
use crate::redact::Redactor;
use crate::sessions::{self, Meta, read_json, write_json};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::path::PathBuf;
use std::time::Duration;

/// Bump when the digest prompt changes in a way that should redo all digests.
pub const PROMPT_VERSION: &str = "3";
const PROMPT: &str = include_str!("../prompts/digest.md");
pub const KINDS: [&str; 6] = ["preference", "decision", "fact", "procedure", "gotcha", "open"];

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Learning {
    pub topic: String,
    pub kind: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Digest {
    pub title: String,
    pub summary: String,
    pub category: String,
    pub skip: bool,
    pub learnings: Vec<Learning>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Record {
    /// The session as last seen. `meta.project` is the project it had then.
    pub meta: Meta,
    /// The mark that covered the session when it was last seen, used once its folder
    /// is gone (e.g. a removed worktree). Absent in digests from before 0.4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<Remembered>,
    /// Hash of the prompt version and the condensed transcript the digest was made from.
    pub hash: String,
    /// PROMPT_VERSION the digest was made with; older ones are redone.
    #[serde(default)]
    pub prompt_version: String,
    pub digested_at: String,
    pub digest: Digest,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Remembered {
    pub local: crate::local::Local,
    /// Where the mark was: the `.dreamer.toml`, or the folder the config listed.
    pub file: String,
}

impl Remembered {
    pub fn of(m: &Meta) -> Option<Remembered> {
        m.local.as_ref().map(|l| Remembered { local: l.clone(), file: l.file.clone() })
    }

    pub fn local(&self) -> crate::local::Local {
        crate::local::Local { file: self.file.clone(), ..self.local.clone() }
    }
}

pub fn path(cfg: &Config, m: &Meta) -> PathBuf {
    cfg.state_dir().join("digests").join(&m.provider).join(format!("{}.json", m.id.replace('/', "__")))
}

pub fn read(cfg: &Config, m: &Meta) -> Option<Record> {
    read_json(&path(cfg, m))
}

/// Every digest on disk, also of transcripts that were deleted since.
pub fn all(cfg: &Config) -> Vec<Record> {
    let mut files = Vec::new();
    crate::sources::walk(&cfg.state_dir().join("digests"), &|n| n.ends_with(".json"), &mut files);
    let mut out: Vec<Record> = files.iter().filter_map(|f| read_json(f)).collect();
    let mut finder = crate::local::Finder::new(cfg);
    for r in &mut out {
        // Once the session's folder is gone, it keeps the file and project it had when last seen.
        if crate::local::folder_gone(&r.meta) {
            if let Some(f) = &r.folder {
                r.meta.local = Some(f.local());
            }
            continue;
        }
        // Otherwise both are looked up again, and remembered for the day the folder goes.
        let old = r.meta.project.clone();
        finder.apply(&mut r.meta);
        let seen = Remembered::of(&r.meta);
        if old != r.meta.project || seen != r.folder {
            r.folder = seen;
            if let Err(e) = write_json(&path(cfg, &r.meta), &*r) {
                eprintln!("could not update {}: {e:#}", path(cfg, &r.meta).display());
            }
        }
        // A new `project = ...` renames the topic of the session's learnings.
        if old != r.meta.project {
            for l in r.digest.learnings.iter_mut().filter(|l| l.topic.eq_ignore_ascii_case(&old)) {
                l.topic = r.meta.project.clone();
            }
        }
    }
    out.sort_by(|a, b| b.meta.ended_at.cmp(&a.meta.ended_at));
    out
}

pub fn prompt(project: &str, projects: &[String], transcript: &str) -> String {
    PROMPT
        .replace("{{projects}}", &if projects.is_empty() { "(none)".to_string() } else { projects.join(", ") })
        .replace("{{project}}", project)
        .replace("{{categories}}", &CATEGORIES.join(", "))
        .replace("{{transcript}}", transcript)
}

/// Make an LLM answer safe to use: known values only, no secrets, no learnings when skipped.
pub fn normalize(v: &Value, project: &str, redactor: &Redactor) -> Digest {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let cat = s("category").to_lowercase();
    let category = if CATEGORIES.contains(&cat.as_str()) { cat } else { "other".into() };
    let skip = v.get("skip").and_then(Value::as_bool).unwrap_or(false);
    let mut learnings = Vec::new();
    if !skip {
        for l in v.get("learnings").and_then(Value::as_array).into_iter().flatten() {
            let get = |k: &str| l.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
            let text = redactor.apply(&get("text"));
            if text.is_empty() {
                continue;
            }
            let kind = get("kind").to_lowercase();
            let kind = if KINDS.contains(&kind.as_str()) { kind } else { "fact".into() };
            let topic = get("topic");
            let topic =
                if topic.is_empty() || topic.eq_ignore_ascii_case(project) { project.to_string() } else { topic };
            learnings.push(Learning { topic, kind, text });
        }
    }
    Digest { title: redactor.apply(&s("title")), summary: redactor.apply(&s("summary")), category, skip, learnings }
}

#[derive(Default, Clone, Copy)]
pub struct Opts {
    pub dry_run: bool,
}

#[derive(Default, Debug)]
pub struct Stats {
    pub fresh: usize,
    pub running: usize,
    pub done: usize,
    pub failed: usize,
    pub pending: usize,
}

struct Job {
    meta: Meta,
    text: String,
    hash: String,
}

fn hash(text: &str) -> String {
    let h = Sha256::digest(format!("{PROMPT_VERSION}\n{text}").as_bytes());
    h.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

/// Bring the digests of `metas` up to date. Sessions written to within `settle_minutes` are
/// left for a later run, so a running conversation is not digested half way.
pub fn ensure(cfg: &Config, metas: &[Meta], projects: &[String], opts: Opts) -> Result<Stats> {
    let redactor = cfg.redactor()?;
    let titles = sessions::titles(cfg);
    let now_ms = chrono::Utc::now().timestamp_millis() as u64;
    let settle_ms = cfg.settle_minutes * 60_000;
    let mut stats = Stats::default();
    let mut jobs = Vec::new();
    for m in metas {
        let old = read(cfg, m);
        if old.as_ref().is_some_and(|r| r.meta.stat_key == m.stat_key && r.prompt_version == PROMPT_VERSION) {
            stats.fresh += 1;
            continue;
        }
        if now_ms.saturating_sub(m.mtime_ms) < settle_ms {
            stats.running += 1;
            continue;
        }
        let session = match sessions::load_meta(m, &titles) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("skip {}: {e:#}", m.file);
                continue;
            }
        };
        let text = redactor.apply(&condense(&session, MAX_TRANSCRIPT_CHARS));
        let h = hash(&text);
        if let Some(mut r) = old.filter(|r| r.hash == h) {
            r.meta = m.clone();
            r.folder = Remembered::of(m);
            write_json(&path(cfg, m), &r)?;
            stats.fresh += 1;
            continue;
        }
        jobs.push(Job { meta: m.clone(), text, hash: h });
    }
    stats.pending = jobs.len();
    if opts.dry_run || jobs.is_empty() {
        return Ok(stats);
    }
    eprintln!("digesting {} session(s) with {}", jobs.len(), cfg.llm.first().map(String::as_str).unwrap_or("?"));
    let cwd = cfg.state_dir().join("llm");
    let timeout = Duration::from_secs(LLM_TIMEOUT_SECONDS);
    let total = jobs.len();
    let counter = std::sync::atomic::AtomicUsize::new(0);
    let results = pool::run(jobs, LLM_CONCURRENCY, |job| -> Result<()> {
        let p = prompt(&job.meta.project, projects, &job.text);
        let mut answer = llm::run(&cfg.llm, &p, &cwd, timeout);
        let mut parsed = answer.as_ref().map_err(|e| anyhow::anyhow!("{e:#}")).and_then(|a| llm::extract_json(a));
        if parsed.is_err() {
            answer = llm::run(&cfg.llm, &p, &cwd, timeout);
            parsed = answer.as_ref().map_err(|e| anyhow::anyhow!("{e:#}")).and_then(|a| llm::extract_json(a));
        }
        let v = parsed.with_context(|| format!("digest of {}", job.meta.key))?;
        let digest = normalize(&v, &job.meta.project, &redactor);
        let n = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        eprintln!("  [{n}/{total}] {} {} — {}", job.meta.short_ref(), job.meta.project, digest.title);
        let rec = Record {
            meta: job.meta.clone(),
            folder: Remembered::of(&job.meta),
            hash: job.hash,
            prompt_version: PROMPT_VERSION.into(),
            digested_at: chrono::Utc::now().to_rfc3339(),
            digest,
        };
        write_json(&path(cfg, &job.meta), &rec)
    });
    for r in results {
        match r {
            Ok(()) => stats.done += 1,
            Err(e) => {
                stats.failed += 1;
                eprintln!("  failed: {e:#}");
            }
        }
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_answers() {
        let v = json!({
            "title": "t", "summary": "s", "scope": "Work", "category": "gardening", "skip": false,
            "learnings": [
                {"topic": "Acme-App", "kind": "Gotcha", "text": "Run tests in Docker."},
                {"topic": "user", "kind": "weird", "text": "Prefers Rust. token=abcdefghijk"},
                {"topic": "", "kind": "fact", "text": "  "}
            ]
        });
        let d = normalize(&v, "acme-app", &Redactor::default());
        assert_eq!(d.category, "other");
        assert_eq!(d.learnings.len(), 2);
        assert_eq!(d.learnings[0].topic, "acme-app");
        assert_eq!(d.learnings[0].kind, "gotcha");
        assert_eq!(d.learnings[1].kind, "fact");
        assert_eq!(d.learnings[1].text, "Prefers Rust. token=[REDACTED]");
    }

    #[test]
    fn skipped_sessions_have_no_learnings() {
        let v = json!({"skip": true, "learnings": [{"topic": "user", "kind": "fact", "text": "x"}]});
        assert!(normalize(&v, "p", &Redactor::default()).learnings.is_empty());
    }

    #[test]
    fn prompt_fills_placeholders() {
        let p = prompt("acme-app", &["notes".into()], "[user] hi");
        assert!(p.contains("project is \"acme-app\", other known projects are: notes."));
        assert!(p.contains("[user] hi"));
        assert!(!p.contains("{{"));
    }
}
