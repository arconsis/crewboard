//! The maintainer group (spec/security-details#maintainers), against the fake GitHub of
//! `tests/support/board.rs`.
//!
//! The root owner `owner_login` adds a person with `/crew maintainer add <login> id=<user id>`
//! in the registry issue and ends the power with `/crew maintainer remove`. A comment of the
//! person counts when its author has the pinned user id and GitHub created it inside the stretch;
//! after the remove nothing of the person counts. The root owner alone changes the
//! group, gives the coordinator role and merges a trust-root change. Agents may not act as any
//! login that the root owner ever added. A board without maintainer comments behaves as before.

use crate::support::Req;
use crate::support::board::{Agent, FakeBoard, INITIATIVE, OWNER, Out, REGISTRY, REPO, THREAD};
use crate::support::cli::{GATE, crew, item_in, no_unhandled, run_ok, run_refused};
use crewboard::clock::now_epoch;
use crewboard::config::ConfigDir;
use crewboard::protocol::names::AgentName;
use crewboard::registry::fingerprint;
use crewboard::rules::Role;
use serde_json::Value;
use std::path::Path;

/// The maintainer of the tests and its user id.
const MAINT: &str = "maint-a";
const MID: u64 = 501;

/// The root owner adds `login` (user id `id`) with a registry comment created at `at`.
fn add_at(fake: &FakeBoard, login: &str, id: u64, at: i64) -> u64 {
    fake.set_user_id(login, id);
    fake.comment_at(
        REGISTRY,
        OWNER,
        &format!("/crew maintainer add {login} id={id}"),
        at,
        at,
    )
}

/// The root owner removes `login` (user id `id`) with a registry comment created at `at`.
fn remove_at(fake: &FakeBoard, login: &str, id: u64, at: i64) -> u64 {
    fake.comment_at(
        REGISTRY,
        OWNER,
        &format!("/crew maintainer remove {login} id={id}"),
        at,
        at,
    )
}

/// The board file of a crew where each agent uses its own account.
fn own_toml() -> String {
    FakeBoard::board_toml().replace("insecure_one_account = true\n", "")
}

/// A fake board of a crew with own accounts, and a config dir of a person with its board file.
fn own_board() -> (FakeBoard, tempfile::TempDir) {
    let fake = FakeBoard::new();
    fake.set_file(REPO, ".crewboard.toml", &own_toml());
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        ConfigDir(tmp.path().to_path_buf()).board_config_path(INITIATIVE),
        own_toml(),
    )
    .unwrap();
    (fake, tmp)
}

/// The agent's own copy of the board is a crew board too (not the one-person trial).
fn on_crew_board(a: &Agent) {
    let c = ConfigDir(a.dir.clone());
    let mut cfg = c.load_agent(INITIATIVE).unwrap();
    cfg.board.insecure_one_account = false;
    c.save_agent(&cfg).unwrap();
}

/// A command of a person (`args` after the initiative option) with the token of `login`.
fn as_person(fake: &FakeBoard, dir: &Path, login: &str, args: &[&str]) -> Out {
    fake.set_viewer(login);
    let mut v: Vec<&str> = args.to_vec();
    v.extend(["--initiative", INITIATIVE]);
    let o = fake.run(dir, &v);
    fake.set_viewer(OWNER);
    o
}

/// The `/crew approve` line of `a` for the account `login`, as `approve` writes it.
fn approve_line(a: &Agent, role: Role, login: &str) -> String {
    crewboard::owner_cmd::approve_text(
        &AgentName::parse(&a.name).unwrap(),
        role,
        &fingerprint(a.key.public_key()),
        &a.item_id,
        login,
    )
}

/// `status` with the token of the root owner.
fn status(fake: &FakeBoard, dir: &Path) -> String {
    let s = as_person(fake, dir, OWNER, &["status"]);
    assert_eq!(s.code, 0, "{}", s.all());
    s.stdout
}

/// The line of agent `name` in a status text.
fn line_of(status: &str, name: &str) -> String {
    status
        .lines()
        .find(|l| l.trim_start().starts_with(name))
        .unwrap_or_else(|| panic!("no line of {name}: {status}"))
        .to_string()
}

fn event_ids(v: &Value) -> Vec<u64> {
    v["events"]
        .as_array()
        .unwrap_or_else(|| panic!("no events: {v}"))
        .iter()
        .filter_map(|e| e["comment_id"].as_u64())
        .collect()
}

