//! Layering freeze: builds the import graph of the top-level modules from `crate::<module>`
//! references in production code (the first inline `#[cfg(test)] mod x {` to the end of a file,
//! every `*_tests.rs` file and `testkit.rs`, the builders of the unit tests, are skipped;
//! `ops/tickets/tick.rs` counts as `ops`). An edge that is not in `ALLOWED` fails the test. `base` may be imported by every module and imports nothing itself. Remove an edge
//! from the list when a refactor removes it, never add one silently. `ignore` (the named reasons
//! to drop a result) lives in the crate `host-lock`; the binary reaches it as `base::ignore`.
//!
//! `domain` is the pure layer: it imports `base`, and `rules` and `authority` (pure modules that
//! have not moved under `domain` yet), never `github`, `services`, `ops`, `config` or `clock`.
//! `services` reads from `github` and hands the answers to `domain`.
//!
//! The scan reads every source tree of the workspace (`SOURCES`): `src/` of the binary and the
//! crates under `crates/`, each file under the module name that it has for the binary
//! (`crates/crewboard-protocol/src/names.rs` is `protocol::names`). `protocol` is a crate
//! of its own; Cargo stops it from importing the rest, and
//! `the_lower_crates_depend_on_no_workspace_crate` keeps its manifest free of workspace crates.
//!
//! Inside `ops` and `lock` the same rule holds one level down: the import graph of the files has
//! no cycle (`the_files_of_ops_and_lock_have_no_cycle`). A helper that two commands share lives
//! below both: in `ctx`, or in a small module with its own name, never in one of the commands.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::let_underscore_must_use,
    clippy::disallowed_methods,
    reason = "a test fails by panic and waits for real processes"
)]

use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Allowed `from -> to` edges, sorted. Each line: (importer, imported).
const ALLOWED: &[(&str, &str)] = &[
    ("agent_env", "base"),
    ("agent_env", "error"),
    ("agent_env", "fsutil"),
    ("agent_gh", "base"),
    ("agent_gh", "config"),
    ("agent_gh", "error"),
    ("agent_gh", "seam"),
    ("agent_gh", "spawn"),
    ("audit", "base"),
    ("audit", "comments"),
    ("audit", "config"),
    ("audit", "protocol"),
    ("audit", "registry"),
    ("audit", "rules"),
    ("audit", "ticket"),
    ("authority", "base"),
    ("authority", "protocol"),
    ("authority", "rules"),
    ("backend", "base"),
    ("board", "backend"),
    ("board", "base"),
    ("board", "error"),
    ("board", "items"),
    ("board", "rules"),
    ("builtin_workflows", "backend"),
    ("builtin_workflows", "base"),
    ("builtin_workflows", "board"),
    ("builtin_workflows", "github"),
    ("capabilities", "agent_env"),
    ("capabilities", "base"),
    ("capabilities", "error"),
    ("capabilities", "rules"),
    ("capabilities", "spawn"),
    ("cli", "agent_env"),
    ("cli", "base"),
    ("cli", "capabilities"),
    ("cli", "clock"),
    ("cli", "config"),
    ("cli", "error"),
    ("cli", "exit"),
    ("cli", "headless"),
    ("cli", "ops"),
    ("cli", "owner_cmd"),
    ("cli", "protocol"),
    ("cli", "rules"),
    ("cli", "seam"),
    ("cli", "state"),
    ("cli", "wake"),
    ("comments", "base"),
    ("comments", "clock"),
    ("comments", "protocol"),
    ("config", "base"),
    ("config", "clock"),
    ("config", "error"),
    ("config", "fsutil"),
    ("config", "protocol"),
    ("ctx", "agent_env"),
    ("ctx", "authority"),
    ("ctx", "backend"),
    ("ctx", "base"),
    ("ctx", "board"),
    ("ctx", "clock"),
    ("ctx", "comments"),
    ("ctx", "config"),
    ("ctx", "error"),
    ("ctx", "feed"),
    ("ctx", "github"),
    ("ctx", "items"),
    ("ctx", "late"),
    ("ctx", "protocol"),
    ("ctx", "registry"),
    ("ctx", "rules"),
    ("ctx", "services"),
    ("ctx", "state"),
    ("ctx", "ticket"),
    ("cursor", "clock"),
    ("cursor", "rules"),
    ("domain", "authority"),
    ("domain", "base"),
    ("domain", "rules"),
    ("error", "base"),
    ("error", "exit"),
    ("error", "protocol"),
    ("events", "base"),
    ("events", "comments"),
    ("events", "config"),
    ("events", "owner_cmd"),
    ("events", "protocol"),
    ("events", "registry"),
    ("events", "rules"),
    ("feed", "backend"),
    ("feed", "base"),
    ("feed", "clock"),
    ("feed", "comments"),
    ("feed", "error"),
    ("feed", "github"),
    ("feed", "state"),
    ("fsutil", "clock"),
    ("fsutil", "ignore"),
    ("github", "agent_env"),
    ("github", "backend"),
    ("github", "base"),
    ("github", "clock"),
    ("github", "rules"),
    ("headless", "base"),
    ("headless", "config"),
    ("headless", "error"),
    ("headless", "rules"),
    ("items", "backend"),
    ("labels", "backend"),
    ("labels", "base"),
    ("labels", "github"),
    ("late", "base"),
    ("late", "clock"),
    ("late", "config"),
    ("late", "domain"),
    ("late", "error"),
    ("late", "protocol"),
    ("late", "rules"),
    ("late", "ticket"),
    ("lock", "clock"),
    ("lock", "fsutil"),
    ("lock", "ignore"),
    ("lock", "spawn"),
    ("ops", "agent_env"),
    ("ops", "agent_gh"),
    ("ops", "audit"),
    ("ops", "authority"),
    ("ops", "backend"),
    ("ops", "base"),
    ("ops", "board"),
    ("ops", "builtin_workflows"),
    ("ops", "capabilities"),
    ("ops", "clock"),
    ("ops", "comments"),
    ("ops", "config"),
    ("ops", "ctx"),
    ("ops", "cursor"),
    ("ops", "domain"),
    ("ops", "error"),
    ("ops", "events"),
    ("ops", "exit"),
    ("ops", "feed"),
    ("ops", "fsutil"),
    ("ops", "github"),
    ("ops", "headless"),
    ("ops", "items"),
    ("ops", "labels"),
    ("ops", "late"),
    ("ops", "lock"),
    ("ops", "owner_cmd"),
    ("ops", "owner_route"),
    ("ops", "profile"),
    ("ops", "protocol"),
    ("ops", "registry"),
    ("ops", "repeat"),
    ("ops", "retro"),
    ("ops", "rules"),
    ("ops", "sandbox"),
    ("ops", "seam"),
    ("ops", "secrets"),
    ("ops", "services"),
    ("ops", "skill_embed"),
    ("ops", "spawn"),
    ("ops", "state"),
    ("ops", "ticket"),
    ("ops", "toolchain"),
    ("ops", "unattended"),
    ("ops", "unread"),
    ("owner_cmd", "base"),
    ("owner_cmd", "capabilities"),
    ("owner_cmd", "protocol"),
    ("owner_cmd", "rules"),
    ("owner_route", "base"),
    ("owner_route", "protocol"),
    ("owner_route", "rules"),
    ("owner_route", "ticket"),
    ("profile", "capabilities"),
    ("profile", "comments"),
    ("profile", "config"),
    ("profile", "owner_cmd"),
    ("profile", "protocol"),
    ("profile", "registry"),
    ("profile", "ticket"),
    ("registry", "base"),
    ("registry", "comments"),
    ("registry", "config"),
    ("registry", "items"),
    ("registry", "owner_cmd"),
    ("registry", "protocol"),
    ("registry", "rules"),
    ("repeat", "base"),
    ("retro", "base"),
    ("retro", "headless"),
    ("retro", "owner_cmd"),
    ("retro", "protocol"),
    ("retro", "rules"),
    ("retro", "ticket"),
    ("rules", "base"),
    ("rules", "protocol"),
    ("sandbox", "base"),
    ("seam", "fsutil"),
    ("services", "backend"),
    ("services", "base"),
    ("services", "board"),
    ("services", "comments"),
    ("services", "config"),
    ("services", "domain"),
    ("services", "error"),
    ("services", "feed"),
    ("services", "github"),
    ("services", "items"),
    ("services", "registry"),
    ("services", "rules"),
    ("services", "state"),
    ("services", "ticket"),
    ("spawn", "clock"),
    ("spawn", "ignore"),
    ("state", "base"),
    ("state", "clock"),
    ("state", "comments"),
    ("state", "error"),
    ("state", "events"),
    ("state", "fsutil"),
    ("ticket", "base"),
    ("ticket", "clock"),
    ("ticket", "comments"),
    ("ticket", "config"),
    ("ticket", "events"),
    ("ticket", "items"),
    ("ticket", "owner_cmd"),
    ("ticket", "protocol"),
    ("ticket", "registry"),
    ("ticket", "rules"),
    ("toolchain", "agent_env"),
    ("toolchain", "config"),
    ("toolchain", "spawn"),
    ("unattended", "authority"),
    ("unattended", "base"),
    ("unattended", "headless"),
    ("unattended", "items"),
    ("unattended", "protocol"),
    ("unattended", "rules"),
    ("unattended", "ticket"),
    ("unread", "base"),
    ("unread", "comments"),
    ("unread", "ctx"),
    ("unread", "cursor"),
    ("unread", "error"),
    ("unread", "events"),
    ("unread", "protocol"),
    ("unread", "state"),
    ("unread", "ticket"),
    ("wake", "agent_env"),
    ("wake", "base"),
    ("wake", "clock"),
    ("wake", "config"),
    ("wake", "ctx"),
    ("wake", "error"),
    ("wake", "fsutil"),
    ("wake", "headless"),
    ("wake", "lock"),
    ("wake", "ops"),
    ("wake", "protocol"),
    ("wake", "seam"),
    ("wake", "skill_embed"),
    ("wake", "spawn"),
    ("wake", "unattended"),
];

