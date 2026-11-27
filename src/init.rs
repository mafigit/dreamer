//! `dreamer init`: an interactive setup that looks at what is on the machine (accounts, the
//! folders agents worked in) and suggests the dreams and `.dreamer.toml` files to match.

use crate::config::{Config, home, valid_name};
use crate::local::{self, Dreams, Local};
use crate::sessions::{self, Meta};
use crate::{link, project};
use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

/// Accounts that belong together: `claude-work` and `codex-work` are the group `work`, plain
/// `claude` and `codex` the group "" (the default accounts). Other names are their own group.
pub fn account_group(name: &str) -> String {
    let lower = name.to_lowercase();
    for prefix in ["claude", "codex"] {
        if lower == prefix {
            return String::new();
        }
        if let Some(rest) = lower.strip_prefix(prefix).and_then(|r| r.strip_prefix(['-', '_', '.'])) {
            if !rest.is_empty() {
                return clean(rest);
            }
        }
    }
    clean(&lower)
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect()
}

/// What init knows about an account.
#[derive(Clone, Debug, Default)]
pub struct Acct {
    pub name: String,
    /// Stable id of the login, when the account has one.
    pub login: Option<String>,
    pub email: Option<String>,
}

/// Which accounts belong together (account name -> set). The login decides: folders signed in
/// to the same account are one set, whatever they are called. Accounts without a login (Codex,
/// API keys) go by their name, so `codex-work` joins `claude-work` and `codex` joins `claude`.
pub fn account_sets(accounts: &[Acct]) -> BTreeMap<String, String> {
    let mut set: BTreeMap<String, String> = accounts.iter().map(|a| (a.name.clone(), account_group(&a.name))).collect();
    let logins: BTreeSet<&String> = accounts.iter().filter_map(|a| a.login.as_ref()).collect();
    for login in logins {
        let keys: BTreeSet<String> =
            accounts.iter().filter(|a| a.login.as_ref() == Some(login)).map(|a| set[&a.name].clone()).collect();
        if keys.len() < 2 {
            continue;
        }
        // One name for the merged set: the shortest one that says something.
        let chosen = keys.iter().filter(|k| !k.is_empty()).min_by_key(|k| k.len()).cloned().unwrap_or_default();
        for key in set.values_mut().filter(|k| keys.contains(*k)) {
            *key = chosen.clone();
        }
    }
    set
}

/// A name from a login's email: the organisation's domain, or `personal` for a mail provider.
fn domain_name(email: &str) -> Option<String> {
    const PROVIDERS: [&str; 14] = [
        "gmail",
        "googlemail",
        "outlook",
        "hotmail",
        "live",
        "icloud",
        "me",
        "yahoo",
        "proton",
        "protonmail",
        "gmx",
        "web",
        "posteo",
        "mailbox",
    ];
    let labels: Vec<&str> = email.rsplit('@').next()?.split('.').filter(|l| !l.is_empty()).collect();
    let n = labels.len();
    let second_level = n >= 3 && ["co", "com", "org", "net", "ac", "gov", "edu"].contains(&labels[n - 2]);
    let label = *labels.get(n.checked_sub(if second_level { 3 } else { 2 })?)?;
    Some(if PROVIDERS.contains(&label) { "personal".to_string() } else { clean(&label.to_lowercase()) })
}

/// A dream name for every set: the set's own name; for the plain `claude`/`codex` accounts the
/// domain of their login when there are other sets to tell them from, else `default`. dreamer
/// does not guess "work" or "private": the name can be changed when asked.
pub fn suggest_dreams(accounts: &[Acct], sets: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let keys: BTreeSet<&String> = sets.values().collect();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for key in &keys {
        let from_login = || {
            accounts.iter().filter(|a| sets.get(&a.name) == Some(*key)).find_map(|a| domain_name(a.email.as_deref()?))
        };
        let mut name = match (key.is_empty(), keys.len()) {
            (false, _) => (*key).clone(),
            (true, 1) => local::DEFAULT_DREAM.to_string(),
            (true, _) => from_login().unwrap_or_else(|| local::DEFAULT_DREAM.to_string()),
        };
        let taken = |n: &String| names.values().any(|v| v == n) || keys.iter().any(|k| *k != *key && *k == n);
        if taken(&name) {
            name = (2..).map(|i| format!("{name}-{i}")).find(|n| !taken(n)).expect("a free name");
        }
        names.insert((*key).clone(), name);
    }
    names
}

