//! Canonical form that is signed (spec/messages#signature).
//!
//! `signature.rs` signs these bytes and checks them again. The sender and the reader build the
//! same bytes from the header and the body.

use super::CANONICAL_TAG;
use super::ProtocolError;
use super::header::Header;
use sha2::{Digest, Sha256};
use std::fmt;

/// The form of a repo name (`owner/name`) for every comparison and every map key: ASCII lower
/// case. GitHub treats repo names case-insensitively (`Acme/Widgets` and `acme/widgets` are one
/// repo), and its names are ASCII. Output keeps the spelling of the config.
pub fn repo_key(repo: &str) -> String {
    repo.to_ascii_lowercase()
}

/// Do two repo names (`owner/name`) name the same repo? Compares the [`repo_key`] of both.
pub fn same_repo(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `<owner>/<repo>#<issue>`: binds a signature to one issue, so a message cannot be
/// replayed on another issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueRef {
    pub owner: String,
    pub repo: String,
    pub number: u64,
}

impl IssueRef {
    pub fn new(owner: &str, repo: &str, number: u64) -> Self {
        IssueRef {
            owner: owner.into(),
            repo: repo.into(),
            number,
        }
    }

    /// Parse `owner/repo#123`.
    pub fn parse(s: &str) -> Result<Self, ProtocolError> {
        let err =
            || ProtocolError::Malformed(format!("bad issue ref '{s}', expected owner/repo#n"));
        let (repo_part, n) = s.split_once('#').ok_or_else(err)?;
        let (owner, repo) = repo_part.split_once('/').ok_or_else(err)?;
        let number: u64 = n.parse().map_err(|_| err())?;
        if owner.is_empty() || repo.is_empty() || repo.contains('/') {
            return Err(err());
        }
        Ok(IssueRef::new(owner, repo, number))
    }

    /// `owner/repo`, without the issue number.
    pub fn repo_name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// The spellings of this issue that a signature may bind (spec/messages#repo-names): this
    /// one, the one in ASCII lower case, and `reported` (the `owner/name` that GitHub reports for
    /// the comment) when it names the same repo. Without duplicates, this spelling first. Every
    /// item names the same repo ([`same_repo`]) and the same issue number.
    pub fn spellings(&self, reported: Option<&str>) -> Vec<IssueRef> {
        let lower = IssueRef::new(
            &self.owner.to_ascii_lowercase(),
            &self.repo.to_ascii_lowercase(),
            self.number,
        );
        let mut out = vec![self.clone()];
        let reported = reported
            .and_then(|r| IssueRef::parse(&format!("{r}#{}", self.number)).ok())
            .filter(|r| same_repo(&r.repo_name(), &self.repo_name()));
        for r in std::iter::once(lower).chain(reported) {
            if !out.contains(&r) {
                out.push(r);
            }
        }
        out
    }
}

impl fmt::Display for IssueRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}#{}", self.owner, self.repo, self.number)
    }
}

