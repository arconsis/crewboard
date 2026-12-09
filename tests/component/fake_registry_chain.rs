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

use crate::support::board::{Agent, FakeBoard, INITIATIVE, OWNER, Out, REGISTRY, REPO};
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
    // (the one comment of the new issue is its back pointer)
    assert_eq!(
        bodies(&fake, NEXT),
        [format!("/crew registry-from #{REGISTRY}")]
    );
    assert_eq!(v["registry"]["comments"], 1);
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
    assert_eq!(fake.comments_of(NEXT).len(), 2);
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
        )) && notes.contains("are not read")
            && notes.contains(&format!(
                "1 `/crew` command(s) in #{REGISTRY} after the move do not count; post them in #{NEXT}"
            )),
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
    // the issue 77 points back, so only the author of the next-command is wrong
    fake.owner_comment(77, &format!("/crew registry-from #{REGISTRY}"));
    fake.comment_at(REGISTRY, "dev-x", "/crew registry-next #77", t, t);
    let v = status_json(&fake, d, NEAR);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY]));
    // an agent still posts in the first issue
    ok(say(&fake, &b, NEAR, REGISTRY, "still here"));
    assert_eq!(fake.comments_of(REGISTRY).len(), 6);
    // control: the same text by the owner moves the registry
    fake.owner_comment(NEXT, &format!("/crew registry-from #{REGISTRY}"));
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
    assert_eq!(
        fake.comments_of(next).len(),
        2,
        "the back pointer and the note"
    );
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
fn only_the_root_owner_moves_the_registry() {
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
/// and repairs. The repair with `at=` restores the old freeze: an owner command that landed in
/// the old issue after it does not start to count.
#[test]
fn a_deleted_next_command_is_refused_by_a_host_with_the_memory_and_at_restores_the_freeze() {
    let (fake, c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    let pointer = fake.comments_of(NEXT)[0].0;
    let command = fake.comments_of(REGISTRY).last().unwrap().0;
    // the later log: the owner rejects the coordinator in the new issue
    fake.owner_comment_now(NEXT, &format!("/crew reject {}", c.name));
    // a stale owner command in the frozen issue: a reject of the dev agent
    fake.owner_comment_now(REGISTRY, &format!("/crew reject {}", b.name));
    let rejected = |fake: &FakeBoard| {
        let v = status_json(fake, d, NEAR);
        let of = |name: &str| {
            v["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["name"] == name)
                .unwrap()["rejected"]
                == true
        };
        ((of(&c.name), of(&b.name)), v)
    };
    assert_eq!(rejected(&fake).0, (true, false), "control");
    // the dev agent reads the moved registry: its state file remembers the chain
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    // an account with Write access deletes the next-command
    fake.delete_comment(command);
    // the agent refuses the shorter log, for a read and for a post, with the exact repair
    let o = refused(
        run(&fake, &b.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
    assert!(
        o.stderr.contains(&format!(
            "no `/crew registry-next #{NEXT}` of #{REGISTRY} counts any more"
        )) && o.stderr.contains(&format!(
            "post `/crew registry-next #{NEXT} at={command}` as a new comment in {REPO}#{REGISTRY}"
        )) && o.stderr.contains(&format!(
            "post `/crew registry-from #{REGISTRY} since={pointer}` in {REPO}#{NEXT} before that"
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
    // the owner has no memory: the owner reads the short log (the reject of the coordinator is
    // hidden there, and the stale reject counts), and the move does not make a new issue next
    // to the one that the chain does not reach
    let (r, v) = rejected(&fake);
    assert_eq!(r, (false, true), "{v}");
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY]));
    let o = refused(
        owner(&fake, d, NEAR, &["registry-move"]),
        "registry-chain-cut",
    );
    assert!(
        o.stderr.contains(&format!(
            "{REPO}#{NEXT} is an issue with the label `crew:registry` and a back pointer (`/crew registry-from #{REGISTRY}` of the root owner) that the registry chain does not reach"
        )) && o.stderr.contains("Read its comments before any repair")
            && o.stderr.contains(&format!(
                "The move stays blocked while #{NEXT} has the label"
            )),
        "{}",
        o.all()
    );
    // the guard reads the back pointer, not the title or the state: an account with Write that
    // closes and renames the issue does not get a new issue made next to it
    fake.close_and_rename(NEXT, "old stuff");
    refused(
        owner(&fake, d, NEAR, &["registry-move"]),
        "registry-chain-cut",
    );
    assert_eq!(
        fake.issues_labelled("crew:registry").len(),
        1,
        "no new issue"
    );
    // a next-command without `at=` freezes the old issue at the new comment: the stale reject
    // counts then, and the host with the memory refuses that chain too
    let plain = fake.owner_comment_now(REGISTRY, &format!("/crew registry-next #{NEXT}"));
    assert_eq!(rejected(&fake).0, (true, true));
    let o = refused(
        run(&fake, &b.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
    assert!(
        o.stderr.contains(&format!(
            "first delete the comment {plain} of {REPO}#{REGISTRY}"
        )) && o.stderr.contains(&format!(
            "then post `/crew registry-next #{NEXT} at={command}` as a new comment in {REPO}#{REGISTRY}"
        )),
        "{}",
        o.all()
    );
    // the repair of the text: the old freeze is back, and the log is the one from before
    fake.delete_comment(plain);
    fake.owner_comment_now(
        REGISTRY,
        &format!("/crew registry-next #{NEXT} at={command}"),
    );
    let (r, v) = rejected(&fake);
    assert_eq!(r, (true, false), "the full log, and no stale command: {v}");
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY, NEXT]));
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    ok(say(&fake, &b, NEAR, REGISTRY, "a note"));
    assert!(
        bodies(&fake, NEXT).last().unwrap().contains("a note"),
        "the note is in the new issue"
    );
}

/// An edited next-command never counts, so an edit by its author cuts the chain like a
/// deletion: a host with the memory refuses, and a new command with `at=` repairs it.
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
            .contains("an edited link command never counts"),
        "{v}"
    );
    // a new command with `at=` restores the freeze of the edited one
    fake.owner_comment_now(
        REGISTRY,
        &format!("/crew registry-next #{NEXT} at={command}"),
    );
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
}

/// The next issue may hold an old log. Only the comments from the back pointer on count: a
/// reject of the root owner from before it does nothing to this board. A target without a
/// back pointer moves nothing.
#[test]
fn the_old_log_of_a_next_issue_counts_for_nothing_and_a_target_without_a_back_pointer_moves_nothing()
 {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    let rejected = |fake: &FakeBoard| {
        let v = status_json(fake, d, NEAR);
        let a = v["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == b.name.as_str())
            .unwrap()
            .clone();
        (a["rejected"] == true, v)
    };
    // the issue 20 holds an old log of the root owner: a reject of the dev agent
    fake.owner_comment(20, &format!("/crew reject {}", b.name));
    // a next-command to it without a back pointer moves nothing, and status says why
    let first = fake.owner_comment(REGISTRY, "/crew registry-next #20");
    let (r, v) = rejected(&fake);
    assert!(!r, "{v}");
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY]));
    assert!(
        v["registry_notes"].to_string().contains(&format!(
            "registry-next #20 (comment {first}) ignored: #20 holds no valid `/crew registry-from #{REGISTRY}`"
        )),
        "{v}"
    );
    ok(say(&fake, &b, NEAR, REGISTRY, "still the first issue"));
    // a back pointer that comes later does not make the old next-command count: the first
    // issue is not frozen at that old comment
    fake.owner_comment_now(20, &format!("/crew registry-from #{REGISTRY}"));
    let (_, v) = rejected(&fake);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY]));
    assert!(
        v["registry_notes"].to_string().contains(&format!(
            "registry-next #20 (comment {first}) ignored: the `/crew registry-from #{REGISTRY}` of #20 is newer than this command"
        )),
        "{v}"
    );
    // the next-command as a new comment counts; the old reject before the pointer does not
    fake.owner_comment_now(REGISTRY, "/crew registry-next #20");
    let (r, v) = rejected(&fake);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY, 20]));
    assert!(!r, "the old log does not count: {v}");
    assert!(
        v["registry_notes"]
            .to_string()
            .contains("registry #20: 1 comment(s) before its `/crew registry-from`"),
        "{v}"
    );
    // control: the same reject after the back pointer counts
    fake.owner_comment_now(20, &format!("/crew reject {}", b.name));
    assert!(rejected(&fake).0);
}