fn rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// A source tree of the workspace: the directory, the module that the crate root stands for in
/// the binary (`None` for `src/` of the binary itself), and the top-level modules of the crate
/// that keep their own name.
struct Tree {
    dir: &'static str,
    root: Option<&'static str>,
    own: &'static [&'static str],
}

const SOURCES: &[Tree] = &[
    Tree {
        dir: "src",
        root: None,
        own: &[],
    },
    Tree {
        dir: "crates/crewboard-protocol/src",
        root: Some("protocol"),
        own: &[],
    },
    Tree {
        dir: "crates/host-lock/src",
        root: Some("lock"),
        own: &["clock", "fsutil", "ignore", "spawn"],
    },
];

impl Tree {
    /// The module path in the binary of the crate-relative path `segs` (what follows `crate::`).
    fn global(&self, segs: &[String]) -> Vec<String> {
        match self.root {
            Some(root) if !segs.first().is_some_and(|f| self.own.contains(&f.as_str())) => {
                std::iter::once(root.to_string())
                    .chain(segs.iter().cloned())
                    .collect()
            }
            _ => segs.to_vec(),
        }
    }
}

/// One Rust file of the workspace: its tree, its module path in the binary (`ops::tickets::new`,
/// `protocol::names`; a `mod.rs` is the module of its directory, the `lib.rs` of a crate the
/// module of the crate) and its text.
struct SrcFile {
    tree: &'static Tree,
    path: std::path::PathBuf,
    module: Vec<String>,
}

/// Every Rust file of every tree in `SOURCES`. Each tree must hold files: a scan of a moved or
/// misspelt directory would otherwise find nothing and pass.
fn source_files() -> Vec<SrcFile> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    for tree in SOURCES {
        let root = base.join(tree.dir);
        let mut files = Vec::new();
        rs_files(&root, &mut files);
        assert!(
            files.len() >= 10,
            "{} holds {} Rust files: the scan is broken",
            tree.dir,
            files.len()
        );
        for path in files {
            let rel = path.strip_prefix(&root).unwrap().with_extension("");
            let mut segs: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            if segs.last().is_some_and(|l| l == "mod") || (tree.root.is_some() && segs == ["lib"]) {
                segs.pop();
            }
            let module = tree.global(&segs);
            out.push(SrcFile { tree, path, module });
        }
    }
    out
}

/// A file that only test builds compile: `*_tests.rs` and `testkit.rs`.
fn test_only(file: &Path) -> bool {
    file.file_name().is_some_and(|n| {
        let n = n.to_string_lossy();
        n.ends_with("_tests.rs") || n == "testkit.rs"
    })
}

/// The production part of a source file: cut at the first inline test module (`#[cfg(test)]`
/// on the line before `mod name {`). Another item under `#[cfg(test)]` (an `impl` block, a
/// function) does not cut: the production code after it stays in view.
fn production(src: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let test_mod = |l: &str| {
        let l = l.trim_start();
        let l = l
            .strip_prefix("pub(crate) ")
            .or_else(|| l.strip_prefix("pub "))
            .unwrap_or(l);
        l.starts_with("mod ") && l.trim_end().ends_with('{')
    };
    let cut = (0..lines.len().saturating_sub(1))
        .find(|&i| lines[i] == "#[cfg(test)]" && test_mod(lines[i + 1]))
        .unwrap_or(lines.len());
    lines[..cut].join("\n")
}

#[test]
fn only_an_inline_test_module_ends_the_production_part() {
    let src = "fn a() {}\n#[cfg(test)]\nimpl X {\n    fn t() {}\n}\nfn b() {}\n#[cfg(test)]\nmod tests {\n    fn c() {}\n}\n";
    let p = production(src);
    assert!(p.contains("fn b()"), "{p}");
    assert!(!p.contains("fn c()"), "{p}");
    let p = production("fn a() {}\n#[cfg(test)]\npub(crate) mod testkit {\n}\n");
    assert_eq!(p, "fn a() {}");
}

/// The top-level modules that a piece of production code names with `crate::`: in `use`
/// statements (grouped, nested, aliased, over several lines: `use crate::{a::X, b::{Y, self}};`)
/// and in inline paths (`crate::a::f()`). Comment lines are skipped.
fn crate_targets(code: &str) -> BTreeSet<String> {
    let use_stmt = Regex::new(r"\buse\s+([^;]+);").unwrap();
    let inline = Regex::new(r"\bcrate::(\w+)").unwrap();
    let code: String = code
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = BTreeSet::new();
    for cap in use_stmt.captures_iter(&code) {
        for path in expand_use_tree(&cap[1]) {
            let mut segs = path.split("::").map(str::trim);
            if segs.next() == Some("crate") {
                let name: String = segs
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    out.insert(name);
                }
            }
        }
    }
    let rest = use_stmt.replace_all(&code, "");
    out.extend(inline.captures_iter(&rest).map(|c| c[1].to_string()));
    out
}

fn edges() -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for file in source_files() {
        if test_only(&file.path) {
            continue;
        }
        let from = file.module[0].clone();
        if file.tree.root.is_none() && (from == "main" || from == "lib") {
            continue;
        }
        let code = production(&fs::read_to_string(&file.path).unwrap());
        for to in crate_targets(&code) {
            let to = file.tree.global(&[to]).swap_remove(0);
            if to != from {
                found.insert((from.clone(), to));
            }
        }
    }
    found
}

#[test]
fn a_crate_path_inside_a_crate_counts_for_the_module_of_the_crate() {
    let tree = Tree {
        dir: "crates/host-lock/src",
        root: Some("lock"),
        own: &["clock"],
    };
    let planted = "use crate::{procs::Alive, clock::Clock};\nfn f() { crate::github::x(); }\n";
    let found: BTreeSet<String> = crate_targets(planted)
        .into_iter()
        .map(|t| tree.global(&[t]).swap_remove(0))
        .collect();
    // `crate::github` inside the lock crate is a module of that crate (`lock::github`); only the
    // own modules (`clock`) keep their name. What a crate may import from other crates is
    // decided by its manifest (`the_lower_crates_depend_on_no_workspace_crate`).
    assert_eq!(found, set(&["clock", "lock"]));
    let deep: Vec<String> = ["procs", "Alive"].map(String::from).into();
    assert_eq!(tree.global(&deep).join("::"), "lock::procs::Alive");
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

#[test]
fn the_scanner_reads_single_grouped_nested_and_multi_line_imports() {
    let src = "\
use crate::board;
use crate::config::Config as Cfg;
use crate::{feed, state::{A, B}};
pub use crate::{
    comments::{self, Comment},
    protocol::names::Kind as K,
    rules::{status::Status, *},
};
use std::collections::BTreeMap;
use super::sibling;
// use crate::github;
fn f() { crate::clock::now(); }
";
    assert_eq!(
        crate_targets(src),
        set(&[
            "board", "clock", "comments", "config", "feed", "protocol", "rules", "state"
        ])
    );
}

#[test]
fn the_scanner_sees_a_planted_grouped_import() {
    // A forbidden edge `domain -> github` written as a grouped, multi-line import in memory.
    let planted = "use crate::{\n    base::Id,\n    github::{Client, self},\n};\n";
    let found: BTreeSet<(String, String)> = crate_targets(planted)
        .into_iter()
        .map(|to| ("domain".to_string(), to))
        .collect();
    let allowed: BTreeSet<(String, String)> = ALLOWED
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    let new: Vec<_> = found.difference(&allowed).collect();
    assert_eq!(new, [&("domain".to_string(), "github".to_string())]);
}

#[test]
fn allow_list_is_sorted() {
    assert!(
        ALLOWED.windows(2).all(|w| w[0] < w[1]),
        "ALLOWED must be sorted and unique"
    );
}

/// The paths in the code of the binary (`src/`) that name a lower crate (`host_lock`,
/// `crewboard_protocol`) directly. The edge check reads `crate::<module>` only, so such a path
/// would pass by the layer rules. The re-exports in `src/lib.rs` and `src/base.rs` are the only
/// places that may name these crates; everything else goes through `crate::lock`,
/// `crate::clock`, `crate::protocol` and so on. Comment lines are skipped. A field or variable
/// named `host_lock` is no path (no `::` follows it).
fn lower_crate_paths(file: &str, text: &str) -> Vec<String> {
    let path = Regex::new(
        r"(?:^|[^.\w])(?:host_lock|crewboard_protocol)\s*::|\buse\s+(?:::)?(?:host_lock|crewboard_protocol)\b",
    )
    .unwrap();
    let reexport = ["src/lib.rs", "src/base.rs"].contains(&file);
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim_start().starts_with("//"))
        .filter(|(_, l)| path.is_match(l))
        .filter(|(_, l)| {
            let l = l.trim_start();
            !(reexport && (l.starts_with("pub use ") || l.starts_with("pub(crate) use ")))
        })
        .map(|(i, l)| format!("{file}:{}: {}", i + 1, l.trim()))
        .collect()
}

#[test]
fn the_binary_names_the_lower_crates_only_through_the_re_exports() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut scanned = 0;
    let mut bad = Vec::new();
    for file in source_files().into_iter().filter(|f| f.tree.root.is_none()) {
        let rel = file
            .path
            .strip_prefix(base)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        scanned += 1;
        bad.extend(lower_crate_paths(
            &rel,
            &fs::read_to_string(&file.path).unwrap(),
        ));
    }
    assert!(scanned > 100, "too few files of src/ scanned: {scanned}");
    assert!(
        bad.is_empty(),
        "name the module through the re-export (crate::clock, crate::lock, crate::protocol, ...):\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_crate_name_check_sees_a_planted_path() {
    let planted = "use crewboard_protocol::names::Kind;\n\
                   fn f() -> i64 { host_lock::clock::now_epoch() }\n\
                   use ::host_lock as hl;\n\
                   // host_lock::clock in a comment\n\
                   pub host_lock: Vec<PathBuf>,\n\
                   let n = a.host_lock.iter().count();\n";
    let hits = lower_crate_paths("src/domain/planted.rs", planted);
    assert_eq!(hits.len(), 3, "{hits:?}");
    // The re-exports of lib.rs and base.rs pass; the same line elsewhere does not.
    let reexport = "pub use host_lock::clock;\npub(crate) use host_lock as lock;\n";
    assert!(lower_crate_paths("src/lib.rs", reexport).is_empty());
    assert_eq!(lower_crate_paths("src/ops/x.rs", reexport).len(), 2);
}

