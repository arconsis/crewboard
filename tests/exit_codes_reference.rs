//! The exit codes: three enums in the code, one page in the docs (`docs/reference/exit-codes.md`).
//!
//! The page is written by hand, because each code needs a sentence per command. This test keeps it
//! in step with the code, so that a new or changed code cannot drift:
//!
//! - `Exit` (`src/exit.rs`, every command): the table "One meaning for each code" has exactly
//!   its codes.
//! - `WakeExit` (`src/wake/exit.rs`): the row of `wake` in "By command" names every code, and each
//!   code from 70 is in "Codes of the host tools" with `wake` among its commands.
//! - `LockExit` (`crates/host-lock/src/exit.rs`): the row of `lock take`, `lock run` names every code
//!   that a take or a run returns, and each code from 70 is in "Codes of the host tools" with
//!   `lock take` among its commands.
//! - Every code of "Codes of the host tools" is a code of `WakeExit` or `LockExit`, or one of the
//!   codes of a process start (126, 127) and of a signal (128 + N).
//! - Each command of the doc comment of `Family::Watch` (the commands that answer "no" with 1) is
//!   in the table "Commands that return 1".

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panic"
)]

use regex::Regex;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

const PAGE: &str = "docs/reference/exit-codes.md";

fn read(rel: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel))
        .unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The `Name = <code>` variants of `pub enum <name>` in a Rust source, as (name, code).
fn enum_codes(src: &str, name: &str) -> Vec<(String, u32)> {
    let start = src
        .find(&format!("pub enum {name} {{"))
        .unwrap_or_else(|| panic!("no `pub enum {name}`"));
    let body = &src[start..];
    let body = &body[..body.find("\n}").expect("the end of the enum")];
    let re = Regex::new(r"(?m)^\s*(\w+)\s*=\s*(\d+),").unwrap();
    let v: Vec<(String, u32)> = re
        .captures_iter(body)
        .map(|c| (c[1].to_string(), c[2].parse().unwrap()))
        .collect();
    assert!(!v.is_empty(), "`{name}` has no variant with a code");
    v
}

/// The lines of the section `## <title>` of the page, up to the next `## `.
fn section<'a>(page: &'a str, title: &str) -> Vec<&'a str> {
    let head = format!("## {title}");
    let mut lines = page.lines().skip_while(|l| l.trim() != head);
    assert!(lines.next().is_some(), "{PAGE} has no section `{head}`");
    lines.take_while(|l| !l.starts_with("## ")).collect()
}

/// The cells of the body rows of the tables in `lines` (no header row, no separator row).
fn rows(lines: &[&str]) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut header = true;
    for l in lines {
        let t = l.trim();
        if !t.starts_with('|') {
            header = true;
            continue;
        }
        if header {
            header = false;
            continue;
        }
        if t.starts_with("|---") || t.starts_with("| ---") {
            continue;
        }
        out.push(
            t.trim_matches('|')
                .split(" | ")
                .map(|c| c.trim().to_string())
                .collect(),
        );
    }
    out
}

/// The whole numbers in a cell of codes, for example "0, 2, 3, 4, 64" or "126, 127".
fn numbers(cell: &str) -> BTreeSet<u32> {
    Regex::new(r"\b\d+\b")
        .unwrap()
        .find_iter(cell)
        .map(|m| m.as_str().parse().unwrap())
        .collect()
}

/// The row of "By command" whose first cell is exactly `command`.
fn by_command(page: &str, command: &str) -> String {
    rows(&section(page, "By command"))
        .into_iter()
        .find(|r| r[0] == command)
        .unwrap_or_else(|| panic!("{PAGE}: no row {command} in `By command`"))[1]
        .clone()
}

/// The rows of "Codes of the host tools", as (codes, commands).
fn host_codes(page: &str) -> Vec<(BTreeSet<u32>, String)> {
    rows(&section(page, "Codes of the host tools"))
        .into_iter()
        .map(|r| (numbers(&r[0]), r[3].clone()))
        .collect()
}