/// An owner command that races a move: the registry moves between the read of the command and
/// its post. The comment is in the frozen issue after the move, so the command posts it again
/// in the new issue and says so. The agent gets it once.
#[test]
fn an_owner_command_that_lands_after_a_move_is_posted_again_in_the_new_issue() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    let pause = format!("/crew pause {}", b.name);
    // control: without a move the command is posted once, and nothing is said
    let o = ok(owner(&fake, d, NEAR, &["resume", "--agent", &b.name]));
    assert!(!o.stdout.contains("posted again"), "{}", o.all());
    assert_eq!(fake.comments_of(REGISTRY).len(), 5);
    // the move lands just before the post of the pause
    fake.before_next_post(
        REGISTRY,
        &[
            (30, &format!("/crew registry-from #{REGISTRY}")),
            (REGISTRY, "/crew registry-next #30"),
        ],
    );
    let o = ok(owner(&fake, d, NEAR, &["pause", "--agent", &b.name]));
    assert!(
        o.stdout
            .contains("the registry moved to #30 while this command ran")
            && o.stdout.contains("did not count and is deleted")
            && o.stdout.contains("the command was posted again in #30"),
        "{}",
        o.all()
    );
    assert!(
        !bodies(&fake, REGISTRY).contains(&pause),
        "the stale command is deleted from the frozen issue: {:?}",
        bodies(&fake, REGISTRY)
    );
    assert_eq!(
        bodies(&fake, 30).last().unwrap(),
        &pause,
        "the one that counts"
    );
    // the agent applies the pause once
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    let acks = bodies(&fake, 30)
        .iter()
        .filter(|t| t.contains("applied: /crew pause"))
        .count();
    assert_eq!(acks, 1, "{:?}", bodies(&fake, 30));
}

