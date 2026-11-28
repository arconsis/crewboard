//! Two hosts whose configs spell the repo in another case (spec/messages#repo-names).
//!
//! GitHub names repos case-insensitively. After `rename_repo` GitHub spells the repo
//! `Fake-Owner/Fake-Repo`; the coordinator's config takes that spelling, the dev's config keeps
//! `fake-owner/fake-repo`. Each host signs under the spelling of its own config. The joins and
//! approvals were signed under the lower-case spelling before.

use crate::support::authority::{AUTHORITY, NEEDS_OWNER_ALL, authority_with};
use crate::support::board::{Agent, FakeBoard, Pull, REPO};
use crate::support::cli::{GATE, crew, run_ok};
use crewboard::clock::{format_ts, now_epoch};

const MIXED: &str = "Fake-Owner/Fake-Repo";

/// A crew with a ticket and its open PR; then GitHub spells the repo [`MIXED`], and only the
/// coordinator's config follows.
fn two_spellings() -> (FakeBoard, Agent, Agent, u64, Pull) {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let t = fake.ticket_issue("IT case", &format!("Goal: x.\n\n{GATE}"), &["crew:work"]);
    let pr = fake.pr_for(t, &b.name);
    fake.workflow_run(9001, &pr.head, "push", "success");
    fake.rename_repo(MIXED);
    fake.retarget_agent(&c, MIXED);
    (fake, c, b, t, pr)
}

fn status(fake: &FakeBoard, who: &Agent) -> String {
    run_ok(fake, who, &["status"]).stdout
}

#[test]
fn the_messages_of_each_host_verify_on_the_other() {
    let (fake, c, b, t, pr) = two_spellings();
    let ts = t.to_string();
    // signed under `Fake-Owner/Fake-Repo#t`; the dev reads it under `fake-owner/fake-repo#t`
    run_ok(&fake, &c, &["assign", &ts, "--to", &b.name]);
    // `take` needs that signed assignment; signed under `fake-owner/fake-repo#t`
    run_ok(&fake, &b, &["take", &ts]);
    let _ = fake.poll_json(&b);
    run_ok(
        &fake,
        &b,
        &["done", &ts, "--pr", &pr.url, "--sha", &pr.head],
    );
    // the coordinator judges the `take` and the `done` of the dev
    let o = run_ok(&fake, &c, &["verify", &ts]);
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
    for who in [&c, &b] {
        let s = status(&fake, who);
        assert!(s.contains("agents (2):"), "{}: {s}", who.name);
        assert!(s.contains("security events: 0"), "{}: {s}", who.name);
        assert!(!s.contains("bad-signature"), "{}: {s}", who.name);
    }
}

#[test]
fn a_ticket_is_found_in_any_case_of_the_repo_name() {
    let (fake, c, b, t, _) = two_spellings();
    run_ok(&fake, &c, &["assign", &t.to_string(), "--to", &b.name]);
    // the dev's config says `fake-owner/fake-repo`; the argument spells it otherwise
    for arg in [format!("{MIXED}#{t}"), format!("FAKE-OWNER/fake-repo#{t}")] {
        let o = run_ok(&fake, &b, &["mine", &arg]);
        assert!(o.stdout.contains(&format!("#{t}")), "{arg}: {}", o.all());
    }
    // the coordinator's config says `Fake-Owner/Fake-Repo`
    let o = run_ok(&fake, &c, &["mine", &format!("{REPO}#{t}")]);
    assert!(o.stdout.contains(&format!("#{t}")), "{}", o.all());
}

/// The repo moves to `new-owner/new-repo`; AUTHORITY.md lists `former` as the old name.
fn moved_with_former(former: &str) -> (FakeBoard, Agent) {
    const NEW: &str = "new-owner/new-repo";
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    fake.rename_repo(NEW);
    fake.retarget_agent(&c, NEW);
    fake.retarget_agent(&b, NEW);
    let extra = format!(
        "former_repos:\n  - {{ name: {former}, until: {} }}\n",
        format_ts(now_epoch() + 3600)
    );
    fake.file_in(
        NEW,
        "AUTHORITY.md",
        &authority_with("fake-owner", NEEDS_OWNER_ALL, &extra),
    );
    (fake, b)
}

#[test]
fn a_former_name_matches_in_any_case_and_another_name_never() {
    // the messages were signed under `fake-owner/fake-repo`
    let (fake, b) = moved_with_former("FAKE-OWNER/Fake-Repo");
    let s = status(&fake, &b);
    assert!(s.contains("agents (2):"), "{s}");
    assert!(s.contains("security events: 0"), "{s}");
    // a former name of another repo: every earlier message is refused
    let (fake, b) = moved_with_former("fake-owner/fake-repo-2");
    let s = status(&fake, &b);
    assert!(s.contains("agents (0):"), "{s}");
    assert!(s.contains("bad-signature"), "{s}");
}