#[test]
fn no_new_module_edges() {
    let allowed: BTreeSet<(String, String)> = ALLOWED
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    let found = edges();
    let new: Vec<_> = found.difference(&allowed).collect();
    assert!(
        new.is_empty(),
        "new module import edges (add to ALLOWED only with review): {new:#?}"
    );
    let gone: Vec<_> = allowed.difference(&found).collect();
    assert!(
        gone.is_empty(),
        "edges in ALLOWED that no longer exist (remove them): {gone:#?}"
    );
}

/// `services` sits between `ops` and the GitHub layer: only `ops` and `ctx` (the contexts of the
/// commands, which hand a `Reader` out) import it, and it imports
/// no command, no CLI, no policy and no local-machine helper (`spawn`, `toolchain`).
#[test]
fn services_sit_between_ops_and_github() {
    let found = edges();
    let importers: Vec<_> = found
        .iter()
        .filter(|(_, to)| to == "services")
        .map(|(from, _)| from.as_str())
        .collect();
    assert_eq!(
        importers,
        ["ctx", "ops"],
        "only ops and its contexts (ctx) import services"
    );
    let below = [
        "backend", "base", "board", "comments", "config", "domain", "error", "feed", "github",
        "items", "registry", "rules", "state", "ticket",
    ];
    let bad: Vec<_> = found
        .iter()
        .filter(|(from, to)| from == "services" && !below.contains(&to.as_str()))
        .collect();
    assert!(
        bad.is_empty(),
        "services import something above them: {bad:?}"
    );
}

/// The pure layer imports no module that does I/O: only `base` and the pure `rules` and
/// `authority`.
#[test]
fn domain_imports_only_pure_modules() {
    let bad: Vec<_> = edges()
        .into_iter()
        .filter(|(from, to)| {
            from == "domain" && !["base", "rules", "authority"].contains(&to.as_str())
        })
        .collect();
    assert!(bad.is_empty(), "domain imports an impure module: {bad:#?}");
}

/// The backend seam names no host: `backend` imports only `base`. So a trait of the seam cannot
/// take or return a type of `github`.
#[test]
fn the_backend_seam_imports_only_base() {
    let bad: Vec<_> = edges()
        .into_iter()
        .filter(|(from, to)| from == "backend" && to != "base")
        .collect();
    assert!(bad.is_empty(), "backend imports a module: {bad:#?}");
    // the scan sees the module: a renamed `backend` would pass the check above with no edge
    assert!(
        edges().contains(&("backend".to_string(), "base".to_string())),
        "the edge of backend to base is gone: the scan does not see the module"
    );
}

/// The command layer has one direction: `cli` runs `ops` and `wake`, `wake` calls `ops`, and
/// `ops` imports neither `cli` nor `wake`. `ctx`, `headless` and `unread` sit below all three.
#[test]
fn the_command_layer_has_no_cycle() {
    let found = edges();
    let bad: Vec<_> = found
        .iter()
        .filter(|(from, to)| {
            let top = ["cli", "ops", "wake"];
            (from == "ops" && ["cli", "wake"].contains(&to.as_str()))
                || (from == "wake" && to == "cli")
                || (["ctx", "headless", "unread"].contains(&from.as_str())
                    && top.contains(&to.as_str()))
        })
        .collect();
    assert!(bad.is_empty(), "the command layer has a cycle: {bad:#?}");
}

/// No cycle in the import graph of the top-level modules: peel off every module that imports
/// nothing left, until none remains. What is left on a failure is the cycle, with every module
/// that leads into it. The core (`agent_env`, `comments`, `config`, `items`, `github`,
/// `capabilities`, `owner_cmd`, `registry`, `events`, `state`, `ticket`, and a module that is
/// now part of `capabilities`) was one cycle of 12 modules until the plain data types and
/// helpers moved down.
#[test]
fn the_module_graph_has_no_cycle() {
    let mut left = edges();
    let mut nodes: BTreeSet<String> = left
        .iter()
        .flat_map(|(a, b)| [a.clone(), b.clone()])
        .collect();
    loop {
        let sinks: Vec<String> = nodes
            .iter()
            .filter(|n| !left.iter().any(|(from, _)| from == *n))
            .cloned()
            .collect();
        if sinks.is_empty() {
            break;
        }
        for n in &sinks {
            nodes.remove(n);
        }
        left.retain(|(_, to)| !sinks.contains(to));
    }
    assert!(nodes.is_empty(), "import cycle among: {nodes:?}");
}

/// The order inside the former cycle, lowest first. A module imports only modules that stand
/// before it in this list (or modules outside the list).
#[test]
fn the_core_is_layered() {
    let order = [
        "agent_env",
        "comments",
        "config",
        "items",
        "github",
        "capabilities",
        "owner_cmd",
        "registry",
        "events",
        "state",
        "ticket",
    ];
    let bad: Vec<_> = edges()
        .into_iter()
        .filter(|(from, to)| {
            match (
                order.iter().position(|m| m == from),
                order.iter().position(|m| m == to),
            ) {
                (Some(f), Some(t)) => t >= f,
                _ => false,
            }
        })
        .collect();
    assert!(bad.is_empty(), "the core imports upward: {bad:#?}");
}

/// The crates below the binary: (manifest, why it must not depend on a workspace crate).
const LOWER_CRATES: &[(&str, &str)] = &[
    (
        "crates/crewboard-protocol/Cargo.toml",
        "protocol is the wire: it imports nothing from the rest of crewboard",
    ),
    (
        "crates/host-lock/Cargo.toml",
        "the host lock and its seams sit below everything else",
    ),
];

/// The names of the workspace crates (the root package and every member) that a manifest lists
/// in a dependency table: `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]` and the
/// same tables under `[target.'cfg(..)']`.
fn workspace_deps(manifest: &str, workspace: &BTreeSet<String>) -> Vec<String> {
    let m: toml::Table = manifest.parse().unwrap();
    let kinds = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut tables: Vec<&toml::Table> = kinds
        .iter()
        .filter_map(|k| m.get(*k).and_then(|t| t.as_table()))
        .collect();
    if let Some(targets) = m.get("target").and_then(|t| t.as_table()) {
        for t in targets.values().filter_map(|t| t.as_table()) {
            tables.extend(
                kinds
                    .iter()
                    .filter_map(|k| t.get(*k).and_then(|d| d.as_table())),
            );
        }
    }
    tables
        .iter()
        .flat_map(|t| t.keys())
        .filter(|k| workspace.contains(k.as_str()))
        .cloned()
        .collect()
}

/// The package names of the workspace: the root package and each member.
fn workspace_crates() -> BTreeSet<String> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root: toml::Table = fs::read_to_string(base.join("Cargo.toml"))
        .unwrap()
        .parse()
        .unwrap();
    root["workspace"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            let path = base.join(m.as_str().unwrap()).join("Cargo.toml");
            let t: toml::Table = fs::read_to_string(path).unwrap().parse().unwrap();
            t["package"]["name"].as_str().unwrap().to_string()
        })
        .collect()
}

/// Cargo stops a crate from importing a crate that it does not depend on, so the crates below
/// the binary stay below as long as their manifests name no workspace crate.
#[test]
fn the_lower_crates_depend_on_no_workspace_crate() {
    let workspace = workspace_crates();
    assert!(
        workspace.contains("crewboard") && workspace.len() > LOWER_CRATES.len(),
        "the workspace members are not found: {workspace:?}"
    );
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (manifest, why) in LOWER_CRATES {
        let text = fs::read_to_string(base.join(manifest)).unwrap();
        let bad = workspace_deps(&text, &workspace);
        assert!(bad.is_empty(), "{manifest} depends on {bad:?}: {why}");
    }
}

#[test]
fn the_manifest_check_sees_a_planted_workspace_dependency() {
    let workspace = set(&["crewboard", "crewboard-protocol", "host-lock"]);
    let planted = "[package]\nname = \"x\"\n\n[dependencies]\nsha2 = \"1\"\n\n\
                   [target.'cfg(unix)'.dev-dependencies]\ncrewboard = { path = \"../..\" }\n";
    assert_eq!(workspace_deps(planted, &workspace), ["crewboard"]);
    assert!(workspace_deps("[dependencies]\nsha2 = \"1\"\n", &workspace).is_empty());
}

/// The production files of `ops` and `lock`, by module path (`ops::tickets::new`, `lock::procs`;
/// a `mod.rs` is the module of its directory), with their tree and the production part of their
/// text.
fn scoped_files() -> BTreeMap<String, (&'static Tree, String)> {
    let mut out = BTreeMap::new();
    for file in source_files() {
        if test_only(&file.path)
            || !matches!(
                file.module.first().map(String::as_str),
                Some("ops" | "lock")
            )
        {
            continue;
        }
        out.insert(
            file.module.join("::"),
            (
                file.tree,
                production(&fs::read_to_string(&file.path).unwrap()),
            ),
        );
    }
    out
}

