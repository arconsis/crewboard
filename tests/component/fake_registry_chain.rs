//! The chain of registry issues (spec/board#registry-chain), against the fake GitHub of
//! `tests/support/board.rs`.
//!
//! GitHub refuses a comment on an issue with 2500 comments. `crewboard registry-move` makes the
//! next registry issue and posts `/crew registry-next #<n>` in the current one. From that
//! comment on the old issue is frozen: every reader goes on in the new issue, every writer posts
//! there, and `registry_issue` of the board file stays the first issue. Near the limit every
//! other registry post is refused (`registry-full`), so that the move always has room.
//!
//! The tests set the hidden variable `CREWBOARD_TEST_REGISTRY_LIMITS` (`warn,reserve,full`), so a
//! registry with a few comments is near the limit.

use crate::support::board::{Agent, FakeBoard, INITIATIVE, OWNER, Out, REGISTRY};
use crate::support::cli::{crew, no_unhandled};
use crewboard::rules::Role;
use serde_json::Value;
use std::path::Path;

const LIMITS: &str = "CREWBOARD_TEST_REGISTRY_LIMITS";
/// The number of the first issue that the fake makes.
const NEXT: u64 = 10;

/// A command in the config dir `dir` with the registry limits `limits`.
fn run(fake: &FakeBoard, dir: &Path, limits: &str, args: &[&str]) -> Out {
    fake.run_env(dir, dir, args, &[(LIMITS, limits)])
}

/// A command of the owner (`args`, then the initiative option).
fn owner(fake: &FakeBoard, dir: &Path, limits: &str, args: &[&str]) -> Out {
    let mut v: Vec<&str> = args.to_vec();
    v.extend(["--initiative", INITIATIVE]);
    run(fake, dir, limits, &v)
}

fn ok(o: Out) -> Out {
    assert_eq!(o.code, 0, "{}", o.all());
    o
}

fn refused(o: Out, rule: &str) -> Out {
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains(rule), "{rule} missing: {}", o.all());
    o
}

fn status_json(fake: &FakeBoard, dir: &Path, limits: &str) -> Value {
    let o = ok(owner(fake, dir, limits, &["status", "--json"]));
    serde_json::from_str(o.stdout.lines().last().unwrap_or(""))
        .unwrap_or_else(|e| panic!("status --json is not JSON ({e}): {}", o.all()))
}

/// The bodies of the comments of `issue`.
fn bodies(fake: &FakeBoard, issue: u64) -> Vec<String> {
    fake.comments_of(issue).into_iter().map(|c| c.2).collect()
}

fn say(fake: &FakeBoard, who: &Agent, limits: &str, issue: u64, body: &str) -> Out {
    run(
        fake,
        &who.dir,
        limits,
        &[
            "say",
            &issue.to_string(),
            "--to",
            "coordinator",
            "--kind",
            "info",
            "--body",
            body,
        ],
    )
}

/// The crew of two agents has four registry comments (two joins, two approvals). With these
/// limits the registry is past the warning count and before the reserve.
const NEAR: &str = "3,8,9";

