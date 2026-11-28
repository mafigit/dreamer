//! Point agents at a dream: a marked block in each account's global instructions file
//! (`<claude config dir>/CLAUDE.md`, `<codex home>/AGENTS.md`), and for Claude Code a
//! `SessionStart` hook in `<claude config dir>/settings.json` that prints the topic file of the
//! repository a session starts in. Running it again replaces both; `--remove` takes them out.
//!
//! With `--mcp`, the block points at the dream's MCP server (`dreamer mcp`) instead of importing
//! its files, and the server is registered with each account: through `claude mcp add` for Claude
//! Code (its `.claude.json` is rewritten by every running session, so dreamer does not edit it)
//! and as `[mcp_servers.<name>]` in Codex's `config.toml`. Linking without `--mcp` takes the
//! registration out again, so each run leaves one way of reading the dream.

use crate::config::{Config, home};
use crate::mcp::server_name;
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Claude Code: imports the file with `@path`, so the entry point is always in context.
    Import,
    /// Codex and others: no imports, so the block tells the agent to read the file.
    Read,
    /// The dream is served by its MCP server; the block says so.
    Mcp,
}

/// Where an account registers MCP servers.
#[derive(Debug, Clone, PartialEq)]
pub enum Registry {
    /// Claude Code, through `claude mcp add --scope user`. `default` is the plain `~/.claude`,
    /// whose settings live in `~/.claude.json`; any other config dir has its own `.claude.json`
    /// and is selected with `CLAUDE_CONFIG_DIR`.
    Claude { dir: PathBuf, default: bool },
    /// Codex: `[mcp_servers.<name>]` in this `config.toml`.
    Codex { config: PathBuf },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub file: PathBuf,
    pub style: Style,
    /// The source the file belongs to, or "file" for --file.
    pub source: String,
    /// Claude Code's settings.json, which gets the SessionStart hook.
    pub settings: Option<PathBuf>,
    /// Where the account registers MCP servers; none for --file.
    pub registry: Option<Registry>,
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
        Style::Mcp => format!(
            "## Memory from earlier sessions (dreamer: {name})\n\n\
             The MCP server `{server}` serves what earlier agent sessions learned about the user, their\n\
             projects and their systems ({dir}). Follow its instructions; if they are not in your\n\
             context, call its `overview` tool first. Call `project_memory` before you work on a\n\
             project, and `search` when something may have come up in an earlier session.",
            server = server_name(name)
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
            let dir = Path::new(&s.dir);
            let settings = (s.kind == "claude").then(|| dir.join("settings.json"));
            let registry = if s.kind == "claude" {
                Registry::Claude { dir: dir.to_path_buf(), default: is_default_claude(dir) }
            } else {
                Registry::Codex { config: dir.join("config.toml") }
            };
            Target { file: dir.join(file), style, source: s.name.clone(), settings, registry: Some(registry) }
        })
        .collect())
}

/// Is `dir` the plain `~/.claude`, whose Claude Code settings are `~/.claude.json`?
fn is_default_claude(dir: &Path) -> bool {
    dir == Path::new(&home()).join(".claude")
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

/// The command that starts the MCP server of the dream in `dir`: `dreamer` when that is this
/// binary on the PATH (so an upgrade keeps working), else this binary's full path.
pub fn server_command(dir: &Path) -> Vec<String> {
    let me = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .map(|d| d.join("dreamer"))
            .find(|p| p.is_file())
            .is_some_and(|p| p.canonicalize().ok() == me)
    });
    let program = match (&me, on_path) {
        (Some(me), false) => me.to_string_lossy().into_owned(),
        _ => "dreamer".to_string(),
    };
    vec![program, "mcp".into(), show(dir, &home())]
}

/// Codex's config with the server `name` running `command`, replaced in place or added.
pub fn codex_upsert(text: &str, name: &str, command: &[String]) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = text.parse().context("config.toml is not valid TOML")?;
    let servers = doc
        .entry("mcp_servers")
        .or_insert_with(|| {
            let mut t = toml_edit::Table::new();
            t.set_implicit(true);
            toml_edit::Item::Table(t)
        })
        .as_table_mut()
        .context("\"mcp_servers\" in config.toml is not a table")?;
    let mut server = toml_edit::Table::new();
    server["command"] = toml_edit::value(command[0].as_str());
    server["args"] = toml_edit::value(command[1..].iter().map(String::as_str).collect::<toml_edit::Array>());
    servers.insert(name, toml_edit::Item::Table(server));
    Ok(doc.to_string())
}

