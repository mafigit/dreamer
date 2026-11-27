//! What a topic file keeps, what moves to its archive, and how recent activity fades. Pure.
//!
//! Knowledge (preferences, decisions, facts, procedures, gotchas) does not get vaguer with age:
//! a blurred fact is useless. When a topic has more entries than fit, the ones that the fewest
//! sessions confirmed, and of those the oldest, move word for word into an archive file.
//! Episodes do fade: what was done is listed per session for a month, per month for half a year,
//! and only counted after that.

use chrono::NaiveDate;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

/// Entries a topic file keeps before the least confirmed ones move to the archive.
pub const TOPIC_BULLETS: usize = 40;
/// The same for `user`, which is part of AGENTS.md and so in every agent's context.
pub const USER_BULLETS: usize = 30;
/// Sessions this recent are listed one by one.
const RECENT_DAYS: i64 = 30;
const RECENT_MAX: usize = 12;
/// Sessions this recent are summed up per month; older ones are only counted.
const MONTHLY_DAYS: i64 = 180;

/// Everything after this line in a topic file is written by dreamer on each run and is never
/// given back to the LLM as knowledge to merge.
pub const GENERATED: &str = "<!-- dreamer: generated on each run, not part of the merged knowledge -->";

static SOURCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\w+:[^\s\]]+ (\d{4}-\d{2}-\d{2})\]").unwrap());

#[derive(Clone, Debug, PartialEq)]
pub struct Bullet {
    pub section: String,
    /// The bullet as written, with its continuation lines.
    pub text: String,
}

impl Bullet {
    /// How many sessions the bullet cites: its reinforcement.
    pub fn confirmations(&self) -> usize {
        SOURCE.find_iter(&self.text).count()
    }

    /// The date of the newest session it cites.
    pub fn newest(&self) -> String {
        SOURCE.captures_iter(&self.text).map(|c| c[1].to_string()).max().unwrap_or_default()
    }

    /// The statement without its sources, for telling the same entry in two places.
    pub fn key(&self) -> String {
        let bare = SOURCE.replace_all(&self.text, "");
        bare.trim_start_matches(['-', '*', ' ']).split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    /// The heading without `## `; empty for text before the first heading.
    pub name: String,
    /// Text that is not a bullet, e.g. the summary.
    pub prose: String,
    pub bullets: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub sections: Vec<Section>,
}

impl Doc {
    pub fn bullets(&self) -> Vec<Bullet> {
        self.sections
            .iter()
            .flat_map(|s| s.bullets.iter().map(|b| Bullet { section: s.name.clone(), text: b.clone() }))
            .collect()
    }

