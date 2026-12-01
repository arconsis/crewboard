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

/// The origin lines of a ticket body, each with its kind and its value, in the order of
/// [`OriginKind::ALL`] and then of the body.
fn body_lines(body: &str) -> Vec<(OriginKind, String)> {
    OriginKind::ALL
        .into_iter()
        .flat_map(|kind| {
            super::text::body_glob_lines(body, kind.body_name())
                .into_iter()
                .map(move |v| (kind, v))
        })
        .collect()
}

/// The one origin of `lines`, each resolved for a ticket of `repo` and compared after that
/// (`#12` in `o/r` is `o/r#12`). Two lines that name different origins are refused.
fn one_origin(lines: Vec<Written>, repo: &str) -> Result<Option<Origin>, Refusal> {
    let mut found: Option<Origin> = None;
    for w in lines {
        let o = w.resolve(repo);
        match &found {
            Some(f) if *f != o => {
                return Err(invalid(format!(
                    "the body has two origins ('{}' and '{}')",
                    f.describe(),
                    o.describe()
                )));
            }
            _ => found = Some(o),
        }
    }
    Ok(found)
}

/// The origin lines of the body of a ticket of `repo`, strict (`ticket new`, `ticket split`, a
/// body that a coordinator writes): the one origin, `None` without a line. A line without a
/// value, a value that is not a ticket reference, and two lines that name different origins
/// are refused. The same origin twice is one origin.
pub fn of_body(body: &str, repo: &str) -> Result<Option<Origin>, Refusal> {
    let lines = body_lines(body)
        .into_iter()
        .map(|(kind, v)| parse_value(kind, &v))
        .collect::<Result<Vec<_>, _>>()?;
    one_origin(lines, repo)
}

/// What the first assignment and `ticket adopt` read from a body that a person may have written
/// before origin links existed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyRead {
    /// The one origin, with the repo in its current name.
    pub origin: Option<Origin>,
    /// The values of the origin lines that are not a ticket reference: not signed.
    pub skipped: Vec<String>,
}

impl BodyRead {
    /// One warning line for each skipped value, each with its final newline.
    pub fn warnings(&self) -> String {
        self.skipped
            .iter()
            .map(|v| {
                format!(
                    "warning: origin line not signed: '{}' is not a ticket reference\n",
                    super::guard::printable(v)
                )
            })
            .collect()
    }
}

