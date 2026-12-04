//! The request trace of key commands: which calls a command makes to GitHub, in which order.
//!
//! A test of this file runs a command against the fake, takes the requests that the command
//! made, writes each one as a line without the values that differ from run to run, and
//! compares the lines with a file in `tests/fixtures/seam/`. So a change of the code that moves
//! a call, adds a write or drops a conditional read fails here, also when the result of the
//! command is the same. It is the proof of "no behaviour change" for the work on the backend
//! seam (`docs/design/backend-contract.md`).
//!
//! What a line holds: the method, the path (the numbers of issues and pull requests stay,
//! other numbers are `N`, a commit is `SHA`), the query (the page size stays, a time is `T`),
//! whether the read is conditional, and for a write the keys of the body with the values that
//! decide what is written: the merge method and whether the SHA is the head of the PR, the
//! state of an issue, the labels, the sender, receiver and kind of a signed comment, the field,
//! option and item of a board write. A GraphQL document is a hash of its text without white
//! space, so a document that moves to another file keeps its line.
//!
//! What a trace does not see: the answers and what the code does with them, the value of a
//! time or of an ETag, the token of a request (every test agent has the same one), a call of
//! the `gh` program, and the calls of `update` to its own host.
//!
//! A change of the calls that is wanted: run the tests with `CREWBOARD_SEAM_BLESS=1`, read the
//! diff of the trace files, and commit them with the change.

use crate::support::Req;
use crate::support::board::{Agent, FakeBoard, INITIATIVE, OPTION_LIMIT, REPO};
use crate::support::cli::{GATE, crew, no_unhandled, run_ok};
use crate::support::headless::{Hub, SHA, Scenario, TICKET};
use serde_json::Value;
use std::path::PathBuf;

/// AUTHORITY.md that lets the coordinator create tickets and merge.
const AUTHORITY: &str = "---\ninitiative: fake\nowner: fake-owner\ncoordinator_may_create_tickets: true\ncoordinator_may_split_tickets: true\ncoordinator_may_merge: true\ndev_may_open_prs: true\ndev_branch_prefix: crew/\nprotected: [main]\nneeds_owner: [release, ci-config, credentials, delete, new-scope, new-repo]\n---\n\nTest authority: the coordinator may merge.\n";

/// A ticket body whose Gate only CI can meet (the headless scenarios).
const CI_ONLY: &str = "Goal: fix it\nGate: ci\n";

