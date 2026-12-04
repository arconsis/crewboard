//! The first tests on the memory backend: the rules of `crate::board::Board` over a store. A
//! refused write sends nothing to the store, and the store gets exactly the write that the rule
//! allows. The memory backend logs every call, so "nothing was sent" is a fact of the test.

use super::memory::MemoryBackend;
use crate::base::BackendError;
use crate::base::fields::Field;
use crate::base::{Actor, Role};
use crate::board::{Board, FieldValue, ItemId, ItemRef};
use crate::error::CbError;
use crate::rules::fields::WriteCtx;
use crate::rules::lifecycle::State;
use crate::rules::options::DesiredOption;
use crate::rules::status::Status;

const COORDINATOR: Actor = Actor::Agent(Role::Coordinator);
const DEV: Actor = Actor::Agent(Role::Dev);

/// A board with the fields of a crew, one ticket and one agent item.
fn crew_board() -> (MemoryBackend, Board, ItemId, ItemId) {
    let m = MemoryBackend::new("crew-bot", 5);
    m.board_seed(
        "example-org",
        7,
        &[
            ("Kind", "SINGLE_SELECT", &["Work", "Agent"]),
            (
                "Status",
                "SINGLE_SELECT",
                &[
                    "Backlog",
                    "Ready",
                    "In Progress",
                    "Review",
                    "Blocked",
                    "Done",
                ],
            ),
            ("Agent", "SINGLE_SELECT", &["dev-a@host-a"]),
            ("Gate", "TEXT", &[]),
            ("Evidence", "TEXT", &[]),
            (
                "State",
                "SINGLE_SELECT",
                &[
                    "requested",
                    "approved",
                    "active",
                    "paused",
                    "draining",
                    "left",
                ],
            ),
            ("Heartbeat", "TEXT", &[]),
        ],
    );
    let ticket = m.item_seed(&[("Kind", "Work"), ("Status", "Ready")]);
    let agent = m.item_seed(&[("Kind", "Agent"), ("State", "requested")]);
    let board = Board::load(&m, "example-org", 7).unwrap();
    (m, board, ticket, agent)
}

/// The rule id of a refusal; panics for another error.
fn rule(e: CbError) -> String {
    match e {
        CbError::Refused(r) => r.rule.to_string(),
        other => panic!("expected a refusal, got {other}"),
    }
}

#[test]
fn a_write_by_the_wrong_writer_sends_nothing() {
    let (m, board, ticket, agent) = crew_board();
    // Gate: the coordinator or the owner, never a dev agent
    let e = board
        .write(
            &m,
            ItemRef::work(&ticket),
            Field::Gate,
            FieldValue::Text("cargo test"),
            &WriteCtx::by(DEV),
        )
        .unwrap_err();
    assert_eq!(rule(e), "field-wrong-writer");
    // Heartbeat: only the agent itself, never the owner
    let e = board
        .write(
            &m,
            ItemRef::agent(&agent),
            Field::Heartbeat,
            FieldValue::Text("1"),
            &WriteCtx::by(Actor::Owner),
        )
        .unwrap_err();
    assert_eq!(rule(e), "field-wrong-writer");
    // Status: only through its transition table
    let e = board
        .write(
            &m,
            ItemRef::work(&ticket),
            Field::Status,
            FieldValue::Option("Done"),
            &WriteCtx::by(Actor::Owner),
        )
        .unwrap_err();
    assert_eq!(rule(e), "use-transition");
    assert!(m.writes().is_empty(), "{:?}", m.writes());
    assert_eq!(m.item_fields(&ticket).get("Gate"), None);
}

#[test]
fn an_allowed_write_sends_exactly_that_value() {
    let (m, board, ticket, _) = crew_board();
    board
        .write(
            &m,
            ItemRef::work(&ticket),
            Field::Gate,
            FieldValue::Text("cargo test"),
            &WriteCtx::by(COORDINATOR),
        )
        .unwrap();
    assert_eq!(m.writes().len(), 1);
    assert_eq!(
        m.item_fields(&ticket).get("Gate").map(String::as_str),
        Some("cargo test")
    );
    // the read by id gives the value back
    let snap = board.read_item(&m, &ticket).unwrap();
    assert_eq!(snap.get(Field::Gate), Some("cargo test"));
    // a clear takes it away
    board
        .write(
            &m,
            ItemRef::work(&ticket),
            Field::Gate,
            FieldValue::Clear,
            &WriteCtx::by(Actor::Owner),
        )
        .unwrap();
    assert_eq!(board.read_item(&m, &ticket).unwrap().get(Field::Gate), None);
}

#[test]
fn a_text_over_the_limit_is_refused_before_any_request() {
    let (m, board, ticket, _) = crew_board();
    let at = ItemRef::work(&ticket);
    let who = WriteCtx::by(COORDINATOR);
    let long = "a".repeat(1025);
    let e = board
        .write(&m, at, Field::Gate, FieldValue::Text(&long), &who)
        .unwrap_err();
    assert_eq!(rule(e), "text-field-too-long");
    assert!(m.writes().is_empty());
    // the limit itself passes
    let exact = "a".repeat(1024);
    board
        .write(&m, at, Field::Gate, FieldValue::Text(&exact), &who)
        .unwrap();
    assert_eq!(m.writes().len(), 1);
}

