//! The rule for the path of a trust file of the default branch (`authority` of the board file):
//! a plain file path, so that the path cannot name another ref or another file of the repo.

/// What is wrong with `path` as the path of a trust file; `None`: it is a plain file path. A
/// path must not be empty, start with `/`, hold a backslash, a `?` or a `#` (they could name
/// another ref in the request), a control character, or a `..` segment.
pub fn trust_path_problem(path: &str) -> Option<&'static str> {
    if path.is_empty() {
        return Some("is empty");
    }
    if path.starts_with('/') {
        return Some("starts with `/`");
    }
    if path.contains('\\') {
        return Some("has a backslash");
    }
    if path.contains('?') || path.contains('#') {
        return Some("has a `?` or a `#`");
    }
    if path.chars().any(char::is_control) {
        return Some("has a control character");
    }
    if path.split('/').any(|s| s == "..") {
        return Some("has a `..` segment");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_path_passes_and_each_other_form_names_its_rule() {
        for ok in [
            "AUTHORITY.md",
            "docs/AUTHORITY.md",
            "a/b/c.md",
            "..x.md",
            "x..md",
            "a b.md",
        ] {
            assert_eq!(trust_path_problem(ok), None, "{ok}");
        }
        for (bad, why) in [
            ("", "is empty"),
            ("/AUTHORITY.md", "starts with `/`"),
            ("docs\\AUTHORITY.md", "has a backslash"),
            ("AUTHORITY.md?ref=x", "has a `?` or a `#`"),
            ("AUTHORITY.md#x", "has a `?` or a `#`"),
            ("AUTHORITY.md\n", "has a control character"),
            ("A\u{7f}.md", "has a control character"),
            ("../AUTHORITY.md", "has a `..` segment"),
            ("docs/../AUTHORITY.md", "has a `..` segment"),
            ("docs/..", "has a `..` segment"),
        ] {
            assert_eq!(trust_path_problem(bad), Some(why), "{bad:?}");
        }
    }
}
