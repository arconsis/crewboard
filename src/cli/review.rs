//! The commands that verify and end tickets, and report: `verify`, `merge`, `close`,
//! `report-status`, `retro` and `tick`.

use super::{Cli, Outcome, ReviewCmd, done, fail, global, refused};
use crate::base::ignore::best_effort_output;
use crate::error::CbError;
use crate::exit::Exit;
use crate::ops::{self, AgentCtx};

use super::check_log_root;

#[inline(never)]
pub(super) fn dispatch(cli: &Cli, c: &ReviewCmd) -> Outcome {
    match c {
        ReviewCmd::Verify {
            issue,
            body,
            fail: gate_failed,
            runs,
            local_run,
            run_check,
            must_fail_at,
            work_dir,
            sel,
        } => {
            let note = body.clone().unwrap_or_default();
            if let Some(t) = local_run
                && let Err(e) = ops::tickets::check_local_gate_text(t)
            {
                return fail(e);
            }
            // A failed Gate check is recorded with what the coordinator found.
            if let Err(r) = ops::tickets::check_verify_fail_note(*gate_failed, &note) {
                return fail(r.into());
            }
            if let Err(e) = ops::say::check_person_text(&note) {
                return fail(e);
            }
            if let Err(r) = ops::tickets::check_note_has_no_gate_line(&note) {
                return fail(r.into());
            }
            // `--run-check`: the tool runs the checks inside `verify`, in a new work tree
            let dir = work_dir
                .clone()
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| std::path::PathBuf::from("."));
            let log_root = if run_check.is_empty() {
                None
            } else {
                match check_log_root() {
                    Ok(r) => Some(r),
                    Err(e) => return fail(e),
                }
            };
            done(AgentCtx::load(&global(cli, sel, false)).and_then(|mut ac| {
                let run = log_root.as_deref().map(|log_root| ops::tickets::RunArgs {
                    names: run_check,
                    repo_dir: &dir,
                    log_root,
                    unattended: false,
                    must_fail_at: must_fail_at.as_deref(),
                });
                ops::tickets::verify(
                    &mut ac,
                    issue,
                    &note,
                    runs,
                    *gate_failed,
                    local_run.as_deref(),
                    run.as_ref(),
                )
            }))
        }
        ReviewCmd::Merge {
            issue,
            method,
            runs,
            sel,
        } => {
            if let Err(r) = ops::tickets::merge_method(method) {
                return refused(r);
            }
            done(
                AgentCtx::load(&global(cli, sel, false))
                    .and_then(|ac| ops::tickets::merge_ticket(&ac, issue, method, runs)),
            )
        }
        ReviewCmd::Close {
            issue,
            verified,
            why,
            sel,
        } => done(AgentCtx::load(&global(cli, sel, false)).and_then(|ac| {
            ops::tickets::close(
                &ac,
                issue,
                ops::tickets::CloseHow {
                    verified: *verified,
                    reason: why.as_deref(),
                },
            )
        })),
        ReviewCmd::ReportStatus {
            health,
            body,
            body_file,
            sel,
        } => {
            let t = match ops::say::prepare_body(body_file.as_deref(), body.as_deref()) {
                Ok(t) => t,
                Err(e) => return fail(e),
            };
            if ops::report_status::api_status(health).is_none() {
                return fail(CbError::usage(format!(
                    "'{health}' is not a status: use on-track, at-risk, off-track, inactive or complete"
                )));
            }
            done(
                AgentCtx::load(&global(cli, sel, false))
                    .and_then(|ac| ops::report_status::run(&ac, health, &t)),
            )
        }
        ReviewCmd::Retro {
            json,
            draft_rules,
            since,
            sel,
        } => {
            let format = match (*json, *draft_rules) {
                (_, true) => ops::retro::Format::DraftRules,
                (true, false) => ops::retro::Format::Json,
                (false, false) => ops::retro::Format::Text,
            };
            retro(ops::retro::run(
                &global(cli, sel, false),
                format,
                since.as_deref(),
            ))
        }
        // The output first, then the reported deleted notes are forgotten (`TickOut::settle`).
        ReviewCmd::Tick { work_dir, sel } => match AgentCtx::load(&global(cli, sel, false))
            .and_then(|mut ac| {
                // a checkout and a home for the logs: both, or the checks do not run
                let checks = match work_dir {
                    Some(d) => Some(ops::tickets::TickChecks {
                        repo_dir: d.clone(),
                        log_root: check_log_root()?,
                    }),
                    None => None,
                };
                // a `tick` by hand is no unit that starts a model: it knows no model wakes
                ops::tickets::tick(&mut ac, checks.as_ref(), None).map(|t| (ac, t))
            }) {
            Ok((ac, t)) => {
                print!("{}", t.text);
                best_effort_output(std::io::Write::flush(&mut std::io::stdout()));
                done(t.settle(&ac).map(|()| String::new()))
            }
            Err(e) => fail(e),
        },
    }
}

/// The output of `retro`: the report on stdout, a note on stderr. Exit 1 = no ticket in the
/// period, as `mine` exit 1 = nothing to do.
fn retro(r: crate::error::CbResult<ops::retro::Out>) -> Outcome {
    match r {
        Ok(out) => {
            print!("{}", out.text);
            if let Some(note) = &out.note {
                eprintln!("{note}");
            }
            Outcome {
                exit: if out.empty { Exit::NoEvents } else { Exit::Ok },
                code: None,
                message: None,
            }
        }
        Err(e) => fail(e),
    }
}
