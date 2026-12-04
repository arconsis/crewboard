//! A GitHub login, and the one rule to compare two of them.
//!
//! GitHub compares logins without letter case: `Octo-Cat` and `octo-cat` are one account. Every
//! check of "is this the owner, a maintainer, the crew account, the account of this agent" is a
//! compare of two logins, and each is a trust decision. A compare with `==` there is a fault
//! that no test of the usual spelling finds. So no caller compares the text: it compares a
//! [`Login`].

/// A GitHub login, as a view of the text. Two logins are equal when they differ only in ASCII
/// letter case. The type has no `Hash` and no `Ord` on purpose: a derived one would disagree
/// with `eq`.
#[derive(Debug, Clone, Copy)]
pub struct Login<'a>(&'a str);

impl<'a> Login<'a> {
    /// The e-mail that the host accepts as the author of a commit of this account, with its
    /// numeric user id: `<id>+<login>@users.noreply.github.com`. A pure format, no request.
    pub fn noreply_email(self, id: &str) -> String {
        format!("{id}+{}@users.noreply.github.com", self.0)
    }

    /// The login with this text.
    pub fn of(text: &'a str) -> Login<'a> {
        Login(text)
    }

    /// Is `other` this login?
    pub fn is(self, other: &str) -> bool {
        self == Login(other)
    }

    /// Is this login one of `others`?
    pub fn is_one_of<I, S>(self, others: I) -> bool
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        others.into_iter().any(|o| self.is(o.as_ref()))
    }
}

impl PartialEq for Login<'_> {
    /// The one compare of two logins.
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(other.0)
    }
}

impl Eq for Login<'_> {}

#[cfg(test)]
mod tests {
    use super::Login;

    #[test]
    fn the_noreply_email_has_the_id_first() {
        assert_eq!(
            Login::of("crew-bot").noreply_email("4242"),
            "4242+crew-bot@users.noreply.github.com"
        );
    }

    #[test]
    fn two_logins_are_equal_without_ascii_letter_case_and_only_then() {
        assert_eq!(Login::of("Octo-Cat"), Login::of("octo-cat"));
        assert!(Login::of("octo-cat").is("OCTO-CAT"));
        // must fail: another login, a prefix, a blank at the end, a letter that is not ASCII
        for other in ["octo-cat2", "octo", "octo-cat ", "öcto-cat", ""] {
            assert!(!Login::of("octo-cat").is(other), "{other:?}");
        }
        assert!(!Login::of("Öcto").is("öcto"), "only ASCII letters fold");
    }

    #[test]
    fn one_of_finds_the_login_in_any_spelling() {
        let group = vec!["root-owner".to_string(), "Helper".to_string()];
        assert!(Login::of("helper").is_one_of(&group));
        assert!(Login::of("ROOT-OWNER").is_one_of(group.iter()));
        assert!(!Login::of("stranger").is_one_of(&group));
        assert!(!Login::of("helper").is_one_of(Vec::<String>::new()));
    }
}
