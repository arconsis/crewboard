//! The next-step texts of `agent add`, for the owner and the agent to copy.

use super::output::PREFIX;
use super::plan::{Plan, Target};
use crate::base::runtime::{FirstPrompt, Runtime};
use crate::ops::agent::shim::sq;
use crate::ops::agent::wait::Wait;

/// The commands that this run printed or will print, for the owner to copy. Quoted for a shell.
fn agent_add_again(p: &Plan) -> String {
    let mut s = String::from("crewboard agent add ");
    match &p.target {
        Target::Repo(r) => s.push_str(r),
        Target::File(f) => {
            s.push_str(&sq(&f.display().to_string()));
            s.push_str(&format!(" --repo {}", p.repo));
        }
    }
    if let (Target::Repo(_), Some(f)) = (&p.target, &p.board_file) {
        s.push_str(&format!(" --board-file {}", sq(&f.display().to_string())));
    }
    s.push_str(&format!(
        " --agent-dir {} --agent {} --runtime {} --work-dir {} --env-file {}",
        sq(&p.agent_dir.display().to_string()),
        p.name,
        p.runtime.name(),
        sq(&p.work_dir.display().to_string()),
        sq(&p.env_file.display().to_string()),
    ));
    if let Some(m) = &p.model {
        s.push_str(&format!(" --model {}", sq(m)));
    }
    if let Some(l) = &p.crew_login {
        s.push_str(&format!(" --crew-login {l}"));
    }
    if p.coordinator {
        s.push_str(" --role coordinator");
    }
    if let Some((w, _)) = &p.wake {
        s.push_str(&w.flags());
    }
    s
}

/// The line while the owner has not approved the agent.
pub(super) fn approve_line(p: &Plan, initiative: &str) -> String {
    let owner = if p.coordinator {
        format!(
            "crewboard approve {} --initiative {initiative} --role coordinator",
            p.name
        )
    } else {
        format!(
            "crewboard approve {} --initiative {initiative}; add --role coordinator for the coordinator",
            p.name
        )
    };
    format!(
        "next step: ask the owner to approve {} (owner: {owner}), then run: {}",
        p.name,
        agent_add_again(p)
    )
}

pub(in crate::ops::agent) fn scheduler_for(rt: Runtime) -> &'static str {
    if rt.has_own_scheduler() {
        "hermes"
    } else if cfg!(target_os = "macos") {
        "launchd"
    } else {
        "systemd"
    }
}

/// The first prompt of an interactive session of this agent, as one shell word. Claude Code and
/// Codex take it as the argument, the Copilot CLI after `-i`; Hermes runs from its cron job and
/// gets none (see [`Runtime::first_prompt`]).
pub(super) fn first_prompt(p: &Plan, initiative: &str) -> Option<String> {
    if p.runtime.first_prompt() == FirstPrompt::None {
        return None;
    }
    let role = if p.coordinator {
        format!("the coordinator of {initiative}")
    } else {
        format!("a dev agent of {initiative}")
    };
    // Monitor is a tool of Claude Code; Codex gets the same text, as before
    let watch = if p.runtime.watch_under_monitor() {
        "Then start the watch command that it prints under Monitor (persistent)."
    } else {
        "Then run the watch command that it prints."
    };
    Some(sq(&format!(
        "Use the crewboard skill. You are {}, {role}. Run `crewboard resume`. {watch}",
        p.name
    )))
}

/// The runtime command of the paste line: the executable and its first prompt.
fn runtime_words(p: &Plan, initiative: &str) -> String {
    runtime_command(p.runtime, first_prompt(p, initiative))
}

/// The executable and the first prompt (one shell word). The Copilot CLI starts an interactive
/// session with a prompt only after `-i`; a bare word would be a subcommand. Pure.
fn runtime_command(rt: Runtime, prompt: Option<String>) -> String {
    match (prompt, rt.first_prompt()) {
        (Some(prompt), FirstPrompt::AfterFlag(flag)) => format!("{} {flag} {prompt}", rt.name()),
        (Some(prompt), FirstPrompt::Argument) => format!("{} {prompt}", rt.name()),
        _ => rt.name().to_string(),
    }
}