    pub fn count(&self) -> usize {
        self.sections.iter().map(|s| s.bullets.len()).sum()
    }
}

/// The merged knowledge of a topic body: what is above the generated part.
pub fn knowledge_of(body: &str) -> &str {
    body.split(GENERATED).next().unwrap_or("").trim()
}

pub fn parse(body: &str) -> Doc {
    let mut sections = vec![Section::default()];
    let mut in_bullet = false;
    for line in body.lines() {
        let cur = sections.last_mut().expect("at least one section");
        if let Some(name) = line.strip_prefix("## ") {
            sections.push(Section { name: name.trim().to_string(), ..Default::default() });
            in_bullet = false;
        } else if line.starts_with("- ") || line.starts_with("* ") {
            cur.bullets.push(line.trim_end().to_string());
            in_bullet = true;
        } else if line.trim().is_empty() {
            in_bullet = false;
        } else if in_bullet && line.starts_with([' ', '\t']) {
            let last = cur.bullets.last_mut().expect("a bullet is open");
            last.push('\n');
            last.push_str(line.trim_end());
        } else {
            if !cur.prose.is_empty() {
                cur.prose.push('\n');
            }
            cur.prose.push_str(line.trim_end());
            in_bullet = false;
        }
    }
    Doc { sections }
}

pub fn render(doc: &Doc) -> String {
    let mut parts = Vec::new();
    for s in doc.sections.iter().filter(|s| !s.prose.is_empty() || !s.bullets.is_empty()) {
        let mut part = String::new();
        if !s.name.is_empty() {
            part.push_str(&format!("## {}\n", s.name));
        }
        if !s.prose.is_empty() {
            part.push_str(&s.prose);
            part.push('\n');
        }
        if !s.bullets.is_empty() {
            part.push_str(&s.bullets.join("\n"));
            part.push('\n');
        }
        parts.push(part.trim_end().to_string());
    }
    parts.join("\n\n")
}

/// Keep at most `limit` bullets. The ones to go are those the fewest sessions confirmed; among
/// equals the ones not confirmed for longest, then the later ones in the file. They are returned
/// unchanged, in file order.
pub fn split(mut doc: Doc, limit: usize) -> (Doc, Vec<Bullet>) {
    let total = doc.count();
    if total <= limit {
        return (doc, Vec::new());
    }
    let mut ranked: Vec<(usize, String, usize, usize, usize)> = Vec::new();
    let mut position = 0;
    for (si, s) in doc.sections.iter().enumerate() {
        for (bi, text) in s.bullets.iter().enumerate() {
            let b = Bullet { section: s.name.clone(), text: text.clone() };
            ranked.push((b.confirmations(), b.newest(), position, si, bi));
            position += 1;
        }
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(b.2.cmp(&a.2)));
    let go: BTreeSet<(usize, usize)> = ranked.iter().take(total - limit).map(|r| (r.3, r.4)).collect();
    let mut moved = Vec::new();
    for (si, s) in doc.sections.iter_mut().enumerate() {
        let mut keep = Vec::new();
        for (bi, text) in std::mem::take(&mut s.bullets).into_iter().enumerate() {
            if go.contains(&(si, bi)) {
                moved.push(Bullet { section: s.name.clone(), text });
            } else {
                keep.push(text);
            }
        }
        s.bullets = keep;
    }
    (doc, moved)
}

/// The archive after this run: what was in it plus what moved now, without entries that are
/// (again) in the main file and without repeats.
pub fn archive(existing: &Doc, moved: &[Bullet], main: &Doc) -> Doc {
    let in_main: BTreeSet<String> = main.bullets().iter().map(Bullet::key).collect();
    let mut seen = BTreeSet::new();
    let mut by_section: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for b in existing.bullets().iter().chain(moved.iter()) {
        let key = b.key();
        if in_main.contains(&key) || !seen.insert(key) {
            continue;
        }
        if !order.contains(&b.section) {
            order.push(b.section.clone());
        }
        by_section.entry(b.section.clone()).or_default().push(b.text.clone());
    }
    // The order sections have in the main file, then any others as they came.
    let mut names: Vec<String> = main.sections.iter().map(|s| s.name.clone()).filter(|n| order.contains(n)).collect();
    names.extend(order.iter().filter(|n| !names.contains(n)).cloned().collect::<Vec<_>>());
    Doc {
        sections: names
            .into_iter()
            .map(|name| Section { bullets: by_section.remove(&name).unwrap_or_default(), name, prose: String::new() })
            .collect(),
    }
}

/// One session, as the activity list shows it.
#[derive(Clone, Debug)]
pub struct Activity {
    pub date: String,
    pub title: String,
    pub summary: String,
    pub short_ref: String,
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What was done on a topic, in less detail the longer ago it was. `today` is the date of the
/// newest session of the whole dream, not the clock: the text only changes when there is news.
pub fn activity(sessions: &[Activity], today: &str) -> String {
    let Ok(today) = NaiveDate::parse_from_str(today, "%Y-%m-%d") else { return String::new() };
    let mut dated: Vec<(i64, &Activity)> = sessions
        .iter()
        .filter_map(|a| Some(((today - NaiveDate::parse_from_str(&a.date, "%Y-%m-%d").ok()?).num_days(), a)))
        .collect();
    if dated.is_empty() {
        return String::new();
    }
    dated.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.short_ref.cmp(&a.1.short_ref)));
    let mut lines = Vec::new();
    let recent = dated.iter().filter(|(age, _)| *age <= RECENT_DAYS).take(RECENT_MAX).count();
    for (_, a) in &dated[..recent] {
        let summary = one_line(&a.summary);
        let sep = if summary.is_empty() { "" } else { ": " };
        lines.push(format!("- {} {}{sep}{summary} [{}]", a.date, one_line(&a.title), a.short_ref));
    }
    let mut months: BTreeMap<String, Vec<&Activity>> = BTreeMap::new();
    let mut earlier = 0;
    for (age, a) in &dated[recent..] {
        if *age <= MONTHLY_DAYS {
            months.entry(a.date.chars().take(7).collect()).or_default().push(a);
        } else {
            earlier += 1;
        }
    }
    for (month, list) in months.iter().rev() {
        let titles: Vec<String> = list.iter().take(3).map(|a| one_line(&a.title)).collect();
        let more = if list.len() > 3 { format!("; and {} more", list.len() - 3) } else { String::new() };
        let n = list.len();
        lines.push(format!("- {month}: {n} session{} ({}{more})", if n == 1 { "" } else { "s" }, titles.join("; ")));
    }
    if earlier > 0 {
        lines.push(format!("- Earlier: {earlier} session{}", if earlier == 1 { "" } else { "s" }));
    }
    format!("## Recent activity\n\n{}", lines.join("\n"))
}

