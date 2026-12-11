//! Step 7 of `agent add`: `start` as the agent, and the wait for the approval.

use super::capture::{Captured, STEP_LIMIT, exit_of, run_captured};
use super::next::waiting_lines;
use super::output::{Fail, PREFIX, Run};
use super::plan::{Plan, seam_bin};
use crate::base::BackendError;
use crate::clock::SystemClock;
use crate::exit::Exit;
use crate::ops::agent::exec_env_plan;
use crate::ops::agent::shim::sq;
use crate::ops::agent::wait::{Wait, note_interrupt, poll_until};
use std::path::PathBuf;
use std::process::Command;

/// The binary that runs `start` (and `join` with the seam): the seam, else this one.
fn self_bin(p: &Plan) -> Result<PathBuf, Fail> {
    match seam_bin(p) {
        Some(b) => Ok(PathBuf::from(b)),
        None => std::env::current_exe().map_err(|e| Fail {
            step: 7,
            name: "start",
            what: format!("cannot find the crewboard binary: {e}"),
            fix: "run crewboard by its full path".into(),
            code: 4,
        }),
    }
}

pub(super) enum Start {
    Done,
    NotApproved,
    Failed(Fail),
}

/// Is this the refusal of `start` for an agent that the owner has not approved yet? It also
/// covers the moment inside `approve`: the signed approval is posted, and the item State still
/// says `requested` until `approve` writes `approved` a second later.
pub(super) fn is_not_approved(output: &str) -> bool {
    output.contains("rule=agent-approval-pending")
        || (output.contains("rule=sender-not-approved")
            && (output.contains("has not approved it yet")
                || output.contains("item State is 'requested'")))
}

/// Run `start` once as the agent, in the work dir, with the environment that the runtime gets.
pub(super) fn start_once(p: &Plan) -> Result<Captured, Fail> {
    let bin = self_bin(p)?;
    let abs = &p.agent_dir;
    let mut c = Command::new(&bin);
    // a shell sets PWD to the path as typed; the child shows the same path as the caller
    c.arg("start")
        .current_dir(&p.work_dir)
        .env("PWD", &p.work_dir);
    for (k, v) in exec_env_plan(
        abs,
        abs.join("bin").is_dir(),
        abs.join("gh-empty-config").is_dir(),
        std::env::var_os("PATH").as_deref(),
    ) {
        match v {
            Some(v) => c.env(k, v),
            None => c.env_remove(k),
        };
    }
    Ok(run_captured(c, STEP_LIMIT))
}

/// What the output of `start` means: done, not approved yet, or a failed step 7.
pub(super) fn judge_start(p: &Plan, cap: &Captured) -> Start {
    if cap.code == 0 && !cap.timed_out {
        return Start::Done;
    }
    if is_not_approved(&cap.text) {
        return Start::NotApproved;
    }
    let fix = if is_transient_failure(cap.code, &cap.text) {
        TRANSIENT_FIX.to_string()
    } else {
        format!(
            "see which setup check fails: cd {} && crewboard agent exec --agent-dir {} -- crewboard doctor --setup",
            sq(&p.work_dir.display().to_string()),
            sq(&p.agent_dir.display().to_string())
        )
    };
    Start::Failed(Fail {
        step: 7,
        name: "start",
        what: format!("crewboard start exit {}", cap.code),
        fix,
        code: exit_of(cap.code),
    })
}

/// The fix of a `start` that GitHub or the network failed: no setup check is wrong.
const TRANSIENT_FIX: &str = "GitHub did not answer (a fault of GitHub or of the network, not of this setup). Nothing is lost: the steps before this one are done. Run the same command again in some minutes";

/// Did `start` end with exit 3 for a failure that may go away by itself
/// ([`BackendError::is_transient`]: a transport error, or HTTP 500, 502, 503 or 504)? The last
/// error that the output names decides, so a retry that worked before another failure does not
/// count. An exit 3 for another answer of GitHub (a 403, a 404) is not one.
fn is_transient_failure(code: i32, output: &str) -> bool {
    if code != i32::from(Exit::Network.code()) {
        return false;
    }
    output
        .lines()
        .rev()
        .find_map(backend_error_of)
        .is_some_and(|e| e.is_transient())
}