/// One folder agents worked in (a repository, or a plain folder) that no `.dreamer.toml` covers.
#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub dir: PathBuf,
    pub sessions: usize,
    /// Sessions per account group.
    pub by_group: BTreeMap<String, usize>,
}

/// A folder to put a `.dreamer.toml` in: one unit, or the parent of several.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub dir: PathBuf,
    pub units: Vec<Unit>,
}

fn top_group(by_group: &BTreeMap<String, usize>) -> String {
    by_group
        .iter()
        .max_by_key(|(g, n)| (**n, std::cmp::Reverse((*g).clone())))
        .map(|(g, _)| g.clone())
        .unwrap_or_default()
}

impl Candidate {
    pub fn sessions(&self) -> usize {
        self.units.iter().map(|u| u.sessions).sum()
    }

    pub fn by_group(&self) -> BTreeMap<String, usize> {
        let mut all = BTreeMap::new();
        for u in &self.units {
            for (g, n) in &u.by_group {
                *all.entry(g.clone()).or_default() += n;
            }
        }
        all
    }

    /// The account group most sessions here came from.
    pub fn group(&self) -> String {
        top_group(&self.by_group())
    }
}

/// Fewer, better questions: folders that share a parent and an account group are offered as their
/// parent (one file in `~/src` instead of one per repository), and what lies below such a folder
/// is folded into it. The home folder is never a parent, because a file there covers everything.
pub fn candidates(units: Vec<Unit>, home: &Path) -> Vec<Candidate> {
    let mut by_parent: BTreeMap<PathBuf, Vec<&Unit>> = BTreeMap::new();
    for u in &units {
        if let Some(p) = u.dir.parent() {
            by_parent.entry(p.to_path_buf()).or_default().push(u);
        }
    }
    let mut grouped: BTreeSet<&Path> = BTreeSet::new();
    let mut out: Vec<Candidate> = Vec::new();
    for (parent, members) in &by_parent {
        let same = members.iter().all(|u| top_group(&u.by_group) == top_group(&members[0].by_group));
        if members.len() >= 2 && same && parent != home && parent.parent().is_some() {
            grouped.extend(members.iter().map(|u| u.dir.as_path()));
            out.push(Candidate { dir: parent.clone(), units: members.iter().map(|u| (*u).clone()).collect() });
        }
    }
    for u in units.iter().filter(|u| !grouped.contains(u.dir.as_path())) {
        match out.iter_mut().find(|c| c.dir == u.dir) {
            Some(c) => c.units.push(u.clone()),
            None => out.push(Candidate { dir: u.dir.clone(), units: vec![u.clone()] }),
        }
    }
    // Fold a candidate into one above it when both would get the same dream.
    out.sort_by_key(|c| c.dir.components().count());
    let mut folded: Vec<Candidate> = Vec::new();
    for c in out {
        let above = folded.iter_mut().find(|p| p.dir != home && c.dir.starts_with(&p.dir) && p.group() == c.group());
        match above {
            Some(p) => p.units.extend(c.units),
            None => folded.push(c),
        }
    }
    folded.sort_by(|a, b| b.sessions().cmp(&a.sessions()).then(a.dir.cmp(&b.dir)));
    folded
}

/// The uncovered folders of the listed sessions, and how many sessions are in folders that are gone.
pub fn units(listed: &[Meta], group_of: &dyn Fn(&str) -> String) -> (Vec<Unit>, usize) {
    let mut map: BTreeMap<PathBuf, Unit> = BTreeMap::new();
    let mut gone = 0;
    for m in listed.iter().filter(|m| m.local.is_none()) {
        let Some(cwd) = m.cwd.as_deref() else { continue };
        let dir = project::session_dir(cwd, m.focus.as_deref());
        let dir = project::git_root(&dir).unwrap_or(dir);
        if !dir.is_dir() {
            gone += 1;
            continue;
        }
        let u = map.entry(dir.clone()).or_insert(Unit { dir, sessions: 0, by_group: BTreeMap::new() });
        u.sessions += 1;
        *u.by_group.entry(group_of(m.source_name())).or_default() += 1;
    }
    (map.into_values().collect(), gone)
}

