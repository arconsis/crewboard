//! `verify --run-check` (spec/ci#checks-that-the-tool-runs), against the fake GitHub and a real
//! git repo: the tool makes a clean checkout of the commit of the `done`, runs the named checks
//! of AUTHORITY.md without a shell, and writes the local-run line of the verify itself.

use crate::support::authority::{NEEDS_OWNER_ALL, authority_with};
use crate::support::board::{Agent, FakeBoard, Out, REPO};
use crate::support::cli::writes;
use crewboard::rules::Role;
use std::path::{Path, PathBuf};
use std::process::Command;

const CHECKS: &str = "ci_mode: local\ncheck_env: [IT_WORDS]\ncheck_timeout: 2\nchecks:\n  - slow: sleep 30\n  - missing: no-such-program-of-this-test\n  - env: sh -c 'test \"$IT_WORDS\" = abc && test -z \"$IT_OTHER\"'\n  - marker: sh -c 'test -f marker && echo ok-from-check'\n  - clean: sh -c 'test ! -e untracked && test -z \"$GH_TOKEN\"'\n  - script: ./check.sh one\n  - red: sh -c 'echo boom; exit 3'\n  - fixed: sh -c 'test -f fixed'\n";

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

struct Case {
    fake: FakeBoard,
    c: Agent,
    ts: String,
    /// The checkout of the coordinator; `origin` is a repo whose path ends with the repo name.
    work: PathBuf,
    state: PathBuf,
    sha: String,
    /// The number of the PR.
    pr: u64,
    _tmp: tempfile::TempDir,
}

/// A ticket in Review with a local-run `done` whose head is a real commit. The checkout of the
/// coordinator has an untracked file, which a clean checkout must not have.
fn case() -> Case {
    case_gate("the checks pass")
}

/// [`case`] with the Gate line of the ticket.
fn case_gate(gate: &str) -> Case {
    case_gate_with(gate, CHECKS)
}

