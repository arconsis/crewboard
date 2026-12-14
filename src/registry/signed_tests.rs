//! The verdict of every reader of signed comments for one table of comments: a valid message,
//! each way to be refused, each pair of two faults (which reason wins), the join cases of the
//! registry issue, and the cases where two readers differ. The table is the text
//! `signed_verdicts.txt`: a change of any verdict, reason or detail text changes it.
//!
//! The readers: `watch` ([`classify`], with the copies of [`copy_map`]), the ticket log
//! ([`verified_messages`], on the whole list and on the comment alone), the late messages
//! ([`out_of_window_messages`]), the selftest pings ([`selftest_pings`]), `audit`
//! ([`crate::audit::audit`]), the registry ([`resolve`]) and the count of `doctor --repo-move`
//! ([`count_issue`], which asks under which repo name a signature verifies).

use crate::audit::{BoardView, audit};
use crate::comments::Comment;
use crate::comments::tests::comment;
use crate::config::BoardConfig;
use crate::events::{Classified, FilterEnv, SkipReason, classify, copy_map, selftest_pings};
use crate::items::ItemSnapshot;
use crate::ops::repo_migration::{count_issue, join_keys};
use crate::protocol::names::{AgentName, Kind, Re, Timestamp, To};
use crate::protocol::signature::{Outgoing, generate_key, sign_message};
use crate::registry::tests::{crew_cfg, pub_line};
use crate::registry::{CREW_PREFIX, Registry, Trust, build_trust, join_body, resolve};
use crate::rules::Role;
use crate::ticket::{out_of_window_messages, verified_messages};
use ssh_key::PrivateKey;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

const REGISTRY: u64 = 2;
const TICKET: u64 = 7;
const NONCE: &str = "0123456789abcdef";

/// One comment of the table.
struct Post<'a> {
    id: u64,
    author: &'a str,
    key: &'a PrivateKey,
    from: &'a str,
    to: &'a str,
    kind: Kind,
    body: String,
    issue: u64,
    /// Creation time: seconds after the base time of the helpers.
    created: i64,
    /// The signed `ts`: seconds after the creation time.
    ts: i64,
}

impl Post<'_> {
    fn make(&self) -> Comment {
        let mut c = comment(self.id, self.author, "");
        c.issue = self.issue;
        c.created_epoch += self.created;
        c.updated_epoch = c.created_epoch;
        c.url = format!(
            "https://github.com/example-org/app/issues/{}#issuecomment-{}",
            self.issue, self.id
        );
        let msg = sign_message(
            self.key,
            &c.issue_ref(),
            Outgoing {
                from: AgentName::parse(self.from).unwrap(),
                to: To::parse(self.to).unwrap(),
                kind: self.kind,
                re: Re::None,
                ts: Timestamp::parse(&crate::clock::format_ts(c.created_epoch + self.ts)).unwrap(),
            },
            &self.body,
        )
        .unwrap();
        c.body = msg.to_comment();
        c
    }
}

/// A message on the ticket: `from` signs with `key`, the account `author` posts it.
fn msg<'a>(id: u64, author: &'a str, key: &'a PrivateKey, from: &'a str) -> Post<'a> {
    Post {
        id,
        author,
        key,
        from,
        to: "coordinator",
        kind: Kind::Report,
        body: format!("text of {id}"),
        issue: TICKET,
        created: id as i64,
        ts: 0,
    }
}

/// The same bytes as `c`, posted again as the comment `id`, `later` seconds after it.
fn copy_of(c: &Comment, id: u64, later: i64) -> Comment {
    let mut n = c.clone();
    n.id = id;
    n.created_epoch += later;
    n.updated_epoch = n.created_epoch;
    n.url = c.url.replace(
        &format!("issuecomment-{}", c.id),
        &format!("issuecomment-{id}"),
    );
    n.node_id = format!("IC_{id}");
    n
}

/// The same comment, posted by the account `author`.
fn posted_by(mut c: Comment, author: &str) -> Comment {
    c.author = author.into();
    c
}

fn edited(mut c: Comment) -> Comment {
    c.updated = "2026-10-15T14:05:00Z".into();
    c.updated_epoch = c.created_epoch + 300;
    c
}

fn on_issue(mut c: Comment, issue: u64) -> Comment {
    c.url = c.url.replace(
        &format!("/issues/{}#", c.issue),
        &format!("/issues/{issue}#"),
    );
    c.issue = issue;
    c
}

struct Keys {
    a: PrivateKey,
    b: PrivateKey,
    c: PrivateKey,
    d: PrivateKey,
    e: PrivateKey,
    f: PrivateKey,
}

