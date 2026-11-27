//! Codex CLI: ~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl, titles in session_index.jsonl.

use super::{Role, Session, SourceRef, walk};
use crate::config::Source;
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

pub const PROVIDER: &str = "codex";

pub fn discover(src: &Source) -> Vec<SourceRef> {
    let mut files = Vec::new();
    for root in &src.paths {
        walk(Path::new(root), &|n| n.starts_with("rollout-") && n.ends_with(".jsonl"), &mut files);
    }
    files
        .into_iter()
        .map(|file| SourceRef { provider: PROVIDER, source: src.name.clone(), file, is_subagent: false })
        .collect()
}

/// Thread id -> name from session_index.jsonl; the last entry wins.
pub fn read_titles(index: Option<&str>) -> HashMap<String, String> {
    let mut titles = HashMap::new();
    let Some(text) = index.and_then(|p| std::fs::read_to_string(p).ok()) else { return titles };
    for line in text.lines() {
        if let Ok(o) = serde_json::from_str::<Value>(line) {
            if let (Some(id), Some(name)) =
                (o.get("id").and_then(Value::as_str), o.get("thread_name").and_then(Value::as_str))
            {
                titles.insert(id.to_string(), name.to_string());
            }
        }
    }
    titles
}

static ENV_CTX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<environment_context>.*?</environment_context>").unwrap());
static USER_INSTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<user_instructions>.*?</user_instructions>").unwrap());

fn clean_user(text: &str) -> String {
    let t = ENV_CTX.replace_all(text, "");
    let t = USER_INSTR.replace_all(&t, "");
    let t = t.trim();
    if t.starts_with("# AGENTS.md instructions") { String::new() } else { t.to_string() }
}

fn texts(content: Option<&Value>) -> String {
    content
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|c| c.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default()
}

pub fn parse(file: &Path, text: &str, titles: &HashMap<String, String>) -> Session {
    let mut s = Session { provider: PROVIDER.into(), ..Default::default() };
    // response_item messages are a fallback for files without item/event messages.
    let mut fallback: Vec<(Role, String, Option<String>)> = Vec::new();
    let mut saw_items = false;
    for line in text.lines() {
        let Ok(o) = serde_json::from_str::<Value>(line) else { continue };
        let ty = o.get("type").and_then(Value::as_str).unwrap_or("");
        let p = o.get("payload").cloned().unwrap_or(Value::Null);
        let pt = p.get("type").and_then(Value::as_str).unwrap_or("");
        let ts = o.get("timestamp").and_then(Value::as_str);
        s.note_time(ts);
        match (ty, pt) {
            ("session_meta", _) => {
                s.id = p.get("id").or(p.get("session_id")).and_then(Value::as_str).unwrap_or("").to_string();
                s.cwd = p.get("cwd").and_then(Value::as_str).map(String::from);
                if let Some(parent) = p.get("parent_thread_id").and_then(Value::as_str) {
                    s.is_subagent |= parent != s.id;
                }
            }
            ("event_msg", "task_started") => {
                if p.pointer("/turn_attribution/turn_trigger").and_then(Value::as_str) == Some("guardian_review") {
                    s.is_subagent = true;
                }
            }
            ("event_msg", "item_completed") => {
                let item = p.get("item").cloned().unwrap_or(Value::Null);
                match item.get("type").and_then(Value::as_str).unwrap_or("") {
                    "UserMessage" => {
                        saw_items = true;
                        let t = clean_user(&texts(item.get("content")));
                        if !t.is_empty() {
                            s.push(Role::User, t, ts);
                        }
                    }
                    "AgentMessage" => {
                        saw_items = true;
                        let t = texts(item.get("content"));
                        if !t.trim().is_empty() {
                            s.push(Role::Assistant, t, ts);
                        }
                    }
                    "CommandExecution" => {
                        let cmd = match item.get("command") {
                            Some(Value::Array(a)) => a.last().and_then(Value::as_str).unwrap_or("").to_string(),
                            Some(Value::String(c)) => c.clone(),
                            _ => String::new(),
                        };
                        s.push(
                            Role::Tool,
                            format!("shell: {}", cmd.split_whitespace().collect::<Vec<_>>().join(" ")),
                            ts,
                        );
                        s.tool_inputs.push(cmd);
                    }
                    "McpToolCall" => {
                        let server = item.get("server").and_then(Value::as_str).unwrap_or("mcp");
                        let tool = item.get("tool").or(item.get("name")).and_then(Value::as_str).unwrap_or("?");
                        s.push(Role::Tool, format!("{server}.{tool}"), ts);
                        s.tool_inputs.push(item.get("arguments").map(Value::to_string).unwrap_or_default());
                    }
                    _ => {}
                }
            }
            // Older Codex versions.
            ("event_msg", "user_message") => {
                saw_items = true;
                let t = clean_user(p.get("message").and_then(Value::as_str).unwrap_or(""));
                if !t.is_empty() {
                    s.push(Role::User, t, ts);
                }
            }
            ("event_msg", "agent_message") => {
                saw_items = true;
                if let Some(m) = p.get("message").and_then(Value::as_str) {
                    s.push(Role::Assistant, m.to_string(), ts);
                }
            }
            ("response_item", "message") => {
                let role = p.get("role").and_then(Value::as_str).unwrap_or("");
                let t = texts(p.get("content"));
                match role {
                    "user" => {
                        let t = clean_user(&t);
                        if !t.is_empty() {
                            fallback.push((Role::User, t, ts.map(String::from)));
                        }
                    }
                    "assistant" if !t.trim().is_empty() => fallback.push((Role::Assistant, t, ts.map(String::from))),
                    _ => {}
                }
            }
            ("response_item", "function_call") => {
                s.tool_inputs.push(p.get("arguments").and_then(Value::as_str).unwrap_or("").to_string());
            }
            _ => {}
        }
    }
    if !saw_items {
        for (role, text, ts) in fallback {
            s.push(role, text, ts.as_deref());
        }
        s.turns.sort_by(|a, b| a.ts.cmp(&b.ts));
    }
    if s.id.is_empty() {
        s.id = file.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    }
    s.title = titles.get(&s.id).cloned();
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> (std::path::PathBuf, String) {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/home/.codex/sessions/2026/01/15").join(name);
        let t = std::fs::read_to_string(&p).unwrap();
        (p, t)
    }

    #[test]
    fn parses_items_and_title() {
        let (p, t) = fixture("rollout-2026-01-15T10-00-00-0c0de000-0000-7000-8000-000000000001.jsonl");
        let titles = HashMap::from([(
            "0c0de000-0000-7000-8000-000000000001".to_string(),
            "Printer keeps disconnecting".to_string(),
        )]);
        let s = parse(&p, &t, &titles);
        assert_eq!(s.id, "0c0de000-0000-7000-8000-000000000001");
        assert_eq!(s.title.as_deref(), Some("Printer keeps disconnecting"));
        assert!(!s.is_subagent);
        let roles: Vec<Role> = s.turns.iter().map(|t| t.role).collect();
        assert_eq!(roles, vec![Role::User, Role::Assistant, Role::Tool, Role::Assistant]);
        assert!(s.turns[0].text.starts_with("my printer drops off"));
        assert!(!s.turns[0].text.contains("environment_context"));
    }

    #[test]
    fn guardian_reviews_are_subagents() {
        let (p, t) = fixture("rollout-2026-01-15T10-02-00-0c0de000-0000-7000-8000-000000000009.jsonl");
        assert!(parse(&p, &t, &HashMap::new()).is_subagent);
    }
}