/// FNV-1a, 64 bit: a short name for a long text (a GraphQL document).
fn fnv(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// `text` with every run of digits as `N`, and a run of 40 or more hex digits as `SHA`. The
/// traces hold no short SHA: one would come out as letters and `N`s.
fn without_numbers(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let in_word = i > 0 && chars[i - 1].is_ascii_alphanumeric();
        let hex = chars[i..]
            .iter()
            .take_while(|c| c.is_ascii_hexdigit())
            .count();
        if !in_word && hex >= 40 {
            out.push_str("SHA");
            i += hex;
        } else if chars[i].is_ascii_digit() {
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            out.push('N');
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// The path of a REST request without the values of a run. The number of an issue or of a pull
/// request stays (the fake counts them from the same start in every run); a comment id, a run
/// id and a SHA do not. In the query the page size stays and a time is `T`.
fn rest_path(path: &str) -> String {
    let (p, q) = path.split_once('?').unwrap_or((path, ""));
    let p = p.replace("%40", "@").replace("%20", " ");
    let mut segs: Vec<String> = Vec::new();
    for seg in p.split('/') {
        let after = segs.last().map(String::as_str);
        let keep = matches!(after, Some("issues" | "pulls")) && seg.parse::<u64>().is_ok();
        segs.push(if keep {
            seg.to_string()
        } else {
            without_numbers(seg)
        });
    }
    let mut out = segs.join("/");
    if !q.is_empty() {
        let mut pairs: Vec<String> = q
            .split('&')
            .map(|kv| {
                let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                match k {
                    "since" | "created" | "until" => format!("{k}=T"),
                    "per_page" | "page" => format!("{k}={v}"),
                    _ => format!("{k}={}", without_numbers(&v.replace("%40", "@"))),
                }
            })
            .collect();
        pairs.sort();
        out.push('?');
        out.push_str(&pairs.join("&"));
    }
    out
}

/// The sorted keys of a JSON object, for a request body or the variables of a query.
fn keys(v: &Value) -> String {
    let mut k: Vec<&str> = v
        .as_object()
        .map(|o| o.keys().map(String::as_str).collect())
        .unwrap_or_default();
    k.sort_unstable();
    k.join(",")
}

/// The fields `from`, `to` and `kind` of the hidden header of a signed comment, and whether it
/// has a `re`. Empty for a text without a header.
fn header_of(text: &str) -> String {
    let Some(first) = text.lines().next().filter(|l| l.starts_with("<!-- crew ")) else {
        return String::new();
    };
    let mut out = String::new();
    for word in first.split_whitespace() {
        match word.split_once('=') {
            Some((k @ ("from" | "to" | "kind"), v)) => out.push_str(&format!(" {k}={v}")),
            Some(("re", _)) => out.push_str(" re"),
            _ => {}
        }
    }
    out
}

/// The values of a REST body that decide what the write does. `heads` are the head commits
/// that the test knows: a `sha` that is one of them is `head`, another one is `other`.
fn body_values(body: &Value, heads: &[String]) -> String {
    let mut out = String::new();
    for key in [
        "merge_method",
        "state",
        "state_reason",
        "name",
        "lock_reason",
    ] {
        if let Some(v) = body[key].as_str() {
            out.push_str(&format!(" {key}={v}"));
        }
    }
    if let Some(sha) = body["sha"].as_str() {
        let which = if heads.iter().any(|h| h == sha) {
            "head"
        } else {
            "other"
        };
        out.push_str(&format!(" sha={which}"));
    }
    if let Some(labels) = body["labels"].as_array() {
        let names: Vec<&str> = labels.iter().filter_map(Value::as_str).collect();
        out.push_str(&format!(" labels={}", names.join("|")));
    }
    if let Some(text) = body["body"].as_str() {
        out.push_str(&header_of(text));
    }
    out
}

/// The variables of a board write that name the project, the item, the field and the option.
/// The fake makes these ids from names (`PVTF_Status`, `PVTSSO_Status_Done`). The variables
/// `t` and `n` hold a text or a number of the run and are left out.
fn graphql_values(vars: &Value) -> String {
    let mut out = String::new();
    for key in ["p", "i", "f", "o"] {
        if let Some(v) = vars[key].as_str() {
            out.push_str(&format!(" {key}={}", without_numbers(v)));
        }
    }
    if let Some(ids) = vars["ids"].as_array() {
        out.push_str(&format!(" ids*{}", ids.len()));
    }
    out
}

/// One request as one line of a trace.
fn line(r: &Req, heads: &[String]) -> String {
    let cond = if r.if_none_match.is_some() {
        " if-none-match"
    } else {
        ""
    };
    let body: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    if r.path == "/graphql" {
        let doc = body["query"].as_str().unwrap_or("");
        let flat = doc.split_whitespace().collect::<Vec<_>>().join(" ");
        let kind = if flat.starts_with("mutation") {
            "mutation"
        } else {
            "query"
        };
        // the first field of the document names the call for a reader
        let first: String = flat
            .split('{')
            .nth(1)
            .unwrap_or("")
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        return format!(
            "POST /graphql {kind} {first} doc={:016x} vars=[{}]{}",
            fnv(&flat),
            keys(&body["variables"]),
            graphql_values(&body["variables"])
        );
    }
    let sent = if r.body.is_empty() {
        String::new()
    } else {
        format!(" body=[{}]{}", keys(&body), body_values(&body, heads))
    };
    format!("{} {}{cond}{sent}", r.method, rest_path(&r.path))
}

/// The trace files. A test below fails when the directory holds another set of files.
const TRACES: &[&str] = &[
    "agent-token",
    "approve",
    "approve-at-limit",
    "assign",
    "assign-with-paths",
    "close-owner-merge",
    "close-why",
    "doctor-readiness",
    "doctor-repo-move",
    "doctor-setup",
    "done",
    "done-paths-ignored",
    "headless-merge-ci",
    "headless-tick-ci-red",
    "headless-verify-ci",
    "init",
    "init-crew-login",
    "init-rerun",
    "init-with-ci",
    "late-scan-poll",
    "late-scan-status",
    "maintainer-add",
    "maintainer-remove",
    "merge",
    "mine-open-pr",
    "owner-move-closed",
    "poll",
    "poll-after-say",
    "poll-edited-owner-comment",
    "reassign-branch-only",
    "reassign-open-pr",
    "report-status",
    "resume-coordinator-open-pr",
    "resume-open-pr",
    "retro",
    "say",
    "selftest",
    "split",
    "status",
    "status-review",
    "take",
    "ticket-new",
    "verify-fail",
    "verify-pass",
    "verify-stacked",
];

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/seam")
        .join(format!("{name}.trace"))
}

/// Compare the lines of `requests` with the trace file `name`, or write the file when
/// `CREWBOARD_SEAM_BLESS` is set (never in CI: there every trace must be compared).
fn check(name: &str, requests: &[Req], heads: &[String]) {
    assert!(TRACES.contains(&name), "{name} is not in TRACES");
    let got: String = requests.iter().map(|r| line(r, heads) + "\n").collect();
    let path = fixture(name);
    if std::env::var_os("CREWBOARD_SEAM_BLESS").is_some() {
        assert!(
            std::env::var_os("CI").is_none(),
            "CREWBOARD_SEAM_BLESS is set in CI: the traces would not be compared"
        );
        std::fs::write(&path, &got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (run with CREWBOARD_SEAM_BLESS=1)", path.display()));
    assert_eq!(
        got, want,
        "the calls of `{name}` changed. If the change is wanted, run the tests with \
         CREWBOARD_SEAM_BLESS=1 and commit tests/fixtures/seam/{name}.trace"
    );
}

/// Run `step` and check the requests that it made against the trace file `name`. `requests`
/// gives every request so far; `heads` are the head commits that the test knows.
fn traced<T>(
    requests: impl Fn() -> Vec<Req>,
    name: &str,
    heads: &[String],
    step: impl FnOnce() -> T,
) -> T {
    let before = requests().len();
    let out = step();
    check(name, &requests()[before..], heads);
    out
}

/// A ticket issue. `ci_none` adds the `CI: none` line; without it `done` needs green CI.
fn ticket(fake: &FakeBoard, title: &str, ci_none: bool) -> u64 {
    let ci = if ci_none { "CI: none\n" } else { "" };
    fake.ticket_issue(
        title,
        &format!("Goal: trace.\n\n{GATE}{ci}"),
        &["crew:work"],
    )
}

/// Assign `t` to `b`; `b` reads the assignment and takes the ticket.
fn taken(fake: &FakeBoard, c: &Agent, b: &Agent, t: u64) {
    let ts = t.to_string();
    run_ok(fake, c, &["assign", &ts, "--to", &b.name]);
    let _ = fake.poll_json(b);
    run_ok(fake, b, &["take", &ts]);
}

#[test]
fn the_calls_of_one_ticket_with_ci_from_assign_to_merge() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let t = ticket(&fake, "trace: round trip", false);
    let ts = t.to_string();
    let all = || fake.requests();
    let none: &[String] = &[];

    traced(all, "assign", none, || {
        run_ok(&fake, &c, &["assign", &ts, "--to", &b.name])
    });
    traced(all, "poll", none, || fake.poll_json(&b));
    traced(all, "take", none, || run_ok(&fake, &b, &["take", &ts]));
    traced(all, "say", none, || {
        run_ok(
            &fake,
            &b,
            &[
                "say",
                &ts,
                "--to",
                &c.name,
                "--kind",
                "info",
                "--body",
                "I started.",
            ],
        )
    });
    traced(all, "poll-after-say", none, || fake.poll_json(&c));
    let pr = fake.pr_for(t, &b.name);
    fake.workflow_run(501, &pr.head, "pull_request", "success");
    fake.check_run(601, 501, &pr.head, "test", "success");
    let heads = std::slice::from_ref(&pr.head);
    let _ = fake.poll_json(&b);
    traced(all, "done", heads, || {
        run_ok(
            &fake,
            &b,
            &["done", &ts, "--pr", &pr.url, "--sha", &pr.head],
        )
    });
    let _ = fake.poll_json(&c);
    // the ticket is in Review with an open PR: `status` reads the PR and its CI
    traced(all, "status-review", heads, || {
        run_ok(&fake, &c, &["status"])
    });
    traced(all, "verify-pass", heads, || {
        run_ok(&fake, &c, &["verify", &ts])
    });
    traced(all, "merge", heads, || run_ok(&fake, &c, &["merge", &ts]));
    traced(all, "status", heads, || run_ok(&fake, &c, &["status"]));
    no_unhandled(&fake);
}

#[test]
fn the_calls_of_a_failed_verify_and_of_a_drop() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let all = || fake.requests();

    let t = ticket(&fake, "trace: verify fail", true);
    let ts = t.to_string();
    taken(&fake, &c, &b, t);
    let pr = fake.pr_for(t, &b.name);
    let _ = fake.poll_json(&b);
    run_ok(
        &fake,
        &b,
        &["done", &ts, "--pr", &pr.url, "--sha", &pr.head],
    );
    let _ = fake.poll_json(&c);
    traced(all, "verify-fail", std::slice::from_ref(&pr.head), || {
        run_ok(
            &fake,
            &c,
            &["verify", &ts, "--fail", "--body", "the gate is not met"],
        )
    });

    let dropped = ticket(&fake, "trace: drop", true);
    let ds = dropped.to_string();
    run_ok(&fake, &c, &["assign", &ds, "--to", &b.name]);
    traced(all, "close-why", &[], || {
        run_ok(&fake, &c, &["close", &ds, "--why", "no PR needed"])
    });
    no_unhandled(&fake);
}

/// A workflow that runs for crew branches and ignores the docs.
const CI_PATHS_IGNORE: &str = "name: ci\non:\n  push:\n    branches: [main, 'crew/**']\n    paths-ignore:\n      - 'docs/**'\n      - README.md\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo test\n";

#[test]
fn the_calls_of_a_done_without_a_run_and_of_selftest_read_the_workflows() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    fake.set_file(REPO, ".github/workflows/ci.yml", CI_PATHS_IGNORE);
    let all = || fake.requests();

    // no CI run exists for the head, and every workflow ignores the one file of the PR: `done`
    // reads the workflows at the head, then the base branch and its rules
    let t = ticket(&fake, "trace: paths-ignored", false);
    let ts = t.to_string();
    taken(&fake, &c, &b, t);
    let pr = fake.pr_for(t, &b.name);
    fake.set_pr_files(pr.number, &["docs/a.md"]);
    let _ = fake.poll_json(&b);
    let o = traced(
        all,
        "done-paths-ignored",
        std::slice::from_ref(&pr.head),
        || {
            run_ok(
                &fake,
                &b,
                &["done", &ts, "--pr", &pr.url, "--sha", &pr.head],
            )
        },
    );
    assert!(
        o.stdout.contains("ci: none (all files paths-ignored:"),
        "{}",
        o.all()
    );

    // `agent selftest` reads the default branch and the workflows of every repo of the initiative
    let o = traced(all, "selftest", &[], || {
        fake.run(&b.dir, &["agent", "selftest"])
    });
    assert_eq!(o.code, 0, "{}", o.all());
    no_unhandled(&fake);
}

#[test]
fn the_calls_of_mine_and_of_resume_with_an_open_pr() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let all = || fake.requests();
    let t = ticket(&fake, "trace: open pr", false);
    taken(&fake, &c, &b, t);
    let pr = fake.pr_for(t, &b.name);
    fake.workflow_run(511, &pr.head, "pull_request", "success");
    fake.check_run(611, 511, &pr.head, "test", "success");
    let _ = fake.poll_json(&b);
    let heads = std::slice::from_ref(&pr.head);

    // the ticket is In Progress and its PR is open: `mine` looks for the PR and its CI; the
    // `resume` of a dev agent reads no PR
    traced(all, "mine-open-pr", heads, || run_ok(&fake, &b, &["mine"]));
    traced(all, "resume-open-pr", heads, || {
        run_ok(&fake, &b, &["resume"])
    });
    // the coordinator lists the open PRs of crew branches, each with its CI
    traced(all, "resume-coordinator-open-pr", heads, || {
        run_ok(&fake, &c, &["resume"])
    });
    // `reassign` looks for the work that the agent left: its open PR, the newest change first
    traced(all, "reassign-open-pr", heads, || {
        run_ok(
            &fake,
            &c,
            &[
                "reassign",
                &t.to_string(),
                "--reason",
                "dead",
                "--why",
                "host crashed",
            ],
        )
    });
    no_unhandled(&fake);
}