/// The registry log of every case. claude@a (account acc-a) is the coordinator and hermes@b
/// (acc-b) a dev. codex@c (acc-c) was approved and left with its marker (comment 9).
/// delta@d (acc-d) was rejected. echo@e (acc-e) asked to join and has no decision.
fn registry_log(k: &Keys) -> Vec<Comment> {
    let join = |id: u64, name: &'static str, key: &PrivateKey, acc: &'static str| {
        Post {
            to: "owner",
            kind: Kind::Request,
            body: join_body(&format!("PVTI_{id}"), &pub_line(key, name), "rt", "h"),
            issue: REGISTRY,
            ..msg(id, acc, key, name)
        }
        .make()
    };
    let owner = |id: u64, text: &str| {
        let mut c = comment(id, "owner-login", text);
        c.created_epoch += id as i64;
        c.updated_epoch = c.created_epoch;
        c
    };
    vec![
        join(1, "claude@a", &k.a, "acc-a"),
        join(2, "hermes@b", &k.b, "acc-b"),
        join(3, "codex@c", &k.c, "acc-c"),
        join(4, "delta@d", &k.d, "acc-d"),
        owner(6, "/crew approve claude@a role=coordinator"),
        owner(7, "/crew approve hermes@b role=dev"),
        owner(8, "/crew approve codex@c role=dev"),
        Post {
            to: "coordinator",
            kind: Kind::Info,
            body: crate::protocol::acts::left_body("codex@c"),
            issue: REGISTRY,
            ..msg(9, "acc-c", &k.c, "codex@c")
        }
        .make(),
        owner(10, "/crew reject delta@d"),
        join(11, "echo@e", &k.e, "acc-e"),
    ]
}

fn item(id: &str) -> ItemSnapshot {
    let mut fields = BTreeMap::new();
    fields.insert("State".into(), "active".into());
    ItemSnapshot {
        archived: false,
        id: id.into(),
        updated_at: "2026-10-15T14:00:00Z".into(),
        item_type: "DRAFT_ISSUE".into(),
        project_number: Some(15),
        issue_state: None,
        fields,
    }
}

fn trust_of(reg: &Registry) -> Trust {
    let items: HashMap<crate::base::ItemId, ItemSnapshot> = ["PVTI_1", "PVTI_2"]
        .iter()
        .map(|i| (crate::base::ItemId::from(*i), item(i)))
        .collect();
    build_trust(reg, &items, 15)
}

/// A join of foxtrot@f (account acc-f) that carries the key of foxtrot@f, signed with `key`.
fn join_of_f<'a>(k: &'a Keys, id: u64, key: &'a PrivateKey) -> Post<'a> {
    Post {
        to: "owner",
        kind: Kind::Request,
        body: join_body("PVTI_f", &pub_line(&k.f, "foxtrot@f"), "rt", "h"),
        issue: REGISTRY,
        ..msg(id, "acc-f", key, "foxtrot@f")
    }
}

fn b(k: &Keys, id: u64) -> Post<'_> {
    msg(id, "acc-b", &k.b, "hermes@b")
}

fn a(k: &Keys, id: u64) -> Post<'_> {
    msg(id, "acc-a", &k.a, "claude@a")
}

fn reg(p: Post<'_>) -> Comment {
    Post {
        issue: REGISTRY,
        ..p
    }
    .make()
}

fn ping(k: &Keys, id: u64) -> Post<'_> {
    Post {
        to: "hermes@b",
        kind: Kind::Ping,
        body: format!("selftest ping selftest={NONCE}"),
        ..b(k, id)
    }
}

/// A comment of the ticket with the body `body` as it is.
fn raw(id: u64, author: &str, body: &str) -> Comment {
    let mut c = comment(id, author, body);
    c.issue = TICKET;
    c.created_epoch += id as i64;
    c.updated_epoch = c.created_epoch;
    c
}

/// A body with the crew prefix and a header that does not parse.
fn broken() -> String {
    format!("{CREW_PREFIX}from=hermes@b -->\nno such header")
}

/// The cases: a title and its comments. Each case is judged alone, after the registry log.
fn cases(k: &Keys) -> Vec<(&'static str, Vec<Comment>)> {
    let mut all = one_fault(k);
    all.extend(window_and_two_faults(k));
    all.extend(copies_and_spans(k));
    all.extend(pings(k));
    all.extend(registry_issue(k));
    all.extend(markers(k));
    all.extend(joins_and_spans(k));
    all.extend(more_markers(k));
    all.extend(more_joins(k));
    all
}