/// Codex's config without the server `name`; an `mcp_servers` table it leaves empty goes too.
pub fn codex_remove(text: &str, name: &str) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = text.parse().context("config.toml is not valid TOML")?;
    if let Some(servers) = doc.get_mut("mcp_servers").and_then(|s| s.as_table_mut()) {
        if servers.remove(name).is_none() {
            return Ok(text.to_string());
        }
        if servers.is_empty() {
            doc.remove("mcp_servers");
        }
    }
    Ok(doc.to_string())
}

/// Claude Code's global settings file for a config dir.
fn claude_json(dir: &Path, default: bool) -> PathBuf {
    if default { Path::new(&home()).join(".claude.json") } else { dir.join(".claude.json") }
}

/// The command a Claude Code account has registered for `name`, if any.
fn claude_registered(file: &Path, name: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    let s = v.get("mcpServers")?.get(name)?;
    let mut cmd = vec![s["command"].as_str().unwrap_or("").to_string()];
    cmd.extend(s["args"].as_array().into_iter().flatten().map(|a| a.as_str().unwrap_or("").to_string()));
    Some(cmd)
}

/// `claude mcp ...` for the account in `dir`. `Err` with the reason when `claude` could not be
/// started at all (not on the PATH, not a program); `Ok(Err)` when it ran and failed.
fn claude_mcp(dir: &Path, default: bool, args: &[&str]) -> std::result::Result<Result<()>, std::io::Error> {
    let mut c = Command::new("claude");
    c.arg("mcp").args(args).stdin(std::process::Stdio::null());
    if default {
        c.env_remove("CLAUDE_CONFIG_DIR");
    } else {
        c.env("CLAUDE_CONFIG_DIR", dir);
    }
    let out = c.output()?;
    if !out.status.success() {
        return Ok(Err(anyhow::anyhow!(
            "claude mcp {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(Ok(()))
}

/// The shell line that does what `claude_mcp` would, for when `claude` cannot be run.
fn claude_hint(dir: &Path, default: bool, args: &[&str]) -> String {
    let env = if default { String::new() } else { format!("CLAUDE_CONFIG_DIR={} ", sh_quote(&dir.to_string_lossy())) };
    format!("{env}claude mcp {}", args.iter().map(|a| sh_quote(a)).collect::<Vec<_>>().join(" "))
}

/// Register (`command` given) or unregister the dream's MCP server with one account. Returns the
/// report line, or none when there was nothing to take out.
fn apply_registry(r: &Registry, source: &str, server: &str, command: Option<&[String]>) -> Result<Option<String>> {
    match r {
        Registry::Codex { config } => {
            let old = std::fs::read_to_string(config).unwrap_or_default();
            let new = match command {
                Some(cmd) => codex_upsert(&old, server, cmd)?,
                None => codex_remove(&old, server)?,
            };
            if new == old {
                return Ok(
                    command.map(|_| format!("{:<9} {} ({source}, MCP server {server})", "unchanged", config.display()))
                );
            }
            if let Some(parent) = config.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(config, new)?;
            let what = match command {
                None => "removed",
                Some(_) if old.contains(&format!("[mcp_servers.{server}]")) => "updated",
                Some(_) => "added",
            };
            Ok(Some(format!("{what:<9} {} ({source}, MCP server {server})", config.display())))
        }
        Registry::Claude { dir, default } => {
            let file = claude_json(dir, *default);
            let old = claude_registered(&file, server);
            let line = |what: &str| format!("{what:<9} {} ({source}, MCP server {server})", file.display());
            let skipped = |args: &[&str], e: std::io::Error| {
                format!("{}: could not run claude ({e}); run: {}", line("skipped"), claude_hint(dir, *default, args))
            };
            if old.as_deref() == command {
                return Ok(command.map(|_| line("unchanged")));
            }
            if old.is_some() {
                let args = ["remove", "--scope", "user", server];
                match claude_mcp(dir, *default, &args) {
                    Ok(done) => done?,
                    Err(e) => return Ok(Some(skipped(&args, e))),
                }
            }
            let Some(cmd) = command else { return Ok(Some(line("removed"))) };
            let mut args = vec!["add", "--scope", "user", server, "--"];
            args.extend(cmd.iter().map(String::as_str));
            match claude_mcp(dir, *default, &args) {
                Ok(done) => done?,
                Err(e) => return Ok(Some(skipped(&args, e))),
            }
            Ok(Some(line(if old.is_some() { "updated" } else { "added" })))
        }
    }
}

/// Write or remove the block (and hook) in every target. With `server` (the command that starts
/// the dream's MCP server), the block points at the server and the server is registered with each
/// account; without it, a registration left from an earlier `--mcp` is taken out. Returns one line
/// per file for the user.
pub fn apply(
    name: &str,
    dir: &Path,
    targets: &[Target],
    remove_block: bool,
    server: Option<&[String]>,
) -> Result<Vec<String>> {
    let shown = show(dir, &home());
    let mut report = Vec::new();
    for t in targets {
        let style = if server.is_some() { Style::Mcp } else { t.style };
        let old = std::fs::read_to_string(&t.file).unwrap_or_default();
        let new = if remove_block { remove(&old, name) } else { upsert(&old, name, &block(name, &shown, style)) };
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
        if let Some(r) = &t.registry {
            let command = if remove_block { None } else { server };
            report.extend(apply_registry(r, &t.source, &server_name(name), command)?);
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
    fn mcp_block_names_the_server() {
        let b = block("work", "~/dreams/work", Style::Mcp);
        assert!(b.contains("MCP server `dreamer-work`") && b.contains("`overview`") && !b.contains('@'), "{b}");
    }

    #[test]
    fn codex_servers_are_upserted_and_removed_keeping_the_rest() {
        let original = "model = \"o3\" # mine\n\n[mcp_servers.other]\ncommand = \"x\"\n";
        let cmd: Vec<String> = ["dreamer", "mcp", "~/dreams/work"].map(String::from).to_vec();
        let once = codex_upsert(original, "dreamer-work", &cmd).unwrap();
        assert!(once.starts_with(original), "{once}");
        assert!(
            once.contains("[mcp_servers.dreamer-work]\ncommand = \"dreamer\"\nargs = [\"mcp\", \"~/dreams/work\"]"),
            "{once}"
        );
        assert_eq!(codex_upsert(&once, "dreamer-work", &cmd).unwrap(), once);
        let moved = codex_upsert(&once, "dreamer-work", &["/bin/dreamer".into(), "mcp".into(), "/d".into()]).unwrap();
        assert!(moved.contains("\"/d\"") && !moved.contains("~/dreams/work"), "{moved}");
        assert_eq!(codex_remove(&moved, "dreamer-work").unwrap(), original);
        let alone = codex_upsert("", "dreamer-work", &cmd).unwrap();
        assert!(alone.starts_with("[mcp_servers.dreamer-work]"), "{alone}");
        assert_eq!(codex_remove(&alone, "dreamer-work").unwrap(), "");
        assert_eq!(codex_remove(original, "dreamer-work").unwrap(), original);
        assert!(codex_upsert("mcp_servers = 1", "x", &cmd).is_err());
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

#[cfg(test)]
mod props {
    use super::*;
    use proptest::prelude::*;

    /// Codex configs as people write them: top-level keys, comments, tables, other MCP servers.
    fn config() -> impl Strategy<Value = String> {
        let key = "[a-z][a-z_]{0,7}";
        let item = prop_oneof![
            (key, "[a-zA-Z0-9 ./~-]{0,12}").prop_map(|(k, v)| format!("{k} = \"{v}\"")),
            (key, any::<u16>()).prop_map(|(k, n)| format!("{k} = {n}")),
            "# [a-z ]{0,20}".prop_map(String::from),
            Just(String::new()),
        ];
        let table = prop_oneof![
            key.prop_map(|k| format!("[{k}]")),
            key.prop_map(|k| format!("[mcp_servers.{k}]\ncommand = \"{k}\"")),
            key.prop_map(|k| format!("[profiles.{k}]")),
        ];
        (
            prop::collection::vec(item.clone(), 0..4),
            prop::collection::vec((table, prop::collection::vec(item, 0..3)), 0..4),
        )
            .prop_map(|(top, tables)| {
                let mut lines = top;
                let mut seen = std::collections::BTreeSet::new();
                for (t, items) in tables {
                    if !seen.insert(t.clone()) {
                        continue;
                    }
                    lines.push(t);
                    let mut keys = std::collections::BTreeSet::from(["command".to_string()]);
                    lines.extend(items.into_iter().filter(|i| {
                        let k = i.split(" = ").next().unwrap_or("").to_string();
                        !i.contains(" = ") || keys.insert(k)
                    }));
                }
                lines.join("\n") + "\n"
            })
            .prop_filter("valid TOML", |t| t.parse::<toml_edit::DocumentMut>().is_ok())
    }

    proptest! {
        /// Adding the server twice is adding it once, and removing it gives back the config as
        /// it was, byte for byte.
        #[test]
        fn codex_server_round_trips(text in config(), dir in "[a-z/~]{1,12}") {
            let cmd = vec!["dreamer".to_string(), "mcp".to_string(), dir];
            let once = codex_upsert(&text, "dreamer-work", &cmd).unwrap();
            prop_assert_eq!(codex_upsert(&once, "dreamer-work", &cmd).unwrap(), once.clone());
            let doc: toml_edit::DocumentMut = once.parse().unwrap();
            prop_assert_eq!(doc["mcp_servers"]["dreamer-work"]["command"].as_str(), Some("dreamer"));
            prop_assert_eq!(codex_remove(&once, "dreamer-work").unwrap(), text);
        }
    }
}
