//! Dreams live in a Git repository, one folder per dream. Every version is a commit with a tag
//! `<dream>/<YYYYMMDD-HHMMSS>`; a rollback restores a folder from an older tag as a new commit,
//! so history is never rewritten.
//!
//! Publishing pushes one dream to its own remote with the dream folder as the repository
//! root, so a machine that gets the work memory never gets the private one. Each commit of
//! the dream is replayed there as one commit (same message, plus a `Dream-Commit:` trailer that
//! records where it came from) and tagged with its time.

use anyhow::{Context, Result, bail};
use std::path::Path;
use std::process::Command;

const README: &str = "# Dreams\n\nMemory distilled from agent transcripts by dreamer, one folder per dream.\n\
Start with `<dream>/AGENTS.md`. Every dream is a commit tagged `<dream>/<time>`;\n\
`dreamer history <dream>` lists them and `dreamer rollback <dream> <tag>` restores one.\n";

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir);
    // Commit as dreamer when the machine has no Git identity.
    if matches!(args.first(), Some(&"commit") | Some(&"commit-tree")) && !has_identity(dir) {
        cmd.args(["-c", "user.name=dreamer", "-c", "user.email=dreamer@localhost"]);
    }
    let out = cmd.args(args).output().context("running git")?;
    if !out.status.success() {
        bail!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn has_identity(dir: &Path) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["config", "user.email"])
        .output()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

pub fn ensure_repo(dir: &Path) -> Result<()> {
    if dir.join(".git").exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    git(dir, &["init", "-q", "-b", "main"])?;
    std::fs::write(dir.join("README.md"), README)?;
    git(dir, &["add", "README.md"])?;
    git(dir, &["commit", "-q", "-m", "Start the dreams repository"])?;
    Ok(())
}

fn stamp() -> String {
    chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string()
}

fn tag_for(dir: &Path, dream: &str) -> Result<String> {
    let base = format!("{dream}/{}", stamp());
    let mut tag = base.clone();
    let mut n = 1;
    while git(dir, &["rev-parse", "-q", "--verify", &format!("refs/tags/{tag}")]).is_ok() {
        n += 1;
        tag = format!("{base}-{n}");
    }
    Ok(tag)
}

/// Commit the dream folder and tag it. `None` when nothing changed.
pub fn commit(dir: &Path, dream: &str, message: &str) -> Result<Option<String>> {
    git(dir, &["add", "-A", "--", dream])?;
    let staged = Command::new("git").arg("-C").arg(dir).args(["diff", "--cached", "--quiet", "--", dream]).status()?;
    if staged.success() {
        return Ok(None);
    }
    git(dir, &["commit", "-q", "-m", message, "--", dream])?;
    let tag = tag_for(dir, dream)?;
    git(dir, &["tag", &tag])?;
    Ok(Some(tag))
}

/// Tags of a dream, newest first.
pub fn tags(dir: &Path, dream: &str) -> Result<Vec<String>> {
    let out = git(dir, &["tag", "-l", &format!("{dream}/*"), "--sort=-refname"])?;
    Ok(out.lines().map(String::from).collect())
}

pub fn history(dir: &Path, dream: &str) -> Result<String> {
    git(dir, &["log", "--date=format:%Y-%m-%d %H:%M", "--format=%h  %ad  %s%d", "--decorate=short", "--", dream])
}

/// `~N` means N dreams back (`~1` is the one before the current); anything else is a Git ref.
pub fn resolve(dir: &Path, dream: &str, rev: &str) -> Result<String> {
    if let Some(n) = rev.strip_prefix('~') {
        let n: usize = n.parse().with_context(|| format!("bad ref {rev}"))?;
        let t = tags(dir, dream)?;
        return t.get(n).cloned().with_context(|| format!("{dream} has only {} dream(s)", t.len()));
    }
    Ok(rev.to_string())
}

pub fn diff(dir: &Path, dream: &str, rev: &str, stat: bool) -> Result<String> {
    let r = resolve(dir, dream, rev)?;
    let mut args = vec!["diff", r.as_str(), "HEAD"];
    if stat {
        args.push("--stat");
    }
    args.extend(["--", dream]);
    git(dir, &args)
}

/// Restore the dream folder as it was at `rev`, as a new commit with a new tag.
pub fn rollback(dir: &Path, dream: &str, rev: &str) -> Result<Option<String>> {
    let r = resolve(dir, dream, rev)?;
    git(dir, &["cat-file", "-e", &format!("{r}:{dream}")]).with_context(|| format!("{r} has no folder {dream}"))?;
    git(dir, &["rm", "-r", "-q", "--ignore-unmatch", "--", dream])?;
    git(dir, &["checkout", &r, "--", dream])?;
    commit(dir, dream, &format!("rollback({dream}): restore {r}"))
}

/// Git's well-known empty tree.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

fn published_ref(dream: &str) -> String {
    format!("refs/dreamer/published/{dream}")
}