/// The origin of the body of the ticket `ticket`, lenient: a line whose value is not a ticket
/// reference is skipped (a warning, nothing signed), because the body may be older than origin
/// links. A value that is a ticket reference is judged: two different origins and a ticket that
/// names itself are refused. `current` maps a ticket to the current name of its repo (a former
/// name of the main repo is the main repo), for the origin and for `ticket`.
pub fn of_ticket_body(
    body: &str,
    ticket: &TicketRef,
    current: &dyn Fn(&TicketRef) -> TicketRef,
) -> Result<BodyRead, Refusal> {
    let mut refs = Vec::new();
    let mut skipped = Vec::new();
    for (kind, v) in body_lines(body) {
        match parse_value(kind, &v) {
            Ok(w) => refs.push(w),
            Err(_) => skipped.push(format!("{}: {}", kind.body_name(), v.trim())),
        }
    }
    let origin = one_origin(refs, &ticket.repo)?.map(|o| Origin {
        kind: o.kind,
        ticket: current(&o.ticket),
    });
    if let Some(o) = &origin {
        check_not_self(o, &current(ticket))?;
    }
    Ok(BodyRead { origin, skipped })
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

/// `body` of a ticket of `repo` with the line of `add` at the end (after one empty line), when
/// the body has no origin line. A body with the same origin (compared after the repo is
/// resolved) stays as it is; a body with another origin is refused.
pub fn add_to_body(body: &str, add: &Written, repo: &str) -> Result<String, Refusal> {
    let want = add.resolve(repo);
    match of_body(body, repo)? {
        Some(have) if have == want => return Ok(body.to_string()),
        Some(have) => {
            return Err(invalid(format!(
                "{} names '{}', and the body has its own origin '{}'",
                add.kind.flag(),
                want.describe(),
                have.describe()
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

    fn same(t: &TicketRef) -> TicketRef {
        t.clone()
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
    fn the_strict_body_gives_one_origin_and_refuses_two_or_a_bad_value() {
        assert_eq!(of_body("Goal: x\nGate: ci\n", "o/r").unwrap(), None);
        let o = of_body("Goal: x\n- **Repairs:** #12\nGate: ci\n", "o/r")
            .unwrap()
            .unwrap();
        assert_eq!(o.describe(), "repairs o/r#12");
        let o = of_body("found during: a/b#3\n", "o/r").unwrap().unwrap();
        assert_eq!(o.kind, OriginKind::FoundDuring);
        // the same origin twice is one origin, also in another form (compared after the repo)
        for twice in [
            "Repairs: #12\nRepairs: 12\n",
            "Repairs: #12\nRepairs: o/r#12\n",
            "Repairs: #12\nRepairs: O/R#12\n",
        ] {
            assert!(of_body(twice, "o/r").unwrap().is_some(), "{twice}");
        }
        // two origins, an empty value, a bad value: refused
        for bad in [
            "Repairs: #12\nRepairs: #13\n",
            "Repairs: #12\nFound during: #12\n",
            "Repairs: #12\nRepairs: x/y#12\n",
            "Repairs:\n",
            "Found during: soon\n",
        ] {
            let r = of_body(bad, "o/r").unwrap_err();
            assert_eq!(r.rule, ids::TICKET_ORIGIN_INVALID, "{bad:?}");
        }
        // a comment of the template is no origin line
        assert_eq!(
            of_body("<!-- optional: Repairs: #12 -->\n", "o/r").unwrap(),
            None
        );
    }

    #[test]
    fn a_human_body_line_that_is_no_ticket_reference_is_skipped_with_a_warning() {
        let me = t("o/r", 5);
        let r =
            of_ticket_body("Found during: the review of the API\nGate: x\n", &me, &same).unwrap();
        assert_eq!(r.origin, None);
        assert_eq!(
            r.warnings(),
            "warning: origin line not signed: 'Found during: the review of the API' is not a ticket reference\n"
        );
        // a reference next to such a line is still read
        let r = of_ticket_body("Repairs: soon\nRepairs: #4\n", &me, &same).unwrap();
        assert_eq!(r.origin.map(|o| o.ticket), Some(t("o/r", 4)));
        assert_eq!(r.skipped, ["Repairs: soon"]);
        // no line: nothing, no warning
        assert_eq!(
            of_ticket_body("Gate: x\n", &me, &same).unwrap(),
            BodyRead::default()
        );
        // two different references are still refused
        let e = of_ticket_body("Repairs: #1\nRepairs: #2\n", &me, &same).unwrap_err();
        assert!(e.message.contains("two origins"), "{}", e.message);
    }

    #[test]
    fn a_ticket_that_names_itself_is_refused_also_under_a_former_repo_name() {
        let me = t("o/r", 5);
        assert!(
            of_ticket_body("Repairs: #4\n", &me, &same)
                .unwrap()
                .origin
                .is_some()
        );
        assert!(
            of_ticket_body("Repairs: other/r#5\n", &me, &same)
                .unwrap()
                .origin
                .is_some()
        );
        for bad in ["Repairs: #5\n", "Found during: O/R#5\n", "Repairs: 5\n"] {
            let r = of_ticket_body(bad, &me, &same).unwrap_err();
            assert_eq!(r.rule, ids::TICKET_ORIGIN_INVALID, "{bad:?}");
            assert!(r.message.contains("names itself"), "{}", r.message);
        }
        // `old/r` is a former name of `o/r`: the origin gets the current name, and the ticket
        // itself under its former name is refused
        let current = |x: &TicketRef| {
            if crate::base::same_repo(&x.repo, "old/r") {
                t("o/r", x.issue)
            } else {
                x.clone()
            }
        };
        let r = of_ticket_body("Repairs: old/r#4\n", &me, &current).unwrap();
        assert_eq!(r.origin.unwrap().describe(), "repairs o/r#4");
        let e = of_ticket_body("Repairs: old/r#5\n", &me, &current).unwrap_err();
        assert!(e.message.contains("names itself"), "{}", e.message);
    }

    #[test]
    fn the_flag_adds_one_line_and_never_a_second_origin() {
        let w = parse_value(OriginKind::Repairs, "12").unwrap();
        assert_eq!(
            add_to_body("Goal: x\nGate: ci\n", &w, "o/r").unwrap(),
            "Goal: x\nGate: ci\n\nRepairs: #12\n"
        );
        // the body names the same origin, in any form: it stays as it is
        for has in ["Gate: ci\nRepairs: #12\n", "Gate: ci\nRepairs: o/r#12\n"] {
            assert_eq!(add_to_body(has, &w, "o/r").unwrap(), has);
            let full = parse_value(OriginKind::Repairs, "o/r#12").unwrap();
            assert_eq!(add_to_body(has, &full, "o/r").unwrap(), has);
        }
        let other = parse_value(OriginKind::FoundDuring, "12").unwrap();
        let r = add_to_body("Gate: ci\nRepairs: #12\n", &other, "o/r").unwrap_err();
        assert!(r.message.contains("--found-during"), "{}", r.message);
        // what was added is what the body gives back
        let back = of_body(&add_to_body("Gate: ci\n", &w, "o/r").unwrap(), "o/r").unwrap();
        assert_eq!(back, Some(w.resolve("o/r")));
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
