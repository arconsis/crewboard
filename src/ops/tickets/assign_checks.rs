//! The checks before an assignment: can the agent take work, and does it meet the needs of the
//! ticket, and the signed assignment message. Shared by `assign`, `new`, `order` and `reassign`.

use super::{post, to_agent, write_work};
use crate::base::ids;
use crate::board::FieldValue;
use crate::ctx::{AgentCtx, World};
use crate::error::{CbError, CbResult};
use crate::protocol::acts::ci_line;
use crate::protocol::names::{AgentName, Kind, Re};
use crate::rules::Role;
use crate::rules::fields::{Field, WriteCtx};
use crate::rules::limits::check_text_field;
use crate::rules::origin::{BodyRead, Origin};
use crate::services::ticket_loader::{IssueInfo, Ticket};
use crate::ticket::{
    VMsg, declares_ci_none, gate_line_of, signed_assignment, signed_ci_none, signed_gate,
    signed_guard, signed_origin_value,
};

/// The pure part of [`check_assignable`]: role and State. `active` takes work at once, also
/// when it has a ticket In Progress: the new ticket waits in Ready with the Agent set, and the
/// agent takes it after its current ticket (the queue). The legacy State `working` of
/// an old board counts as `active`. A paused, draining or departed agent takes nothing new
/// (spec/board#lifecycle).
pub(crate) fn check_assignable_state(
    agent: &str,
    role: Option<Role>,
    state: &str,
) -> Result<(), CbError> {
    if role != Some(Role::Dev) {
        return Err(CbError::refused(
            ids::STATUS_AGENT_NOT_ACTIVE_DEV,
            format!("{agent} is not a dev agent"),
        ));
    }
    if state != "active" && state != "working" {
        // `working` is a legacy value (never written any more): it reads as `active`.
        return Err(CbError::refused(
            ids::STATUS_AGENT_NOT_ACTIVE_DEV,
            format!(
                "{agent} is in State '{state}', not active{}",
                if state == "paused" {
                    " (a paused agent finishes its current step and takes nothing new)"
                } else {
                    ""
                }
            ),
        ));
    }
    Ok(())
}

/// Check that `agent` can take work: approved and trusted, role dev, State `active` (or the
/// legacy `working`), and alive. A late or dead agent does not answer, and an agent whose
/// scheduled wakes fail does not either.
pub(super) fn check_assignable(ac: &AgentCtx, world: &World, agent: &str) -> CbResult<()> {
    let t = world.trust.get(agent).ok_or_else(|| {
        CbError::refused(
            ids::STATUS_AGENT_NOT_ACTIVE_DEV,
            format!("{agent} is not an approved agent"),
        )
    })?;
    if t.role != Role::Dev {
        return check_assignable_state(agent, Some(t.role), "");
    }
    let (_, _, live) =
        crate::ctx::agent_liveness(world, agent, crate::clock::now_epoch(), ac.ctx.hb_interval);
    let failing = crate::ctx::agent_wake_failing(world, agent);
    crate::late::liveness::check_alive(agent, &live, failing.as_ref())?;
    let state = world
        .items
        .get(&t.item_id)
        .and_then(|i| i.get(Field::State))
        .unwrap_or("?");
    check_assignable_state(agent, Some(t.role), state)
}

/// `--override-capabilities` and its reason (spec/profiles#requirements-and-matching).
#[derive(Debug, Clone, Copy, Default)]
pub struct CapOverride<'a> {
    pub flag: bool,
    pub reason: Option<&'a str>,
}

/// The requirements of the ticket (`Needs:` lines, `needs:` labels) against the profile of
/// the agent that gets it. Returns the lines for the signed assignment message and for the
/// user: empty if there was nothing to record.
pub(super) fn check_capabilities(
    world: &World,
    info: &IssueInfo,
    agent: &str,
    ov: CapOverride<'_>,
) -> CbResult<(String, String)> {
    let needs = crate::capabilities::needs_of_ticket(&info.body, &info.labels)?;
    let caps = world
        .trust
        .get(agent)
        .and_then(|t| world.items.get(&t.item_id))
        .map(|i| crate::ops::profile::caps_of(Some(i)))
        .unwrap_or_default();
    let done = crate::capabilities::check_assign(agent, &needs, &caps, ov.flag, ov.reason)?;
    Ok(match done {
        Some(o) => (
            format!(
                "capability-override: {}\noverride-reason: {}\n",
                o.missing.join(", "),
                o.reason
            ),
            format!(
                "capabilities: OVERRIDDEN, {agent} lacks {} (reason: {})\n",
                o.missing.join(", "),
                o.reason
            ),
        ),
        None if needs.is_empty() => (String::new(), String::new()),
        None => (
            String::new(),
            format!("capabilities: {agent} meets {}\n", needs.join(", ")),
        ),
    })
}