#[test]
fn the_owner_moves_the_registry_and_readers_and_writers_follow() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    assert_eq!(fake.comments_of(REGISTRY).len(), 4, "control: the seed");
    // before the move: one issue, a warning with the count and the command
    let v = status_json(&fake, d, NEAR);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY]));
    assert_eq!(v["registry"]["comments"], 4);
    let warning = v["registry"]["warning"].as_str().unwrap_or("");
    assert!(
        warning.contains("has 4 of 9 comments") && warning.contains("`crewboard registry-move`"),
        "{v}"
    );
    // the move: a new issue with the label and the title, locked and pinned, then the command
    let o = ok(owner(&fake, d, NEAR, &["registry-move"]));
    assert!(
        o.stdout
            .contains(&format!("next registry issue #{NEXT}: created"))
            && o.stdout.contains("registry lock: locked")
            && o.stdout.contains("registry pin: pinned")
            && o.stdout.contains(&format!(
                "owner command posted: /crew registry-next #{NEXT}"
            )),
        "{}",
        o.all()
    );
    assert_eq!(
        fake.issues_labelled("crew:registry"),
        [(NEXT, format!("Crew registry - {INITIATIVE}"), true)]
    );
    assert_eq!(
        bodies(&fake, REGISTRY).last().unwrap(),
        &format!("/crew registry-next #{NEXT}")
    );
    // the readers know both issues; the count is the one of the new issue, so no warning
    let v = status_json(&fake, d, NEAR);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY, NEXT]));
    assert_eq!(v["registry"]["current"], NEXT);
    assert_eq!(v["registry"]["comments"], 0);
    assert_eq!(v["registry"]["warning"], Value::Null);
    // a second run does nothing: no second issue, no second command
    let o = ok(owner(&fake, d, NEAR, &["registry-move"]));
    assert!(o.stdout.starts_with("nothing to do: "), "{}", o.all());
    assert_eq!(fake.issues_labelled("crew:registry").len(), 1);
    assert_eq!(fake.comments_of(REGISTRY).len(), 5);
    // an agent that names the first issue posts in the current one
    let o = ok(say(&fake, &b, NEAR, REGISTRY, "a note for the registry"));
    assert!(
        o.stdout.contains(&format!("#{NEXT}")),
        "the answer names the issue of the post: {}",
        o.all()
    );
    assert_eq!(
        fake.comments_of(REGISTRY).len(),
        5,
        "nothing in the frozen issue"
    );
    assert_eq!(fake.comments_of(NEXT).len(), 1);
    // an owner command goes to the current issue; the agent applies it and acks it there, once
    ok(owner(&fake, d, NEAR, &["pause", "--agent", &b.name]));
    assert_eq!(
        bodies(&fake, NEXT).last().unwrap(),
        &format!("/crew pause {}", b.name)
    );
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    let acks = |fake: &FakeBoard| {
        bodies(fake, NEXT)
            .iter()
            .filter(|t| t.contains("applied: /crew pause"))
            .count()
    };
    assert_eq!(acks(&fake), 1, "{:?}", bodies(&fake, NEXT));
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    assert_eq!(acks(&fake), 1, "the ack answers the command: no second ack");
    assert_eq!(
        fake.comments_of(REGISTRY).len(),
        5,
        "nothing in the frozen issue"
    );
    no_unhandled(&fake);
}

#[test]
fn a_comment_in_the_frozen_issue_counts_for_nothing_and_status_says_how_many() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    // control: the agent is approved, and a reject in the current issue ends it
    let approved = |fake: &FakeBoard| {
        let v = status_json(fake, d, NEAR);
        let a = v["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == b.name.as_str())
            .unwrap_or_else(|| panic!("no agent {}: {v}", b.name))
            .clone();
        (a["rejected"] == true, v)
    };
    assert!(!approved(&fake).0);
    // a reject that an old crewboard (or a person) posts in the frozen issue is not read
    let late = fake.owner_comment_now(REGISTRY, &format!("/crew reject {}", b.name));
    let (rejected, v) = approved(&fake);
    assert!(!rejected, "{v}");
    let notes = v["registry_notes"].to_string();
    assert!(
        notes.contains(&format!(
            "registry #{REGISTRY}: 1 comment(s) after the move to #{NEXT}"
        )) && notes.contains("are not read"),
        "{notes}"
    );
    // and it is no event for an agent
    let (events, _) = fake.poll_json(&b);
    assert!(
        !events
            .to_string()
            .contains(&format!("\"comment_id\":{late}")),
        "{events}"
    );
    // control: the same command in the current issue counts
    fake.owner_comment_now(NEXT, &format!("/crew reject {}", b.name));
    let (rejected, v) = approved(&fake);
    assert!(rejected, "{v}");
}

#[test]
fn a_next_command_of_an_account_that_is_no_owner_moves_nothing() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    let t = crewboard::clock::now_epoch() - 20;
    fake.comment_at(REGISTRY, "dev-x", "/crew registry-next #77", t, t);
    let v = status_json(&fake, d, NEAR);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY]));
    // an agent still posts in the first issue
    ok(say(&fake, &b, NEAR, REGISTRY, "still here"));
    assert_eq!(fake.comments_of(REGISTRY).len(), 6);
    // control: the same text by the owner moves the registry
    fake.owner_comment(REGISTRY, &format!("/crew registry-next #{NEXT}"));
    let v = status_json(&fake, d, NEAR);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY, NEXT]));
}

