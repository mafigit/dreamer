//! Transcript readers. Each provider turns its own format into a `Session`.

pub mod claude;
pub mod codex;

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Debug)]
pub struct Turn {
    pub role: Role,
    pub text: String,
    pub ts: Option<String>,
}

/// One agent session in a provider-neutral shape.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub provider: String,
    pub id: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub turns: Vec<Turn>,
    /// Raw tool inputs, searched for paths to name the project.
    pub tool_inputs: Vec<String>,
    pub is_subagent: bool,
    /// Filled in by `sessions::load`.
    pub project: String,
}

impl Session {
    pub fn note_time(&mut self, ts: Option<&str>) {
        if let Some(t) = ts {
            if self.started_at.is_none() {
                self.started_at = Some(t.to_string());
            }
            self.ended_at = Some(t.to_string());
        }
    }

    pub fn push(&mut self, role: Role, text: String, ts: Option<&str>) {
        self.turns.push(Turn { role, text, ts: ts.map(String::from) });
    }
}

#[derive(Clone, Debug)]
pub struct SourceRef {
    pub provider: &'static str,
    /// Name of the configured source (account) the file came from.
    pub source: String,
    pub file: PathBuf,
    pub is_subagent: bool,
}

/// All files below `dir` whose name passes `keep`. Missing directories yield nothing.
pub fn walk(dir: &Path, keep: &dyn Fn(&str) -> bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let p = e.path();
        if ft.is_dir() {
            walk(&p, keep, out);
        } else if ft.is_file() && keep(&e.file_name().to_string_lossy()) {
            out.push(p);
        }
    }
}