/// The paths of a `use` tree: `super::{a, b::{c, self}}` gives `super::a`, `super::b::c`,
/// `super::b`.
fn expand_use_tree(tree: &str) -> Vec<String> {
    let tree = tree.trim();
    let Some(open) = tree.find('{') else {
        return vec![tree.to_string()];
    };
    let prefix = &tree[..open];
    let mut parts = Vec::new();
    let (mut depth, mut cur) = (0, String::new());
    for c in tree[open + 1..].chars() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => break,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    parts.push(cur);
    let mut out = Vec::new();
    for part in parts.iter().filter(|p| !p.trim().is_empty()) {
        for e in expand_use_tree(part) {
            out.push(if e == "self" {
                prefix.trim_end_matches(':').to_string()
            } else {
                format!("{prefix}{e}")
            });
        }
    }
    out
}

/// The module that a `crate::`, `super::` or `self::` path starts in, as segments without the
/// leading `crate`. `current` is the module of the importing file.
fn resolve_path(current: &[&str], path: &str) -> Option<Vec<String>> {
    let mut segs = path.split("::").map(str::trim).peekable();
    let mut out: Vec<String> = match segs.next()? {
        "crate" => Vec::new(),
        "self" => current.iter().map(|s| s.to_string()).collect(),
        "super" => {
            let mut m: Vec<String> = current.iter().map(|s| s.to_string()).collect();
            m.pop();
            while segs.peek() == Some(&"super") {
                segs.next();
                m.pop();
            }
            m
        }
        _ => return None,
    };
    out.extend(segs.map(str::to_string));
    Some(out)
}

/// `from -> to` between the files of `ops` and of `lock` (a path into a file or into an item of
/// a file counts as an edge to that file; `ops::tickets` is the file `ops/tickets/mod.rs`). A
/// parent that declares and re-exports its children with a relative `use` does not count as
/// importing them.
fn file_edges() -> BTreeSet<(String, String)> {
    let files = scoped_files();
    let use_stmt = Regex::new(r"\buse\s+([^;]+);").unwrap();
    let inline = Regex::new(r"\b(?:crate|super|self)(?:::\w+)+").unwrap();
    let rename = Regex::new(r"\s+as\s+\w+\s*$").unwrap();
    let mut found = BTreeSet::new();
    for (module, (tree, text)) in &files {
        let code: String = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let current: Vec<&str> = module.split("::").collect();
        let mut paths: Vec<String> = use_stmt
            .captures_iter(&code)
            .flat_map(|c| expand_use_tree(&c[1]))
            .collect();
        let rest = use_stmt.replace_all(&code, "");
        paths.extend(inline.find_iter(&rest).map(|m| m.as_str().to_string()));
        for path in paths {
            let path = rename.replace(path.trim(), "");
            let path = path.trim_end_matches("::*");
            let Some(mut resolved) = resolve_path(&current, path) else {
                continue;
            };
            if path.trim_start().starts_with("crate::") {
                resolved = tree.global(&resolved);
            }
            // The longest prefix that is a file.
            for n in (1..=resolved.len()).rev() {
                let target = resolved[..n].join("::");
                if files.contains_key(&target) {
                    if &target != module {
                        found.insert((module.clone(), target));
                    }
                    break;
                }
            }
        }
    }
    found
}

/// No file of `ops` or `lock` imports, directly or through others, a file that imports it back.
/// The helper that two commands share goes below both (`ctx`, or a module like `assign_checks`);
/// a command never calls a command that calls it. Peels the files without imports and without
/// importers until none is left; what is left on a failure are the edges between the files of
/// the cycles. Seven cycles stood here when the check was written: `start`, `late`, `duties`,
/// `selftest` and `watch` through `load_authority` and `is_coordinator`, and six pairs or
/// triples.
#[test]
fn the_files_of_ops_and_lock_have_no_cycle() {
    let mut left = file_edges();
    assert!(
        left.len() > 50,
        "the file graph looks empty ({} edges): the path scan is broken",
        left.len()
    );
    // Peel the files that import nothing left, and the files that nothing left imports.
    loop {
        let before = left.len();
        let from: BTreeSet<String> = left.iter().map(|(a, _)| a.clone()).collect();
        let to: BTreeSet<String> = left.iter().map(|(_, b)| b.clone()).collect();
        left.retain(|(a, b)| to.contains(a) && from.contains(b));
        if left.len() == before {
            break;
        }
    }
    assert!(
        left.is_empty(),
        "import cycle among files (move the shared function down): {left:#?}"
    );
}

#[test]
fn no_command_reaches_two_levels_up_into_another_command() {
    let bad: Vec<_> = scoped_files()
        .into_iter()
        .filter(|(_, (_, text))| {
            text.lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .any(|l| l.contains("super::super::"))
        })
        .map(|(m, _)| m)
        .collect();
    assert!(bad.is_empty(), "`super::super::` in: {bad:?}");
}

// ---- the backend seam: which files outside `src/github/` still name a GitHub call ----------

/// The marks of a GitHub call in production code: a REST path, a GraphQL call, a call of the
/// HTTP client or of its paging, or a name of the typed REST calls (`github::api`). A file that
/// only calls `board.rs` or `feed.rs` has no mark: these two are on the list themselves.
const GITHUB_CALL_MARKS: &[&str] = &[
    "\"repos/",
    "repos/{",
    "repo_path(",
    "rest_base(",
    ".graphql(",
    "client.get(",
    "client.send(",
    "client.post(",
    ".get_once(",
    ".get_conditional(",
    ".viewer_login(",
    ".viewer_id(",
    ".oauth_scopes(",
    ".rate_limit_of(",
    "paged(",
    "paged_once(",
    "paged_from(",
    "github::api",
    "OverGet(",
    // a raw read of who the token belongs to, under any name of the client
    ".get(\"user\")",
];

/// The marks of `GITHUB_CALL_MARKS` that the production code of `src` holds. A comment line does
/// not count; a comment at the end of a code line does.
fn github_call_marks(src: &str) -> Vec<&'static str> {
    let text: String = production(src)
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    GITHUB_CALL_MARKS
        .iter()
        .copied()
        .filter(|m| text.contains(m))
        .collect()
}

/// The files of `src/` outside `src/github/` that still name a GitHub call, as paths from the
/// repo root. The work on the backend seam (`docs/design/backend-contract.md`) moves these
/// calls into `src/github/`. This list may only get shorter: a file that is not on it must not
/// name a GitHub call, and a file that stopped must leave the list.
const STILL_NAMES_GITHUB: &[&str] = &["src/ops/selftest.rs"];

/// The files outside `src/github/` that call GitHub for another purpose than the backend of a
/// crew, each with its reason. They stay where they are and are not on `STILL_NAMES_GITHUB`.
const NOT_A_CREW_BACKEND: &[(&str, &str)] = &[(
    "src/ops/update_cmd.rs",
    "its own client for the release download of crewboard, not the backend of a crew",
)];

fn files_that_name_github() -> BTreeSet<String> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    source_files()
        .iter()
        .filter(|f| f.tree.dir == "src" && !test_only(&f.path))
        .filter(|f| f.module.first().is_none_or(|m| m != "github"))
        .filter(|f| !github_call_marks(&fs::read_to_string(&f.path).unwrap()).is_empty())
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .filter(|p| !NOT_A_CREW_BACKEND.iter().any(|(e, _)| e == p))
        .collect()
}

#[test]
fn each_named_exception_still_calls_github_and_has_a_reason() {
    assert!(
        NOT_A_CREW_BACKEND.windows(2).all(|w| w[0].0 < w[1].0),
        "NOT_A_CREW_BACKEND must be sorted and unique"
    );
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (path, why) in NOT_A_CREW_BACKEND {
        assert!(!why.trim().is_empty(), "{path} has no reason");
        assert!(
            !STILL_NAMES_GITHUB.contains(path),
            "{path} is a named exception and on STILL_NAMES_GITHUB"
        );
        let text = fs::read_to_string(base.join(path)).unwrap();
        assert!(
            !github_call_marks(&text).is_empty(),
            "{path} names no GitHub call any more. Remove it from NOT_A_CREW_BACKEND"
        );
    }
}

#[test]
fn no_new_file_outside_the_github_module_names_a_github_call() {
    let listed: BTreeSet<String> = STILL_NAMES_GITHUB.iter().map(|s| s.to_string()).collect();
    assert!(
        STILL_NAMES_GITHUB.windows(2).all(|w| w[0] < w[1]),
        "STILL_NAMES_GITHUB must be sorted and unique"
    );
    let found = files_that_name_github();
    let new: Vec<&String> = found.difference(&listed).collect();
    let gone: Vec<&String> = listed.difference(&found).collect();
    assert!(
        new.is_empty(),
        "these files name a GitHub call (a REST path, a GraphQL call or a call of the client) \
         and are not in STILL_NAMES_GITHUB. Put the call into src/github/ instead: {new:#?}"
    );
    assert!(
        gone.is_empty(),
        "these files name no GitHub call any more. Remove them from STILL_NAMES_GITHUB: {gone:#?}"
    );
}

