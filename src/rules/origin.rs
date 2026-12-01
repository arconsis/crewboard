//! The origin of a ticket (spec/tickets#origin-links): the ticket that the new work came from.
//!
//! A ticket names at most one origin, as one line of its body: `Found during: #12` (work found
//! while doing ticket 12) or `Repairs: #12` (this ticket repairs the change of ticket 12).
//! `ticket new --found-during <n>` and `--repairs <n>` write the line. The first assignment
//! signs it as one line `origin: found-during <owner>/<repo>#12` or
//! `origin: repairs <owner>/<repo>#12`; every later assignment copies the signed line. `retro`
//! counts the signed lines only, never the body: any holder of an agent token can edit the
//! body.
//!
//! Pure: the caller reads the body and the signed lines.

use super::{Refusal, TicketRef, Verdict, ids};

/// What the origin says about the new ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginKind {
    /// Work found while doing the origin ticket.
    FoundDuring,
    /// This ticket repairs the change of the origin ticket.
    Repairs,
}

impl OriginKind {
    pub const ALL: [OriginKind; 2] = [OriginKind::FoundDuring, OriginKind::Repairs];

    /// The name of the body line: `Found during` or `Repairs`.
    pub fn body_name(self) -> &'static str {
        match self {
            OriginKind::FoundDuring => "Found during",
            OriginKind::Repairs => "Repairs",
        }
    }

    /// The word of the signed line: `found-during` or `repairs`.
    pub fn word(self) -> &'static str {
        match self {
            OriginKind::FoundDuring => "found-during",
            OriginKind::Repairs => "repairs",
        }
    }

    /// The flag of `ticket new`: `--found-during` or `--repairs`.
    pub fn flag(self) -> &'static str {
        match self {
            OriginKind::FoundDuring => "--found-during",
            OriginKind::Repairs => "--repairs",
        }
    }
}

/// The origin of a ticket: its kind and the ticket that it names, with the repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub kind: OriginKind,
    pub ticket: TicketRef,
}

impl Origin {
    /// The value of the signed line: `repairs <owner>/<repo>#12`. Always with the repo, so a
    /// reader needs no body and no config to know the ticket.
    pub fn signed_value(&self) -> String {
        format!("{} {}", self.kind.word(), self.ticket)
    }

    /// The text for a line of an answer: `repairs o/r#12`.
    pub fn describe(&self) -> String {
        self.signed_value()
    }
}

/// An origin as the body or a flag writes it, before its repo is known: `#12` and `12` name a
/// ticket of the repo of the new ticket, `owner/repo#12` names a ticket of that repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub kind: OriginKind,
    /// `None`: the repo of the ticket that has the line.
    pub repo: Option<String>,
    pub issue: u64,
}

impl Written {
    /// The origin for a ticket of `repo`.
    pub fn resolve(&self, repo: &str) -> Origin {
        Origin {
            kind: self.kind,
            ticket: TicketRef::new(self.repo.as_deref().unwrap_or(repo), self.issue),
        }
    }

    /// The body line: `Repairs: #12`, or `Repairs: owner/repo#12` for another repo.
    pub fn body_line(&self) -> String {
        match &self.repo {
            Some(r) => format!("{}: {r}#{}", self.kind.body_name(), self.issue),
            None => format!("{}: #{}", self.kind.body_name(), self.issue),
        }
    }
}

/// The longest value, in bytes.
const MAX_VALUE_BYTES: usize = 200;

fn invalid(why: String) -> Refusal {
    Refusal::new(
        ids::TICKET_ORIGIN_INVALID,
        format!(
            "{why}. An origin is one line `Found during: <n>` or `Repairs: <n>`, where <n> is `#12`, `12` or `owner/repo#12`; a ticket has at most one origin, and it names another ticket. Nothing was written"
        ),
    )
}

/// A character that a repo owner or name may hold.
fn repo_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

