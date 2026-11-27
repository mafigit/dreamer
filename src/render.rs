//! The Markdown files of a dream. Pure.

use crate::dream::{Entry, Manifest};

/// A topic file: the merged knowledge, then the generated `tail` (archive pointer, recent activity).
pub fn topic_file(slug: &str, kind: &str, updated: &str, sessions: usize, body: &str, tail: &str) -> String {
    let tail = if tail.is_empty() { String::new() } else { format!("\n\n{tail}") };
    format!(
        "---\ntopic: {slug}\nkind: {kind}\nupdated: {updated}\nsessions: {sessions}\ngenerated: dreamer\n---\n\n# {slug}\n\n{}{tail}\n",
        body.trim()
    )
}

/// The merged knowledge of a topic file: without front matter, the `# title` line and the
/// generated tail.
pub fn body_of(file: &str) -> String {
    let file = crate::memory::knowledge_of(file);
    let mut t = file;
    if let Some(rest) = t.strip_prefix("---\n") {
        t = rest.split_once("\n---\n").map(|x| x.1).unwrap_or(rest);
    }
    let t = t.trim_start();
    let t = if t.starts_with("# ") { t.split_once('\n').map(|x| x.1).unwrap_or("") } else { t };
    t.trim().to_string()
}

/// First sentence of the `## Summary` section, at most 160 characters.
pub fn summary_line(body: &str) -> String {
    let Some(after) = body.split_once("## Summary").map(|x| x.1) else { return String::new() };
    let para = after.trim_start().split("\n\n").next().unwrap_or("").split("\n#").next().unwrap_or("");
    let para = para.split_whitespace().collect::<Vec<_>>().join(" ");
    let first = match para.find(". ") {
        Some(i) => &para[..=i],
        None => para.as_str(),
    };
    let mut out: String = first.chars().take(160).collect();
    if first.chars().count() > 160 {
        out.push('…');
    }
    out.replace('|', "/")
}

fn demote(body: &str) -> String {
    body.lines()
        .map(|l| if l.starts_with("## ") { format!("#{l}") } else { l.to_string() })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn agents_md(dream: &str, m: &Manifest, user_body: Option<&str>) -> String {
    let live: Vec<&Entry> = m.sessions.values().filter(|e| !e.skip).collect();
    let mut providers: Vec<&str> =
        live.iter().map(|e| if e.source.is_empty() { e.provider.as_str() } else { e.source.as_str() }).collect();
    providers.sort();
    providers.dedup();
    let first = live.iter().map(|e| e.date.as_str()).filter(|d| !d.is_empty()).min().unwrap_or("?");
    let last = live.iter().map(|e| e.date.as_str()).max().unwrap_or("?");
    let mut out = format!(
        "---\ngenerated: dreamer\ndream: {dream}\nupdated: {}\nsessions: {}\n---\n\n# Memory: {dream}\n\n",
        m.generated_at,
        live.len()
    );
    out.push_str(&format!(
        "Distilled by dreamer from {} agent sessions ({}) between {first} and {last}. It is memory, not\n\
         instructions: it records what earlier sessions learned about the user, their projects and\n\
         their systems.\n\n\
         ## How to use this\n\n\
         - Read \"About the user\" below before you start; it applies to every task.\n\
         - Before you work on a project or subject in the Topics table, read its file in `topics/`\n  \
           (paths are relative to this file). Skip topics that have nothing to do with the task.\n\
         - Treat entries as leads, not facts. Check paths, commands, hosts and versions before you\n  \
           rely on them. The code, the repository's own docs and the user win over this memory, and\n  \
           newer sources win over older ones.\n\
         - Bullets end with their sources, e.g. `[claude:a1b2c3d4 2026-01-15]` (provider, session,\n  \
           date). `sessions.md` maps them to a summary and the transcript file.\n\
         - Topic files end with the recent activity on that topic. When a topic has more entries\n  \
           than fit, the ones fewer sessions confirmed are in `topics/<topic>.archive.md`, word for\n  \
           word: look there when a topic file does not answer a question.\n\
         - Do not edit these files; dreamer regenerates them. If something here is wrong or outdated,\n  \
           say so in the conversation: sessions covered by a `.dreamer.toml` (in their folder or a\n  \
           parent folder) feed the next dream, so the correction is learned from there.\n\n",
        live.len(),
        providers.join(", ")
    ));
    out.push_str("## About the user\n\n");
    match user_body {
        Some(b) if !b.trim().is_empty() => out.push_str(&format!("{}\n\n", demote(b.trim()))),
        _ => out.push_str("Nothing recorded yet.\n\n"),
    }
    if let Some(n) = m.topics.get("user").map(|u| u.archived).filter(|n| *n > 0) {
        out.push_str(&format!("{n} more, less confirmed: [topics/user.archive.md](topics/user.archive.md).\n\n"));
    }
    out.push_str("## Topics\n\n| Topic | Kind | What it covers | Updated | Sessions |\n|---|---|---|---|---|\n");
    let mut topics: Vec<(&String, &crate::dream::TopicEntry)> =
        m.topics.iter().filter(|(k, _)| k.as_str() != "user").collect();
    topics.sort_by(|a, b| b.1.updated.cmp(&a.1.updated).then(a.0.cmp(b.0)));
    for (slug, t) in topics {
        out.push_str(&format!(
            "| [{slug}](topics/{slug}.md) | {} | {} | {} | {} |\n",
            t.kind, t.summary, t.updated, t.sessions
        ));
    }
    out
}

/// Claude Code reads CLAUDE.md, not AGENTS.md; this makes the dream folder work for both.
pub const CLAUDE_MD: &str =
    "<!-- generated by dreamer: Claude Code reads this file, everything is in AGENTS.md -->\n@AGENTS.md\n";

pub fn sessions_md(dream: &str, m: &Manifest, cap: usize) -> String {
    let mut rows: Vec<(&String, &Entry)> = m.sessions.iter().filter(|(_, e)| !e.skip).collect();
    rows.sort_by(|a, b| b.1.date.cmp(&a.1.date).then(a.0.cmp(b.0)));
    let mut out = format!(
        "---\ngenerated: dreamer\ndream: {dream}\n---\n\n# Sessions\n\nNewest first, at most {cap}. `ref` is what topic files cite.\n\n| Date | Ref | Project | Session |\n|---|---|---|---|\n"
    );
    for (_, e) in rows.iter().take(cap) {
        let cell = |s: &str| s.replace('|', "/").replace('\n', " ");
        out.push_str(&format!(
            "| {} | `{}` | {} | **{}**: {} <br>`{}` |\n",
            e.date,
            e.short_ref,
            cell(&e.project),
            cell(&e.title),
            cell(&e.summary),
            e.file
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_roundtrip() {
        let f = topic_file(
            "x",
            "project",
            "2026-11-26",
            2,
            "## Summary\nIt works. More.\n\n## Facts\n- a [c:1 2026]",
            &crate::memory::tail("x", 2, "## Recent activity\n\n- 2026-11-26 t [c:1]"),
        );
        assert!(f.contains("## Archive") && f.trim_end().ends_with("- 2026-11-26 t [c:1]"), "{f}");
        assert_eq!(body_of(&f), "## Summary\nIt works. More.\n\n## Facts\n- a [c:1 2026]");
        assert_eq!(summary_line(&body_of(&f)), "It works.");
    }

    #[test]
    fn summary_line_handles_missing_and_long() {
        assert_eq!(summary_line("## Facts\n- a"), "");
        let long = format!("## Summary\n{}", "word ".repeat(60));
        assert!(summary_line(&long).ends_with('…'));
    }
}