struct Io<'a> {
    input: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
    /// Take every suggestion without asking.
    yes: bool,
}

impl Io<'_> {
    fn say(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
    }

    /// The answer, or `default` for an empty line or with `--yes`. When the input ends, setup
    /// stops: a script that forgot `--yes` must not get every suggestion written.
    fn ask(&mut self, question: &str, default: &str) -> Result<String> {
        let _ = write!(self.out, "{question} [{default}]: ");
        let _ = self.out.flush();
        if self.yes {
            let _ = writeln!(self.out, "{default}");
            return Ok(default.to_string());
        }
        let mut line = String::new();
        if self.input.read_line(&mut line).unwrap_or(0) == 0 {
            let _ = writeln!(self.out);
            bail!(
                "the input ended before setup was finished; run it in a terminal, or with --yes to take every suggestion"
            );
        }
        let answer = line.trim();
        Ok(if answer.is_empty() { default.to_string() } else { answer.to_string() })
    }

    fn confirm(&mut self, question: &str, default: bool) -> Result<bool> {
        let answer = self.ask(question, if default { "Y/n" } else { "y/N" })?.to_lowercase();
        Ok(match answer.as_str() {
            "y" | "yes" => true,
            "n" | "no" => false,
            _ => default,
        })
    }

    /// A dream name, asked again until it is valid.
    fn dream(&mut self, question: &str, default: &str, also: &[&str]) -> Result<String> {
        loop {
            let a = self.ask(question, default)?;
            if valid_name(&a) || also.contains(&a.as_str()) {
                return Ok(a);
            }
            self.say("  Names may only use letters, digits, - and _.");
        }
    }
}

/// Folders many things share: marking one is possible but never the suggestion.
fn shared(dir: &Path) -> bool {
    ["/", "/tmp", "/var/tmp", "/private/tmp"].iter().any(|s| dir == Path::new(s)) || dir == Path::new(&home())
}

fn tilde(p: &Path) -> String {
    if p == Path::new(&home()) { "~".into() } else { link::show(p, &home()) }
}

fn counts(by_group: &BTreeMap<String, usize>, accounts_of: &BTreeMap<String, Vec<String>>) -> String {
    by_group
        .iter()
        .map(|(g, n)| format!("{} {n}", accounts_of.get(g).map(|a| a.join("+")).unwrap_or_else(|| g.clone())))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Add `[dreams.<name>] exclude_sources = [...]` to the config file. Existing files are only
/// appended to, so comments and other settings stay.
fn write_exclusions(cfg: &Config, path: &Path, wanted: &BTreeMap<String, Vec<String>>, io: &mut Io) -> Result<()> {
    let mut text = std::fs::read_to_string(path).unwrap_or_default();
    let fresh = text.is_empty();
    if fresh {
        text.push_str(
            "# dreamer config. All keys and their defaults: config.example.toml in the dreamer repository.\n",
        );
    }
    let mut added = false;
    for (dream, exclude) in wanted {
        if cfg.dream(dream).exclude_sources == *exclude {
            continue;
        }
        let list = exclude.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(", ");
        if cfg.dreams.contains_key(dream) {
            io.say(&format!(
                "  {} already has [dreams.{dream}]; add this line to it yourself:\n    exclude_sources = [{list}]",
                tilde(path)
            ));
            continue;
        }
        text.push_str(&format!("\n[dreams.{dream}]\nexclude_sources = [{list}]\n"));
        added = true;
    }
    if added {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, text)?;
        io.say(&format!("  {} {}", if fresh { "wrote" } else { "updated" }, tilde(path)));
    }
    Ok(())
}

