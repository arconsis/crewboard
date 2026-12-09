//! Owner commands (spec/board#lifecycle, spec/messages#owner-messages): `/crew
//! approve|reject|role|profile|pause|resume|stop|maintainer|registry-next|registry-from ...` in the registry
//! issue, and `/crew move <status>` on a ticket (spec/tickets#owner-move).
//!
//! An owner command is the first line of an owner comment (a comment of the
//! owner's account without a crew header). Parsing is pure. Whether the author may issue
//! it is decided by the caller from the GitHub login.

use crate::base::ids;
use crate::protocol::names::AgentName;
use crate::rules::status::Status;
use crate::rules::{Refusal, Role};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerCommand {
    /// `/crew approve <name> [role=dev|coordinator] [key=<fingerprint>] [item=<id>]
    /// [login=<github-login>]`
    Approve {
        name: AgentName,
        role: Role,
        /// `SHA256:...` of the public key the owner approved.
        key_fp: Option<String>,
        item: Option<String>,
        /// The GitHub login that wrote the join: the account the owner approved. Without it the
        /// approval binds the account of the join.
        login: Option<String>,
    },
    /// `/crew reject <name>`
    Reject {
        name: AgentName,
    },
    /// `/crew role <name> coordinator|dev`
    SetRole {
        name: AgentName,
        role: Role,
    },
    /// `/crew profile <name> [+tag] [-tag] [tier=<t>|tier=none] [about=set|about=clear]`
    /// (spec/profiles#who-may-change-a-profile-and-the-history). With `about=set` the lines after
    /// the first are the new background text.
    Profile {
        name: AgentName,
        tags: Vec<String>,
        untags: Vec<String>,
        tier: TierOp,
        about: AboutOp,
    },
    Pause {
        name: AgentName,
    },
    Resume {
        name: AgentName,
    },
    Stop {
        name: AgentName,
    },
    /// `/crew move <status>` on a ticket: the owner moved the ticket by hand
    /// (spec/tickets#owner-move). The lines after the first are the reason. Done and Dropped are
    /// no target: a ticket ends through the coordinator's signed close or drop.
    Move {
        status: Status,
    },
    /// `/crew maintainer add|remove <login> id=<user id>` in the registry issue: the root owner
    /// adds a maintainer or ends the power of one (spec/security-details#maintainers). Only a
    /// comment of the root owner counts. An add may end with `until=<time>`: `crewboard
    /// maintainer remove` writes it into the add comment, the time of the remove comment.
    Maintainer {
        add: bool,
        login: String,
        id: u64,
        /// `YYYY-MM-DDTHH:MM:SSZ`, checked.
        until: Option<String>,
    },
    /// `/crew registry-next #<n> [at=<comment id>]` in a registry issue: the registry log goes
    /// on in the issue `<n>` of the main repo, and this issue is frozen at this comment
    /// (spec/board#registry-chain). The first valid one of an issue counts. With `at=` the
    /// issue is frozen at that earlier comment id: the repair of a next-command that was
    /// deleted, which restores the old freeze. Only a comment of the root owner counts.
    RegistryNext {
        issue: u64,
        at: Option<u64>,
    },
    /// `/crew registry-from #<prev> [since=<comment id>]` in a new registry issue: the back
    /// pointer. The issue goes on the registry log of the issue `<prev>`, and it counts from
    /// this comment on (spec/board#registry-chain). A `registry-next` counts only when its
    /// target holds one. With `since=` the issue counts from that comment id on: the repair of
    /// a back pointer that was deleted. Only a comment of the root owner counts.
    RegistryFrom {
        issue: u64,
        since: Option<u64>,
    },
}

/// The first comment of a new registry issue that `crewboard registry-move` posts: the issue
/// goes on the registry log of the issue `prev`.
pub fn registry_from_text(prev: u64) -> String {
    format!("/crew registry-from #{prev}")
}