#[test]
fn in_the_reserve_every_registry_post_but_the_move_is_refused() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    // four comments, the reserve starts at four
    let reserve = "3,4,9";
    let before = fake.comments_of(REGISTRY).len();
    let o = refused(say(&fake, &b, reserve, REGISTRY, "a note"), "registry-full");
    assert!(
        o.stderr.contains("has 4 comments; GitHub allows 9")
            && o.stderr.contains("`crewboard registry-move`"),
        "{}",
        o.all()
    );
    refused(
        owner(&fake, d, reserve, &["pause", "--agent", &b.name]),
        "registry-full",
    );
    assert_eq!(
        fake.comments_of(REGISTRY).len(),
        before,
        "nothing was posted"
    );
    // `doctor`, `status` and `start` warn
    let o = ok(owner(&fake, d, reserve, &["status"]));
    assert!(
        o.stdout.contains("! the registry issue") && o.stdout.contains("has 4 of 9 comments"),
        "{}",
        o.all()
    );
    let o = run(&fake, &b.dir, reserve, &["doctor", "--setup"]);
    assert!(
        o.all().contains("warning: the registry issue") && o.all().contains("registry-move"),
        "{}",
        o.all()
    );
    let o = run(&fake, &b.dir, reserve, &["start"]);
    assert!(
        o.all().contains("warning: the registry issue"),
        "{}",
        o.all()
    );
    // control: below the warning count nothing warns and the post passes
    let o = ok(owner(&fake, d, "7,8,9", &["status"]));
    assert!(!o.stdout.contains("! the registry issue"), "{}", o.all());
    // the move has room in the reserve, and after it the posts pass again
    ok(owner(&fake, d, reserve, &["registry-move"]));
    ok(say(&fake, &b, reserve, REGISTRY, "a note"));
    // (the number of the new issue: `doctor --setup` made an issue of its own before)
    let next = fake.issues_labelled("crew:registry")[0].0;
    assert_eq!(fake.comments_of(next).len(), 1);
}

#[test]
fn a_full_registry_issue_refuses_the_move_with_the_way_out() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    let full = "3,3,4";
    let o = refused(owner(&fake, d, full, &["registry-move"]), "registry-full");
    assert!(
        o.stderr.contains("is full: it has 4 comments")
            && o.stderr
                .contains("deletes one obsolete comment of the issue by hand")
            && o.stderr.contains("`crewboard registry-move`"),
        "{}",
        o.all()
    );
    assert!(
        fake.issues_labelled("crew:registry").is_empty(),
        "no issue was made"
    );
    refused(say(&fake, &b, full, REGISTRY, "a note"), "registry-full");
    // the owner deletes one obsolete comment by hand: the move has room
    let t = crewboard::clock::now_epoch() - 20;
    let extra = fake.comment_at(REGISTRY, "dev-x", "an obsolete comment", t, t);
    refused(
        owner(&fake, d, "3,4,5", &["registry-move"]),
        "registry-full",
    );
    fake.delete_comment(extra);
    // one below full: the reserve is for the move
    ok(owner(&fake, d, "3,4,5", &["registry-move"]));
    assert_eq!(fake.issues_labelled("crew:registry").len(), 1);
}

#[test]
fn the_refusal_of_github_for_a_full_issue_is_the_same_refusal_and_a_second_move_goes_on() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    // GitHub refuses the fifth comment, and crewboard counts on the limits of GitHub (2500)
    fake.set_comment_limit(Some(4));
    let o = refused(
        say(&fake, &b, "1,2499,2500", REGISTRY, "a note"),
        "registry-full",
    );
    assert!(
        o.stderr.contains("is full") && o.stderr.contains("`crewboard registry-move`"),
        "{}",
        o.all()
    );
    refused(
        owner(&fake, d, "1,2499,2500", &["pause", "--agent", &b.name]),
        "registry-full",
    );
    // the move made the new issue, then GitHub refused the command: the same refusal
    let o = refused(
        owner(&fake, d, "1,2499,2500", &["registry-move"]),
        "registry-full",
    );
    assert!(
        o.stdout
            .contains(&format!("next registry issue #{NEXT}: created")),
        "{}",
        o.all()
    );
    assert_eq!(
        fake.comments_of(REGISTRY).len(),
        4,
        "the command was not posted"
    );
    // room again: the second run takes the issue of the first run and posts the command
    fake.set_comment_limit(None);
    let o = ok(owner(&fake, d, "1,2499,2500", &["registry-move"]));
    assert!(
        o.stdout
            .contains(&format!("next registry issue #{NEXT}: exists"))
            && o.stdout.contains(&format!(
                "owner command posted: /crew registry-next #{NEXT}"
            )),
        "{}",
        o.all()
    );
    assert_eq!(
        fake.issues_labelled("crew:registry").len(),
        1,
        "no second issue"
    );
    let v = status_json(&fake, d, NEAR);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY, NEXT]));
}