#[test]
fn the_calls_of_ticket_new_and_of_approve() {
    let (fake, c, _b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let all = || fake.requests();
    let dir = tempfile::tempdir().unwrap();
    let body = dir.path().join("body.md");
    std::fs::write(&body, format!("Goal: trace.\n\n{GATE}CI: none\n")).unwrap();
    traced(all, "ticket-new", &[], || {
        run_ok(
            &fake,
            &c,
            &[
                "ticket",
                "new",
                "--title",
                "trace: new ticket",
                "--body-file",
                body.to_str().unwrap(),
            ],
        )
    });

    let owner = fake.owner_dir();
    traced(all, "report-status", &[], || {
        run_ok(
            &fake,
            &c,
            &[
                "report-status",
                "--health",
                "on-track",
                "--body",
                "Two tickets are open.",
            ],
        )
    });

    fake.joined("dev@fake-new");
    traced(all, "approve", &[], || {
        let o = fake.run(
            owner.path(),
            &["approve", "dev@fake-new", "--initiative", INITIATIVE],
        );
        assert_eq!(o.code, 0, "{}", o.all());
    });
    no_unhandled(&fake);
}

#[test]
fn the_calls_of_a_headless_verify_merge_and_tick_with_ci() {
    let heads = [SHA.to_string()];
    let h = Hub::new(Scenario {
        body: CI_ONLY,
        may_merge: true,
        ci_green: true,
    });
    let t = TICKET.to_string();
    traced(
        || h.requests(),
        "headless-verify-ci",
        &heads,
        || {
            let o = h.headless(&["verify", &t]);
            assert_eq!(o.code, 0, "{}", o.all());
        },
    );
    traced(
        || h.requests(),
        "headless-merge-ci",
        &heads,
        || {
            let o = h.headless(&["merge", &t]);
            assert_eq!(o.code, 0, "{}", o.all());
        },
    );
    assert!(h.merged());

    // a tick with red CI sends the ticket back
    let red = Hub::new(Scenario {
        body: CI_ONLY,
        may_merge: true,
        ci_green: false,
    });
    traced(
        || red.requests(),
        "headless-tick-ci-red",
        &heads,
        || {
            let o = red.headless(&["tick"]);
            assert_eq!(o.code, 0, "{}", o.all());
        },
    );
    assert!(h.board.unhandled().is_empty(), "{:?}", h.board.unhandled());
    assert!(
        red.board.unhandled().is_empty(),
        "{:?}",
        red.board.unhandled()
    );
}

/// The reads of the board that the other scenarios do not make: the issue bodies of the tickets
/// in work (the path check of `assign`), and the listing of the `Agent` values with the option
/// write that removes one option (`approve` with a full `Agent` field).
#[test]
fn the_calls_of_an_assign_with_paths_and_of_an_approve_at_the_option_limit() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let all = || fake.requests();
    let body = format!("Goal: trace.\nScope: src/a.rs\n\n{GATE}CI: none\n");
    let first = fake.ticket_issue("trace: in work", &body, &["crew:work"]);
    taken(&fake, &c, &b, first);
    let second = fake
        .ticket_issue("trace: same path", &body, &["crew:work"])
        .to_string();
    traced(all, "assign-with-paths", &[], || {
        run_ok(&fake, &c, &["assign", &second, "--to", &b.name])
    });

    let owner = fake.owner_dir();
    let old = fake.agent("dev@fake-old", crewboard::rules::Role::Dev);
    fake.set_item(&old.item_id, "State", "left");
    fake.set_item(&old.item_id, "Heartbeat", "2026-01-01T00:00:00Z");
    let have = fake.agent_options().len();
    let names: Vec<String> = (have..OPTION_LIMIT)
        .map(|i| format!("hand-made-{i}"))
        .collect();
    fake.seed_agent_options(&names);
    fake.joined("dev@fake-new");
    traced(all, "approve-at-limit", &[], || {
        let o = fake.run(
            owner.path(),
            &["approve", "dev@fake-new", "--initiative", INITIATIVE],
        );
        assert_eq!(o.code, 0, "{}", o.all());
        assert!(
            o.stdout.contains("pruned Agent option dev@fake-old"),
            "{}",
            o.all()
        );
    });
    no_unhandled(&fake);
}

