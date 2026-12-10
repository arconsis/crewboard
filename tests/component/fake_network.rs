//! Network-failure behaviour of the CLI against a fake GitHub.
//!
//! These tests run in plain `cargo test`. They need no token, no sandbox and no real
//! GitHub. `CREWBOARD_API_BASE` points the CLI at a loopback server (see `tests/support`).
//! No test waits for real: against a loopback fake the CLI cuts every wait of a retry or of a
//! rate limit to 50 ms (`sleep_cap` in `src/github/mod.rs`, a build with debug assertions
//! only). The line on stderr still names the wait of a real run, and the tests read it there.

use crate::support::{FakeGithub, Resp, closed_port_base};
use crewboard::config::{AgentConfig, BoardConfig, ConfigDir, load_or_create_key};
use crewboard::protocol::names::AgentName;
use std::path::Path;
use std::process::Command;

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A config dir with one joined agent. The key is a fresh test key.
fn agent_dir(root: &Path) {
    let cd = ConfigDir(root.to_path_buf());
    let board = BoardConfig {
        initiative: "fake".into(),
        project_owner: "fake-owner".into(),
        project_number: 1,
        repos: vec!["fake-owner/fake-repo".into()],
        owner_login: "fake-owner".into(),
        owner_id: None,
        registry_issue: 1,
        authority: "AUTHORITY.md".into(),
        crew_login: None,
        insecure_one_account: true,
        heartbeat_interval: None,
        required_tools: vec![],
        smoke_cmd: None,
        detect_tools: vec![],
        min_version: None,
        stale: None,
        late: None,
        former_repos: vec![],
        maintainer_list: Default::default(),
        registry_chain: Default::default(),
    };
    let agent = AgentConfig {
        name: "claude@fake".into(),
        runtime: "claude".into(),
        host: "fake".into(),
        item_id: "PVTI_fake".into(),
        board,
        tools: None,
        board_sha: None,
        loop_cfg: None,
        wake: None,
        insecure_one_account: false,
    };
    cd.save_agent(&agent).unwrap();
    let name = AgentName::parse("claude@fake").unwrap();
    load_or_create_key(&cd.key_path(&name)).unwrap();
}

fn poll(base: &str, token: &str) -> Out {
    let tmp = tempfile::tempdir().unwrap();
    agent_dir(tmp.path());
    let o = Command::new(env!("CARGO_BIN_EXE_crewboard"))
        .env_remove("CREWBOARD_WAKE")
        .arg("--config-dir")
        .arg(tmp.path())
        .arg("poll")
        .env("CREWBOARD_API_BASE", base)
        .env("GH_TOKEN", token)
        .env_remove("GITHUB_TOKEN")
        .output()
        .expect("run crewboard");
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).to_string(),
        stderr: String::from_utf8_lossy(&o.stderr).to_string(),
    }
}

fn assert_status_line(o: &Out) {
    assert!(
        o.stderr.contains("cursor=") && o.stderr.contains("polls="),
        "{}",
        o.stderr
    );
}