#[test]
fn only_the_owner_or_a_maintainer_moves_the_registry() {
    let fake = FakeBoard::new();
    fake.agent("hermes@fake-b", Role::Dev);
    let dir = fake.owner_dir();
    fake.set_viewer("somebody-else");
    let o = owner(&fake, dir.path(), "1,8,9", &["registry-move"]);
    fake.set_viewer(OWNER);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(fake.issues_labelled("crew:registry").is_empty());
    assert_eq!(fake.comments_of(REGISTRY).len(), 2, "nothing was posted");
    // control: the owner
    ok(owner(&fake, dir.path(), "1,8,9", &["registry-move"]));
    assert_eq!(fake.comments_of(REGISTRY).len(), 3);
}

/// The memory of the chain (spec/board#registry-chain): a host that read the moved registry
/// refuses a read that does not reach the new issue. A deleted next-command must not hide the
/// later log, which holds a reject here. The owner has no state file, so the owner still reads
/// and repairs.
#[test]
fn a_deleted_next_command_is_refused_by_a_host_that_read_the_chain_until_the_owner_repairs_it() {
    let (fake, c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    let command = fake.comments_of(REGISTRY).last().unwrap().0;
    // the later log: the owner rejects the coordinator in the new issue
    fake.owner_comment_now(NEXT, &format!("/crew reject {}", c.name));
    let rejected = |fake: &FakeBoard| {
        let v = status_json(fake, d, NEAR);
        let a = v["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == c.name.as_str())
            .unwrap()
            .clone();
        (a["rejected"] == true, v)
    };
    assert!(rejected(&fake).0, "control: the reject counts");
    // the dev agent reads the moved registry: its state file remembers the chain
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    // an account with Write access deletes the next-command
    fake.delete_comment(command);
    // the agent refuses the shorter log, for a read and for a post
    let o = refused(
        run(&fake, &b.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
    assert!(
        o.stderr.contains(&format!(
            "the `/crew registry-next #{NEXT}` of #{REGISTRY} does not count any more"
        )) && o.stderr.contains(&format!(
            "posts `/crew registry-next #{NEXT}` again as a new comment"
        )),
        "{}",
        o.all()
    );
    let before = fake.comments_of(REGISTRY).len();
    refused(
        say(&fake, &b, NEAR, REGISTRY, "a note"),
        "registry-chain-cut",
    );
    assert_eq!(
        fake.comments_of(REGISTRY).len(),
        before,
        "nothing was posted"
    );
    // the owner has no memory: the owner reads the short log (the reject is hidden there), and
    // the move does not make a new issue next to the one that the chain lost
    let (r, v) = rejected(&fake);
    assert!(!r, "{v}");
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY]));
    let o = refused(
        owner(&fake, d, NEAR, &["registry-move"]),
        "registry-chain-cut",
    );
    assert!(
        o.stderr.contains(&format!(
            "post `/crew registry-next #{NEXT}` again as a new comment"
        )),
        "{}",
        o.all()
    );
    assert_eq!(
        fake.issues_labelled("crew:registry").len(),
        1,
        "no new issue"
    );
    // the repair: the owner posts the command again as a new comment
    fake.owner_comment_now(REGISTRY, &format!("/crew registry-next #{NEXT}"));
    let (r, v) = rejected(&fake);
    assert!(r, "the full log is read again: {v}");
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY, NEXT]));
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    ok(say(&fake, &b, NEAR, REGISTRY, "a note"));
    assert_eq!(bodies(&fake, NEXT).len(), 2, "the note is in the new issue");
}

/// An edited next-command never counts, so an edit by its author cuts the chain like a
/// deletion: a host with the memory refuses, and a new comment with the command repairs it.
#[test]
fn an_edited_next_command_cuts_the_chain_and_a_new_comment_repairs_it() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    let command = fake.comments_of(REGISTRY).last().unwrap().0;
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    // control: the agent reads the chain again and again
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    fake.edit_comment(
        command,
        &format!("/crew registry-next #{NEXT}\nwhy: the old one is full"),
    );
    refused(
        run(&fake, &b.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
    let v = status_json(&fake, d, NEAR);
    assert!(
        v["registry_notes"]
            .to_string()
            .contains("an edited next-command never counts"),
        "{v}"
    );
    fake.owner_comment_now(REGISTRY, &format!("/crew registry-next #{NEXT}"));
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
}