pub fn run(cfg: &Config, config_path: &Path, yes: bool, input: &mut dyn BufRead, out: &mut dyn Write) -> Result<()> {
    let io = &mut Io { input, out, yes };
    let listed = sessions::list(cfg)?;
    let home_dir = PathBuf::from(home());

    // 1. Accounts and the dreams that match them.
    io.say("dreamer setup\n\n1. Accounts");
    if cfg.accounts.is_empty() {
        io.say("  None found: no ~/.claude*/projects and no ~/.codex*/sessions.\n  If your agent keeps its files elsewhere, add it under [sources] in the config and run this again.");
        return Ok(());
    }
    let accts: Vec<Acct> = cfg
        .accounts
        .iter()
        .map(|s| {
            let login = sessions::account_login(s);
            Acct { name: s.name.clone(), email: login.as_ref().map(|l| l.email.clone()), login: login.map(|l| l.id) }
        })
        .collect();
    let sets = account_sets(&accts);
    let mut accounts_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let width = cfg.accounts.iter().map(|s| s.name.len()).max().unwrap_or(0);
    for s in &cfg.accounts {
        accounts_of.entry(sets[&s.name].clone()).or_default().push(s.name.clone());
        let n = listed.iter().filter(|m| m.source_name() == s.name).count();
        let login = sessions::account_label(s).map(|l| format!("  {l}")).unwrap_or_default();
        let kind = if s.kind == "claude" { "Claude Code" } else { "Codex" };
        io.say(&format!("  {:<width$}  {:<11}  {n:>4} sessions  {}{login}", s.name, kind, tilde(Path::new(&s.dir))));
    }
    let groups: BTreeSet<String> = accounts_of.keys().cloned().collect();
    let mut names = suggest_dreams(&accts, &sets);
    if groups.len() == 1 {
        io.say("\n  One set of accounts, so one dream (one memory) is enough. You can add more later.");
        let g = groups.iter().next().expect("one group").clone();
        let name = io.dream("  Name of the dream", &names[&g], &[])?;
        names.insert(g, name);
    } else {
        io.say(&format!(
            "\n  {} sets of accounts (folders signed in to the same account count as one). Suggested: one dream\n  (one memory) for each. Change a name if it does not fit, e.g. to work or private.",
            groups.len()
        ));
        for g in &groups {
            let q = format!("  Dream for {}", accounts_of[g].join(" + "));
            let name = io.dream(&q, &names[g], &[])?;
            names.insert(g.clone(), name);
        }
    }
    let group_of = |account: &str| sets.get(account).cloned().unwrap_or_else(|| account_group(account));
    let fallback = names.values().next().cloned().unwrap_or_else(|| local::DEFAULT_DREAM.to_string());
    let dream_of = |group: &str| names.get(group).cloned().unwrap_or_else(|| fallback.clone());

    // 2. Folders.
    io.say("\n2. Folders\n  dreamer only reads sessions from folders with a .dreamer.toml (in them or above them).");
    let marked: BTreeSet<String> = listed
        .iter()
        .filter_map(|m| m.local.as_ref())
        .map(|l| l.file.clone())
        .filter(|f| Path::new(f).is_file())
        .collect();
    for file in &marked {
        io.say(&format!("  already marked: {}", tilde(Path::new(file))));
    }
    let (found, gone) = units(&listed, &group_of);
    let (at_home, elsewhere): (Vec<Unit>, Vec<Unit>) = found.into_iter().partition(|u| u.dir == home_dir);
    let cands = candidates(elsewhere, &home_dir);
    let mut marks: BTreeMap<PathBuf, String> = BTreeMap::new();
    if cands.is_empty() && at_home.is_empty() {
        io.say("  No unmarked folders with sessions found.");
    }
    for c in &cands {
        let suggestion = if shared(&c.dir) { "n".to_string() } else { dream_of(&c.group()) };
        let inside = if c.units.len() > 1 { format!(" in {} folders", c.units.len()) } else { String::new() };
        // Who worked there only matters when there are several sets of accounts.
        let who = |by: &BTreeMap<String, usize>| {
            if groups.len() > 1 { format!("; {}", counts(by, &accounts_of)) } else { String::new() }
        };
        io.say(&format!("\n  {}  ({} sessions{inside}{})", tilde(&c.dir), c.sessions(), who(&c.by_group())));
        let several = c.units.len() > 1;
        if several {
            let mut inner: Vec<&Unit> = c.units.iter().collect();
            inner.sort_by_key(|u| std::cmp::Reverse(u.sessions));
            let shown: Vec<String> = inner
                .iter()
                .take(6)
                .map(|u| {
                    format!(
                        "{} {}",
                        u.dir
                            .strip_prefix(&c.dir)
                            .map(|p| p.display().to_string())
                            .ok()
                            .filter(|p| !p.is_empty())
                            .unwrap_or_else(|| "(itself)".into()),
                        u.sessions
                    )
                })
                .collect();
            let more = if inner.len() > 6 { format!(", +{} more", inner.len() - 6) } else { String::new() };
            io.say(&format!("    {}{more}", shown.join(", ")));
        }
        let hint = if several { "name, n = leave unread, each = ask per folder" } else { "name, n = leave unread" };
        let answer = io.dream(&format!("    Dream ({hint})"), &suggestion, &["n", "each"])?;
        match answer.as_str() {
            "n" => {}
            "each" if several => {
                for u in &c.units {
                    let s = dream_of(&top_group(&u.by_group));
                    let q = format!("      {}  ({} sessions) dream (n = leave unread)", tilde(&u.dir), u.sessions);
                    let a = io.dream(&q, &s, &["n"])?;
                    if a != "n" {
                        marks.insert(u.dir.clone(), a);
                    }
                }
            }
            name => {
                marks.insert(c.dir.clone(), name.to_string());
            }
        }
    }
    if let Some(u) = at_home.first() {
        let who = if groups.len() > 1 { format!("; {}", counts(&u.by_group, &accounts_of)) } else { String::new() };
        io.say(&format!(
            "\n  ~  ({} sessions started in your home folder itself{who})\n    A file here also covers every folder below it that has no file of its own.",
            u.sessions
        ));
        let a = io.dream("    Dream (name, n = leave unread)", "n", &["n"])?;
        if a != "n" {
            marks.insert(home_dir.clone(), a);
        }
    }
    if gone > 0 {
        io.say(&format!("\n  {gone} session(s) are from folders that no longer exist; they stay unread."));
    }

    // 3. Keep account sets apart?
    let mut exclusions: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if groups.len() > 1 {
        io.say("\n3. Keep the accounts apart");
        for (g, dream) in &names {
            let others: Vec<String> =
                cfg.accounts.iter().filter(|s| sets[&s.name] != *g).map(|s| s.name.clone()).collect();
            io.say(&format!("  {dream} would never take sessions of {}", others.join(", ")));
            exclusions.insert(dream.clone(), others);
        }
        if !io.confirm("  Set this up (exclude_sources in the config)?", true)? {
            exclusions.clear();
        }
    }

    // 4. Write.
    let step = if groups.len() > 1 { 4 } else { 3 };
    io.say(&format!("\n{step}. Plan"));
    if marks.is_empty() && exclusions.is_empty() {
        io.say("  Nothing to write. Mark a folder any time with: dreamer mark <dream>");
        return Ok(());
    }
    for (dir, dream) in &marks {
        io.say(&format!("  write {}/{}   dream = \"{dream}\"", tilde(dir), local::FILE_NAME));
    }
    if !exclusions.is_empty() {
        io.say(&format!(
            "  write {}   exclude_sources for {}",
            tilde(config_path),
            exclusions.keys().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    if !io.confirm("  Write these files?", true)? {
        io.say("  Nothing written.");
        return Ok(());
    }
    for (dir, dream) in &marks {
        let l = Local { dream: Some(Dreams::One(dream.clone())), ..Default::default() };
        match local::write_file(dir, &l) {
            Ok(path) => io.say(&format!("  wrote {}", tilde(&path))),
            Err(e) => io.say(&format!("  skipped {}: {e:#}", tilde(dir))),
        }
    }
    if !exclusions.is_empty() {
        write_exclusions(cfg, config_path, &exclusions, io)?;
    }

    // 5. Point the agents at their dream.
    io.say(&format!("\n{}. Tell the agents", step + 1));
    let used: BTreeSet<&String> = marks.values().collect();
    for (g, dream) in names.iter().filter(|(_, d)| used.contains(d)) {
        let accounts: Vec<String> = if groups.len() > 1 {
            accounts_of[g].clone()
        } else {
            cfg.accounts.iter().map(|s| s.name.clone()).collect()
        };
        let targets = link::targets(cfg, &accounts)?;
        let files = targets.iter().map(|t| tilde(&t.file)).collect::<Vec<_>>().join(", ");
        if io.confirm(&format!("  Add a note to {files} so these agents read the dream \"{dream}\"?"), true)? {
            for line in link::apply(dream, &cfg.dreams_dir().join(dream), &targets, false)? {
                io.say(&format!("    {line}"));
            }
        }
    }

    let relisted = sessions::list(cfg)?;
    let to_read = relisted.iter().filter(|m| m.is_read()).count();
    io.say(&format!(
        "\nDone. {to_read} session(s) will be read.\n  dreamer scan            see them\n  dreamer dream           build the dreams (one LLM call per session, then one per topic)\n  dreamer mark <dream>    mark another folder later"
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(dir: &str, groups: &[(&str, usize)]) -> Unit {
        Unit {
            dir: PathBuf::from(dir),
            sessions: groups.iter().map(|g| g.1).sum(),
            by_group: groups.iter().map(|(g, n)| (g.to_string(), *n)).collect(),
        }
    }

    #[test]
    fn accounts_group_by_their_suffix() {
        assert_eq!(account_group("claude"), "");
        assert_eq!(account_group("codex"), "");
        assert_eq!(account_group("claude-work"), "work");
        assert_eq!(account_group("codex_Work"), "work");
        assert_eq!(account_group("claude.client a"), "client-a");
        assert_eq!(account_group("team"), "team");
        assert_eq!(account_group("claudette"), "claudette");
    }

    fn acct(name: &str, email: Option<&str>) -> Acct {
        Acct { name: name.into(), login: email.map(|e| format!("id-{e}")), email: email.map(String::from) }
    }

    fn sets_and_names(accounts: &[Acct]) -> Vec<(String, String, String)> {
        let sets = account_sets(accounts);
        let names = suggest_dreams(accounts, &sets);
        accounts.iter().map(|a| (a.name.clone(), sets[&a.name].clone(), names[&sets[&a.name]].clone())).collect()
    }

    fn row(a: &str, set: &str, dream: &str) -> (String, String, String) {
        (a.into(), set.into(), dream.into())
    }

    #[test]
    fn one_set_gets_the_default_dream() {
        let got = sets_and_names(&[acct("claude", Some("sam@acme-corp.com")), acct("codex", None)]);
        assert_eq!(got, [row("claude", "", "default"), row("codex", "", "default")]);
        assert_eq!(sets_and_names(&[acct("claude-work", None)]), [row("claude-work", "work", "work")]);
    }

    #[test]
    fn folders_with_different_logins_are_different_sets() {
        // The plain account is named after its login's domain, not guessed to be work or private.
        let got = sets_and_names(&[
            acct("claude", Some("sam@acme-corp.com")),
            acct("claude-lab-home", Some("sam@family.example")),
            acct("claude-home", Some("sam@gmail.com")),
            acct("claude-home-api", None),
            acct("codex", None),
        ]);
        assert_eq!(
            got,
            [
                row("claude", "", "acme-corp"),
                row("claude-lab-home", "lab-home", "lab-home"),
                row("claude-home", "home", "home"),
                row("claude-home-api", "home-api", "home-api"),
                row("codex", "", "acme-corp"),
            ]
        );
    }

    #[test]
    fn folders_with_the_same_login_are_one_set() {
        let got = sets_and_names(&[
            acct("claude", Some("sam@acme-corp.com")),
            acct("claude-lab-home", Some("sam@family.example")),
            acct("claude-home", Some("sam@family.example")),
            acct("claude-home-api", None),
            acct("codex-home", None),
        ]);
        assert_eq!(
            got,
            [
                row("claude", "", "acme-corp"),
                row("claude-lab-home", "home", "home"),
                row("claude-home", "home", "home"),
                row("claude-home-api", "home-api", "home-api"),
                row("codex-home", "home", "home"),
            ]
        );
    }

    #[test]
    fn names_from_logins() {
        assert_eq!(domain_name("sam@acme-corp.com").as_deref(), Some("acme-corp"));
        assert_eq!(domain_name("sam@mail.acme.co.uk").as_deref(), Some("acme"));
        assert_eq!(domain_name("sam@gmail.com").as_deref(), Some("personal"));
        assert_eq!(domain_name("nonsense"), None);
        // Two plain-looking sets never get the same suggestion.
        let got = sets_and_names(&[acct("claude", Some("a@work.example")), acct("claude-work", Some("b@x.example"))]);
        assert_eq!(got, [row("claude", "", "work-2"), row("claude-work", "work", "work")]);
        assert_eq!(account_group("claude-home-api"), "home-api");
        assert_eq!(account_group("claude-lab-home"), "lab-home");
    }

    #[test]
    fn folders_with_one_parent_and_account_are_offered_as_the_parent() {
        let c = candidates(
            vec![
                unit("/home/u/src/app", &[("", 5)]),
                unit("/home/u/src/tool", &[("", 2)]),
                unit("/home/u/src/tool/vendor/x", &[("", 1)]),
                unit("/home/u/jobs/a", &[("work", 4)]),
                unit("/home/u/jobs/b", &[("work", 2), ("", 1)]),
                unit("/home/u/notes", &[("", 3)]),
            ],
            Path::new("/home/u"),
        );
        let got: Vec<(String, usize, usize, String)> =
            c.iter().map(|c| (c.dir.display().to_string(), c.sessions(), c.units.len(), c.group())).collect();
        assert_eq!(
            got,
            [
                ("/home/u/src".to_string(), 8, 3, String::new()),
                ("/home/u/jobs".to_string(), 7, 2, "work".to_string()),
                ("/home/u/notes".to_string(), 3, 1, String::new()),
            ]
        );
    }

    #[test]
    fn mixed_parents_are_offered_per_folder_and_home_is_never_a_parent() {
        let c = candidates(
            vec![
                unit("/home/u/src/mine", &[("", 3)]),
                unit("/home/u/src/client", &[("work", 2)]),
                unit("/home/u/a", &[("", 1)]),
                unit("/home/u/b", &[("", 1)]),
            ],
            Path::new("/home/u"),
        );
        let dirs: Vec<String> = c.iter().map(|c| c.dir.display().to_string()).collect();
        assert_eq!(dirs, ["/home/u/src/mine", "/home/u/src/client", "/home/u/a", "/home/u/b"]);
    }

    #[test]
    fn a_workspace_folder_takes_in_what_is_below_it() {
        // Sessions started in the workspace folder itself, in repositories below it, and one level deeper.
        let c = candidates(
            vec![
                unit("/srv/code", &[("", 6)]),
                unit("/srv/code/app", &[("", 4)]),
                unit("/srv/code/site", &[("", 2)]),
                unit("/srv/code/group/x", &[("", 3)]),
                unit("/srv/code/group/y", &[("", 1)]),
            ],
            Path::new("/home/u"),
        );
        assert_eq!(c.len(), 1);
        assert_eq!(
            (c[0].dir.display().to_string(), c[0].sessions(), c[0].units.len()),
            ("/srv/code".to_string(), 16, 5)
        );
    }

    #[test]
    fn prompts_take_defaults_and_reject_bad_names() {
        let mut out = Vec::new();
        let mut input = std::io::Cursor::new("my dream\nwork\n\n");
        let io = &mut Io { input: &mut input, out: &mut out, yes: false };
        assert_eq!(io.dream("Dream", "personal", &["n"]).unwrap(), "work");
        assert_eq!(io.ask("Again", "x").unwrap(), "x");
        assert!(io.confirm("At the end of input", true).is_err(), "no silent yes when the input ends");
        let mut none = std::io::Cursor::new("");
        let io = &mut Io { input: &mut none, out: &mut out, yes: true };
        assert_eq!(io.dream("Dream", "personal", &[]).unwrap(), "personal");
    }
}