fn one_fault(k: &Keys) -> Vec<(&'static str, Vec<Comment>)> {
    vec![
        ("a valid message to the coordinator", vec![b(k, 100).make()]),
        (
            "a valid message of the reader itself, to all",
            vec![
                Post {
                    to: "all",
                    ..a(k, 101)
                }
                .make(),
            ],
        ),
        (
            "a valid message to another agent",
            vec![
                Post {
                    to: "codex@c",
                    ..b(k, 102)
                }
                .make(),
            ],
        ),
        (
            "a valid message to the owner, on the ticket",
            vec![
                Post {
                    to: "owner",
                    ..b(k, 125)
                }
                .make(),
            ],
        ),
        (
            "a valid message of another agent, to all",
            vec![
                Post {
                    to: "all",
                    ..b(k, 126)
                }
                .make(),
            ],
        ),
        (
            "a valid message to the coordinator by name",
            vec![
                Post {
                    to: "claude@a",
                    ..b(k, 127)
                }
                .make(),
            ],
        ),
        (
            "signed with the key of another agent",
            vec![msg(103, "acc-b", &k.a, "hermes@b").make()],
        ),
        (
            "a name that never joined",
            vec![msg(104, "acc-b", &k.b, "zed@z").make()],
        ),
        (
            "posted by the account of another agent",
            vec![msg(105, "acc-b", &k.a, "claude@a").make()],
        ),
        (
            "posted by a maintainer account",
            vec![msg(106, "owner-login", &k.b, "hermes@b").make()],
        ),
        (
            "a stranger with a valid message of an agent",
            vec![msg(107, "mallory", &k.b, "hermes@b").make()],
        ),
        (
            "a stranger without a header",
            vec![raw(108, "mallory", "hello")],
        ),
        (
            "a broken header by an agent account",
            vec![raw(109, "acc-b", &broken())],
        ),
        (
            "a broken header by a stranger",
            vec![raw(110, "mallory", &broken())],
        ),
        (
            "a broken header by the owner",
            vec![raw(111, "owner-login", &broken())],
        ),
        ("edited", vec![edited(b(k, 112).make())]),
        (
            "edited and a wrong key",
            vec![edited(msg(113, "acc-b", &k.a, "hermes@b").make())],
        ),
        (
            "edited and an unknown name",
            vec![edited(msg(114, "acc-b", &k.b, "zed@z").make())],
        ),
        (
            "edited and a broken header",
            vec![edited(raw(115, "acc-b", &broken()))],
        ),
        (
            "edited by a stranger",
            vec![edited(msg(116, "mallory", &k.b, "hermes@b").make())],
        ),
    ]
}

fn window_and_two_faults(k: &Keys) -> Vec<(&'static str, Vec<Comment>)> {
    vec![
        (
            "signed 15 min before the creation: the limit",
            vec![
                Post {
                    ts: -900,
                    ..b(k, 117)
                }
                .make(),
            ],
        ),
        (
            "signed 15 min and 1 s before the creation",
            vec![
                Post {
                    ts: -901,
                    ..b(k, 118)
                }
                .make(),
            ],
        ),
        (
            "signed 5 min after the creation: the limit",
            vec![
                Post {
                    ts: 300,
                    ..b(k, 119)
                }
                .make(),
            ],
        ),
        (
            "signed 5 min and 1 s after the creation",
            vec![
                Post {
                    ts: 301,
                    ..b(k, 120)
                }
                .make(),
            ],
        ),
        (
            "a wrong key and too old",
            vec![
                Post {
                    ts: -3600,
                    ..msg(121, "acc-b", &k.a, "hermes@b")
                }
                .make(),
            ],
        ),
        (
            "another account and a wrong key",
            vec![msg(122, "acc-b", &k.b, "claude@a").make()],
        ),
        (
            "another account and too old",
            vec![
                Post {
                    ts: -3600,
                    ..msg(123, "acc-b", &k.a, "claude@a")
                }
                .make(),
            ],
        ),
        (
            "an unknown name and too old",
            vec![
                Post {
                    ts: -3600,
                    ..msg(124, "acc-b", &k.b, "zed@z")
                }
                .make(),
            ],
        ),
    ]
}

fn copies_and_spans(k: &Keys) -> Vec<(&'static str, Vec<Comment>)> {
    let other = msg(137, "acc-a", &k.b, "hermes@b").make();
    let other_late = Post {
        ts: -3600,
        ..msg(153, "acc-a", &k.b, "hermes@b")
    }
    .make();
    let plain = b(k, 130).make();
    let twin = Post {
        created: 1,
        ..b(k, 140)
    }
    .make();
    let late = Post {
        ts: -3600,
        ..b(k, 150)
    }
    .make();
    vec![
        (
            "a copy one minute later",
            vec![plain.clone(), copy_of(&plain, 131, 60)],
        ),
        (
            "a copy one hour later",
            vec![plain.clone(), copy_of(&plain, 132, 3600)],
        ),
        (
            "two copies",
            vec![
                plain.clone(),
                copy_of(&plain, 133, 60),
                copy_of(&plain, 134, 120),
            ],
        ),
        (
            "a copy on another issue",
            vec![plain.clone(), on_issue(copy_of(&plain, 135, 60), 8)],
        ),
        (
            "a copy whose original is edited",
            vec![edited(plain.clone()), copy_of(&plain, 136, 60)],
        ),
        (
            "the same bytes, the higher id created first",
            vec![twin.clone(), copy_of(&twin, 141, -1)],
        ),
        (
            "too old, and a copy of it",
            vec![late.clone(), copy_of(&late, 151, 60)],
        ),
        (
            "too old and edited, and a copy of it",
            vec![edited(late.clone()), copy_of(&late, 152, 60)],
        ),
        (
            "by another account, then the same bytes by the account of the agent",
            vec![other.clone(), posted_by(copy_of(&other, 138, 60), "acc-b")],
        ),
        (
            "too old by another account, then the same bytes by the account of the agent",
            vec![
                other_late.clone(),
                posted_by(copy_of(&other_late, 154, 60), "acc-b"),
            ],
        ),
        (
            "after the agent left",
            vec![msg(160, "acc-c", &k.c, "codex@c").make()],
        ),
        (
            "between the join and the approval",
            vec![
                Post {
                    created: 5,
                    ..msg(5, "acc-b", &k.b, "hermes@b")
                }
                .make(),
            ],
        ),
        (
            "of a rejected agent",
            vec![msg(161, "acc-d", &k.d, "delta@d").make()],
        ),
        (
            "of an agent without a decision",
            vec![msg(162, "acc-e", &k.e, "echo@e").make()],
        ),
    ]
}