/// [`case_gate`] with these keys of AUTHORITY.md after the usual ones.
fn case_gate_with(gate: &str, keys: &str) -> Case {
    let (k, b, url) = case_taken_with(gate, keys);
    let o = k.fake.run(
        &b.dir,
        &[
            "done",
            &k.ts,
            "--pr",
            &url,
            "--sha",
            &k.sha,
            "--local-run",
            "host-b: ./check.sh one rc=0, log /tmp/x.log",
        ],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    k
}

/// A ticket In Progress with an open PR whose head is a real commit, before any `done`: the
/// case, the dev agent and the URL of the PR.
fn case_taken(gate: &str) -> (Case, Agent, String) {
    case_taken_with(gate, CHECKS)
}

/// [`case_taken`] with these keys of AUTHORITY.md after the usual ones.
fn case_taken_with(gate: &str, keys: &str) -> (Case, Agent, String) {
    let tmp = tempfile::tempdir().unwrap();
    let origin = tmp.path().join("origin").join(REPO);
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "-b", "main"]);
    std::fs::write(origin.join("marker"), "x\n").unwrap();
    std::fs::write(
        origin.join("check.sh"),
        "#!/bin/sh\ntest \"$1\" = one && test -f marker && echo script-ran-in \"$(pwd)\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(
        origin.join("check.sh"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-q", "-m", "work"]);
    let sha = git(&origin, &["rev-parse", "HEAD"]);
    let work = tmp.path().join("work");
    git(
        tmp.path(),
        &["clone", "-q", &origin.to_string_lossy(), "work"],
    );
    std::fs::write(work.join("untracked"), "left by a person\n").unwrap();

    let fake = FakeBoard::new();
    let c = fake.agent("codex@fake-c", Role::Coordinator);
    let b = fake.agent("hermes@fake-b", Role::Dev);
    fake.file(
        "AUTHORITY.md",
        &authority_with("fake-owner", NEEDS_OWNER_ALL, keys),
    );
    let t = fake.ticket_issue(
        "IT run check",
        &format!("Goal: x.\n\nGate: {gate}\n"),
        &["crew:work"],
    );
    let ts = t.to_string();
    assert_eq!(fake.run(&c.dir, &["assign", &ts, "--to", &b.name]).code, 0);
    assert_eq!(fake.run(&b.dir, &["take", &ts]).code, 0);
    let pr = fake.pr_for(t, &b.name);
    fake.set_pr_head(pr.number, &sha);
    let state = tmp.path().join("state");
    let url = pr.url.clone();
    (
        Case {
            fake,
            c,
            ts,
            work,
            state,
            sha,
            pr: pr.number,
            _tmp: tmp,
        },
        b,
        url,
    )
}

fn verify(k: &Case, extra: &[&str]) -> Out {
    let mut args = vec!["verify", k.ts.as_str()];
    args.extend_from_slice(extra);
    k.fake.run_env(
        &k.c.dir,
        &k.work,
        &args,
        &[
            ("XDG_STATE_HOME", &k.state.to_string_lossy()),
            ("IT_WORDS", "abc"),
            ("IT_OTHER", "not listed"),
        ],
    )
}

fn work_trees(k: &Case) -> usize {
    git(&k.work, &["worktree", "list"]).lines().count()
}

#[test]
fn the_tool_runs_the_checks_on_a_clean_checkout_and_writes_the_line_itself() {
    let k = case();
    let o = verify(
        &k,
        &[
            "--run-check",
            "marker",
            "--run-check",
            "clean",
            "--run-check",
            "script",
            // a variable that check_env names reaches the check; another one does not
            "--run-check",
            "env",
        ],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    // the signed verify has the line of the tool, with each check and the commit
    let body = k
        .fake
        .comments_of(k.ts.parse().unwrap())
        .into_iter()
        .map(|(_, _, b)| b)
        .find(|b| b.contains("coordinator-local-gate:"))
        .unwrap_or_else(|| panic!("no verify with a gate line: {}", o.all()));
    let line = body
        .lines()
        .find(|l| l.starts_with("coordinator-local-gate:"))
        .unwrap();
    assert!(
        line.starts_with("coordinator-local-gate: tool-run fake-c: marker rc=0 "),
        "{line}"
    );
    assert!(
        line.contains("clean rc=0") && line.contains("script rc=0"),
        "{line}"
    );
    assert!(
        line.contains(&format!("clean checkout of {}", &k.sha[..12])),
        "{line}"
    );
    // the logs stay, the work tree is gone, and the checkout of the coordinator is as it was
    let runs = k.state.join("crewboard").join("check-runs");
    let run = std::fs::read_dir(&runs)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let log = std::fs::read_to_string(run.join("marker.log")).unwrap();
    assert_eq!(log.trim(), "ok-from-check");
    let script = std::fs::read_to_string(run.join("script.log")).unwrap();
    assert!(
        script.contains("script-ran-in") && script.contains("tree"),
        "{script}"
    );
    assert!(!run.join("tree").exists());
    assert_eq!(work_trees(&k), 1);
    assert!(k.work.join("untracked").exists());
}

#[test]
fn a_check_that_fails_is_refused_with_its_log_and_writes_nothing() {
    let k = case();
    let before = writes(&k.fake);
    let o = verify(&k, &["--run-check", "marker", "--run-check", "red"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-failed"), "{}", o.all());
    assert!(o.stderr.contains("check red exited 3"), "{}", o.all());
    assert!(o.stderr.contains("| boom"), "{}", o.all());
    assert!(
        o.stderr.contains("verify") && o.stderr.contains("--fail"),
        "{}",
        o.all()
    );
    assert_eq!(writes(&k.fake), before, "{}", o.all());
    assert_eq!(work_trees(&k), 1);
}

#[test]
fn an_unknown_check_a_typed_tool_line_and_a_foreign_checkout_are_refused_before_any_run() {
    let k = case();
    let before = writes(&k.fake);
    let o = verify(&k, &["--run-check", "tests"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-unknown"), "{}", o.all());
    assert!(
        o.stderr
            .contains("AUTHORITY.md has: slow, missing, env, marker, clean, script, red, fixed"),
        "{}",
        o.all()
    );
    // a model cannot type the line of the tool: not as the text, not in another spelling, and
    // not as a line of the note
    for args in [
        &["--local-run", "tool-run fake-c: marker rc=0"][..],
        &["--local-run", "Tool-Run fake-c: marker rc=0"],
        &["--local-run", "[tool-run] fake-c: marker rc=0"],
        &[
            "--local-run",
            "fake-c: looked at it rc=0",
            "--body",
            "ok\ncoordinator-local-gate: tool-run fake-c: marker rc=0",
        ],
    ] {
        let o = verify(&k, args);
        assert_eq!(o.code, 2, "{args:?}: {}", o.all());
        assert!(o.stderr.contains("rule=local-gate-invalid"), "{}", o.all());
    }
    // --run-check with a typed line or with --fail is a usage error
    let o = verify(&k, &["--run-check", "marker", "--local-run", "x: y rc=0"]);
    assert_eq!(o.code, 64, "{}", o.all());
    // a checkout of another repo
    let other = k.work.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q"]);
    git(
        &other,
        &[
            "remote",
            "add",
            "origin",
            "https://example.org/some/other.git",
        ],
    );
    let o = verify(
        &k,
        &[
            "--run-check",
            "marker",
            "--work-dir",
            &other.to_string_lossy(),
        ],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(o.stderr.contains("another repo"), "{}", o.all());
    assert_eq!(writes(&k.fake), before);
    assert!(!k.state.join("crewboard").join("check-runs").exists());
}

#[test]
fn no_check_runs_for_a_writer_that_may_not_verify_or_for_a_protected_path() {
    let k = case();
    let runs = k.state.join("crewboard").join("check-runs");
    // a dev agent: refused by the rule of verify, before any code of the PR runs
    let b = k.fake.agent("hermes-2@fake-d", Role::Dev);
    let o = k.fake.run_env(
        &b.dir,
        &k.work,
        &["verify", &k.ts, "--run-check", "marker"],
        &[("XDG_STATE_HOME", &k.state.to_string_lossy())],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(!runs.exists(), "{}", o.all());
    // a PR that changes a protected path: the owner merges it; no check runs
    k.fake.set_pr_files(k.pr, &[".github/workflows/ci.yml"]);
    let o = verify(&k, &["--run-check", "marker"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("rule=protected-path-owner-merge"),
        "{}",
        o.all()
    );
    assert!(!runs.exists(), "{}", o.all());
}

#[test]
fn a_head_that_is_not_the_commit_of_the_done_runs_nothing_and_fails_the_verify() {
    let k = case();
    k.fake
        .set_pr_head(k.pr, "1111111111111111111111111111111111111111");
    let o = verify(&k, &["--run-check", "marker"]);
    // the failure of every verify for a moved head: a signed fail, and no run
    assert!(
        !k.state.join("crewboard").join("check-runs").exists(),
        "{}",
        o.all()
    );
    let all = o.all();
    assert!(all.contains("head") && !all.contains("tool-run"), "{all}");
    let bodies: Vec<String> = k
        .fake
        .comments_of(k.ts.parse().unwrap())
        .into_iter()
        .map(|(_, _, b)| b)
        .collect();
    assert!(!bodies.iter().any(|b| b.contains("tool-run")), "{bodies:?}");
}

/// `tick` of a headless copy of the coordinator, with or without a checkout.
fn tick(k: &Case, headless: &Path, with_checkout: bool) -> Out {
    let work = k.work.to_string_lossy().into_owned();
    let mut args = vec!["tick"];
    if with_checkout {
        args.extend_from_slice(&["--work-dir", &work]);
    }
    k.fake.run_env(
        headless,
        k.work.parent().unwrap(),
        &args,
        &[
            ("XDG_STATE_HOME", &k.state.to_string_lossy()),
            ("IT_WORDS", "abc"),
        ],
    )
}

fn headless_of(k: &Case) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    crate::support::headless::copy_headless(&k.c, d.path());
    d
}

fn gate_lines(k: &Case) -> Vec<String> {
    k.fake
        .comments_of(k.ts.parse().unwrap())
        .into_iter()
        .map(|(_, _, b)| b)
        .filter(|b| b.contains("coordinator-local-gate:"))
        .collect()
}

#[test]
fn the_headless_tick_runs_the_checks_of_a_typed_gate_and_verifies_but_never_merges() {
    let k = case_gate("checks: marker, clean");
    let h = headless_of(&k);
    // without a checkout the ticket is left, and nothing runs
    let before = writes(&k.fake);
    let o = tick(&k, h.path(), false);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("no checkout to run them in"),
        "{}",
        o.all()
    );
    assert_eq!(writes(&k.fake), before);
    // with a checkout: the tool runs both checks and writes the verify
    let o = tick(&k, h.path(), true);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
    let lines = gate_lines(&k);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("coordinator-local-gate: tool-run fake-c: marker rc=0")
            && lines[0].contains("clean rc=0"),
        "{}",
        lines[0]
    );
    // no merge: a person merges a ticket with a checks Gate
    let merges = k
        .fake
        .requests()
        .into_iter()
        .filter(|r| r.method == "PUT" && r.path.ends_with("/merge"))
        .count();
    assert_eq!(merges, 0);
    // the next tick runs nothing again
    let before = writes(&k.fake);
    let o = tick(&k, h.path(), true);
    assert!(
        o.stdout.contains("its checks passed (verified)"),
        "{}",
        o.all()
    );
    assert_eq!(writes(&k.fake), before);
    assert_eq!(work_trees(&k), 1);
}

#[test]
fn a_failed_check_of_a_typed_gate_is_a_signed_fail_without_the_output_of_the_pr() {
    let k = case_gate("checks: marker, red");
    let h = headless_of(&k);
    let o = tick(&k, h.path(), true);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("verify FAIL"), "{}", o.all());
    let bodies: Vec<String> = k
        .fake
        .comments_of(k.ts.parse().unwrap())
        .into_iter()
        .map(|(_, _, b)| b)
        .collect();
    let fail = bodies
        .iter()
        .find(|b| {
            b.contains(
                "the tool ran the checks of the Gate: check red exited 3 on a clean checkout of",
            )
        })
        .unwrap_or_else(|| panic!("no fail with the fact: {bodies:?}"));
    // the output of the check stays in the log: it is text of the PR
    assert!(!fail.contains("boom"), "{fail}");
    assert!(!bodies.iter().any(|b| b.contains("tool-run")), "{bodies:?}");
    // the next tick does not run the checks again for the same done
    let runs = k.state.join("crewboard").join("check-runs");
    let n = std::fs::read_dir(&runs).unwrap().count();
    let o = tick(&k, h.path(), true);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(std::fs::read_dir(&runs).unwrap().count(), n, "{}", o.all());
}

#[test]
fn a_gate_with_one_more_word_is_prose_and_the_headless_tick_runs_nothing() {
    let k = case_gate("checks: marker and the page is unchanged");
    let h = headless_of(&k);
    let before = writes(&k.fake);
    let o = tick(&k, h.path(), true);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("left for the interactive coordinator"),
        "{}",
        o.all()
    );
    assert_eq!(writes(&k.fake), before);
    assert!(!k.state.join("crewboard").join("check-runs").exists());
}

#[test]
fn a_check_that_runs_too_long_fails_and_one_that_cannot_start_is_not_a_fail() {
    let k = case();
    let before = writes(&k.fake);
    // the limit of AUTHORITY.md is 2 seconds: the check is stopped, and that is a failed check
    let o = verify(&k, &["--run-check", "slow"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-failed"), "{}", o.all());
    assert!(
        o.stderr
            .contains("check slow ran longer than its limit of 2s"),
        "{}",
        o.all()
    );
    // a program that is not on the host is a fault of the host, not of the dev
    let o = verify(&k, &["--run-check", "missing"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(
        o.stderr.contains("cannot start on this host"),
        "{}",
        o.all()
    );
    assert_eq!(writes(&k.fake), before);
    assert_eq!(work_trees(&k), 1);
}

#[test]
fn a_merged_pr_gets_no_pass_that_claims_a_run() {
    let k = case();
    k.fake.merge_pr(k.pr);
    let before = writes(&k.fake);
    let o = verify(&k, &["--run-check", "marker"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(o.stderr.contains("closed or merged"), "{}", o.all());
    assert_eq!(writes(&k.fake), before);
    assert!(!k.state.join("crewboard").join("check-runs").exists());
}

#[test]
fn the_headless_tick_runs_no_check_whose_file_a_pr_can_change_and_no_program_that_is_missing() {
    // `script` runs ./check.sh, which no protected path covers
    let k = case_gate("checks: script");
    let h = headless_of(&k);
    let before = writes(&k.fake);
    let o = tick(&k, h.path(), true);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("rule=check-not-run") || o.stdout.contains("check-not-run"),
        "{}",
        o.all()
    );
    assert!(
        o.stdout.contains("an unattended run needs every file"),
        "{}",
        o.all()
    );
    assert_eq!(writes(&k.fake), before, "{}", o.all());
    // a missing program sends nothing back to the dev, and the next tick tries again
    let k = case_gate("checks: missing");
    let h = headless_of(&k);
    let before = writes(&k.fake);
    for _ in 0..2 {
        let o = tick(&k, h.path(), true);
        assert_eq!(o.code, 0, "{}", o.all());
        assert!(
            o.stdout.contains("cannot start on this host"),
            "{}",
            o.all()
        );
    }
    assert_eq!(writes(&k.fake), before);
}

fn check(k: &Case, dir: &Path, args: &[&str]) -> Out {
    let mut all = vec!["check"];
    all.extend_from_slice(args);
    k.fake.run_env(
        dir,
        &k.work,
        &all,
        &[
            ("XDG_STATE_HOME", &k.state.to_string_lossy()),
            ("IT_WORDS", "abc"),
            ("IT_OTHER", "not listed"),
        ],
    )
}

/// `crewboard check` (spec/ci#checks-before-a-delivery): the run of `verify --run-check` on a
/// commit of the caller, without a ticket and without a write.
#[test]
fn check_runs_the_named_checks_on_a_clean_checkout_of_head_and_writes_nothing() {
    let k = case();
    let n = k.ts.parse().unwrap();
    let before = k.fake.comments_of(n).len();
    let w = writes(&k.fake);
    {
        let o = check(&k, &k.c.dir, &["marker", "clean", "script", "env"]);
        assert_eq!(o.code, 0, "{}", o.all());
        assert!(
            o.stdout.contains("ok    marker: rc=0 ")
                && o.stdout.contains("ok    clean: rc=0 ")
                && o.stdout.contains("ok    script: rc=0 ")
                && o.stdout.contains("ok    env: rc=0 "),
            "{}",
            o.all()
        );
        let last = o.stdout.lines().last().unwrap();
        assert!(
            last.starts_with(&format!(
                "4 checks passed on a clean checkout of {}. Checks from AUTHORITY.md on the default branch of ",
                &k.sha[..12]
            )) && last.ends_with("Nothing was written to the board"),
            "{last}"
        );
        // the checkout of the caller has a file that no commit holds: the note says so
        assert!(
            o.stderr.contains("has changes that no commit holds"),
            "{}",
            o.all()
        );
    }
    assert_eq!(writes(&k.fake), w, "check wrote to GitHub");
    assert_eq!(k.fake.comments_of(n).len(), before);
    assert_eq!(work_trees(&k), 1, "the work tree of the run is removed");
}

#[test]
fn check_without_a_name_runs_every_check_in_order_and_stops_at_the_first_that_fails() {
    let k = case();
    // the first check of the file is `slow`, and the limit of the file is 2 seconds
    let o = check(&k, &k.c.dir, &[]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-failed"), "{}", o.all());
    assert!(
        o.stderr
            .contains("check slow ran longer than its limit of 2s"),
        "{}",
        o.all()
    );
    // no later check ran, and the text names no ticket to send back
    assert!(!o.stderr.contains("check missing:"), "{}", o.all());
    assert!(!o.stderr.contains("crewboard verify"), "{}", o.all());
    assert_eq!(work_trees(&k), 1);

    let o = check(&k, &k.c.dir, &["red"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("check red exited 3") && o.stderr.contains("| boom"),
        "{}",
        o.all()
    );
    let o = check(&k, &k.c.dir, &["nope"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-unknown"), "{}", o.all());
}

#[test]
fn check_tries_the_checks_of_a_draft_file_without_a_board_and_takes_a_rev() {
    let k = case();
    // a second commit without the marker: `--rev` picks the commit that is tested
    std::fs::remove_file(k.work.join("marker")).unwrap();
    git(&k.work, &["commit", "-q", "-am", "no marker"]);
    let draft = k.work.join("draft.md");
    std::fs::write(
        &draft,
        "---\nowner: fake-owner\nchecks:\n  - has: sh -c 'test -f marker'\n  - words: sh -c 'test -z \"$IT_WORDS\"'\ncheck_env: [IT_NOT_SET]\n---\n",
    )
    .unwrap();
    // a config dir without any board config: the file is the only source
    let empty = k.work.parent().unwrap().join("no-config");
    std::fs::create_dir_all(&empty).unwrap();
    let file = draft.to_string_lossy().into_owned();
    let requests = k.fake.requests().len();
    {
        let o = check(&k, &empty, &["--authority-file", &file, "--rev", &k.sha]);
        assert_eq!(o.code, 0, "{}", o.all());
        assert!(
            o.stdout.contains(&format!(
                "2 checks passed on a clean checkout of {}. Checks from the file ",
                &k.sha[..12]
            )),
            "{}",
            o.all()
        );
        // a name of check_env that this process does not have is named
        assert!(
            o.stderr.contains("check_env names IT_NOT_SET"),
            "{}",
            o.all()
        );
    }
    assert_eq!(
        k.fake.requests().len(),
        requests,
        "a draft file needs no board"
    );
    // HEAD has no marker
    let o = check(&k, &empty, &["--authority-file", &file, "has"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("check has exited 1"), "{}", o.all());
    // a rev that names no commit is a usage error, and nothing runs
    let o = check(
        &k,
        &empty,
        &["--authority-file", &file, "--rev", "no-such-rev"],
    );
    assert_eq!(o.code, 64, "{}", o.all());
    assert!(
        o.stderr.contains("no-such-rev names no commit"),
        "{}",
        o.all()
    );
    // a file without front matter has no checks
    std::fs::write(&draft, "no front matter\n").unwrap();
    let o = check(&k, &empty, &["--authority-file", &file]);
    assert_ne!(o.code, 0, "{}", o.all());
    assert!(o.stderr.contains("has no front matter"), "{}", o.all());
}

#[test]
fn check_under_a_wake_runs_no_check_whose_file_a_pr_can_change() {
    let k = case();
    let state = k.state.to_string_lossy().into_owned();
    // `script` runs ./check.sh, which no protected path covers
    let o = k.fake.run_env(
        &k.c.dir,
        &k.work,
        &["check", "script"],
        &[("XDG_STATE_HOME", &state), ("CREWBOARD_WAKE", "1")],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(!o.stdout.contains("ok    script"), "{}", o.all());
    // a check without a file of the repo runs
    let o = k.fake.run_env(
        &k.c.dir,
        &k.work,
        &["check", "marker"],
        &[("XDG_STATE_HOME", &state), ("CREWBOARD_WAKE", "1")],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(work_trees(&k), 1);
}

fn done_run(k: &Case, b: &Agent, url: &str, extra: &[&str]) -> Out {
    let mut args = vec!["done", k.ts.as_str(), "--pr", url];
    args.extend_from_slice(extra);
    k.fake.run_env(
        &b.dir,
        &k.work,
        &args,
        &[
            ("XDG_STATE_HOME", &k.state.to_string_lossy()),
            ("IT_WORDS", "abc"),
        ],
    )
}

/// `done --run-check` (spec/ci#checks-in-a-delivery): the tool runs the checks on a clean
/// checkout of the head of the PR and writes the local-run line of the delivery itself.
#[test]
fn done_runs_the_checks_and_writes_the_line_of_the_delivery_itself() {
    let (k, b, url) = case_taken("the checks pass");
    let o = done_run(
        &k,
        &b,
        &url,
        &["--run-check", "marker", "--run-check", "clean"],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    let body = k
        .fake
        .comments_of(k.ts.parse().unwrap())
        .into_iter()
        .map(|(_, _, b)| b)
        .find(|b| b.lines().any(|l| l.starts_with("local-gate:")))
        .unwrap_or_else(|| panic!("no done with a gate line: {}", o.all()));
    let line = body.lines().find(|l| l.starts_with("local-gate:")).unwrap();
    assert!(
        line.starts_with("local-gate: tool-run fake-b: marker rc=0 ")
            && line.contains("clean rc=0"),
        "{line}"
    );
    assert!(
        line.contains(&format!("clean checkout of {}", &k.sha[..12])),
        "{line}"
    );
    assert_eq!(work_trees(&k), 1, "the work tree of the run is removed");
    // the coordinator verifies this delivery as every local-run delivery
    let o = verify(&k, &["--run-check", "marker"]);
    assert_eq!(o.code, 0, "{}", o.all());
}

#[test]
fn a_done_whose_check_fails_writes_nothing_and_the_ticket_stays_in_progress() {
    let (k, b, url) = case_taken("the checks pass");
    let n = k.ts.parse().unwrap();
    let before = k.fake.comments_of(n).len();
    let w = writes(&k.fake);
    let o = done_run(&k, &b, &url, &["--run-check", "red"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-failed"), "{}", o.all());
    assert!(
        o.stderr.contains("check red exited 3") && o.stderr.contains("run done again"),
        "{}",
        o.all()
    );
    // an unknown name, a commit that is not the head, and both ways at once: no run, no write
    let o = done_run(&k, &b, &url, &["--run-check", "nope"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-unknown"), "{}", o.all());
    let other = "0123456789abcdef0123456789abcdef01234567";
    let o = done_run(&k, &b, &url, &["--sha", other, "--run-check", "marker"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=evidence-head-moved"), "{}", o.all());
    assert!(!o.stderr.contains("check marker: running"), "{}", o.all());
    let o = done_run(
        &k,
        &b,
        &url,
        &[
            "--run-check",
            "marker",
            "--local-run",
            "host-b: x rc=0, log /tmp/x",
        ],
    );
    assert_eq!(o.code, 64, "{}", o.all());
    assert_eq!(writes(&k.fake), w, "a refused done wrote to GitHub");
    assert_eq!(k.fake.comments_of(n).len(), before);
    assert_eq!(work_trees(&k), 1);
}

/// No code of a PR runs before `done` knows that the PR is the PR of this ticket and this
/// agent, and a second `done` of the same head costs no run.
#[test]
fn done_runs_no_check_for_a_pr_that_it_refuses_anyway() {
    let (k, b, url) = case_taken("the checks pass");
    // a PR of another branch whose head is a commit that the checks would pass
    let other = k
        .fake
        .pr_on_branch("someone/else", &format!("Closes #{}", k.ts));
    k.fake.set_pr_head(other.number, &k.sha);
    let o = done_run(&k, &b, &other.url, &["--run-check", "marker"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("rule=evidence-branch-name"),
        "{}",
        o.all()
    );
    assert!(!o.stderr.contains("check marker: running"), "{}", o.all());

    // the first done lands; the same done again is `status-no-change`, without a run
    let o = done_run(&k, &b, &url, &["--run-check", "marker"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let o = done_run(&k, &b, &url, &["--run-check", "marker"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=status-no-change"), "{}", o.all());
    assert!(!o.stderr.contains("check marker: running"), "{}", o.all());
    assert_eq!(work_trees(&k), 1);
}

/// [`case_taken`] with a fix: the head of the PR is a second commit, which adds the file
/// `fixed`. The check `fixed` fails on the first commit and passes on the second. The last
/// value is the first commit.
fn case_fix() -> (Case, Agent, String, String) {
    let (mut k, b, url) = case_taken("the checks pass");
    let origin = k.work.parent().unwrap().join("origin").join(REPO);
    std::fs::write(origin.join("fixed"), "x\n").unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-q", "-m", "the fix"]);
    let first = std::mem::replace(&mut k.sha, git(&origin, &["rev-parse", "HEAD"]));
    k.fake.set_pr_head(k.pr, &k.sha);
    git(&k.work, &["pull", "-q", "--ff-only"]);
    (k, b, url, first)
}

/// The directories of the runs.
fn run_dirs(k: &Case) -> Vec<PathBuf> {
    std::fs::read_dir(k.state.join("crewboard").join("check-runs"))
        .map(|d| d.map(|e| e.unwrap().path()).collect())
        .unwrap_or_default()
}

/// The line of the ticket that starts with `start`.
fn line_of(k: &Case, start: &str) -> String {
    k.fake
        .comments_of(k.ts.parse().unwrap())
        .into_iter()
        .flat_map(|(_, _, b)| b.lines().map(str::to_string).collect::<Vec<_>>())
        .rfind(|l| l.starts_with(start))
        .unwrap_or_else(|| panic!("no line starts with {start}"))
}

/// `--must-fail-at` (spec/ci#a-check-that-must-be-red-first): the check runs on the red commit
/// first and must fail there, then on the tested commit.
#[test]
fn check_with_must_fail_at_runs_red_first_and_prints_the_red_line() {
    let (k, _b, _url, first) = case_fix();
    let o = check(&k, &k.c.dir, &["fixed", "--must-fail-at", "HEAD~1"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let red = o
        .stdout
        .find("red   fixed: rc=1 ")
        .unwrap_or_else(|| panic!("no red line: {}", o.all()));
    let ok = o.stdout.find("ok    fixed: rc=0 ").expect("an ok line");
    assert!(red < ok, "{}", o.all());
    assert!(
        o.stdout.contains(&format!("s at {}\n", &first[..12])),
        "{}",
        o.all()
    );
    let last = o.stdout.lines().last().unwrap();
    assert!(
        last.starts_with(&format!(
            "1 check passed on a clean checkout of {} and failed first on {}. Checks from ",
            &k.sha[..12],
            &first[..12]
        )),
        "{last}"
    );
    // the two runs have logs of their own in one directory, and both work trees are gone
    let runs = run_dirs(&k);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(runs[0].join("fixed.red.log").is_file());
    assert!(runs[0].join("fixed.log").is_file());
    assert!(!runs[0].join("tree").exists() && !runs[0].join("tree-red").exists());
    assert_eq!(work_trees(&k), 1);
}

#[test]
fn a_check_that_passes_on_the_red_commit_is_not_red_and_no_green_run_happens() {
    let (k, _b, _url, first) = case_fix();
    let w = writes(&k.fake);
    let green_run = format!("running on {}", &k.sha[..12]);
    // `marker` passes on both commits
    let o = check(&k, &k.c.dir, &["marker", "--must-fail-at", &first]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-red"), "{}", o.all());
    assert!(
        o.stderr.contains("check marker exited 0")
            && o.stderr.contains(&first)
            && o.stderr.contains("does not prove the change"),
        "{}",
        o.all()
    );
    assert!(!o.stderr.contains(&green_run), "{}", o.all());
    assert!(!o.stdout.contains("ok    marker"), "{}", o.all());
    // every red run comes first: `fixed` is red, `marker` is not, and no check runs green
    let o = check(&k, &k.c.dir, &["fixed", "marker", "--must-fail-at", &first]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-red"), "{}", o.all());
    assert!(
        o.stderr.contains("check fixed: rc=1") && !o.stderr.contains(&green_run),
        "{}",
        o.all()
    );
    // a check that the time limit stops on the red commit shows nothing: not red, not failed
    let o = check(&k, &k.c.dir, &["slow", "--must-fail-at", &first]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(
        o.stderr.contains("does not show that the check can fail"),
        "{}",
        o.all()
    );
    assert!(!o.stderr.contains(&green_run), "{}", o.all());
    // a check that is red on the red commit and fails on the tested one is a failed check
    let o = check(&k, &k.c.dir, &["red", "--must-fail-at", &first]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-failed"), "{}", o.all());
    assert_eq!(writes(&k.fake), w);
    assert_eq!(work_trees(&k), 1);
}

#[test]
fn a_red_commit_outside_the_history_and_a_bad_use_of_must_fail_at_run_nothing() {
    let (k, b, url, first) = case_fix();
    let n = k.ts.parse().unwrap();
    let before = k.fake.comments_of(n).len();
    let w = writes(&k.fake);
    // a commit without a parent, with the files of the first commit: `fixed` fails on it
    let tree = format!("{first}^{{tree}}");
    let side = git(&k.work, &["commit-tree", &tree, "-m", "side"]);
    let o = check(&k, &k.c.dir, &["fixed", "--must-fail-at", &side]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(o.stderr.contains("is no ancestor"), "{}", o.all());
    let o = done_run(
        &k,
        &b,
        &url,
        &["--run-check", "fixed", "--must-fail-at", &side],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(o.stderr.contains("is no ancestor"), "{}", o.all());
    // usage errors: no name, the tested commit itself, a rev that names no commit, and the
    // option without --run-check
    let o = check(&k, &k.c.dir, &["--must-fail-at", &first]);
    assert_eq!(o.code, 64, "{}", o.all());
    assert!(
        o.stderr.contains("name the checks that must be red"),
        "{}",
        o.all()
    );
    let o = check(&k, &k.c.dir, &["fixed", "--must-fail-at", "HEAD"]);
    assert_eq!(o.code, 64, "{}", o.all());
    assert!(o.stderr.contains("names the tested commit"), "{}", o.all());
    let o = check(&k, &k.c.dir, &["fixed", "--must-fail-at", "no-such-rev"]);
    assert_eq!(o.code, 64, "{}", o.all());
    assert!(
        o.stderr.contains("no-such-rev names no commit"),
        "{}",
        o.all()
    );
    let o = done_run(&k, &b, &url, &["--must-fail-at", &first]);
    assert_eq!(o.code, 64, "{}", o.all());
    let o = done_run(
        &k,
        &b,
        &url,
        &["--run-check", "fixed", "--must-fail-at", &k.sha],
    );
    assert_eq!(o.code, 64, "{}", o.all());
    assert!(o.stderr.contains("names the tested commit"), "{}", o.all());
    // nothing ran, and nothing was written
    assert!(run_dirs(&k).is_empty(), "{:?}", run_dirs(&k));
    assert_eq!(writes(&k.fake), w);
    assert_eq!(k.fake.comments_of(n).len(), before);
    assert_eq!(work_trees(&k), 1);
}

#[test]
fn done_and_verify_with_must_fail_at_write_the_line_with_the_red_commit() {
    let (k, b, url, first) = case_fix();
    let clause = format!(
        "; red at {}; clean checkout of {}",
        &first[..12],
        &k.sha[..12]
    );
    let o = done_run(
        &k,
        &b,
        &url,
        &["--run-check", "fixed", "--must-fail-at", &first],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    let line = line_of(&k, "local-gate:");
    assert!(
        line.starts_with("local-gate: tool-run fake-b: fixed rc=0 ") && line.contains(&clause),
        "{line}"
    );
    // the coordinator proves the same on its host; the rev is one of its checkout
    let o = verify(&k, &["--run-check", "fixed", "--must-fail-at", "HEAD~1"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let line = line_of(&k, "coordinator-local-gate:");
    assert!(
        line.starts_with("coordinator-local-gate: tool-run fake-c: fixed rc=0 ")
            && line.contains(&clause),
        "{line}"
    );
    assert_eq!(work_trees(&k), 1);
}

#[test]
fn a_done_or_a_verify_whose_check_is_not_red_writes_nothing_and_leaves_no_work_tree() {
    let (k, b, url, first) = case_fix();
    let n = k.ts.parse().unwrap();
    let before = k.fake.comments_of(n).len();
    let w = writes(&k.fake);
    let green_run = format!("running on {}", &k.sha[..12]);
    let o = done_run(
        &k,
        &b,
        &url,
        &[
            "--run-check",
            "fixed",
            "--run-check",
            "marker",
            "--must-fail-at",
            &first,
        ],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-red"), "{}", o.all());
    assert!(o.stderr.contains("check marker exited 0"), "{}", o.all());
    assert!(!o.stderr.contains(&green_run), "{}", o.all());
    assert_eq!(writes(&k.fake), w, "a refused done wrote to GitHub");
    assert_eq!(k.fake.comments_of(n).len(), before);
    assert_eq!(work_trees(&k), 1);
    // the delivery lands without the option; the verify with a check that is not red is refused
    let o = done_run(&k, &b, &url, &["--run-check", "fixed"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let before = k.fake.comments_of(n).len();
    let w = writes(&k.fake);
    let o = verify(&k, &["--run-check", "marker", "--must-fail-at", &first]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-red"), "{}", o.all());
    assert!(!o.stderr.contains(&green_run), "{}", o.all());
    assert_eq!(writes(&k.fake), w, "a refused verify wrote to GitHub");
    assert_eq!(k.fake.comments_of(n).len(), before);
    assert_eq!(work_trees(&k), 1);
    for run in run_dirs(&k) {
        assert!(
            !run.join("tree").exists() && !run.join("tree-red").exists(),
            "{run:?}"
        );
    }
}

/// A commit in the middle changes a protected check script and the head restores it: the diff
/// of the whole change shows no protected path, and the red run must not run that script.
#[test]
fn a_protected_file_that_differs_on_the_red_commit_stops_the_run_before_any_code_of_it() {
    let (k, _b, _url) = case_taken("the checks pass");
    let origin = k.work.parent().unwrap().join("origin").join(REPO);
    let base = k.sha.clone();
    let ran = k.work.parent().unwrap().join("ran-on-the-middle-commit");
    let script = std::fs::read_to_string(origin.join("check.sh")).unwrap();
    std::fs::write(
        origin.join("check.sh"),
        format!("#!/bin/sh\necho x > '{}'\nexit 1\n", ran.display()),
    )
    .unwrap();
    git(&origin, &["commit", "-q", "-am", "the script fails"]);
    let middle = git(&origin, &["rev-parse", "HEAD"]);
    std::fs::write(origin.join("check.sh"), script).unwrap();
    std::fs::write(origin.join("fixed"), "x\n").unwrap();
    std::fs::write(origin.join("later.sh"), "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(
        origin.join("later.sh"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-q", "-m", "the fix"]);
    let head = git(&origin, &["rev-parse", "HEAD"]);
    git(&k.work, &["pull", "-q", "--ff-only"]);
    let draft = k.work.join("draft.md");
    std::fs::write(
        &draft,
        "---\nowner: fake-owner\nprotected_paths: [check.sh]\nchecks:\n  - script: ./check.sh one\n  - later: ./later.sh\n---\n",
    )
    .unwrap();
    let empty = k.work.parent().unwrap().join("no-config");
    std::fs::create_dir_all(&empty).unwrap();
    let file = draft.to_string_lossy().into_owned();

    let o = check(
        &k,
        &empty,
        &[
            "--authority-file",
            &file,
            "script",
            "--must-fail-at",
            &middle,
        ],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "a protected file differs between {} and {} (check.sh)",
            &middle[..12],
            &head[..12]
        )),
        "{}",
        o.all()
    );
    // no code of the middle commit ran, and no run directory was made
    assert!(!ran.exists(), "{}", o.all());
    assert!(run_dirs(&k).is_empty(), "{:?}", run_dirs(&k));
    assert_eq!(work_trees(&k), 1);

    // the first commit has the same script as the head: the rule lets the red run start (the
    // script passes there, so the check is not red)
    let o = check(
        &k,
        &empty,
        &["--authority-file", &file, "script", "--must-fail-at", &base],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-red"), "{}", o.all());
    assert!(!ran.exists(), "{}", o.all());

    // a program that the red commit does not have: no proof, and the text names the option
    let o = check(
        &k,
        &empty,
        &["--authority-file", &file, "later", "--must-fail-at", &base],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "check later cannot start on the commit {base} of --must-fail-at"
        )) && o.stderr.contains("Name another commit")
            && !o.stderr.contains("host setup"),
        "{}",
        o.all()
    );
    assert_eq!(work_trees(&k), 1);
}

/// spec/tickets#guarded-paths: the signed guard of the ticket joins the protected paths of the
/// rule for the red run. A commit in the middle changes the guarded check script and the head
/// restores it: the diff of the PR shows no guarded file, and that commit is still no red proof.
#[test]
fn a_guarded_file_that_differs_on_the_red_commit_is_no_red_proof() {
    // the Gate text carries the Guard line of the body: the check script is no protected path here
    let (mut k, b, url) = case_taken("the checks pass\nGuard: check.sh");
    let origin = k.work.parent().unwrap().join("origin").join(REPO);
    let base = k.sha.clone();
    let ran = k.work.parent().unwrap().join("ran-on-the-middle-commit");
    let script = std::fs::read_to_string(origin.join("check.sh")).unwrap();
    std::fs::write(
        origin.join("check.sh"),
        format!("#!/bin/sh\necho x > '{}'\nexit 1\n", ran.display()),
    )
    .unwrap();
    git(&origin, &["commit", "-q", "-am", "the script fails"]);
    let middle = git(&origin, &["rev-parse", "HEAD"]);
    std::fs::write(origin.join("check.sh"), script).unwrap();
    std::fs::write(origin.join("fixed"), "x\n").unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-q", "-m", "the fix"]);
    k.sha = git(&origin, &["rev-parse", "HEAD"]);
    k.fake.set_pr_head(k.pr, &k.sha);
    // the PR as GitHub lists it: the script is the same at the base and at the head
    k.fake.set_pr_files(k.pr, &["fixed"]);
    git(&k.work, &["pull", "-q", "--ff-only"]);
    let w = writes(&k.fake);

    let o = done_run(
        &k,
        &b,
        &url,
        &["--run-check", "script", "--must-fail-at", &middle],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "a protected file or a guarded file of the ticket differs between {} and {} (check.sh)",
            &middle[..12],
            &k.sha[..12]
        )),
        "{}",
        o.all()
    );
    // no code of the middle commit ran, and nothing was written
    assert!(!ran.exists(), "{}", o.all());
    assert!(run_dirs(&k).is_empty(), "{:?}", run_dirs(&k));
    assert_eq!(writes(&k.fake), w);
    assert_eq!(work_trees(&k), 1);

    // control: the first commit has the same script as the head, so the rule lets the red run
    // start, and `fixed` is red there and green on the head
    let o = done_run(
        &k,
        &b,
        &url,
        &["--run-check", "fixed", "--must-fail-at", &base],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    // the coordinator gets the same refusal for the middle commit
    let o = verify(&k, &["--run-check", "script", "--must-fail-at", &middle]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-not-run"), "{}", o.all());
    assert!(
        o.stderr
            .contains("a protected file or a guarded file of the ticket differs between"),
        "{}",
        o.all()
    );
    assert!(!ran.exists(), "{}", o.all());
}

/// A check that passes on its first run and fails on every later run: the file `once` in the
/// directory `state` (outside the checkout, which the tool cleans between two runs) is left by
/// the first run.
fn sometimes(state: &Path) -> String {
    format!(
        "sh -c 'test ! -e {0}/once; s=$?; touch {0}/once; exit $s'",
        state.display()
    )
}

/// `check_passes` (spec/ci#a-check-that-must-pass-more-than-once): each check runs that many
/// times in a row in the same checkout. All passes are a pass; a pass and then a fail is a fail
/// marked flaky; a fail at the first run is a plain fail.
#[test]
fn check_passes_runs_each_check_that_often_and_a_pass_then_a_fail_is_flaky() {
    let k = case();
    let state = tempfile::tempdir().unwrap();
    let st = state.path().display();
    let draft = k.work.parent().unwrap().join("draft-passes.md");
    // `out` and `edit` pass three times only when the tool cleans the work tree between two
    // runs: `out` makes an untracked directory, `edit` removes a tracked file
    std::fs::write(
        &draft,
        format!(
            "---\nowner: fake-owner\ncheck_passes: 3\nchecks:\n  - count: sh -c 'echo x >> {st}/count'\n  - sometimes: {}\n  - red: sh -c 'exit 3'\n  - out: mkdir out\n  - edit: sh -c 'test -f marker && rm marker'\n---\n",
            sometimes(state.path())
        ),
    )
    .unwrap();
    let empty = k.work.parent().unwrap().join("no-config");
    std::fs::create_dir_all(&empty).unwrap();
    let file = draft.to_string_lossy().into_owned();
    let short = &k.sha[..12];
    // three passes in a row: a pass, with one log per run
    let o = check(&k, &empty, &["--authority-file", &file, "count"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("ok    count: rc=0 "), "{}", o.all());
    assert!(o.stdout.contains("s, 3 runs\n"), "{}", o.all());
    for run in 1..=3 {
        assert!(
            o.stderr.contains(&format!(
                "check count: running on {short} (run {run} of 3) ..."
            )),
            "{}",
            o.all()
        );
    }
    assert!(!o.stderr.contains("(run 4 of"), "{}", o.all());
    assert_eq!(
        std::fs::read_to_string(state.path().join("count")).unwrap(),
        "x\nx\nx\n"
    );
    let runs = run_dirs(&k);
    assert_eq!(runs.len(), 1, "{runs:?}");
    for run in 1..=3 {
        assert!(runs[0].join(format!("count.{run}.log")).is_file(), "{run}");
    }
    assert!(!runs[0].join("count.log").exists());
    // a pass and then a fail on the same commit: a failed check, marked flaky
    let o = check(&k, &empty, &["--authority-file", &file, "sometimes"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=check-failed"), "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "check sometimes exited 1 on a clean checkout of {} (run 2 of 3, ",
            k.sha
        )) && o
            .stderr
            .contains("s), flaky (passed 1 of 3 runs, failed at run 2). Log: "),
        "{}",
        o.all()
    );
    assert!(!o.stderr.contains("(run 3 of 3)"), "{}", o.all());
    // a fail at the first run: a plain fail, no flaky mark, no second run
    let o = check(&k, &empty, &["--authority-file", &file, "red"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "check red exited 3 on a clean checkout of {} (run 1 of 3, ",
            k.sha
        )),
        "{}",
        o.all()
    );
    assert!(!o.stderr.contains("flaky ("), "{}", o.all());
    assert!(!o.stderr.contains("(run 2 of 3)"), "{}", o.all());
    // the work tree is back at its commit before each run
    let o = check(&k, &empty, &["--authority-file", &file, "out", "edit"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("ok    out: rc=0 ") && o.stdout.contains("ok    edit: rc=0 "),
        "{}",
        o.all()
    );
    assert_eq!(work_trees(&k), 1);
}

/// The red run of `--must-fail-at` is one run, whatever `check_passes` says; the tested commit
/// gets every run.
#[test]
fn must_fail_at_runs_the_red_commit_once_and_the_tested_commit_check_passes_times() {
    let (k, _b, _url, first) = case_fix();
    let draft = k.work.parent().unwrap().join("draft-red.md");
    std::fs::write(
        &draft,
        "---\nowner: fake-owner\ncheck_passes: 2\nchecks:\n  - fixed: sh -c 'test -f fixed'\n---\n",
    )
    .unwrap();
    let empty = k.work.parent().unwrap().join("no-config");
    std::fs::create_dir_all(&empty).unwrap();
    let file = draft.to_string_lossy().into_owned();
    let o = check(
        &k,
        &empty,
        &["--authority-file", &file, "fixed", "--must-fail-at", &first],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    let red_runs = o
        .stderr
        .matches(&format!("running on {}", &first[..12]))
        .count();
    assert_eq!(red_runs, 1, "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "check fixed: running on {} (it must fail there) ...",
            &first[..12]
        )),
        "{}",
        o.all()
    );
    assert!(o.stdout.contains("ok    fixed: rc=0 "), "{}", o.all());
    assert!(o.stdout.contains("s, 2 runs\n"), "{}", o.all());
    let runs = run_dirs(&k);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(runs[0].join("fixed.red.log").is_file());
    assert!(runs[0].join("fixed.1.log").is_file() && runs[0].join("fixed.2.log").is_file());
    assert!(!runs[0].join("fixed.1.red.log").exists());
}

/// The headless `tick` signs the flaky mark in its fail note.
#[test]
fn the_tick_signs_a_flaky_check_as_a_fail_with_the_flaky_mark() {
    let state = tempfile::tempdir().unwrap();
    let keys = format!(
        "ci_mode: local\ncheck_timeout: 20\ncheck_passes: 3\nchecks:\n  - sometimes: {}\n",
        sometimes(state.path())
    );
    let k = case_gate_with("checks: sometimes", &keys);
    let h = headless_of(&k);
    let o = tick(&k, h.path(), true);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("verify FAIL"), "{}", o.all());
    let note = line_of(&k, "failed: ");
    assert!(
        note.contains(
            "the tool ran the checks of the Gate: check sometimes exited 1 on a clean checkout of"
        ) && note.contains("(run 2 of 3, ")
            && note.contains(", flaky (passed 1 of 3 runs, failed at run 2). Log: "),
        "{note}"
    );
}

/// The headless `tick` signs a pass of every run: the line of the tool names the runs.
#[test]
fn the_tick_signs_a_pass_of_check_passes_runs_with_the_runs_clause() {
    let keys = "ci_mode: local\ncheck_timeout: 20\ncheck_passes: 3\nchecks:\n  - out: mkdir out\n";
    let k = case_gate_with("checks: out", keys);
    let h = headless_of(&k);
    let o = tick(&k, h.path(), true);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
    let line = line_of(&k, "coordinator-local-gate: ");
    assert!(
        line.starts_with("coordinator-local-gate: tool-run fake-c: out rc=0 ")
            && line.contains(&format!(
                "; 3 runs each; clean checkout of {}",
                &k.sha[..12]
            )),
        "{line}"
    );
}

// The confirmed checks list (spec/agents#confirmed-checks-list): a check of AUTHORITY.md runs
// only when the checks list of the file is the one that the operator of the host confirmed.

/// The keys of AUTHORITY.md with one check `mark`, which leaves the file `to`.
fn mark_keys(to: &Path, more: &str) -> String {
    format!(
        "ci_mode: local\ncheck_env: [IT_WORDS]\n{more}checks:\n  - mark: touch {}\n",
        to.display()
    )
}

fn set_keys(k: &Case, keys: &str) {
    k.fake.file(
        "AUTHORITY.md",
        &authority_with("fake-owner", NEEDS_OWNER_ALL, keys),
    );
}

fn checks_refused(o: &Out) {
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=checks-changed"), "{}", o.all());
}

/// The confirm command of a refusal: its last line, as the words after `crewboard`.
fn confirm_words(o: &Out) -> Vec<String> {
    let line = o.stderr.trim_end().lines().last().unwrap();
    assert!(
        line.starts_with("crewboard agent trust-checks --agent-dir "),
        "the confirm command is the last line: {}",
        o.all()
    );
    line.split_whitespace().skip(1).map(String::from).collect()
}

fn trust(k: &Case, words: &[String], env: &[(&str, &str)]) -> Out {
    let args: Vec<&str> = words.iter().map(String::as_str).collect();
    // another config dir: the command names its dir with `--agent-dir`
    k.fake
        .run_env(k.state.parent().unwrap(), &k.work, &args, env)
}

#[test]
fn a_changed_checks_list_runs_no_check_until_the_operator_of_the_host_confirms_it() {
    let marks = tempfile::tempdir().unwrap();
    let (one, two) = (marks.path().join("one"), marks.path().join("two"));
    let k = case_gate_with("the checks pass", &mark_keys(&one, ""));
    let record = crewboard::config::ConfigDir(k.c.dir.clone()).checks_record_path("fake");
    // first use: the list is recorded and named on standard error, and the check runs
    assert!(!record.exists());
    let o = check(&k, &k.c.dir, &["mark"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stderr.contains("checks: first use in this agent dir")
            && o.stderr
                .contains(&format!("    checks mark: touch {}\n", one.display()))
            && o.stderr
                .contains("    check_isolation: none\n    check_env: IT_WORDS\n"),
        "{}",
        o.all()
    );
    assert!(one.exists() && record.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&record).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // the same list: no text
    let o = check(&k, &k.c.dir, &["mark"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(!o.stderr.contains("first use"), "{}", o.all());

    // the file on the default branch gets another command: `verify --run-check` and `check` run
    // nothing and write nothing
    set_keys(&k, &mark_keys(&two, ""));
    // `doctor --setup` names the list before a run was refused, and writes no record
    let o = k.fake.run(&k.c.dir, &["doctor", "--setup"]);
    assert!(
        o.all().contains("checks list")
            && o.all()
                .contains("the next run of a check is refused (checks-changed)"),
        "{}",
        o.all()
    );
    let before = writes(&k.fake);
    let trees = work_trees(&k);
    let refusal = verify(&k, &["--run-check", "mark"]);
    checks_refused(&refusal);
    // and after it: the list waits, and the fix is the command that shows it
    let o = k.fake.run(&k.c.dir, &["doctor", "--setup"]);
    assert!(
        o.all().contains("checks list")
            && o.all()
                .contains("a changed checks list of AUTHORITY.md waits")
            && o.all().contains("crewboard agent trust-checks --agent-dir"),
        "{}",
        o.all()
    );
    assert!(!two.exists());
    assert!(
        refusal.stderr.contains("No check ran")
            && refusal
                .stderr
                .contains(&format!("  - checks mark: touch {}\n", one.display()))
            && refusal
                .stderr
                .contains(&format!("  + checks mark: touch {}\n", two.display())),
        "{}",
        refusal.all()
    );
    checks_refused(&check(&k, &k.c.dir, &["mark"]));
    checks_refused(&check(&k, &k.c.dir, &[]));
    assert!(!two.exists(), "a check of a list that waits ran");
    assert_eq!(writes(&k.fake), before);
    assert_eq!(work_trees(&k), trees);
    assert!(gate_lines(&k).is_empty());
    let words = confirm_words(&refusal);

    // the model of a wake cannot confirm, and another list id confirms nothing
    let o = trust(&k, &words, &[("CREWBOARD_WAKE", "1")]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("rule=checks-trust-in-wake"),
        "{}",
        o.all()
    );
    // a process without a terminal confirms nothing: a person types the confirm
    let o = trust(&k, &words, &[("CREWBOARD_TEST_TERMINAL", "")]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("rule=checks-trust-no-terminal")
            && o.stderr.contains("in a terminal on this host"),
        "{}",
        o.all()
    );
    assert_eq!(confirm_words(&o), words);
    // a name that is no initiative name is a usage error
    let mut odd = words.clone();
    let at = odd.iter().position(|w| w == "--initiative").unwrap() + 1;
    odd[at] = "../x".to_string();
    assert_eq!(trust(&k, &odd, &[]).code, 64);
    let mut wrong = words.clone();
    *wrong.last_mut().unwrap() = "000000000000".to_string();
    for w in [&wrong, &words[..words.len() - 2].to_vec()] {
        let o = trust(&k, w, &[]);
        assert_eq!(o.code, 2, "{}", o.all());
        assert!(
            o.stderr.contains("rule=checks-other-list")
                && o.stderr.contains("Nothing is confirmed")
                && o.stderr
                    .contains(&format!("  + checks mark: touch {}\n", two.display())),
            "{}",
            o.all()
        );
        assert_eq!(confirm_words(&o), words);
    }
    checks_refused(&check(&k, &k.c.dir, &["mark"]));
    assert!(!two.exists());

    // the operator confirms the list of the refusal: both lists are printed, and the check runs
    let o = trust(&k, &words, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout
            .contains(&format!("  + checks mark: touch {}\n", two.display()))
            && o.stdout.contains("checks: confirmed for"),
        "{}",
        o.all()
    );
    let o = k.fake.run(&k.c.dir, &["doctor", "--setup"]);
    assert!(!o.all().contains("checks list"), "{}", o.all());
    let o = verify(&k, &["--run-check", "mark"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(two.exists());
    assert_eq!(gate_lines(&k).len(), 1);
    // a record that is there and does not parse is no first use: an error names the file, and
    // no check runs
    std::fs::remove_file(&two).unwrap();
    std::fs::write(&record, "{ not json").unwrap();
    for o in [
        check(&k, &k.c.dir, &["mark"]),
        verify(&k, &["--run-check", "mark"]),
    ] {
        assert_eq!(o.code, 4, "{}", o.all());
        assert!(o.stderr.contains("fake.checks.json"), "{}", o.all());
    }
    assert!(!two.exists());
    let o = k.fake.run(&k.c.dir, &["doctor", "--setup"]);
    assert!(
        o.all().contains("checks list") && o.all().contains("fake.checks.json"),
        "{}",
        o.all()
    );
    // `start` warns and is not stopped
    let o = k.fake.run(&k.c.dir, &["start"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("warning: ") && o.stdout.contains("fake.checks.json"),
        "{}",
        o.all()
    );
}

#[test]
fn a_change_of_what_a_check_can_reach_alone_is_a_changed_checks_list() {
    let marks = tempfile::tempdir().unwrap();
    let one = marks.path().join("one");
    let k = case_gate_with("the checks pass", &mark_keys(&one, ""));
    assert_eq!(check(&k, &k.c.dir, &["mark"]).code, 0);
    std::fs::remove_file(&one).unwrap();
    // the same command line; a check now gets one more variable of the host
    set_keys(
        &k,
        &mark_keys(&one, "").replace("[IT_WORDS]", "[IT_WORDS, IT_OTHER]"),
    );
    let o = check(&k, &k.c.dir, &["mark"]);
    checks_refused(&o);
    assert!(
        o.stderr.contains("  + check_env: IT_OTHER\n"),
        "{}",
        o.all()
    );
    assert!(!one.exists());
    // the sandbox key alone, in both directions
    for keys in [
        mark_keys(&one, "check_isolation: sandbox\n"),
        mark_keys(&one, "check_isolation: sandbox\ncheck_network: true\n"),
    ] {
        set_keys(&k, &keys);
        let o = check(&k, &k.c.dir, &["mark"]);
        checks_refused(&o);
        assert!(
            o.stderr.contains("  + check_isolation: sandbox\n"),
            "{}",
            o.all()
        );
        assert!(!one.exists());
    }
    // the time limit and the count of passes are not part of the list; the owner took the
    // other changes back, and the check runs without a confirm
    set_keys(&k, &mark_keys(&one, "check_timeout: 30\ncheck_passes: 2\n"));
    let o = check(&k, &k.c.dir, &["mark"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(one.exists());
    let rec = crewboard::config::ConfigDir(k.c.dir.clone())
        .load_checks_record("fake")
        .unwrap();
    assert!(rec.pending.is_none() && rec.confirmed.is_some(), "{rec:?}");
}

#[test]
fn the_headless_tick_runs_no_check_of_a_changed_list_and_goes_on_after_the_confirm() {
    let marks = tempfile::tempdir().unwrap();
    let (one, two) = (marks.path().join("one"), marks.path().join("two"));
    let k = case_gate_with("checks: mark", &mark_keys(&one, ""));
    let h = headless_of(&k);
    let cd = crewboard::config::ConfigDir(h.path().to_path_buf());
    // the operator of this host confirmed the list with `one`; the file now has `two`
    assert_eq!(check(&k, h.path(), &["mark"]).code, 0);
    std::fs::remove_file(&one).unwrap();
    set_keys(&k, &mark_keys(&two, ""));
    let before = writes(&k.fake);
    // more refused ticks than the tick runs the checks of one ticket (5): a refused run does
    // not count, or the tick after the confirm would run nothing
    for _ in 0..7 {
        let o = tick(&k, h.path(), true);
        assert_eq!(o.code, 0, "{}", o.all());
        assert!(
            o.stdout.contains("no check ran [rule=checks-changed]"),
            "{}",
            o.all()
        );
        // one line for the ticket: the lists are for a person, not for a log
        assert!(!o.stdout.contains("confirmed list:"), "{}", o.all());
    }
    assert!(!one.exists() && !two.exists());
    assert_eq!(writes(&k.fake), before);
    assert!(gate_lines(&k).is_empty());
    // the state files of the headless dir hold no memo of a run
    for e in std::fs::read_dir(h.path().join("state")).unwrap().flatten() {
        let text = std::fs::read_to_string(e.path()).unwrap_or_default();
        assert!(
            !text.contains("checks_started") && !text.contains("checks_runs"),
            "a refused run left a memo: {text}"
        );
    }

    // the command that shows the list works in the headless dir, and it confirms nothing
    let o = k.fake.run(h.path(), &["agent", "trust-checks"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=checks-other-list"), "{}", o.all());
    let words = confirm_words(&o);
    // the model of a wake and a process without a terminal cannot confirm there
    for (env, rule) in [
        (("CREWBOARD_WAKE", "1"), "rule=checks-trust-in-wake"),
        (
            ("CREWBOARD_TEST_TERMINAL", ""),
            "rule=checks-trust-no-terminal",
        ),
    ] {
        let o = trust(&k, &words, &[env]);
        assert_eq!(o.code, 2, "{}", o.all());
        assert!(o.stderr.contains(rule), "{}", o.all());
        assert!(cd.load_checks_record("fake").unwrap().pending.is_some());
    }
    // a person at a terminal confirms for the headless dir; the next tick runs the check and
    // verifies
    let o = trust(&k, &words, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("checks: confirmed for"), "{}", o.all());
    let o = tick(&k, h.path(), true);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(two.exists(), "{}", o.all());
    assert_eq!(gate_lines(&k).len(), 1, "{}", o.all());
}

#[test]
fn the_first_checks_list_of_a_headless_dir_runs_in_the_tick_and_is_recorded() {
    let marks = tempfile::tempdir().unwrap();
    let one = marks.path().join("one");
    let k = case_gate_with("checks: mark", &mark_keys(&one, ""));
    let h = headless_of(&k);
    let cd = crewboard::config::ConfigDir(h.path().to_path_buf());
    // no record and a list with a check: a first use. The check runs, and the list is recorded
    assert!(!cd.checks_record_path("fake").exists());
    let o = tick(&k, h.path(), true);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(one.exists(), "{}", o.all());
    assert!(
        o.stderr.contains("checks: first use in this agent dir")
            && o.stderr
                .contains(&format!("    checks mark: touch {}\n", one.display())),
        "{}",
        o.all()
    );
    assert_eq!(gate_lines(&k).len(), 1, "{}", o.all());
    let rec = cd.load_checks_record("fake").unwrap();
    assert!(
        rec.pending.is_none()
            && rec
                .confirmed
                .is_some_and(|c| c.iter().any(|l| l.starts_with("checks mark: touch "))),
    );
}

#[test]
fn start_records_the_first_checks_list_and_a_check_that_comes_later_is_a_change() {
    let marks = tempfile::tempdir().unwrap();
    let one = marks.path().join("one");
    // AUTHORITY.md has no checks when the agent starts: the empty list is recorded, no text
    let k = case_gate_with("the checks pass", "ci_mode: local\n");
    let cd = crewboard::config::ConfigDir(k.c.dir.clone());
    let o = k.fake.run(&k.c.dir, &["start"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(!o.all().contains("first use"), "{}", o.all());
    assert_eq!(
        cd.load_checks_record("fake").unwrap().confirmed,
        Some(vec![])
    );
    // the first check of the file is a change: nothing runs
    set_keys(&k, &mark_keys(&one, ""));
    checks_refused(&verify(&k, &["--run-check", "mark"]));
    assert!(!one.exists());
    // `start` is not refused for it and does not confirm it
    let o = k.fake.run(&k.c.dir, &["start"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(
        cd.load_checks_record("fake").unwrap().confirmed,
        Some(vec![])
    );
    // a draft file of the caller is not judged
    let draft = marks.path().join("AUTHORITY.md");
    std::fs::write(
        &draft,
        authority_with("fake-owner", NEEDS_OWNER_ALL, &mark_keys(&one, "")),
    )
    .unwrap();
    let o = check(
        &k,
        &k.c.dir,
        &["--authority-file", &draft.to_string_lossy()],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(one.exists());
    // an agent dir without a record and a file with checks: `start` prints the list
    std::fs::remove_file(cd.checks_record_path("fake")).unwrap();
    let o = k.fake.run(&k.c.dir, &["start"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("checks: first use in this agent dir")
            && o.stdout
                .contains(&format!("    checks mark: touch {}\n", one.display())),
        "{}",
        o.all()
    );
}