/// The `gate:`, `ci:`, `guard:` and `origin:` values of a new assignment message.
pub(super) struct SignedLines {
    /// `None`: no `gate:` line (the copy of an assignment that has none).
    pub gate: Option<String>,
    /// `None`: no `ci:` line (the copy of an assignment that has none).
    pub ci_none: Option<bool>,
    /// The globs of the `guard:` lines (spec/tickets#guarded-paths). Empty: no guard.
    pub guard: Vec<String>,
    /// The value of the `origin:` line (spec/tickets#origin-links), as it is signed: a copy
    /// keeps the signed text verbatim. `None`: no `origin:` line.
    pub origin: Option<String>,
    /// The lines for the answer of the command, each with its final newline: a warning for each
    /// signed value that differs from the body ([`copy_signed`]), or what the message signs from
    /// the body ([`first_from_body`]). Empty when a copy agrees with the body.
    pub notes: String,
}

/// The lines of a later assignment message of the ticket `key`: the copy of the signed `gate:`,
/// `ci:` and `guard:` lines of `msgs` ([`signed_gate`], [`signed_ci_none`], [`signed_guard`]). The issue body is not
/// signed: any holder of an agent token can edit it. So a ticket whose log has an assignment
/// ([`crate::ticket::has_assignment`]) keeps its signed lines on every later assignment message:
/// `reassign --to`, a move of a queued ticket, an `assign` after a `reassign`. A line that the
/// log does not have is not added from the body. `body` is read only for the warning: one line
/// for each signed value that differs from it. `current` maps a ticket to the current name of
/// its repo ([`current_of`]), so a body line under a former repo name is no edit. Pure.
pub(super) fn copy_signed(
    key: &str,
    msgs: &[VMsg],
    body: &str,
    current: &dyn Fn(&crate::base::TicketRef) -> crate::base::TicketRef,
) -> SignedLines {
    let gate = signed_gate(msgs);
    let ci_none = signed_ci_none(msgs);
    let mut notes = String::new();
    let gate_differs = gate
        .as_deref()
        .is_some_and(|g| gate_line_of(body).as_deref().map(str::trim) != Some(g.trim()));
    if let Some(g) = gate.as_deref().filter(|_| gate_differs) {
        notes.push_str(&format!(
            "warning: the Gate line in the body of {key} differs from the signed Gate: the body was edited after the assignment. The signed Gate stays: '{g}'\n"
        ));
    }
    if let Some(c) = ci_none.filter(|c| *c != declares_ci_none(body)) {
        notes.push_str(&format!(
            "warning: the CI line in the body of {key} differs from the signed line: the body was edited after the assignment. The signed line stays: '{}'\n",
            ci_line(c).trim_end()
        ));
    }
    // The guard is compared for a ticket with a signed assignment only. A body that lost a
    // Guard line, and a body that got one after the assignment, both differ: the signed guard
    // stays, and a guard that is only in the body protects nothing.
    let guard = signed_guard(msgs);
    if signed_assignment(msgs).is_some() && !same_globs(&guard, &crate::rules::guard::of_body(body))
    {
        notes.push_str(&format!(
            "warning: the Guard lines in the body of {key} differ from the signed guard: the body was edited after the assignment. The signed guard stays: {}\n",
            guard_text(&guard)
        ));
    }
    // The origin, the same way as the guard: the signed line stays as it is written. The value
    // is read only to compare it with the body.
    let origin = signed_origin_value(msgs);
    let read = origin
        .as_deref()
        .and_then(crate::rules::origin::parse_signed);
    let differs = match (&origin, &read) {
        // a signed value that this version cannot read: it is copied, and not compared
        (Some(_), None) => false,
        _ => read != body_origin_of_key(key, body, current),
    };
    if signed_assignment(msgs).is_some() && differs {
        notes.push_str(&format!(
            "warning: the origin line in the body of {key} differs from the signed origin: the body was edited after the assignment. The signed origin stays: {}\n",
            origin.as_deref().unwrap_or("none")
        ));
    }
    if gate.is_none() {
        notes.push_str(&format!(
            "note: {key} has no signed Gate in its log, so the new assignment message has no `gate:` line either: the headless coordinator leaves the ticket\n"
        ));
    }
    SignedLines {
        gate,
        ci_none,
        guard,
        origin,
        notes,
    }
}

