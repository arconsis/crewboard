//! Issue comments as read from the REST feed (spec/events#polling-and-rate-limits).
//!
//! The plain comment type. `feed.rs` fills it from GitHub; `events.rs` and `registry.rs` read it.

use crate::base::TicketRef;
use crate::clock::parse_ts;
use crate::protocol::canonical::IssueRef;
use crate::protocol::header::Message;
use crate::protocol::replay::{Replay, check_window};
use serde::{Deserialize, Serialize};

/// The signed issue of a ticket. A repo without `/` gives an empty name, which no signature
/// matches.
impl From<&TicketRef> for IssueRef {
    fn from(t: &TicketRef) -> Self {
        let (owner, repo) = t.owner_and_name().unwrap_or((&t.repo, ""));
        IssueRef::new(owner, repo, t.issue)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: u64,
    /// `owner/repo`.
    pub repo: String,
    pub issue: u64,
    /// GitHub login of the author.
    pub author: String,
    /// GitHub user id of the author (`user.id`); `None` for a deleted account or an old cache.
    /// A maintainer comment counts only with the id that the add pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_id: Option<u64>,
    pub created: String,
    pub updated: String,
    pub created_epoch: i64,
    pub updated_epoch: i64,
    pub body: String,
    pub url: String,
    /// GraphQL node id (`node_id` of the REST comment); empty when the feed lacks it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node_id: String,
    /// Who edited the comment, with user ids. Read lazily, only for an edited comment of a
    /// maintainer (`feed::resolve_owner_edits`); `None` = not read. Stored as `edits`: a cache
    /// entry of an older binary (the key `editors`, logins only) has none, so it is read again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edits: Option<Edits>,
}

/// What a read knows about the edits of a comment ([`Comment::edit_facts`]). There is no
/// default: each reader must handle every case, and an unknown editor is never the author.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditFacts {
    /// The comment was never edited.
    NotEdited,
    /// The comment was edited, by these editors.
    Edited(Editors),
}

/// Who edited a comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Editors {
    /// Every editor has the user id of the author.
    OnlyAuthor,
    /// An editor that is not the author: its login.
    Other(String),
    /// The editors are not known: not read, not named by the host, or without the ids that
    /// prove the author. Counts as an edit by another account.
    Unknown,
}

impl EditFacts {
    /// `None` when the comment counts as the author's word: not edited, or edited by its author
    /// only. Else the login of an editor that is not the author, or [`UNKNOWN_EDITOR`].
    pub fn untrusted_editor(&self) -> Option<String> {
        match self {
            EditFacts::NotEdited | EditFacts::Edited(Editors::OnlyAuthor) => None,
            EditFacts::Edited(Editors::Other(login)) => Some(login.clone()),
            EditFacts::Edited(Editors::Unknown) => Some(UNKNOWN_EDITOR.to_string()),
        }
    }
}

/// The editor that stands for "GitHub did not name one" (deleted account, history cut off).
pub const UNKNOWN_EDITOR: &str = "(unknown)";

/// One account that edited a comment: its login (for the text) and its GitHub user id (for the
/// rule). `id` is `None` when GitHub named no user (a deleted account, a bot, a cut history).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Editor {
    pub login: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
}

impl Editor {
    pub fn new(login: &str, id: Option<u64>) -> Self {
        Editor {
            login: login.to_string(),
            id,
        }
    }

    /// GitHub named no editor for an edit (deleted account, history longer than the page).
    pub fn unknown() -> Self {
        Editor::new(UNKNOWN_EDITOR, None)
    }
}

#[cfg(test)]
impl Comment {
    /// Test helper: the edits as the feed reads them: each editor with its login and user id,
    /// and the author with the `author_id` of the comment. Panics when the comment has no
    /// `author_id`, so that a test states every id it relies on.
    pub(crate) fn set_editors(&mut self, editors: &[(&str, u64)]) {
        let author = self
            .author_id
            .expect("set_editors needs a comment with an author_id");
        self.edits = Some(Edits {
            author_id: Some(author),
            editors: editors
                .iter()
                .map(|(login, id)| Editor::new(login, Some(*id)))
                .collect(),
        });
    }
}

/// The edits of a comment from one read of GitHub: the user id of the author as that read
/// names it, and every editor (the last editor plus each recorded edit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_id: Option<u64>,
    pub editors: Vec<Editor>,
}