/// The comment of `crewboard registry-move`: the registry log goes on in the issue `issue`.
pub fn registry_next_text(issue: u64) -> String {
    format!("/crew registry-next #{issue}")
}

/// The comment of `crewboard maintainer add|remove`.
pub fn maintainer_text(add: bool, login: &str, id: u64) -> String {
    let verb = if add { "add" } else { "remove" };
    format!("/crew maintainer {verb} {login} id={id}")
}

/// The add comment after `crewboard maintainer remove`: the add text with `until=` and the
/// `created_at` of the remove comment.
pub fn maintainer_add_until_text(login: &str, id: u64, until: &str) -> String {
    format!("{} until={until}", maintainer_text(true, login, id))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TierOp {
    Keep,
    Set(String),
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AboutOp {
    Keep,
    /// The text is in the lines after the first line of the comment.
    Set,
    Clear,
}

/// The three lifecycle commands of the owner (spec/board#lifecycle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Pause,
    Resume,
    Stop,
}

impl Verb {
    pub fn word(self) -> &'static str {
        match self {
            Verb::Pause => "pause",
            Verb::Resume => "resume",
            Verb::Stop => "stop",
        }
    }
}

/// `(verb, agent)` of a lifecycle command; `None` for approve, reject and role.
pub fn lifecycle_of(c: &OwnerCommand) -> Option<(Verb, &AgentName)> {
    match c {
        OwnerCommand::Pause { name } => Some((Verb::Pause, name)),
        OwnerCommand::Resume { name } => Some((Verb::Resume, name)),
        OwnerCommand::Stop { name } => Some((Verb::Stop, name)),
        _ => None,
    }
}

/// The latest lifecycle command for `name` among `cmds` (comment id, command), by comment id.
pub fn latest_verb_for(cmds: &[(u64, OwnerCommand)], name: &str) -> Option<(u64, Verb)> {
    cmds.iter()
        .filter_map(|(id, c)| {
            lifecycle_of(c)
                .filter(|(_, n)| n.as_str() == name)
                .map(|(v, _)| (*id, v))
        })
        .max_by_key(|(id, _)| *id)
}

pub fn role_name(r: Role) -> &'static str {
    match r {
        Role::Coordinator => "coordinator",
        Role::Dev => "dev",
    }
}

fn parse_role(s: &str) -> Result<Role, Refusal> {
    Role::parse_named(s).map_err(|m| Refusal::new(ids::OWNER_COMMAND_BAD_ROLE, m))
}

fn bad(m: impl Into<String>) -> Refusal {
    Refusal::new(ids::OWNER_COMMAND_MALFORMED, m)
}

fn name(s: Option<&str>) -> Result<AgentName, Refusal> {
    let s = s.ok_or_else(|| bad("agent name missing"))?;
    AgentName::parse(s).map_err(|e| bad(e.to_string()))
}

/// `/crew registry-next #<n> [at=<comment id>]` or `/crew registry-from #<n> [since=<comment
/// id>]` (`verb` is one of the two).
fn registry_link(
    verb: &str,
    toks: &mut std::str::SplitWhitespace<'_>,
) -> Result<OwnerCommand, Refusal> {
    let issue = issue_number(toks.next(), verb)?;
    let next = verb == "registry-next";
    let key = if next { "at=" } else { "since=" };
    let mut id = None;
    if let Some(v) = toks.clone().next().and_then(|t| t.strip_prefix(key)) {
        toks.next();
        id = Some(
            Some(v)
                .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| bad(format!("`{key}` needs a comment id: {key}<number>")))?,
        );
    }
    Ok(if next {
        OwnerCommand::RegistryNext { issue, at: id }
    } else {
        OwnerCommand::RegistryFrom { issue, since: id }
    })
}