/// The origin of the body of the ticket `key` (`o/r#n`), for the warning of a copy only, or
/// `None`: no line, or none that can be read.
fn body_origin_of_key(
    key: &str,
    body: &str,
    current: &dyn Fn(&crate::base::TicketRef) -> crate::base::TicketRef,
) -> Option<Origin> {
    let ticket = crate::base::TicketRef::parse(key)?;
    crate::rules::origin::of_ticket_body(body, &ticket, current)
        .ok()?
        .origin
}

/// The map of [`current_ticket`] for the config of `ac`.
pub(super) fn current_of(
    ac: &AgentCtx,
) -> impl Fn(&crate::base::TicketRef) -> crate::base::TicketRef + '_ {
    |t| current_ticket(&ac.ctx.cfg, ac.ctx.main_repo(), t)
}

/// The ticket `t` with its repo in the current name: a former name of the main repo
/// (`former_repos`) is the main repo, and a repo of the initiative gets the spelling of the
/// config.
pub(super) fn current_ticket(
    cfg: &crate::config::BoardConfig,
    main: &str,
    t: &crate::base::TicketRef,
) -> crate::base::TicketRef {
    let former = cfg
        .former_for(main)
        .iter()
        .any(|f| crate::base::same_repo(&f.name, &t.repo));
    let repo = if former {
        main
    } else {
        cfg.repo_named(&t.repo).unwrap_or(&t.repo)
    };
    crate::base::TicketRef::new(repo, t.issue)
}

/// The origin of the body of the existing ticket `ticket`, lenient (the first `assign` and
/// `ticket adopt`): a line whose value is no ticket reference is skipped with a warning. A
/// reference to the ticket itself, two different origins, and an origin outside the
/// initiative are refused. No request.
pub(super) fn body_origin(
    ac: &AgentCtx,
    body: &str,
    ticket: &crate::base::TicketRef,
) -> CbResult<crate::rules::origin::BodyRead> {
    let cfg = &ac.ctx.cfg;
    let main = ac.ctx.main_repo();
    let current = |t: &crate::base::TicketRef| current_ticket(cfg, main, t);
    let read = crate::rules::origin::of_ticket_body(body, ticket, &current)?;
    if let Some(o) = &read.origin {
        check_origin_inside(ac, o, &ticket.to_string())?;
    }
    Ok(read)
}

/// The origin `o` (its repo in the current name) of the ticket `of` is in a repo of the
/// initiative. No request.
pub(super) fn check_origin_inside(ac: &AgentCtx, o: &Origin, of: &str) -> CbResult<()> {
    let cfg = &ac.ctx.cfg;
    if cfg.repo_named(&o.ticket.repo).is_some() {
        return Ok(());
    }
    Err(CbError::refused(
        ids::TICKET_ORIGIN_INVALID,
        format!(
            "the origin {} of {of} is in {}, which is not a repo of initiative {}: an origin names a ticket of the initiative. Nothing was written",
            o.describe(),
            o.ticket.repo,
            cfg.initiative
        ),
    ))
}

/// Do two guards name the same globs? The order does not count.
fn same_globs(a: &[String], b: &[String]) -> bool {
    a.iter().all(|g| b.contains(g)) && b.iter().all(|g| a.contains(g))
}

/// A guard for a line of the answer: `'a, b'`, or `none`.
fn guard_text(guard: &[String]) -> String {
    if guard.is_empty() {
        "none".to_string()
    } else {
        format!("'{}'", guard.join(", "))
    }
}

/// The note of a `Gate` field that is not written: the Gate is too long for a text field.
pub(super) const GATE_FIELD_KEPT: &str = "Gate field kept (the Gate is too long for the field)";