/// The generated end of a topic file: where the archive is, and the recent activity.
pub fn tail(slug: &str, archived: usize, activity: &str) -> String {
    let mut parts = Vec::new();
    if archived > 0 {
        parts.push(format!(
            "## Archive\n\n{archived} older {} that fewer sessions confirmed {} in [{slug}.archive.md]({slug}.archive.md), word for word. Read it when this file does not answer a question.",
            if archived == 1 { "entry" } else { "entries" },
            if archived == 1 { "is" } else { "are" }
        ));
    }
    if !activity.is_empty() {
        parts.push(activity.to_string());
    }
    if parts.is_empty() { String::new() } else { format!("{GENERATED}\n\n{}", parts.join("\n\n")) }
}

/// The body of `<topic>.archive.md`.
pub fn archive_body(slug: &str, doc: &Doc) -> String {
    format!(
        "Entries moved here word for word from [{slug}.md]({slug}.md) to keep it short: the ones that the fewest sessions confirmed, oldest first. They are not wrong for being here.\n\n{}",
        render(doc)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "## Summary\nA web shop. It runs on two hosts.\n\n## Facts\n- Old and single. [claude:aaaaaaaa 2026-01-10]\n- Confirmed thrice. [claude:bbbbbbbb 2026-03-01] [codex:cccccccc 2026-02-01] [claude:dddddddd 2026-01-05]\n- New and single,\n  with a second line. [claude:eeeeeeee 2026-03-02]\n\n## Gotchas\n- Older and single. [claude:ffffffff 2026-01-02]\n- Same age as the first. [claude:gggggggg 2026-01-10]";

    #[test]
    fn parse_and_render_round_trip() {
        let doc = parse(BODY);
        assert_eq!(doc.count(), 5);
        assert_eq!(doc.sections[1].prose, "A web shop. It runs on two hosts.");
        assert_eq!(doc.sections[2].bullets[2], "- New and single,\n  with a second line. [claude:eeeeeeee 2026-03-02]");
        assert_eq!(render(&doc), BODY);
    }

    #[test]
    fn bullets_know_their_sources() {
        let b = &parse(BODY).bullets()[1];
        assert_eq!((b.confirmations(), b.newest().as_str()), (3, "2026-03-01"));
        assert_eq!(b.key(), "confirmed thrice.");
        let none = Bullet { section: "Facts".into(), text: "- No source.".into() };
        assert_eq!((none.confirmations(), none.newest().as_str()), (0, ""));
    }

    #[test]
    fn the_least_confirmed_and_oldest_go_first() {
        let (kept, moved) = split(parse(BODY), 5);
        assert!(moved.is_empty() && kept.count() == 5);

        let (kept, moved) = split(parse(BODY), 2);
        let texts: Vec<&str> = moved.iter().map(|b| b.text.split('.').next().unwrap()).collect();
        // The three single-source entries from January go; the one from March and the one three
        // sessions confirmed stay. They come back in file order.
        assert_eq!(texts, ["- Old and single", "- Older and single", "- Same age as the first"]);
        assert_eq!(moved[1].section, "Gotchas");
        let left: Vec<String> = kept.bullets().iter().map(Bullet::key).collect();
        assert_eq!(left, ["confirmed thrice.", "new and single, with a second line."]);
        // Sections that lost all their bullets are not rendered; the summary stays.
        let text = render(&kept);
        assert!(text.starts_with("## Summary\nA web shop.") && !text.contains("## Gotchas"), "{text}");
    }

    #[test]
    fn the_archive_collects_without_repeats_and_gives_back_what_returned() {
        let (kept, moved) = split(parse(BODY), 2);
        let first = archive(&Doc::default(), &moved, &kept);
        assert_eq!(first.count(), 3);
        assert_eq!(first.sections.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Facts", "Gotchas"]);

        // The same entries moved again are not stored twice.
        assert_eq!(archive(&first, &moved, &kept).count(), 3);

        // An entry that a new session confirmed is in the main file again, so it leaves the archive.
        let mut main = kept.clone();
        main.sections[2]
            .bullets
            .push("- Old and single. [claude:hhhhhhhh 2026-04-01] [claude:aaaaaaaa 2026-01-10]".into());
        let after = archive(&first, &[], &main);
        assert_eq!(
            after.bullets().iter().map(Bullet::key).collect::<Vec<_>>(),
            ["older and single.", "same age as the first."]
        );

        let body = archive_body("shop", &first);
        assert!(body.contains("[shop.md](shop.md)") && body.contains("## Gotchas\n- Older and single."), "{body}");
    }

    fn act(date: &str, title: &str) -> Activity {
        Activity {
            date: date.into(),
            title: title.into(),
            summary: format!("Did {title}."),
            short_ref: format!("claude:{title}"),
        }
    }

    #[test]
    fn activity_fades_with_age() {
        let sessions = [
            act("2026-06-30", "newest"),
            act("2026-06-02", "four-weeks"),
            act("2026-05-20", "may-a"),
            act("2026-05-03", "may-b"),
            act("2026-03-15", "march"),
            act("2025-11-01", "long-ago"),
            act("2025-10-01", "longer-ago"),
        ];
        let text = activity(&sessions, "2026-06-30");
        assert_eq!(
            text,
            "## Recent activity\n\n\
             - 2026-06-30 newest: Did newest. [claude:newest]\n\
             - 2026-06-02 four-weeks: Did four-weeks. [claude:four-weeks]\n\
             - 2026-05: 2 sessions (may-a; may-b)\n\
             - 2026-03: 1 session (march)\n\
             - Earlier: 2 sessions"
        );
        assert_eq!(activity(&[], "2026-06-30"), "");
        // A month with many sessions names three.
        let busy: Vec<Activity> = (1..=5).map(|d| act(&format!("2026-01-0{d}"), &format!("s{d}"))).collect();
        assert!(activity(&busy, "2026-06-01").contains("- 2026-01: 5 sessions (s5; s4; s3; and 2 more)"));
        // More recent sessions than fit are summed up with their month.
        let many: Vec<Activity> = (10..=28).map(|d| act(&format!("2026-06-{d}"), &format!("s{d}"))).collect();
        let text = activity(&many, "2026-06-28");
        assert_eq!(text.lines().filter(|l| l.starts_with("- 2026-06-")).count(), RECENT_MAX);
        assert!(text.contains("- 2026-06: 7 sessions"), "{text}");
    }

    #[test]
    fn the_generated_tail_is_not_knowledge() {
        let t = tail("shop", 3, "## Recent activity\n\n- 2026-06-30 x [claude:x]");
        assert!(
            t.starts_with(GENERATED)
                && t.contains("3 older entries")
                && t.contains("[shop.archive.md](shop.archive.md)")
        );
        assert!(tail("shop", 1, "").contains("1 older entry that fewer sessions confirmed is in"));
        assert_eq!(tail("shop", 0, ""), "");
        let file_body = format!("{BODY}\n\n{t}");
        assert_eq!(knowledge_of(&file_body), BODY);
        assert_eq!(knowledge_of(BODY), BODY);
    }
}