/// The issue number of `/crew registry-next` and `/crew registry-from`: `#<n>` or `<n>`,
/// above 0.
fn issue_number(s: Option<&str>, verb: &str) -> Result<u64, Refusal> {
    s.map(|t| t.strip_prefix('#').unwrap_or(t))
        .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|t| t.parse::<u64>().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| bad(format!("`/crew {verb}` needs an issue number: #<n>")))
}

/// Parse an owner comment. `Ok(None)` if it is not a command (does not start with
/// `/crew`). `Err` if it starts with `/crew` but is malformed or unknown.
pub fn parse(comment: &str) -> Result<Option<OwnerCommand>, Refusal> {
    let first = comment.lines().next().unwrap_or("").trim();
    let Some(rest) = first
        .strip_prefix("/crew")
        .filter(|r| r.is_empty() || r.starts_with(' '))
    else {
        return Ok(None);
    };
    let mut toks = rest.split_whitespace();
    let verb = toks.next().ok_or_else(|| bad("`/crew` needs a verb"))?;
    let cmd = match verb {
        "approve" => {
            let n = name(toks.next())?;
            let (mut role, mut key_fp, mut item, mut login) = (None, None, None, None);
            for t in toks.by_ref() {
                let (k, v) = t
                    .split_once('=')
                    .ok_or_else(|| bad(format!("'{t}' is not key=value")))?;
                let slot_taken = match k {
                    "role" => role.replace(parse_role(v)?).is_some(),
                    "key" if v.starts_with("SHA256:") => key_fp.replace(v.to_string()).is_some(),
                    "key" => return Err(bad("key= must be a SHA256: fingerprint")),
                    "item" => item.replace(v.to_string()).is_some(),
                    "login" if valid_login(v) => login.replace(v.to_string()).is_some(),
                    "login" => return Err(bad(format!("login='{v}' is not a GitHub login"))),
                    other => return Err(bad(format!("unknown option '{other}'"))),
                };
                if slot_taken {
                    return Err(bad(format!("duplicate option '{k}'")));
                }
            }
            OwnerCommand::Approve {
                name: n,
                role: role.unwrap_or(Role::Dev),
                key_fp,
                item,
                login,
            }
        }
        "reject" => OwnerCommand::Reject {
            name: name(toks.next())?,
        },
        "role" => {
            let n = name(toks.next())?;
            let r = parse_role(toks.next().ok_or_else(|| bad("role missing"))?)?;
            OwnerCommand::SetRole { name: n, role: r }
        }
        "profile" => {
            let n = name(toks.next())?;
            let (mut tags, mut untags) = (Vec::new(), Vec::new());
            let (mut tier, mut about) = (TierOp::Keep, AboutOp::Keep);
            for t in toks.by_ref() {
                if let Some(tag) = t.strip_prefix('+') {
                    tags.push(crate::capabilities::validate_tag(tag).map_err(|e| bad(e.message))?);
                } else if let Some(tag) = t.strip_prefix('-') {
                    untags
                        .push(crate::capabilities::validate_tag(tag).map_err(|e| bad(e.message))?);
                } else if let Some(v) = t.strip_prefix("tier=") {
                    if tier != TierOp::Keep {
                        return Err(bad("duplicate option 'tier'"));
                    }
                    tier = if v == "none" {
                        TierOp::Clear
                    } else {
                        TierOp::Set(
                            crate::capabilities::validate_tier(v).map_err(|e| bad(e.message))?,
                        )
                    };
                } else if let Some(v) = t.strip_prefix("about=") {
                    if about != AboutOp::Keep {
                        return Err(bad("duplicate option 'about'"));
                    }
                    about = match v {
                        "set" => AboutOp::Set,
                        "clear" => AboutOp::Clear,
                        _ => return Err(bad("about= must be set or clear")),
                    };
                } else {
                    return Err(bad(format!(
                        "'{t}' is not +tag, -tag, tier=<t> or about=set|clear"
                    )));
                }
            }
            OwnerCommand::Profile {
                name: n,
                tags,
                untags,
                tier,
                about,
            }
        }
        "pause" => OwnerCommand::Pause {
            name: name(toks.next())?,
        },
        "resume" => OwnerCommand::Resume {
            name: name(toks.next())?,
        },
        "stop" => OwnerCommand::Stop {
            name: name(toks.next())?,
        },
        "move" => {
            let words: Vec<&str> = toks.by_ref().collect();
            if words.is_empty() {
                return Err(bad("`/crew move` needs a status"));
            }
            OwnerCommand::Move {
                status: move_target(&words.join(" ")).map_err(|r| bad(r.message))?,
            }
        }
        "maintainer" => {
            let add = match toks.next() {
                Some("add") => true,
                Some("remove") => false,
                _ => return Err(bad("`/crew maintainer` needs add or remove")),
            };
            let login = toks
                .next()
                .filter(|l| valid_login(l) && !l.ends_with("[bot]"))
                .ok_or_else(|| bad("`/crew maintainer` needs a GitHub login"))?
                .to_string();
            let id = toks
                .next()
                .and_then(|t| t.strip_prefix("id="))
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|v| *v > 0)
                .ok_or_else(|| bad("`/crew maintainer` needs id=<user id> after the login"))?;
            let mut until = None;
            if add && let Some(t) = toks.clone().next().and_then(|t| t.strip_prefix("until=")) {
                toks.next();
                crate::protocol::names::Timestamp::parse(t)
                    .map_err(|_| bad("`until=` needs a time YYYY-MM-DDTHH:MM:SSZ"))?;
                until = Some(t.to_string());
            }
            OwnerCommand::Maintainer {
                add,
                login,
                id,
                until,
            }
        }
        v @ ("registry-next" | "registry-from") => registry_link(v, &mut toks)?,
        other => return Err(bad(format!("unknown command '/crew {other}'"))),
    };
    if toks.next().is_some() {
        return Err(bad("unexpected extra words"));
    }
    Ok(Some(cmd))
}