/// The lines after a good `start`: an optional hint, then the line that introduces the command,
/// then the bare command to paste (no prefix, nothing after it). The command is the last line
/// of the output, so a reader finds it at the end.
pub(super) fn after_start_lines(p: &Plan, initiative: &str) -> [String; 3] {
    let dir = sq(&p.agent_dir.display().to_string());
    let wd = sq(&p.work_dir.display().to_string());
    let env = sq(&p.env_file.display().to_string());
    let exec = format!("cd {wd} && crewboard agent exec --agent-dir {dir} --");
    let command = format!("{exec} {}", runtime_words(p, initiative));
    let hint = if p.coordinator {
        let head = format!("{}-headless", p.agent_dir.display());
        format!(
            "optional: the headless tick of this coordinator: crewboard agent add --role headless-coordinator --from {dir} --agent-dir {} --env-file {env}",
            sq(&head),
        )
    } else {
        // the model of `agent add --model`: without it the wake runs the default model of the
        // runtime, and the board shows the model that `join` wrote
        let model = p
            .model
            .as_ref()
            .map(|m| format!(" --model {}", sq(m)))
            .unwrap_or_default();
        format!(
            "optional: an unattended agent: crewboard wake install --scheduler {} --runtime {} --agent-dir {dir} --initiative {initiative} --env-file {env} --work-dir {wd} --shim-dir {}{model}",
            scheduler_for(p.runtime),
            p.runtime.name(),
            sq(&p.agent_dir.join("bin").display().to_string()),
        )
    };
    [
        hint,
        "next step: start the runtime in the work dir:".to_string(),
        command,
    ]
}

/// The last line after the unit is installed. Pure.
pub(super) fn after_wake_line(p: &Plan, next: Option<&str>) -> String {
    match next {
        Some(cmd) => format!(
            "next step: {cmd} (it keeps the loop of {} running after logout)",
            p.name
        ),
        None => format!(
            "next step: none; the scheduler wakes {} when work exists (check: crewboard wake status --agent-dir {})",
            p.name,
            sq(&p.agent_dir.display().to_string())
        ),
    }
}

/// The lines for the owner and for the wait. Pure.
pub(super) fn waiting_lines(p: &Plan, initiative: &str, w: &Wait) -> Vec<String> {
    vec![
        format!(
            "{PREFIX} [7/7] start: waiting: the owner has not approved {} yet",
            p.name
        ),
        format!(
            "{PREFIX} owner: run this on the owner machine: {}",
            owner_approve_command(p, initiative)
        ),
        format!(
            "{PREFIX} checking every {} s, for up to {} min; Ctrl-C stops, the same command run again goes on",
            w.interval.as_secs(),
            w.max.as_secs() / 60
        ),
    ]
}

/// The command that the owner runs to approve this agent.
pub(super) fn owner_approve_command(p: &Plan, initiative: &str) -> String {
    let role = if p.coordinator {
        " --role coordinator"
    } else {
        ""
    };
    format!(
        "crewboard approve {} --initiative {initiative}{role}",
        p.name
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_paste_line_starts_each_runtime_with_its_first_prompt() {
        let p = || Some("'Use the skill.'".to_string());
        assert_eq!(
            runtime_command(Runtime::Claude, p()),
            "claude 'Use the skill.'"
        );
        assert_eq!(
            runtime_command(Runtime::Codex, p()),
            "codex 'Use the skill.'"
        );
        assert_eq!(
            runtime_command(Runtime::Copilot, p()),
            "copilot -i 'Use the skill.'"
        );
        assert_eq!(runtime_command(Runtime::Hermes, None), "hermes");
    }

    #[test]
    fn agent_add_without_runtime_keeps_the_old_pick_and_tries_copilot_last() {
        assert_eq!(
            super::super::plan::PATH_ORDER,
            [
                Runtime::Claude,
                Runtime::Codex,
                Runtime::Hermes,
                Runtime::Copilot
            ]
        );
    }
}