/// The reads of a repo that the other scenarios do not make: the branches of an agent for a
/// ticket without a PR (`reassign`), and for a PR that goes onto another branch than the
/// default one the default branch of the repo and the comparison with it (`verify`).
#[test]
fn the_calls_of_a_reassign_with_a_branch_only_and_of_a_verify_of_a_stacked_pr() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let all = || fake.requests();
    let first = ticket(&fake, "trace: branch only", true);
    taken(&fake, &c, &b, first);
    fake.push_branch(&format!("crew/{}/{first}-work", b.name));
    traced(all, "reassign-branch-only", &[], || {
        run_ok(
            &fake,
            &c,
            &[
                "reassign",
                &first.to_string(),
                "--reason",
                "dead",
                "--why",
                "host crashed",
            ],
        )
    });

    let second = ticket(&fake, "trace: stacked", true);
    let ts = second.to_string();
    taken(&fake, &c, &b, second);
    let pr = fake.pr_for(second, &b.name);
    fake.set_pr_base(pr.number, "stack", &[]);
    fake.omit_default_branch_in_pr(pr.number);
    let heads = std::slice::from_ref(&pr.head);
    let _ = fake.poll_json(&b);
    run_ok(
        &fake,
        &b,
        &["done", &ts, "--pr", &pr.url, "--sha", &pr.head],
    );
    let _ = fake.poll_json(&c);
    traced(all, "verify-stacked", heads, || {
        run_ok(&fake, &c, &["verify", &ts])
    });
    no_unhandled(&fake);
}