/// The writes of the board have one caller: `Board` in `src/board.rs`, which checks the rules
/// of the crew first ("one writer per field", the size limits, the ids of the options). A file
/// that names one of these calls and is not on this list fails the test.
/// The delete of a built-in workflow has no rule of the crew: its one caller is
/// `src/builtin_workflows.rs`. A status update has one caller: `src/ops/report_status.rs`.
#[test]
fn only_the_board_calls_the_board_writes_of_the_backend() {
    let marks = [
        "board_write(",
        "board_add_issue(",
        "board_add_draft(",
        "board_set_draft_body(",
        "board_add_number_field(",
        "board_set_options(",
    ];
    let allowed = [
        "src/backend/board.rs",
        // the memory backend implements the writes for the unit tests; it calls none of them
        "src/backend/memory.rs",
        "src/board.rs",
        "src/github/board.rs",
    ];
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut callers: BTreeSet<String> = BTreeSet::new();
    for f in source_files().iter().filter(|f| f.tree.dir == "src") {
        let text = fs::read_to_string(&f.path).unwrap();
        if marks.iter().any(|m| text.contains(m)) {
            callers.insert(
                f.path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
    let want: BTreeSet<String> = allowed.iter().map(|s| s.to_string()).collect();
    assert_eq!(callers, want, "the files of src/ that name a board write");
    let deleters: Vec<String> = source_files()
        .iter()
        .filter(|f| f.tree.dir == "src")
        .filter(|f| {
            fs::read_to_string(&f.path)
                .unwrap()
                .contains("board_delete_workflow(")
        })
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        deleters,
        [
            "src/backend/board.rs",
            "src/backend/memory.rs",
            "src/builtin_workflows.rs",
            "src/github/board.rs"
        ],
        "the files of src/ that name the delete of a workflow"
    );
    let posters: Vec<String> = source_files()
        .iter()
        .filter(|f| f.tree.dir == "src")
        .filter(|f| {
            fs::read_to_string(&f.path)
                .unwrap()
                .contains("board_add_status_update(")
        })
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        posters,
        [
            "src/backend/board.rs",
            "src/backend/memory.rs",
            "src/github/board.rs",
            "src/ops/report_status.rs"
        ],
        "the files of src/ that name the post of a status update"
    );
}

/// The writes of an issue have a fixed set of callers: `ticket new` and `ticket split` create
/// one, `split` writes the body of the old one, and the owner `move` and the safety net of the
/// owner route open a closed one again, and `close` closes one (`owner_merge.rs`, the end of
/// every close; the close write is checked on its own, so only that file may name it). A file
/// that names one of these four calls of
/// `Record` and is not on this list fails the test. The same holds for the three label writes
/// of `Record`: `src/labels.rs` is the one file outside the seam that names them. `init` makes
/// the registry issue and the labels of a new board through the setup calls of the GitHub
/// module, which have other names (`new_issue`, `make_label`; see the next test). The test does
/// not see a request that a file builds itself (`selftest` creates labels and issues that way);
/// the ratchet list above is the guard for that.
#[test]
fn the_issue_and_label_writes_of_the_backend_have_a_fixed_set_of_callers() {
    let marks = [
        "create_issue(",
        "set_issue_body(",
        "reopen_issue(",
        "close_issue(",
    ];
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let callers: Vec<String> = source_files()
        .iter()
        .filter(|f| f.tree.dir == "src")
        .filter(|f| {
            let text = fs::read_to_string(&f.path).unwrap();
            marks.iter().any(|m| text.contains(m))
        })
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        callers,
        [
            "src/backend/memory.rs",
            "src/backend/record.rs",
            "src/github/record.rs",
            "src/ops/init.rs",
            "src/ops/owner_move.rs",
            "src/ops/tickets/new.rs",
            "src/ops/tickets/owner_merge.rs",
            "src/ops/tickets/owner_net.rs",
            "src/ops/tickets/split.rs",
        ],
        "the files of src/ that name a write of an issue"
    );
    // the close of an issue has one caller of its own: the end of every close
    let closers: Vec<String> = source_files()
        .iter()
        .filter(|f| f.tree.dir == "src")
        .filter(|f| {
            fs::read_to_string(&f.path)
                .unwrap()
                .contains("close_issue(")
        })
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        closers,
        [
            "src/backend/memory.rs",
            "src/backend/record.rs",
            "src/github/record.rs",
            "src/ops/tickets/owner_merge.rs",
        ],
        "the files of src/ that name the close of an issue"
    );
    // the label writes of `Record`
    let label_marks = ["create_label(", "add_label(", "remove_label("];
    let labellers: Vec<String> = source_files()
        .iter()
        .filter(|f| f.tree.dir == "src")
        .filter(|f| {
            let text = fs::read_to_string(&f.path).unwrap();
            label_marks.iter().any(|m| text.contains(m))
        })
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        labellers,
        [
            "src/backend/memory.rs",
            "src/backend/record.rs",
            "src/github/record.rs",
            "src/labels.rs",
        ],
        "the files of src/ that name a write of a label"
    );
}

/// The trust root read (`Hosting::default_branch_file`: `AUTHORITY.md` and the board file of the
/// default branch) has a fixed set of callers. A new caller fails the test, so it is looked at.
/// The test does not stop a read of a trust file through `repo_file` with a ref; it is a text
/// match on the method name.
#[test]
fn the_trust_root_read_has_a_fixed_set_of_callers() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let callers: Vec<String> = source_files()
        .iter()
        .filter(|f| f.tree.dir == "src" && !test_only(&f.path))
        .filter(|f| {
            fs::read_to_string(&f.path)
                .unwrap()
                .contains("default_branch_file(")
        })
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        callers,
        [
            "src/backend/hosting.rs",
            "src/backend/memory.rs",
            "src/ctx/mod.rs",
            "src/github/hosting.rs",
            "src/ops/join.rs",
        ],
        "the files of src/ that name the trust root read"
    );
}

/// The setup calls of `init` (`src/github/setup.rs`) write a repo: labels, an issue with its
/// lock and pin, a branch, files, a pull request. They name no mark of the ratchet list, so
/// that list does not see a new caller. This test does: only `src/ops/init.rs` names the
/// module. The test is a text match on `github::setup`.
#[test]
fn only_init_calls_the_setup_calls_of_the_github_module() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let callers: Vec<String> = source_files()
        .iter()
        .filter(|f| f.tree.dir == "src")
        .filter(|f| {
            fs::read_to_string(&f.path)
                .unwrap()
                .contains("github::setup")
        })
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        callers,
        ["src/ops/init.rs"],
        "the files of src/ that name the setup calls of the GitHub module"
    );
}

#[test]
fn the_github_call_check_sees_each_planted_mark_and_skips_comments_and_tests() {
    for mark in GITHUB_CALL_MARKS {
        let planted = format!("fn f() {{\n    let x = {mark}1);\n}}\n");
        assert_eq!(github_call_marks(&planted), vec![*mark], "{mark}");
    }
    assert!(github_call_marks("// client.get(\"repos/x\")\nfn f() {}\n").is_empty());
    let in_tests = "fn f() {}\n#[cfg(test)]\nmod tests {\n    fn g() { client.get(1); }\n}\n";
    assert!(github_call_marks(in_tests).is_empty());
}

/// The merge call and the delete of a branch have one caller: `merge`. A file that names
/// `merge_pull(` or `delete_branch(` and is not on this list fails the test.
#[test]
fn only_merge_calls_the_merge_and_the_branch_delete_of_the_backend() {
    let allowed = [
        "src/backend/hosting.rs",
        // the memory backend implements them for the unit tests; it calls none of them
        "src/backend/memory.rs",
        "src/github/hosting.rs",
        "src/ops/tickets/merge.rs",
    ];
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut callers: BTreeSet<String> = BTreeSet::new();
    for f in source_files()
        .iter()
        .filter(|f| f.tree.dir == "src" && !test_only(&f.path))
    {
        let text = fs::read_to_string(&f.path).unwrap();
        if text.contains("merge_pull(") || text.contains("delete_branch(") {
            callers.insert(
                f.path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
    let want: BTreeSet<String> = allowed.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        callers, want,
        "the files of src/ that name merge_pull( or delete_branch("
    );
}

/// The creation of the rule of the default branch has one caller outside the seam:
/// `src/ops/init_rule.rs`, which `init` runs. The trait method has no parameter for the content
/// of the rule. The test does not see a request that a file builds itself; the ratchet list is
/// the guard for that.
#[test]
fn only_init_rule_calls_the_creation_of_the_branch_rule() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let rule_makers: Vec<String> = source_files()
        .iter()
        .filter(|f| f.tree.dir == "src" && !test_only(&f.path))
        .filter(|f| {
            fs::read_to_string(&f.path)
                .unwrap()
                .contains("require_pull_request_on_default_branch(")
        })
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        rule_makers,
        [
            "src/backend/hosting.rs",
            "src/backend/memory.rs",
            "src/github/hosting.rs",
            "src/ops/init_rule.rs",
        ],
        "the files of src/ that name the creation of the branch rule"
    );
}

/// The marks of `marks` that the production code of `src` holds. A comment line does not count,
/// and neither does the inline test module.
fn marks_in<'a>(src: &str, marks: &[&'a str]) -> Vec<&'a str> {
    let text: String = production(src)
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    marks.iter().copied().filter(|m| text.contains(m)).collect()
}

/// The files of `src/` outside `src/github/` whose production code names one of `marks`, as
/// paths from the repo root.
fn files_naming(marks: &[&str]) -> Vec<String> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    source_files()
        .iter()
        .filter(|f| f.tree.dir == "src" && !test_only(&f.path))
        .filter(|f| f.module.first().is_none_or(|m| m != "github"))
        .filter(|f| !marks_in(&fs::read_to_string(&f.path).unwrap(), marks).is_empty())
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The calls that turn a token into a client: the order of an agent command, the order of an
/// owner command, and a client from a token in hand.
const TOKEN_TO_CLIENT_MARKS: &[&str] = &["resolve_token(", "resolve_owner_token(", "Client::new("];

/// The files outside `src/github/` that make a client from a token, each with its reason.
/// `src/ctx/backend.rs` makes the client of every context ([`Backend`]: the agent order or the
/// owner order); the others check a token that the command was given and build no context.
const TOKEN_TO_CLIENT: &[(&str, &str)] = &[
    (
        "src/ctx/backend.rs",
        "the agent order and the owner order of a token: the only client of a context",
    ),
    (
        "src/ops/agent/add/plan.rs",
        "reads the board file with the token of the --env-file of `agent add`; builds no context",
    ),
    (
        "src/ops/crew_token/mod.rs",
        "checks the login and the scopes of a token that `crew-token` was given; builds no context",
    ),
];

