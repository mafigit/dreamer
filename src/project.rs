//! Which folder and project a session belongs to, without any configuration: the Git repository
//! it ran in, or the folder its tools worked in when it was started above the repositories.

use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

static PATH_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"~?(?:/[\w.@+-]+){2,}").unwrap());

/// Subfolders that are never a session's focus.
const IGNORE: [&str; 6] = ["tools", "bin", "tmp", "scratch", "node_modules", "target"];

/// Absolute paths mentioned in a string (tool inputs, commands).
pub fn extract_paths(text: &str) -> Vec<String> {
    PATH_RE.find_iter(text).map(|m| m.as_str().to_string()).collect()
}

/// The subfolder of `cwd` that the tools touched most (at least two distinct paths). A session
/// started in `~/src` that worked in `~/src/app` has the focus `app`.
pub fn focus(cwd: &str, paths: &[String]) -> Option<String> {
    let prefix = format!("{}/", cwd.trim_end_matches('/'));
    let distinct: HashSet<&String> = paths.iter().collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for p in distinct {
        let Some(child) = p.strip_prefix(&prefix).and_then(|rest| rest.split('/').next()) else { continue };
        if child.is_empty() || child.starts_with('.') || IGNORE.contains(&child) {
            continue;
        }
        *counts.entry(child).or_default() += 1;
    }
    let mut top: Vec<(&str, usize)> = counts.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    top.first().filter(|(_, n)| *n >= 2).map(|(name, _)| name.to_string())
}

/// The nearest folder at or above `dir` that has a `.git`.
pub fn git_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

/// The main checkout of the linked worktree `dir` is in: its `.git` is a file that points into
/// `<main>/.git/worktrees/<name>`. `None` for a main checkout or a folder outside Git.
pub fn main_repo(dir: &Path) -> Option<PathBuf> {
    let root = git_root(dir)?;
    let text = std::fs::read_to_string(root.join(".git")).ok()?;
    let gitdir = text.lines().find_map(|l| l.trim().strip_prefix("gitdir:"))?.trim();
    let (main, _) = gitdir.split_once("/.git/worktrees/")?;
    // Newer Git can write the path relative to the worktree.
    let main = root.join(main);
    Some(main.canonicalize().unwrap_or(main)).filter(|m| *m != root)
}

/// The name of the repository `dir` is in. A linked worktree has the name of its main
/// repository, so all worktrees are one project.
pub fn git_project(dir: &Path) -> Option<String> {
    let root = main_repo(dir).or_else(|| git_root(dir))?;
    root.file_name().map(|n| n.to_string_lossy().into_owned())
}

/// The folder a session belongs to: its cwd, or its focus when the cwd is not inside a repository.
pub fn session_dir(cwd: &str, focus: Option<&str>) -> PathBuf {
    let cwd = Path::new(cwd);
    if git_root(cwd).is_none() {
        if let Some(sub) = focus.map(|f| cwd.join(f)).filter(|p| p.is_dir()) {
            return sub;
        }
    }
    cwd.to_path_buf()
}

/// The project of a session in `dir`: its repository; else the first folder below the one that
/// holds the `.dreamer.toml` (`marker`); else "general", which dreams file under a category.
pub fn name(dir: &Path, marker: Option<&Path>) -> String {
    if let Some(n) = git_project(dir) {
        return n;
    }
    marker
        .and_then(|m| dir.strip_prefix(m).ok())
        .and_then(|rest| rest.components().next())
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .unwrap_or_else(|| "general".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_from_commands() {
        let p = extract_paths(r#"{"command":"cd /src/acme-app && cat ~/x/y.md"}"#);
        assert_eq!(p, vec!["/src/acme-app", "~/x/y.md"]);
    }

    #[test]
    fn focus_is_the_most_touched_subfolder() {
        let paths: Vec<String> = [
            "/src/acme-app/a",
            "/src/acme-app/b",
            "/src/notes/x",
            "/src/tools/1",
            "/src/tools/2",
            "/src/tools/3",
            "/other/x",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(focus("/src", &paths).as_deref(), Some("acme-app"));
        assert_eq!(focus("/src", &paths[2..]), None, "one path is not enough, tools/ is ignored");
        let twice: Vec<String> = ["/src/notes/x", "/src/notes/x"].map(String::from).to_vec();
        assert_eq!(focus("/src", &twice), None, "the same path twice counts once");
    }

    #[test]
    fn projects_come_from_repositories_and_markers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for d in ["src/app/.git", "src/app/crates/core", "src/loose/sub", "src/app/.git/worktrees/wt"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let marker = root.join("src");
        assert_eq!(name(&root.join("src/app/crates/core"), Some(&marker)), "app");
        assert_eq!(name(&root.join("src/loose/sub"), Some(&marker)), "loose");
        assert_eq!(name(&marker, Some(&marker)), "general");
        assert_eq!(name(&root.join("src/loose"), None), "general");

        // A linked worktree is the same project as its main repository, also with a relative path.
        let wt = root.join("worktrees/feature-x");
        std::fs::create_dir_all(wt.join("sub")).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}/src/app/.git/worktrees/wt\n", root.display())).unwrap();
        assert_eq!(name(&wt.join("sub"), None), "app");
        assert_eq!(main_repo(&wt.join("sub")), Some(root.join("src/app").canonicalize().unwrap()));
        std::fs::write(wt.join(".git"), "gitdir: ../../src/app/.git/worktrees/wt\n").unwrap();
        assert_eq!(name(&wt, None), "app");
        assert_eq!(main_repo(&root.join("src/app/crates/core")), None, "a main checkout is not a worktree");
    }

    #[test]
    fn session_dir_follows_the_focus_outside_repositories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src/app/.git")).unwrap();
        std::fs::create_dir_all(root.join("src/app/docs")).unwrap();
        let src = root.join("src").to_string_lossy().into_owned();
        let app = root.join("src/app").to_string_lossy().into_owned();
        assert_eq!(session_dir(&src, Some("app")), root.join("src/app"));
        assert_eq!(session_dir(&src, Some("gone")), root.join("src"));
        assert_eq!(session_dir(&app, Some("docs")), root.join("src/app"), "inside a repository the cwd stays");
    }
}
