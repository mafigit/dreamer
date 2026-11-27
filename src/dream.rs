//! A dream: the digests of the sessions that folders assigned to it, consolidated into one Markdown file per topic,
//! plus AGENTS.md as the entry point. Incremental by default: only topics with new sessions are
//! rewritten, on top of their previous version.

use crate::config::{CATEGORIES, Config, LLM_CONCURRENCY, LLM_TIMEOUT_SECONDS};
use crate::digest::{self, Digest, PROMPT_VERSION, Record};
use crate::memory::{self, Activity, Bullet};
use crate::sessions::{self, Meta, read_json, write_json};
use crate::{llm, pool, redact, render, store};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

const PROMPT: &str = include_str!("../prompts/consolidate.md");
const CHUNK_CHARS: usize = 30_000;
const SESSIONS_CAP: usize = 300;

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Manifest {
    pub dream: String,
    pub generated_at: String,
    /// The digest prompt version the dream was built with; a newer one forces a full rebuild.
    pub prompt_version: String,
    pub sessions: BTreeMap<String, Entry>,
    pub topics: BTreeMap<String, TopicEntry>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Entry {
    pub short_ref: String,
    pub hash: String,
    pub date: String,
    pub provider: String,
    /// Source (account) name.
    #[serde(default)]
    pub source: String,
    pub project: String,
    pub category: String,
    pub title: String,
    pub summary: String,
    pub topics: Vec<String>,
    pub file: String,
    pub skip: bool,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct TopicEntry {
    pub kind: String,
    pub updated: String,
    pub sessions: usize,
    pub summary: String,
    /// Entries that moved to `<topic>.archive.md`.
    pub archived: usize,
}

#[derive(Default, Clone, Copy)]
pub struct Opts {
    pub full: bool,
    pub dry_run: bool,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: String,
    pub text: String,
    pub source: String,
    pub date: String,
}

/// Topic name to a file-safe slug.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let t = out.trim_matches(|c| c == '-' || c == '.').to_string();
    if t.is_empty() { "general".into() } else { t }
}

/// Does the dream `name` take this session? The session's `.dreamer.toml` must name the dream,
/// and the dream must not exclude the session's account.
pub fn takes(cfg: &Config, name: &str, m: &Meta) -> bool {
    m.dreams().iter().any(|d| d == name) && !cfg.dream(name).exclude_sources.iter().any(|s| s == m.source_name())
}

/// Every dream there is: named by a `.dreamer.toml` of a session or digest, by the config, or
/// already on disk (so a dream nothing points at any more gets emptied).
pub fn names(cfg: &Config, metas: &[Meta], records: &[Record]) -> Vec<String> {
    let mut all: BTreeSet<String> = cfg.dreams.keys().cloned().collect();
    all.extend(metas.iter().flat_map(|m| m.dreams()));
    all.extend(records.iter().flat_map(|r| r.meta.dreams()));
    if let Ok(rd) = std::fs::read_dir(cfg.dreams_dir()) {
        all.extend(
            rd.flatten()
                .filter(|e| e.path().join("manifest.json").is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned()),
        );
    }
    all.into_iter().collect()
}

pub fn topic_kind(topic: &str) -> &'static str {
    if topic == "user" {
        "user"
    } else if CATEGORIES.contains(&topic) {
        "category"
    } else {
        "project"
    }
}

/// The topic file a learning goes to: its topic, or the session's category instead of "general"
/// (sessions that belong to no project).
pub fn topic_of(topic: &str, d: &Digest) -> String {
    let t = slug(topic);
    if t != "general" {
        return t;
    }
    let c = slug(&d.category);
    if d.category.is_empty() || c == "general" { "other".into() } else { c }
}

/// Group the learnings of new sessions by topic, oldest first so newer ones come last.
pub fn group(records: &[&Record]) -> BTreeMap<String, Vec<Item>> {
    let mut groups: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    for r in records {
        for l in &r.digest.learnings {
            groups.entry(topic_of(&l.topic, &r.digest)).or_default().push(Item {
                kind: l.kind.clone(),
                text: l.text.clone(),
                source: format!("{} {}", r.meta.short_ref(), r.meta.date()),
                date: r.meta.date(),
            });
        }
    }
    for items in groups.values_mut() {
        items.sort_by(|a, b| a.date.cmp(&b.date));
    }
    groups
}

/// Split learnings into prompt-sized chunks.
pub fn chunks(items: &[Item]) -> Vec<String> {
    let mut out = vec![String::new()];
    for it in items {
        let line = format!("- [{}] {} [{}]\n", it.kind, it.text, it.source);
        if !out.last().unwrap().is_empty() && out.last().unwrap().len() + line.len() > CHUNK_CHARS {
            out.push(String::new());
        }
        out.last_mut().unwrap().push_str(&line);
    }
    out
}