/// A new place that turns a token into a client fails this test, so it is looked at: a client
/// from `GH_TOKEN` / `GITHUB_TOKEN` in an owner command would act with a token of an agent.
#[test]
fn the_token_of_a_client_has_a_fixed_set_of_sources() {
    assert!(
        TOKEN_TO_CLIENT.windows(2).all(|w| w[0].0 < w[1].0),
        "TOKEN_TO_CLIENT must be sorted and unique"
    );
    for (path, why) in TOKEN_TO_CLIENT {
        assert!(!why.trim().is_empty(), "{path} has no reason");
    }
    let named: Vec<&str> = TOKEN_TO_CLIENT.iter().map(|(p, _)| *p).collect();
    assert_eq!(
        files_naming(TOKEN_TO_CLIENT_MARKS),
        named,
        "the files of src/ (outside src/github/) that turn a token into a client"
    );
}

/// How often the production code of each file of `src/` (outside `src/github/`) names one of
/// `marks`; a file without one is left out. A count per file, not a set of files: a call that
/// moves from one order of a token to the other changes two counts.
fn calls_per_file(marks: &[&str]) -> Vec<(String, usize)> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    files_naming(marks)
        .into_iter()
        .map(|p| {
            let text = production(&fs::read_to_string(base.join(&p)).unwrap())
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            let n = marks.iter().map(|m| text.matches(m).count()).sum();
            (p, n)
        })
        .collect()
}

fn owned(pins: &[(&str, usize)]) -> Vec<(String, usize)> {
    pins.iter().map(|(p, n)| (p.to_string(), *n)).collect()
}

/// The calls that make the client of an owner command: `--env-file`, else the own `gh` login,
/// never `GH_TOKEN` / `GITHUB_TOKEN`.
const OWNER_CLIENT_MARKS: &[&str] = &["Backend::owner(", "new_owner_client("];

/// The calls that make the client of an agent command: the env file, else `GH_TOKEN` /
/// `GITHUB_TOKEN`, else `gh auth token`.
const AGENT_CLIENT_MARKS: &[&str] = &["Backend::agent(", "new_client("];

/// The owner commands make the owner client, at a fixed number of places per file. An agent
/// command that took the owner client would act with the owner's `gh` login in a plain dir; an
/// owner command that took the agent client would act with `GH_TOKEN`. Either change fails this
/// test or the next one, so it is looked at. A definition counts as a place
/// (`src/ctx/mod.rs`).
#[test]
fn only_the_owner_commands_make_an_owner_client() {
    assert_eq!(
        calls_per_file(OWNER_CLIENT_MARKS),
        owned(&[
            ("src/ctx/mod.rs", 2),
            ("src/ops/approve.rs", 1),
            ("src/ops/audit.rs", 1),
            ("src/ops/force_stop.rs", 1),
            ("src/ops/init.rs", 1),
            ("src/ops/lifecycle.rs", 1),
            ("src/ops/maintainer.rs", 3),
            ("src/ops/owner_move.rs", 1),
            ("src/ops/profile.rs", 1),
            ("src/ops/registry_move.rs", 1),
        ]),
        "the places in src/ (outside src/github/) that make the client of an owner command"
    );
}

/// The places that make the client of an agent command, per file. See
/// [`only_the_owner_commands_make_an_owner_client`].
#[test]
fn the_agent_client_is_made_at_a_fixed_set_of_places() {
    assert_eq!(
        calls_per_file(AGENT_CLIENT_MARKS),
        owned(&[
            ("src/ctx/mod.rs", 3),
            ("src/ops/agent/add/setup.rs", 1),
            ("src/ops/agents.rs", 1),
            ("src/ops/doctor.rs", 2),
            ("src/ops/force_stop.rs", 1),
            ("src/ops/join.rs", 1),
            ("src/ops/mod.rs", 1),
            ("src/ops/profile.rs", 1),
            ("src/ops/readiness.rs", 1),
            ("src/ops/repo_migration.rs", 1),
            ("src/ops/status.rs", 1),
        ]),
        "the places in src/ (outside src/github/) that make the client of an agent command"
    );
}

#[test]
fn the_client_guards_see_each_planted_mark_and_skip_comments_and_tests() {
    let all: Vec<&str> = TOKEN_TO_CLIENT_MARKS
        .iter()
        .chain(OWNER_CLIENT_MARKS)
        .chain(AGENT_CLIENT_MARKS)
        .copied()
        .collect();
    for mark in &all {
        let planted = format!("fn f() {{\n    let c = {mark}x);\n}}\n");
        assert_eq!(marks_in(&planted, &all), vec![*mark], "{mark}");
    }
    assert!(marks_in("// Client::new(t)\nfn f() {}\n", TOKEN_TO_CLIENT_MARKS).is_empty());
    let in_tests = "fn f() {}\n#[cfg(test)]\nmod tests {\n    fn g() { Backend::owner(); }\n}\n";
    assert!(marks_in(in_tests, OWNER_CLIENT_MARKS).is_empty());
}

/// The uses of the concrete client through a context (`ctx.client()`, `ctx.board_and_client()`) in the production code of
/// `src/` outside `src/ctx/` and `src/github/`. A command that reads or writes through a trait of
/// `src/backend/` does not need it; the work on the backend seam moves the uses there. It counts
/// the places that name these calls on a value called `ctx`, not every call: a call through
/// another name or a kept `let client = ctx.client();` counts once or not at all. It makes a new
/// use visible in review; it is no proof.
fn concrete_client_uses() -> usize {
    let call = Regex::new(r"ctx\s*\.(client|board_and_client)\(\)").unwrap();
    source_files()
        .iter()
        .filter(|f| f.tree.dir == "src" && !test_only(&f.path))
        .filter(|f| f.module.first().is_none_or(|m| m != "github" && m != "ctx"))
        .map(|f| {
            let text: String = production(&fs::read_to_string(&f.path).unwrap())
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            call.find_iter(&text).count()
        })
        .sum()
}

/// The number of [`concrete_client_uses`]. It may only go down: lower it when a use moves to a
/// trait of the backend.
const CONCRETE_CLIENT_USES: usize = 125;

#[test]
fn the_uses_of_the_concrete_client_of_a_context_only_go_down() {
    let n = concrete_client_uses();
    assert!(
        n <= CONCRETE_CLIENT_USES,
        "{n} uses of ctx.client() outside src/ctx/ and src/github/, more than \
         {CONCRETE_CLIENT_USES}. Use a trait of src/backend/ instead"
    );
    assert_eq!(
        n, CONCRETE_CLIENT_USES,
        "fewer uses of ctx.client() than before: lower CONCRETE_CLIENT_USES to {n}"
    );
}

/// The modules of `src/backend/mod.rs` that only the unit tests may compile: the memory backend
/// and its tests (plan section 8, rule 6: never in a release build).
const TEST_ONLY_BACKEND_MODS: &[&str] = &[
    "contract_tests",
    "memory",
    "memory_services_tests",
    "memory_tests",
];

/// The modules of `names` that `text` declares without `#[cfg(test)]` on the line before, and
/// the ones it does not declare at all.
fn ungated_mods(text: &str, names: &[&str]) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    names
        .iter()
        .filter(|name| {
            let decl = |l: &&str| {
                l.strip_suffix(&format!("mod {name};"))
                    .is_some_and(|vis| vis.is_empty() || vis.ends_with(' '))
            };
            let at: Vec<usize> = (0..lines.len()).filter(|&i| decl(&lines[i])).collect();
            at.is_empty() || at.iter().any(|&i| i == 0 || lines[i - 1] != "#[cfg(test)]")
        })
        .map(|n| n.to_string())
        .collect()
}

#[test]
fn the_memory_backend_is_compiled_only_for_the_unit_tests() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(base.join("src/backend/mod.rs")).unwrap();
    assert_eq!(
        ungated_mods(&text, TEST_ONLY_BACKEND_MODS),
        Vec::<String>::new(),
        "each of these modules of src/backend/mod.rs must be declared right under #[cfg(test)]"
    );
    // no production code outside the memory backend names it
    assert_eq!(
        files_naming(&["backend::memory", "MemoryBackend"]),
        ["src/backend/memory.rs"],
        "the production code of src/ that names the memory backend"
    );
}

#[test]
fn the_test_only_check_sees_a_planted_module_without_its_gate() {
    let gated = "#[cfg(test)]\npub(crate) mod memory;\n";
    assert!(ungated_mods(gated, &["memory"]).is_empty());
    for planted in [
        "pub(crate) mod memory;\n",
        "#[cfg(test)]\n/// doc\npub(crate) mod memory;\n",
        "#[cfg(feature = \"x\")]\nmod memory;\n",
        "#[cfg(test)]\nmod memory;\nmod memory;\n",
        "",
    ] {
        assert_eq!(
            ungated_mods(planted, &["memory"]),
            ["memory"],
            "{planted:?}"
        );
    }
    // another module with the same end of name is not the module
    assert_eq!(
        ungated_mods("#[cfg(test)]\nmod memory;\nmod in_memory;\n", &["memory"]),
        Vec::<String>::new()
    );
    let in_tests =
        "fn f() {}\n#[cfg(test)]\nmod tests {\n    use crate::backend::memory::MemoryBackend;\n}\n";
    assert!(marks_in(in_tests, &["MemoryBackend"]).is_empty());
    assert_eq!(
        marks_in(
            "use crate::backend::memory::MemoryBackend;\n",
            &["MemoryBackend"]
        ),
        ["MemoryBackend"]
    );
}

/// The traits of the backend seam, each with the one file of the GitHub adapter that
/// implements it. The only other implementation is the memory backend, which only the unit
/// tests compile ([`the_memory_backend_is_compiled_only_for_the_unit_tests`]). The check is a
/// text match: it sees `impl Name for`, `impl<..> Name for` and `impl path::Name for`, and it
/// refuses an import of the trait under another name (`Name as`), which would hide an impl. It
/// cannot see an impl that a macro writes; it makes a new implementation visible in review.
const SEAM_TRAITS: &[(&str, &str)] = &[
    ("BoardStore", "src/github/board.rs"),
    ("Checks", "src/github/checks.rs"),
    ("Hosting", "src/github/hosting.rs"),
    ("Identity", "src/github/identity.rs"),
    ("Record", "src/github/record.rs"),
];