/// The registry moves a second time while the command is posted again: the command stops with
/// an error that names both comments, and it does not post a third time.
#[test]
fn an_owner_command_stops_when_the_registry_moves_twice_while_it_runs() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    fake.before_next_post(
        REGISTRY,
        &[
            (30, &format!("/crew registry-from #{REGISTRY}")),
            (REGISTRY, "/crew registry-next #30"),
        ],
    );
    fake.before_next_post(
        30,
        &[
            (31, "/crew registry-from #30"),
            (30, "/crew registry-next #31"),
        ],
    );
    let o = owner(&fake, d, NEAR, &["pause", "--agent", &b.name]);
    assert_ne!(o.code, 0, "{}", o.all());
    assert!(
        o.stderr
            .contains("the registry moved twice while this command ran"),
        "{}",
        o.all()
    );
    let pause = format!("/crew pause {}", b.name);
    let posted = |issue: u64| bodies(&fake, issue).iter().filter(|t| **t == pause).count();
    assert_eq!(
        (posted(REGISTRY), posted(30), posted(31)),
        (1, 1, 0),
        "two posts, both in a frozen issue, and no third one"
    );
    // the pause counts for nothing: the agent goes on
    let v = status_json(&fake, d, NEAR);
    assert_eq!(
        v["registry"]["issues"],
        serde_json::json!([REGISTRY, 30, 31])
    );
}