/// The calls for an issue that the other scenarios do not make: `split` creates an issue, lists
/// the open ones and writes the body of the old one; the owner `move` of a closed ticket opens
/// its issue again.
#[test]
fn the_calls_of_a_split_and_of_an_owner_move_of_a_closed_ticket() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let all = || fake.requests();
    let old = ticket(&fake, "trace: to split", true);
    taken(&fake, &c, &b, old);
    let dir = tempfile::tempdir().unwrap();
    let body = dir.path().join("open-part.md");
    std::fs::write(&body, format!("Goal: the open part.\n\n{GATE}CI: none\n")).unwrap();
    traced(all, "split", &[], || {
        run_ok(
            &fake,
            &c,
            &[
                "ticket",
                "split",
                &old.to_string(),
                "--title",
                "trace: the open part",
                "--body-file",
                body.to_str().unwrap(),
            ],
        )
    });

    fake.close_issue(old);
    let owner = fake.owner_dir();
    traced(all, "owner-move-closed", &[], || {
        let o = fake.run(
            owner.path(),
            &[
                "move",
                &old.to_string(),
                "Backlog",
                "--initiative",
                INITIATIVE,
            ],
        );
        assert_eq!(o.code, 0, "{}", o.all());
    });
    no_unhandled(&fake);
}

/// The calls of `init` on a new board: the project, the labels, the registry issue, the rule of
/// the default branch (three reads, then the creation), and with `--with-ci` the reads of the
/// repo files that pick the test command.
#[test]
fn the_calls_of_init_without_and_with_ci() {
    for (name, last) in [("init", "--no-pr"), ("init-with-ci", "--with-ci")] {
        let fake = FakeBoard::new();
        let owner = tempfile::tempdir().unwrap();
        let args = [
            "init",
            "--initiative",
            INITIATIVE,
            "--repo",
            REPO,
            "--project",
            "15",
            last,
        ];
        traced(
            || fake.requests(),
            name,
            &[],
            || {
                let o = fake.run(owner.path(), &args);
                assert_eq!(o.code, 0, "{}", o.all());
            },
        );
        no_unhandled(&fake);
    }
}

/// The calls of `retro` after one merged ticket: the comments of the tickets, and the commits of
/// the default branch in the window of the report.
#[test]
fn the_calls_of_retro_after_a_merge() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let t = ticket(&fake, "trace: for retro", true);
    let ts = t.to_string();
    taken(&fake, &c, &b, t);
    let pr = fake.pr_for(t, &b.name);
    let heads = std::slice::from_ref(&pr.head);
    let _ = fake.poll_json(&b);
    run_ok(
        &fake,
        &b,
        &["done", &ts, "--pr", &pr.url, "--sha", &pr.head],
    );
    let _ = fake.poll_json(&c);
    run_ok(&fake, &c, &["verify", &ts]);
    run_ok(&fake, &c, &["merge", &ts]);
    traced(
        || fake.requests(),
        "retro",
        heads,
        || run_ok(&fake, &c, &["retro", "--initiative", INITIATIVE]),
    );
    no_unhandled(&fake);
}