#[test]
fn a_refused_connection_is_exit_3_with_the_status_line_after_3_attempts() {
    let o = poll(&closed_port_base(), "ghp_faketoken");
    assert_eq!(o.code, 3, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert_status_line(&o);
    assert!(o.stderr.contains("after 3 attempts"), "{}", o.stderr);
}

#[test]
fn a_gateway_error_is_retried_twice_then_exit_3_never_exit_1() {
    let fake = FakeGithub::start(|_| Resp::json(502, r#"{"message":"Bad Gateway"}"#));
    let o = poll(&fake.base(), "ghp_faketoken");
    assert_eq!(o.code, 3, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert_status_line(&o);
    assert!(o.stderr.contains("after 3 attempts"), "{}", o.stderr);
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 3, "{reqs:?}");
    assert!(
        reqs.iter()
            .all(|r| r.method == "GET" && r.path == "/users/fake-owner"),
        "{reqs:?}"
    );
    assert!(
        reqs.iter()
            .all(|r| r.bearer.as_deref() == Some("ghp_faketoken"))
    );
}

#[test]
fn a_refused_token_is_exit_4_after_one_call_and_is_not_retried() {
    let fake = FakeGithub::start(|_| Resp::json(401, r#"{"message":"Bad credentials"}"#));
    let o = poll(&fake.base(), "ghp_notavalidtoken");
    assert_eq!(o.code, 4, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert_eq!(fake.requests().len(), 1, "{:?}", fake.requests());
}

#[test]
fn a_foreign_api_base_is_a_config_error_and_nothing_is_sent() {
    let fake = FakeGithub::start(|_| Resp::json(200, "{}"));
    let o = poll("https://evil.example", "ghp_faketoken");
    assert_eq!(o.code, 4, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert!(o.stderr.contains("CREWBOARD_API_BASE"), "{}", o.stderr);
    assert!(fake.requests().is_empty());
}

// ---- rate limits -------------------------------------------------------------------

/// A fake that answers the first `n` requests with `limited()` and every later one with a 401.
/// The 401 ends the command after one more call (exit 4, never repeated), so the request count
/// says exactly how often the CLI came back after a limit answer.
fn limited_then_401(n: usize, limited: impl Fn() -> Resp + Send + Sync + 'static) -> FakeGithub {
    let seen = std::sync::atomic::AtomicUsize::new(0);
    FakeGithub::start(move |_| {
        if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < n {
            limited()
        } else {
            Resp::json(401, r#"{"message":"Bad credentials"}"#)
        }
    })
}

fn with_headers(status: u16, body: &str, headers: &[(&str, &str)]) -> Resp {
    let mut r = Resp::json(status, body);
    r.headers = headers
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    r
}

/// The lines that the CLI prints for a rate limit wait.
fn wait_lines(o: &Out) -> Vec<&str> {
    o.stderr
        .lines()
        .filter(|l| l.starts_with("crewboard: GitHub ") && l.contains("waiting"))
        .collect()
}

const SECONDARY: &str = r#"{"message":"You have exceeded a secondary rate limit. Please wait a few minutes before you try again.","documentation_url":"https://docs.github.com/rest/overview/rate-limits-for-the-rest-api"}"#;

#[test]
fn a_429_with_retry_after_is_waited_out_with_one_line_for_each_wait() {
    let fake = limited_then_401(2, || {
        with_headers(
            429,
            r#"{"message":"Too Many Requests"}"#,
            &[("Retry-After", "2")],
        )
    });
    let o = poll(&fake.base(), "ghp_faketoken");
    // the request went out again after each wait, and then the 401 ended the command
    assert_eq!(fake.requests().len(), 3, "{:?}", fake.requests());
    assert_eq!(o.code, 4, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert_eq!(
        wait_lines(&o),
        [
            "crewboard: GitHub rate limit (HTTP 429): waiting 3 s, wait 1 of 3",
            "crewboard: GitHub rate limit (HTTP 429): waiting 3 s, wait 2 of 3",
        ],
        "{}",
        o.stderr
    );
}

#[test]
fn a_403_with_retry_after_that_stays_is_exit_3_after_three_waits() {
    let fake = FakeGithub::start(|_| {
        with_headers(403, r#"{"message":"Forbidden"}"#, &[("Retry-After", "5")])
    });
    let o = poll(&fake.base(), "ghp_faketoken");
    assert_eq!(o.code, 3, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert_status_line(&o);
    assert_eq!(
        fake.requests().len(),
        4,
        "1 try and 3 waits: {:?}",
        fake.requests()
    );
    let lines = wait_lines(&o);
    assert_eq!(lines.len(), 3, "{}", o.stderr);
    assert_eq!(
        lines[2],
        "crewboard: GitHub rate limit (HTTP 403): waiting 6 s, wait 3 of 3"
    );
    assert!(
        o.stderr.contains("rate limited; retry after 5 s"),
        "{}",
        o.stderr
    );
    // a limit answer is no transient failure: the call is not started again
    assert!(!o.stderr.contains("attempts"), "{}", o.stderr);
}

#[test]
fn a_403_with_no_requests_left_waits_until_the_reset_time() {
    let primary = |secs: i64| {
        let reset = (crewboard::clock::now_epoch() + secs).to_string();
        move || {
            with_headers(
                403,
                r#"{"message":"API rate limit exceeded for user ID 1."}"#,
                &[
                    ("x-ratelimit-remaining", "0"),
                    ("x-ratelimit-reset", &reset),
                ],
            )
        }
    };
    let fake = limited_then_401(1, primary(30));
    let o = poll(&fake.base(), "ghp_faketoken");
    assert_eq!(fake.requests().len(), 2, "{:?}", fake.requests());
    assert_eq!(o.code, 4, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    let lines = wait_lines(&o);
    assert_eq!(lines.len(), 1, "{}", o.stderr);
    let secs: i64 = lines[0]
        .strip_prefix("crewboard: GitHub primary rate limit (HTTP 403): waiting ")
        .and_then(|l| l.strip_suffix(" s, wait 1 of 3"))
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("{}", o.stderr));
    // 30 s to the reset and 1 s more; the seconds that the test itself took are allowed
    assert!((25..=31).contains(&secs), "{secs}");
    // the twin: a reset that is 10 minutes away is not waited for. One request, exit 3 at once.
    let fake = limited_then_401(9, primary(600));
    let o = poll(&fake.base(), "ghp_faketoken");
    assert_eq!(fake.requests().len(), 1, "{:?}", fake.requests());
    assert_eq!(o.code, 3, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert!(wait_lines(&o).is_empty(), "{}", o.stderr);
    assert!(
        o.stderr.contains("rate limited; retry after "),
        "{}",
        o.stderr
    );
    assert!(o.stderr.contains("(primary rate limit)"), "{}", o.stderr);
}

#[test]
fn a_secondary_limit_403_without_retry_after_waits_one_minute() {
    // no Retry-After, and requests are left: only the message names the limit
    let fake = limited_then_401(1, || {
        with_headers(403, SECONDARY, &[("x-ratelimit-remaining", "4321")])
    });
    let o = poll(&fake.base(), "ghp_faketoken");
    assert_eq!(fake.requests().len(), 2, "{:?}", fake.requests());
    assert_eq!(o.code, 4, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert_eq!(
        wait_lines(&o),
        ["crewboard: GitHub secondary rate limit (HTTP 403): waiting 61 s, wait 1 of 3"],
        "{}",
        o.stderr
    );
    // the twin: a 403 with another message is a plain error. One request, no wait.
    let fake = limited_then_401(9, || {
        with_headers(
            403,
            r#"{"message":"Resource not accessible by personal access token"}"#,
            &[("x-ratelimit-remaining", "4321")],
        )
    });
    let o = poll(&fake.base(), "ghp_faketoken");
    assert_eq!(fake.requests().len(), 1, "{:?}", fake.requests());
    assert_eq!(o.code, 3, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert!(wait_lines(&o).is_empty(), "{}", o.stderr);
    assert!(!o.stderr.contains("rate limited"), "{}", o.stderr);
}

// ---- HTTP 500 ----------------------------------------------------------------------

#[test]
fn a_500_on_a_read_is_tried_again_and_a_500_that_stays_is_exit_3_after_3_attempts() {
    // GitHub answers 500 for faults that end by themselves: two 500, then the call goes on
    let fake = limited_then_401(2, || Resp::json(500, r#"{"message":"Server Error"}"#));
    let o = poll(&fake.base(), "ghp_faketoken");
    assert_eq!(fake.requests().len(), 3, "{:?}", fake.requests());
    assert_eq!(o.code, 4, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert!(
        o.stderr
            .contains("transient GitHub failure, attempt 2 of 3"),
        "{}",
        o.stderr
    );
    // a 500 that stays
    let fake = FakeGithub::start(|_| Resp::json(500, r#"{"message":"Server Error"}"#));
    let o = poll(&fake.base(), "ghp_faketoken");
    assert_eq!(o.code, 3, "stdout: {}\nstderr: {}", o.stdout, o.stderr);
    assert_status_line(&o);
    assert!(o.stderr.contains("after 3 attempts"), "{}", o.stderr);
    assert_eq!(fake.requests().len(), 3, "{:?}", fake.requests());
}

/// A comment post is not idempotent. GitHub stores the comment and answers 500: the CLI looks
/// for its comment before it posts again, finds it, and posts nothing more.
#[test]
fn a_500_on_a_comment_post_that_was_stored_does_not_post_the_comment_twice() {
    let (fake, _c, b) = crate::support::cli::crew();
    let t = fake.ticket_issue("IT lost answer", "Goal: test.\n", &["crew:work"]);
    let say = |body: &str| {
        let t = t.to_string();
        fake.run(
            &b.dir,
            &["say", &t, "--to", "owner", "--kind", "info", "--body", body],
        )
    };
    let count = |body: &str| {
        fake.comments_of(t)
            .iter()
            .filter(|c| c.2.contains(body))
            .count()
    };
    fake.lose_answer_of_next_post();
    let o = say("stored-but-500");
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stderr
            .contains("transient failure posting a comment, attempt 1 of 3"),
        "{}",
        o.all()
    );
    assert_eq!(count("stored-but-500"), 1, "{:?}", fake.comments_of(t));
    // the twin: a 500 for a post that was NOT stored is posted again, one time
    fake.fail_once_500("POST", &format!("/issues/{t}/comments"), "");
    let o = say("not-stored");
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(count("not-stored"), 1, "{:?}", fake.comments_of(t));
}

/// An owner command has no unique text. A copy of it from last week is in the issue, and the
/// post of today gets a 500 and is not stored: the old copy is not taken for the new post, and
/// exactly one new comment is posted.
#[test]
fn a_500_on_an_owner_command_does_not_adopt_an_old_comment_with_the_same_text() {
    use crate::support::board::{INITIATIVE, OWNER, REGISTRY};
    let (fake, _c, b) = crate::support::cli::crew();
    let pause = format!("/crew pause {}", b.name);
    let week = 7 * 86_400;
    let now = crewboard::clock::now_epoch();
    let old = fake.comment_at(REGISTRY, OWNER, &pause, now - week, now - week);
    fake.comment_at(
        REGISTRY,
        OWNER,
        &format!("/crew resume {}", b.name),
        now - week + 60,
        now - week + 60,
    );
    let copies = || {
        fake.comments_of(REGISTRY)
            .into_iter()
            .filter(|c| c.2 == pause)
            .map(|c| c.0)
            .collect::<Vec<u64>>()
    };
    assert_eq!(copies(), [old]);
    fake.fail_once_500("POST", &format!("/issues/{REGISTRY}/comments"), &pause);
    let dir = fake.owner_dir();
    let o = fake.run(
        dir.path(),
        &["pause", "--agent", &b.name, "--initiative", INITIATIVE],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stderr
            .contains("transient failure posting a comment, attempt 1 of 3"),
        "{}",
        o.all()
    );
    let after = copies();
    assert_eq!(
        after.len(),
        2,
        "the old copy and one new comment: {after:?}"
    );
    assert_eq!(after[0], old);
    // the command names the new comment, not the old one
    assert!(!o.stdout.contains(&format!("comment {old}")), "{}", o.all());
}

/// The twin of the time bound: a copy that GitHub stored for THIS post (its answer was a 500)
/// is adopted, also for an owner command. One comment, not two.
#[test]
fn a_500_on_an_owner_command_that_was_stored_adopts_the_comment_of_this_post() {
    use crate::support::board::{INITIATIVE, REGISTRY};
    let (fake, _c, b) = crate::support::cli::crew();
    let pause = format!("/crew pause {}", b.name);
    fake.lose_answer_of_next_post();
    let dir = fake.owner_dir();
    let o = fake.run(
        dir.path(),
        &["pause", "--agent", &b.name, "--initiative", INITIATIVE],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    let n = fake
        .comments_of(REGISTRY)
        .iter()
        .filter(|c| c.2 == pause)
        .count();
    assert_eq!(n, 1, "{:?}", fake.comments_of(REGISTRY));
}

// ---- monitor -----------------------------------------------------------------------

/// `monitor` around a `watch` that always returns 3 (the seam `--crewboard`, a stub): five
/// retries with one stderr line each, then the one line on stdout and exit 3. The API base of
/// a fake cuts the waits (60 s to 900 s in a real run) to 50 ms.
#[cfg(unix)]
#[test]
fn monitor_retries_an_exit_3_five_times_before_it_prints_its_line() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let runs = tmp.path().join("runs");
    let stub = tmp.path().join("stub");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\necho run >>'{}'\necho 'HTTP 502 from api.github.com' >&2\nexit 3\n",
            runs.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_crewboard"))
        .env_remove("CREWBOARD_WAKE")
        .arg("--config-dir")
        .arg(tmp.path())
        .args(["monitor", "--pause", "0", "--crewboard"])
        .arg(&stub)
        .env("CREWBOARD_API_BASE", closed_port_base())
        .output()
        .expect("run crewboard");
    let (stdout, stderr) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    assert_eq!(o.status.code(), Some(3), "{stdout}\n{stderr}");
    assert_eq!(
        stdout,
        "crewboard-watch: exit 3: HTTP 502 from api.github.com\n"
    );
    assert_eq!(std::fs::read_to_string(&runs).unwrap().lines().count(), 6);
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|l| l.starts_with("crewboard monitor: "))
        .collect();
    assert_eq!(lines.len(), 5, "{stderr}");
    assert!(lines[0].ends_with("retry 1 of 5 in 60 s"), "{stderr}");
    assert!(lines[4].ends_with("retry 5 of 5 in 900 s"), "{stderr}");
}