/// A deleted back pointer cuts the chain like a deleted next-command. The repair is two
/// comments in order: the back pointer again with `since=`, then the next-command again with
/// `at=`. The log is then exactly the one from before.
#[test]
fn a_deleted_back_pointer_is_repaired_with_since_and_a_next_command_with_at() {
    let (fake, c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    let pointer = fake.comments_of(NEXT)[0].0;
    let command = fake.comments_of(REGISTRY).last().unwrap().0;
    fake.owner_comment_now(NEXT, &format!("/crew reject {}", c.name));
    let rejected = |fake: &FakeBoard| {
        let v = status_json(fake, d, NEAR);
        let of = |name: &str| {
            v["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["name"] == name)
                .unwrap()["rejected"]
                == true
        };
        ((of(&c.name), of(&b.name)), v)
    };
    assert_eq!(rejected(&fake).0, (true, false), "control");
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    // an account with Write access deletes the back pointer: the next-command has no target
    fake.delete_comment(pointer);
    let (r, v) = rejected(&fake);
    assert_eq!(r, (false, false), "a host without the memory: {v}");
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY]));
    // a host with the memory refuses, and the text names both comments of the repair
    let o = refused(
        run(&fake, &b.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
    assert!(
        o.stderr.contains(&format!(
            "post `/crew registry-next #{NEXT} at={command}` as a new comment in {REPO}#{REGISTRY}"
        )) && o.stderr.contains(&format!(
            "post `/crew registry-from #{REGISTRY} since={pointer}` in {REPO}#{NEXT} before that"
        )),
        "{}",
        o.all()
    );
    // an owner command in the first issue while the chain is cut
    fake.owner_comment_now(REGISTRY, &format!("/crew reject {}", b.name));
    // step 1 alone moves nothing: the old next-command is older than the new back pointer
    fake.owner_comment_now(
        NEXT,
        &format!("/crew registry-from #{REGISTRY} since={pointer}"),
    );
    let (_, v) = rejected(&fake);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY]));
    assert!(
        v["registry_notes"].to_string().contains(&format!(
            "post `/crew registry-next #{NEXT}` again as a new comment in #{REGISTRY}"
        )),
        "{v}"
    );
    refused(
        run(&fake, &b.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
    // step 2: the next-command with `at=`. The reject of the new issue rejects again, and the
    // command that landed in the old issue after the old freeze does not count
    fake.owner_comment_now(
        REGISTRY,
        &format!("/crew registry-next #{NEXT} at={command}"),
    );
    let (r, v) = rejected(&fake);
    assert_eq!(r, (true, false), "{v}");
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY, NEXT]));
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
}