fn try_git(dir: &Path, args: &[&str]) -> Option<String> {
    git(dir, args).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

#[derive(Debug, Default)]
pub struct Published {
    /// Dream commits replayed in this run.
    pub commits: usize,
    pub tags: Vec<String>,
}

/// Replay the dream's commits since the last publish onto the publish branch and push it
/// with tags. `force` overwrites the remote branch (after the remote was reset or replaced).
pub fn publish(dir: &Path, dream: &str, remote: &str, branch: &str, force: bool) -> Result<Published> {
    let pref = published_ref(dream);
    let mut parent = try_git(dir, &["rev-parse", "-q", "--verify", &pref]);
    // The dream commit the last published commit came from.
    let since = parent
        .as_deref()
        .and_then(|p| try_git(dir, &["log", "-1", "--format=%(trailers:key=Dream-Commit,valueonly)", p]));
    let range = match &since {
        Some(s) => format!("{s}..HEAD"),
        None => "HEAD".to_string(),
    };
    let list = git(dir, &["rev-list", "--reverse", &range, "--", dream])?;
    let mut out = Published::default();
    let mut refspecs = Vec::new();
    for c in list.lines() {
        // A dream that was emptied publishes as an empty tree.
        let tree = try_git(dir, &["rev-parse", "-q", "--verify", &format!("{c}:{dream}")])
            .unwrap_or_else(|| EMPTY_TREE.to_string());
        let parent_tree = parent.as_deref().and_then(|p| try_git(dir, &["rev-parse", &format!("{p}^{{tree}}")]));
        if parent_tree.as_deref() == Some(tree.as_str()) {
            continue;
        }
        let msg = format!("{}\n\nDream-Commit: {c}\n", git(dir, &["log", "-1", "--format=%B", c])?.trim_end());
        let mut args = vec!["commit-tree", tree.as_str()];
        if let Some(p) = &parent {
            args.extend(["-p", p.as_str()]);
        }
        args.extend(["-m", msg.as_str()]);
        let new = git(dir, &args)?.trim().to_string();
        for tag in git(dir, &["tag", "--points-at", c, "-l", &format!("{dream}/*")])?.lines() {
            let name = tag.trim_start_matches(&format!("{dream}/")).to_string();
            refspecs.push(format!("{new}:refs/tags/{name}"));
            out.tags.push(name);
        }
        parent = Some(new);
        out.commits += 1;
    }
    let Some(head) = parent else { return Ok(out) };
    let mut push = vec!["push".to_string(), "-q".to_string()];
    if force {
        push.push("--force".into());
    }
    push.push(remote.to_string());
    push.push(format!("{head}:refs/heads/{branch}"));
    push.extend(refspecs);
    let args: Vec<&str> = push.iter().map(String::as_str).collect();
    git(dir, &args).context("push rejected; if the remote was reset on purpose, publish with --force")?;
    git(dir, &["update-ref", &pref, &head])?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_tag_and_rollback() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        ensure_repo(dir).unwrap();
        std::fs::create_dir_all(dir.join("work")).unwrap();
        std::fs::write(dir.join("work/AGENTS.md"), "one").unwrap();
        let t1 = commit(dir, "work", "dream 1").unwrap().unwrap();
        assert!(commit(dir, "work", "nothing").unwrap().is_none());
        std::fs::write(dir.join("work/AGENTS.md"), "two").unwrap();
        std::fs::write(dir.join("work/extra.md"), "x").unwrap();
        let t2 = commit(dir, "work", "dream 2").unwrap().unwrap();
        assert_ne!(t1, t2);
        assert_eq!(resolve(dir, "work", "~1").unwrap(), t1);
        assert!(diff(dir, "work", &t1, true).unwrap().contains("extra.md"));
        rollback(dir, "work", "~1").unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("work/AGENTS.md")).unwrap(), "one");
        assert!(!dir.join("work/extra.md").exists());
        assert!(history(dir, "work").unwrap().contains("rollback(work)"));
        assert_eq!(tags(dir, "work").unwrap().len(), 3);
    }

    #[test]
    fn publish_replays_a_dream_onto_its_own_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("dreams");
        let bare = tmp.path().join("work.git");
        Command::new("git").args(["init", "-q", "--bare", "-b", "main"]).arg(&bare).status().unwrap();
        let remote = bare.to_str().unwrap();
        ensure_repo(&dir).unwrap();
        for (p, text) in [("work", "w1"), ("private", "p1")] {
            std::fs::create_dir_all(dir.join(p)).unwrap();
            std::fs::write(dir.join(p).join("AGENTS.md"), text).unwrap();
            commit(&dir, p, &format!("dream({p}): 1")).unwrap();
        }
        let first = publish(&dir, "work", remote, "main", false).unwrap();
        assert_eq!(first.commits, 1);
        assert_eq!(first.tags.len(), 1);
        // Only the work folder, at the root.
        let files = git(&bare, &["ls-tree", "--name-only", "main"]).unwrap();
        assert_eq!(files.trim(), "AGENTS.md");
        assert_eq!(git(&bare, &["show", "main:AGENTS.md"]).unwrap(), "w1");

        std::fs::write(dir.join("work/AGENTS.md"), "w2").unwrap();
        commit(&dir, "work", "dream(work): 2").unwrap();
        std::fs::write(dir.join("private/AGENTS.md"), "p2").unwrap();
        commit(&dir, "private", "dream(private): 2").unwrap();
        rollback(&dir, "work", "~1").unwrap();
        let next = publish(&dir, "work", remote, "main", false).unwrap();
        assert_eq!(next.commits, 2, "dream 2 and the rollback; the private dream is not replayed");
        let log = git(&bare, &["log", "--format=%s", "main"]).unwrap();
        let subjects: Vec<&str> = log.lines().collect();
        assert!(subjects[0].starts_with("rollback(work): restore work/"), "{log}");
        assert_eq!(subjects[1..], ["dream(work): 2", "dream(work): 1"]);
        assert_eq!(git(&bare, &["show", "main:AGENTS.md"]).unwrap(), "w1");
        assert_eq!(publish(&dir, "work", remote, "main", false).unwrap().commits, 0);
        assert_eq!(git(&bare, &["tag"]).unwrap().lines().count(), 3);
    }
}