/// The ticket of one value: `#12`, `12` or `owner/repo#12`. The number is above 0.
pub fn parse_value(kind: OriginKind, value: &str) -> Result<Written, Refusal> {
    let v = value.trim();
    let bad = |why: &str| {
        invalid(format!(
            "the {} value '{}' {why}",
            kind.body_name(),
            super::guard::printable(&v.chars().take(60).collect::<String>())
        ))
    };
    if v.is_empty() {
        return Err(invalid(format!("the {} value is empty", kind.body_name())));
    }
    if v.len() > MAX_VALUE_BYTES || v.chars().any(char::is_control) {
        return Err(bad("is too long or has a control character"));
    }
    let (repo, n) = match v.rsplit_once('#') {
        Some(("", n)) => (None, n),
        Some((repo, n)) => {
            let ok = repo.split_once('/').is_some_and(|(o, r)| {
                !o.is_empty()
                    && !r.is_empty()
                    && o.chars().all(repo_char)
                    && r.chars().all(repo_char)
            });
            if !ok {
                return Err(bad("does not name a repo as owner/repo"));
            }
            (Some(repo.to_string()), n)
        }
        None => (None, v),
    };
    let issue: u64 = n
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| bad("is not a ticket number"))?;
    Ok(Written { kind, repo, issue })
}

/// The origin lines of a ticket body: the one origin, `None` without a line. A line without a
/// value, a value that names no ticket, and two lines that name different origins are refused.
/// The same line twice is one origin.
pub fn of_body(body: &str) -> Result<Option<Written>, Refusal> {
    let mut found: Option<Written> = None;
    for kind in OriginKind::ALL {
        for value in super::text::body_glob_lines(body, kind.body_name()) {
            let w = parse_value(kind, &value)?;
            match &found {
                Some(f) if !same_written(f, &w) => {
                    return Err(invalid(format!(
                        "the body has two origins ('{}' and '{}')",
                        f.body_line(),
                        w.body_line()
                    )));
                }
                _ => found = Some(w),
            }
        }
    }
    Ok(found)
}

fn same_written(a: &Written, b: &Written) -> bool {
    a.kind == b.kind
        && a.issue == b.issue
        && match (&a.repo, &b.repo) {
            (None, None) => true,
            (Some(x), Some(y)) => crate::base::same_repo(x, y),
            _ => false,
        }
}

/// The origin of the body of the ticket `ticket`, with the check that it names another
/// ticket. The first assignment, `ticket adopt` and `ticket new` call it.
pub fn of_ticket_body(body: &str, ticket: &TicketRef) -> Result<Option<Origin>, Refusal> {
    let Some(w) = of_body(body)? else {
        return Ok(None);
    };
    let o = w.resolve(&ticket.repo);
    check_not_self(&o, ticket)?;
    Ok(Some(o))
}

/// A ticket does not name itself as its origin.
pub fn check_not_self(origin: &Origin, ticket: &TicketRef) -> Verdict {
    if origin.ticket == *ticket {
        return Err(invalid(format!(
            "{ticket} names itself as its origin ({})",
            origin.describe()
        )));
    }
    Ok(())
}

/// `body` with the line of `add` at the end (after one empty line), when the body has no
/// origin line. A body with the same origin stays as it is; a body with another origin is
/// refused.
pub fn add_to_body(body: &str, add: &Written) -> Result<String, Refusal> {
    match of_body(body)? {
        Some(have) if same_written(&have, add) => return Ok(body.to_string()),
        Some(have) => {
            return Err(invalid(format!(
                "{} names '{}', and the body has its own line '{}'",
                add.kind.flag(),
                add.body_line(),
                have.body_line()
            )));
        }
        None => {}
    }
    let mut out = body.trim_end().to_string();
    out.push_str(if out.is_empty() { "" } else { "\n\n" });
    out.push_str(&add.body_line());
    out.push('\n');
    Ok(out)
}

