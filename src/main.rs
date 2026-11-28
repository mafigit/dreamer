#![forbid(unsafe_code)]

mod condense;
mod config;
mod digest;
mod dream;
mod init;
mod link;
mod llm;
mod local;
mod mcp;
mod memory;
mod pool;
mod project;
mod recall;
mod redact;
mod render;
mod sessions;
mod sources;
mod store;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use config::Config;
use std::path::PathBuf;

/// Distill agent transcripts (Claude Code, Codex) into versioned Markdown memory.
///
/// Start with `dreamer init`, or mark a folder yourself with `dreamer mark <dream>`; then run
/// `dreamer dream`. Only sessions started in a marked folder (or below one) are read. Marks are
/// kept in the config (`dreams.<name>.folders`) or in a `.dreamer.toml` in the folder.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Optional config file [default: $DREAMER_CONFIG or ~/.config/dreamer/config.toml]
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Set dreamer up step by step: finds your accounts and the folders your agents worked in,
    /// suggests dreams to match, adds the folders to the config and links the agents.
    Init {
        /// Take every suggestion without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Mark a folder: sessions started in it or below go into the named dream. Adds the folder to
    /// `dreams.<name>.folders` in the config (and takes it out of other dreams'). With --skip,
    /// --project or --file, writes a .dreamer.toml in the folder instead. Without arguments, show
    /// which mark applies here.
    Mark {
        /// The dream (or several) for sessions from here, e.g. `work`.
        dreams: Vec<String>,
        /// Folder to mark (default: the current one).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Project name for sessions from here, instead of the repository's name.
        #[arg(long)]
        project: Option<String>,
        /// Never read sessions from here.
        #[arg(long)]
        skip: bool,
        /// Write a .dreamer.toml in the folder (e.g. to commit it) instead of changing the config.
        #[arg(long)]
        file: bool,
    },
    /// List the sessions that will be read, with their dream and project.
    Scan {
        /// Only sessions of this dream.
        dream: Option<String>,
        /// Also list sessions in unmarked folders (they are never read).
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Print JSON lines instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Digest new sessions and update the dreams.
    Dream {
        /// Dreams to update; all when none given.
        dreams: Vec<String>,
        /// Rebuild every topic from all digests instead of updating the previous version.
        #[arg(long)]
        full: bool,
        /// Only say what would change; no LLM calls.
        #[arg(long)]
        dry_run: bool,
        /// Do not push dreams that have a remote.
        #[arg(long)]
        no_publish: bool,
    },
    /// List the versions of a dream.
    History { dream: String },
    /// Show what changed since an earlier version (tag, commit, or ~N for N versions back).
    Diff {
        dream: String,
        #[arg(default_value = "~1")]
        rev: String,
        #[arg(long)]
        stat: bool,
    },
    /// Restore an earlier version of a dream, as a new version.
    Rollback {
        dream: String,
        /// Tag, commit, or ~N for N versions back.
        rev: String,
    },
    /// Push dreams to their remotes (dreams.<name>.remote); all with a remote when none given.
    Publish {
        dreams: Vec<String>,
        /// Overwrite the remote branch, e.g. after it was reset.
        #[arg(long)]
        force: bool,
    },
    /// Point agents at a dream: add (or update, or --remove) a block in each account's global
    /// instructions (<claude dir>/CLAUDE.md imports it, <codex home>/AGENTS.md says to read it)
    /// and a SessionStart hook in <claude dir>/settings.json that loads the repository's topic.
    /// With --mcp, register the dream's MCP server with each account instead of importing files.
    Link {
        /// Dream name, or a folder with a dream (e.g. a clone of a published one).
        target: String,
        /// Only these accounts (repeatable). Default: all.
        #[arg(long = "source")]
        sources: Vec<String>,
        /// Instead of the accounts' files, these files (CLAUDE.md gets an import, others a read note).
        #[arg(long)]
        file: Vec<PathBuf>,
        /// Take the block out again.
        #[arg(long)]
        remove: bool,
        /// Serve the dream through `dreamer mcp` instead of importing its files: registers the
        /// server with Claude Code (claude mcp add) and Codex (config.toml). Linking without it
        /// takes the registration out again.
        #[arg(long, conflicts_with = "remove")]
        mcp: bool,
    },
    /// Serve a dream over MCP (stdio) for agents: its overview as instructions, and tools to read a
    /// project's memory, search all topics and archives, read topics and look up sessions.
    /// Usually started by the agent; `dreamer link <dream> --mcp` registers it.
    Mcp {
        /// Dream name, or a folder with a dream (e.g. a clone of a published one).
        target: String,
    },
    /// List the accounts whose transcripts dreamer found.
    Sources,
    /// List the filters that remove secrets and personal data, and whether each is on.
    Filters {
        /// Read text from stdin and print it as the LLM would get it.
        #[arg(long)]
        test: bool,
    },
}

fn main() {
    if let Err(e) = run(Cli::parse()) {
        eprintln!("dreamer: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let config_path = cli.config.unwrap_or_else(config::default_path);
    let cfg = Config::load(&config_path)?;
    let dreams_dir = cfg.dreams_dir();
    match cli.cmd {
        Cmd::Init { yes } => {
            init::run(&cfg, &config_path, yes, &mut std::io::stdin().lock(), &mut std::io::stdout().lock())
        }
        Cmd::Mark { dreams, dir, project, skip, file } => mark(&cfg, &config_path, dreams, dir, project, skip, file),
        Cmd::Scan { dream, all, limit, json } => scan(&cfg, dream, all, limit, json),
        Cmd::Sources => sources(&cfg),
        Cmd::Filters { test } => filters(&cfg, test),
        Cmd::Link { target, sources, file, remove, mcp } => link_cmd(&cfg, &target, &sources, &file, remove, mcp),
        Cmd::Mcp { target } => {
            let (name, dir) = if config::valid_name(&target) {
                (target.clone(), dreams_dir.join(&target))
            } else {
                let dir = PathBuf::from(config::expand_home(&target));
                let dir = dir.canonicalize().unwrap_or(dir);
                (dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "dream".into()), dir)
            };
            let project = std::env::current_dir().ok().and_then(|d| current_project(&cfg, &d));
            mcp::Server { name, dir, project }.run(std::io::stdin().lock(), std::io::stdout().lock())
        }
        Cmd::Dream { dreams, full, dry_run, no_publish } => {
            let listed = sessions::list(&cfg)?;
            let names = if dreams.is_empty() { dream::names(&cfg, &listed, &digest::all(&cfg)) } else { dreams };
            if names.is_empty() {
                bail!("no folder is marked yet; run `dreamer init`, or `dreamer mark <dream>` in a repository");
            }
            let mut failed = 0;
            for n in &names {
                let mut result = dream::dream(&cfg, n, &listed, dream::Opts { full, dry_run });
                let has_repo = dreams_dir.join(".git").exists();
                if result.is_ok() && !dry_run && !no_publish && has_repo && cfg.dream(n).remote.is_some() {
                    result = publish(&cfg, n, false);
                }
                if let Err(e) = result {
                    eprintln!("dreamer: {e:#}");
                    failed += 1;
                }
            }
            if failed > 0 {
                bail!("{failed} of {} dream(s) failed", names.len());
            }
            Ok(())
        }
        Cmd::Publish { dreams, force } => {
            let names: Vec<String> = if dreams.is_empty() {
                cfg.dreams.iter().filter(|(_, d)| d.remote.is_some()).map(|(n, _)| n.clone()).collect()
            } else {
                dreams
            };
            if names.is_empty() {
                bail!("no dream has a remote; set dreams.<name>.remote in the config");
            }
            names.iter().try_for_each(|n| publish(&cfg, n, force))
        }
        Cmd::History { dream } => {
            print!("{}", store::history(&dreams_dir, &dream)?);
            Ok(())
        }
        Cmd::Diff { dream, rev, stat } => {
            print!("{}", store::diff(&dreams_dir, &dream, &rev, stat)?);
            Ok(())
        }
        Cmd::Rollback { dream, rev } => {
            match store::rollback(&dreams_dir, &dream, &rev)? {
                Some(tag) => println!("{dream}: restored {rev} as {tag}"),
                None => println!("{dream}: already at {rev}"),
            }
            Ok(())
        }
    }
}

fn mark(
    cfg: &Config,
    config_path: &std::path::Path,
    dreams: Vec<String>,
    dir: Option<PathBuf>,
    project: Option<String>,
    skip: bool,
    file: bool,
) -> Result<()> {
    let dir = match dir {
        Some(d) => d,
        None => std::env::current_dir()?,
    };
    let dir = dir.canonicalize().with_context(|| format!("{} does not exist", dir.display()))?;
    let home = config::home();
    if dreams.is_empty() && project.is_none() && !skip && !file {
        match local::Finder::new(cfg).for_dir(&dir) {
            Some(l) if l.skip => println!("{}: skip (sessions from here are never read)", l.origin(&home)),
            Some(l) => println!("{}: dream {}", l.origin(&home), l.dreams().join(", ")),
            None => println!(
                "nothing marks {} or a folder above it: sessions from here are never read.\nMark it with: dreamer mark <dream>",
                dir.display()
            ),
        }
        return Ok(());
    }
    if let Some(bad) = dreams.iter().find(|d| !config::valid_name(d)) {
        bail!("\"{bad}\" is not a dream name (letters, digits, - and _)");
    }
    if file || project.is_some() || skip {
        let dream = match dreams.len() {
            0 => None,
            1 => Some(local::Dreams::One(dreams[0].clone())),
            _ => Some(local::Dreams::Many(dreams)),
        };
        let l = local::Local { dream, project, skip, file: String::new() };
        println!("wrote {}", local::write_file(&dir, &l)?.display());
        return Ok(());
    }
    let shown = link::show(&dir, &home);
    let edit = config::Edit {
        remove: vec![shown.clone()],
        add: dreams.iter().map(|d| (d.clone(), vec![shown.clone()])).collect(),
        ..Default::default()
    };
    config::write_edit(config_path, &edit)?;
    let keys: Vec<String> = dreams.iter().map(|d| format!("dreams.{d}.folders")).collect();
    println!("added {shown} to {} in {}", keys.join(", "), link::show(config_path, &home));
    if dir.join(local::FILE_NAME).is_file() {
        eprintln!("note: {} wins over the config; remove it to use the config", dir.join(local::FILE_NAME).display());
    }
    Ok(())
}

fn scan(cfg: &Config, dream: Option<String>, all: bool, limit: usize, json: bool) -> Result<()> {
    let listed = sessions::list(cfg)?;
    let unread = listed.iter().filter(|m| !m.is_read()).count();
    let metas: Vec<&sessions::Meta> = listed
        .iter()
        .filter(|m| match &dream {
            Some(d) => dream::takes(cfg, d, m),
            None => all || m.is_read(),
        })
        .collect();
    if !json {
        println!("{:<10} {:<17} {:<12} {:<14} {:<20} {:<4} TITLE", "DATE", "REF", "ACCOUNT", "DREAM", "PROJECT", "DIG");
    }
    for m in metas.iter().take(limit) {
        let rec = digest::read(cfg, m);
        let state = match &rec {
            _ if !m.is_read() => "",
            None => "-",
            Some(r) if r.meta.stat_key != m.stat_key => "old",
            Some(r) if r.digest.skip => "skip",
            Some(_) => "yes",
        };
        let dreams = match &m.local {
            None => "(unmarked)".to_string(),
            Some(l) if l.skip => "(skip)".to_string(),
            Some(_) => m.dreams().join(","),
        };
        let title = rec
            .as_ref()
            .map(|r| r.digest.title.clone())
            .filter(|t| !t.is_empty())
            .or(m.title.clone())
            .unwrap_or_default();
        if json {
            println!(
                "{}",
                serde_json::json!({"key": m.key, "account": m.source_name(), "date": m.date(), "dreams": m.dreams(),
                    "read": m.is_read(), "project": m.project, "digest": state, "title": title, "file": m.file})
            );
        } else {
            println!(
                "{:<10} {:<17} {:<12} {:<14} {:<20} {:<4} {}",
                m.date(),
                m.short_ref(),
                m.source_name(),
                dreams,
                m.project.chars().take(20).collect::<String>(),
                state,
                title.chars().take(70).collect::<String>()
            );
        }
    }
    if !json {
        eprintln!("{} of {} session(s) shown.", metas.len().min(limit), metas.len());
        if unread > 0 && !all {
            eprintln!("{unread} more session(s) are in unmarked folders and are never read (scan --all lists them).");
        }
    }
    Ok(())
}

fn publish(cfg: &Config, name: &str, force: bool) -> Result<()> {
    let d = cfg.dream(name);
    let remote = d.remote.as_deref().with_context(|| format!("dream {name} has no remote (dreams.{name}.remote)"))?;
    let branch = d.branch.as_deref().unwrap_or("main");
    let r = store::publish(&cfg.dreams_dir(), name, remote, branch, force)?;
    if r.commits == 0 {
        eprintln!("{name}: {remote} is up to date");
    } else {
        eprintln!("{name}: pushed {} version(s) to {remote} ({branch}), tags {}", r.commits, r.tags.join(", "));
    }
    Ok(())
}

fn sources(cfg: &Config) -> Result<()> {
    let metas = sessions::list(cfg)?;
    let width = cfg.accounts.iter().map(|s| s.name.len()).max().unwrap_or(4).max(4);
    println!("{:<width$}  {:<6} {:>8} {:>6}  {:<36} DIR", "NAME", "KIND", "SESSIONS", "READ", "LOGIN");
    for s in &cfg.accounts {
        let mine: Vec<&sessions::Meta> = metas.iter().filter(|m| m.source_name() == s.name).collect();
        println!(
            "{:<width$}  {:<6} {:>8} {:>6}  {:<36} {}",
            s.name,
            s.kind,
            mine.len(),
            mine.iter().filter(|m| m.is_read()).count(),
            sessions::account_label(s).unwrap_or_else(|| "-".into()),
            s.dir
        );
    }
    if cfg.accounts.is_empty() {
        println!("none found: no ~/.claude*/projects or ~/.codex*/sessions (add one under [sources] in the config)");
    }
    Ok(())
}

/// The project of the folder an agent runs in, named as dreamer names its sessions' projects
/// (`.dreamer.toml` project, else the repository) and slugged like topics. None outside a project.
fn current_project(cfg: &Config, dir: &std::path::Path) -> Option<String> {
    let name = match local::Finder::new(cfg).for_dir(dir) {
        Some(local::Local { project: Some(p), .. }) => p,
        Some(l) => project::name(dir, Some(l.dir())),
        None => project::name(dir, None),
    };
    (name != "general").then(|| dream::slug(&name))
}

fn link_cmd(cfg: &Config, target: &str, only: &[String], files: &[PathBuf], remove: bool, mcp: bool) -> Result<()> {
    let (name, dir) = if config::valid_name(target) {
        (target.to_string(), cfg.dreams_dir().join(target))
    } else {
        let dir = PathBuf::from(config::expand_home(target));
        let dir = dir.canonicalize().with_context(|| format!("{target} is neither a dream name nor a folder"))?;
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "dream".into());
        (name, dir)
    };
    if !remove && !dir.join("AGENTS.md").exists() {
        eprintln!(
            "note: {} does not exist yet; agents will see it after the first dream",
            dir.join("AGENTS.md").display()
        );
    }
    let targets: Vec<link::Target> = if files.is_empty() {
        link::targets(cfg, only)?
    } else {
        files
            .iter()
            .map(|f| link::Target {
                file: PathBuf::from(config::expand_home(&f.to_string_lossy())),
                style: link::style_for(f),
                source: "file".into(),
                settings: None,
                registry: None,
            })
            .collect()
    };
    if targets.is_empty() {
        bail!("no agent account found; pass --file");
    }
    let server = mcp.then(|| link::server_command(&dir));
    for line in link::apply(&name, &dir, &targets, remove, server.as_deref())? {
        println!("{line}");
    }
    Ok(())
}

fn filters(cfg: &Config, test: bool) -> Result<()> {
    if test {
        let text = std::io::read_to_string(std::io::stdin())?;
        print!("{}", cfg.redactor()?.apply(&text));
        return Ok(());
    }
    let on = redact::enabled(&cfg.redact)?;
    println!("{:<14} {:<9} {:<4} REMOVES", "NAME", "GROUP", "ON");
    for f in redact::FILTERS {
        let state = if on.iter().any(|o| o.name == f.name) { "yes" } else { "-" };
        println!("{:<14} {:<9} {:<4} {}", f.name, f.group, state, f.about);
    }
    for p in &cfg.redact.patterns {
        println!("{:<14} {:<9} {:<4} {p}", "(pattern)", "yours", "yes");
    }
    println!("\nSwitch filters off or on under [redact] in the config: off = [\"jwt\"], on = [\"email\"].");
    Ok(())
}