/// `impl` ... `Name for` on one item: a generic list, a path and nested generics before the
/// name are allowed, a `{` or `;` between them is not.
fn impl_of(name: &str) -> Regex {
    Regex::new(&format!(r"\bimpl\b[^{{;]*?\b{name}\s+for\b")).unwrap()
}

/// The files of `src/` whose production code matches `re`, as paths from the repo root.
fn production_files_matching(re: &Regex) -> Vec<String> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    source_files()
        .iter()
        .filter(|f| f.tree.dir == "src" && !test_only(&f.path))
        .filter(|f| re.is_match(&production(&fs::read_to_string(&f.path).unwrap())))
        .map(|f| {
            f.path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[test]
fn each_seam_trait_has_one_production_implementation_the_github_adapter() {
    for (t, adapter) in SEAM_TRAITS {
        let mut want = vec![adapter.to_string(), "src/backend/memory.rs".to_string()];
        want.sort();
        assert_eq!(
            production_files_matching(&impl_of(t)),
            want,
            "the files of src/ that implement {t}"
        );
        let alias = Regex::new(&format!(r"\b{t}\s+as\b")).unwrap();
        assert_eq!(
            production_files_matching(&alias),
            Vec::<String>::new(),
            "an import of {t} under another name"
        );
    }
}

#[test]
fn the_implementation_check_sees_a_planted_impl() {
    let id = impl_of("Identity");
    for planted in [
        "impl Identity for Fake {}",
        "impl<'a> Identity for Fake<'a> {}",
        "impl crate::backend::identity::Identity for Fake {}",
        "impl<T: Into<Vec<u8>>> Identity for Wrap<T> {}",
        "impl<F: Fn() -> String> Identity for F {}",
        "impl<T>\n    Identity\n    for T {}",
    ] {
        assert!(id.is_match(planted), "{planted}");
    }
    for other in [
        "impl IdentityX for Fake {}",
        "impl<T: Identity> Other for T {}",
        "impl Fake { fn f() {} }\nfn g() -> impl Identity {}",
    ] {
        assert!(!id.is_match(other), "{other}");
    }
}

// ---------------------------------------------------------------------------------------------
// The end state of the backend seam (docs/design/architecture.md, "The backend seam"). Rules 1
// and 4 cannot be plain refusals yet: every command still holds the concrete GitHub client
// (`Ctx::client`). They are named lists instead, and each list fails in both directions: a new
// entry fails, and an entry that is not true any more fails too, so a list can only shrink.
// They are text matches on the files that NAME a GitHub type or item: about 130 uses of
// `ctx.client()` reach the concrete client without naming it (the ratchet
// `CONCRETE_CLIENT_USES` counts them), and an alias (`use crate::github as gh`) or a nested
// group (`github::{a::{b}, Client}`) is not seen. None of these forms is in the code today.

/// The production code of the file at `path` (no inline test module, no comment line), and its
/// path from the repo root.
fn production_code(path: &Path) -> (String, String) {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text: String = production(&fs::read_to_string(path).unwrap())
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let rel = path
        .strip_prefix(base)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    (rel, text)
}

/// The production files of `src/` outside `src/github/`, with their code.
fn production_files_outside_github() -> Vec<(String, String)> {
    source_files()
        .iter()
        .filter(|f| f.tree.dir == "src" && !test_only(&f.path))
        .filter(|f| f.module.first().is_none_or(|m| m != "github"))
        .map(|f| production_code(&f.path))
        .collect()
}

/// Rule 1: the concrete GitHub types, each with the pattern that finds it in code.
const CONCRETE_GITHUB_TYPES: &[(&str, &str)] = &[
    ("Client", r"github::Client\b|github::\{[^}]*\bClient\b"),
    ("Rest", r"github::Rest\b|github::\{[^}]*\bRest\b"),
    ("paging", r"github::paging\b|github::\{[^}]*\bpaging\b"),
    ("reqwest", r"\breqwest\b"),
];

/// The concrete GitHub types that `code` names.
fn concrete_github_types(code: &str) -> BTreeSet<&'static str> {
    CONCRETE_GITHUB_TYPES
        .iter()
        .filter(|(_, re)| Regex::new(re).unwrap().is_match(code))
        .map(|(name, _)| *name)
        .collect()
}

/// Rule 1, the files that name a concrete GitHub type for good, each with its reason.
const PERMANENT_GITHUB_TYPES: &[(&str, &str)] = &[
    (
        "src/ctx/backend.rs",
        "makes the client of a context from the agent or the owner order of a token",
    ),
    (
        "src/ops/agent/add/plan.rs",
        "reads the board file with the token of the --env-file of `agent add`",
    ),
    (
        "src/ops/crew_token/mod.rs",
        "checks the login and the scopes of a token that `crew-token` was given",
    ),
    (
        "src/ops/init.rs",
        "setup: makes the board, labels and repo files",
    ),
    (
        "src/ops/init_ci.rs",
        "setup: plans the generated CI workflow",
    ),
    (
        "src/ops/init_rule.rs",
        "setup: makes the rule of the default branch",
    ),
    (
        "src/ops/update_cmd.rs",
        "downloads a release of crewboard; not the backend of a crew",
    ),
];

/// Rule 1, the files that name a concrete GitHub type until the stage "`Ctx` over `&dyn`
/// backends" gives every command the traits instead of the client. The list may only shrink.
const WAITS_FOR_THE_CTX_STAGE: &[&str] = &[
    "src/builtin_workflows.rs",
    "src/ctx/mod.rs",
    "src/feed.rs",
    "src/labels.rs",
    "src/ops/doctor.rs",
    "src/ops/join.rs",
    "src/ops/readiness.rs",
    "src/ops/repo_migration.rs",
    "src/ops/selftest.rs",
    "src/ops/tickets/pr_evidence.rs",
    "src/services/mod.rs",
    "src/services/ticket_loader.rs",
];

/// What is wrong with the lists of rule 1 for the files `found` (file, the types it names).
fn rule1_problems(
    found: &BTreeMap<String, BTreeSet<&'static str>>,
    permanent: &[(&str, &str)],
    waits: &[&str],
) -> Vec<String> {
    let mut out = Vec::new();
    for (file, why) in permanent {
        if why.trim().is_empty() {
            out.push(format!("{file}: PERMANENT_GITHUB_TYPES needs a reason"));
        }
        if waits.contains(file) {
            out.push(format!(
                "{file} is on PERMANENT_GITHUB_TYPES and on WAITS_FOR_THE_CTX_STAGE: keep one"
            ));
        }
    }
    let listed = |f: &str| permanent.iter().any(|(p, _)| *p == f) || waits.contains(&f);
    for (file, types) in found {
        if !listed(file) {
            let names: Vec<&str> = types.iter().copied().collect();
            out.push(format!(
                "{file} names the concrete GitHub type {}: take a trait of src/backend/ (BoardStore, Record, Hosting, Checks, Identity) instead; only a file that must build a client goes on PERMANENT_GITHUB_TYPES, with its reason",
                names.join(", ")
            ));
        }
    }
    for file in permanent.iter().map(|(f, _)| *f) {
        if !found.contains_key(file) {
            out.push(format!(
                "{file} names no concrete GitHub type any more: remove it from PERMANENT_GITHUB_TYPES"
            ));
        }
    }
    for file in waits {
        if !found.contains_key(*file) {
            out.push(format!(
                "{file} names no concrete GitHub type any more: remove it from WAITS_FOR_THE_CTX_STAGE"
            ));
        }
    }
    out
}

#[test]
fn rule1_only_the_named_files_name_a_concrete_github_type() {
    assert!(
        PERMANENT_GITHUB_TYPES.windows(2).all(|w| w[0].0 < w[1].0),
        "PERMANENT_GITHUB_TYPES must be sorted and unique"
    );
    assert!(
        WAITS_FOR_THE_CTX_STAGE.windows(2).all(|w| w[0] < w[1]),
        "WAITS_FOR_THE_CTX_STAGE must be sorted and unique"
    );
    let found: BTreeMap<String, BTreeSet<&'static str>> = production_files_outside_github()
        .into_iter()
        .map(|(f, code)| (f, concrete_github_types(&code)))
        .filter(|(_, t)| !t.is_empty())
        .collect();
    let problems = rule1_problems(&found, PERMANENT_GITHUB_TYPES, WAITS_FOR_THE_CTX_STAGE);
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn rule1_sees_each_planted_type_and_fails_in_both_directions() {
    for (planted, want) in [
        ("use crate::github::Client;", "Client"),
        (
            "use crate::github::{\n    Token,\n    Client,\n};",
            "Client",
        ),
        ("fn f(r: crate::github::Rest) {}", "Rest"),
        ("use crate::github::paging::MAX_PAGES;", "paging"),
        ("let c = reqwest::blocking::Client::new();", "reqwest"),
    ] {
        assert_eq!(
            concrete_github_types(planted),
            BTreeSet::from([want]),
            "{planted}"
        );
    }
    assert!(concrete_github_types("use crate::github::ClientError;").is_empty());
    // a new file, a stale permanent entry, a stale shrinking entry, and a file on both lists
    let found = BTreeMap::from([
        ("src/ops/new.rs".to_string(), BTreeSet::from(["Client"])),
        ("src/feed.rs".to_string(), BTreeSet::from(["Client"])),
    ]);
    let got = rule1_problems(
        &found,
        &[("src/ops/gone.rs", "a reason"), ("src/feed.rs", "x")],
        &["src/feed.rs", "src/labels.rs"],
    );
    assert_eq!(
        got,
        [
            "src/feed.rs is on PERMANENT_GITHUB_TYPES and on WAITS_FOR_THE_CTX_STAGE: keep one",
            "src/ops/new.rs names the concrete GitHub type Client: take a trait of src/backend/ (BoardStore, Record, Hosting, Checks, Identity) instead; only a file that must build a client goes on PERMANENT_GITHUB_TYPES, with its reason",
            "src/ops/gone.rs names no concrete GitHub type any more: remove it from PERMANENT_GITHUB_TYPES",
            "src/labels.rs names no concrete GitHub type any more: remove it from WAITS_FOR_THE_CTX_STAGE",
        ]
    );
}

/// The `github::` items that `code` names: `github::X`, and each item of `github::{X, Y}`.
fn github_items(code: &str) -> BTreeSet<String> {
    let re = Regex::new(r"github::(\{[^}]*\}|\w+)").unwrap();
    let mut out = BTreeSet::new();
    for c in re.captures_iter(code) {
        let m = &c[1];
        match m.strip_prefix('{').and_then(|g| g.strip_suffix('}')) {
            Some(group) => out.extend(
                group
                    .split(',')
                    .map(|i| i.trim().split("::").next().unwrap_or("").trim().to_string())
                    .filter(|i| !i.is_empty()),
            ),
            None => {
                out.insert(m.to_string());
            }
        }
    }
    out
}

/// Is `file` in the command layer of rule 4 (`ops/`, `services/`, `ctx/`, `wake/`, `board.rs`)?
fn in_command_layer(file: &str) -> bool {
    ["src/ops/", "src/services/", "src/ctx/", "src/wake/"]
        .iter()
        .any(|d| file.starts_with(d))
        || file == "src/board.rs"
}

/// Rule 4: each file of the command layer that names an item of `github`, the exact items, and
/// why. `src/wake/` has none. A file or an item that is not here fails, and so does an entry
/// that is not true any more: the map may only shrink.
const COMMAND_LAYER_GITHUB_ITEMS: &[(&str, &[&str], &str)] = &[
    (
        "src/ctx/backend.rs",
        &["Client", "Token", "resolve_owner_token", "resolve_token"],
        "makes the client of a context (rule 1, permanent)",
    ),
    (
        "src/ctx/mod.rs",
        &["Client", "write_cap"],
        "the context holds the client until the Ctx stage; the write cap of a wake",
    ),
    (
        "src/ops/agent/add/plan.rs",
        &["Client", "Token"],
        "checks a given token (rule 1, permanent)",
    ),
    (
        "src/ops/crew_token/mod.rs",
        &["Client", "Token"],
        "checks a given token (rule 1, permanent)",
    ),
    ("src/ops/doctor.rs", &["Client"], "waits for the Ctx stage"),
    (
        "src/ops/init.rs",
        &["Client", "board", "projects", "setup"],
        "setup (rule 2): the board, its fields and views, labels and repo files",
    ),
    ("src/ops/init_ci.rs", &["Client"], "setup (rule 2)"),
    ("src/ops/init_rule.rs", &["Client"], "setup (rule 2)"),
    ("src/ops/join.rs", &["Client"], "waits for the Ctx stage"),
    (
        "src/ops/readiness.rs",
        &["Client"],
        "waits for the Ctx stage",
    ),
    (
        "src/ops/repo_migration.rs",
        &["Client"],
        "waits for the Ctx stage",
    ),
    (
        "src/ops/selftest.rs",
        &["Client", "api", "is_already_exists"],
        "waits for the owner (STILL_NAMES_GITHUB)",
    ),
    (
        "src/ops/tickets/pr_evidence.rs",
        &["Client"],
        "waits for the Ctx stage",
    ),
    (
        "src/ops/update_cmd.rs",
        &["test_api_base"],
        "the release download reads the test base of the API (rule 1, permanent)",
    ),
    (
        "src/ops/watch.rs",
        &["write_cap"],
        "the write cap of a wake, a fact of the client",
    ),
    (
        "src/services/mod.rs",
        &["Client"],
        "waits for the Ctx stage",
    ),
    (
        "src/services/ticket_loader.rs",
        &["Client", "record"],
        "waits for the Ctx stage",
    ),
];

/// What is wrong with the map of rule 4 for the files `found` (file, the items it names).
fn rule4_problems(
    found: &BTreeMap<String, BTreeSet<String>>,
    map: &[(&str, &[&str], &str)],
) -> Vec<String> {
    let mut out = Vec::new();
    for (file, items, why) in map {
        if why.trim().is_empty() {
            out.push(format!("{file}: COMMAND_LAYER_GITHUB_ITEMS needs a reason"));
        }
        let have = found.get(*file).cloned().unwrap_or_default();
        for item in *items {
            if !have.contains(*item) {
                out.push(format!(
                    "{file} names github::{item} no more: remove {item} from its line in COMMAND_LAYER_GITHUB_ITEMS"
                ));
            }
        }
        for item in &have {
            if !items.contains(&item.as_str()) {
                out.push(format!(
                    "{file} names github::{item}, which its line in COMMAND_LAYER_GITHUB_ITEMS does not list: take a trait of src/backend/ instead; a new GitHub call belongs in src/github/ behind a trait"
                ));
            }
        }
    }
    for (file, items) in found {
        if !map.iter().any(|(f, _, _)| f == file) {
            let names: Vec<&str> = items.iter().map(String::as_str).collect();
            out.push(format!(
                "{file} names github::{{{}}} and is not in COMMAND_LAYER_GITHUB_ITEMS: the command layer reaches GitHub through a trait of src/backend/ only",
                names.join(", ")
            ));
        }
    }
    out
}

#[test]
fn rule4_the_command_layer_names_only_the_listed_github_items() {
    assert!(
        COMMAND_LAYER_GITHUB_ITEMS
            .windows(2)
            .all(|w| w[0].0 < w[1].0),
        "COMMAND_LAYER_GITHUB_ITEMS must be sorted and unique"
    );
    assert!(
        COMMAND_LAYER_GITHUB_ITEMS
            .iter()
            .all(|(f, _, _)| in_command_layer(f)),
        "COMMAND_LAYER_GITHUB_ITEMS names a file outside the command layer"
    );
    let found: BTreeMap<String, BTreeSet<String>> = production_files_outside_github()
        .into_iter()
        .filter(|(f, _)| in_command_layer(f))
        .map(|(f, code)| (f, github_items(&code)))
        .filter(|(_, i)| !i.is_empty())
        .collect();
    assert!(
        !found.keys().any(|f| f.starts_with("src/wake/")),
        "src/wake/ names an item of github: {found:?}"
    );
    let problems = rule4_problems(&found, COMMAND_LAYER_GITHUB_ITEMS);
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn rule4_sees_each_planted_item_and_fails_in_both_directions() {
    assert_eq!(
        github_items(
            "use crate::github::board::{default_color, graphql_root};\nfn f(c: &crate::github::Client) {}\nuse crate::github::{Token,\n    write_cap::WriteCap};"
        ),
        BTreeSet::from(["Client", "Token", "board", "write_cap"].map(String::from))
    );
    let found = BTreeMap::from([
        (
            "src/ops/doctor.rs".to_string(),
            BTreeSet::from(["Client".to_string(), "Rest".to_string()]),
        ),
        (
            "src/wake/new.rs".to_string(),
            BTreeSet::from(["Client".to_string()]),
        ),
    ]);
    let got = rule4_problems(
        &found,
        &[
            ("src/ops/doctor.rs", &["Client", "optional"], "a reason"),
            ("src/ops/join.rs", &["Client"], "a reason"),
        ],
    );
    assert_eq!(
        got,
        [
            "src/ops/doctor.rs names github::optional no more: remove optional from its line in COMMAND_LAYER_GITHUB_ITEMS",
            "src/ops/doctor.rs names github::Rest, which its line in COMMAND_LAYER_GITHUB_ITEMS does not list: take a trait of src/backend/ instead; a new GitHub call belongs in src/github/ behind a trait",
            "src/ops/join.rs names github::Client no more: remove Client from its line in COMMAND_LAYER_GITHUB_ITEMS",
            "src/wake/new.rs names github::{Client} and is not in COMMAND_LAYER_GITHUB_ITEMS: the command layer reaches GitHub through a trait of src/backend/ only",
        ]
    );
}

/// Rule 5: the modules that judge (no input or output of their own), and the modules they must
/// not import: the backend, the GitHub adapter and the command layer.
const JUDGE_MODULES: &[&str] = &["domain", "events", "registry", "rules", "ticket"];
const NOT_FOR_A_JUDGE: &[&str] = &[
    "backend", "board", "cli", "ctx", "feed", "github", "ops", "services", "wake",
];

/// The module edges that break rule 5 (direct imports only: a judging module may import a data
/// type through another module, for example `items`).
fn rule5_problems(edges: &BTreeSet<(String, String)>) -> Vec<String> {
    edges
        .iter()
        .filter(|(from, to)| {
            JUDGE_MODULES.contains(&from.as_str()) && NOT_FOR_A_JUDGE.contains(&to.as_str())
        })
        .map(|(from, to)| {
            format!(
                "{from} imports {to}: {from} judges facts and does no input or output; let its caller read through {to} and pass the facts in"
            )
        })
        .collect()
}

#[test]
fn rule5_the_judging_modules_import_no_backend_and_no_command() {
    let e = edges();
    for m in JUDGE_MODULES {
        assert!(
            e.iter().any(|(from, _)| from == m),
            "the scan sees no import of {m}: the check would not fire"
        );
    }
    let problems = rule5_problems(&e);
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn rule5_sees_a_planted_edge() {
    let planted = BTreeSet::from([
        ("events".to_string(), "feed".to_string()),
        ("events".to_string(), "base".to_string()),
        ("ops".to_string(), "github".to_string()),
    ]);
    assert_eq!(
        rule5_problems(&planted),
        [
            "events imports feed: events judges facts and does no input or output; let its caller read through feed and pass the facts in"
        ]
    );
}
