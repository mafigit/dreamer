//! Finding entries in a dream: which bullets of which topic files answer a query, and picking
//! sections out of a topic. Pure; `mcp.rs` reads the files.

use crate::memory::{self, Bullet};

/// One topic's merged knowledge, as `render::body_of` returns it.
pub struct Source<'a> {
    pub topic: &'a str,
    /// From `<topic>.archive.md` rather than the topic file.
    pub archived: bool,
    pub body: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub topic: String,
    pub section: String,
    /// The bullet as written, with its sources; for prose under a heading the paragraph.
    pub text: String,
    pub archived: bool,
    pub confirmations: usize,
    pub newest: String,
    /// Query terms found, out of all terms.
    pub matched: usize,
    pub score: u32,
}

/// Words too common to tell entries apart.
const STOP: [&str; 24] = [
    "a", "an", "and", "are", "as", "at", "be", "by", "do", "for", "how", "in", "is", "it", "of", "on", "or", "the",
    "to", "was", "what", "when", "where", "with",
];

/// The terms of a query: lowercase words of letters, digits and `._-/:`, without stop words.
pub fn terms(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in query.to_lowercase().split(|c: char| !(c.is_alphanumeric() || "._-/:".contains(c))) {
        let w = w.trim_matches(|c: char| ".:-/".contains(c));
        if w.chars().count() >= 2 && !STOP.contains(&w) && !out.iter().any(|o| o == w) {
            out.push(w.to_string());
        }
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Does `term` occur in `text` as a whole word (not only inside a longer one)?
fn whole_word(text: &str, term: &str) -> bool {
    text.match_indices(term).any(|(i, _)| {
        let before = text[..i].chars().next_back().is_none_or(|c| !is_word_char(c));
        let after = text[i + term.len()..].chars().next().is_none_or(|c| !is_word_char(c));
        before && after
    })
}

/// Score one entry: per term, 2 for a whole word, 1 inside a word, 1 more when the topic or
/// section name has it. Returns (terms matched, score).
fn score(terms: &[String], text: &str, topic: &str, section: &str) -> (usize, u32) {
    let text = text.to_lowercase();
    let names = format!("{} {}", topic.to_lowercase(), section.to_lowercase());
    let mut matched = 0;
    let mut score = 0;
    for t in terms {
        let in_text = text.contains(t.as_str());
        let in_names = names.contains(t.as_str());
        if in_text {
            score += if whole_word(&text, t) { 2 } else { 1 };
        }
        if in_names {
            score += 1;
        }
        if in_text || in_names {
            matched += 1;
        }
    }
    (matched, score)
}

/// Entries that match `query`, best first: most terms matched, then score, then the most
/// confirmed, then the newest; archived entries after equal ones from the topic files. An entry
/// must match at least one term in its own text. At most `limit`.
pub fn search(sources: &[Source], query: &str, limit: usize) -> Vec<Hit> {
    let terms = terms(query);
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for s in sources {
        let doc = memory::parse(s.body);
        let mut entries: Vec<Bullet> = doc.bullets();
        // Prose under a heading (a summary) is an entry too; text before the first heading (an
        // archive's intro) is not.
        let prose = doc.sections.iter().filter(|x| !x.name.is_empty());
        entries.extend(prose.map(|x| Bullet { section: x.name.clone(), text: x.prose.clone() }));
        for b in entries {
            let own = score(&terms, &b.text, "", "").0;
            if own == 0 {
                continue;
            }
            let (matched, score) = score(&terms, &b.text, s.topic, &b.section);
            hits.push(Hit {
                topic: s.topic.to_string(),
                section: b.section.clone(),
                confirmations: b.confirmations(),
                newest: b.newest(),
                text: b.text,
                archived: s.archived,
                matched,
                score,
            });
        }
    }
    hits.sort_by(|a, b| {
        b.matched
            .cmp(&a.matched)
            .then(b.score.cmp(&a.score))
            .then(a.archived.cmp(&b.archived))
            .then(b.confirmations.cmp(&a.confirmations))
            .then(b.newest.cmp(&a.newest))
    });
    hits.truncate(limit);
    hits
}

/// Only the named sections of a topic body (case-insensitive, in file order), or all of it when
/// `wanted` is empty. Also returns the names that are not in the body.
pub fn sections(body: &str, wanted: &[String]) -> (String, Vec<String>) {
    if wanted.is_empty() {
        return (body.to_string(), Vec::new());
    }
    let doc = memory::parse(body);
    let has = |w: &String| doc.sections.iter().any(|s| s.name.eq_ignore_ascii_case(w));
    let missing = wanted.iter().filter(|w| !has(w)).cloned().collect();
    let picked = memory::Doc {
        sections: doc.sections.into_iter().filter(|s| wanted.iter().any(|w| s.name.eq_ignore_ascii_case(w))).collect(),
    };
    (memory::render(&picked), missing)
}

/// The names of the sections in a body, e.g. to say which ones exist.
pub fn section_names(body: &str) -> Vec<String> {
    memory::parse(body).sections.into_iter().map(|s| s.name).filter(|n| !n.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "## Summary\nA web shop on two hosts. Deployed with Ansible.\n\n## Facts\n- The API listens on port 8080. [claude:aaaaaaaa 2026-01-10]\n- Payments go through the payment-gateway service. [claude:bbbbbbbb 2026-03-01] [codex:cccccccc 2026-02-01]\n\n## Gotchas\n- Restarting the gateway drops open carts. [claude:dddddddd 2026-02-02]";
    const ARCHIVE: &str =
        "Entries moved here.\n\n## Facts\n- The API used port 8000 before the move. [claude:eeeeeeee 2025-11-01]";
    const HOME: &str = "## Facts\n- The printer drops off the wifi in power saving. [claude:ffffffff 2026-01-02]";

    fn sources() -> Vec<Source<'static>> {
        vec![
            Source { topic: "shop", archived: false, body: APP },
            Source { topic: "shop", archived: true, body: ARCHIVE },
            Source { topic: "hardware", archived: false, body: HOME },
        ]
    }

    #[test]
    fn terms_drop_stop_words_and_repeats() {
        assert_eq!(terms("What port does the API use? API!"), vec!["port", "does", "api", "use"]);
        assert_eq!(terms("payment-gateway at ~/src/app."), vec!["payment-gateway", "src/app"]);
        assert!(terms("a an the").is_empty());
    }

    #[test]
    fn more_terms_win_and_archive_follows_the_topic_file() {
        let hits = search(&sources(), "api port", 10);
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert!(hits[0].text.contains("8080") && !hits[0].archived);
        assert!(hits[1].text.contains("8000") && hits[1].archived);
        assert_eq!((hits[0].confirmations, hits[0].newest.as_str()), (1, "2026-01-10"));
    }

    #[test]
    fn whole_words_beat_parts_and_names_count_only_with_the_text() {
        assert!(whole_word("the payment-gateway", "gateway") && !whole_word("payments", "payment"));
        let hits = search(&sources(), "gateway", 10);
        assert_eq!(hits.len(), 2);
        assert!(hits[0].text.contains("payment-gateway"), "equal matches: the more confirmed first: {hits:?}");
        let hits = search(&sources(), "cart restarting", 10);
        assert_eq!((hits[0].matched, hits[0].score), (2, 3), "a part of a word counts less: {hits:?}");
        // "shop" is the topic name; entries that say nothing about it in their text are not hits.
        let shop = search(&sources(), "shop", 10);
        assert_eq!(shop.len(), 1);
        assert_eq!(shop[0].section, "Summary");
        assert!(search(&sources(), "printer wifi", 1)[0].topic == "hardware");
        assert!(search(&sources(), "nothing-like-this", 10).is_empty());
        assert!(search(&sources(), "the", 10).is_empty());
    }

    #[test]
    fn prose_of_named_sections_is_searched_but_not_an_archive_intro() {
        let body = "## Facts\nThe deploy runs nightly.\n- A bullet.";
        let src = [Source { topic: "ops", archived: false, body }];
        assert_eq!(search(&src, "nightly", 10).len(), 1);
        assert!(search(&sources(), "moved", 10).is_empty(), "the archive's intro is not an entry");
    }

    #[test]
    fn a_term_in_the_topic_or_section_name_adds_to_the_score() {
        let hits = search(&sources(), "printer hardware", 10);
        assert_eq!((hits[0].matched, hits[0].score), (2, 3), "{hits:?}");
        let hits = search(&sources(), "port facts", 10);
        assert_eq!((hits[0].matched, hits[0].score), (2, 3), "{hits:?}");
    }

    #[test]
    fn sections_are_picked_by_name() {
        let (text, missing) = sections(APP, &["gotchas".into(), "Procedures".into()]);
        assert_eq!(text, "## Gotchas\n- Restarting the gateway drops open carts. [claude:dddddddd 2026-02-02]");
        assert_eq!(missing, vec!["Procedures"]);
        assert_eq!(sections(APP, &[]).0, APP);
        assert_eq!(section_names(APP), vec!["Summary", "Facts", "Gotchas"]);
    }
}

#[cfg(test)]
mod props {
    use super::*;
    use proptest::prelude::*;

    /// Topic bodies made of headings, bullets with sources, and prose, in any mix of words.
    fn body() -> impl Strategy<Value = String> {
        let word =
            prop::sample::select(vec!["api", "port", "8080", "gateway", "Grüße", "ß", "carts", "the", "x-y", "ünï"]);
        let line = (0..4u8, prop::collection::vec(word, 1..6)).prop_map(|(kind, words)| {
            let text = words.join(" ");
            match kind {
                0 => format!("## {text}"),
                1 => format!("- {text} [claude:aaaa1111 2026-01-0{}]", text.len() % 9 + 1),
                2 => format!("  {text}"),
                _ => text,
            }
        });
        prop::collection::vec(line, 0..12).prop_map(|l| l.join("\n"))
    }

    fn query() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop::sample::select(vec!["api", "PORT", "gateway", "grüße", "ẞ", "cart", "the", "zz", "ünï"]),
            0..4,
        )
        .prop_map(|w| w.join(" "))
    }

    proptest! {
        /// Every hit says at least one query term in its own text; there are never more than
        /// `limit`; and they come in rank order.
        #[test]
        fn hits_match_and_are_ranked(a in body(), b in body(), q in query(), limit in 1usize..8) {
            let sources = [
                Source { topic: "one", archived: false, body: &a },
                Source { topic: "one", archived: true, body: &b },
            ];
            let hits = search(&sources, &q, limit);
            prop_assert!(hits.len() <= limit);
            let terms = terms(&q);
            for h in &hits {
                let text = h.text.to_lowercase();
                prop_assert!(terms.iter().any(|t| text.contains(t.as_str())), "{h:?} for {terms:?}");
                prop_assert!(h.matched >= 1 && h.matched <= terms.len());
            }
            for w in hits.windows(2) {
                let key = |h: &Hit| (std::cmp::Reverse(h.matched), std::cmp::Reverse(h.score), h.archived);
                prop_assert!(key(&w[0]) <= key(&w[1]), "{w:?}");
            }
        }

        /// Asking for no section gives the body unchanged; asking for every section gives back
        /// every bullet under a heading.
        #[test]
        fn all_sections_keep_every_bullet(a in body()) {
            prop_assert_eq!(sections(&a, &[]).0, a.clone());
            let names = section_names(&a);
            prop_assume!(!names.is_empty());
            let (picked, missing) = sections(&a, &names);
            prop_assert!(missing.is_empty());
            let want: Vec<String> = memory::parse(&a).sections.into_iter().filter(|s| !s.name.is_empty()).flat_map(|s| s.bullets).collect();
            let got: Vec<String> = memory::parse(&picked).bullets().into_iter().map(|b| b.text).collect();
            prop_assert_eq!(got, want);
        }
    }
}