#[test]
fn the_codes_of_every_command_are_the_codes_of_exit() {
    let page = read(PAGE);
    let code: BTreeSet<u32> = enum_codes(&read("src/exit.rs"), "Exit")
        .into_iter()
        .map(|(_, c)| c)
        .collect();
    let table = section(&page, "One meaning for each code");
    let documented: BTreeSet<u32> =
        rows(&table)
            .iter()
            .map(|r| numbers(&r[0]))
            .fold(BTreeSet::new(), |mut a, n| {
                a.extend(n);
                a
            });
    assert_eq!(
        documented, code,
        "{PAGE}, `One meaning for each code`, must list exactly the codes of `Exit` in src/exit.rs"
    );
}

#[test]
fn every_code_of_wake_is_documented() {
    let page = read(PAGE);
    let wake = enum_codes(&read("src/wake/exit.rs"), "WakeExit");
    let row = numbers(&by_command(&page, "`wake`"));
    let host = host_codes(&page);
    for (name, c) in &wake {
        assert!(
            row.contains(c),
            "WakeExit::{name} = {c} is not in the row `wake` of `By command` in {PAGE}"
        );
        if *c >= 70 {
            assert!(
                host.iter()
                    .any(|(codes, cmds)| codes.contains(c) && cmds.contains("`wake`")),
                "WakeExit::{name} = {c} is not in `Codes of the host tools` for `wake` in {PAGE}"
            );
        }
    }
}

#[test]
fn every_code_of_a_lock_take_or_run_is_documented() {
    let page = read(PAGE);
    let lock = enum_codes(&read("crates/host-lock/src/exit.rs"), "LockExit");
    let row = numbers(&by_command(&page, "`lock take`, `lock run`"));
    let host = host_codes(&page);
    // `Stale` and `NotOwner` are the answers of `lock status`, `lock release` and `lock break`;
    // their rows check them below.
    for (name, c) in lock.iter().filter(|(n, _)| n != "Stale" && n != "NotOwner") {
        assert!(
            row.contains(c),
            "LockExit::{name} = {c} is not in the row `lock take`, `lock run` of `By command` in {PAGE}"
        );
        if (70..128).contains(c) {
            assert!(
                host.iter()
                    .any(|(codes, cmds)| codes.contains(c) && cmds.contains("`lock take`")),
                "LockExit::{name} = {c} is not in `Codes of the host tools` for `lock take` in {PAGE}"
            );
        }
    }
    let code = |n: &str| lock.iter().find(|(v, _)| v == n).expect(n).1;
    assert!(numbers(&by_command(&page, "`lock status`")).contains(&code("Stale")));
    assert!(numbers(&by_command(&page, "`lock release`")).contains(&code("NotOwner")));
    assert!(numbers(&by_command(&page, "`lock break --if-dead`")).contains(&code("NotOwner")));
}

#[test]
fn every_code_of_the_host_tools_exists_in_the_code() {
    let page = read(PAGE);
    let mut known: BTreeSet<u32> = enum_codes(&read("src/wake/exit.rs"), "WakeExit")
        .into_iter()
        .chain(enum_codes(
            &read("crates/host-lock/src/exit.rs"),
            "LockExit",
        ))
        .map(|(_, c)| c)
        .collect();
    // a command that cannot start (126, 127) and a signal (128 + N) come from the OS
    known.extend([126, 127, 128]);
    for (codes, cmds) in host_codes(&page) {
        for c in codes {
            assert!(
                known.contains(&c),
                "{PAGE}, `Codes of the host tools`: code {c} ({cmds}) is in no exit enum"
            );
        }
    }
}

#[test]
fn the_commands_that_answer_no_with_1_are_in_the_table() {
    let page = read(PAGE);
    let src = read("src/exit.rs");
    let start = src.find("pub enum Family").expect("enum Family");
    let doc = &src[start..src[start..].find("Watch,").expect("Family::Watch") + start];
    let table: Vec<String> = rows(&section(&page, "Commands that return 1"))
        .into_iter()
        .map(|r| r[0].clone())
        .collect();
    let names: Vec<&str> = Regex::new(r"`(\w+)`")
        .unwrap()
        .captures_iter(doc)
        .map(|c| c.get(1).unwrap().as_str())
        .collect();
    assert!(
        !names.is_empty(),
        "the doc of Family::Watch names no command"
    );
    for n in names {
        let cell = format!("`{n}`");
        assert!(
            table.iter().any(|t| t.split(", ").any(|c| c == cell)),
            "{n} answers no with 1 (Family::Watch in src/exit.rs), but {PAGE} does not list it in `Commands that return 1`"
        );
    }
}
