//! `.dreamer.toml` says which dream the sessions of a folder belong to. It covers the folder it is
//! in and every folder below; the nearest file wins. Sessions that no file covers are never read.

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
    /// The file this came from.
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

    /// The folder the file is in.
    pub fn dir(&self) -> &Path {
        Path::new(&self.file).parent().unwrap_or(Path::new("/"))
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

/// Looks up `.dreamer.toml` files, reading each folder at most once per run.
#[derive(Default)]
pub struct Finder {
    dirs: HashMap<PathBuf, Option<Local>>,
}

impl Finder {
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
        self.dirs.insert(dir.to_path_buf(), found.clone());
        found
    }

    /// The nearest file in `start` or any folder above it.
    pub fn nearest(&mut self, start: &Path) -> Option<Local> {
        start.ancestors().find_map(|d| self.in_dir(d))
    }

    /// Give a session its `.dreamer.toml` and its project name. Both are looked up on every run,
    /// so a new or changed file takes effect at once.
    pub fn apply(&mut self, m: &mut Meta) {
        m.local = None;
        let Some(cwd) = m.cwd.clone() else {
            m.project = "general".into();
            return;
        };
        let dir = project::session_dir(&cwd, m.focus.as_deref());
        m.local = self.nearest(&dir);
        m.project = match &m.local {
            Some(Local { project: Some(p), .. }) => p.clone(),
            Some(l) => project::name(&dir, Some(l.dir())),
            None => project::name(&dir, None),
        };
    }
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
}