/// The one rule for the value of the `Gate` field: the Gate as an assignment message signs it
/// (every Gate line, joined), when it fits a text field. `None`: it does not fit, and the field
/// stays as it is ([`GATE_FIELD_KEPT`]). Pure.
pub(super) fn gate_field_value(gate: &str) -> Option<&str> {
    check_text_field("Gate", gate).is_ok().then_some(gate)
}

/// Writes `gate` into the `Gate` field of the item when the field (`current`) has another
/// value, by the rule of [`gate_field_value`]. `source` names where the Gate comes from
/// (`signed Gate` or `body`). Returns the line for the answer; empty when the field agrees.
pub(super) fn sync_gate_field(
    ac: &AgentCtx,
    item_id: &crate::base::ItemId,
    current: Option<&str>,
    (gate, source): (&str, &str),
    who: &WriteCtx,
) -> CbResult<String> {
    let Some(value) = gate_field_value(gate) else {
        return Ok(format!("{GATE_FIELD_KEPT}\n"));
    };
    if current == Some(value) {
        return Ok(String::new());
    }
    write_work(ac, item_id, Field::Gate, FieldValue::Text(value), who)?;
    Ok(format!("Gate field set from the {source}\n"))
}

/// The lines of the first assignment message of the ticket `key`, from the body: `gate:` holds
/// every `Gate:` line of the body (`gate_field` is the fallback when the body has no such line),
/// `ci:` says whether the body declares `CI: none`, and `guard:` holds the glob of every `Guard:`
/// line of the body (the caller checks them first: [`crate::rules::guard::check`]). The notes
/// name what is signed, so the coordinator sees it: the guard too, as `guard none` when the
/// body has no `Guard:` line. `assigned_on_board`: the Status of the ticket is past Backlog or it has
/// an Agent, but the log has no valid assignment (never posted, deleted, edited or not valid);
/// the notes then start with a warning. Pure.
pub(super) fn first_from_body(
    key: &str,
    body: &str,
    gate_field: Option<String>,
    assigned_on_board: bool,
) -> SignedLines {
    let gate = gate_line_of(body).or(gate_field);
    let ci_none = declares_ci_none(body);
    let guard = crate::rules::guard::of_body(body);
    let mut notes = String::new();
    if assigned_on_board {
        notes.push_str(&format!(
            "warning: {key} has an Agent or a Status past Backlog, but its log has no valid signed assignment (never posted, deleted, edited or not valid). The Gate and the guard now come from the unsigned body: check both (guard {})\n",
            guard_text(&guard)
        ));
    }
    // The guard is always named, also when there is none: the coordinator then sees that the
    // body has no `Guard:` line at the time of the assignment.
    notes.push_str(&format!(
        "signed from the body: gate '{}'; guard {}; {}",
        gate.as_deref().unwrap_or("-"),
        guard_text(&guard),
        ci_line(ci_none)
    ));
    SignedLines {
        gate,
        ci_none: Some(ci_none),
        guard,
        origin: None,
        notes,
    }
}

impl SignedLines {
    /// The lines of a first assignment with the origin that the caller read from the body
    /// ([`crate::rules::origin::of_ticket_body`], with the repo in its current name). The answer
    /// names the origin only when the body has one, and warns for each origin line that is not
    /// a ticket reference (not signed).
    pub(super) fn with_body_origin(mut self, read: &BodyRead) -> Self {
        self.notes.push_str(&read.warnings());
        if let Some(o) = &read.origin {
            self.notes
                .push_str(&format!("signed from the body: origin {}\n", o.describe()));
            self.origin = Some(o.signed_value());
        }
        self
    }
}

/// The signed assignment message. `lines` ([`first_from_body`] or [`copy_signed`]) holds its
/// `gate:`, `ci:` and `guard:` values: the headless "CI only" judgement, `done`, `verify` and `merge` read these lines, not
/// the body (spec/tickets#ticket-content). `extra` holds the further lines (order, moved-from,
/// override), each with its final newline. `assign` and the move of a queued ticket both post it,
/// because the signed log takes the assignee only from this message.
pub(super) fn post_assignment(
    ac: &AgentCtx,
    t: &Ticket,
    to: &AgentName,
    lines: &SignedLines,
    extra: &str,
) -> CbResult<crate::ops::say::Posted> {
    post(
        ac,
        t,
        to_agent(to.as_str())?,
        Kind::Request,
        Re::None,
        &lines.message(&t.info.title, &t.key(), t.item_id.as_str(), extra),
    )
}