/// Merge new learnings into a topic's knowledge. Returns the new knowledge and the entries that
/// no longer fit and go to the archive.
fn consolidate(
    cfg: &Config,
    topic: &str,
    current: String,
    items: &[Item],
    redactor: &redact::Redactor,
) -> Result<(String, Vec<Bullet>)> {
    let kind = topic_kind(topic);
    let limit = if kind == "user" { memory::USER_BULLETS } else { memory::TOPIC_BULLETS };
    let cmd = &cfg.llm;
    let cwd = cfg.state_dir().join("llm");
    let timeout = Duration::from_secs(LLM_TIMEOUT_SECONDS);
    let mut body = current;
    let mut moved = Vec::new();
    for chunk in chunks(items) {
        let prompt = PROMPT
            .replace("{{topic}}", topic)
            .replace("{{kind}}", kind)
            .replace("{{current}}", if body.is_empty() { "(empty: this is a new topic)" } else { &body })
            .replace("{{learnings}}", chunk.trim_end());
        let mut answer = llm::clean_markdown(&llm::run(cmd, &prompt, &cwd, timeout)?);
        if !answer.contains("## ") {
            answer = llm::clean_markdown(&llm::run(cmd, &prompt, &cwd, timeout)?);
        }
        if !answer.contains("## ") {
            bail!("topic {topic}: the answer has no sections");
        }
        body = redactor.apply(&answer);
        // Keep the file within its limit before the next chunk is merged into it.
        let (kept, overflow) = memory::split(memory::parse(&body), limit);
        if !overflow.is_empty() {
            body = memory::render(&kept);
            moved.extend(overflow);
        }
    }
    Ok((body, moved))
}

fn read_body(path: &Path) -> String {
    std::fs::read_to_string(path).map(|t| render::body_of(&t)).unwrap_or_default()
}

