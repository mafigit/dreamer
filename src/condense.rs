//! A session as compact text for the digest prompt.

use crate::sources::{Role, Session};

struct Limits {
    tool: usize,
    assistant: usize,
    user: usize,
}

const STEPS: [Limits; 3] = [
    Limits { tool: 160, assistant: 1500, user: 3000 },
    Limits { tool: 0, assistant: 1500, user: 3000 },
    Limits { tool: 0, assistant: 400, user: 2000 },
];

fn clip(s: &str, n: usize) -> String {
    let t = s.trim();
    match t.char_indices().nth(n) {
        Some((i, _)) => format!("{} [...]", &t[..i]),
        None => t.to_string(),
    }
}

fn render(s: &Session, l: &Limits) -> Vec<String> {
    let mut lines = Vec::new();
    for t in &s.turns {
        let (max, name) = match t.role {
            Role::User => (l.user, "user"),
            Role::Assistant => (l.assistant, "assistant"),
            Role::Tool => (l.tool, "tool"),
        };
        if max == 0 {
            continue;
        }
        let stamp = match (&t.role, &t.ts) {
            (Role::User, Some(ts)) => format!(" {}", ts.chars().take(16).collect::<String>().replace('T', " ")),
            _ => String::new(),
        };
        lines.push(format!("[{name}{stamp}] {}", clip(&t.text, max)));
    }
    lines
}

pub fn header(s: &Session) -> String {
    format!(
        "title: {}\nprovider: {}  session: {}\ncwd: {}  project: {}\ntime: {} .. {}",
        s.title.as_deref().unwrap_or("(none)"),
        s.provider,
        s.id,
        s.cwd.as_deref().unwrap_or("?"),
        s.project,
        s.started_at.as_deref().unwrap_or("?"),
        s.ended_at.as_deref().unwrap_or("?"),
    )
}

fn total(lines: &[String]) -> usize {
    lines.iter().map(|l| l.len() + 1).sum()
}

/// Drop detail until the text fits `max_chars`: tool lines first, then long assistant text, then
/// turns from the middle (the start says what was asked, the end what came of it).
pub fn condense(s: &Session, max_chars: usize) -> String {
    let mut lines = Vec::new();
    for l in &STEPS {
        lines = render(s, l);
        if total(&lines) <= max_chars {
            return format!("{}\n\n{}", header(s), lines.join("\n"));
        }
    }
    let mut head = Vec::new();
    let mut budget = max_chars as isize;
    let mut i = 0;
    while i < lines.len() && budget > (max_chars as isize) * 7 / 10 {
        budget -= lines[i].len() as isize + 1;
        head.push(lines[i].clone());
        i += 1;
    }
    let mut j = lines.len();
    let mut tail = Vec::new();
    while j > i && budget - (lines[j - 1].len() as isize) > 0 {
        budget -= lines[j - 1].len() as isize + 1;
        tail.push(lines[j - 1].clone());
        j -= 1;
    }
    tail.reverse();
    let omitted = j - i;
    let mut out = head;
    if omitted > 0 {
        out.push(format!("[... {omitted} turns omitted ...]"));
    }
    out.extend(tail);
    format!("{}\n\n{}", header(s), out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::Turn;

    fn session(n: usize, len: usize) -> Session {
        let mut s = Session { provider: "claude".into(), id: "x".into(), project: "p".into(), ..Default::default() };
        for i in 0..n {
            s.turns.push(Turn {
                role: Role::User,
                text: format!("{i} {}", "u".repeat(len)),
                ts: Some("2026-11-26T10:00:00Z".into()),
            });
            s.turns.push(Turn { role: Role::Tool, text: "Bash: ls".into(), ts: None });
            s.turns.push(Turn { role: Role::Assistant, text: "a".repeat(len), ts: None });
        }
        s
    }

    #[test]
    fn small_sessions_keep_everything() {
        let out = condense(&session(2, 10), 10_000);
        assert!(out.contains("[tool] Bash: ls"));
        assert!(out.contains("[user 2026-11-26 10:00] 0 uuuu"));
    }

    #[test]
    fn large_sessions_drop_tools_then_middle() {
        let out = condense(&session(3, 100), 600);
        assert!(!out.contains("[tool]"));
        let out = condense(&session(200, 300), 5_000);
        assert!(out.contains("turns omitted"));
        assert!(out.contains("[user 2026-11-26 10:00] 0 "));
        assert!(out.contains("[user 2026-11-26 10:00] 199 "));
        assert!(out.len() < 5_000 + 400);
    }

    #[test]
    fn clips_on_char_boundaries() {
        assert_eq!(clip("äöüß", 2), "äö [...]");
    }
}
