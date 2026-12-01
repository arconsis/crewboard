//! The origin link of a ticket (spec/tickets#origin-links), against the fake GitHub:
//! `ticket new --found-during <n>` and `--repairs <n>` write one body line, the first
//! assignment signs it as one `origin:` line, every later assignment copies the signed line,
//! and `retro` counts the signed lines in the section "Outcome" without a read of its own.

use crate::support::board::{Agent, FakeBoard, INITIATIVE, Out, REPO};
use crate::support::cli::{GATE, crew, no_unhandled, run_ok, run_refused, writes};
use crewboard::rules::Role;
use serde_json::Value;

const INVALID: &str = "ticket-origin-invalid";

/// AUTHORITY.md that lets the coordinator merge.
const MERGE_AUTHORITY: &str = "---\ninitiative: fake\nowner: fake-owner\ncoordinator_may_create_tickets: true\ncoordinator_may_split_tickets: true\ncoordinator_may_merge: true\ndev_may_open_prs: true\ndev_branch_prefix: crew/\nprotected: [main]\nneeds_owner: [release, ci-config, credentials, delete, new-scope, new-repo]\n---\n\nTest authority: the coordinator may merge.\n";

/// A `CI: none` body with the extra lines `more`.
fn body(more: &str) -> String {
    format!("Goal: origin test ticket.\n\n{GATE}CI: none\n{more}")
}

/// A ticket issue that a person wrote, not yet on the board.
fn issue(fake: &FakeBoard, title: &str, more: &str) -> u64 {
    fake.ticket_issue(title, &body(more), &["crew:work"])
}

/// The body of the latest assignment message of the ticket.
fn assignment(fake: &FakeBoard, issue: u64) -> String {
    fake.comments_of(issue)
        .into_iter()
        .map(|(_, _, b)| b)
        .rfind(|b| b.contains("Assigned to you"))
        .unwrap_or_else(|| panic!("no assignment message on #{issue}"))
}

/// The `origin:` lines of a message.
fn origin_lines(msg: &str) -> Vec<String> {
    msg.lines()
        .filter_map(|l| l.strip_prefix("origin: "))
        .map(str::to_string)
        .collect()
}

/// The number of the ticket that a `ticket new` answer names.
fn created(o: &Out) -> u64 {
    o.stdout
        .split(&format!("{REPO}#"))
        .nth(1)
        .and_then(|r| r.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("{}", o.stdout))
}

/// `ticket new` with a body file of `text` and the further arguments `args`.
fn ticket_new(fake: &FakeBoard, c: &Agent, text: &str, args: &[&str]) -> Out {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("t.md");
    std::fs::write(&file, text).unwrap();
    let mut argv = vec![
        "ticket",
        "new",
        "--title",
        "IT origin",
        "--body-file",
        file.to_str().unwrap(),
    ];
    argv.extend_from_slice(args);
    fake.run(&c.dir, &argv)
}

