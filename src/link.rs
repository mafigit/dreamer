//! Point agents at a dream: a marked block in each account's global instructions file
//! (`<claude config dir>/CLAUDE.md`, `<codex home>/AGENTS.md`). Running it again replaces the
//! block; `--remove` takes it out.

use crate::config::{Config, home};
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Claude Code: imports the file with `@path`, so the entry point is always in context.
    Import,
    /// Codex and others: no imports, so the block tells the agent to read the file.
    Read,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub file: PathBuf,
    pub style: Style,
    /// The source the file belongs to, or "file" for --file.
    pub source: String,
}

fn begin(name: &str) -> String {
    format!("<!-- dreamer:{name} begin -->")
}

fn end(name: &str) -> String {
    format!("<!-- dreamer:{name} end -->")
}

/// `~/x` for paths below the home directory.
pub fn show(p: &Path, home: &str) -> String {
    let s = p.to_string_lossy();
    match s.strip_prefix(home.trim_end_matches('/')) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => s.into_owned(),
    }
}

pub fn block(name: &str, dir: &str, style: Style) -> String {
    let body = match style {
        Style::Import => format!(
            "## Memory from earlier sessions (dreamer: {name})\n\n\
             {dir} holds what earlier agent sessions learned about the user, their projects and their\n\
             systems. Its entry point is imported below; files it links are relative to {dir}.\n\
             Follow its \"How to use this\" section.\n\n\
             @{dir}/AGENTS.md"
        ),
        Style::Read => format!(
            "## Memory from earlier sessions (dreamer: {name})\n\n\
             At the start of every task, read {dir}/AGENTS.md: what earlier agent sessions learned\n\
             about the user, their projects and their systems. Paths in it are relative to {dir}.\n\
             Follow its \"How to use this\" section, and read a project's file in {dir}/topics/\n\
             before you work on that project."
        ),
    };
    format!("{}\n{body}\n{}", begin(name), end(name))
}

/// Replace the block for `name`, or append it.
pub fn upsert(text: &str, name: &str, block: &str) -> String {
    if let Some((before, after)) = split(text, name) {
        return format!("{before}{block}{after}");
    }
    let mut out = text.trim_end().to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(block);
    out.push('\n');
    out
}

/// Remove the block for `name` and the blank line before it.
pub fn remove(text: &str, name: &str) -> String {
    match split(text, name) {
        Some((before, after)) => {
            let before = before.trim_end();
            let after = after.trim_start_matches('\n');
            match (before.is_empty(), after.is_empty()) {
                (true, _) => after.to_string(),
                (false, true) => format!("{before}\n"),
                (false, false) => format!("{before}\n\n{after}"),
            }
        }
        None => text.to_string(),
    }
}

/// Text before the begin marker and after the end marker.
fn split<'a>(text: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    let b = text.find(&begin(name))?;
    let e = text[b..].find(&end(name))? + b + end(name).len();
    Some((&text[..b], &text[e..]))
}

/// The global instruction files of the accounts: `<claude config dir>/CLAUDE.md` and
/// `<codex home>/AGENTS.md`.
pub fn targets(cfg: &Config, only: &[String]) -> Result<Vec<Target>> {
    for n in only {
        if cfg.source(n).is_none() {
            bail!("no account named \"{n}\" (see dreamer sources)");
        }
    }
    Ok(cfg
        .accounts
        .iter()
        .filter(|s| only.is_empty() || only.contains(&s.name))
        .map(|s| {
            let (file, style) =
                if s.kind == "claude" { ("CLAUDE.md", Style::Import) } else { ("AGENTS.md", Style::Read) };
            Target { file: Path::new(&s.dir).join(file), style, source: s.name.clone() }
        })
        .collect())
}

/// The style for an explicit file: imports for CLAUDE.md, a read instruction for anything else.
pub fn style_for(file: &Path) -> Style {
    if file.file_name().is_some_and(|f| f == "CLAUDE.md") { Style::Import } else { Style::Read }
}

/// Write or remove the block in every target. Returns one line per file for the user.
pub fn apply(name: &str, dir: &Path, targets: &[Target], remove_block: bool) -> Result<Vec<String>> {
    let shown = show(dir, &home());
    let mut report = Vec::new();
    for t in targets {
        let old = std::fs::read_to_string(&t.file).unwrap_or_default();
        let new = if remove_block { remove(&old, name) } else { upsert(&old, name, &block(name, &shown, t.style)) };
        let what = if new == old {
            "unchanged"
        } else if remove_block {
            "removed"
        } else if old.contains(&begin(name)) {
            "updated"
        } else {
            "added"
        };
        if new != old {
            if let Some(parent) = t.file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&t.file, new)?;
        }
        report.push(format!("{what:<9} {} ({})", t.file.display(), t.source));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_is_idempotent_and_remove_restores() {
        let original = "# My rules\n\nBe brief.\n";
        let b = block("work", "~/dreams/work", Style::Import);
        let once = upsert(original, "work", &b);
        assert!(once.starts_with(original.trim_end()));
        assert!(once.contains("@~/dreams/work/AGENTS.md"));
        assert_eq!(upsert(&once, "work", &b), once);
        let changed = upsert(&once, "work", &block("work", "/srv/dreams/work", Style::Import));
        assert_eq!(changed.matches("dreamer:work begin").count(), 1);
        assert!(changed.contains("@/srv/dreams/work/AGENTS.md"));
        assert_eq!(remove(&changed, "work"), original);
        assert_eq!(remove(&upsert("", "work", &b), "work"), "");
    }

    #[test]
    fn blocks_of_two_dreams_live_side_by_side() {
        let t = upsert("", "work", &block("work", "/a", Style::Read));
        let t = upsert(&t, "private", &block("private", "/b", Style::Read));
        let t = remove(&t, "work");
        assert!(!t.contains("dreamer:work") && t.contains("read /b/AGENTS.md"));
    }

    #[test]
    fn read_style_tells_the_agent_to_read() {
        let b = block("work", "/d", Style::Read);
        assert!(b.contains("read /d/AGENTS.md") && !b.contains("@/d"));
        assert_eq!(style_for(Path::new("/x/CLAUDE.md")), Style::Import);
        assert_eq!(style_for(Path::new("/x/AGENTS.md")), Style::Read);
        assert_eq!(show(Path::new("/home/u/dreams/w"), "/home/u"), "~/dreams/w");
        assert_eq!(show(Path::new("/home/user2/x"), "/home/u"), "/home/user2/x");
    }

    #[test]
    fn targets_follow_the_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let claude = tmp.path().join("claude-work");
        let codex = tmp.path().join("codex");
        std::fs::create_dir_all(claude.join("projects")).unwrap();
        std::fs::create_dir_all(codex.join("sessions")).unwrap();
        let cfg = Config {
            accounts: vec![
                crate::config::Source::detect("claude-work", &claude).unwrap(),
                crate::config::Source::detect("codex", &codex).unwrap(),
            ],
            ..Default::default()
        };
        let all = targets(&cfg, &[]).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].file.clone(), all[0].style), (claude.join("CLAUDE.md"), Style::Import));
        assert_eq!((all[1].file.clone(), all[1].style), (codex.join("AGENTS.md"), Style::Read));
        assert_eq!(targets(&cfg, &["codex".into()]).unwrap().len(), 1);
        assert!(targets(&cfg, &["nope".into()]).is_err());
    }
}