impl Comment {
    /// A comment with `updated_at != created_at` was edited (spec/events#polling-and-rate-limits).
    pub fn edited(&self) -> bool {
        self.updated != self.created
    }

    /// What is known about the edits of this comment (spec/security-details#edited-owner-comments).
    /// The rule compares user ids, never logins: every editor must have the user id of the
    /// author. The author id is the one of the read of the edits, and it must be the `author_id`
    /// of the comment itself; a missing id on either side is no match. Editors that were not
    /// read, an empty list, an editor that the host did not name, or a missing id: the editors
    /// are [`Editors::Unknown`] (fail closed).
    pub fn edit_facts(&self) -> EditFacts {
        if !self.edited() {
            return EditFacts::NotEdited;
        }
        let Some(edits) = &self.edits else {
            return EditFacts::Edited(Editors::Unknown);
        };
        if edits.editors.is_empty() {
            return EditFacts::Edited(Editors::Unknown);
        }
        let author = match (self.author_id, edits.author_id) {
            (Some(a), Some(b)) if a == b => a,
            _ => return EditFacts::Edited(Editors::Unknown),
        };
        EditFacts::Edited(match edits.editors.iter().find(|e| e.id != Some(author)) {
            None => Editors::OnlyAuthor,
            Some(e) if e.id.is_none() && e.login == UNKNOWN_EDITOR => Editors::Unknown,
            Some(e) => Editors::Other(e.login.clone()),
        })
    }

    /// A comment of the root owner or of a maintainer is trusted when it was never edited, or
    /// when its author made every edit ([`Comment::edit_facts`]). `None`: trusted.
    /// `Some(editor)`: the login of the first editor that is not the author, or
    /// [`UNKNOWN_EDITOR`] when the editors are [`Editors::Unknown`].
    pub fn untrusted_owner_edit(&self) -> Option<String> {
        self.edit_facts().untrusted_editor()
    }

    /// Does the body start with the crew header? Such a comment is judged by its signature.
    pub fn has_crew_header(&self) -> bool {
        self.body.starts_with(crate::protocol::header::PREFIX)
    }

    /// Must the feed read who edited this comment? Yes for an edited comment of a maintainer
    /// (`maintainers`: the root owner and the logins of the list, spec/security-details#maintainers) without a crew
    /// header, as long as the editors are not known.
    pub fn needs_editor_read(&self, maintainers: &crate::base::Named) -> bool {
        self.edited()
            && self.edits.is_none()
            && !self.node_id.is_empty()
            && !self.has_crew_header()
            && maintainers.has(&self.author, self.author_id)
    }

    /// The replay rule for a signed message that this comment carries: the signed `ts` must be
    /// close to the GitHub `created_at` of the comment ([`crate::protocol::replay::check_window`]). Call it after
    /// the signature checked out.
    pub fn check_ts(&self, msg: &Message) -> Result<(), Replay> {
        // `Timestamp` is validated on parse, so the time always reads; a failure is a refusal.
        let ts = parse_ts(msg.header.ts.as_str()).unwrap_or(i64::MIN / 2);
        check_window(ts, self.created_epoch)
    }

    /// The issue of the comment.
    pub fn tref(&self) -> TicketRef {
        TicketRef::new(&self.repo, self.issue)
    }

    pub fn issue_ref(&self) -> IssueRef {
        IssueRef::from(&self.tref())
    }

    /// Verify a message that this comment carries. The signature is checked under the current
    /// repo name; only if that fails, under each former name that AUTHORITY.md lists and whose
    /// cutoff is after the signed `ts` (spec/messages#repository-moves). Each name counts in any
    /// case: as written, in lower case, and (the current name only) as GitHub spells it in the
    /// URL of the comment (spec/messages#repo-names).
    ///
    /// `former` is the list for this comment's repo (`BoardConfig::former_for`); the check reads
    /// nothing else.
    pub fn verify(
        &self,
        msg: &crate::protocol::header::Message,
        key: &ssh_key::PublicKey,
        former: &[crate::protocol::former::FormerRepo],
    ) -> Result<(), crate::protocol::ProtocolError> {
        crate::protocol::former::verify_with_former(
            msg,
            &self.issue_ref(),
            self.reported_repo(),
            former,
            key,
        )
    }