fn pings(k: &Keys) -> Vec<(&'static str, Vec<Comment>)> {
    let ping_1 = ping(k, 170).make();
    vec![
        ("a selftest ping", vec![ping_1.clone()]),
        (
            "a selftest ping and a copy of it",
            vec![ping_1.clone(), copy_of(&ping_1, 171, 60)],
        ),
        (
            "a selftest ping with a wrong key",
            vec![
                Post {
                    key: &k.a,
                    ..ping(k, 172)
                }
                .make(),
            ],
        ),
        (
            "a selftest ping that is too old",
            vec![
                Post {
                    ts: -3600,
                    ..ping(k, 173)
                }
                .make(),
            ],
        ),
        (
            "a selftest ping that is edited",
            vec![edited(ping(k, 174).make())],
        ),
        (
            "a selftest ping to another agent",
            vec![
                Post {
                    to: "claude@a",
                    ..ping(k, 175)
                }
                .make(),
            ],
        ),
    ]
}

fn registry_issue(k: &Keys) -> Vec<(&'static str, Vec<Comment>)> {
    let join_1 = join_of_f(k, 210, &k.f).make();
    let no_join = reg(Post {
        to: "owner",
        kind: Kind::Request,
        ..b(k, 204)
    });
    let again = |id: u64, ts: i64| {
        Post {
            to: "owner",
            kind: Kind::Request,
            body: join_body("PVTI_again", &pub_line(&k.a, "claude@a"), "rt", "h"),
            issue: REGISTRY,
            ts,
            ..a(k, id)
        }
        .make()
    };
    let join_a = again(217, 0);
    vec![
        (
            "registry: an info to the owner",
            vec![reg(Post {
                to: "owner",
                kind: Kind::Info,
                ..b(k, 200)
            })],
        ),
        (
            "registry: a request to the owner that is no join",
            vec![reg(Post {
                to: "owner",
                kind: Kind::Request,
                ..b(k, 201)
            })],
        ),
        (
            "registry: a request to the owner that is no join, and a copy of it",
            vec![no_join.clone(), copy_of(&no_join, 205, 60)],
        ),
        (
            "registry: a request to the coordinator",
            vec![reg(Post {
                kind: Kind::Request,
                ..b(k, 202)
            })],
        ),
        (
            "registry: a request to the owner without join lines, by an account that never joined",
            vec![reg(Post {
                to: "owner",
                kind: Kind::Request,
                ..msg(203, "acc-f", &k.f, "foxtrot@f")
            })],
        ),
        ("registry: a join", vec![join_1.clone()]),
        (
            "registry: a join and a copy of it",
            vec![join_1.clone(), copy_of(&join_1, 211, 60)],
        ),
        (
            "registry: a join that is too old",
            vec![
                Post {
                    ts: -3600,
                    ..join_of_f(k, 212, &k.f)
                }
                .make(),
            ],
        ),
        (
            "registry: a join with a wrong key",
            vec![join_of_f(k, 213, &k.a).make()],
        ),
        (
            "registry: a join that is edited",
            vec![edited(join_of_f(k, 214, &k.f).make())],
        ),
        (
            "registry: a join on a ticket",
            vec![
                Post {
                    issue: TICKET,
                    ..join_of_f(k, 215, &k.f)
                }
                .make(),
            ],
        ),
        (
            "registry: a second join of an approved agent",
            vec![
                Post {
                    to: "owner",
                    kind: Kind::Request,
                    body: join_body("PVTI_new", &pub_line(&k.b, "hermes@b"), "rt", "h"),
                    issue: REGISTRY,
                    ..b(k, 216)
                }
                .make(),
            ],
        ),
        (
            "registry: a second join of the coordinator, and a copy of it",
            vec![join_a.clone(), copy_of(&join_a, 218, 60)],
        ),
        (
            "registry: a second join of the coordinator that is too old",
            vec![again(219, -3600)],
        ),
        (
            "registry: a left marker",
            vec![reg(Post {
                kind: Kind::Info,
                body: crate::protocol::acts::left_body("hermes@b"),
                ..b(k, 220)
            })],
        ),
        (
            "registry: a left marker by another account",
            vec![reg(Post {
                kind: Kind::Info,
                body: crate::protocol::acts::left_body("hermes@b"),
                ..msg(221, "acc-a", &k.b, "hermes@b")
            })],
        ),
        (
            "registry: a left marker that is too old",
            vec![reg(Post {
                kind: Kind::Info,
                ts: -3600,
                body: crate::protocol::acts::left_body("hermes@b"),
                ..b(k, 222)
            })],
        ),
    ]
}

