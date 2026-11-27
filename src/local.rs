//! Which dream the sessions of a folder belong to. A folder is marked by `dreams.<name>.folders` in
//! the config or by a `.dreamer.toml` in it (which can also say `skip` or `project`). A mark covers
//! the folder and every folder below; the nearest one wins, and in the same folder the file wins.
//! Sessions that nothing covers are never read.

use crate::project;
use crate::sessions::Meta;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = ".dreamer.toml";
/// The dream of a file that names none.
pub const DEFAULT_DREAM: &str = "default";

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum Dreams {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Local {
    /// The dream (or dreams) that take the sessions from here. Default: "default".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dream: Option<Dreams>,
    /// Project name for sessions from here, instead of the repository's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Never read sessions from here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skip: bool,
    /// The `.dreamer.toml` this came from, or the folder when the config lists it.
    #[serde(skip)]
    pub file: String,
}

impl Local {
    pub fn dreams(&self) -> Vec<String> {
        match &self.dream {
            None => vec![DEFAULT_DREAM.to_string()],
            Some(Dreams::One(d)) => vec![d.clone()],
            Some(Dreams::Many(d)) => d.clone(),
        }
    }

    /// A mark from `dreams.<name>.folders` in the config.
    pub fn listed(dir: &Path, dreams: &[String]) -> Local {
        let dream = match dreams {
            [one] => Dreams::One(one.clone()),
            many => Dreams::Many(many.to_vec()),
        };
        Local { dream: Some(dream), file: dir.to_string_lossy().into_owned(), ..Default::default() }
    }

    /// From the config rather than a `.dreamer.toml`.
    pub fn in_config(&self) -> bool {
        Path::new(&self.file).file_name().is_none_or(|n| n != FILE_NAME)
    }

    /// The marked folder.
    pub fn dir(&self) -> &Path {
        let f = Path::new(&self.file);
        if self.in_config() { f } else { f.parent().unwrap_or(Path::new("/")) }
    }

    /// Where the mark is, for people: the file, or the folder and the config key.
    pub fn origin(&self, home: &str) -> String {
        let shown = crate::link::show(Path::new(&self.file), home);
        if self.in_config() { format!("{shown} (config: dreams.{}.folders)", self.dreams().join("/")) } else { shown }
    }
}

pub fn parse(text: &str, file: &Path) -> Result<Local> {
    let mut l: Local =
        toml::from_str(text).with_context(|| format!("parsing {} (keys: dream, project, skip)", file.display()))?;
    for d in l.dreams() {
        if !crate::config::valid_name(&d) {
            bail!("{}: dream \"{d}\": names may only use letters, digits, - and _", file.display());
        }
    }
    l.file = file.to_string_lossy().into_owned();
    Ok(l)
}

/// Write `dir/.dreamer.toml`. An existing file is replaced.
pub fn write_file(dir: &Path, l: &Local) -> Result<PathBuf> {
    let path = dir.join(FILE_NAME);
    let body = toml::to_string(l).context("writing .dreamer.toml")?;
    std::fs::write(&path, format!("# dreamer: where agent sessions started here go.\n{body}"))
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// Looks up the marks, reading each folder at most once per run.
#[derive(Default)]
pub struct Finder {
    dirs: HashMap<PathBuf, Option<Local>>,
    /// Folder -> dreams, from `dreams.<name>.folders` in the config.
    listed: HashMap<PathBuf, Vec<String>>,
}

impl Finder {
    pub fn new(cfg: &crate::config::Config) -> Finder {
        let mut listed = HashMap::new();
        for (dir, dreams) in cfg.folder_marks() {
            // Transcripts may name a folder by its real path (/private/tmp for /tmp).
            if let Ok(real) = dir.canonicalize() {
                listed.entry(real).or_insert_with(|| dreams.clone());
            }
            listed.insert(dir, dreams);
        }
        Finder { dirs: HashMap::new(), listed }
    }

    fn in_dir(&mut self, dir: &Path) -> Option<Local> {
        if let Some(hit) = self.dirs.get(dir) {
            return hit.clone();
        }
        let file = dir.join(FILE_NAME);
        let found = std::fs::read_to_string(&file).ok().and_then(|text| match parse(&text, &file) {
            Ok(l) => Some(l),
            Err(e) => {
                eprintln!("ignoring {e:#}");
                None
            }
        });
        let found = found.or_else(|| self.listed.get(dir).map(|d| Local::listed(dir, d)));
        self.dirs.insert(dir.to_path_buf(), found.clone());
        found
    }

    /// The nearest mark in `start` or any folder above it.
    pub fn nearest(&mut self, start: &Path) -> Option<Local> {
        start.ancestors().find_map(|d| self.in_dir(d))
    }

    /// The mark that applies to `dir`: the nearest one at or above it, else, in a linked worktree,
    /// the one that applies to its main checkout. So a worktree that an agent tool keeps somewhere
    /// else is covered by the repository's mark.
    pub fn for_dir(&mut self, dir: &Path) -> Option<Local> {
        self.nearest(dir).or_else(|| project::main_repo(dir).and_then(|main| self.nearest(&main)))
    }

    /// Give a session its mark and its project name. Both are looked up on every run,
    /// so a new or changed file takes effect at once.
    pub fn apply(&mut self, m: &mut Meta) {
        m.local = None;
        let Some(cwd) = m.cwd.clone() else {
            m.project = "general".into();
            return;
        };
        let dir = project::session_dir(&cwd, m.focus.as_deref());
        m.local = self.for_dir(&dir);
        m.project = match &m.local {
            Some(Local { project: Some(p), .. }) => p.clone(),
            Some(l) => project::name(&dir, Some(l.dir())),
            None => project::name(&dir, None),
        };
    }
}

/// The session's folder no longer exists (e.g. a removed worktree), so its mark and project can no
/// longer be looked up.
pub fn folder_gone(m: &Meta) -> bool {
    let Some(cwd) = m.cwd.as_deref().map(Path::new) else { return false };
    if !cwd.is_dir() {
        return true;
    }
    // A session started above the repositories counts as the subfolder it worked in.
    project::git_root(cwd).is_none() && m.focus.as_deref().is_some_and(|f| !cwd.join(f).is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(cwd: &Path, focus: Option<&str>) -> Meta {
        Meta { cwd: Some(cwd.to_string_lossy().into()), focus: focus.map(String::from), ..Default::default() }
    }

    #[test]
    fn a_file_covers_every_folder_below_and_the_nearest_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let deep = tmp.path().join("src/app/crates/core/src");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(tmp.path().join("src/.dreamer.toml"), "dream = \"work\"\n").unwrap();
        let l = Finder::default().nearest(&deep).unwrap();
        assert_eq!(l.dreams(), ["work"]);
        assert!(l.file.ends_with("src/.dreamer.toml"));
        std::fs::write(tmp.path().join("src/app/.dreamer.toml"), "skip = true\n").unwrap();
        assert!(Finder::default().nearest(&deep).unwrap().skip);
        assert!(Finder::default().nearest(tmp.path()).is_none());
    }

    #[test]
    fn config_folders_mark_too_and_a_file_in_the_same_folder_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for d in ["code/app/.git", "code/private/.git", "code/app/sub/.git"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let r = root.display();
        let cfg: crate::config::Config =
            toml::from_str(&format!("[dreams.work]\nfolders = [\"{r}/code\", \"{r}/code/app/sub\"]\n")).unwrap();
        let mut f = Finder::new(&cfg);

        let mut m = meta(&root.join("code/app"), None);
        f.apply(&mut m);
        let l = m.local.clone().unwrap();
        assert_eq!((l.dreams(), l.in_config(), l.dir()), (vec!["work".to_string()], true, root.join("code").as_path()));
        assert_eq!(m.project, "app");
        assert!(l.origin("/nowhere").ends_with("/code (config: dreams.work.folders)"));

        // A file is for what the config cannot say: skip, a project name.
        std::fs::write(root.join("code/private/.dreamer.toml"), "skip = true\n").unwrap();
        let mut m = meta(&root.join("code/private"), None);
        Finder::new(&cfg).apply(&mut m);
        assert!(m.local.unwrap().skip);
        // Below a skipped folder, a nearer config entry still wins.
        std::fs::write(root.join("code/app/.dreamer.toml"), "skip = true\n").unwrap();
        let mut m = meta(&root.join("code/app/sub"), None);
        Finder::new(&cfg).apply(&mut m);
        assert!(m.is_read());
        // In the same folder, the file wins over the config.
        std::fs::write(root.join("code/app/sub/.dreamer.toml"), "dream = \"other\"\n").unwrap();
        let mut m = meta(&root.join("code/app/sub"), None);
        Finder::new(&cfg).apply(&mut m);
        assert_eq!(m.dreams(), ["other"]);
    }

    #[test]
    fn dream_is_one_name_a_list_or_the_default() {
        let f = Path::new("/x/.dreamer.toml");
        assert_eq!(parse("", f).unwrap().dreams(), ["default"]);
        assert_eq!(parse("dream = \"work\"", f).unwrap().dreams(), ["work"]);
        assert_eq!(parse("dream = [\"work\", \"all\"]", f).unwrap().dreams(), ["work", "all"]);
        assert!(parse("dream = \"my work\"", f).is_err());
        assert!(parse("scope = \"work\"", f).is_err(), "unknown keys are errors");
        let l = Local { dream: Some(Dreams::One("work".into())), ..Default::default() };
        assert_eq!(toml::to_string(&l).unwrap(), "dream = \"work\"\n");
    }

    #[test]
    fn sessions_get_file_and_project() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for d in ["src/app/.git", "src/app/docs", "src/renamed/.git", "elsewhere"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("src/.dreamer.toml"), "dream = \"work\"\n").unwrap();
        std::fs::write(root.join("src/renamed/.dreamer.toml"), "dream = \"work\"\nproject = \"shop\"\n").unwrap();
        let mut f = Finder::default();

        let mut in_repo = meta(&root.join("src/app/docs"), None);
        f.apply(&mut in_repo);
        assert_eq!((in_repo.project.as_str(), in_repo.local.is_some()), ("app", true));

        // Started above the repositories, worked in one of them.
        let mut above = meta(&root.join("src"), Some("app"));
        f.apply(&mut above);
        assert_eq!(above.project, "app");

        let mut no_focus = meta(&root.join("src"), None);
        f.apply(&mut no_focus);
        assert_eq!(no_focus.project, "general");

        let mut named = meta(&root.join("src/renamed"), None);
        f.apply(&mut named);
        assert_eq!(named.project, "shop");

        let mut uncovered = meta(&root.join("elsewhere"), None);
        f.apply(&mut uncovered);
        assert!(uncovered.local.is_none());
    }

    #[test]
    fn a_worktree_elsewhere_uses_its_main_checkouts_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src/app/.git/worktrees/wt")).unwrap();
        std::fs::create_dir_all(root.join("agent-worktrees/app-fix/src")).unwrap();
        std::fs::write(root.join("src/app/.dreamer.toml"), "dream = \"work\"\n").unwrap();
        let wt = root.join("agent-worktrees/app-fix");
        std::fs::write(wt.join(".git"), format!("gitdir: {}/src/app/.git/worktrees/wt\n", root.display())).unwrap();

        let mut m = meta(&wt.join("src"), None);
        Finder::default().apply(&mut m);
        assert_eq!(m.local.as_ref().map(Local::dreams), Some(vec!["work".to_string()]));
        assert_eq!(m.project, "app");

        // A file of its own, or one above it, still wins.
        std::fs::write(wt.join(".dreamer.toml"), "skip = true\n").unwrap();
        let mut m = meta(&wt.join("src"), None);
        Finder::default().apply(&mut m);
        assert!(m.local.unwrap().skip);
    }

    #[test]
    fn gone_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src/app")).unwrap();
        assert!(!folder_gone(&meta(&root.join("src/app"), None)));
        assert!(folder_gone(&meta(&root.join("src/removed"), None)));
        assert!(folder_gone(&meta(&root.join("src"), Some("removed"))), "its focus is gone");
        assert!(!folder_gone(&meta(&root.join("src"), Some("app"))));
        assert!(!folder_gone(&Meta::default()), "no folder recorded: nothing to look up anyway");
    }
}