/// The comment that `crewboard agent profile set --agent <name>` posts: the command line, and for a
/// new background text the text itself after it. The text is `None` for a change without one.
pub fn profile_text(name: &AgentName, c: &crate::capabilities::Change) -> String {
    let mut line = format!("/crew profile {name}");
    for t in &c.tags {
        line.push_str(&format!(" +{t}"));
    }
    for t in &c.untags {
        line.push_str(&format!(" -{t}"));
    }
    if let Some(t) = &c.tier {
        line.push_str(&format!(" tier={t}"));
    }
    if c.clear_tier {
        line.push_str(" tier=none");
    }
    match c.about.as_deref() {
        Some("") => line.push_str(" about=clear"),
        Some(text) => {
            line.push_str(" about=set\n");
            line.push_str(text.trim());
            line.push('\n');
        }
        None => {}
    }
    line
}

/// The background text of a `/crew profile ... about=set` comment: everything after the
/// first line.
pub fn profile_about(comment: &str) -> String {
    comment
        .split_once('\n')
        .map_or(String::new(), |(_, rest)| rest.trim().to_string())
}

/// The change that an owner command asks for.
pub fn profile_change(cmd: &OwnerCommand, comment: &str) -> Option<crate::capabilities::Change> {
    let OwnerCommand::Profile {
        tags,
        untags,
        tier,
        about,
        ..
    } = cmd
    else {
        return None;
    };
    Some(crate::capabilities::Change {
        tags: tags.clone(),
        untags: untags.clone(),
        tier: match tier {
            TierOp::Set(t) => Some(t.clone()),
            _ => None,
        },
        clear_tier: *tier == TierOp::Clear,
        about: match about {
            AboutOp::Keep => None,
            AboutOp::Clear => Some(String::new()),
            AboutOp::Set => Some(profile_about(comment)),
        },
    })
}