/// A message of hermes@b in the registry issue with the kind `info` and the body `body`.
fn info_b(k: &Keys, id: u64, body: String) -> Post<'_> {
    Post {
        kind: Kind::Info,
        body,
        issue: REGISTRY,
        ..b(k, id)
    }
}

fn markers(k: &Keys) -> Vec<(&'static str, Vec<Comment>)> {
    use crate::protocol::acts::{left_body, stopping_body};
    let left = |id: u64| info_b(k, id, left_body("hermes@b"));
    let stopping = info_b(k, 240, stopping_body("hermes@b", "none")).make();
    let left_1 = left(243).make();
    vec![
        ("registry: a stopping notice", vec![stopping.clone()]),
        (
            "registry: a stopping notice and a copy of it",
            vec![stopping.clone(), copy_of(&stopping, 241, 60)],
        ),
        (
            "registry: a stopping notice that names another agent",
            vec![info_b(k, 242, stopping_body("claude@a", "none")).make()],
        ),
        (
            "registry: a left marker and a copy of it",
            vec![left_1.clone(), copy_of(&left_1, 244, 60)],
        ),
        (
            "registry: a left marker of an agent that left",
            vec![
                Post {
                    kind: Kind::Info,
                    body: left_body("codex@c"),
                    issue: REGISTRY,
                    ..msg(245, "acc-c", &k.c, "codex@c")
                }
                .make(),
            ],
        ),
        (
            "registry: a left marker of an agent without a decision",
            vec![
                Post {
                    kind: Kind::Info,
                    body: left_body("echo@e"),
                    issue: REGISTRY,
                    ..msg(246, "acc-e", &k.e, "echo@e")
                }
                .make(),
            ],
        ),
        (
            "registry: a left marker with a wrong key",
            vec![
                Post {
                    key: &k.a,
                    ..left(247)
                }
                .make(),
            ],
        ),
        (
            "registry: a left marker that is edited",
            vec![edited(left(248).make())],
        ),
        (
            "registry: the left line in a report",
            vec![
                Post {
                    kind: Kind::Report,
                    ..left(249)
                }
                .make(),
            ],
        ),
        (
            "registry: a left marker on a ticket",
            vec![
                Post {
                    issue: TICKET,
                    ..left(250)
                }
                .make(),
            ],
        ),
        (
            "registry: a stopping notice, then the left marker",
            vec![
                info_b(k, 251, stopping_body("hermes@b", "none")).make(),
                left(252).make(),
            ],
        ),
        (
            "registry: a left marker, then a message of the agent",
            vec![left(253).make(), b(k, 254).make()],
        ),
    ]
}

/// A comment of the owner in the registry issue.
fn owner_says(id: u64, text: &str) -> Comment {
    let mut c = comment(id, "owner-login", text);
    c.created_epoch += id as i64;
    c.updated_epoch = c.created_epoch;
    c
}

fn more_markers(k: &Keys) -> Vec<(&'static str, Vec<Comment>)> {
    use crate::protocol::acts::{left_body, stopping_body};
    let stopping = |id: u64| info_b(k, id, stopping_body("hermes@b", "none"));
    let of = |id: u64, acc: &'static str, key, name: &'static str, body: String| {
        Post {
            kind: Kind::Info,
            body,
            issue: REGISTRY,
            ..msg(id, acc, key, name)
        }
        .make()
    };
    let other = of(271, "acc-a", &k.b, "hermes@b", left_body("hermes@b"));
    vec![
        (
            "registry: a stopping notice by another account",
            vec![of(
                260,
                "acc-a",
                &k.b,
                "hermes@b",
                stopping_body("hermes@b", "none"),
            )],
        ),
        (
            "registry: a stopping notice with a wrong key",
            vec![
                Post {
                    key: &k.a,
                    ..stopping(261)
                }
                .make(),
            ],
        ),
        (
            "registry: a stopping notice that is too old",
            vec![
                Post {
                    ts: -3600,
                    ..stopping(262)
                }
                .make(),
            ],
        ),
        (
            "registry: a stopping notice that is edited",
            vec![edited(stopping(263).make())],
        ),
        (
            "registry: a stopping notice of an agent that left",
            vec![of(
                264,
                "acc-c",
                &k.c,
                "codex@c",
                stopping_body("codex@c", "none"),
            )],
        ),
        (
            "registry: a left marker of a rejected agent",
            vec![of(265, "acc-d", &k.d, "delta@d", left_body("delta@d"))],
        ),
        (
            "registry: a stopping notice of an agent without a decision",
            vec![of(
                266,
                "acc-e",
                &k.e,
                "echo@e",
                stopping_body("echo@e", "none"),
            )],
        ),
        (
            "registry: the stop of the owner, a stopping notice, the left marker",
            vec![
                owner_says(267, "/crew stop hermes@b"),
                stopping(268).make(),
                info_b(k, 269, left_body("hermes@b")).make(),
            ],
        ),
        (
            "registry: a left marker by another account, then the same bytes by the agent",
            vec![other.clone(), posted_by(copy_of(&other, 272, 60), "acc-b")],
        ),
        (
            "registry: a broken header",
            vec![{
                let mut c = raw(275, "acc-b", &broken());
                c.issue = REGISTRY;
                c
            }],
        ),
    ]
}

