//! The gate of the test seams: a hidden option or a variable that lets a test replace a part of
//! the program (another binary for the calls to the board, another `gh`, a shorter wait).
//!
//! A seam is read only in a build with debug assertions, which are the builds of `cargo test`.
//! A release build ignores it and does the work in process, with its fixed values: a value in
//! the environment of a unit, or a hidden flag in a command line, cannot point the program at
//! another executable.

use crate::fsutil::is_this_binary;

/// The binary of a hidden test option `--crewboard BIN`: `bin` when it is another binary than
/// this one, and only in a build with debug assertions. Else `None`: the caller does the work in
/// this process.
pub fn binary(bin: Option<&str>) -> Option<&str> {
    bin.filter(|b| cfg!(debug_assertions) && !is_this_binary(b))
}

/// The value of the test variable `name`, when it is set and not empty, and only in a build with
/// debug assertions.
pub fn env(name: &str) -> Option<String> {
    env_value(cfg!(debug_assertions), std::env::var(name).ok())
}

/// The value of a hidden test option (a shorter wait), only in a build with debug assertions.
/// Else `None`: the caller uses its fixed value.
pub fn value<T>(v: Option<T>) -> Option<T> {
    value_in(cfg!(debug_assertions), v)
}

/// [`value`] for the value `v`; `debug` says whether the build has debug assertions.
fn value_in<T>(debug: bool, v: Option<T>) -> Option<T> {
    v.filter(|_| debug)
}

/// [`env`] for the value `raw`; `debug` says whether the build has debug assertions.
fn env_value(debug: bool, raw: Option<String>) -> Option<String> {
    raw.filter(|v| debug && !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_build_with_debug_assertions_reads_a_test_variable() {
        let set = || Some("/x/other-gh".to_string());
        assert_eq!(env_value(true, set()), set());
        // must be ignored: a release build, an empty value, no value
        assert_eq!(env_value(false, set()), None);
        assert_eq!(env_value(true, Some(String::new())), None);
        assert_eq!(env_value(true, None), None);
        assert_eq!(env_value(false, None), None);
    }

    #[test]
    fn only_a_build_with_debug_assertions_reads_the_value_of_a_test_option() {
        assert_eq!(value_in(true, Some(1_u64)), Some(1));
        // must be ignored: a release build, no value
        assert_eq!(value_in(false, Some(1_u64)), None);
        assert_eq!(value_in(true, None::<u64>), None);
        assert_eq!(value_in(false, None::<u64>), None);
        assert_eq!(value(Some(2_u64)), cfg!(debug_assertions).then_some(2));
    }

    #[test]
    fn the_binary_of_a_test_option_is_another_binary_only_never_this_one() {
        let me = std::env::current_exe().unwrap();
        assert_eq!(binary(Some(&me.to_string_lossy())), None);
        assert_eq!(binary(None), None);
        let d = tempfile::tempdir().unwrap();
        let other = d.path().join("other");
        std::fs::write(&other, "").unwrap();
        let other = other.to_string_lossy().into_owned();
        assert_eq!(
            binary(Some(&other)),
            cfg!(debug_assertions).then_some(other.as_str())
        );
    }
}
