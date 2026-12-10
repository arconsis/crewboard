//! Versions of crewboard as numbers, and the `min_version` of the board config
//! (spec/board#minimum-version). `update` compares releases with the same two functions.

/// The version of this binary.
pub const BINARY: &str = env!("CARGO_PKG_VERSION");

/// What happens on a host with a binary below `min_version`. An agent never updates crewboard
/// (rule 7 of the skill), so the text names the person.
pub const TOO_OLD_FIX: &str = "the person who runs this host runs `crewboard update`; an agent stops here and does not update itself";

/// `X.Y.Z` with an optional `-pre` suffix (and a leading `v`) as numbers. A pre-release sorts
/// before the release of the same number.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64, bool)> {
    let s = s.strip_prefix('v').unwrap_or(s);
    let s = s.split_once('+').map_or(s, |(v, _)| v);
    let (core, pre) = match s.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, true),
        Some(_) => return None,
        None => (s, false),
    };
    let mut it = core.split('.');
    let mut num = || {
        let p = it.next()?;
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse::<u64>().ok()
    };
    let v = (num()?, num()?, num()?);
    if it.next().is_some() {
        return None;
    }
    Some((v.0, v.1, v.2, pre))
}

/// Whether version `a` is older than version `b`. `None` when one does not parse.
pub fn is_older(a: &str, b: &str) -> Option<bool> {
    let key = |v: (u64, u64, u64, bool)| (v.0, v.1, v.2, !v.3);
    Some(key(parse_version(a)?) < key(parse_version(b)?))
}

/// A value of `min_version`: exactly `X.Y.Z`, a release (no `v`, no suffix).
pub fn is_release(s: &str) -> bool {
    matches!(parse_version(s), Some((_, _, _, false)))
        && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

/// What is wrong when the binary `binary` is older than the minimum `min` of the board, without
/// the fix ([`TOO_OLD_FIX`]). `None`: no minimum, or the binary meets it. Pure.
pub fn too_old(binary: &str, min: Option<&str>) -> Option<String> {
    let min = min?;
    (is_older(binary, min) == Some(true)).then(|| {
        format!(
            "crewboard {binary} is older than {min}, the min_version of {}",
            super::INITIATIVE_FILE
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_binary_below_the_minimum_is_too_old_and_only_that_one() {
        let text = too_old("0.25.0", Some("0.26.0")).unwrap();
        assert_eq!(
            text,
            "crewboard 0.25.0 is older than 0.26.0, the min_version of .crewboard.toml"
        );
        // by number, not by text
        assert!(too_old("0.9.0", Some("0.10.0")).is_some());
        // a version with a suffix is below its release (no build of this repo has one today)
        assert!(too_old("0.26.0-dev", Some("0.26.0")).is_some());
        // control: the same version, a newer one, and a board without the key
        assert_eq!(too_old("0.26.0", Some("0.26.0")), None);
        assert_eq!(too_old("0.26.0-dev", Some("0.25.0")), None);
        assert_eq!(too_old("1.0.0", Some("0.26.0")), None);
        assert_eq!(too_old("0.1.0", None), None);
    }

    #[test]
    fn a_minimum_is_a_plain_release_number() {
        for ok in ["0.26.0", "1.0.0", "10.20.30"] {
            assert!(is_release(ok), "{ok}");
        }
        for bad in [
            "",
            "0.26",
            "v0.26.0",
            "0.26.0-dev",
            "0.26.0+x",
            "0.26.0.1",
            "latest",
            "0.x.0",
        ] {
            assert!(!is_release(bad), "{bad}");
        }
        assert!(parse_version(BINARY).is_some());
    }
}