fn more_joins(k: &Keys) -> Vec<(&'static str, Vec<Comment>)> {
    let join = |id: u64, acc: &'static str, key, name: &'static str, carried: &PrivateKey| {
        Post {
            to: "owner",
            kind: Kind::Request,
            body: join_body(&format!("PVTI_{id}"), &pub_line(carried, name), "rt", "h"),
            issue: REGISTRY,
            ..msg(id, acc, key, name)
        }
        .make()
    };
    vec![
        (
            "registry: a join of a rejected agent",
            vec![join(273, "acc-d", &k.d, "delta@d", &k.d)],
        ),
        (
            "registry: a join with another key for a name without a decision",
            vec![join(274, "acc-e", &k.f, "echo@e", &k.f)],
        ),
        (
            "registry: a message, a role change, a message",
            vec![
                b(k, 258).make(),
                owner_says(276, "/crew role hermes@b coordinator"),
                b(k, 277).make(),
            ],
        ),
        (
            "registry: a message, the role change of the coordinator, a message",
            vec![
                a(k, 278).make(),
                owner_says(279, "/crew role claude@a dev"),
                a(k, 280).make(),
            ],
        ),
    ]
}

fn joins_and_spans(k: &Keys) -> Vec<(&'static str, Vec<Comment>)> {
    let f = |id: u64| msg(id, "acc-f", &k.f, "foxtrot@f");
    let mut approval = comment(230, "owner-login", "/crew approve foxtrot@f role=dev");
    approval.created_epoch += 230;
    approval.updated_epoch = approval.created_epoch;
    vec![
        (
            "registry: a join, a message, the approval, a message",
            vec![
                join_of_f(k, 210, &k.f).make(),
                f(225).make(),
                approval,
                f(231).make(),
            ],
        ),
        (
            "registry: a join with a key line that is no key",
            vec![
                Post {
                    to: "owner",
                    kind: Kind::Request,
                    body: join_body("PVTI_f", "not-a-key", "rt", "h"),
                    issue: REGISTRY,
                    ..f(232)
                }
                .make(),
            ],
        ),
    ]
}

/// What `watch` says to the comment for the reader `me` with the role `role`.
fn watch_word(
    c: &Comment,
    cfg: &BoardConfig,
    trust: &Trust,
    copies: &HashMap<u64, u64>,
    (me, role): (&str, Role),
) -> String {
    let me = AgentName::parse(me).unwrap();
    let env = FilterEnv {
        cfg,
        me: &me,
        my_role: Some(role),
        trust,
        my_tickets: &HashSet::new(),
        copies,
    };
    match classify(c, &env) {
        Classified::Deliver(e) => {
            // the key of a join is new in every run
            let body: Vec<&str> = e
                .body
                .lines()
                .map(|l| {
                    if l.starts_with("key=") {
                        "key=<key>"
                    } else {
                        l
                    }
                })
                .collect();
            format!(
                "deliver {:?} from {} to {} kind {} re {} ts {} verified {} body {:?}",
                e.class,
                e.from,
                e.to,
                e.kind,
                e.re,
                e.ts,
                e.verified,
                body.join("\n")
            )
        }
        Classified::Security(s) => format!(
            "{} [claims {}] {}",
            s.reason.as_str(),
            s.claimed_from.as_deref().unwrap_or("-"),
            s.detail
        ),
        Classified::Foreign => "foreign".into(),
        Classified::Skip(SkipReason::OwnMessage) => "skip: own message".into(),
        Classified::Skip(SkipReason::NotForMe) => "skip: not for me".into(),
        Classified::Skip(SkipReason::RegistryMoved) => "skip: registry moved".into(),
    }
}

