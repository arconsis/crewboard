//! Do two open tickets name the same repo paths (spec/tickets#assignment)? Tasks that look
//! parallel can share a file; their agents then collide on a rebase or overwrite each other.
//! `assign` warns about it. Pure: the caller reads the bodies and the board rows.
//!
//! The paths of a ticket are the path-like words of its body lines `Scope:` and `Pointers:`,
//! and of the list items under such a line when it has no text of its own. `Guard:` lines are
//! not paths of the work (they name paths that the change must not touch). The bodies are not
//! signed, so the text that this module returns is cut and printable, and the work is linear
//! in the size of a body, with at most [`MAX_PATHS`] paths of one body. The judgement is a
//! warning: a false hit costs a line, never a refusal.

use crate::rules::guard::printable;
use crate::rules::text::{body_fields, body_glob_lines};
use std::collections::HashSet;

/// The body lines whose path-like words are the paths of a ticket.
const PATH_LINES: [&str; 2] = ["Scope", "Pointers"];

/// The most paths of one body that the check compares; a body with more is cut, and the
/// warning says so.
pub const MAX_PATHS: usize = 200;

/// The most lines of hits in a warning; the rest is one `and n more` line.
pub const MAX_LINES: usize = 5;

/// The most characters of a path in a line of the warning.
const MAX_PATH_CHARS: usize = 120;

/// The words that look like a file with an extension but are none.
const NOT_FILES: [&str; 3] = ["e.g", "i.e", "etc"];

/// The paths of one body: each once, in the order of the body, at most [`MAX_PATHS`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Paths {
    pub list: Vec<String>,
    /// The body named more paths than [`MAX_PATHS`]; the rest is not in `list`.
    pub cut: bool,
}

/// The repo paths that a ticket body names. A directory keeps its final `/`. See
/// [`path_of_word`] for what counts as a path.
pub fn paths_of_body(body: &str) -> Paths {
    let mut out = Paths::default();
    let mut seen: HashSet<String> = HashSet::new();
    for line in path_lines(body) {
        for (w, strong) in words_of_line(&line) {
            let Some(p) = path_of_word(&w, strong) else {
                continue;
            };
            if seen.contains(&p) {
                continue;
            }
            if out.list.len() >= MAX_PATHS {
                out.cut = true;
                return out;
            }
            seen.insert(p.clone());
            out.list.push(p);
        }
    }
    out
}

/// The texts of the body that hold paths: the value of each `Scope:` and `Pointers:` line, and
/// for such a line without a value, the list items right under it (up to a blank line, a line
/// that is no list item, or an item that is a field line like `- Gate: ...`).
fn path_lines(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_list = false;
    for line in body.lines() {
        if in_list {
            if let Some(item) = list_item(line).filter(|i| !is_field_line(i)) {
                out.push(item.to_string());
                continue;
            }
            in_list = false;
        }
        for name in PATH_LINES {
            if body_glob_lines(line, name)
                .first()
                .is_some_and(String::is_empty)
            {
                in_list = true;
            } else {
                out.extend(body_fields(line, name));
            }
        }
    }
    out
}

/// The text of a list item (`- x`, `* x`, `+ x`, `1. x`, `1) x`), or `None` for another line.
fn list_item(line: &str) -> Option<&str> {
    let t = line.trim_start();
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(marker) {
            return Some(rest.trim());
        }
    }
    let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let rest = &t[digits..];
    (digits > 0)
        .then(|| rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")))
        .flatten()
        .map(str::trim)
}

/// Does the text start like a field line (`Gate: x`, `**Needs:** y`): a name of letters,
/// spaces and `-`, then `:`?
fn is_field_line(text: &str) -> bool {
    let Some((head, _)) = text.trim_start_matches('*').split_once(':') else {
        return false;
    };
    let head = head.trim_end_matches('*');
    !head.is_empty()
        && head.len() <= 30
        && head.starts_with(|c: char| c.is_ascii_alphabetic())
        && head
            .chars()
            .all(|c| c.is_ascii_alphabetic() || c == ' ' || c == '-')
}

