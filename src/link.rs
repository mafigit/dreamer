//! Point agents at a dream: a marked block in each account's global instructions file
//! (`<claude config dir>/CLAUDE.md`, `<codex home>/AGENTS.md`), and for Claude Code a
//! `SessionStart` hook in `<claude config dir>/settings.json` that prints the topic file of the
//! repository a session starts in. Running it again replaces both; `--remove` takes them out.

use crate::config::{Config, home};
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};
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
    /// Claude Code's settings.json, which gets the SessionStart hook.
    pub settings: Option<PathBuf>,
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

/// Single-quote `s` for sh.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The dream folder as an sh word; `~/x` becomes `"$HOME"'/x'`.
fn sh_dir(shown: &str) -> String {
    match shown.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("\"$HOME\"{}", sh_quote(rest)),
        _ => sh_quote(shown),
    }
}

/// Ends the hook command, so re-runs find their own hook.
fn hook_tag(name: &str) -> String {
    format!("# dreamer:{name}")
}

/// Prints `<dir>/topics/<project>.md` for the repository the session starts in. The project is
/// named as dreamer names it: the main checkout's folder (so worktrees match), slugged like
/// `dream::slug`. Plain sh and git, so it needs no dreamer binary; never fails the session.
pub fn hook_command(name: &str, shown_dir: &str) -> String {
    format!(
        "d={dir}; g=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null) && \
         p=$(basename \"$(dirname \"$g\")\" | tr '[:upper:]' '[:lower:]' | \
         sed 's/[^a-z0-9._-]\\{{1,\\}}/-/g; s/^[-.]*//; s/[-.]*$//') && f=\"$d/topics/$p.md\" && \
         [ -f \"$f\" ] && {{ printf '# Memory for this repository (dreamer: %s)\\n\\n' {q}; cat \"$f\"; }}; true {tag}",
        dir = sh_dir(shown_dir),
        q = sh_quote(name),
        tag = hook_tag(name),
    )
}

fn is_ours(hook: &Value, name: &str) -> bool {
    hook["command"].as_str().is_some_and(|c| c.ends_with(&hook_tag(name)))
}

/// Settings without the hook of `name`; empty groups and lists it leaves are dropped too.
pub fn remove_hook(settings: &Value, name: &str) -> Value {
    let mut out = settings.clone();
    let Some(hooks) = out.get_mut("hooks").and_then(Value::as_object_mut) else { return out };
    if let Some(groups) = hooks.get_mut("SessionStart").and_then(Value::as_array_mut) {
        for g in groups.iter_mut() {
            if let Some(list) = g.get_mut("hooks").and_then(Value::as_array_mut) {
                list.retain(|h| !is_ours(h, name));
            }
        }
        groups.retain(|g| g["hooks"].as_array().is_none_or(|l| !l.is_empty()));
        if groups.is_empty() {
            hooks.remove("SessionStart");
        }
    }
    if hooks.is_empty() {
        out.as_object_mut().map(|o| o.remove("hooks"));
    }
    out
}

/// Settings with the hook of `name`: replaced in place, or appended as its own group.
pub fn upsert_hook(settings: &Value, name: &str, command: &str) -> Result<Value> {
    let hook = json!({
        "type": "command",
        "command": command,
        "statusMessage": format!("Loading dreamer memory ({name})"),
    });
    let mut out = if settings.is_null() { Value::Object(Map::new()) } else { settings.clone() };
    let root = out.as_object_mut().context("settings.json is not a JSON object")?;
    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    let groups = hooks
        .as_object_mut()
        .context("\"hooks\" in settings.json is not an object")?
        .entry("SessionStart")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context("\"hooks.SessionStart\" in settings.json is not a list")?;
    for g in groups.iter_mut() {
        if let Some(h) =
            g.get_mut("hooks").and_then(Value::as_array_mut).and_then(|l| l.iter_mut().find(|h| is_ours(h, name)))
        {
            *h = hook;
            return Ok(out);
        }
    }
    groups.push(json!({ "hooks": [hook] }));
    Ok(out)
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
            let settings = (s.kind == "claude").then(|| Path::new(&s.dir).join("settings.json"));
            Target { file: Path::new(&s.dir).join(file), style, source: s.name.clone(), settings }
        })
        .collect())
}