/// The requests from index `from` on: method and path.
fn requests_from(fake: &FakeBoard, from: usize) -> Vec<String> {
    fake.requests()[from..]
        .iter()
        .map(|r: &Req| format!("{} {}", r.method, r.path))
        .collect()
}

#[test]
fn the_root_owner_adds_lists_and_removes_a_maintainer_and_nobody_else_can() {
    let (fake, dir) = own_board();
    let d = dir.path();
    fake.set_user_id(MAINT, MID);
    let b = fake.agent_as("hermes@fake-b", Role::Dev, "dev-b");
    // only the root owner changes the group
    let o = as_person(&fake, d, MAINT, &["maintainer", "add", "maint-x"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("maintainer-needs-root-owner"),
        "{}",
        o.all()
    );
    // the account of an agent cannot be a maintainer
    let o = as_person(&fake, d, OWNER, &["maintainer", "add", "dev-b"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("maintainer-login-refused")
            && o.stderr
                .contains(&format!("the account of the agent {}", b.name)),
        "{}",
        o.all()
    );
    // the add pins the user id: one read of the user, one comment
    let from = fake.requests().len();
    let o = as_person(&fake, d, OWNER, &["maintainer", "add", MAINT]);
    assert_eq!(o.code, 0, "{}", o.all());
    let reqs = requests_from(&fake, from);
    assert_eq!(
        reqs.iter()
            .filter(|r| r.starts_with(&format!("GET /users/{MAINT}")))
            .count(),
        1,
        "{reqs:?}"
    );
    assert_eq!(
        reqs.iter()
            .filter(|r| r.starts_with("POST /repos/fake-owner/fake-repo/issues/1/comments"))
            .count(),
        1,
        "{reqs:?}"
    );
    assert!(
        fake.comments_of(REGISTRY)
            .iter()
            .any(|(_, login, body)| login == OWNER
                && body == &format!("/crew maintainer add {MAINT} id={MID}")),
        "{:?}",
        fake.comments_of(REGISTRY)
    );
    let o = as_person(&fake, d, OWNER, &["maintainer", "add", MAINT]);
    assert!(o.stderr.contains("maintainer-login-refused"), "{}", o.all());
    let o = as_person(&fake, d, OWNER, &["maintainer", "list"]);
    assert!(
        o.stdout.contains(&format!("root owner: {OWNER}"))
            && o.stdout
                .contains(&format!("maintainer: {MAINT} (id {MID}, since ")),
        "{}",
        o.all()
    );
    let s = as_person(&fake, d, OWNER, &["status", "--json"]);
    let v: Value = serde_json::from_str(s.stdout.lines().last().unwrap()).unwrap();
    assert_eq!(v["maintainers"]["root"], OWNER, "{v}");
    assert_eq!(v["maintainers"]["active"][0]["login"], MAINT, "{v}");
    assert_eq!(v["maintainers"]["active"][0]["id"], MID, "{v}");
    assert!(status(&fake, d).contains(&format!("maintainers: {OWNER} (root owner), {MAINT}")));
    // remove: the remove comment with the pinned id, and until= in the add comment
    let (add_id, _, _) = fake
        .comments_of(REGISTRY)
        .into_iter()
        .find(|(_, _, body)| body.starts_with("/crew maintainer add"))
        .unwrap();
    let from = fake.requests().len();
    let o = as_person(&fake, d, OWNER, &["maintainer", "remove", MAINT]);
    assert_eq!(o.code, 0, "{}", o.all());
    let reqs = requests_from(&fake, from);
    for (want, n) in [
        ("POST /repos/fake-owner/fake-repo/issues/1/comments", 1),
        (
            &*format!("PATCH /repos/fake-owner/fake-repo/issues/comments/{add_id}"),
            1,
        ),
    ] {
        assert_eq!(
            reqs.iter().filter(|r| r.starts_with(want)).count(),
            n,
            "{want}: {reqs:?}"
        );
    }
    let regs = fake.comments_of(REGISTRY);
    let (remove_id, _, _) = regs
        .iter()
        .find(|(_, login, body)| {
            login == OWNER && body == &format!("/crew maintainer remove {MAINT} id={MID}")
        })
        .cloned()
        .unwrap();
    let add_body = fake.comment_body(add_id);
    assert!(
        add_body.starts_with(&format!("/crew maintainer add {MAINT} id={MID} until=20")),
        "{add_body}"
    );
    // a deleted remove comment gives no power back: the until= of the add still ends it
    fake.delete_comment(remove_id);
    let o = as_person(&fake, d, OWNER, &["maintainer", "remove", MAINT]);
    assert!(o.stderr.contains("maintainer-not-listed"), "{}", o.all());
    let o = as_person(&fake, d, OWNER, &["maintainer", "list"]);
    assert!(
        o.stdout.contains(&format!("removed: {MAINT}")),
        "{}",
        o.all()
    );
    let s = as_person(&fake, d, OWNER, &["status", "--json"]);
    let v: Value = serde_json::from_str(s.stdout.lines().last().unwrap()).unwrap();
    assert_eq!(v["maintainers"]["removed"][0]["login"], MAINT, "{v}");
    assert!(
        v["maintainers"]["active"].as_array().unwrap().is_empty(),
        "{v}"
    );
    no_unhandled(&fake);
}

/// A crew board, a joined agent `hermes@fake-z` (account dev-z) and the maintainer; `approve`
/// with the token of `login`. The outcome and the requests of the approve.
fn approve_run(login: &str) -> (Out, Vec<String>, String) {
    let (fake, dir) = own_board();
    add_at(&fake, MAINT, MID, now_epoch() - 1800);
    let z = fake.joined_as("hermes@fake-z", "dev-z");
    let from = fake.requests().len();
    let o = as_person(&fake, dir.path(), login, &["approve", &z.name]);
    let reqs = requests_from(&fake, from);
    let s = status(&fake, dir.path());
    no_unhandled(&fake);
    (o, reqs, line_of(&s, &z.name))
}

#[test]
fn a_maintainer_approves_a_dev_agent_with_the_same_requests_as_the_root_owner() {
    let (o, by_maint, line) = approve_run(MAINT);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(line.contains("trusted"), "{line}");
    let (r, by_root, _) = approve_run(OWNER);
    assert_eq!(r.code, 0, "{}", r.all());
    assert_eq!(by_maint, by_root);
    // control: a stranger is refused after the same registry read
    let (s, _, line) = approve_run("mallory");
    assert_eq!(s.code, 2, "{}", s.all());
    assert!(
        s.stderr.contains("owner-command-not-owner") && s.stderr.contains("mallory is not one now"),
        "{}",
        s.all()
    );
    assert!(line.contains("pending"), "{line}");
}

#[test]
fn a_maintainer_cannot_give_the_coordinator_role_and_the_root_owner_can() {
    let (fake, dir) = own_board();
    let d = dir.path();
    add_at(&fake, MAINT, MID, now_epoch() - 1800);
    let x = fake.joined_as("codex@fake-x", "dev-x");
    let o = as_person(
        &fake,
        d,
        MAINT,
        &["approve", &x.name, "--role", "coordinator"],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("coordinator-needs-root-owner")
            && o.stderr.contains(&format!(
                "only the root owner {OWNER} approves the coordinator role"
            )),
        "{}",
        o.all()
    );
    // a hand-written approval of the role by the maintainer is void
    let t = now_epoch();
    let id = fake.comment_at(
        REGISTRY,
        MAINT,
        &approve_line(&x, Role::Coordinator, "dev-x"),
        t,
        t,
    );
    let s = status(&fake, d);
    assert!(line_of(&s, &x.name).contains("pending"), "{s}");
    assert!(
        s.contains(&format!(
            "as coordinator (comment {id}) is void: only the root owner {OWNER} gives the coordinator role, not {MAINT}"
        )),
        "{s}"
    );
    // control: the root owner gives the role
    let o = as_person(
        &fake,
        d,
        OWNER,
        &["approve", &x.name, "--role", "coordinator"],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(line_of(&status(&fake, d), &x.name).contains("trusted"));
    no_unhandled(&fake);
}

/// A ticket of `b` in Review with an open question to the owner.
fn asked(fake: &FakeBoard, c: &Agent, b: &Agent) -> String {
    let body = format!("Goal: integration test ticket.\n\n{GATE}CI: none\n");
    let t = fake.ticket_issue("IT maintainer answer", &body, &["crew:work"]);
    let ts = t.to_string();
    item_in(&run_ok(fake, c, &["assign", &ts, "--to", &b.name]));
    run_ok(fake, b, &["take", &ts]);
    let pr = fake.pr_for(t, &b.name);
    let _ = fake.poll_json(b);
    run_ok(fake, b, &["done", &ts, "--pr", &pr.url, "--sha", &pr.head]);
    run_ok(fake, b, &["ask", &ts, "--body", "Release go?"]);
    ts
}

#[test]
fn a_maintainer_answers_a_question_to_the_owner_and_a_stranger_or_a_removed_one_does_not() {
    let (fake, c, b) = crew();
    let now = now_epoch();
    add_at(&fake, MAINT, MID, now - 1800);
    add_at(&fake, "maint-old", 502, now - 1800);
    remove_at(&fake, "maint-old", 502, now - 900);
    let ts = asked(&fake, &c, &b);
    let t: u64 = ts.parse().unwrap();
    for login in ["stranger", "maint-old"] {
        let now = now_epoch();
        fake.comment_at(t, login, "Go: release it.", now, now);
        run_refused(&fake, &c, &["verify", &ts], "verify-owner-question-open");
    }
    let now = now_epoch();
    fake.comment_at(t, MAINT, "Go: release it.", now, now);
    let o = run_ok(&fake, &c, &["verify", &ts]);
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
    no_unhandled(&fake);
}

#[test]
fn a_comment_before_the_add_or_of_another_user_id_does_not_count() {
    let (fake, _c, b) = crew();
    let now = now_epoch();
    let msg = |text: &str| format!("-> {}\n{text}", b.name);
    let planted = fake.comment_at(THREAD, MAINT, &msg("planted"), now - 300, now - 300);
    add_at(&fake, MAINT, MID, now - 200);
    let fresh = fake.comment_at(THREAD, MAINT, &msg("fresh"), now - 100, now - 100);
    let (v, code) = fake.poll_json(&b);
    assert_eq!(code, 0, "{v}");
    let ids = event_ids(&v);
    assert!(ids.contains(&fresh), "{v}");
    assert!(!ids.contains(&planted), "{v}");
    // the maintainer renamed the account: the same id under the new login counts
    fake.set_user_id("maint-renamed", MID);
    let renamed = fake.comment_at(
        THREAD,
        "maint-renamed",
        &msg("renamed"),
        now_epoch(),
        now_epoch(),
    );
    let (v, _) = fake.poll_json(&b);
    assert!(event_ids(&v).contains(&renamed), "{v}");
    // a new account took the old login: another id, its comments do not count
    fake.set_user_id(MAINT, 777);
    let later = fake.comment_at(THREAD, MAINT, &msg("taken"), now_epoch(), now_epoch());
    let (v, _) = fake.poll_json(&b);
    assert!(!event_ids(&v).contains(&later), "{v}");
    no_unhandled(&fake);
}

#[test]
fn a_remove_whose_edit_of_the_add_comment_fails_exits_4_and_the_stretch_is_closed() {
    let (fake, dir) = own_board();
    let d = dir.path();
    let add = add_at(&fake, MAINT, MID, now_epoch() - 300);
    fake.fail_comment_patch();
    let o = as_person(&fake, d, OWNER, &["maintainer", "remove", MAINT]);
    assert_eq!(o.code, 4, "{}", o.all());
    for want in [
        "the remove is posted, but the edit of the add comment",
        &*format!("Replace the body of the add comment {add}"),
        &*format!("/crew maintainer add {MAINT} id={MID} until=20"),
        "replace, do not append",
        "deletes or edits the remove comment",
    ] {
        assert!(o.stderr.contains(want), "{want}: {}", o.all());
    }
    // the add comment is unchanged, and the remove comment ends the stretch
    assert_eq!(
        fake.comment_body(add),
        format!("/crew maintainer add {MAINT} id={MID}")
    );
    let o = as_person(&fake, d, OWNER, &["maintainer", "list"]);
    assert!(
        o.stdout.contains(&format!("removed: {MAINT}")),
        "{}",
        o.all()
    );
    assert!(
        !o.stdout.contains(&format!("maintainer: {MAINT}")),
        "{}",
        o.all()
    );
    no_unhandled(&fake);
}

#[test]
fn an_edited_comment_of_a_renamed_maintainer_counts_when_the_person_edited_it() {
    let (fake, _c, b) = crew();
    let now = now_epoch();
    add_at(&fake, MAINT, MID, now - 300);
    fake.set_user_id("maint-renamed", MID);
    let id = fake.comment_at(
        THREAD,
        "maint-renamed",
        &format!("-> {}\nold", b.name),
        now,
        now,
    );
    fake.edit_comment_by(id, &format!("-> {}\nnew", b.name), "maint-renamed");
    fake.set_comment_updated(id, now + 1);
    let (v, code) = fake.poll_json(&b);
    assert_eq!(code, 0, "{v}");
    assert!(event_ids(&v).contains(&id), "{v}");
    no_unhandled(&fake);
}

#[test]
fn after_a_remove_neither_a_reject_nor_an_approval_counts() {
    let fake = FakeBoard::new();
    let dir = fake.owner_dir();
    let d = dir.path();
    let b = fake.agent("hermes@fake-b", Role::Dev);
    let z = fake.joined_as("hermes@fake-z", "dev-z");
    let now = now_epoch();
    add_at(&fake, MAINT, MID, now - 300);
    remove_at(&fake, MAINT, MID, now - 200);
    fake.comment_at(
        REGISTRY,
        MAINT,
        &approve_line(&z, Role::Dev, "dev-z"),
        now - 100,
        now - 100,
    );
    fake.comment_at(
        REGISTRY,
        MAINT,
        &format!("/crew reject {}", b.name),
        now - 100,
        now - 100,
    );
    let s = status(&fake, d);
    assert!(!line_of(&s, &b.name).contains("REJECTED"), "{s}");
    assert!(line_of(&s, &z.name).contains("pending"), "{s}");
    // control: the same reject of the root owner counts
    fake.owner_comment(REGISTRY, &format!("/crew reject {}", b.name));
    assert!(line_of(&status(&fake, d), &b.name).contains("REJECTED"));
    no_unhandled(&fake);
}

#[test]
fn a_comment_edited_after_the_remove_does_not_count() {
    let (fake, _c, b) = crew();
    let now = now_epoch();
    add_at(&fake, MAINT, MID, now - 300);
    add_at(&fake, "maint-b", 502, now - 300);
    let gone = fake.comment_at(
        THREAD,
        MAINT,
        &format!("-> {}\nold", b.name),
        now - 200,
        now - 200,
    );
    let kept = fake.comment_at(
        THREAD,
        "maint-b",
        &format!("-> {}\nold", b.name),
        now - 200,
        now - 200,
    );
    remove_at(&fake, MAINT, MID, now - 100);
    fake.edit_comment_by(gone, &format!("-> {}\nnew", b.name), MAINT);
    fake.set_comment_updated(gone, now - 50);
    // control: the edit of a maintainer whose stretch is open
    fake.edit_comment_by(kept, &format!("-> {}\nnew", b.name), "maint-b");
    fake.set_comment_updated(kept, now - 50);
    let (v, code) = fake.poll_json(&b);
    assert_eq!(code, 0, "{v}");
    let ids = event_ids(&v);
    assert!(ids.contains(&kept), "{v}");
    assert!(!ids.contains(&gone), "{v}");
    no_unhandled(&fake);
}

#[test]
fn approve_approves_again_when_the_registry_has_no_binding_approval_and_the_state_is_past_requested()
 {
    let fake = FakeBoard::new();
    let dir = fake.owner_dir();
    let b = fake.agent("hermes@fake-b", Role::Dev);
    // somebody else edited the owner's approval: it stopped binding, the item stays active
    let (id, _, body) = fake
        .comments_of(REGISTRY)
        .into_iter()
        .find(|(_, _, body)| body.starts_with(&format!("/crew approve {} ", b.name)))
        .unwrap();
    fake.edit_comment_by(id, &body, "crew-bot");
    assert!(line_of(&status(&fake, dir.path()), &b.name).contains("pending"));
    let o = as_person(&fake, dir.path(), OWNER, &["approve", &b.name]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("approved again, the State stays"),
        "{}",
        o.all()
    );
    assert_eq!(
        fake.item_field(&b.item_id, "State").as_deref(),
        Some("active")
    );
    assert!(line_of(&status(&fake, dir.path()), &b.name).contains("trusted"));
    no_unhandled(&fake);
}

#[test]
fn agents_may_not_act_as_any_login_ever_added() {
    let (fake, dir) = own_board();
    let now = now_epoch();
    add_at(&fake, MAINT, MID, now - 300);
    add_at(&fake, "maint-old", 502, now - 300);
    remove_at(&fake, "maint-old", 502, now - 200);
    let b = fake.agent_as("hermes@fake-b", Role::Dev, "dev-b");
    on_crew_board(&b);
    fake.set_viewer("dev-b");
    let (v, code) = fake.poll_json(&b);
    assert!(code == 0 || code == 1, "control: {v}");
    for (login, text) in [
        (MAINT, "a maintainer of the board"),
        ("maint-old", "a maintainer of the board"),
        (OWNER, "this token is the owner"),
        ("maint-renamed", "the user id 501 of a maintainer"),
    ] {
        if login == "maint-renamed" {
            fake.set_user_id(login, MID);
        }
        fake.set_viewer(login);
        let o = fake.run(&b.dir, &["poll", "--json"]);
        assert_eq!(o.code, 2, "{login}: {}", o.all());
        assert!(
            o.stderr.contains("agent-uses-owner-token") && o.stderr.contains(text),
            "{login}: {}",
            o.all()
        );
    }
    // a join of the maintainer's account is not approved
    let m = fake.joined_as("hermes@fake-m", MAINT);
    let o = as_person(&fake, dir.path(), OWNER, &["approve", &m.name]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("approve-owner-account")
            && o.stderr.contains("a maintainer of the board"),
        "{}",
        o.all()
    );
    no_unhandled(&fake);
}

#[test]
fn a_maintainer_pauses_resumes_sets_a_profile_moves_stops_by_force_and_audits() {
    let (fake, c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    add_at(&fake, MAINT, MID, now_epoch() - 600);
    let by_maint = |fake: &FakeBoard, text: &str| {
        fake.comments_of(REGISTRY)
            .iter()
            .any(|(_, login, body)| login == MAINT && body.starts_with(text))
    };
    let o = as_person(&fake, d, MAINT, &["pause", "--agent", &b.name]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(by_maint(&fake, &format!("/crew pause {}", b.name)));
    let _ = fake.poll_json(&b);
    assert_eq!(
        fake.item_field(&b.item_id, "State").as_deref(),
        Some("paused")
    );
    let o = as_person(&fake, d, MAINT, &["resume", "--agent", &b.name]);
    assert_eq!(o.code, 0, "{}", o.all());
    let _ = fake.poll_json(&b);
    assert_eq!(
        fake.item_field(&b.item_id, "State").as_deref(),
        Some("active")
    );
    let o = as_person(
        &fake,
        d,
        MAINT,
        &[
            "agent", "profile", "set", "--agent", &b.name, "--tag", "it-gpu",
        ],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(by_maint(
        &fake,
        &format!("/crew profile {} +it-gpu", b.name)
    ));
    // a move by hand on a ticket
    let body = format!("Goal: integration test ticket.\n\n{GATE}CI: none\n");
    let t = fake.ticket_issue("IT maintainer move", &body, &["crew:work"]);
    let ts = t.to_string();
    let item = item_in(&run_ok(&fake, &c, &["assign", &ts, "--to", &b.name]));
    let o = as_person(&fake, d, MAINT, &["move", &ts, "Backlog", "--why", "later"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(fake.item_field(&item, "Status").as_deref(), Some("Backlog"));
    // audit, and a stranger's audit
    let o = as_person(&fake, d, MAINT, &["audit"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let o = as_person(&fake, d, "mallory", &["audit"]);
    assert!(o.stderr.contains("owner-command-not-owner"), "{}", o.all());
    // a forced stop from the maintainer's own config dir
    let o = as_person(&fake, d, MAINT, &["stop", "--agent", &b.name, "--force"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(by_maint(&fake, &format!("/crew stop {}", b.name)));
    assert_eq!(
        fake.item_field(&b.item_id, "State").as_deref(),
        Some("left")
    );
    no_unhandled(&fake);
}

/// A ticket of `b` in Review whose PR a person merged and GitHub closed.
fn merged_ticket(
    fake: &FakeBoard,
    c: &Agent,
    b: &Agent,
    by: &str,
    rename: Option<(&str, &str)>,
) -> String {
    let body = format!("Goal: integration test ticket.\n\n{GATE}CI: none\n");
    let t = fake.ticket_issue("IT maintainer merge", &body, &["crew:work"]);
    let ts = t.to_string();
    item_in(&run_ok(fake, c, &["assign", &ts, "--to", &b.name]));
    run_ok(fake, b, &["take", &ts]);
    let pr = fake.pr_for(t, &b.name);
    let _ = fake.poll_json(b);
    run_ok(fake, b, &["done", &ts, "--pr", &pr.url, "--sha", &pr.head]);
    if let Some((new, old)) = rename {
        fake.pr_rename(pr.number, new, old);
    }
    fake.merge_pr_by(pr.number, by);
    fake.close_issue(t);
    ts
}

#[test]
fn close_counts_a_maintainer_merge_but_not_one_that_renames_a_trust_root_path() {
    let (fake, c, b) = crew();
    add_at(&fake, MAINT, MID, now_epoch() - 600);
    let ts = merged_ticket(&fake, &c, &b, MAINT, None);
    let o = run_ok(&fake, &c, &["close", &ts]);
    assert!(o.stdout.contains("closed: Status Done"), "{}", o.all());
    for (new, old) in [
        ("ci/build.yml", ".github/workflows/build.yml"),
        ("docs/AUTHORITY-old.md", "AUTHORITY.md"),
    ] {
        let ts = merged_ticket(&fake, &c, &b, MAINT, Some((new, old)));
        let o = run_refused(&fake, &c, &["close", &ts], "close-needs-reason");
        assert!(
            o.stderr.contains(old)
                && o.stderr.contains(&format!(
                    "only the root owner {OWNER} merges a PR that changes a trust-root path"
                )),
            "{old}: {}",
            o.all()
        );
        // control: the root owner's merge of the same change counts
        let ts = merged_ticket(&fake, &c, &b, OWNER, Some((new, old)));
        run_ok(&fake, &c, &["close", &ts]);
    }
    no_unhandled(&fake);
}

/// The outputs and requests of representative owner and agent paths: the owner's approve, a
/// stranger's approve, a message of the owner that `poll` delivers, a ticket that the owner
/// merged and the coordinator closes, `audit` and `status`. `seed` posts two registry comments of
/// the root owner first. Times, URLs of the fake and join keys are cut, as is the line of the
/// group.
fn owner_paths(seed: &[&str]) -> (Vec<String>, Vec<String>) {
    // The audit text depends on the order of the registry comments of the agents: a session
    // window starts at the first signed message of an agent. So the agents get fixed times,
    // not the clock at each helper call. The join of hermes@fake-b is before the approval of
    // codex@fake-c, and the join of hermes@fake-z is after both approvals, at any host speed.
    let fake = FakeBoard::new();
    let now = now_epoch();
    let c = fake.agent_at("codex@fake-c", Role::Coordinator, now);
    let b = fake.agent_at("hermes@fake-b", Role::Dev, now);
    let dir = fake.owner_dir();
    let d = dir.path();
    for (i, text) in seed.iter().enumerate() {
        fake.set_user_id("maint-q", 901);
        fake.comment_at(
            REGISTRY,
            OWNER,
            text,
            now - 1000 + i as i64,
            now - 1000 + i as i64,
        );
    }
    let z = fake.joined_as_at("hermes@fake-z", "dev-z", now + 10);
    let from = fake.requests().len();
    let fp = fingerprint(z.key.public_key());
    let ts_re =
        regex::Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ|\d+ s\b|\d+s ago|\d+ min").unwrap();
    // the keys of the agents are new in each run; audit quotes their first characters
    let key_re = regex::Regex::new(r"SHA256:[A-Za-z0-9+/]{2}\.\.\.").unwrap();
    let norm = |s: &str| {
        let s = s.replace(&fake.base(), "<base>").replace(&fp, "<fp>");
        let s = ts_re.replace_all(&s, "<t>").to_string();
        key_re.replace_all(&s, "SHA256:<k>...").to_string()
    };
    let mut out = Vec::new();
    for login in ["mallory", OWNER] {
        let o = as_person(&fake, d, login, &["approve", &z.name]);
        out.push(format!(
            "{login} approve: {}\n{}{}",
            o.code,
            norm(&o.stdout),
            norm(&o.stderr)
        ));
    }
    let m = fake.owner_comment_now(THREAD, &format!("-> {}\nhello", b.name));
    let (v, _) = fake.poll_json(&b);
    out.push(format!(
        "poll delivers the owner message: {}",
        event_ids(&v).contains(&m)
    ));
    let ts = merged_ticket(&fake, &c, &b, OWNER, None);
    let o = fake.run(&c.dir, &["close", &ts]);
    out.push(format!(
        "close: {}\n{}{}",
        o.code,
        norm(&o.stdout),
        norm(&o.stderr)
    ));
    let o = as_person(&fake, d, OWNER, &["audit"]);
    out.push(format!("audit: {}\n{}", o.code, norm(&o.stdout)));
    out.extend(
        status(&fake, d)
            .lines()
            .filter(|l| !l.starts_with("rate limit:") && !l.starts_with("maintainers:"))
            .map(norm),
    );
    let reqs = requests_from(&fake, from).iter().map(|r| norm(r)).collect();
    no_unhandled(&fake);
    (out, reqs)
}

#[test]
fn a_group_that_never_acts_changes_no_output_and_no_request_of_the_owner_paths() {
    // the board without maintainer comments: two plain comments of the root owner instead
    let (base, base_reqs) = owner_paths(&["a note", "another note"]);
    let all = base.join("\n");
    for want in [
        "mallory approve: 2",
        "only the board owner fake-owner may approve",
        "approval comment",
        "poll delivers the owner message: true",
        "close: 0",
        "closed: Status Done",
        "audit: 0",
    ] {
        assert!(all.contains(want), "{want}: {all}");
    }
    assert!(!all.contains("maintainer"), "{all}");
    // a person that the root owner added and removed, and that never acted
    let (group, group_reqs) = owner_paths(&[
        "/crew maintainer add maint-q id=901",
        "/crew maintainer remove maint-q id=901",
    ]);
    assert_eq!(group_reqs, base_reqs);
    // the stranger's refusal names the group, and audit quotes the two seed comments as owner
    // commands; every other line is the same
    let strip = |v: &[String]| {
        v.iter()
            .map(|l| {
                l.replace(
                    ". A maintainer that the root owner added in the registry issue may run it too; mallory is not one now (`crewboard maintainer list`)",
                    "",
                )
                .replace(
                    "owner command \"/crew maintainer add maint-q id=901\"",
                    "text \"a note\"",
                )
                .replace(
                    "owner command \"/crew maintainer remove maint-q id=901\"",
                    "text \"another note\"",
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(strip(&group), strip(&base));
    assert_ne!(group, base, "control: the refusal names the group");
}

#[test]
fn with_a_pinned_owner_id_a_maintainer_with_the_old_owner_login_cannot_merge_a_trust_root_path() {
    let (fake, c, b) = crew();
    add_at(&fake, MAINT, MID, now_epoch() - 600);
    // the copy of the coordinator pins the root owner (the fake owner has the user id 1)
    let cd = ConfigDir(c.dir.clone());
    let mut cfg = cd.load_agent(INITIATIVE).unwrap();
    cfg.board.owner_id = Some(1);
    cd.save_agent(&cfg).unwrap();
    // the maintainer took the old login of the renamed owner and merges a trust-root change
    let ts = merged_ticket_as(&fake, &c, &b, (OWNER, MID));
    let o = run_refused(&fake, &c, &["close", &ts], "close-needs-reason");
    assert!(
        o.stderr.contains("AUTHORITY.md")
            && o.stderr.contains(&format!(
                "was merged by the maintainer {OWNER}; only the root owner {OWNER} merges a PR that changes a trust-root path"
            )),
        "{}",
        o.all()
    );
    // control: the renamed root owner (the pinned id under a new login) merges the same change
    let ts = merged_ticket_as(&fake, &c, &b, ("owner-renamed", 1));
    run_ok(&fake, &c, &["close", &ts]);
    no_unhandled(&fake);
}

/// A ticket of `b` whose PR renames AUTHORITY.md (a trust-root path), merged by the account
/// `(login, id)`.
fn merged_ticket_as(fake: &FakeBoard, c: &Agent, b: &Agent, (login, id): (&str, u64)) -> String {
    let body = format!("Goal: integration test ticket.\n\n{GATE}CI: none\n");
    let t = fake.ticket_issue("IT maintainer merge", &body, &["crew:work"]);
    let ts = t.to_string();
    item_in(&run_ok(fake, c, &["assign", &ts, "--to", &b.name]));
    run_ok(fake, b, &["take", &ts]);
    let pr = fake.pr_for(t, &b.name);
    let _ = fake.poll_json(b);
    run_ok(fake, b, &["done", &ts, "--pr", &pr.url, "--sha", &pr.head]);
    fake.pr_rename(pr.number, "docs/AUTHORITY-old.md", "AUTHORITY.md");
    fake.merge_pr_as(pr.number, login, id);
    fake.close_issue(t);
    ts
}

#[test]
fn with_a_pinned_owner_id_no_account_with_that_id_becomes_a_maintainer() {
    let (fake, dir) = own_board();
    let d = dir.path();
    // the board file of the root owner pins its user id (the fake owner has the id 1)
    let path = ConfigDir(d.to_path_buf()).board_config_path(INITIATIVE);
    std::fs::write(&path, format!("{}owner_id = 1\n", own_toml())).unwrap();
    // another login of the root account (a second login name that GitHub resolves to id 1)
    fake.set_user_id("owner-alias", 1);
    let o = as_person(&fake, d, OWNER, &["maintainer", "add", "owner-alias"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("maintainer-login-refused")
            && o.stderr
                .contains("has the pinned user id 1 of the root owner"),
        "{}",
        o.all()
    );
    // control: an account with another id is added
    fake.set_user_id(MAINT, MID);
    let o = as_person(&fake, d, OWNER, &["maintainer", "add", MAINT]);
    assert_eq!(o.code, 0, "{}", o.all());
}