/// The words of one text, each with `strong`: a backticked span or the target of a Markdown
/// link (`[text](target)`) is a strong word; the rest of the text is split at white space and
/// at `,` and `;` into plain words. A backticked span with a space (a command, a sentence) is
/// left out whole.
fn words_of_line(line: &str) -> Vec<(String, bool)> {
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
            let p = p.trim();
            if !p.is_empty() && !p.contains(char::is_whitespace) {
                words.push((p.to_string(), true));
            }
            rest.push(' ');
        } else {
            rest.push(' ');
            rest.push_str(p);
        }
    }
    let rest = link_targets(&rest, &mut words);
    words.extend(
        rest.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .filter(|w| !w.is_empty())
            .map(|w| (w.to_string(), false)),
    );
    words
}

/// The text without the targets of its Markdown links (`](target)`); each target without a
/// space goes to `words` as a strong word. The link text stays plain text.
fn link_targets(text: &str, words: &mut Vec<(String, bool)>) -> String {
    let mut rest = String::new();
    let mut s = text;
    while let Some(i) = s.find("](") {
        let after = &s[i + 2..];
        let Some(j) = after.find(')') else {
            break;
        };
        let target = after[..j].trim();
        if !target.is_empty() && !target.contains(char::is_whitespace) {
            words.push((target.to_string(), true));
        }
        rest.push_str(&s[..i]);
        rest.push(' ');
        s = &after[j + 1..];
    }
    rest.push_str(s);
    rest
}

/// The path part of a link to a file or a directory on github.com
/// (`https://github.com/<owner>/<repo>/blob/<ref>/<path>`, `.../tree/<ref>/<dir>`), any owner
/// and repo. A directory gets a final `/`. `None` for any other text.
fn github_path(w: &str) -> Option<String> {
    let rest = w
        .strip_prefix("https://github.com/")
        .or_else(|| w.strip_prefix("http://github.com/"))?;
    let rest = rest.split(['?', '#']).next()?;
    let mut parts = rest.splitn(5, '/');
    let (_owner, _repo, kind, _ref) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let path = parts.next().filter(|p| !p.is_empty())?;
    match kind {
        "blob" => Some(path.to_string()),
        "tree" if path.ends_with('/') => Some(path.to_string()),
        "tree" => Some(format!("{path}/")),
        _ => None,
    }
}

/// The repo path of one word, or `None` when the word is no path.
///
/// A strong word (backticked, a link target, a github.com file link) is a path when it
/// contains `/` or names a file with an extension. A plain word is a path only when it ends
/// in a file name with an extension or in `/`: `and/or`, `CI/CD` and `2026/11/29` are none. A
/// file with an extension has 1 to 10 letters or digits with at least one letter after the
/// dot, and before it a name of at least 2 characters when the word has no `/` (`x.rs`,
/// `e.g` are none) or a dot file (`.gitignore`).
///
/// Punctuation around the word goes, and so do bold stars, a leading `./` or `/`, a line
/// anchor (`src/a.rs#L42`) and a line number (`src/a.rs:42`, `src/a.rs:42-50`). A `\` reads
/// as `/`. A URL, an issue reference (`#12`, `o/r#12`), an agent name (`a@host`) and a word
/// with a space are no path. A glob keeps the directory before its first wildcard
/// (`src/ops/**` is `src/ops/`); a glob without a directory is no path.
pub fn path_of_word(word: &str, strong: bool) -> Option<String> {
    let w = word
        .trim_start_matches(['(', '[', '{', '<', '"', '\''])
        .trim_end_matches([')', ']', '}', '>', ',', ';', ':', '.', '!', '?', '"', '\'']);
    // bold text (`**src/a.rs**`); a star on one side only is a glob
    let w = match w.strip_prefix("**").and_then(|x| x.strip_suffix("**")) {
        Some(inner) if !inner.is_empty() => inner,
        _ => w,
    };
    let (w, strong) = match github_path(w) {
        Some(p) => (p, true),
        None => (w.to_string(), strong),
    };
    if w.contains("://") || w.starts_with("www.") {
        return None;
    }
    // a line anchor of a file link: `src/a.rs#L42`
    let w = match w.find("#L") {
        Some(i) if w[i + 2..].starts_with(|c: char| c.is_ascii_digit()) => w[..i].to_string(),
        _ => w,
    };
    if w.is_empty()
        || w.contains(char::is_whitespace)
        || w.contains(['#', '@', '`'])
        || w.chars().any(char::is_control)
    {
        return None;
    }
    let w = w.replace('\\', "/");
    // a line number after a file: `src/a.rs:42`; any other `:` is no path
    let w = match w.find(':') {
        Some(i) if is_file(&w[..i]) => &w[..i],
        Some(_) => return None,
        None => w.as_str(),
    };
    let w = w.trim_start_matches("./").trim_start_matches('/');
    let w = match w.find(['*', '?', '[']) {
        // a glob: the directory before the first wildcard
        Some(i) => &w[..w[..i].rfind('/').map(|j| j + 1)?],
        None => w,
    };
    if w.is_empty() || w.split('/').any(|s| s == "..") {
        return None;
    }
    let ok = if strong {
        w.contains('/') || is_file(w)
    } else {
        w.ends_with('/') || is_file(w)
    };
    ok.then(|| w.to_string())
}

