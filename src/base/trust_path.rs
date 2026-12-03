//! The rule for the path of a trust file of the default branch (`authority` of the board file):
//! a plain file path, so that the path cannot name another ref or another file of the repo.

/// What is wrong with `path` as the path of a trust file; `None`: it is a plain file path. A
/// path must not be empty, start or end with white space, start with `/`, hold a backslash, a
/// `?` or a `#` (they could name another ref in the request), a control character, an
/// invisible format character, an empty segment (also a trailing `/`), a `.` segment or a `..`
/// segment. So the file that the read names is the file that the protection of the authority
/// file names (`rules::protected`). The list of invisible characters is not complete (other
/// display-only characters pass); they cannot make the read and the protection differ.
pub fn trust_path_problem(path: &str) -> Option<&'static str> {
    if path.is_empty() {
        return Some("is empty");
    }
    if path.chars().any(char::is_control) {
        return Some("has a control character");
    }
    if path.trim() != path {
        return Some("starts or ends with white space");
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
    if path.chars().any(is_invisible) {
        return Some("has an invisible format character");
    }
    if path.split('/').any(|s| s == "..") {
        return Some("has a `..` segment");
    }
    if path.split('/').any(|s| s == ".") {
        return Some("has a `.` segment");
    }
    if path.split('/').any(str::is_empty) {
        return Some("has an empty segment");
    }
    None
}

/// The format characters that show as nothing: soft hyphen, zero width space and joiners,
/// direction marks and embeddings, word joiner and invisible operators, direction isolates,
/// and the byte order mark.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
    )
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
            (" AUTHORITY.md", "starts or ends with white space"),
            ("AUTHORITY.md ", "starts or ends with white space"),
            ("AUTHORITY.md\u{200b}", "has an invisible format character"),
            ("A\u{202e}dm.md", "has an invisible format character"),
            ("./AUTHORITY.md", "has a `.` segment"),
            ("docs/./AUTHORITY.md", "has a `.` segment"),
            (".", "has a `.` segment"),
            ("docs//AUTHORITY.md", "has an empty segment"),
            ("docs/", "has an empty segment"),
        ] {
            assert_eq!(trust_path_problem(bad), Some(why), "{bad:?}");
        }
    }
}