#[test]
fn a_transition_writes_the_option_by_its_id() {
    let (m, board, ticket, agent) = crew_board();
    board.write_status(&m, &ticket, Status::InProgress).unwrap();
    board.write_state(&m, &agent, State::Approved).unwrap();
    let w = m.writes();
    assert_eq!(w.len(), 2, "{w:?}");
    // the store got the option id, not the name
    assert!(w[0].contains("OptionId(\"F1o2\")"), "{w:?}");
    assert_eq!(
        board.read_item(&m, &ticket).unwrap().get(Field::Status),
        Some("In Progress")
    );
    assert_eq!(
        board.read_item(&m, &agent).unwrap().get(Field::State),
        Some("approved")
    );
    // a board without the option: refused by name, nothing sent
    let e = board
        .write_status(&m, &ticket, Status::Dropped)
        .unwrap_err();
    assert_eq!(rule(e), "option-missing");
    assert_eq!(m.writes().len(), 2);
}

#[test]
fn the_number_field_is_made_once_and_a_field_of_another_type_is_refused() {
    let (m, mut board, ticket, _) = crew_board();
    assert!(board.ensure_number_field(&m, Field::Order).unwrap());
    assert!(!board.ensure_number_field(&m, Field::Order).unwrap());
    assert_eq!(
        m.writes()
            .iter()
            .filter(|w| w.starts_with("board_add_number_field"))
            .count(),
        1
    );
    board
        .write(
            &m,
            ItemRef::work(&ticket),
            Field::Order,
            FieldValue::Number(3),
            &WriteCtx::by(COORDINATOR),
        )
        .unwrap();
    assert_eq!(
        board.read_item(&m, &ticket).unwrap().get(Field::Order),
        Some("3")
    );
    // Gate is a text field: it is no number field
    let e = board.ensure_number_field(&m, Field::Gate).unwrap_err();
    assert_eq!(rule(e), "field-type-mismatch");
}

#[test]
fn an_option_write_keeps_every_id_even_of_a_list_without_it() {
    let (m, mut board, _, _) = crew_board();
    let before = m.options_of("Agent");
    let mut desired: Vec<DesiredOption> = before
        .iter()
        .map(|o| DesiredOption {
            id: Some(o.id.clone()),
            name: o.name.clone(),
        })
        .collect();
    desired.push(DesiredOption {
        id: None,
        name: "dev-b@host-b".into(),
    });
    let after = board.write_options(&m, Field::Agent, &desired).unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(after[0].id, before[0].id, "the earlier id is kept");
    assert_eq!(board.field(Field::Agent).unwrap().options, after);
    // a list that was planned without the earlier ids (an older read, or a second writer):
    // the writer carries them, so the write cannot delete an option that a ticket names
    let older = vec![DesiredOption {
        id: None,
        name: "dev-c@host-c".into(),
    }];
    let now = board.write_options(&m, Field::Agent, &older).unwrap();
    let ids: Vec<&str> = now.iter().map(|o| o.id.as_str()).collect();
    assert!(ids.contains(&after[0].id.as_str()), "{ids:?}");
    assert!(ids.contains(&after[1].id.as_str()), "{ids:?}");
    assert_eq!(now.len(), 3);
    assert_eq!(m.options_of("Agent"), now);
}

#[test]
fn an_error_of_the_store_is_the_error_of_the_write() {
    let (m, board, ticket, _) = crew_board();
    m.fail_on(
        "board_write",
        BackendError::Network("connection reset".into()),
    );
    let e = board
        .write(
            &m,
            ItemRef::work(&ticket),
            Field::Gate,
            FieldValue::Text("x"),
            &WriteCtx::by(COORDINATOR),
        )
        .unwrap_err();
    assert!(e.to_string().contains("connection reset"), "{e}");
    assert_eq!(m.item_fields(&ticket).get("Gate"), None);
    // an item that is not on the board
    let gone = ItemId::from("PVTI_gone");
    let e = board.read_item(&m, &gone).unwrap_err();
    assert!(e.to_string().contains("not found on the board"), "{e}");
}

#[test]
fn a_removed_option_clears_the_value_and_a_kept_one_stays() {
    let (m, mut board, ticket, _) = crew_board();
    board
        .write(
            &m,
            ItemRef::work(&ticket),
            Field::Agent,
            FieldValue::Option("dev-a@host-a"),
            &WriteCtx::by(COORDINATOR),
        )
        .unwrap();
    let old = m.options_of("Agent")[0].id.clone();
    // add an option: the value of the ticket stays, by its id
    let mut desired: Vec<DesiredOption> = vec![DesiredOption {
        id: Some(old.clone()),
        name: "dev-a@host-a".into(),
    }];
    desired.push(DesiredOption {
        id: None,
        name: "dev-b@host-b".into(),
    });
    board.write_options(&m, Field::Agent, &desired).unwrap();
    assert_eq!(
        board.read_item(&m, &ticket).unwrap().get(Field::Agent),
        Some("dev-a@host-a")
    );
    // remove it: the item has no value for the field any more, as on GitHub
    let keep: Vec<DesiredOption> = m
        .options_of("Agent")
        .into_iter()
        .filter(|o| o.id != old)
        .map(|o| DesiredOption {
            id: Some(o.id),
            name: o.name,
        })
        .collect();
    board
        .write_options_removing(&m, Field::Agent, &keep, std::slice::from_ref(&old))
        .unwrap();
    assert_eq!(
        board.read_item(&m, &ticket).unwrap().get(Field::Agent),
        None
    );
    // the read of the items by id fails for an unknown id; the tolerant read gives none
    let gone = ItemId::from("PVTI_gone");
    assert!(board.read_items(&m, std::slice::from_ref(&gone)).is_err());
    assert_eq!(board.read_items_tolerant(&m, &[gone]).unwrap(), vec![None]);
}