#[test]
fn ticket_new_writes_the_origin_line_and_the_first_assignment_signs_it() {
    let (fake, c, b) = crew();
    let from = issue(&fake, "IT origin source", "");
    let n = from.to_string();
    let o = ticket_new(
        &fake,
        &c,
        &body(""),
        &["--repairs", &n, "--assign", &b.name],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    let t = created(&o);
    // the body has one line, with the short form for the same repo
    let (_, text) = fake.issue_text(t).unwrap();
    assert!(text.ends_with(&format!("\n\nRepairs: #{from}\n")), "{text}");
    // the assignment signs it with the repo, after the guard lines and before the order
    let msg = assignment(&fake, t);
    assert_eq!(
        origin_lines(&msg),
        [format!("repairs {REPO}#{from}")],
        "{msg}"
    );
    let at = |l: &str| msg.find(l).unwrap_or_else(|| panic!("no {l} in {msg}"));
    assert!(at("\nci: ") < at("\norigin: ") && at("\norigin: ") < at("\norder: "));
    // the answer names it twice: at the creation and at the signature
    assert!(
        o.stdout.contains(&format!(
            "origin: repairs {REPO}#{from} (the first assignment signs it)\n"
        )),
        "{}",
        o.stdout
    );
    assert!(
        o.stdout.contains(&format!(
            "signed from the body: origin repairs {REPO}#{from}\n"
        )),
        "{}",
        o.stdout
    );

    // `--found-during` with the full form, parked: the body line keeps the repo
    let o = ticket_new(
        &fake,
        &c,
        &body(""),
        &["--found-during", &format!("{REPO}#{from}")],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    let t2 = created(&o);
    let (_, text) = fake.issue_text(t2).unwrap();
    assert!(
        text.ends_with(&format!("\n\nFound during: {REPO}#{from}\n")),
        "{text}"
    );
    run_ok(&fake, &c, &["assign", &t2.to_string(), "--to", &b.name]);
    assert_eq!(
        origin_lines(&assignment(&fake, t2)),
        [format!("found-during {REPO}#{from}")]
    );

    // control: a ticket without an origin has no origin line
    let plain = issue(&fake, "IT origin plain", "");
    let o = run_ok(&fake, &c, &["assign", &plain.to_string(), "--to", &b.name]);
    assert!(origin_lines(&assignment(&fake, plain)).is_empty());
    assert!(!o.stdout.contains("origin"), "{}", o.stdout);
    no_unhandled(&fake);
}

#[test]
fn a_bad_origin_refuses_ticket_new_and_nothing_is_written() {
    let (fake, c, _b) = crew();
    let from = issue(&fake, "IT origin source", "");
    let not_work = fake.ticket_issue("IT plain issue", &body(""), &[]);
    let before = writes(&fake);
    for (flag, value, says) in [
        ("--repairs", "soon".to_string(), "is not a ticket number"),
        ("--repairs", "#0".to_string(), "is not a ticket number"),
        ("--found-during", "".to_string(), "is empty"),
        ("--repairs", "999".to_string(), "does not exist"),
        (
            "--repairs",
            "other/repo#1".to_string(),
            "not a repo of initiative",
        ),
        ("--found-during", not_work.to_string(), "is no ticket"),
    ] {
        let o = ticket_new(&fake, &c, &body(""), &[flag, &value]);
        assert_eq!(o.code, 2, "{flag} {value:?}: {}", o.all());
        assert!(
            o.stderr.contains(INVALID) && o.stderr.contains(says),
            "{flag} {value:?}: {}",
            o.all()
        );
    }
    // the body file has its own origin line: another flag value is refused, the same is not
    let own = body(&format!("Repairs: #{from}\n"));
    let o = ticket_new(&fake, &c, &own, &["--found-during", &from.to_string()]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains(INVALID), "{}", o.all());
    // two origin lines in the body file
    let two = body(&format!("Repairs: #{from}\nFound during: #{from}\n"));
    let o = ticket_new(&fake, &c, &two, &[]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("two origins"), "{}", o.all());
    // both flags at once: a usage error
    let n = from.to_string();
    let o = ticket_new(
        &fake,
        &c,
        &body(""),
        &["--repairs", &n, "--found-during", &n],
    );
    assert_ne!(o.code, 0, "{}", o.all());
    assert_eq!(writes(&fake), before, "a refusal wrote something");

    // control: the same body line and flag value pass
    let o = ticket_new(&fake, &c, &own, &["--repairs", &format!("#{from}")]);
    assert_eq!(o.code, 0, "{}", o.all());
    let (_, text) = fake.issue_text(created(&o)).unwrap();
    assert_eq!(text.matches("Repairs:").count(), 1, "{text}");
    no_unhandled(&fake);
}

#[test]
fn assign_and_adopt_refuse_a_ticket_that_names_itself_or_a_bad_origin() {
    let (fake, c, b) = crew();
    // the number of the next issue is known: the body names the issue itself
    let next = issue(&fake, "IT origin placeholder", "") + 1;
    let own = issue(&fake, "IT origin self", &format!("Repairs: #{next}\n"));
    assert_eq!(own, next);
    let before = writes(&fake);
    let o = run_refused(
        &fake,
        &c,
        &["assign", &own.to_string(), "--to", &b.name],
        INVALID,
    );
    assert!(o.stderr.contains("names itself"), "{}", o.stderr);
    run_refused(&fake, &c, &["ticket", "adopt", &own.to_string()], INVALID);
    // two different ticket origins, and an origin in a repo outside the initiative
    for line in [
        format!("Repairs: #{}\nRepairs: #{}\n", next - 1, next + 50),
        "Repairs: other/repo#3\n".to_string(),
    ] {
        let bad = issue(&fake, "IT origin bad", &line);
        run_refused(
            &fake,
            &c,
            &["assign", &bad.to_string(), "--to", &b.name],
            INVALID,
        );
    }
    assert_eq!(writes(&fake), before, "a refusal wrote something");
    assert!(fake.item_of_issue(own).is_none());

    // control: the same issue with another origin is assigned and signed
    fake.set_issue_body(own, &body(&format!("Repairs: #{}\n", next - 1)));
    run_ok(&fake, &c, &["assign", &own.to_string(), "--to", &b.name]);
    assert_eq!(
        origin_lines(&assignment(&fake, own)),
        [format!("repairs {REPO}#{}", next - 1)]
    );
    no_unhandled(&fake);
}

#[test]
fn every_later_assignment_copies_the_signed_origin_and_warns_about_a_body_edit() {
    let (fake, c, b) = crew();
    let d = fake.agent("claude@fake-d", Role::Dev);
    let from = issue(&fake, "IT origin source", "");
    let t = issue(&fake, "IT origin copy", &format!("Found during: #{from}\n"));
    let ts = t.to_string();
    let signed = [format!("found-during {REPO}#{from}")];
    run_ok(&fake, &c, &["assign", &ts, "--to", &b.name]);
    assert_eq!(origin_lines(&assignment(&fake, t)), signed);
    const WARNING: &str = "warning: the origin line in the body of";

    // the move of a queued ticket, with the body as it was: a copy, and no warning
    let o = run_ok(&fake, &c, &["assign", &ts, "--to", &d.name]);
    assert_eq!(origin_lines(&assignment(&fake, t)), signed);
    assert!(!o.stdout.contains(WARNING), "{}", o.stdout);

    // a holder of an agent token changes the line: `reassign --to` keeps the signed origin
    fake.set_issue_body(t, &body(&format!("Repairs: #{from}\n")));
    let o = run_ok(
        &fake,
        &c,
        &[
            "reassign",
            &ts,
            "--to",
            &b.name,
            "--reason",
            "late",
            "--why",
            "it: again",
        ],
    );
    assert_eq!(origin_lines(&assignment(&fake, t)), signed);
    assert!(
        o.stdout.contains(WARNING)
            && o.stdout.contains(&format!(
                "The signed origin stays: found-during {REPO}#{from}"
            )),
        "{}",
        o.stdout
    );
    no_unhandled(&fake);
}

#[test]
fn a_human_origin_line_that_is_no_ticket_reference_is_a_warning_and_signs_nothing() {
    let (fake, c, b) = crew();
    const WARN: &str = "warning: origin line not signed: 'Found during: the review of the API' is not a ticket reference\n";
    let t = issue(
        &fake,
        "IT origin prose",
        "Found during: the review of the API\n",
    );
    let o = run_ok(&fake, &c, &["ticket", "adopt", &t.to_string()]);
    assert!(o.stdout.contains(WARN), "{}", o.stdout);
    let o = run_ok(&fake, &c, &["assign", &t.to_string(), "--to", &b.name]);
    assert!(o.stdout.contains(WARN), "{}", o.stdout);
    assert!(origin_lines(&assignment(&fake, t)).is_empty());
    // `ticket new` stays strict for the same line in a body file
    let o = ticket_new(
        &fake,
        &c,
        &body("Found during: the review of the API\n"),
        &[],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains(INVALID), "{}", o.all());
    no_unhandled(&fake);
}

/// The GET requests for one issue (`.../issues/<n>`) since request `from`.
fn issue_reads(fake: &FakeBoard, from: usize) -> Vec<String> {
    fake.requests()[from..]
        .iter()
        .filter(|r| r.method == "GET")
        .map(|r| r.path.split('?').next().unwrap_or("").to_string())
        .filter(|p| {
            p.rsplit('/')
                .next()
                .is_some_and(|n| n.parse::<u64>().is_ok())
                && p.contains("/issues/")
        })
        .collect()
}

// ---- retro --------------------------------------------------------------------------------

/// Assign, take, PR, `done`, verify and merge: a merged ticket.
fn merged(fake: &FakeBoard, c: &Agent, b: &Agent, title: &str) -> u64 {
    let t = issue(fake, title, "");
    let ts = t.to_string();
    run_ok(fake, c, &["assign", &ts, "--to", &b.name]);
    run_ok(fake, b, &["take", &ts]);
    let pr = fake.pr_for(t, &b.name);
    let _ = fake.poll_json(b);
    run_ok(fake, b, &["done", &ts, "--pr", &pr.url, "--sha", &pr.head]);
    let o = run_ok(fake, c, &["verify", &ts]);
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
    run_ok(fake, c, &["merge", &ts]);
    t
}

/// A ticket with the origin line `line`, assigned to `to`.
fn assigned_with(fake: &FakeBoard, c: &Agent, to: &Agent, title: &str, line: &str) -> u64 {
    let t = issue(fake, title, line);
    run_ok(fake, c, &["assign", &t.to_string(), "--to", &to.name]);
    t
}

#[test]
fn retro_counts_the_signed_origin_lines_and_reads_nothing_more() {
    let (fake, c, b) = crew();
    let d = fake.agent("claude@fake-d", Role::Dev);
    fake.file("AUTHORITY.md", MERGE_AUTHORITY);
    // the known positives: a merged ticket, a ticket that is assigned only, and an issue that
    // no coordinator assigned (no ticket of the report)
    let m = merged(&fake, &c, &b, "IT origin merged");
    let open = assigned_with(&fake, &c, &d, "IT origin open", "");
    let outside = issue(&fake, "IT origin outside", "");
    let r_merged = assigned_with(
        &fake,
        &c,
        &d,
        "IT repairs merged",
        &format!("Repairs: #{m}\n"),
    );
    let r_open = assigned_with(
        &fake,
        &c,
        &d,
        "IT repairs open",
        &format!("Repairs: #{open}\n"),
    );
    let r_out = assigned_with(
        &fake,
        &c,
        &d,
        "IT repairs outside",
        &format!("Repairs: #{outside}\n"),
    );
    let found = assigned_with(&fake, &c, &d, "IT found", &format!("Found during: #{m}\n"));
    // a line that only the body has (added after the assignment) counts nowhere
    let late = assigned_with(&fake, &c, &d, "IT origin late", "");
    fake.set_issue_body(late, &body(&format!("Repairs: #{m}\n")));

    let from = fake.requests().len();
    let o = fake.run(&c.dir, &["retro", "--initiative", INITIATIVE]);
    assert_eq!(o.code, 0, "{}", o.all());
    // no read of an issue: the counts come from the comments that retro reads anyway
    assert!(
        issue_reads(&fake, from).is_empty(),
        "{:?}",
        issue_reads(&fake, from)
    );
    // control: the same filter finds the issue read of a `ticket new --repairs`
    let from = fake.requests().len();
    let o = ticket_new(&fake, &c, &body(""), &["--repairs", &m.to_string()]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        issue_reads(&fake, from)
            .iter()
            .any(|p| p.ends_with(&format!("/issues/{m}"))),
        "{:?}",
        issue_reads(&fake, from)
    );
    let o = fake.run(&c.dir, &["retro", "--initiative", INITIATIVE]);
    assert_eq!(o.code, 0, "{}", o.all());
    let text = &o.stdout;
    assert!(
        text.contains(
            "  tickets that repair another ticket: 3 of 7 (43%); 1 repair a merged ticket; 1 repair a ticket that is not in the report\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(&format!("    #{r_merged} repairs #{m} (merged) ")),
        "{text}"
    );
    assert!(
        text.contains(&format!("    #{r_open} repairs #{open} ")),
        "{text}"
    );
    assert!(
        text.contains("  tickets found during other work: 1 of 7 (14%)\n"),
        "{text}"
    );
    assert!(
        text.contains(&format!("    #{found} found during #{m} ")),
        "{text}"
    );
    assert!(!text.contains(&format!("#{late} repairs")), "{text}");

    let o = fake.run(&c.dir, &["retro", "--initiative", INITIATIVE, "--json"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let v: Value = serde_json::from_str(o.stdout.trim()).unwrap();
    let og = &v["report"]["outcome"]["origins"];
    assert_eq!(og["repairs"]["count"], 3, "{og}");
    assert_eq!(og["repairs"]["merged"], 1, "{og}");
    assert_eq!(og["repairs"]["unknown"], 1, "{og}");
    assert_eq!(og["found_during"]["count"], 1, "{og}");
    let by_issue = |list: &Value, n: u64| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|e| e["issue"] == n)
            .cloned()
            .unwrap_or_else(|| panic!("no #{n} in {list}"))
    };
    let e = by_issue(&og["repairs"]["events"], r_merged);
    assert_eq!(e["origin"], format!("{REPO}#{m}"));
    assert_eq!(e["merged"], true);
    assert_eq!(by_issue(&og["repairs"]["events"], r_open)["merged"], false);
    assert_eq!(
        by_issue(&og["repairs"]["events"], r_out)["merged"],
        Value::Null
    );
    let e = by_issue(&og["found_during"]["events"], found);
    assert_eq!(e["origin"], format!("{REPO}#{m}"));
    assert!(e.get("merged").is_none(), "{e}");
    no_unhandled(&fake);
}