/// sha256 (lowercase hex) of the body after the visible line, trimmed.
pub fn body_hash(body: &str) -> String {
    let digest = Sha256::digest(body.trim().as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The exact bytes that are signed: eight lines, each ended by `\n`, including the
/// last one. The `sig` field of the header is not part of it.
pub fn canonical(issue: &IssueRef, header: &Header, body: &str) -> String {
    format!(
        "{CANONICAL_TAG}\n{issue}\n{}\n{}\n{}\n{}\n{}\n{}\n",
        header.from,
        header.to,
        header.kind,
        header.re,
        header.ts,
        body_hash(body)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::header::tests::sample_header;

    #[test]
    fn body_hash_known_vector_and_trim() {
        // sha256("hello")
        let h = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert_eq!(body_hash("hello"), h);
        assert_eq!(body_hash("\n\n  hello \n"), h);
        assert_ne!(body_hash("hello!"), h);
    }

    #[test]
    fn canonical_form_is_exactly_spec_9_2() {
        let issue = IssueRef::new("example-org", "app", 12);
        let header = sample_header();
        let got = canonical(&issue, &header, "hello\n");
        let expected = "crewboard-v1\n\
            example-org/app#12\n\
            hermes@host-b\n\
            claude@host-a\n\
            report\n\
            #12/c-2361455\n\
            2026-10-15T14:05:00Z\n\
            2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824\n";
        assert_eq!(got, expected);
        assert_eq!(got.lines().count(), 8);
    }

    #[test]
    fn canonical_ignores_sig_but_not_the_issue_or_body() {
        let issue = IssueRef::new("example-org", "app", 12);
        let mut h = sample_header();
        let a = canonical(&issue, &h, "x");
        h.sig = "other".into();
        assert_eq!(a, canonical(&issue, &h, "x"));
        assert_ne!(
            a,
            canonical(&IssueRef::new("example-org", "app", 13), &h, "x")
        );
        assert_ne!(a, canonical(&issue, &h, "y"));
    }

    #[test]
    fn repo_key_and_same_repo_ignore_ascii_case_only() {
        assert_eq!(repo_key("Acme/Widgets"), "acme/widgets");
        assert_eq!(repo_key("acme/widgets"), "acme/widgets");
        assert!(same_repo("Acme/Widgets", "acme/WIDGETS"));
        assert!(!same_repo("acme/widgets", "acme/widget"));
        assert!(!same_repo("acme/widgets", "acme-x/widgets"));
        assert!(!same_repo("acme/widgets", ""));
    }

    #[test]
    fn a_non_ascii_lookalike_is_another_repo() {
        // Cyrillic i, Turkish dotted I, Kelvin sign: Unicode case folding would match some of
        // them; the ASCII rule never does
        for look in [
            "acme/w\u{0456}dgets",
            "ACME/W\u{0130}DGETS",
            "\u{212A}cme/widgets",
        ] {
            assert!(!same_repo("acme/widgets", look), "{look}");
            assert_ne!(repo_key(look), "acme/widgets", "{look}");
        }
        let i = IssueRef::new("acme", "widgets", 7);
        assert_eq!(i.spellings(Some("acme/w\u{0456}dgets")), vec![i.clone()]);
        assert_eq!(i.spellings(Some("\u{212A}cme/widgets")), vec![i]);
    }

    #[test]
    fn spellings_are_exact_lower_and_the_reported_name_of_the_same_repo() {
        let i = IssueRef::new("Acme", "Widgets", 7);
        let names = |r: Option<&str>| -> Vec<String> {
            i.spellings(r).iter().map(ToString::to_string).collect()
        };
        assert_eq!(names(None), ["Acme/Widgets#7", "acme/widgets#7"]);
        assert_eq!(
            names(Some("ACME/widgets")),
            ["Acme/Widgets#7", "acme/widgets#7", "ACME/widgets#7"]
        );
        // a reported name that is one of the others adds nothing
        assert_eq!(
            names(Some("acme/widgets")),
            ["Acme/Widgets#7", "acme/widgets#7"]
        );
        // a reported name of another repo, or a malformed one, is never a spelling
        assert_eq!(
            names(Some("acme/gadgets")),
            ["Acme/Widgets#7", "acme/widgets#7"]
        );
        assert_eq!(names(Some("acme")), ["Acme/Widgets#7", "acme/widgets#7"]);
        // a lower-case ref has one spelling of its own
        let low = IssueRef::new("acme", "widgets", 7);
        assert_eq!(low.spellings(None), vec![low.clone()]);
        assert!(
            i.spellings(Some("ACME/WIDGETS"))
                .iter()
                .all(|s| s.number == 7)
        );
    }

    #[test]
    fn issue_ref_parse() {
        assert_eq!(
            IssueRef::parse("a/b#7").unwrap(),
            IssueRef::new("a", "b", 7)
        );
        for bad in ["", "a/b", "a#7", "/b#7", "a/#7", "a/b#x", "a/b/c#7"] {
            assert!(IssueRef::parse(bad).is_err(), "{bad}");
        }
    }
}