/// The origin of a signed `origin:` value (`repairs o/r#12`), or `None` for a value that is not
/// one: a reader of the signed line counts only a value that it can read.
pub fn parse_signed(value: &str) -> Option<Origin> {
    let (word, rest) = value.trim().split_once(' ')?;
    let kind = OriginKind::ALL.into_iter().find(|k| k.word() == word)?;
    let ticket = TicketRef::parse(rest.trim())?;
    (ticket.issue > 0).then_some(Origin { kind, ticket })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(repo: &str, n: u64) -> TicketRef {
        TicketRef::new(repo, n)
    }

    #[test]
    fn a_value_names_a_ticket_of_the_same_repo_or_of_another_repo() {
        let w = parse_value(OriginKind::Repairs, " #12 ").unwrap();
        assert_eq!((w.repo.as_deref(), w.issue), (None, 12));
        assert_eq!(w.body_line(), "Repairs: #12");
        assert_eq!(
            w.resolve("o/r"),
            Origin {
                kind: OriginKind::Repairs,
                ticket: t("o/r", 12)
            }
        );
        let w = parse_value(OriginKind::FoundDuring, "12").unwrap();
        assert_eq!(w.body_line(), "Found during: #12");
        let w = parse_value(OriginKind::FoundDuring, "Org/other.repo#7").unwrap();
        assert_eq!(w.body_line(), "Found during: Org/other.repo#7");
        assert_eq!(w.resolve("o/r").ticket, t("org/other.repo", 7));
        for bad in [
            "",
            " ",
            "#",
            "#0",
            "0",
            "x",
            "#x",
            "12a",
            "-3",
            "o#1",
            "/r#1",
            "o/#1",
            "o/r/x#1",
            "o r/x#1",
            "#1\nrepairs: #2",
            "o/r#",
            "#12 broke the build",
        ] {
            let r = parse_value(OriginKind::Repairs, bad).unwrap_err();
            assert_eq!(r.rule, ids::TICKET_ORIGIN_INVALID, "{bad:?}");
            assert!(!r.message.contains('\n'), "{bad:?}: {}", r.message);
        }
    }

    #[test]
    fn the_body_gives_one_origin_and_refuses_two() {
        assert_eq!(of_body("Goal: x\nGate: ci\n").unwrap(), None);
        let w = of_body("Goal: x\n- **Repairs:** #12\nGate: ci\n")
            .unwrap()
            .unwrap();
        assert_eq!((w.kind, w.issue), (OriginKind::Repairs, 12));
        let w = of_body("found during: o/r#3\n").unwrap().unwrap();
        assert_eq!(w.kind, OriginKind::FoundDuring);
        // the same line twice is one origin
        assert!(of_body("Repairs: #12\nRepairs: 12\n").unwrap().is_some());
        // two origins, an empty value, a bad value: refused
        for bad in [
            "Repairs: #12\nRepairs: #13\n",
            "Repairs: #12\nFound during: #12\n",
            "Repairs: #12\nRepairs: o/r#12\n",
            "Repairs:\n",
            "Found during: soon\n",
        ] {
            let r = of_body(bad).unwrap_err();
            assert_eq!(r.rule, ids::TICKET_ORIGIN_INVALID, "{bad:?}");
        }
        // a comment of the template is no origin line
        assert_eq!(of_body("<!-- optional: Repairs: #12 -->\n").unwrap(), None);
    }

    #[test]
    fn a_ticket_that_names_itself_is_refused() {
        let me = t("o/r", 5);
        assert!(of_ticket_body("Repairs: #4\n", &me).unwrap().is_some());
        assert!(
            of_ticket_body("Repairs: other/r#5\n", &me)
                .unwrap()
                .is_some()
        );
        for bad in ["Repairs: #5\n", "Found during: O/R#5\n", "Repairs: 5\n"] {
            let r = of_ticket_body(bad, &me).unwrap_err();
            assert_eq!(r.rule, ids::TICKET_ORIGIN_INVALID, "{bad:?}");
            assert!(r.message.contains("names itself"), "{}", r.message);
        }
    }

    #[test]
    fn the_flag_adds_one_line_and_never_a_second_origin() {
        let w = parse_value(OriginKind::Repairs, "12").unwrap();
        assert_eq!(
            add_to_body("Goal: x\nGate: ci\n", &w).unwrap(),
            "Goal: x\nGate: ci\n\nRepairs: #12\n"
        );
        let has = "Gate: ci\nRepairs: #12\n";
        assert_eq!(add_to_body(has, &w).unwrap(), has);
        let other = parse_value(OriginKind::FoundDuring, "12").unwrap();
        let r = add_to_body(has, &other).unwrap_err();
        assert!(r.message.contains("--found-during"), "{}", r.message);
        // what was added is what the body gives back
        let back = of_body(&add_to_body("Gate: ci\n", &w).unwrap()).unwrap();
        assert_eq!(back, Some(w));
    }

    #[test]
    fn the_signed_value_reads_back_and_a_bad_one_is_no_origin() {
        let o = Origin {
            kind: OriginKind::FoundDuring,
            ticket: t("o/r", 12),
        };
        assert_eq!(o.signed_value(), "found-during o/r#12");
        assert_eq!(parse_signed(&o.signed_value()), Some(o));
        assert_eq!(
            parse_signed("repairs a/b#3").map(|o| o.kind),
            Some(OriginKind::Repairs)
        );
        for bad in [
            "",
            "repairs",
            "repairs #3",
            "fixes a/b#3",
            "repairs a/b#0",
            "repairs a/b#x",
        ] {
            assert_eq!(parse_signed(bad), None, "{bad:?}");
        }
    }
}