/// The late scan: a ticket In Progress with an open PR and green CI. `status` of the
/// coordinator and the poll of the agent look for the PR (the newest change first, a page at a
/// time) and read the CI of its head.
#[test]
fn the_calls_of_the_late_scan_with_an_open_pr() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let all = || fake.requests();
    let t = ticket(&fake, "trace: late scan", false);
    taken(&fake, &c, &b, t);
    let pr = fake.pr_for(t, &b.name);
    fake.workflow_run(521, &pr.head, "pull_request", "success");
    fake.check_run(621, 521, &pr.head, "test", "success");
    let heads = std::slice::from_ref(&pr.head);
    traced(all, "late-scan-status", heads, || {
        run_ok(&fake, &c, &["status"])
    });
    traced(all, "late-scan-poll", heads, || fake.poll_json(&b));
    no_unhandled(&fake);
}

/// A close after a merge by the owner, without a `done`: `close` reads the timeline of the
/// issue for the pull requests that refer to it. GitHub closed the issue already.
#[test]
fn the_calls_of_a_close_after_an_owner_merge() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let all = || fake.requests();
    let t = ticket(&fake, "trace: owner merge", true);
    taken(&fake, &c, &b, t);
    let pr = fake.pr_for(t, &b.name);
    fake.cross_reference(t, pr.number);
    fake.merge_pr(pr.number);
    fake.close_issue(t);
    let _ = fake.poll_json(&c);
    traced(
        all,
        "close-owner-merge",
        std::slice::from_ref(&pr.head),
        || run_ok(&fake, &c, &["close", &t.to_string()]),
    );
    no_unhandled(&fake);
}

/// `init` with an agent account, and the same `init` again: the first run reads the account
/// and its permission and gives it the board; the second run finds the registry issue of the
/// first one, with its lock and its pin.
#[test]
fn the_calls_of_init_with_a_crew_login_and_of_a_rerun() {
    let fake = FakeBoard::new();
    fake.add_user("crew-account");
    let owner = tempfile::tempdir().unwrap();
    let args = [
        "init",
        "--initiative",
        INITIATIVE,
        "--repo",
        REPO,
        "--project",
        "15",
        "--crew-login",
        "crew-account",
        "--no-pr",
    ];
    for name in ["init-crew-login", "init-rerun"] {
        traced(
            || fake.requests(),
            name,
            &[],
            || {
                let o = fake.run(owner.path(), &args);
                assert_eq!(o.code, 0, "{}", o.all());
            },
        );
    }
    no_unhandled(&fake);
}

/// `doctor --readiness` of the owner: it reads AUTHORITY.md, the default branch of the main repo,
/// that branch and its rules (the reads behind the branch guard), and the board.
#[test]
fn the_calls_of_doctor_readiness() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let t = ticket(&fake, "trace: readiness", true);
    run_ok(&fake, &c, &["assign", &t.to_string(), "--to", &b.name]);
    let dir = fake.owner_dir();
    traced(
        || fake.requests(),
        "doctor-readiness",
        &[],
        || {
            let o = fake.run(dir.path(), &["doctor", "--readiness"]);
            assert_eq!(o.code, 0, "{}", o.all());
        },
    );
    no_unhandled(&fake);
}

/// `doctor --setup` of a ready agent on the shared agent account: it reads who the token belongs to
/// (and the scopes from that answer), the push access, the board, AUTHORITY.md and the registry.
/// The `gh` shim and git are local programs; the fakes are shell scripts, so the test runs on unix.
#[cfg(unix)]
#[test]
fn the_calls_of_doctor_setup() {
    use std::os::unix::fs::PermissionsExt;
    fn exe(path: &std::path::Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn git(dir: &std::path::Path, args: &[&str]) {
        let o = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", dir)
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {o:?}");
    }
    let crew = "fake-crew";
    let fake = FakeBoard::new();
    fake.set_viewer(crew);
    fake.set_scopes("project, repo");
    fake.set_file(REPO, "AUTHORITY.md", AUTHORITY);
    let agent = fake.agent_as("claude@host-b", crewboard::rules::Role::Dev, crew);
    let cd = crewboard::config::ConfigDir(agent.dir.clone());
    let mut cfg = cd.load_agent(INITIATIVE).unwrap();
    cfg.board.crew_login = Some(crew.into());
    cfg.board.insecure_one_account = false;
    cfg.runtime = "claude-code/test-model".into();
    cd.save_agent(&cfg).unwrap();
    std::fs::set_permissions(&agent.dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let env = agent.dir.join("agent.env");
    let _ = std::fs::remove_file(&env);
    std::fs::write(&env, "GH_TOKEN=ghp_faketoken\n").unwrap();
    std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o600)).unwrap();
    let shim = agent.dir.join("bin").join("gh");
    exe(&shim, &format!("#!/bin/sh\necho {crew}\n"));
    let work = tempfile::tempdir().unwrap();
    git(work.path(), &["init", "-q"]);
    git(work.path(), &["config", "user.name", crew]);
    git(
        work.path(),
        &[
            "config",
            "user.email",
            "2+fake-crew@users.noreply.github.com",
        ],
    );
    let helper = format!("!{} auth git-credential", shim.display());
    git(work.path(), &["config", "credential.helper", &helper]);
    let home = tempfile::tempdir().unwrap();
    exe(
        &home.path().join(".local/bin/claude"),
        "#!/bin/sh\nexit 0\n",
    );
    let path = format!("{}:/usr/bin:/bin", agent.dir.join("bin").display());
    let home = home.path().display().to_string();
    traced(
        || fake.requests(),
        "doctor-setup",
        &[],
        || {
            let o = fake.run_env(
                &agent.dir,
                work.path(),
                &["doctor", "--setup"],
                &[
                    ("HOME", &home),
                    ("PATH", &path),
                    ("GIT_CONFIG_NOSYSTEM", "1"),
                ],
            );
            assert_eq!(o.code, 0, "{}", o.all());
            assert!(
                o.stdout
                    .contains("acts as fake-crew, the shared agent account"),
                "{}",
                o.all()
            );
        },
    );
    no_unhandled(&fake);
}

