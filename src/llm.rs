//! The LLM is any command that reads a prompt on stdin and answers on stdout.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Run the command in `cwd` (dreamer's own directory, so its runs are never read back as sessions).
pub fn run(cmd: &[String], prompt: &str, cwd: &Path, timeout: Duration) -> Result<String> {
    let (prog, args) = cmd.split_first().context("llm.command is empty")?;
    std::fs::create_dir_all(cwd)?;
    let mut child = Command::new(prog)
        .args(args)
        .current_dir(cwd)
        .env("DREAMER_LLM", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {prog}"))?;
    let mut stdin = child.stdin.take().unwrap();
    let input = prompt.to_owned();
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let mut so = child.stdout.take().unwrap();
    let out = thread::spawn(move || {
        let mut s = String::new();
        let _ = so.read_to_string(&mut s);
        s
    });
    let mut se = child.stderr.take().unwrap();
    let err = thread::spawn(move || {
        let mut s = String::new();
        let _ = se.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{prog} timed out after {}s", timeout.as_secs());
        }
        thread::sleep(Duration::from_millis(100));
    };
    let _ = writer.join();
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    if !status.success() {
        let msg: String = format!("{} {}", stderr.trim(), stdout.trim()).chars().take(600).collect();
        bail!("{prog} failed ({status}): {msg}");
    }
    Ok(stdout)
}

/// The JSON object in an answer, also when wrapped in prose or a code fence.
pub fn extract_json(s: &str) -> Result<Value> {
    let start = s.find('{').context("no JSON object in the answer")?;
    let end = s.rfind('}').context("no JSON object in the answer")?;
    if end < start {
        bail!("no JSON object in the answer");
    }
    serde_json::from_str(&s[start..=end]).context("answer is not valid JSON")
}

/// Strip code fences and a leading `# title` from a Markdown answer.
pub fn clean_markdown(s: &str) -> String {
    let mut t = s.trim();
    if t.starts_with("```") {
        t = t.split_once('\n').map(|x| x.1).unwrap_or("");
        t = t.trim_end().strip_suffix("```").unwrap_or(t);
    }
    let mut t = t.trim().to_string();
    if t.starts_with("# ") {
        t = t.split_once('\n').map(|x| x.1.trim_start().to_string()).unwrap_or_default();
    }
    t.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_in_prose_or_fences() {
        assert_eq!(extract_json("Sure:\n```json\n{\"a\": 1}\n```").unwrap()["a"], 1);
        assert!(extract_json("nothing").is_err());
    }

    #[test]
    fn markdown_cleanup() {
        assert_eq!(clean_markdown("```markdown\n# T\n## Summary\nx\n```"), "## Summary\nx");
        assert_eq!(clean_markdown("## Summary\nx"), "## Summary\nx");
    }

    #[test]
    fn runs_a_command_with_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let out = run(&["cat".into()], "hello", dir.path(), Duration::from_secs(5)).unwrap();
        assert_eq!(out, "hello");
        let err = run(&["false".into()], "", dir.path(), Duration::from_secs(5)).unwrap_err();
        assert!(err.to_string().contains("failed"));
        let err = run(&["sleep".into(), "5".into()], "", dir.path(), Duration::from_millis(200)).unwrap_err();
        assert!(err.to_string().contains("timed out"));
    }
}
