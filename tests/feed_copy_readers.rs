//! Who reads the local copy of the comment feed (spec/events#the-local-copy-of-the-feed).
//!
//! The copy is a local file that the model of an agent can write. So only the report of `status`
//! may read it. No command that decides may: not `poll`, `watch`, `assign`, `take`, `done`,
//! `verify`, `merge`, `close`, and not `status --check` or `audit`. This test reads the sources:
//! the file is opened in one function (`state::feed_copy::load`), which one function calls
//! (`feed::whole_feed`), which `status` and `audit` call, and `audit` passes no file.
//! `tests/component/fake_feed_copy.rs` runs the commands against a planted copy.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panic"
)]

use std::fs;
use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The source files under `src/` and `crates/` that contain `needle`, as paths from the root.
fn files_with(needle: &str) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all = Vec::new();
    sources(&root.join("src"), &mut all);
    sources(&root.join("crates"), &mut all);
    assert!(all.len() > 100, "the scan found {} files", all.len());
    let mut hits: Vec<String> = all
        .iter()
        .filter(|p| fs::read_to_string(p).unwrap().contains(needle))
        .map(|p| {
            p.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    hits.sort();
    hits
}

fn squeezed(rel: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel))
        .unwrap()
        .split_whitespace()
        .collect()
}

#[test]
fn only_the_report_of_status_reads_the_local_copy_of_the_feed() {
    // the module of the file: used by the feed (load, save) and by `status` (the path)
    assert_eq!(
        files_with("feed_copy::"),
        ["src/feed.rs", "src/ops/status.rs"]
    );
    assert_eq!(files_with("mod feed_copy;"), ["src/state.rs"]);
    assert_eq!(files_with("feed_copy::load("), ["src/feed.rs"]);
    assert_eq!(files_with("feed_copy::path_of("), ["src/ops/status.rs"]);
    // the read of the whole feed: `status` and `audit`
    assert_eq!(
        files_with("whole_feed("),
        ["src/feed.rs", "src/ops/audit.rs", "src/ops/status.rs"]
    );
    // also under another name: an import with an alias or a glob still names the module or
    // the function
    assert_eq!(
        files_with("feed_copy"),
        [
            "src/feed.rs",
            "src/ops/status.rs",
            "src/state.rs",
            "src/state/feed_copy.rs"
        ]
    );
    assert_eq!(
        files_with("state::feed_copy"),
        ["src/feed.rs", "src/ops/status.rs"]
    );
    assert_eq!(files_with("state::*"), Vec::<String>::new());
    // an import of the function (plain, in a list or with an alias) is in no file: each of
    // the two callers names it as `feed::whole_feed(`
    for import in ["whole_feed as", "whole_feed,", "whole_feed}", "whole_feed;"] {
        assert_eq!(files_with(import), Vec::<String>::new(), "{import}");
    }
    assert_eq!(files_with("feed::*"), Vec::<String>::new());
    // the two commands of `status` are called from the command line only, and its read of
    // the feed is private to the file
    assert_eq!(files_with("ops::status::run("), ["src/cli/watch.rs"]);
    assert_eq!(files_with("ops::status::check("), ["src/cli/watch.rs"]);
    assert_eq!(files_with("use crate::ops::status"), Vec::<String>::new());
    assert_eq!(files_with("read_snapshot"), ["src/ops/status.rs"]);
    assert!(squeezed("src/ops/status.rs").contains("fnread_snapshot(g:&Global,full:bool)"));
    assert!(!squeezed("src/ops/status.rs").contains("pubfnread_snapshot"));
    // `audit` passes no file and asks for the full read
    let audit = squeezed("src/ops/audit.rs");
    assert_eq!(audit.matches("whole_feed(").count(), 1);
    assert!(audit.contains("feed::whole_feed(ctx.client(),repo,None,true,"));
    // `status`: one read, in the snapshot; `--check` asks for the full read
    let status = squeezed("src/ops/status.rs");
    assert_eq!(status.matches("whole_feed(").count(), 1);
    assert!(status.contains("feed::whole_feed(ctx.client(),repo,copy.as_deref(),full,"));
    assert_eq!(status.matches("read_snapshot(g,").count(), 2);
    assert!(status.contains("pubfncheck(g:&Global,json_out:bool)->(String,CbResult<()>){"));
    assert!(status.contains("letread=read_snapshot(g,true).and_then("));
    assert!(status.contains("letsnap=read_snapshot(g,view.full)?;"));
    // in the feed, a full read does not load the file
    let feed = squeezed("src/feed.rs");
    assert!(feed.contains("letusable=matchread.copy.filter(|_|!read.full){None=>None,"));
}