/// The backend error that a line of output names, by the texts of its `Display`: only the kind
/// and the status matter here.
fn backend_error_of(line: &str) -> Option<BackendError> {
    const HTTP: &str = "GitHub HTTP ";
    let http = line.rfind(HTTP).and_then(|at| {
        let digits: String = line[at + HTTP.len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        Some(BackendError::Http {
            status: digits.parse().ok()?,
            message: String::new(),
            accepted_permissions: None,
        })
    });
    http.or_else(|| {
        line.contains("network error: ")
            .then(|| BackendError::Network(String::new()))
    })
}

/// Step 7: `start` as the agent.
pub(super) fn step_start(p: &Plan, run: &mut Run) -> Start {
    match start_once(p) {
        Ok(cap) => {
            run.record("start", &cap.text);
            judge_start(p, &cap)
        }
        Err(f) => Start::Failed(f),
    }
}

/// Print what the owner must do, then poll `start` until the approval is there. `NotApproved`
/// means the time ran out.
pub(super) fn wait_for_approval(p: &Plan, run: &mut Run, initiative: &str, w: &Wait) -> Start {
    for l in waiting_lines(p, initiative, w) {
        println!("{l}");
    }
    note_interrupt();
    let end = poll_until(
        w,
        &SystemClock,
        |n| {
            let cap = match start_once(p) {
                Ok(c) => c,
                Err(f) => return Some(Start::Failed(f)),
            };
            let verdict = judge_start(p, &cap);
            // a refusal that repeats is kept once in the log; the answer that ends the wait is kept
            if n == 0 || !matches!(verdict, Start::NotApproved) {
                run.record("start", &cap.text);
            }
            (!matches!(verdict, Start::NotApproved)).then_some(verdict)
        },
        |minutes| {
            println!(
                "{PREFIX} still waiting for the approval of {} ({minutes} min)",
                p.name
            );
        },
    );
    end.unwrap_or_else(|| {
        println!(
            "{PREFIX} gave up after {} min: the approval did not come",
            w.max.as_secs() / 60
        );
        Start::NotApproved
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_that_github_failed_is_a_transient_failure() {
        // the output of the run that was seen: two retry lines, then the error
        let seen = "crewboard: transient GitHub failure, attempt 1 of 3: GitHub HTTP 504: HTML page \"Unicorn! &middot; GitHub\"; retrying in 2 s\n\
                    crewboard: transient GitHub failure, attempt 2 of 3: GitHub HTTP 504: HTML page \"Unicorn! &middot; GitHub\"; retrying in 4 s\n\
                    GitHub HTTP 504: HTML page \"Unicorn! &middot; GitHub\" (after 3 attempts)\n";
        assert!(is_transient_failure(3, seen));
        for status in [500, 502, 503, 504] {
            assert!(is_transient_failure(
                3,
                &format!("GitHub HTTP {status}: x\n")
            ));
        }
        assert!(is_transient_failure(
            3,
            "network error: connection reset (after 3 attempts)\n"
        ));
        assert!(TRANSIENT_FIX.contains("Run the same command again"));
        assert!(!TRANSIENT_FIX.contains("doctor"));
    }

    #[test]
    fn another_failed_start_keeps_the_fix_with_doctor() {
        // red proof: an exit 3 that does not end by itself, and a rate limit
        assert!(!is_transient_failure(3, "GitHub HTTP 404: Not Found\n"));
        assert!(!is_transient_failure(
            3,
            "GitHub HTTP 403: rate limited; retry after 2400 s (primary rate limit)\n"
        ));
        // the last error decides: a retry that worked, then a hard failure
        assert!(!is_transient_failure(
            3,
            "crewboard: transient GitHub failure, attempt 1 of 3: GitHub HTTP 502: x; retrying in 2 s\nGitHub HTTP 404: Not Found\n"
        ));
        // another exit code is never one, whatever the text says
        assert!(!is_transient_failure(4, "GitHub HTTP 504: x\n"));
        assert!(!is_transient_failure(
            2,
            "refused [rule=x]: GitHub HTTP 504\n"
        ));
        assert!(!is_transient_failure(3, "no error line\n"));
    }
}