impl SignedLines {
    /// The body of the assignment message with these signed lines, then `extra`. The
    /// `origin:` line comes after the guard lines, before `extra`.
    pub(super) fn message(&self, title: &str, key: &str, item_id: &str, extra: &str) -> String {
        let origin = self
            .origin
            .as_deref()
            .map(crate::protocol::acts::origin_line)
            .unwrap_or_default();
        crate::protocol::acts::guarded_assignment_body(
            title,
            key,
            item_id,
            self.gate.as_deref(),
            self.ci_none,
            &self.guard,
            &format!("{origin}{extra}"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`copy_signed`] for a config without a former repo name.
    fn copy_plain(key: &str, msgs: &[VMsg], body: &str) -> SignedLines {
        copy_signed(key, msgs, body, &Clone::clone)
    }

    #[test]
    fn a_working_dev_agent_can_be_assigned_to_and_the_others_are_refused() {
        // pass: active takes work at once, working takes it into the queue
        assert!(check_assignable_state("a@x", Some(Role::Dev), "active").is_ok());
        assert!(check_assignable_state("a@x", Some(Role::Dev), "working").is_ok());
        // refusal: a paused, draining, left or unknown State, and a non-dev role
        for st in ["paused", "draining", "left", "approved", "requested", "?"] {
            let e = check_assignable_state("a@x", Some(Role::Dev), st).unwrap_err();
            assert!(
                e.to_string().contains("status-agent-not-active-dev"),
                "{st}: {e}"
            );
        }
        for role in [Some(Role::Coordinator), None] {
            let e = check_assignable_state("a@x", role, "active").unwrap_err();
            assert!(e.to_string().contains("not a dev agent"), "{e}");
        }
    }

    fn assigned(id: u64, lines: &str) -> VMsg {
        crate::testkit::msg(
            id,
            crate::ticket::Sender::Agent {
                name: "coord@host".into(),
                role: Role::Coordinator,
            },
            "dev@host",
            Some(Kind::Request),
            &format!("Assigned to you: T\nticket: o/r#1\nitem=x\n{lines}"),
        )
    }

    #[test]
    fn the_first_assignment_signs_the_body_and_says_what_it_signs() {
        let l = first_from_body("o/r#1", "Goal\nGate: a\nGate: b\nCI: none\n", None, false);
        assert_eq!(l.gate.as_deref(), Some("a | b"));
        assert_eq!(l.ci_none, Some(true));
        assert_eq!(
            l.notes,
            "signed from the body: gate 'a | b'; guard none; ci: none\n"
        );
        // defence only: `assign` refuses a body without a Gate line, so no command gets here
        let l = first_from_body("o/r#1", "Goal\n", Some("ci".into()), false);
        assert_eq!(l.gate.as_deref(), Some("ci"));
        assert_eq!(l.ci_none, Some(false));
        assert_eq!(
            l.notes,
            "signed from the body: gate 'ci'; guard none; ci: required\n"
        );
        // the board shows an assignment that the log does not have: a warning comes first
        let l = first_from_body("o/r#1", "Gate: a\n", None, true);
        let n: Vec<&str> = l.notes.lines().collect();
        assert_eq!(n.len(), 2, "{}", l.notes);
        assert!(
            n[0].contains("(never posted, deleted, edited or not valid)"),
            "{}",
            n[0]
        );
        assert!(
            n[0].starts_with("warning: o/r#1 has an Agent or a Status past Backlog")
                && n[0].ends_with(
                    "The Gate and the guard now come from the unsigned body: check both (guard none)"
                ),
            "{}",
            n[0]
        );
        assert_eq!(
            n[1],
            "signed from the body: gate 'a'; guard none; ci: required"
        );
        // the repair path names the guard that the body has now
        let l = first_from_body("o/r#1", "Gate: a\nGuard: tests/**\n", None, true);
        let n: Vec<&str> = l.notes.lines().collect();
        assert!(n[0].ends_with("check both (guard 'tests/**')"), "{}", n[0]);
        assert_eq!(
            n[1],
            "signed from the body: gate 'a'; guard 'tests/**'; ci: required"
        );
    }

    #[test]
    fn a_later_assignment_copies_the_signed_lines_and_warns_about_the_body() {
        let msgs = [assigned(1, "gate: checks: a, b\nci: required\n")];
        // the body agrees: the same lines, no warning
        let l = copy_plain("o/r#1", &msgs, "Gate: checks: a, b\n");
        assert_eq!(l.gate.as_deref(), Some("checks: a, b"));
        assert_eq!(l.ci_none, Some(false));
        assert!(l.notes.is_empty(), "{}", l.notes);
        // the body has a weaker Gate and `CI: none`: the signed lines stay, two warnings
        let l = copy_plain("o/r#1", &msgs, "Gate: ci\nCI: none\n");
        assert_eq!(l.gate.as_deref(), Some("checks: a, b"));
        assert_eq!(l.ci_none, Some(false));
        let w: Vec<&str> = l.notes.lines().collect();
        assert_eq!(w.len(), 2, "{}", l.notes);
        assert!(
            w[0].starts_with("warning: the Gate line in the body of o/r#1 differs")
                && w[0].ends_with("The signed Gate stays: 'checks: a, b'"),
            "{}",
            w[0]
        );
        assert!(
            w[1].starts_with("warning: the CI line in the body of o/r#1 differs")
                && w[1].ends_with("'ci: required'"),
            "{}",
            w[1]
        );
        // the body lost its Gate line: the signed Gate stays too
        let l = copy_plain("o/r#1", &msgs, "Goal\n");
        assert_eq!(l.gate.as_deref(), Some("checks: a, b"));
        assert!(l.notes.starts_with("warning: the Gate line"), "{}", l.notes);
        // two Gate lines of the body are one signed line: no warning
        let joined = [assigned(1, "gate: a | b\nci: required\n")];
        let l = copy_plain("o/r#1", &joined, "Gate: a\n- **Gate:** b\n");
        assert!(l.notes.is_empty(), "{}", l.notes);
        // a signed assignment without a `ci:` line: none is added, and the CI line gives no
        // warning (the body still decides for that ticket)
        let no_ci = [assigned(1, "gate: g\n")];
        let l = copy_plain("o/r#1", &no_ci, "Gate: g\nCI: none\n");
        assert_eq!((l.gate.as_deref(), l.ci_none), (Some("g"), None));
        assert!(l.notes.is_empty(), "{}", l.notes);
        // an assignment without a `gate:` line: the copy has no line either, whatever the body
        // says, and nothing is compared
        let old = [assigned(1, "")];
        assert!(crate::ticket::has_assignment(&old));
        let l = copy_plain("o/r#1", &old, "Gate: ci\nCI: none\n");
        assert_eq!((l.gate, l.ci_none), (None, None));
        assert_eq!(
            l.notes,
            "note: o/r#1 has no signed Gate in its log, so the new assignment message has no `gate:` line either: the headless coordinator leaves the ticket\n"
        );
        // the field rule: a Gate that fits is the value, a longer one is none
        assert_eq!(gate_field_value("a | b"), Some("a | b"));
        assert_eq!(gate_field_value(&"x".repeat(1025)), None);
        // the latest signed assignment decides
        let two = [
            assigned(1, "gate: g\nci: none\n"),
            assigned(2, "gate: h\nci: required\n"),
        ];
        let l = copy_plain("o/r#1", &two, "Gate: g\nCI: none\n");
        assert_eq!((l.gate.as_deref(), l.ci_none), (Some("h"), Some(false)));
        // no assignment in the log: nothing to copy
        assert!(!crate::ticket::has_assignment(&[]));
    }

    #[test]
    fn the_first_assignment_signs_the_guard_lines_of_the_body() {
        let body = "Gate: ci\nGuard: tests/**\n- **Guard:** ci/check.sh\n";
        let l = first_from_body("o/r#1", body, None, false);
        assert_eq!(l.guard, vec!["tests/**".to_string(), "ci/check.sh".into()]);
        assert_eq!(
            l.notes,
            "signed from the body: gate 'ci'; guard 'tests/**, ci/check.sh'; ci: required\n"
        );
        assert_eq!(
            l.message("T", "o/r#1", "x", "order: 1\n"),
            "Assigned to you: T\nticket: o/r#1\nitem=x\ngate: ci\nci: required\nguard: tests/**\nguard: ci/check.sh\norder: 1\n"
        );
        // no Guard line: no guard, and the line of the answer says so
        let l = first_from_body("o/r#1", "Gate: ci\n", None, false);
        assert!(l.guard.is_empty());
        assert_eq!(
            l.notes,
            "signed from the body: gate 'ci'; guard none; ci: required\n"
        );
    }

    #[test]
    fn a_later_assignment_copies_the_signed_guard_whatever_the_body_says() {
        let msgs = [assigned(
            1,
            "gate: ci\nci: required\nguard: tests/**\nguard: ci/check.sh\n",
        )];
        let signed = vec!["tests/**".to_string(), "ci/check.sh".into()];
        // the body agrees (also in another order): the same lines, no warning
        let l = copy_plain(
            "o/r#1",
            &msgs,
            "Gate: ci\nGuard: ci/check.sh\nGuard: tests/**\n",
        );
        assert_eq!(l.guard, signed);
        assert!(l.notes.is_empty(), "{}", l.notes);
        // a Guard line was removed from the body, or all of them: the signed guard stays
        for body in ["Gate: ci\nGuard: tests/**\n", "Gate: ci\n"] {
            let l = copy_plain("o/r#1", &msgs, body);
            assert_eq!(l.guard, signed, "{body}");
            assert_eq!(
                l.notes,
                "warning: the Guard lines in the body of o/r#1 differ from the signed guard: the body was edited after the assignment. The signed guard stays: 'tests/**, ci/check.sh'\n"
            );
        }
        // a weaker glob in the body does not replace the signed one
        let l = copy_plain("o/r#1", &msgs, "Gate: ci\nGuard: nothing/**\n");
        assert_eq!(l.guard, signed);
        assert!(
            l.notes.starts_with("warning: the Guard lines"),
            "{}",
            l.notes
        );
        // a Guard line that the body got after the assignment is not signed, and the answer
        // says so
        let plain = [assigned(1, "gate: ci\nci: required\n")];
        let l = copy_plain("o/r#1", &plain, "Gate: ci\nGuard: tests/**\n");
        assert!(l.guard.is_empty());
        assert!(
            l.notes.ends_with("The signed guard stays: none\n"),
            "{}",
            l.notes
        );
        // the latest signed assignment decides
        let two = [
            assigned(1, "gate: ci\nguard: a\n"),
            assigned(2, "gate: ci\nguard: b\n"),
        ];
        assert_eq!(
            copy_plain("o/r#1", &two, "Gate: ci\nGuard: b\n").guard,
            vec!["b".to_string()]
        );
        // an assignment without a `gate:` line: nothing is signed, and nothing is compared
        let old = [assigned(1, "")];
        let l = copy_plain("o/r#1", &old, "Gate: ci\nGuard: tests/**\n");
        assert!(l.guard.is_empty());
        assert!(!l.notes.contains("Guard"), "{}", l.notes);
    }

    #[test]
    fn the_first_assignment_signs_the_origin_line_of_the_body_and_a_later_one_copies_it() {
        use crate::base::TicketRef;
        let read = |body: &str| {
            crate::rules::origin::of_ticket_body(body, &TicketRef::new("o/r", 5), &Clone::clone)
                .unwrap()
        };
        let body = "Gate: ci\nRepairs: #2\n";
        let l = first_from_body("o/r#5", body, None, false).with_body_origin(&read(body));
        assert_eq!(l.origin.as_deref(), Some("repairs o/r#2"));
        assert!(
            l.notes
                .ends_with("; ci: required\nsigned from the body: origin repairs o/r#2\n"),
            "{}",
            l.notes
        );
        // the line comes after the guard lines, before the further lines
        assert_eq!(
            l.message("T", "o/r#5", "x", "order: 1\n"),
            "Assigned to you: T\nticket: o/r#5\nitem=x\ngate: ci\nci: required\norigin: repairs o/r#2\norder: 1\n"
        );
        // no origin line: none is signed, and the answer has no origin line
        let l = first_from_body("o/r#5", "Gate: ci\n", None, false)
            .with_body_origin(&read("Gate: ci\n"));
        assert_eq!(l.origin, None);
        assert!(!l.notes.contains("origin"), "{}", l.notes);
        assert!(!l.message("T", "o/r#5", "x", "").contains("origin"));
        // a line of a person that is no ticket reference: a warning, nothing signed
        let body = "Gate: ci\nFound during: the last review\n";
        let l = first_from_body("o/r#5", body, None, false).with_body_origin(&read(body));
        assert_eq!(l.origin, None);
        assert!(
            l.notes.ends_with(
                "warning: origin line not signed: 'Found during: the last review' is not a ticket reference\n"
            ),
            "{}",
            l.notes
        );
        assert!(!l.message("T", "o/r#5", "x", "").contains("origin"));

        // a later assignment copies the signed origin; the body agrees: no warning
        let msgs = [assigned(
            1,
            "gate: ci\nci: required\norigin: found-during o/r#3\n",
        )];
        let l = copy_plain("o/r#1", &msgs, "Gate: ci\nFound during: #3\n");
        assert_eq!(l.origin.as_deref(), Some("found-during o/r#3"));
        assert!(l.notes.is_empty(), "{}", l.notes);
        // the body lost its line, or names another ticket: the signed origin stays, a warning
        for body in ["Gate: ci\n", "Gate: ci\nRepairs: #9\n"] {
            let l = copy_plain("o/r#1", &msgs, body);
            assert_eq!(l.origin.as_deref(), Some("found-during o/r#3"), "{body}");
            assert_eq!(
                l.notes,
                "warning: the origin line in the body of o/r#1 differs from the signed origin: the body was edited after the assignment. The signed origin stays: found-during o/r#3\n"
            );
        }
        // a signed value that this version cannot read is copied verbatim, with no warning
        // that says "none"
        let odd = [assigned(
            1,
            "gate: ci\nci: required\norigin: reverts o/r#3 later\n",
        )];
        let l = copy_plain("o/r#1", &odd, "Gate: ci\n");
        assert_eq!(l.origin.as_deref(), Some("reverts o/r#3 later"));
        assert!(!l.notes.contains("stays: none"), "{}", l.notes);
        assert!(
            l.message("T", "o/r#1", "x", "")
                .ends_with("\norigin: reverts o/r#3 later\n")
        );
        // the body names the signed origin under a former repo name: no edit, no warning
        let current = |t: &crate::base::TicketRef| {
            if crate::base::same_repo(&t.repo, "old/r") {
                crate::base::TicketRef::new("o/r", t.issue)
            } else {
                t.clone()
            }
        };
        let body = "Gate: ci\nFound during: old/r#3\n";
        assert!(copy_signed("o/r#1", &msgs, body, &current).notes.is_empty());
        // control: without the map, the same body reads as an edit
        assert!(
            copy_plain("o/r#1", &msgs, body)
                .notes
                .starts_with("warning: the origin line"),
        );
        // a line that the body got after the assignment is not signed
        let plain = [assigned(1, "gate: ci\nci: required\n")];
        let l = copy_plain("o/r#1", &plain, "Gate: ci\nRepairs: #2\n");
        assert_eq!(l.origin, None);
        assert!(
            l.notes.ends_with("The signed origin stays: none\n"),
            "{}",
            l.notes
        );
    }

    #[test]
    fn a_former_name_of_the_main_repo_is_the_main_repo() {
        let mut cfg = crate::config::BoardConfig::parse(
            "initiative = \"demo\"\nproject_owner = \"example-org\"\nproject_number = 15\nrepos = [\"example-org/app\", \"example-org/lib\"]\nowner_login = \"owner-login\"\nregistry_issue = 2\n",
        )
        .unwrap();
        cfg.former_repos = vec![
            crate::protocol::former::FormerRepo::parse("old-org/app", "2030-01-01T00:00:00Z")
                .unwrap(),
        ];
        let cur = |r: &str| {
            current_ticket(&cfg, "example-org/app", &crate::base::TicketRef::new(r, 3)).repo
        };
        assert_eq!(cur("old-org/APP"), "example-org/app");
        assert_eq!(cur("Example-Org/Lib"), "example-org/lib");
        assert_eq!(cur("x/y"), "x/y");
    }
}