/// The style for an explicit file: imports for CLAUDE.md, a read instruction for anything else.
pub fn style_for(file: &Path) -> Style {
    if file.file_name().is_some_and(|f| f == "CLAUDE.md") { Style::Import } else { Style::Read }
}

/// Write or remove the hook in Claude Code's settings.json. Returns what happened.
fn apply_hook(path: &Path, name: &str, shown: &str, remove_hook_: bool) -> Result<&'static str> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let old: Value = if text.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).with_context(|| format!("{} is not valid JSON", path.display()))?
    };
    let new = if remove_hook_ {
        if old.is_null() { old.clone() } else { remove_hook(&old, name) }
    } else {
        upsert_hook(&old, name, &hook_command(name, shown))?
    };
    if new == old {
        return Ok("unchanged");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(&new)? + "\n")?;
    Ok(if remove_hook_ {
        "removed"
    } else if old.to_string().contains(&hook_tag(name)) {
        "updated"
    } else {
        "added"
    })
}

/// Write or remove the block (and hook) in every target. Returns one line per file for the user.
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
        if let Some(settings) = &t.settings {
            let what = apply_hook(settings, name, &shown, remove_block)?;
            report.push(format!("{what:<9} {} ({}, SessionStart hook)", settings.display(), t.source));
        }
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
        assert_eq!(all[0].settings, Some(claude.join("settings.json")));
        assert_eq!((all[1].file.clone(), all[1].style), (codex.join("AGENTS.md"), Style::Read));
        assert_eq!(all[1].settings, None);
        assert_eq!(targets(&cfg, &["codex".into()]).unwrap().len(), 1);
        assert!(targets(&cfg, &["nope".into()]).is_err());
    }

    #[test]
    fn hook_is_upserted_next_to_other_hooks_and_removed_cleanly() {
        let mine = json!({"type": "command", "command": "echo hi"});
        let original = json!({"model": "x", "hooks": {"SessionStart": [{"hooks": [mine]}]}});
        let cmd = hook_command("work", "~/dreams/work");
        let once = upsert_hook(&original, "work", &cmd).unwrap();
        assert_eq!(once["hooks"]["SessionStart"].as_array().unwrap().len(), 2);
        assert_eq!(upsert_hook(&once, "work", &cmd).unwrap(), once);
        let moved = upsert_hook(&once, "work", &hook_command("work", "/srv/w")).unwrap();
        assert_eq!(moved["hooks"]["SessionStart"].as_array().unwrap().len(), 2);
        assert!(moved.to_string().contains("/srv/w"));
        let both = upsert_hook(&moved, "private", &hook_command("private", "/p")).unwrap();
        assert_eq!(remove_hook(&remove_hook(&both, "private"), "work"), original);
        let fresh = upsert_hook(&Value::Null, "work", &cmd).unwrap();
        assert_eq!(remove_hook(&fresh, "work"), json!({}));
        assert!(upsert_hook(&json!([]), "work", &cmd).is_err());
    }

    #[test]
    fn hook_prints_the_topic_of_the_main_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let dream = tmp.path().join("dream");
        std::fs::create_dir_all(dream.join("topics")).unwrap();
        std::fs::write(dream.join("topics/my-app.md"), "app memory\n").unwrap();
        let repo = tmp.path().join("My App");
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap().status.success();
            assert!(ok, "git {args:?}");
        };
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x"]);
        git(&repo, &["worktree", "add", "-q", "../wt"]);
        let run = |dir: &Path| {
            let cmd = hook_command("work", &dream.to_string_lossy());
            let out = std::process::Command::new("sh").current_dir(dir).args(["-c", &cmd]).output().unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout).unwrap()
        };
        assert!(run(&repo).ends_with("app memory\n"));
        assert!(run(&repo).starts_with("# Memory for this repository (dreamer: work)"));
        assert!(run(&tmp.path().join("wt")).ends_with("app memory\n"));
        assert_eq!(run(&dream), "");
        assert_eq!(sh_dir("~/dreams/it's"), "\"$HOME\"'/dreams/it'\\''s'");
    }
}