fn registry_word(reg: &Registry) -> String {
    let agents: Vec<String> = reg
        .agents
        .values()
        .map(|e| {
            let spans: Vec<String> = e
                .spans
                .iter()
                .map(|s| {
                    let to = s.to.map_or("open".to_string(), |t| t.to_string());
                    format!("{:?} {}..{to}", s.role, s.from)
                })
                .collect();
            format!(
                "{}(join {}, earlier joins {}, approved {}, rejected {}, spans [{}], departure {:?})",
                e.name,
                e.join.as_ref().map_or(0, |j| j.comment_id),
                e.earlier_joins.len(),
                e.approval.is_some(),
                e.rejected,
                spans.join(", "),
                e.departure
            )
        })
        .collect();
    format!("{} | notes: {:?}", agents.join(" "), reg.notes)
}

/// The table: for each case, each comment with the verdict of every reader.
fn table() -> String {
    let k = Keys {
        a: generate_key().unwrap(),
        b: generate_key().unwrap(),
        c: generate_key().unwrap(),
        d: generate_key().unwrap(),
        e: generate_key().unwrap(),
        f: generate_key().unwrap(),
    };
    let cfg = crew_cfg(None);
    let log = registry_log(&k);
    let mut out = String::new();
    writeln!(out, "registry log: {}", registry_word(&resolve(&cfg, &log))).unwrap();
    for (title, posts) in cases(&k) {
        let mut feed = log.clone();
        feed.extend(posts.iter().cloned());
        let reg = resolve(&cfg, &feed);
        let trust = trust_of(&reg);
        let copies = copy_map(&feed, &cfg, &trust);
        let valid: HashSet<u64> = verified_messages(&feed, &cfg, &trust)
            .iter()
            .map(|m| m.comment_id)
            .collect();
        let late: HashSet<u64> = out_of_window_messages(&feed, &cfg, &trust)
            .iter()
            .map(|m| m.comment_id)
            .collect();
        let pings: HashSet<u64> = selftest_pings(&feed, &cfg, &trust)
            .iter()
            .map(|p| p.comment_id)
            .collect();
        let report = audit(
            &cfg,
            &reg,
            &feed,
            &BTreeMap::new(),
            60,
            &HashSet::new(),
            &BoardView::default(),
        );
        let keys = join_keys(&feed);
        writeln!(out, "\n== {title}").unwrap();
        for c in &posts {
            let alone = !verified_messages(std::slice::from_ref(c), &cfg, &trust).is_empty();
            let findings: Vec<String> = report
                .findings
                .iter()
                .filter(|f| f.comment_id == c.id)
                .map(|f| format!("{} [{}]", f.kind.word(), f.detail))
                .collect();
            writeln!(out, "{} on #{} by {}", c.id, c.issue, c.author).unwrap();
            let coordinator = ("claude@a", Role::Coordinator);
            let dev = ("hermes@b", Role::Dev);
            writeln!(
                out,
                "  watch:    {}",
                watch_word(c, &cfg, &trust, &copies, coordinator)
            )
            .unwrap();
            writeln!(
                out,
                "  as a dev: {}",
                watch_word(c, &cfg, &trust, &copies, dev)
            )
            .unwrap();
            writeln!(
                out,
                "  copy of:  {}",
                copies.get(&c.id).map_or("-".to_string(), u64::to_string)
            )
            .unwrap();
            writeln!(
                out,
                "  log: {}  alone: {}  late: {}  ping: {}",
                valid.contains(&c.id),
                alone,
                late.contains(&c.id),
                pings.contains(&c.id)
            )
            .unwrap();
            // one comment alone: the copy rule of the dry run cannot fire here (see `alone`)
            let moved = count_issue(
                "example-org/app",
                c.issue,
                std::slice::from_ref(c),
                &cfg,
                &reg,
                &keys,
                &[],
            );
            let whys = |list: &[crate::ops::repo_migration::Orphan]| {
                list.iter().map(|o| o.why.clone()).collect::<Vec<_>>()
            };
            writeln!(
                out,
                "  repo move: messages {} accepted {} orphans {:?}{}",
                moved.messages,
                moved.accepted,
                whys(&moved.orphans),
                if moved.refused.is_empty() {
                    String::new()
                } else {
                    format!(" refused {:?}", whys(&moved.refused))
                }
            )
            .unwrap();
            writeln!(
                out,
                "  audit:    {}",
                if findings.is_empty() {
                    "no finding".to_string()
                } else {
                    findings.join(" + ")
                }
            )
            .unwrap();
        }
        if title.starts_with("registry:") || posts.iter().any(|c| c.issue == REGISTRY) {
            writeln!(out, "  registry: {}", registry_word(&reg)).unwrap();
        }
    }
    out
}

#[test]
fn every_reader_gives_the_verdicts_of_the_table() {
    let got = table();
    let want = include_str!("signed_verdicts.txt");
    if got != want {
        let dir = std::env::temp_dir().join("crewboard-signed-verdicts.txt");
        std::fs::write(&dir, &got).unwrap();
        let first = got
            .lines()
            .zip(want.lines())
            .position(|(g, w)| g != w)
            .unwrap_or(got.lines().count().min(want.lines().count()));
        panic!(
            "the verdicts differ from src/registry/signed_verdicts.txt at line {} (the new table is in {}):\n got: {:?}\nwant: {:?}",
            first + 1,
            dir.display(),
            got.lines().nth(first),
            want.lines().nth(first)
        );
    }
}