/// Does the path end in a file name with an extension (see [`path_of_word`])?
fn is_file(w: &str) -> bool {
    let (in_dir, name) = match w.rsplit_once('/') {
        Some((_, name)) => (true, name),
        None => (false, w),
    };
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !NOT_FILES.contains(&name.to_ascii_lowercase().as_str())
        && (1..=10).contains(&ext.len())
        && ext.chars().all(|c| c.is_ascii_alphanumeric())
        && ext.chars().any(|c| c.is_ascii_alphabetic())
        && (stem.is_empty() || in_dir || stem.len() >= 2)
}

/// Do two paths name the same file, or is one a directory that holds the other? A prefix
/// counts only at a `/`: `a/b` holds `a/b/c` and `a/b/`, never `a/bc`. A `\` reads as `/`.
pub fn overlap(a: &str, b: &str) -> bool {
    let (a, b) = (a.replace('\\', "/"), b.replace('\\', "/"));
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
        let mut seen: HashSet<&str> = HashSet::new();
        for m in mine {
            for p in o.paths.iter().filter(|p| overlap(m, p)) {
                let longer = if p.len() > m.len() { p } else { m };
                if seen.insert(longer.as_str()) {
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

/// What the check left out: the tickets that it did not read, and the paths of bodies that
/// named more than [`MAX_PATHS`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Left {
    /// `Some((read, of))` when only `read` of the `of` tickets in work were read.
    pub tickets: Option<(usize, usize)>,
    /// A body (of the ticket or of another one) named more than [`MAX_PATHS`] paths.
    pub paths: bool,
}

/// The warning lines of `hits`, each with its final newline: at most [`MAX_LINES`], then one
/// `and n more` line. One line for each part that `left` names, also without a hit. Empty
/// when there is nothing to say.
pub fn warning(hits: &[Hit], left: Left) -> String {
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
    if let Some((read, of)) = left.tickets {
        out.push_str(&format!(
            "warning: the path check read {read} of {of} tickets in work; the others were not checked\n"
        ));
    }
    if left.paths {
        out.push_str(&format!(
            "warning: a ticket body names more than {MAX_PATHS} paths; not all paths were checked\n"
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

    fn list(body: &str) -> Vec<String> {
        paths_of_body(body).list
    }

    fn plain(w: &str) -> Option<String> {
        path_of_word(w, false)
    }

    fn strong(w: &str) -> Option<String> {
        path_of_word(w, true)
    }

    #[test]
    fn the_paths_come_from_the_scope_and_pointers_lines_only() {
        let body = "Goal: fix src/goal.rs\nGate: ci\n\
                    Scope: `src/ops/digest.rs` and src/ops/tickets/, not docs\n\
                    - **Pointers:** README.md, see #12 and o/r#13, https://example.com/a/b.rs\n\
                    Guard: tests/**\n";
        assert_eq!(
            list(body),
            s(&["src/ops/digest.rs", "src/ops/tickets/", "README.md"])
        );
        // no Scope or Pointers line: no path (control: the same words elsewhere count for nothing)
        assert!(list("Goal: src/a.rs\nGate: ci\nGuard: src/**\n").is_empty());
        // a path that two lines name is there once
        assert_eq!(list("Scope: a/b.rs\nPointers: `a/b.rs`\n"), s(&["a/b.rs"]));
    }

    #[test]
    fn an_empty_field_line_takes_the_list_items_under_it() {
        let body = "Goal: g\nScope:\n- src/a.rs\n* `src/b/`\n2. docs/c.md\n\nPointers: d/e.rs\n- not/this.rs\n";
        assert_eq!(
            list(body),
            s(&["src/a.rs", "src/b/", "docs/c.md", "d/e.rs"])
        );
        // a bold empty line too; the list ends at a field line in list form and at plain text
        let body = "**Pointers:**\n  - src/a.rs\n- **Gate:** src/gate.rs\n- src/late.rs\n";
        assert_eq!(list(body), s(&["src/a.rs"]));
        let body = "Scope:\nsome text src/x.rs\n- src/y.rs\n";
        assert!(list(body).is_empty(), "{:?}", list(body));
        // list items under another line are no paths (control)
        assert!(list("Goal:\n- src/a.rs\n").is_empty());
    }

    #[test]
    fn a_plain_word_needs_a_file_name_or_a_final_slash() {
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
            ("src\\ops\\a.rs", "src/ops/a.rs"),
        ] {
            assert_eq!(plain(word).as_deref(), Some(path), "{word}");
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
            "http://x/y",
            "https://example.com/a/b.rs",
            "www.example.com",
            "dev@host.example",
            "a b/c",
            "*.rs",
            "**",
            "**/digest.rs",
            "../outside/a.rs",
            "a.\u{7}rs",
            "std::fs",
            // words with a slash that name no file
            "and/or",
            "read/write",
            "CI/CD",
            "2026/11/29",
            "src/ops",
        ] {
            assert_eq!(plain(word), None, "{word:?}");
        }
    }

    #[test]
    fn a_strong_word_needs_a_slash_or_a_file_name() {
        assert_eq!(strong("src/ops").as_deref(), Some("src/ops"));
        assert_eq!(strong("and/or").as_deref(), Some("and/or"));
        assert_eq!(strong("Cargo.toml").as_deref(), Some("Cargo.toml"));
        for word in ["word", "x.rs", "#12", "o/r#12", "e.g"] {
            assert_eq!(strong(word), None, "{word:?}");
        }
    }

    #[test]
    fn line_numbers_anchors_links_and_github_urls_give_the_path() {
        for (word, path) in [
            ("src/a.rs:42", "src/a.rs"),
            ("src/a.rs:42-50,", "src/a.rs"),
            ("src/a.rs#L42", "src/a.rs"),
            ("src/a.rs#L42-L50", "src/a.rs"),
            ("https://github.com/o/r/blob/main/src/a.rs#L3", "src/a.rs"),
            (
                "https://github.com/o/r/blob/abc123/src/a.rs?plain=1",
                "src/a.rs",
            ),
            ("https://github.com/o/r/tree/main/src/ops", "src/ops/"),
            ("https://github.com/o/r/tree/main/src/ops/", "src/ops/"),
        ] {
            assert_eq!(plain(word).as_deref(), Some(path), "{word}");
        }
        for word in [
            "https://github.com/o/r",
            "https://github.com/o/r/tree/main",
            "https://github.com/o/r/issues/12",
            "https://github.com/o/r/pull/3/files",
            "src/a.rs#readme",
            "src/a:b/c.rs",
        ] {
            assert_eq!(plain(word), None, "{word:?}");
        }
        // a Markdown link: the target counts, and so does a link text that is a path
        assert_eq!(
            list(
                "Pointers: [the parser](src/text.rs), [docs](https://github.com/o/r/blob/main/docs/a.md)\n"
            ),
            s(&["src/text.rs", "docs/a.md"])
        );
        assert_eq!(list("Scope: [src/a.rs](src/a.rs)\n"), s(&["src/a.rs"]));
        // a link to another site is no path
        assert!(list("Scope: [x](https://example.com/a/b.rs)\n").is_empty());
    }

    #[test]
    fn a_backticked_span_is_one_word_and_a_span_with_a_space_is_none() {
        assert_eq!(
            words_of_line("`a/b.rs`, `x y/z` c"),
            vec![("a/b.rs".to_string(), true), ("c".to_string(), false)]
        );
        // the span with a space is no word, and its parts are none either
        assert_eq!(
            list("Scope: `a/b.rs`, `cargo test --all`\n"),
            s(&["a/b.rs"])
        );
        // an open backtick is plain text
        assert_eq!(list("Scope: `src/a.rs\n"), s(&["src/a.rs"]));
    }

    #[test]
    fn a_big_body_is_cut_at_the_path_cap_in_linear_time() {
        let mut body = String::from("Scope:\n");
        for i in 0..20_000 {
            body.push_str(&format!("- src/f{i}.rs src/f{i}.rs\n"));
        }
        let start = std::time::Instant::now();
        let p = paths_of_body(&body);
        assert_eq!(p.list.len(), MAX_PATHS);
        assert!(p.cut);
        assert_eq!(p.list[0], "src/f0.rs");
        // a body at the cap is not cut (control)
        let mut small = String::from("Scope:\n");
        for i in 0..MAX_PATHS {
            small.push_str(&format!("- src/f{i}.rs\n"));
        }
        let q = paths_of_body(&small);
        assert_eq!((q.list.len(), q.cut), (MAX_PATHS, false));
        // the comparison of two full bodies stays fast too
        let others = [Other {
            key: "o/r#2".into(),
            status: "Review".into(),
            agent: None,
            paths: p.list.clone(),
        }];
        assert_eq!(hits("o/r#1", &p.list, &others).len(), 1);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn a_directory_holds_the_paths_under_it_and_nothing_else() {
        // pass: the same path, a directory and a file under it, either order
        assert!(overlap("src/ops/digest.rs", "src/ops/digest.rs"));
        assert!(overlap("src/ops/", "src/ops/digest.rs"));
        assert!(overlap("src/ops/digest.rs", "src/ops/"));
        assert!(overlap("src/ops", "src/ops/tickets/assign.rs"));
        assert!(overlap("a/b", "a/b/"));
        assert!(overlap("src\\ops\\", "src/ops/a.rs"));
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
    fn the_warning_has_at_most_five_lines_of_hits_and_says_what_was_left_out() {
        let h = |n: u64| Hit {
            key: format!("o/r#{n}"),
            status: "Review".into(),
            agent: None,
            path: "src/a.rs".into(),
            more: 0,
        };
        let one = warning(&[h(1)], Left::default());
        assert_eq!(
            one,
            "warning: o/r#1 also names src/a.rs (Review); assign anyway, or order the tickets\n"
        );
        let many: Vec<Hit> = (1..=7).map(h).collect();
        let left = Left {
            tickets: Some((50, 61)),
            paths: true,
        };
        let w = warning(&many, left);
        let lines: Vec<&str> = w.lines().collect();
        assert_eq!(lines.len(), 8, "{w}");
        assert_eq!(lines[5], "warning: and 2 more tickets name the same paths");
        assert_eq!(
            lines[6],
            "warning: the path check read 50 of 61 tickets in work; the others were not checked"
        );
        assert_eq!(
            lines[7],
            "warning: a ticket body names more than 200 paths; not all paths were checked"
        );
        // nothing to say
        assert_eq!(warning(&[], Left::default()), "");
        // text from a body is printable and cut
        let mut long = h(9);
        long.path = format!("a/{}\u{1b}", "x".repeat(200));
        long.agent = Some("b@h\u{202E}".into());
        long.more = 1;
        let w = warning(&[long], Left::default());
        assert!(!w.contains('\u{1b}') && !w.contains('\u{202E}'), "{w:?}");
        assert!(w.contains("... and 1 more path (Review, b@h?)"), "{w}");
    }
}