    /// The `owner/name` of the repo as GitHub spells it in the `html_url` of the comment
    /// (`https://github.com/<owner>/<name>/issues/...`). `None` when the URL has no such path.
    /// GitHub names repos case-insensitively, so this can differ from [`Comment::repo`] (the
    /// spelling of the config) in case only; the signature check uses it as one more spelling
    /// of the same repo (spec/messages#repo-names).
    pub fn reported_repo(&self) -> Option<&str> {
        let rest = self.url.split_once("://")?.1;
        let path = &rest[rest.find('/')? + 1..];
        let mut parts = path.splitn(3, '/');
        let (owner, name) = (parts.next()?, parts.next()?);
        if owner.is_empty() || name.is_empty() || parts.next().is_none() {
            return None;
        }
        Some(&path[..owner.len() + 1 + name.len()])
    }

    pub fn by(&self, login: &str) -> bool {
        crate::base::Login::of(&self.author).is(login)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_edit_facts_name_the_author_another_editor_or_unknown() {
        let mut c = comment(1, "owner-login", "x");
        c.author_id = Some(7);
        assert_eq!(c.edit_facts(), EditFacts::NotEdited);
        c.updated = "2026-10-15T14:09:00Z".into();
        let with = |c: &Comment, author: Option<u64>, editors: Vec<Editor>| {
            let mut c = c.clone();
            c.edits = Some(Edits {
                author_id: author,
                editors,
            });
            c.edit_facts()
        };
        let unknown = EditFacts::Edited(Editors::Unknown);
        // not read, nobody named, no id on either side, an editor the host did not name
        assert_eq!(c.edit_facts(), unknown);
        assert_eq!(with(&c, Some(7), vec![]), unknown);
        assert_eq!(
            with(&c, None, vec![Editor::new("owner-login", Some(7))]),
            unknown
        );
        assert_eq!(
            with(&c, Some(8), vec![Editor::new("owner-login", Some(7))]),
            unknown
        );
        assert_eq!(
            with(
                &c,
                Some(7),
                vec![Editor::new("owner-login", Some(7)), Editor::unknown()]
            ),
            unknown
        );
        // the author only, and another account first
        assert_eq!(
            with(&c, Some(7), vec![Editor::new("owner-login", Some(7))]),
            EditFacts::Edited(Editors::OnlyAuthor)
        );
        assert_eq!(
            with(
                &c,
                Some(7),
                vec![Editor::new("crew-bot", Some(9)), Editor::unknown()]
            ),
            EditFacts::Edited(Editors::Other("crew-bot".into()))
        );
        // an editor with that text as its login but with a user id is another account
        assert_eq!(
            with(&c, Some(7), vec![Editor::new(UNKNOWN_EDITOR, Some(9))]),
            EditFacts::Edited(Editors::Other(UNKNOWN_EDITOR.into()))
        );
        // the old rule text: the login, or (unknown)
        assert_eq!(unknown.untrusted_editor().as_deref(), Some(UNKNOWN_EDITOR));
        assert_eq!(
            EditFacts::Edited(Editors::OnlyAuthor).untrusted_editor(),
            None
        );
        assert_eq!(EditFacts::NotEdited.untrusted_editor(), None);
    }

    /// A cached comment as the state file holds it, with every field and an edit history, and
    /// one of an older binary without the optional fields. Both read back and write out
    /// byte-equal: the shape of the cache on disk does not change.
    #[test]
    fn a_cached_comment_keeps_its_shape_on_disk() {
        let full = r#"{"id":99,"repo":"example-org/app","issue":2,"author":"owner-login","author_id":501,"created":"2026-10-15T14:00:00Z","updated":"2026-10-15T14:05:00Z","created_epoch":1760536800,"updated_epoch":1760537100,"body":"hello","url":"https://github.com/example-org/app/issues/2#issuecomment-99","node_id":"IC_99","edits":{"author_id":501,"editors":[{"login":"owner-login","id":501},{"login":"(unknown)"}]}}"#;
        let old = r#"{"id":7,"repo":"example-org/app","issue":2,"author":"dev-a","created":"2026-10-15T14:00:00Z","updated":"2026-10-15T14:00:00Z","created_epoch":1760536800,"updated_epoch":1760536800,"body":"b","url":""}"#;
        for text in [full, old] {
            let c: Comment = serde_json::from_str(text).unwrap();
            assert_eq!(serde_json::to_string(&c).unwrap(), text);
        }
    }

    pub fn comment(id: u64, author: &str, body: &str) -> Comment {
        Comment {
            id,
            repo: "example-org/app".into(),
            issue: 2,
            author: author.into(),
            author_id: None,
            created: "2026-10-15T14:00:00Z".into(),
            updated: "2026-10-15T14:00:00Z".into(),
            created_epoch: 1_792_072_800,
            updated_epoch: 1_792_072_800,
            body: body.into(),
            url: format!("https://github.com/example-org/app/issues/2#issuecomment-{id}"),
            node_id: format!("IC_{id}"),
            edits: None,
        }
    }

    #[test]
    fn the_editors_of_a_renamed_maintainer_are_read_by_the_user_id() {
        let mut c = comment(7, "new-login", "-> hermes@b\nhello");
        c.updated = "2026-10-15T14:05:00Z".into();
        c.author_id = Some(501);
        let named = crate::base::Named {
            logins: vec!["owner-login".into(), "maint-a".into()],
            ids: vec![501],
        };
        assert!(c.needs_editor_read(&named));
        // control: another id, and a set without ids
        c.author_id = Some(777);
        assert!(!c.needs_editor_read(&named));
        assert!(!c.needs_editor_read(&crate::base::Named::logins_only(vec!["maint-a".into()])));
    }

    #[test]
    fn an_owner_comment_counts_when_unedited_or_edited_by_the_author_id_only() {
        let mut c = comment(1, "Owner-Login", "x");
        c.author_id = Some(7);
        assert_eq!(c.untrusted_owner_edit(), None);
        c.updated = "2026-10-15T14:09:00Z".into();
        // edited, editors not read: fail closed
        assert_eq!(c.untrusted_owner_edit().as_deref(), Some(UNKNOWN_EDITOR));
        let edits = |author: Option<u64>, editors: &[(&str, Option<u64>)]| {
            Some(Edits {
                author_id: author,
                editors: editors.iter().map(|(l, i)| Editor::new(l, *i)).collect(),
            })
        };
        c.edits = edits(Some(7), &[]);
        assert_eq!(c.untrusted_owner_edit().as_deref(), Some(UNKNOWN_EDITOR));
        // the author's own edits, under any login (a rename between the edits)
        c.edits = edits(Some(7), &[("owner-login", Some(7)), ("new-login", Some(7))]);
        assert_eq!(c.untrusted_owner_edit(), None);
        // another account, even with the author's login, voids it
        c.edits = edits(
            Some(7),
            &[("owner-login", Some(7)), ("Owner-Login", Some(8))],
        );
        assert_eq!(c.untrusted_owner_edit().as_deref(), Some("Owner-Login"));
        c.edits = edits(Some(7), &[("owner-login", Some(7)), ("crew-bot", Some(9))]);
        assert_eq!(c.untrusted_owner_edit().as_deref(), Some("crew-bot"));
        // an editor without an id (deleted account, bot, cut history) voids it
        c.edits = edits(Some(7), &[("owner-login", Some(7)), (UNKNOWN_EDITOR, None)]);
        assert_eq!(c.untrusted_owner_edit().as_deref(), Some(UNKNOWN_EDITOR));
        // the author ids of the two reads must agree, and both must be there
        for (rest, read) in [
            (Some(7), Some(8)),
            (Some(7), None),
            (None, Some(7)),
            (None, None),
        ] {
            c.author_id = rest;
            c.edits = edits(read, &[("owner-login", read)]);
            assert_eq!(
                c.untrusted_owner_edit().as_deref(),
                Some(UNKNOWN_EDITOR),
                "{rest:?} {read:?}"
            );
        }
    }

    #[test]
    fn a_cache_entry_of_an_older_binary_has_no_edits_and_is_read_again() {
        let mut c = comment(1, "owner-login", "x");
        c.author_id = Some(7);
        c.updated = "2026-10-15T14:09:00Z".into();
        let mut v = serde_json::to_value(&c).unwrap();
        v["editors"] = json!(["owner-login"]);
        let old: Comment = serde_json::from_value(v).unwrap();
        assert_eq!(old.edits, None);
        let named = crate::base::Named::logins_only(vec!["owner-login".into()]);
        assert!(old.needs_editor_read(&named));
        assert_eq!(old.untrusted_owner_edit().as_deref(), Some(UNKNOWN_EDITOR));
    }

    #[test]
    fn a_comment_verifies_under_a_former_name_only_in_the_main_repo() {
        use crate::protocol::canonical::IssueRef;
        use crate::protocol::former::FormerRepo;
        use crate::protocol::names::{AgentName, Kind, Re, Timestamp, To};
        use crate::protocol::signature::{Outgoing, generate_key, sign_message};
        let former =
            vec![FormerRepo::parse("former-org/former-repo", "2030-01-01T00:00:00Z").unwrap()];
        let key = generate_key().unwrap();
        // signed for issue 2 of the former name
        let msg = sign_message(
            &key,
            &IssueRef::new("former-org", "former-repo", 2),
            Outgoing {
                from: AgentName::parse("claude@host-a").unwrap(),
                to: To::Owner,
                kind: Kind::Info,
                re: Re::None,
                ts: Timestamp::parse("2026-10-15T14:00:00Z").unwrap(),
            },
            "hi",
        )
        .unwrap();
        let mut c = comment(1, "owner-login", &msg.to_comment());
        c.repo = "moved-org/moved-repo".into();
        let mut cfg = crate::registry::tests::cfg();
        cfg.repos = vec!["moved-org/moved-repo".into(), "moved-org/other-repo".into()];
        cfg.former_repos = former;
        assert!(
            c.verify(&msg, key.public_key(), cfg.former_for(&c.repo))
                .is_ok()
        );
        // the same message on issue 2 of another repo of the initiative: refused
        c.repo = "moved-org/other-repo".into();
        assert!(
            c.verify(&msg, key.public_key(), cfg.former_for(&c.repo))
                .is_err()
        );
        // control: with no list the main repo refuses it too
        c.repo = "moved-org/moved-repo".into();
        assert!(c.verify(&msg, key.public_key(), &[]).is_err());
    }

    #[test]
    fn the_reported_repo_is_the_owner_and_name_of_the_url() {
        let mut c = comment(1, "a", "x");
        c.url = "https://github.com/Acme/Widgets/issues/2#issuecomment-1".into();
        assert_eq!(c.reported_repo(), Some("Acme/Widgets"));
        c.url = "https://github.com/Acme/Widgets/pull/9#issuecomment-1".into();
        assert_eq!(c.reported_repo(), Some("Acme/Widgets"));
        for bad in [
            "",
            "https://github.com/",
            "https://github.com/Acme",
            "github.com/a/b/issues/1",
        ] {
            c.url = bad.into();
            assert_eq!(c.reported_repo(), None, "{bad}");
        }
    }

    #[test]
    fn a_comment_verifies_when_the_signer_wrote_the_repo_in_another_case() {
        use crate::protocol::canonical::IssueRef;
        use crate::protocol::names::{AgentName, Kind, Re, Timestamp, To};
        use crate::protocol::signature::{Outgoing, generate_key, sign_message};
        let key = generate_key().unwrap();
        let sign_as = |owner: &str, name: &str| {
            sign_message(
                &key,
                &IssueRef::new(owner, name, 2),
                Outgoing {
                    from: AgentName::parse("claude@host-a").unwrap(),
                    to: To::Owner,
                    kind: Kind::Info,
                    re: Re::None,
                    ts: Timestamp::parse("2026-10-15T14:00:00Z").unwrap(),
                },
                "hi",
            )
            .unwrap()
        };
        let mut c = comment(1, "a", "x");
        c.url = "https://github.com/Acme/Widgets/issues/2#issuecomment-1".into();
        // the reader's config says `acme/widgets`, the signer's said `Acme/Widgets`
        c.repo = "acme/widgets".into();
        assert!(
            c.verify(&sign_as("Acme", "Widgets"), key.public_key(), &[])
                .is_ok()
        );
        // the reader's config says `Acme/Widgets`, the signer's said `acme/widgets`
        c.repo = "Acme/Widgets".into();
        assert!(
            c.verify(&sign_as("acme", "widgets"), key.public_key(), &[])
                .is_ok()
        );
        // a repo of another name never verifies, whatever the URL says
        c.repo = "acme/gadgets".into();
        assert!(
            c.verify(&sign_as("Acme", "Widgets"), key.public_key(), &[])
                .is_err()
        );
        c.url = "https://github.com/acme/gadgets/issues/2#issuecomment-1".into();
        assert!(
            c.verify(&sign_as("acme", "widgets"), key.public_key(), &[])
                .is_err()
        );
    }
}