/// The text of the approval comment that `crewboard approve` posts. `login` is the account that
/// wrote the join.
pub fn approve_text(name: &AgentName, role: Role, key_fp: &str, item: &str, login: &str) -> String {
    format!(
        "/crew approve {name} role={} key={key_fp} item={item} login={login}",
        role_name(role)
    )
}

/// The status that an owner move names: a board status by its name, in any case, with `-` or `_`
/// for the space (`in-progress`). Done, Dropped and an unknown name are refused. Pure.
pub fn move_target(s: &str) -> Result<Status, Refusal> {
    let want = s
        .replace(['-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let status = Status::ALL
        .into_iter()
        .find(|x| x.name().to_lowercase() == want)
        .ok_or_else(|| {
            Refusal::new(
                ids::MOVE_BAD_STATUS,
                format!(
                    "'{s}' is not a status: use Backlog, Ready, In Progress, Review or Blocked"
                ),
            )
        })?;
    match status {
        Status::Done => Err(Refusal::new(
            ids::MOVE_DONE_NEEDS_CLOSE,
            "the owner does not move a ticket to Done: merge its PR, and the coordinator posts the signed close (`crewboard close <n>`)",
        )),
        Status::Dropped => Err(Refusal::new(
            ids::MOVE_DROPPED_NEEDS_CLOSE,
            "the owner does not move a ticket to Dropped: ask the coordinator to drop it with a signed reason (`crewboard close <n> --why \"<reason>\"`)",
        )),
        _ => Ok(status),
    }
}

/// The comment that `crewboard move` posts: the command line, and the reason after it.
pub fn move_text(status: Status, why: Option<&str>) -> String {
    let mut t = format!("/crew move {}", status.name());
    if let Some(w) = why.map(str::trim).filter(|w| !w.is_empty()) {
        t.push('\n');
        t.push_str(w);
        t.push('\n');
    }
    t
}

/// A GitHub login as an owner command names it: letters, digits and `-`, at most 39 characters,
/// or the login of an app account with the suffix `[bot]`.
fn valid_login(s: &str) -> bool {
    let base = s.strip_suffix("[bot]").unwrap_or(s);
    !base.is_empty()
        && base.len() <= 39
        && !base.starts_with('-')
        && base.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

#[cfg(test)]
mod maintainer_tests {
    use super::*;

    #[test]
    fn the_maintainer_command_has_a_verb_a_login_and_a_user_id() {
        for (text, add) in [
            ("/crew maintainer add maint-a id=501", true),
            ("/crew maintainer remove Maint-A id=501", false),
        ] {
            let Ok(Some(OwnerCommand::Maintainer {
                add: a, login, id, ..
            })) = parse(text)
            else {
                panic!("{text}")
            };
            assert_eq!(
                (a, login.to_lowercase(), id),
                (add, "maint-a".to_string(), 501)
            );
        }
        assert_eq!(
            parse(&maintainer_text(true, "maint-a", 7)).unwrap(),
            Some(OwnerCommand::Maintainer {
                add: true,
                login: "maint-a".into(),
                id: 7,
                until: None,
            })
        );
        let Ok(Some(OwnerCommand::Maintainer { until, .. })) = parse(&maintainer_add_until_text(
            "maint-a",
            7,
            "2027-01-15T08:00:00Z",
        )) else {
            panic!("until")
        };
        assert_eq!(until.as_deref(), Some("2027-01-15T08:00:00Z"));
        for bad in [
            "/crew maintainer",
            "/crew maintainer grant maint-a id=1",
            "/crew maintainer add maint-a",
            "/crew maintainer add maint-a id=0",
            "/crew maintainer add maint-a id=x",
            "/crew maintainer add -x id=1",
            "/crew maintainer add bot[bot] id=1",
            "/crew maintainer add maint-a id=1 extra",
            "/crew maintainer add maint-a id=1 until=soon",
            "/crew maintainer remove maint-a id=1 until=2027-01-01T00:00:00Z",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> AgentName {
        AgentName::parse(s).unwrap()
    }

    #[test]
    fn registry_next_names_an_issue_number_and_nothing_else() {
        for text in [
            "/crew registry-next #57",
            "/crew registry-next 57\nwhy: full",
        ] {
            assert_eq!(
                parse(text).unwrap(),
                Some(OwnerCommand::RegistryNext {
                    issue: 57,
                    at: None
                }),
                "{text}"
            );
        }
        assert_eq!(
            parse("/crew registry-next #57 at=1234").unwrap(),
            Some(OwnerCommand::RegistryNext {
                issue: 57,
                at: Some(1234)
            })
        );
        for bad in [
            "/crew registry-next #57 at=",
            "/crew registry-next #57 at=0",
            "/crew registry-next #57 at=x",
            "/crew registry-next #57 at=5 at=6",
            "/crew registry-next at=5 #57",
            "/crew registry-from #57 at=5",
        ] {
            assert_eq!(
                parse(bad).unwrap_err().rule,
                ids::OWNER_COMMAND_MALFORMED,
                "{bad}"
            );
        }
        assert_eq!(registry_next_text(57), "/crew registry-next #57");
        assert_eq!(
            parse(&registry_from_text(2)).unwrap(),
            Some(OwnerCommand::RegistryFrom {
                issue: 2,
                since: None
            })
        );
        assert_eq!(
            parse("/crew registry-from #2 since=1234").unwrap(),
            Some(OwnerCommand::RegistryFrom {
                issue: 2,
                since: Some(1234)
            })
        );
        for bad in [
            "/crew registry-from",
            "/crew registry-from #0",
            "/crew registry-from #2 x",
            "/crew registry-from #2 since=",
            "/crew registry-from #2 since=0",
            "/crew registry-from #2 since=#5",
            "/crew registry-from #2 since=5 since=6",
            "/crew registry-from #2 since=5 x",
            "/crew registry-from since=5 #2",
            "/crew registry-next #2 since=5",
        ] {
            assert_eq!(
                parse(bad).unwrap_err().rule,
                ids::OWNER_COMMAND_MALFORMED,
                "{bad}"
            );
        }
        for bad in [
            "/crew registry-next",
            "/crew registry-next #",
            "/crew registry-next #0",
            "/crew registry-next #-3",
            "/crew registry-next ##5",
            "/crew registry-next example-org/app#5",
            "/crew registry-next #5 #6",
            "/crew registry-next #99999999999999999999999",
        ] {
            let e = parse(bad).unwrap_err();
            assert_eq!(e.rule, ids::OWNER_COMMAND_MALFORMED, "{bad}");
        }
        // not at the start of the first line: no command
        assert_eq!(parse("see /crew registry-next #5").unwrap(), None);
    }

    #[test]
    fn approve_variants_parse() {
        assert_eq!(
            parse("/crew approve hermes@host-b").unwrap(),
            Some(OwnerCommand::Approve {
                name: n("hermes@host-b"),
                role: Role::Dev,
                key_fp: None,
                item: None,
                login: None
            })
        );
        let c = parse(
            "/crew approve claude@host-a role=coordinator key=SHA256:abc item=PVTI_x\nthanks",
        )
        .unwrap();
        assert_eq!(
            c,
            Some(OwnerCommand::Approve {
                name: n("claude@host-a"),
                role: Role::Coordinator,
                key_fp: Some("SHA256:abc".into()),
                item: Some("PVTI_x".into()),
                login: None
            })
        );
        assert_eq!(
            parse(&approve_text(
                &n("claude@host-a"),
                Role::Dev,
                "SHA256:q",
                "PVTI_1",
                "dev-account"
            ))
            .unwrap(),
            Some(OwnerCommand::Approve {
                name: n("claude@host-a"),
                role: Role::Dev,
                key_fp: Some("SHA256:q".into()),
                item: Some("PVTI_1".into()),
                login: Some("dev-account".into())
            })
        );
        // an app account keeps its suffix
        assert!(matches!(
            parse("/crew approve a@b login=crew-bot[bot]").unwrap(),
            Some(OwnerCommand::Approve { login: Some(l), .. }) if l == "crew-bot[bot]"
        ));
    }

    #[test]
    fn other_verbs_parse() {
        assert_eq!(
            parse("/crew reject hermes@host-b").unwrap(),
            Some(OwnerCommand::Reject {
                name: n("hermes@host-b")
            })
        );
        assert_eq!(
            parse("/crew role claude@host-a coordinator").unwrap(),
            Some(OwnerCommand::SetRole {
                name: n("claude@host-a"),
                role: Role::Coordinator
            })
        );
        assert!(matches!(
            parse("/crew pause claude@host-a").unwrap(),
            Some(OwnerCommand::Pause { .. })
        ));
        assert!(matches!(
            parse("/crew resume claude@host-a").unwrap(),
            Some(OwnerCommand::Resume { .. })
        ));
        assert!(matches!(
            parse("/crew stop claude@host-a").unwrap(),
            Some(OwnerCommand::Stop { .. })
        ));
    }

    #[test]
    fn a_move_names_one_board_status_and_keeps_the_reason_on_the_next_lines() {
        for (text, want) in [
            ("/crew move Ready", Status::Ready),
            ("/crew move In Progress", Status::InProgress),
            ("/crew move in-progress", Status::InProgress),
            ("/crew move  backlog ", Status::Backlog),
            ("/crew move Review\nthe fix was wrong", Status::Review),
            ("/crew move Blocked", Status::Blocked),
        ] {
            assert_eq!(
                parse(text).unwrap(),
                Some(OwnerCommand::Move { status: want }),
                "{text}"
            );
        }
        // the writer and the parser agree, with and without a reason
        for why in [None, Some("reopened: the release needs it")] {
            let t = move_text(Status::InProgress, why);
            assert_eq!(
                parse(&t).unwrap(),
                Some(OwnerCommand::Move {
                    status: Status::InProgress
                })
            );
            assert_eq!(t.lines().nth(1), why);
        }
        assert_eq!(move_text(Status::Ready, Some("  ")), "/crew move Ready");
        // Done, Dropped, an unknown status and no status are refused, not guessed
        for t in [
            "/crew move Done",
            "/crew move done",
            "/crew move Dropped",
            "/crew move dropped",
            "/crew move Needs Human",
            "/crew move Readyy",
            "/crew move",
        ] {
            assert_eq!(parse(t).unwrap_err().rule, "owner-command-malformed", "{t}");
        }
        assert_eq!(
            move_target("Done").unwrap_err().rule,
            ids::MOVE_DONE_NEEDS_CLOSE
        );
        assert_eq!(
            move_target("dropped").unwrap_err().rule,
            ids::MOVE_DROPPED_NEEDS_CLOSE
        );
        assert_eq!(
            move_target("Elsewhere").unwrap_err().rule,
            ids::MOVE_BAD_STATUS
        );
        // the reason line is free text: a status word in it changes nothing
        assert_eq!(
            parse("/crew move Ready\nDone is wrong here").unwrap(),
            Some(OwnerCommand::Move {
                status: Status::Ready
            })
        );
    }

    #[test]
    fn plain_text_is_not_a_command() {
        for t in [
            "",
            "hello",
            "please /crew approve x@y",
            "/crewish approve a@b",
            "  hi\n/crew approve a@b",
        ] {
            assert_eq!(parse(t).unwrap(), None, "{t}");
        }
    }

    #[test]
    fn malformed_commands_are_refused() {
        for t in [
            "/crew",
            "/crew approve",
            "/crew approve Hermes",
            "/crew approve a@b role=admin",
            "/crew approve a@b role=dev role=coordinator",
            "/crew approve a@b key=abc",
            "/crew approve a@b login=",
            "/crew approve a@b login=two%words",
            "/crew approve a@b login=x login=y",
            "/crew approve a@b frob=1",
            "/crew approve a@b dev",
            "/crew role a@b",
            "/crew reject a@b extra",
            "/crew launch a@b",
        ] {
            let e = parse(t).expect_err(t);
            assert!(
                e.rule.as_str().starts_with("owner-command"),
                "{t}: {}",
                e.rule
            );
        }
    }

    #[test]
    fn the_latest_lifecycle_command_for_an_agent_wins_and_other_agents_are_ignored() {
        let cmd = |t: &str| parse(t).unwrap().unwrap();
        let cmds = vec![
            (10, cmd("/crew pause a@x")),
            (11, cmd("/crew pause b@x")),
            (12, cmd("/crew resume a@x")),
            (13, cmd("/crew approve c@x")),
            (14, cmd("/crew pause a@x")),
        ];
        assert_eq!(latest_verb_for(&cmds, "a@x"), Some((14, Verb::Pause)));
        assert_eq!(latest_verb_for(&cmds, "b@x"), Some((11, Verb::Pause)));
        // approve is not a lifecycle command; an agent without commands has none
        assert_eq!(latest_verb_for(&cmds, "c@x"), None);
        assert_eq!(latest_verb_for(&cmds, "d@x"), None);
        // the order is by comment id, not by position
        let shuffled = vec![(14, cmd("/crew pause a@x")), (12, cmd("/crew resume a@x"))];
        assert_eq!(latest_verb_for(&shuffled, "a@x"), Some((14, Verb::Pause)));
        assert_eq!(Verb::Stop.word(), "stop");
    }
    #[test]
    fn profile_command_round_trips_with_its_background_text() {
        use crate::capabilities::Change;
        let c = Change {
            tags: vec!["x86-builds".into(), "e2e".into()],
            untags: vec!["gpu".into()],
            tier: Some("high".into()),
            about: Some("Runs the x86 builds.\nSecond line.".into()),
            ..Change::default()
        };
        let text = profile_text(&n("hermes@host-b"), &c);
        assert!(text.starts_with(
            "/crew profile hermes@host-b +x86-builds +e2e -gpu tier=high about=set\n"
        ));
        let cmd = parse(&text).unwrap().unwrap();
        assert_eq!(profile_change(&cmd, &text).unwrap(), c);
        // clearing the tier and the background
        let c2 = Change {
            clear_tier: true,
            about: Some(String::new()),
            ..Change::default()
        };
        let t2 = profile_text(&n("a@b"), &c2);
        assert_eq!(t2, "/crew profile a@b tier=none about=clear");
        assert_eq!(
            profile_change(&parse(&t2).unwrap().unwrap(), &t2).unwrap(),
            c2
        );
        // another command has no profile change
        let p = parse("/crew pause a@b").unwrap().unwrap();
        assert_eq!(profile_change(&p, "/crew pause a@b"), None);
    }

    #[test]
    fn a_malformed_profile_command_is_refused_not_guessed() {
        for bad in [
            "/crew profile",
            "/crew profile a@b +Bad",
            "/crew profile a@b +arch:x86_64",
            "/crew profile a@b -",
            "/crew profile a@b tier=High",
            "/crew profile a@b tier=low tier=high",
            "/crew profile a@b about=maybe",
            "/crew profile a@b about=set about=clear",
            "/crew profile a@b stray",
        ] {
            let r = parse(bad);
            assert!(r.is_err(), "{bad}: {r:?}");
            assert_eq!(r.unwrap_err().rule, "owner-command-malformed", "{bad}");
        }
        // control: the plain form parses to no change
        assert!(matches!(
            parse("/crew profile a@b").unwrap(),
            Some(OwnerCommand::Profile { .. })
        ));
    }
}