/// After the move the old issue says in its body that it moved, and the pin is on the new one.
#[test]
fn the_old_issue_says_that_it_moved_and_the_pin_moves() {
    let (fake, _c, _b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    let title = format!("Crew registry - {INITIATIVE}");
    fake.issue_titled(REGISTRY, &["crew:registry"], &title);
    fake.pin(REGISTRY);
    let o = ok(owner(&fake, d, NEAR, &["registry-move"]));
    let next = fake
        .issues_labelled("crew:registry")
        .into_iter()
        .map(|i| i.0)
        .max()
        .unwrap();
    assert_eq!(
        fake.issue_body(REGISTRY),
        format!("Moved: the registry goes on in #{next}. Comments here no longer count.\n\n"),
        "{}",
        o.all()
    );
    assert_eq!(fake.pins(), [next], "{}", o.all());
    assert!(
        o.stdout
            .contains(&format!("registry pin: #{REGISTRY} unpinned"))
            && o.stdout.contains("registry pin: pinned"),
        "{}",
        o.all()
    );
    no_unhandled(&fake);
}

/// The chain goes another way than the one that a host remembers (the owner named another
/// issue after a cut). The refusal names both ways out and the state file; without the key the
/// host follows the chain of today.
#[test]
fn a_host_that_remembers_another_chain_is_told_both_ways_out_and_follows_after_the_key_is_removed()
{
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    let command = fake.comments_of(REGISTRY).last().unwrap().0;
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    // the next-command is deleted, and the owner names another issue
    fake.delete_comment(command);
    fake.owner_comment_now(40, &format!("/crew registry-from #{REGISTRY}"));
    fake.owner_comment_now(REGISTRY, "/crew registry-next #40");
    let o = refused(
        run(&fake, &b.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
    let state = std::fs::read_dir(b.dir.join("state"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().is_some_and(|x| x == "json"))
        .expect("the state file of the agent");
    assert!(
        o.stderr.contains("the log now goes on in #40")
            && o.stderr.contains("first delete the comment ")
            && o.stderr
                .contains("(the `/crew registry-next #40` that counts now")
            && o.stderr.contains(&format!(
                "removes the key `registry_chain_seen` from the state file {}",
                state.display()
            )),
        "{}",
        o.all()
    );
    // the operator removes the key: the host follows the chain of today
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
    let seen: Vec<u64> = v["registry_chain_seen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["issue"].as_u64().unwrap())
        .collect();
    assert_eq!(seen, [REGISTRY, NEXT]);
    v.as_object_mut().unwrap().remove("registry_chain_seen");
    std::fs::write(&state, v.to_string()).unwrap();
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(v["registry_chain_seen"][1]["issue"], 40);
}

/// The state file of the agent `who`.
fn state_file(who: &Agent) -> std::path::PathBuf {
    std::fs::read_dir(who.dir.join("state"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().is_some_and(|x| x == "json"))
        .expect("the state file of the agent")
}

fn chain_memory(who: &Agent) -> Value {
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(state_file(who)).unwrap()).unwrap();
    v["registry_chain_seen"].clone()
}

/// Only the root owner makes a link: the commands of a maintainer move nothing, and
/// `registry-move` refuses a maintainer. The memory of the chain holds the lower bound and the
/// freeze of each issue: a back pointer that is deleted and posted again leaves the log of
/// the issue before it out, with the same issues in the chain, and a host with the memory
/// refuses that. Deleting the `since=` pointer of the repair later is refused too.
#[test]
fn a_maintainer_moves_nothing_and_a_pointer_that_is_posted_again_is_refused_with_the_repair() {
    let (fake, c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    let t = crewboard::clock::now_epoch();
    fake.set_user_id("maint-a", 501);
    fake.comment_at(
        REGISTRY,
        OWNER,
        "/crew maintainer add maint-a id=501",
        t - 60,
        t - 60,
    );
    // the move is a step of the root owner
    fake.set_viewer("maint-a");
    let o = owner(&fake, d, NEAR, &["registry-move"]);
    fake.set_viewer(OWNER);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("maintainer-needs-root-owner")
            && o.stderr.contains("moves the registry to a new issue"),
        "{}",
        o.all()
    );
    assert!(fake.issues_labelled("crew:registry").is_empty());
    // the two commands of the maintainer by hand move nothing
    fake.comment_at(
        40,
        "maint-a",
        &format!("/crew registry-from #{REGISTRY}"),
        t,
        t,
    );
    let by_maint = fake.comment_at(REGISTRY, "maint-a", "/crew registry-next #40", t, t);
    let v = status_json(&fake, d, NEAR);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY]));
    assert!(
        v["registry_notes"].to_string().contains(&format!(
            "registry-next #40 (comment {by_maint}) ignored: only the root owner"
        )),
        "{v}"
    );
    // the root owner moves the registry, and the dev agent remembers the chain
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    let pointer = fake.comments_of(NEXT)[0].0;
    let command = fake.comments_of(REGISTRY).last().unwrap().0;
    let reject = fake.owner_comment_now(NEXT, &format!("/crew reject {}", c.name));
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
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    assert_eq!(
        chain_memory(&b),
        serde_json::json!([
            {"issue": REGISTRY, "from": 0, "frozen_at": command},
            {"issue": NEXT, "from": pointer, "read_to": reject}
        ])
    );
    // the pointer is deleted, and both commands are posted again without `since=` and `at=`
    fake.delete_comment(pointer);
    let again = fake.owner_comment_now(NEXT, &format!("/crew registry-from #{REGISTRY}"));
    fake.owner_comment_now(REGISTRY, &format!("/crew registry-next #{NEXT}"));
    // a reader without the memory has the same issues and no reject
    let (r, v) = rejected(&fake);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY, NEXT]));
    assert!(!r, "the reject is before the new back pointer: {v}");
    // the host with the memory refuses, with the numbers and the repair
    let o = refused(
        run(&fake, &b.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
    let state = state_file(&b);
    assert!(
        o.stderr.contains(&format!(
            "this host read the registry issue {REPO}#{NEXT} from the comment {pointer} on, but its `/crew registry-from #{REGISTRY}` now lets it count from the comment {again} on"
        )) && o.stderr.contains(&format!(
            "first `/crew registry-from #{REGISTRY} since={pointer}` in {REPO}#{NEXT}, then `/crew registry-next #{NEXT} at={command}` as a new comment in {REPO}#{REGISTRY}"
        )) && o.stderr.contains(&format!(
            "removes the key `registry_chain_seen` from the state file {}",
            state.display()
        )),
        "{}",
        o.all()
    );
    refused(
        say(&fake, &b, NEAR, REGISTRY, "a note"),
        "registry-chain-cut",
    );
    // the repair of the text, by the root owner
    let since = fake.owner_comment_now(
        NEXT,
        &format!("/crew registry-from #{REGISTRY} since={pointer}"),
    );
    fake.owner_comment_now(
        REGISTRY,
        &format!("/crew registry-next #{NEXT} at={command}"),
    );
    let (r, v) = rejected(&fake);
    assert!(r, "the reject counts again: {v}");
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    let memory = chain_memory(&b);
    assert_eq!(
        (&memory[0]["frozen_at"], &memory[1]["from"]),
        (&serde_json::json!(command), &serde_json::json!(pointer))
    );
    // somebody deletes the `since=` pointer: the older pointer and its command count again,
    // with the same issues. The host with the memory refuses
    fake.delete_comment(since);
    let (r, v) = rejected(&fake);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY, NEXT]));
    assert!(!r, "{v}");
    refused(
        run(&fake, &b.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
}

/// A state file with an earlier form of the memory (the issues only, or the issues with their
/// lower bounds): the read passes and stores the full form.
#[test]
fn a_chain_memory_in_an_earlier_form_passes_and_is_filled() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    ok(owner(&fake, dir.path(), NEAR, &["registry-move"]));
    let pointer = fake.comments_of(NEXT)[0].0;
    let command = fake.comments_of(REGISTRY).last().unwrap().0;
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    let full = chain_memory(&b);
    assert_eq!(
        (&full[0], &full[1]["from"]),
        (
            &serde_json::json!({"issue": REGISTRY, "from": 0, "frozen_at": command}),
            &serde_json::json!(pointer)
        )
    );
    let state = state_file(&b);
    for earlier in [
        serde_json::json!([REGISTRY, NEXT]),
        serde_json::json!([{"issue": REGISTRY, "from": 0}, {"issue": NEXT, "from": pointer}]),
    ] {
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
        v["registry_chain_seen"] = earlier;
        std::fs::write(&state, v.to_string()).unwrap();
        ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
        assert_eq!(chain_memory(&b), full);
    }
}