/// `doctor --repo-move` of the owner after the repo moved: it reads AUTHORITY.md of the new
/// name, the registry, the open ticket issues and a page of the newest closed ones, and the
/// comments of each issue. Read only.
#[test]
fn the_calls_of_doctor_repo_move() {
    use crate::support::authority::{NEEDS_OWNER_ALL, authority_with};
    const NEW: &str = "new-owner/new-repo";
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let t = ticket(&fake, "trace: repo move", true);
    let ts = t.to_string();
    run_ok(&fake, &c, &["assign", &ts, "--to", &b.name]);
    run_ok(&fake, &b, &["take", &ts]);
    fake.rename_repo(NEW);
    fake.retarget_agent(&c, NEW);
    fake.retarget_agent(&b, NEW);
    let until = crewboard::clock::format_ts(crewboard::clock::now_epoch() + 3600);
    let extra = format!("former_repos:\n  - {{ name: {REPO}, until: {until} }}\n");
    fake.file_in(
        NEW,
        "AUTHORITY.md",
        &authority_with("fake-owner", NEEDS_OWNER_ALL, &extra),
    );
    let dir = fake.owner_dir_for(NEW);
    traced(
        || fake.requests(),
        "doctor-repo-move",
        &[],
        || {
            let o = fake.run(dir.path(), &["doctor", "--repo-move"]);
            assert_eq!(o.code, 0, "{}", o.all());
            assert!(
                o.stdout.contains("current name new-owner/new-repo"),
                "{}",
                o.all()
            );
        },
    );
    no_unhandled(&fake);
}

/// `maintainer remove` of the root owner: it posts the remove comment and then edits the add
/// comment to name the end of the power (the one edit of a comment that crewboard makes).
#[test]
fn the_calls_of_maintainer_remove() {
    let fake = FakeBoard::new();
    let own = FakeBoard::board_toml().replace("insecure_one_account = true\n", "");
    fake.set_file(REPO, ".crewboard.toml", &own);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        crewboard::config::ConfigDir(dir.path().to_path_buf()).board_config_path(INITIATIVE),
        &own,
    )
    .unwrap();
    fake.set_user_id("maint-a", 501);
    let o = fake.run(
        dir.path(),
        &["maintainer", "add", "maint-a", "--initiative", INITIATIVE],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    traced(
        || fake.requests(),
        "maintainer-remove",
        &[],
        || {
            let o = fake.run(
                dir.path(),
                &[
                    "maintainer",
                    "remove",
                    "maint-a",
                    "--initiative",
                    INITIATIVE,
                ],
            );
            assert_eq!(o.code, 0, "{}", o.all());
            assert!(o.stdout.contains("now reads:"), "{}", o.all());
        },
    );
    no_unhandled(&fake);
}

/// A `poll` that meets an edited comment of the owner in the registry issue: it reads who
/// edited it (the editors query by node id), as for every edited comment of a maintainer.
#[test]
fn the_calls_of_a_poll_with_an_edited_owner_comment() {
    let (fake, _c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let id = fake.owner_comment(crate::support::board::REGISTRY, "a note of the owner");
    fake.edit_comment(id, "a note of the owner, edited");
    traced(
        || fake.requests(),
        "poll-edited-owner-comment",
        &[],
        || fake.poll_json(&b),
    );
    no_unhandled(&fake);
}

/// `maintainer add` of the root owner on a crew board with own accounts: it reads who the
/// token belongs to, and the user id of the new maintainer by its login.
#[test]
fn the_calls_of_maintainer_add() {
    let fake = FakeBoard::new();
    let own = FakeBoard::board_toml().replace("insecure_one_account = true\n", "");
    fake.set_file(REPO, ".crewboard.toml", &own);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        crewboard::config::ConfigDir(dir.path().to_path_buf()).board_config_path(INITIATIVE),
        &own,
    )
    .unwrap();
    fake.set_user_id("maint-a", 501);
    traced(
        || fake.requests(),
        "maintainer-add",
        &[],
        || {
            let o = fake.run(
                dir.path(),
                &["maintainer", "add", "maint-a", "--initiative", INITIATIVE],
            );
            assert_eq!(o.code, 0, "{}", o.all());
        },
    );
    no_unhandled(&fake);
}

