//! Do two open tickets name the same repo paths (spec/tickets#assignment)? Tasks that look
//! parallel can share a file; their agents then collide on a rebase or overwrite each other.
//! `assign` warns about it. Pure: the caller reads the bodies and the board rows.
//!
//! The paths of a ticket are the path-like words of its body lines `Scope:` and `Pointers:`.
//! `Guard:` lines are not paths of the work (they name paths that the change must not touch).
//! The bodies are not signed, so the text that this module returns is cut and printable. The
//! judgement is a warning: a false hit costs a line, never a refusal.

use crate::rules::guard::printable;
use crate::rules::text::body_fields;

/// The body lines whose path-like words are the paths of a ticket.
const PATH_LINES: [&str; 2] = ["Scope", "Pointers"];

/// The most lines of hits in a warning; the rest is one `and n more` line.
pub const MAX_LINES: usize = 5;

/// The most characters of a path in a line of the warning.
const MAX_PATH_CHARS: usize = 120;

/// The words that look like a file with an extension but are none.
const NOT_FILES: [&str; 3] = ["e.g", "i.e", "etc"];

/// The repo paths that a ticket body names, each once, in the order of the body. A directory
/// keeps its final `/`. See [`path_of_word`] for what counts as a path.
pub fn paths_of_body(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in PATH_LINES {
        for line in body_fields(body, name) {
            for p in words_of_line(&line).iter().filter_map(|w| path_of_word(w)) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// The words of one line: each backticked span as one word, then the words of the rest of the
/// line, split at white space and at `,` and `;`. A backticked span with a space (a command,
/// a sentence) is left out whole.
fn words_of_line(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = String::new();
    let mut parts = line.split('`');
    if let Some(first) = parts.next() {
        rest.push_str(first);
    }
    let parts: Vec<&str> = parts.collect();
    // `parts` alternates: inside, outside, inside, ... An odd count of backticks leaves the
    // last inside part open; it is plain text then.
    for (i, p) in parts.iter().enumerate() {
        let inside = i % 2 == 0;
        let closed = i + 1 < parts.len();
        if inside && closed {
            if !p.trim().is_empty() && !p.trim().contains(char::is_whitespace) {
                words.push(p.trim().to_string());
            }
            rest.push(' ');
        } else {
            rest.push(' ');
            rest.push_str(p);
        }
    }
    words.extend(
        rest.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .filter(|w| !w.is_empty())
            .map(str::to_string),
    );
    words
}

/// The repo path of one word, or `None` when the word is no path. A path contains `/` or ends
/// in a file extension (`.md`, `.rs`; at least one letter, and a name before the dot).
/// Punctuation around the word goes, and so do bold stars, a leading `./` or `/`. A URL, an issue
/// reference (`#12`, `o/r#12`), an agent name (`a@host`) and a word with a space are no path. A
/// glob keeps the directory before its first wildcard (`src/ops/**` is `src/ops/`); a glob
/// without a directory is no path.
pub fn path_of_word(word: &str) -> Option<String> {
    let w = word
        .trim_start_matches(['(', '[', '{', '<', '"', '\''])
        .trim_end_matches([')', ']', '}', '>', ',', ';', ':', '.', '!', '?', '"', '\'']);
    // bold text (`**src/a.rs**`); a star on one side only is a glob
    let w = match w.strip_prefix("**").and_then(|x| x.strip_suffix("**")) {
        Some(inner) if !inner.is_empty() => inner,
        _ => w,
    };
    if w.is_empty()
        || w.contains(char::is_whitespace)
        || w.contains("://")
        || w.starts_with("www.")
        || w.contains(['#', '@', '`'])
        || w.chars().any(char::is_control)
    {
        return None;
    }
    let w = w.trim_start_matches("./").trim_start_matches('/');
    let w = match w.find(['*', '?', '[']) {
        // a glob: the directory before the first wildcard
        Some(i) => &w[..w[..i].rfind('/').map(|j| j + 1)?],
        None => w,
    };
    if w.is_empty() || w.split('/').any(|s| s == "..") {
        return None;
    }
    (w.contains('/') || has_extension(w)).then(|| w.to_string())
}

/// Does the last part of `w` end in a file extension: a name before the dot (or a dot file),
/// then 1 to 10 letters or digits with at least one letter?
fn has_extension(w: &str) -> bool {
    let Some((stem, ext)) = w.rsplit_once('.') else {
        return false;
    };
    !NOT_FILES.contains(&w.to_ascii_lowercase().as_str())
        && (1..=10).contains(&ext.len())
        && ext.chars().all(|c| c.is_ascii_alphanumeric())
        && ext.chars().any(|c| c.is_ascii_alphabetic())
        && (stem.len() >= 2 || stem.is_empty())
}

/// Do two paths name the same file, or is one a directory that holds the other? A prefix
/// counts only at a `/`: `a/b` holds `a/b/c` and `a/b/`, never `a/bc`.
pub fn overlap(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim_end_matches('/'), b.trim_end_matches('/'));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let under = |dir: &str, p: &str| p.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
    a == b || under(a, b) || under(b, a)
}

/// Another open ticket in work, as the board shows it, with the paths of its body.
#[derive(Debug, Clone)]
pub struct Other {
    /// `owner/repo#n`.
    pub key: String,
    /// The Status text of the board.
    pub status: String,
    pub agent: Option<String>,
    pub paths: Vec<String>,
}

/// One other ticket that names a path of the ticket to assign: the path of the hit (the longer
/// one of the two, so a file wins over its directory) and how many more paths overlap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub key: String,
    pub status: String,
    pub agent: Option<String>,
    pub path: String,
    pub more: usize,
}

/// The other tickets that share a path with `mine`, in the order of `others`. The ticket
/// `me` (`owner/repo#n`, any letter case of the repo) is never a hit of itself.
pub fn hits(me: &str, mine: &[String], others: &[Other]) -> Vec<Hit> {
    let mut out = Vec::new();
    for o in others.iter().filter(|o| !same_key(&o.key, me)) {
        let mut shared: Vec<&str> = Vec::new();
        for m in mine {
            for p in o.paths.iter().filter(|p| overlap(m, p)) {
                let longer = if p.len() > m.len() { p } else { m };
                if !shared.contains(&longer.as_str()) {
                    shared.push(longer);
                }
            }
        }
        if let Some(first) = shared.first() {
            out.push(Hit {
                key: o.key.clone(),
                status: o.status.clone(),
                agent: o.agent.clone(),
                path: (*first).to_string(),
                more: shared.len() - 1,
            });
        }
    }
    out
}

/// Two ticket keys name one ticket: the same number, and the same repo in any letter case.
fn same_key(a: &str, b: &str) -> bool {
    match (a.rsplit_once('#'), b.rsplit_once('#')) {
        (Some((ra, na)), Some((rb, nb))) => na == nb && crate::base::same_repo(ra, rb),
        _ => a == b,
    }
}

/// Text from an unsigned body or a board field for one line of the answer: printable, and at
/// most `max` characters (then `...`).
pub fn cut(s: &str, max: usize) -> String {
    let p = printable(s);
    if p.chars().count() <= max {
        p
    } else {
        format!("{}...", p.chars().take(max).collect::<String>())
    }
}

/// The warning lines of `hits`, each with its final newline: at most [`MAX_LINES`], then one
/// `and n more` line. `cut_at`: `Some((read, of))` when only `read` of the `of` tickets in work
/// were read; a line says so, also without a hit. Empty when there is nothing to say.
pub fn warning(hits: &[Hit], cut_at: Option<(usize, usize)>) -> String {
    let mut out = String::new();
    for h in hits.iter().take(MAX_LINES) {
        let more = match h.more {
            0 => String::new(),
            1 => " and 1 more path".to_string(),
            n => format!(" and {n} more paths"),
        };
        let who = match &h.agent {
            Some(a) => format!("{}, {}", cut(&h.status, 40), cut(a, 80)),
            None => cut(&h.status, 40),
        };
        out.push_str(&format!(
            "warning: {} also names {}{more} ({who}); assign anyway, or order the tickets\n",
            h.key,
            cut(&h.path, MAX_PATH_CHARS),
        ));
    }
    if hits.len() > MAX_LINES {
        out.push_str(&format!(
            "warning: and {} more tickets name the same paths\n",
            hits.len() - MAX_LINES
        ));
    }
    if let Some((read, of)) = cut_at {
        out.push_str(&format!(
            "warning: the path check read {read} of {of} tickets in work; the others were not checked\n"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn the_paths_come_from_the_scope_and_pointers_lines_only() {
        let body = "Goal: fix src/goal.rs\nGate: ci\n\
                    Scope: `src/ops/digest.rs` and src/ops/tickets/, not docs\n\
                    - **Pointers:** README.md, see #12 and o/r#13, https://example.com/a/b.rs\n\
                    Guard: tests/**\n";
        assert_eq!(
            paths_of_body(body),
            s(&["src/ops/digest.rs", "src/ops/tickets/", "README.md"])
        );
        // no Scope or Pointers line: no path (control: the same words elsewhere count for nothing)
        assert!(paths_of_body("Goal: src/a.rs\nGate: ci\nGuard: src/**\n").is_empty());
        // a path that two lines name is there once
        assert_eq!(
            paths_of_body("Scope: a/b.rs\nPointers: `a/b.rs`\n"),
            s(&["a/b.rs"])
        );
    }

    #[test]
    fn a_word_is_a_path_when_it_has_a_slash_or_an_extension() {
        for (word, path) in [
            ("src/ops/digest.rs", "src/ops/digest.rs"),
            ("(src/ops/digest.rs),", "src/ops/digest.rs"),
            ("src/ops/", "src/ops/"),
            ("./src/x.rs.", "src/x.rs"),
            ("/docs/a.md", "docs/a.md"),
            ("CHANGELOG.md:", "CHANGELOG.md"),
            (".crewboard.toml", ".crewboard.toml"),
            ("'Cargo.toml'", "Cargo.toml"),
            ("src/ops/**", "src/ops/"),
            ("src/ops/*.rs", "src/ops/"),
            ("**src/a.rs**", "src/a.rs"),
        ] {
            assert_eq!(path_of_word(word).as_deref(), Some(path), "{word}");
        }
        for word in [
            "",
            "word",
            "Scope",
            "e.g.",
            "i.e.,",
            "etc.",
            "0.15.0",
            "v1.2",
            "x.rs",
            "#12",
            "o/r#12",
            "https://github.com/o/r/blob/main/src/a.rs",
            "http://x/y",
            "www.example.com",
            "dev@host.example",
            "a b/c",
            "*.rs",
            "**",
            "**/digest.rs",
            "../outside/a.rs",
            "a.\u{7}rs",
        ] {
            assert_eq!(path_of_word(word), None, "{word:?}");
        }
    }

    #[test]
    fn a_backticked_span_is_one_word_and_a_span_with_a_space_is_none() {
        assert_eq!(words_of_line("`a/b.rs`, `x y/z` c"), s(&["a/b.rs", "c"]));
        // the span with a space is no word, and its parts are none either
        assert_eq!(
            paths_of_body("Scope: `a/b.rs`, `cargo test --all`\n"),
            s(&["a/b.rs"])
        );
        // an open backtick is plain text
        assert_eq!(paths_of_body("Scope: `src/a.rs\n"), s(&["src/a.rs"]));
    }

    #[test]
    fn a_directory_holds_the_paths_under_it_and_nothing_else() {
        // pass: the same path, a directory and a file under it, either order
        assert!(overlap("src/ops/digest.rs", "src/ops/digest.rs"));
        assert!(overlap("src/ops/", "src/ops/digest.rs"));
        assert!(overlap("src/ops/digest.rs", "src/ops/"));
        assert!(overlap("src/ops", "src/ops/tickets/assign.rs"));
        assert!(overlap("a/b", "a/b/"));
        // no overlap: a name that only starts with the other, siblings, an empty path
        assert!(!overlap("a/b", "a/bc"));
        assert!(!overlap("a/b/", "a/bc/d.rs"));
        assert!(!overlap("src/ops/a.rs", "src/ops/b.rs"));
        assert!(!overlap("src/a.rs", "src/a.rs.bak"));
        assert!(!overlap("", "a/b"));
    }

    fn other(key: &str, paths: &[&str]) -> Other {
        Other {
            key: key.into(),
            status: "In Progress".into(),
            agent: Some("dev-b@host".into()),
            paths: s(paths),
        }
    }

    #[test]
    fn a_hit_names_the_other_ticket_and_the_shared_path() {
        let mine = s(&["src/ops/", "README.md"]);
        let others = [
            other(
                "o/r#12",
                &["src/ops/digest.rs", "src/ops/mine.rs", "README.md"],
            ),
            other("o/r#13", &["src/opsx/a.rs", "docs/a.md"]),
            other("o/r#14", &["src/ops"]),
        ];
        let h = hits("o/r#1", &mine, &others);
        assert_eq!(
            h,
            vec![
                Hit {
                    key: "o/r#12".into(),
                    status: "In Progress".into(),
                    agent: Some("dev-b@host".into()),
                    path: "src/ops/digest.rs".into(),
                    more: 2,
                },
                Hit {
                    key: "o/r#14".into(),
                    status: "In Progress".into(),
                    agent: Some("dev-b@host".into()),
                    path: "src/ops/".into(),
                    more: 0,
                },
            ]
        );
        // the ticket itself is never a hit, also in another letter case of the repo
        assert!(hits("o/r#12", &mine, &others[..1]).is_empty());
        assert!(hits("O/R#12", &mine, &others[..1]).is_empty());
        // no paths of mine: no hit
        assert!(hits("o/r#1", &[], &others).is_empty());
    }

    #[test]
    fn the_warning_has_at_most_five_lines_of_hits_and_says_when_the_list_was_cut() {
        let h = |n: u64| Hit {
            key: format!("o/r#{n}"),
            status: "Review".into(),
            agent: None,
            path: "src/a.rs".into(),
            more: 0,
        };
        let one = warning(&[h(1)], None);
        assert_eq!(
            one,
            "warning: o/r#1 also names src/a.rs (Review); assign anyway, or order the tickets\n"
        );
        let many: Vec<Hit> = (1..=7).map(h).collect();
        let w = warning(&many, Some((50, 61)));
        let lines: Vec<&str> = w.lines().collect();
        assert_eq!(lines.len(), 7, "{w}");
        assert_eq!(lines[5], "warning: and 2 more tickets name the same paths");
        assert_eq!(
            lines[6],
            "warning: the path check read 50 of 61 tickets in work; the others were not checked"
        );
        // nothing to say
        assert_eq!(warning(&[], None), "");
        // text from a body is printable and cut
        let mut long = h(9);
        long.path = format!("a/{}\u{1b}", "x".repeat(200));
        long.agent = Some("b@h".into());
        long.more = 1;
        let w = warning(&[long], None);
        assert!(!w.contains('\u{1b}'), "{w:?}");
        assert!(w.contains("... and 1 more path (Review, b@h)"), "{w}");
    }
}