/// An owner command of the CLI whose issue is not in the chain any more after its post is an
/// error that says so, not a success.
#[test]
fn an_owner_command_whose_issue_left_the_chain_is_an_error() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    let command = fake.comments_of(REGISTRY).last().unwrap().0;
    // somebody deletes the next-command just before the post of the pause in the new issue
    fake.delete_before_next_post(NEXT, command);
    let o = owner(&fake, d, NEAR, &["pause", "--agent", &b.name]);
    assert_ne!(o.code, 0, "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "#{NEXT} is not an issue of the registry chain any more, so the comment does not count"
        )),
        "{}",
        o.all()
    );
}

/// A failed read of the chain after the post of an owner command is a warning, and the rest of
/// the command still runs: a maintainer remove writes `until=` into the add comment.
#[test]
fn a_failed_read_after_the_post_of_a_maintainer_remove_still_writes_until() {
    let (fake, _c, _b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    let t = crewboard::clock::now_epoch();
    fake.set_user_id("maint-a", 501);
    let add = fake.comment_at(
        REGISTRY,
        OWNER,
        "/crew maintainer add maint-a id=501",
        t - 60,
        t - 60,
    );
    fake.fail_comment_lists_after_next_post();
    let o = ok(owner(&fake, d, NEAR, &["maintainer", "remove", "maint-a"]));
    assert!(
        o.stderr
            .contains("the registry could not be read again after the post"),
        "{}",
        o.all()
    );
    assert!(
        fake.comment_body(add)
            .starts_with("/crew maintainer add maint-a id=501 until="),
        "{}",
        fake.comment_body(add)
    );
    assert_eq!(
        bodies(&fake, REGISTRY).last().unwrap(),
        "/crew maintainer remove maint-a id=501"
    );
}

/// A run of `registry-move` that finds the move done checks the body line and the pin again:
/// a run that stopped after the next-command leaves them undone.
#[test]
fn a_rerun_after_the_move_writes_the_body_line_that_an_earlier_run_left_out() {
    let (fake, _c, _b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    fake.issue_titled(
        REGISTRY,
        &["crew:registry"],
        &format!("Crew registry - {INITIATIVE}"),
    );
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    let next = fake
        .issues_labelled("crew:registry")
        .into_iter()
        .map(|i| i.0)
        .max()
        .unwrap();
    let moved = fake.issue_body(REGISTRY);
    assert!(moved.starts_with("Moved: "), "{moved}");
    // as after a run that stopped behind the next-command
    fake.set_issue_body(REGISTRY, "the registry of the crew");
    let o = ok(owner(&fake, d, NEAR, &["registry-move"]));
    assert!(
        o.stdout.starts_with("nothing to do: ")
            && o.stdout.contains(&format!(
                "old registry body: says that #{REGISTRY} moved to #{next}"
            )),
        "{}",
        o.all()
    );
    assert!(fake.issue_body(REGISTRY).starts_with("Moved: "));
    // control: a third run changes nothing
    let o = ok(owner(&fake, d, NEAR, &["registry-move"]));
    assert!(
        o.stdout
            .contains(&format!("old registry body: ok (#{REGISTRY})")),
        "{}",
        o.all()
    );
}

/// Two moves at once: the slower one says that another move was faster, deletes its own
/// next-command and names its left-over issue. That issue holds only a back pointer, so it
/// does not stop a later move.
#[test]
fn a_move_that_loses_a_race_names_its_left_over_and_does_not_block_a_later_move() {
    let (fake, _c, _b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    // another move lands just before the next-command of this run
    fake.before_next_post(
        REGISTRY,
        &[
            (30, &format!("/crew registry-from #{REGISTRY}")),
            (REGISTRY, "/crew registry-next #30"),
        ],
    );
    let o = owner(&fake, d, NEAR, &["registry-move"]);
    assert_ne!(o.code, 0, "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "another move was faster: the registry of {REPO}#{REGISTRY} goes on in #30, not in #{NEXT}"
        )) && o.stderr.contains(&format!(
            "#{NEXT} is a left-over of this run and holds only its back pointer: remove its label `crew:registry` or close it"
        )),
        "{}",
        o.all()
    );
    assert!(
        !bodies(&fake, REGISTRY).contains(&format!("/crew registry-next #{NEXT}")),
        "the next-command of the slower run is deleted: {:?}",
        bodies(&fake, REGISTRY)
    );
    let v = status_json(&fake, d, NEAR);
    assert_eq!(v["registry"]["issues"], serde_json::json!([REGISTRY, 30]));
    // a later move (the issue 30 is past the warning count with these limits) makes a new
    // issue: the left-over with the label is no lost issue
    let o = ok(owner(&fake, d, "1,8,9", &["registry-move"]));
    assert!(
        o.stdout
            .contains(&format!("next registry issue #{}: created", NEXT + 1)),
        "{}",
        o.all()
    );
    let v = status_json(&fake, d, "1,8,9");
    assert_eq!(
        v["registry"]["issues"],
        serde_json::json!([REGISTRY, 30, NEXT + 1])
    );
}

/// Two hosts with different memories and one repair. The dev agent read the moved registry.
/// The coordinator first reads while the chain is cut, so it reads a comment of the old issue
/// after the old freeze. The repair of the root owner (`at=`) is right for the dev agent, and
/// the text for the coordinator does not ask the root owner to change it: the operator of that
/// host removes its memory key.
#[test]
fn a_host_that_read_while_the_chain_was_cut_is_told_to_drop_its_memory_after_the_repair() {
    let (fake, c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    let command = fake.comments_of(REGISTRY).last().unwrap().0;
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    // the chain is cut, and a comment lands in the old issue
    fake.delete_comment(command);
    let stale = fake.owner_comment_now(REGISTRY, "a comment while the chain is cut");
    // the coordinator has no memory yet: it reads the short chain and remembers it
    ok(run(&fake, &c.dir, NEAR, &["poll", "--quiet"]));
    assert_eq!(
        chain_memory(&c),
        serde_json::json!([{"issue": REGISTRY, "from": 0, "read_to": stale}])
    );
    let o = refused(
        run(&fake, &b.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
    assert!(
        o.stderr.contains(&format!(
            "post `/crew registry-next #{NEXT} at={command}` as a new comment in {REPO}#{REGISTRY}"
        )),
        "{}",
        o.all()
    );
    // the one repair, as the text of the dev agent says
    let repair = fake.owner_comment_now(
        REGISTRY,
        &format!("/crew registry-next #{NEXT} at={command}"),
    );
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
    // the coordinator read a comment after that freeze: it refuses, and its text does not ask
    // for another command
    let o = refused(
        run(&fake, &c.dir, NEAR, &["poll", "--quiet"]),
        "registry-chain-cut",
    );
    let state = state_file(&c);
    assert!(
        o.stderr.contains(&format!(
            "this host read comments of the registry issue {REPO}#{REGISTRY} up to the comment {stale}, and the log now freezes #{REGISTRY} at the comment {command} (the `/crew registry-next #{NEXT}` of the comment {repair})"
        )) && o.stderr.contains(&format!(
            "If the root owner set that freeze on purpose (the repair of a cut chain does: it restores the old freeze, and this host read #{REGISTRY} while the chain was cut): the operator of this host removes the key `registry_chain_seen` from the state file {}",
            state.display()
        )) && o.stderr.contains("Only if the freeze is wrong, the root owner corrects it"),
        "{}",
        o.all()
    );
    // the operator of that host removes the key: both hosts read the same chain
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("registry_chain_seen");
    std::fs::write(&state, v.to_string()).unwrap();
    ok(run(&fake, &c.dir, NEAR, &["poll", "--quiet"]));
    assert_eq!(chain_memory(&c)[0], chain_memory(&b)[0]);
    ok(run(&fake, &b.dir, NEAR, &["poll", "--quiet"]));
}

/// The chain gets shorter while `registry-move` runs (an earlier link is gone): that is no
/// faster move. The command of this run stays, and the refusal gives the repair.
#[test]
fn a_move_whose_chain_got_shorter_is_refused_with_the_repair_and_keeps_its_command() {
    let (fake, _c, _b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    ok(owner(&fake, d, NEAR, &["registry-move"]));
    let first = fake.comments_of(REGISTRY).last().unwrap().0;
    // somebody deletes the first next-command just before the next-command of the second move
    fake.delete_before_next_post(NEXT, first);
    let o = refused(
        owner(&fake, d, "1,8,9", &["registry-move"]),
        "registry-chain-cut",
    );
    let made = NEXT + 1;
    assert!(
        o.stderr.contains(&format!(
            "the chain does not reach #{NEXT} any more"
        )) && o.stderr.contains(&format!(
            "post `/crew registry-next #{NEXT} at={first}` as a new comment in {REPO}#{REGISTRY}"
        )) && !o.stderr.contains("another move was faster"),
        "{}",
        o.all()
    );
    assert_eq!(
        bodies(&fake, NEXT).last().unwrap(),
        &format!("/crew registry-next #{made}"),
        "the command of this run stays"
    );
    // the repair of the text makes the whole chain count, with the second move
    fake.owner_comment_now(REGISTRY, &format!("/crew registry-next #{NEXT} at={first}"));
    let v = status_json(&fake, d, NEAR);
    assert_eq!(
        v["registry"]["issues"],
        serde_json::json!([REGISTRY, NEXT, made])
    );
}

/// The registry moves while an owner command runs, and the second post fails: the error names
/// the first copy in the frozen issue, which does not count.
#[test]
fn an_owner_command_whose_second_post_fails_names_the_stale_first_copy() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    fake.before_next_post(
        REGISTRY,
        &[
            (30, &format!("/crew registry-from #{REGISTRY}")),
            (REGISTRY, "/crew registry-next #30"),
        ],
    );
    fake.fail_posts_in(30);
    let o = owner(&fake, d, NEAR, &["pause", "--agent", &b.name]);
    assert_ne!(o.code, 0, "{}", o.all());
    let pause = format!("/crew pause {}", b.name);
    let first = fake
        .comments_of(REGISTRY)
        .into_iter()
        .find(|c| c.2 == pause)
        .expect("the first copy")
        .0;
    assert!(
        o.stderr.contains(&format!(
            "the comment {first} in the frozen issue {REPO}#{REGISTRY} does not count, and the post in the current issue failed"
        )) && o.stderr.contains(&format!("Delete the comment {first} yourself")),
        "{}",
        o.all()
    );
}