/// `agent token`: the token from standard input is checked against GitHub (who it belongs to,
/// and its scopes) before it is written.
#[test]
fn the_calls_of_agent_token() {
    use std::io::Write;
    let fake = FakeBoard::new();
    fake.set_viewer("crew-bot");
    fake.set_scopes("project, repo");
    let home = tempfile::tempdir().unwrap();
    traced(
        || fake.requests(),
        "agent-token",
        &[],
        || {
            let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_crewboard"));
            c.args(["agent", "token", "--initiative", "my-crew"])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", home.path())
                .env("CREWBOARD_API_BASE", fake.base())
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            let mut child = c.spawn().unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"ghp_crewTokenSECRET1234567890\n")
                .unwrap();
            let o = child.wait_with_output().unwrap();
            assert_eq!(o.status.code(), Some(0), "{o:?}");
        },
    );
}

#[test]
fn the_directory_of_traces_holds_exactly_the_listed_files() {
    assert!(TRACES.windows(2).all(|w| w[0] < w[1]), "TRACES is sorted");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/seam");
    let mut found: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    let mut want: Vec<String> = TRACES.iter().map(|n| format!("{n}.trace")).collect();
    want.sort();
    assert_eq!(found, want, "{}", dir.display());
}

#[test]
fn a_trace_line_drops_the_values_of_a_run_and_keeps_what_a_write_writes() {
    let req = |method: &str, path: &str, body: &str, cond: bool| Req {
        method: method.to_string(),
        path: path.to_string(),
        body: body.to_string(),
        bearer: None,
        if_none_match: cond.then(|| "W/\"1\"".to_string()),
    };
    let head = "0123456789abcdef0123456789abcdef01234567".to_string();
    let heads = [head.clone()];
    assert_eq!(
        line(
            &req(
                "GET",
                "/repos/o/r/issues/comments?since=2026-01-02T03:04:05Z&per_page=100",
                "",
                true
            ),
            &heads
        ),
        "GET /repos/o/r/issues/comments?per_page=100&since=T if-none-match"
    );
    // the number of an issue stays, the id of a comment does not
    assert_eq!(
        line(
            &req("GET", "/repos/o/r/issues/12/comments", "", false),
            &heads
        ),
        "GET /repos/o/r/issues/12/comments"
    );
    assert_eq!(
        line(
            &req("DELETE", "/repos/o/r/issues/comments/1007", "", false),
            &heads
        ),
        "DELETE /repos/o/r/issues/comments/N"
    );
    // a merge names its method, and whether the SHA is the head that the test knows
    let merge = |sha: &str| {
        line(
            &req(
                "PUT",
                "/repos/o/r/pulls/12/merge",
                &format!("{{\"sha\":\"{sha}\",\"merge_method\":\"squash\"}}"),
                false,
            ),
            &heads,
        )
    };
    assert_eq!(
        merge(&head),
        "PUT /repos/o/r/pulls/12/merge body=[merge_method,sha] merge_method=squash sha=head"
    );
    assert_eq!(
        merge("ffffffffffffffffffffffffffffffffffffffff"),
        "PUT /repos/o/r/pulls/12/merge body=[merge_method,sha] merge_method=squash sha=other"
    );
    assert_eq!(
        line(
            &req(
                "GET",
                "/repos/o/r/commits/0123456789abcdef0123456789abcdef01234567/check-runs",
                "",
                false
            ),
            &heads
        ),
        "GET /repos/o/r/commits/SHA/check-runs"
    );
    // a signed comment names its sender, receiver and kind, not its time or signature
    assert_eq!(
        line(
            &req(
                "POST",
                "/repos/o/r/issues/12/comments",
                "{\"body\":\"<!-- crew v=1 from=a@h to=owner kind=done re=#12/c-5 ts=2026-01-02T03:04:05Z sig=abc -->\\ntext\"}",
                false
            ),
            &heads
        ),
        "POST /repos/o/r/issues/12/comments body=[body] from=a@h to=owner kind=done re"
    );
    // a board write names the item, the field and the option; a read names how many ids
    let write = line(
        &req(
            "POST",
            "/graphql",
            "{\"query\":\"mutation($p:ID!){ updateProjectV2ItemFieldValue(input:{}){ id } }\",\"variables\":{\"p\":\"PVT_1\",\"i\":\"PVTI_10\",\"f\":\"PVTF_Status\",\"o\":\"PVTSSO_Status_Done\"}}",
            false,
        ),
        &heads,
    );
    assert!(
        write.ends_with(" vars=[f,i,o,p] p=PVT_N i=PVTI_N f=PVTF_Status o=PVTSSO_Status_Done"),
        "{write}"
    );
    let a = line(
        &req(
            "POST",
            "/graphql",
            "{\"query\":\"query($ids:[ID!]!){ nodes(ids:$ids){ id } }\",\"variables\":{\"ids\":[\"PVTI_1\"]}}",
            false,
        ),
        &heads,
    );
    let b = line(
        &req(
            "POST",
            "/graphql",
            "{\"query\":\"query($ids:[ID!]!){\\n  nodes(ids:$ids){ id } }\",\"variables\":{\"ids\":[\"PVTI_2\"]}}",
            false,
        ),
        &heads,
    );
    assert_eq!(a, b, "white space and the values of the ids do not count");
    assert!(a.starts_with("POST /graphql query nodes doc="), "{a}");
    assert!(a.ends_with(" vars=[ids] ids*1"), "{a}");
}
