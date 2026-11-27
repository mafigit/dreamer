//! Claude Code: ~/.claude/projects/<encoded-cwd>/<session>.jsonl,
//! subagents in <session>/subagents/*.jsonl.

use super::{Role, Session, SourceRef, walk};
use crate::config::Source;
use regex::Regex;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub const PROVIDER: &str = "claude";

fn in_subagents(p: &Path) -> bool {
    p.components().any(|c| c.as_os_str() == "subagents")
}

pub fn discover(src: &Source) -> Vec<SourceRef> {
    let mut files = Vec::new();
    for root in &src.paths {
        walk(Path::new(root), &|n| n.ends_with(".jsonl"), &mut files);
    }
    files
        .into_iter()
        .map(|file| SourceRef { provider: PROVIDER, source: src.name.clone(), is_subagent: in_subagents(&file), file })
        .collect()
}

static REMINDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<system-reminder>.*?</system-reminder>").unwrap());
static NOTIFY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<task-notification>.*?</task-notification>").unwrap());
static CMD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<command-name>(.*?)</command-name>").unwrap());
static ARGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<command-args>(.*?)</command-args>").unwrap());
static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(<(local-command|command-message|bash-|user-memory-input)|Caveat:|\[Image|Tool loaded\.|This session is being continued|\[Request interrupted)").unwrap()
});

/// A user text block without harness noise; "" when nothing the user wrote is left.
pub fn clean_user_text(text: &str) -> String {
    let t = REMINDER.replace_all(text, "");
    let t = NOTIFY.replace_all(&t, "");
    let t = t.trim();
    if t.is_empty() {
        return String::new();
    }
    if let Some(c) = CMD.captures(t) {
        let args = ARGS.captures(t).map(|a| a[1].trim().to_string()).unwrap_or_default();
        return format!("{} {}", c[1].trim(), args).trim().to_string();
    }
    if NOISE.is_match(t) {
        return String::new();
    }
    t.to_string()
}

fn tool_summary(name: &str, input: &Value) -> String {
    let what = ["description", "command", "file_path", "path", "pattern", "url", "query", "prompt"]
        .iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str));
    match what {
        Some(w) => format!("{name}: {}", w.split_whitespace().collect::<Vec<_>>().join(" ")),
        None => format!("{name}: {}", input.to_string().chars().take(120).collect::<String>()),
    }
}

pub fn parse(file: &Path, text: &str) -> Session {
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let sub = in_subagents(file);
    let id = if sub {
        // .../<session>/subagents/<agent>.jsonl
        let parent: PathBuf = file.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default();
        format!("{}/{stem}", parent.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default())
    } else {
        stem
    };
    let mut s = Session { provider: PROVIDER.into(), id, is_subagent: sub, ..Default::default() };
    let mut fallback_title: Option<String> = None;
    for line in text.lines() {
        let Ok(o) = serde_json::from_str::<Value>(line) else { continue };
        let ty = o.get("type").and_then(Value::as_str).unwrap_or("");
        match ty {
            "agent-name" => s.title = o.get("agentName").and_then(Value::as_str).map(String::from).or(s.title.take()),
            "custom-title" => fallback_title = o.get("customTitle").and_then(Value::as_str).map(String::from),
            "summary" if fallback_title.is_none() => {
                fallback_title = o.get("summary").and_then(Value::as_str).map(String::from);
            }
            _ => {}
        }
        if ty != "user" && ty != "assistant" {
            continue;
        }
        let flag = |k: &str| o.get(k).and_then(Value::as_bool).unwrap_or(false);
        if flag("isSidechain") && !sub {
            continue;
        }
        if s.cwd.is_none() {
            s.cwd = o.get("cwd").and_then(Value::as_str).map(String::from);
        }
        let ts = o.get("timestamp").and_then(Value::as_str);
        s.note_time(ts);
        if flag("isMeta") || flag("isCompactSummary") {
            continue;
        }
        let content = o.pointer("/message/content");
        let blocks: Vec<Value> = match content {
            Some(Value::String(t)) => vec![serde_json::json!({"type": "text", "text": t})],
            Some(Value::Array(a)) => a.clone(),
            _ => vec![],
        };
        for b in &blocks {
            let bt = b.get("type").and_then(Value::as_str).unwrap_or("");
            let text = b.get("text").and_then(Value::as_str).unwrap_or("");
            match (ty, bt) {
                ("user", "text") => {
                    let t = clean_user_text(text);
                    if !t.is_empty() {
                        s.push(Role::User, t, ts);
                    }
                }
                ("assistant", "text") if !text.trim().is_empty() => s.push(Role::Assistant, text.to_string(), ts),
                ("assistant", "tool_use") => {
                    let name = b.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let input = b.get("input").cloned().unwrap_or(Value::Null);
                    s.push(Role::Tool, tool_summary(name, &input), ts);
                    s.tool_inputs.push(input.to_string());
                }
                _ => {}
            }
        }
    }
    if s.title.is_none() {
        s.title = fallback_title;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_harness_noise() {
        assert_eq!(clean_user_text("<system-reminder>x</system-reminder>\n  fix it "), "fix it");
        assert_eq!(
            clean_user_text("<command-name>/loop</command-name><command-args>5m /foo</command-args>"),
            "/loop 5m /foo"
        );
        assert_eq!(clean_user_text("<local-command-stdout>ok</local-command-stdout>"), "");
        assert_eq!(clean_user_text("[Image: source: /tmp/x.png]"), "");
    }

    #[test]
    fn parses_fixture() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/home/.claude/projects/-src/aaaa1111-0000-0000-0000-000000000001.jsonl");
        let s = parse(&path, &std::fs::read_to_string(&path).unwrap());
        assert_eq!(s.id, "aaaa1111-0000-0000-0000-000000000001");
        assert_eq!(s.title.as_deref(), Some("Fix acme-app drag"));
        assert_eq!(s.cwd.as_deref(), Some("/src"));
        let users: Vec<&str> = s.turns.iter().filter(|t| t.role == Role::User).map(|t| t.text.as_str()).collect();
        assert_eq!(
            users,
            vec!["Cards jump when I drag them into a group in acme-app", "Run the linter before every commit"]
        );
        assert!(s.turns.iter().any(|t| t.role == Role::Tool && t.text == "Bash: Run model tests"));
        assert_eq!(s.started_at.as_deref(), Some("2026-11-26T10:00:00.000Z"));
        assert_eq!(s.ended_at.as_deref(), Some("2026-11-26T10:05:00.000Z"));
        assert!(s.tool_inputs.iter().any(|i| i.contains("/src/acme-app")));
    }
}