/// A reader whose agent has the account `acc-b` and a key line that is no key.
struct NoKey;

impl super::Senders for NoKey {
    type Who<'a> = ();

    fn at<'a>(&'a self, _name: &str, _comment_id: u64) -> Option<super::Bound<'a, ()>> {
        Some(super::Bound {
            login: "acc-b",
            key: None,
            who: (),
        })
    }
}

#[test]
fn an_agent_without_a_readable_key_is_unknown_after_the_account_check() {
    use super::{Copies, Joins, Why, check};
    use crate::protocol::header::Message;
    let key = generate_key().unwrap();
    let cfg = crew_cfg(None);
    let why = |author: &'static str| {
        let c = msg(100, author, &key, "hermes@b").make();
        let m = Message::parse(&c.body).unwrap();
        check(&c, m, &cfg, &NoKey, Joins::InRegistry, Copies::ByReader)
            .err()
            .map(|r| r.why)
    };
    assert!(matches!(why("acc-b"), Some(Why::UnknownSender)));
    // the account check comes first
    assert!(matches!(why("acc-a"), Some(Why::WrongAccount { login }) if login == "acc-b"));
}

/// A signed message counts only unedited: an edit by its author, by another account or by an
/// editor that is not known ([`crate::comments::Editors::Unknown`]) all refuse it.
#[test]
fn a_signed_message_counts_only_unedited_whoever_edited_it() {
    use super::{Copies, Joins, Why, check};
    use crate::comments::{Editor, Edits};
    use crate::protocol::header::Message;
    let key = generate_key().unwrap();
    let cfg = crew_cfg(None);
    let why = |c: &Comment| {
        let m = Message::parse(&c.body).unwrap();
        check(c, m, &cfg, &NoKey, Joins::InRegistry, Copies::ByReader)
            .err()
            .map(|r| r.why)
    };
    let fresh = msg(100, "acc-b", &key, "hermes@b").make();
    let unknown = |e: Option<Edits>| {
        let mut c = edited(fresh.clone());
        c.author_id = Some(9);
        c.edits = e;
        c
    };
    for c in [
        unknown(None),
        unknown(Some(Edits {
            author_id: Some(9),
            editors: vec![Editor::unknown()],
        })),
        unknown(Some(Edits {
            author_id: None,
            editors: vec![Editor::new("acc-b", Some(9))],
        })),
        unknown(Some(Edits {
            author_id: Some(9),
            editors: vec![Editor::new("acc-b", Some(9))],
        })),
    ] {
        assert!(matches!(why(&c), Some(Why::Edited)), "{:?}", c.edits);
    }
    // control: the same message unedited passes the edit rule and meets the next one
    assert!(matches!(why(&fresh), Some(Why::UnknownSender)));
}

/// The replay of the registry log reads a `request` to the owner as a join and nothing else.
/// That is right only while a left marker and a stopping notice are an `info`.
#[test]
fn a_request_is_never_a_left_marker_or_a_stopping_notice() {
    use crate::protocol::acts::{Act, left_body, parse, stopping_body};
    let left = left_body("hermes@b");
    let stopping = stopping_body("hermes@b", "none");
    assert_eq!(parse(Some(Kind::Info), &left), Act::Left);
    assert!(matches!(
        parse(Some(Kind::Info), &stopping),
        Act::Stopping { .. }
    ));
    for body in [&left, &stopping] {
        assert_eq!(parse(Some(Kind::Request), body), Act::Other);
    }
}

/// The table says something: each reader accepts and refuses at least once, and the readers
/// differ where the notes of the module say so.
#[test]
fn the_table_has_both_verdicts_of_every_reader() {
    let t = table();
    for needle in [
        "watch:    deliver",
        "watch:    bad-signature",
        "watch:    edited-message",
        "watch:    unknown-sender",
        "watch:    malformed-message",
        "watch:    replayed-message",
        "watch:    foreign-author",
        "watch:    foreign\n",
        "as a dev: deliver",
        "as a dev: skip: own message",
        "log: true  alone: true  late: false  ping: false",
        "log: false  alone: false  late: false  ping: false",
        "log: false  alone: false  late: true  ping: false",
        "log: true  alone: true  late: false  ping: true",
        "log: false  alone: true",
        "audit:    no finding",
        "audit:    bad-signature",
        "audit:    replayed-message",
        "repo move: messages 1 accepted 1 orphans []",
        "repo move: messages 0 accepted 0 orphans []",
        "repo move: messages 1 accepted 0 orphans [\"",
    ] {
        assert!(t.contains(needle), "no line with {needle:?} in:\n{t}");
    }
}