/// Build or update one dream. `listed` are the sessions on this machine (`sessions::list`).
pub fn dream(cfg: &Config, name: &str, listed: &[Meta], opts: Opts) -> Result<()> {
    if !crate::config::valid_name(name) {
        bail!("\"{name}\" is not a dream name (letters, digits, - and _)");
    }
    let now = chrono::Utc::now();
    let candidates: Vec<Meta> = listed.iter().filter(|m| takes(cfg, name, m)).cloned().collect();
    let projects = sessions::known_projects(listed);
    let st = digest::ensure(cfg, &candidates, &projects, digest::Opts { dry_run: opts.dry_run })?;
    if st.failed > 0 {
        eprintln!("{name}: {} digest(s) failed; those sessions wait for the next run", st.failed);
    }
    // Digests also cover sessions whose transcripts are gone.
    let records: Vec<Record> = digest::all(cfg).into_iter().filter(|r| takes(cfg, name, &r.meta)).collect();

    let out_dir = cfg.dreams_dir().join(name);
    let prev: Option<Manifest> = read_json(&out_dir.join("manifest.json"));
    // Rebuild from scratch when the dream lost a session or a project was renamed (a changed
    // .dreamer.toml, an excluded account), or the digest prompt changed. Otherwise only add.
    let stale = |p: &Manifest| {
        p.prompt_version != PROMPT_VERSION
            || p.sessions
                .iter()
                .any(|(key, e)| records.iter().find(|r| &r.meta.key == key).is_none_or(|r| r.meta.project != e.project))
    };
    let full = opts.full || prev.as_ref().is_none_or(stale);
    let prev = if full { Manifest::default() } else { prev.unwrap_or_default() };
    let new: Vec<&Record> =
        records.iter().filter(|r| prev.sessions.get(&r.meta.key).is_none_or(|e| e.hash != r.hash)).collect();
    let groups = group(&new);

    let topics = groups.iter().map(|(t, i)| format!("{t} ({})", i.len())).collect::<Vec<_>>().join(", ");
    eprintln!(
        "{name}: {} session(s), {} new{}, {} still running, {} to digest{}",
        records.len(),
        new.len(),
        if full { " (full rebuild)" } else { "" },
        st.running,
        if opts.dry_run { st.pending } else { 0 },
        if topics.is_empty() { String::new() } else { format!("\n  topics: {topics}") }
    );
    if !opts.dry_run && full && records.is_empty() && out_dir.exists() {
        // No folder points at this dream any more: empty it.
        std::fs::remove_dir_all(&out_dir)?;
        if let Some(tag) = store::commit(&cfg.dreams_dir(), name, &format!("dream({name}): no sessions left, emptied"))?
        {
            eprintln!("{name}: no sessions left, removed the dream ({tag})");
        }
        return Ok(());
    }
    if opts.dry_run || new.is_empty() {
        return Ok(());
    }

    let redactor = cfg.redactor()?;
    let topics_dir = out_dir.join("topics");
    let jobs: Vec<(String, Vec<Item>)> = groups.into_iter().collect();
    let results = pool::run(jobs, LLM_CONCURRENCY, |(topic, items)| {
        let current = if full { String::new() } else { read_body(&topics_dir.join(format!("{topic}.md"))) };
        eprintln!("  dreaming {topic} ({} learnings)", items.len());
        consolidate(cfg, &topic, current, &items, &redactor).map(|(body, moved)| (topic, body, moved))
    });
    let mut bodies = Vec::new();
    let mut errors = Vec::new();
    for r in results {
        match r {
            Ok(b) => bodies.push(b),
            Err(e) => errors.push(format!("{e:#}")),
        }
    }
    if !errors.is_empty() {
        bail!("{name}: nothing written, {} topic(s) failed:\n  {}", errors.len(), errors.join("\n  "));
    }

    store::ensure_repo(&cfg.dreams_dir())?;
    if full {
        let _ = std::fs::remove_dir_all(&topics_dir);
    }
    std::fs::create_dir_all(&topics_dir)?;
    let mut manifest = prev;
    manifest.dream = name.to_string();
    manifest.generated_at = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    manifest.prompt_version = PROMPT_VERSION.to_string();
    for r in &new {
        let mut topics: Vec<String> = r.digest.learnings.iter().map(|l| topic_of(&l.topic, &r.digest)).collect();
        topics.sort();
        topics.dedup();
        manifest.sessions.insert(
            r.meta.key.clone(),
            Entry {
                short_ref: r.meta.short_ref(),
                hash: r.hash.clone(),
                date: r.meta.date(),
                provider: r.meta.provider.clone(),
                source: r.meta.source_name().to_string(),
                project: r.meta.project.clone(),
                category: r.digest.category.clone(),
                title: if r.digest.title.is_empty() {
                    r.meta.title.clone().unwrap_or_default()
                } else {
                    r.digest.title.clone()
                },
                summary: r.digest.summary.clone(),
                topics,
                file: r.meta.file.clone(),
                skip: r.digest.skip,
            },
        );
    }
    let mut touched = Vec::new();
    let mut knowledge: BTreeMap<String, String> = BTreeMap::new();
    for (topic, body, moved) in bodies {
        let users: Vec<&Entry> = manifest.sessions.values().filter(|e| e.topics.contains(&topic)).collect();
        let updated = users.iter().map(|e| e.date.clone()).max().unwrap_or_default();
        // What no longer fits moves to the archive, word for word; what is back in the main
        // file leaves it.
        let archive_file = topics_dir.join(format!("{topic}.archive.md"));
        let existing = memory::parse(&read_body(&archive_file));
        let archive = memory::archive(&existing, &moved, &memory::parse(&body));
        if archive.count() > 0 {
            let text = memory::archive_body(&topic, &archive);
            std::fs::write(&archive_file, render::topic_file(&topic, "archive", &updated, users.len(), &text, ""))?;
        } else {
            let _ = std::fs::remove_file(&archive_file);
        }
        manifest.topics.insert(
            topic.clone(),
            TopicEntry {
                kind: topic_kind(&topic).into(),
                updated,
                sessions: users.len(),
                summary: render::summary_line(&body),
                archived: archive.count(),
            },
        );
        knowledge.insert(topic.clone(), body);
        touched.push(topic);
    }
    // Every topic file is written again: its recent activity depends on the newest session of
    // the whole dream, so it also fades for topics nothing happened in.
    let today = manifest.sessions.values().filter(|e| !e.skip).map(|e| e.date.clone()).max().unwrap_or_default();
    for (topic, entry) in &manifest.topics {
        let file = topics_dir.join(format!("{topic}.md"));
        let body = match knowledge.remove(topic) {
            Some(b) => b,
            None if file.is_file() => read_body(&file),
            None => continue,
        };
        let activity = if topic == "user" {
            String::new()
        } else {
            let sessions: Vec<Activity> = manifest
                .sessions
                .values()
                .filter(|e| !e.skip && (e.topics.contains(topic) || slug(&e.project) == *topic))
                .map(|e| Activity {
                    date: e.date.clone(),
                    title: e.title.clone(),
                    summary: e.summary.clone(),
                    short_ref: e.short_ref.clone(),
                })
                .collect();
            memory::activity(&sessions, &today)
        };
        let tail = memory::tail(topic, entry.archived, &activity);
        std::fs::write(&file, render::topic_file(topic, &entry.kind, &entry.updated, entry.sessions, &body, &tail))?;
    }
    let user_body = read_body(&topics_dir.join("user.md"));
    std::fs::write(out_dir.join("AGENTS.md"), render::agents_md(name, &manifest, Some(&user_body)))?;
    std::fs::write(out_dir.join("CLAUDE.md"), render::CLAUDE_MD)?;
    std::fs::write(out_dir.join("sessions.md"), render::sessions_md(name, &manifest, SESSIONS_CAP))?;
    write_json(&out_dir.join("manifest.json"), &manifest)?;

    let shown: Vec<&str> = touched.iter().take(6).map(String::as_str).collect();
    let more = if touched.len() > 6 { format!(", +{}", touched.len() - 6) } else { String::new() };
    let msg = format!(
        "dream({name}): {}{} session(s), topics {}{more}",
        if full { "full rebuild, " } else { "" },
        new.len(),
        if shown.is_empty() { "none".to_string() } else { shown.join(", ") }
    );
    match store::commit(&cfg.dreams_dir(), name, &msg)? {
        Some(tag) => eprintln!("{name}: wrote {} ({tag})", out_dir.join("AGENTS.md").display()),
        None => eprintln!("{name}: no changes"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::digest::{Digest, Learning};
    use crate::sessions::Meta;

    fn rec(id: &str, date: &str, topic: &str, text: &str) -> Record {
        Record {
            meta: Meta {
                provider: "claude".into(),
                id: id.into(),
                key: format!("claude:{id}"),
                ended_at: Some(format!("{date}T10:00:00Z")),
                ..Default::default()
            },
            folder: None,
            hash: "h".into(),
            prompt_version: String::new(),
            digested_at: String::new(),
            digest: Digest {
                learnings: vec![Learning { topic: topic.into(), kind: "fact".into(), text: text.into() }],
                ..Default::default()
            },
        }
    }

    #[test]
    fn groups_by_topic_slug_oldest_first() {
        let a = rec("bbbbbbbbbbbb", "2026-11-26", "WidgetKit", "new");
        let b = rec("aaaaaaaaaaaa", "2026-11-20", "widgetkit", "old");
        let g = group(&[&a, &b]);
        let items = &g["widgetkit"];
        assert_eq!(items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), vec!["old", "new"]);
        assert_eq!(items[1].source, "claude:bbbbbbbb 2026-11-26");
    }

    #[test]
    fn chunks_split_large_input() {
        let items: Vec<Item> = (0..400)
            .map(|i| Item {
                kind: "fact".into(),
                text: format!("{i} {}", "x".repeat(200)),
                source: "c:1 d".into(),
                date: "d".into(),
            })
            .collect();
        let c = chunks(&items);
        assert!(c.len() > 1);
        assert!(c.iter().all(|x| x.len() <= CHUNK_CHARS + 300));
        assert_eq!(c.iter().map(|x| x.lines().count()).sum::<usize>(), 400);
    }

    #[test]
    fn topics_leave_general_for_the_category() {
        let d = Digest { category: "health".into(), ..Default::default() };
        assert_eq!(topic_of("My-App", &d), "my-app");
        assert_eq!(topic_of("general", &d), "health");
        assert_eq!(topic_of("general", &Digest::default()), "other");
        assert_eq!(topic_of("user", &d), "user");
    }

    #[test]
    fn kinds_and_slugs() {
        assert_eq!(topic_kind("user"), "user");
        assert_eq!(topic_kind("health"), "category");
        assert_eq!(topic_kind("acme-app"), "project");
        assert_eq!(slug(" Web Shop / Checkout "), "web-shop-checkout");
        assert_eq!(slug("///"), "general");
    }

    #[test]
    fn a_dream_takes_what_folders_assign_minus_excluded_accounts() {
        use crate::local::{Dreams, Local};
        let mut cfg = Config::default();
        cfg.dreams.insert(
            "private".into(),
            crate::config::DreamCfg { exclude_sources: vec!["claude-work".into()], ..Default::default() },
        );
        let local = |d: Dreams, skip| Some(Local { dream: Some(d), skip, ..Default::default() });
        let mut m = Meta {
            provider: "claude".into(),
            local: local(Dreams::Many(vec!["work".into(), "private".into()]), false),
            ..Default::default()
        };
        assert!(takes(&cfg, "work", &m) && takes(&cfg, "private", &m) && !takes(&cfg, "other", &m));
        m.source = "claude-work".into();
        assert!(takes(&cfg, "work", &m) && !takes(&cfg, "private", &m));
        m.local = local(Dreams::One("work".into()), true);
        assert!(!takes(&cfg, "work", &m), "skip");
        m.local = Some(Local::default());
        assert!(takes(&cfg, "default", &m));
        m.local = None;
        assert!(!takes(&cfg, "default", &m), "no .dreamer.toml, never read");
    }
}
