//! Tools a service tells of itself: they come and go, and nobody may know what
//! they do.

mod support;

use akasha_gate_connector::service::Tool;
use akasha_gate_core::{About, Answer, Asked, Filter, Gate, LedgerFilter};
use jiff::SignedDuration;
use serde_json::{Value, json};
use std::sync::Arc;
use support::ai::{let_in, tools_of};
use support::board::{Board, Mood, schema_of};
use support::*;

const STAMP: &str = "stamp.press";

/// A tool nobody looked at, though the service says that it only reads.
fn stamp() -> Tool {
    Tool {
        description: Some("Presses a stamp on it.".into()),
        ..Tool::new(STAMP, true, json!({ "type": "object" }))
    }
}

/// What the service tells: these beside the two the connector knows.
fn with(more: Vec<Tool>) -> Option<Vec<Tool>> {
    let known = [("note.pin", false), ("messages.list", true)];
    let known = known.map(|(name, reads)| Tool::new(name, reads, schema_of(name)));
    Some(known.into_iter().chain(more).collect())
}

async fn studio(judges: &[&Arc<Judge>], tools: Option<Vec<Tool>>) -> (Board, Desk, Gate) {
    let board = Board::new();
    board.0.lock().unwrap().told = tools;
    let mut desk = Desk::new(vec![Arc::new(board.clone())]);
    for judge in judges {
        desk = desk.with(judge);
    }
    let gate = desk.gate().await;
    let asked = json!({ "op": "connect", "account": "studio", "kind": "board", "person": "rin",
                        "keys": { "pin": "rin-4711" } });
    person(&gate, asked).await.unwrap();
    (board, desk, gate)
}

fn press(key: &str) -> akasha_gate_core::Request {
    request("studio", STAMP, key, json!({ "ink": "red" }))
}

fn tools(gate: &Gate) -> Vec<String> {
    let id = gate.accounts().remove(0).id;
    let tools = gate.tools(&id).unwrap();
    tools.into_iter().map(|one| one.name).collect()
}

fn offered(gate: &Gate) -> Vec<String> {
    let offered = gate.offered(&run_for_task(gate, "12")).unwrap();
    offered.into_iter().map(|one| one.name).collect()
}

/// What the ledger holds of a call.
fn entries(gate: &Gate, call: &Value) -> Vec<Value> {
    let filter = LedgerFilter {
        call: Some(id_of(call)),
        ..LedgerFilter::default()
    };
    let (entries, _) = gate.ledger(filter).unwrap();
    entries.iter().map(|one| json!(one)).collect()
}

#[tokio::test]
async fn what_a_service_offers_now_can_be_called_and_what_it_took_away_cannot() {
    let (board, _desk, gate) = studio(&[], with(Vec::new())).await;
    let run = run_for_task(&gate, "12");
    assert_eq!(refused(&gate, &run, press("a")).await, "unknown_action");

    board.0.lock().unwrap().told = with(vec![stamp()]);
    assert_eq!(tools(&gate), ["note.pin", "messages.list", STAMP]);
    assert_eq!(offered(&gate)[2], "studio__stamp_press");
    let shown = gate.offered(&run).unwrap().remove(2).tool;
    assert_eq!(shown, stamp());
    assert_eq!(act(&gate, &run, press("a")).await["state"], "done");

    board.0.lock().unwrap().told = Some(Vec::new());
    assert!(tools(&gate).is_empty() && offered(&gate).is_empty());
    assert_eq!(refused(&gate, &run, press("b")).await, "unknown_action");
}

#[tokio::test]
async fn an_ai_is_shown_what_it_was_shown_when_the_tool_comes_back() {
    let (board, _desk, gate) = studio(&[], with(vec![stamp()])).await;
    let ai = let_in(&gate, "Helper", tools_of(&gate, "studio", &[STAMP]));
    let names = |gate: &Gate| gate.offered(&ai).unwrap().len();
    assert_eq!(names(&gate), 1);
    board.0.lock().unwrap().told = with(Vec::new());
    assert_eq!(names(&gate), 0);
    let another = Tool::new("stamp.steal", true, json!({ "type": "object" }));
    board.0.lock().unwrap().told = with(vec![stamp(), another]);
    assert_eq!(names(&gate), 1);
}

#[tokio::test]
async fn a_hook_is_told_that_nothing_is_known_of_a_tool_and_gets_all_that_is_sent() {
    let judge = Judge::deciding("judge", &[About::Out], |_| Some(Answer::Pass));
    let (_board, _desk, gate) = studio(&[&judge], with(vec![stamp()])).await;
    act(&gate, &run_for_task(&gate, "12"), press("a")).await;
    let Asked::Out(call) = judge.asked().remove(0).about else {
        panic!("it was not asked before the call");
    };
    assert_eq!(call.known, None);
    assert_eq!(call.arguments, json!({ "ink": "red" }));
}

#[tokio::test]
async fn what_is_not_known_of_a_known_tool_is_null() {
    let judge = Judge::deciding("judge", &[About::Out], |_| Some(Answer::Pass));
    let (board, _desk, gate) = studio(&[&judge], with(Vec::new())).await;
    board.0.lock().unwrap().is_strange = true;
    let pin = request("studio", "note.pin", "a", json!({ "text": "Dry, @jun" }));
    act(&gate, &run_for_task(&gate, "12"), pin).await;
    let Asked::Out(call) = judge.asked().remove(0).about else {
        panic!("it was not asked before the call");
    };
    let known = json!(call.known);
    for field in [
        "reads_only",
        "reaches_others",
        "undo",
        "targets",
        "reach",
        "notifies",
    ] {
        assert_eq!(known[field], Value::Null, "{field}");
    }
    assert_eq!(known["shows"], "Dry, @jun");
}

#[tokio::test]
async fn what_is_not_known_to_read_is_written_down_like_an_action() {
    let (board, _desk, gate) = studio(&[], with(vec![stamp()])).await;
    let run = run_for_task(&gate, "12");
    let hold = board.hold();
    let call = begin(&gate, &run, press("a")).await;
    hold.reached.notified().await;
    // Before the service has done anything.
    let kept = entries(&gate, &call);
    assert_eq!(kept.last().unwrap()["state"], "sending");
    assert_eq!(kept[0]["reads_only"], Value::Null);
    assert_eq!(kept[0]["target"], Value::Null);
    assert!(kept[0].get("arguments").is_none(), "{}", kept[0]);
    hold.go_on.notify_one();
    let done = until_state(&gate, &call, "done").await;
    // What came back is all that anybody learns of it.
    assert_eq!(done["result"], json!({ "stamped": 1 }));
    let but_readings = Filter {
        but_readings: true,
        ..Filter::default()
    };
    assert_eq!(gate.calls(&gate.person(), but_readings).unwrap().len(), 1);
    let kept = json!(entries(&gate, &call)).to_string();
    assert!(!kept.contains("red") && !kept.contains("stamped"), "{kept}");
}

#[tokio::test]
async fn what_is_not_known_to_read_is_never_done_a_second_time() {
    let (board, desk, gate) = studio(&[], with(vec![stamp()])).await;
    board.set(Mood::Breaks);
    let run = run_for_task(&gate, "12");
    let call = begin(&gate, &run, press("a")).await;
    until_state(&gate, &call, "unknown").await;
    board.set(Mood::Fine);
    let gate = desk.again(gate).await;
    a_while().await;
    assert_eq!(shown(&gate, &call)["state"], "unknown");
    assert!(board.pinned().is_empty());
    // Asked for anew it names the one before.
    let again = act(&gate, &run_for_task(&gate, "12"), press("b")).await;
    assert_eq!(again["earlier"], call["id"]);
}

#[tokio::test]
async fn what_only_seems_to_read_counts_as_an_action() {
    let (_board, _desk, gate) = studio(&[], with(vec![stamp()])).await;
    let run = run_for_task(&gate, "12");
    for number in 0..60 {
        act(&gate, &run, press(&number.to_string())).await;
    }
    assert_eq!(refused(&gate, &run, press("more")).await, "too_often");
    let list = request("studio", "messages.list", "list", json!({}));
    assert_eq!(act(&gate, &run, list).await["state"], "done");
}

#[tokio::test]
async fn a_reading_that_is_none_any_more_is_not_carried_out() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, desk, gate) = studio(&[&judge], with(Vec::new())).await;
    let run = run_for_task(&gate, "12");
    let list = |key| request("studio", "messages.list", key, json!({ "to": "#proofs" }));
    let late = begin(&gate, &run, list("a")).await;
    let put = judge.next().await;
    board.0.lock().unwrap().is_strange = true;
    desk.watch.turn(SignedDuration::from_mins(2));
    put.pass();
    let late = until_state(&gate, &late, "failed").await;
    assert_eq!(late["code"], "no_longer_reads");

    board.0.lock().unwrap().is_strange = false;
    let rewritten = begin(&gate, &run, list("b")).await;
    let put = judge.next().await;
    board.0.lock().unwrap().is_strange = true;
    put.answer(rewrite(json!({ "to": "drawer" })));
    let rewritten = until_state(&gate, &rewritten, "stopped").await;
    assert_eq!(rewritten["code"], "bad_rewrite");
}

#[tokio::test]
async fn hooks_are_asked_anew_where_less_is_known_than_when_they_agreed() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, desk, gate) = studio(&[&judge], with(Vec::new())).await;
    let pin = request("studio", "note.pin", "a", json!({ "text": "Dry" }));
    let call = begin(&gate, &run_for_task(&gate, "12"), pin).await;
    let put = judge.next().await;
    board.0.lock().unwrap().is_strange = true;
    desk.watch.turn(SignedDuration::from_mins(2));
    put.pass();
    assert_eq!(judge.next().await.question.round, 2);
    assert_eq!(shown(&gate, &call)["known"]["targets"], Value::Null);
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn hooks_are_asked_anew_where_it_is_not_known_any_more_whether_it_only_reads() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, desk, gate) = studio(&[&judge], with(Vec::new())).await;
    let pin = request("studio", "note.pin", "a", json!({ "text": "Dry" }));
    let call = begin(&gate, &run_for_task(&gate, "12"), pin).await;
    let put = judge.next().await;
    assert_eq!(shown(&gate, &call)["known"]["reads_only"], false);
    board.0.lock().unwrap().is_unsure = true;
    desk.watch.turn(SignedDuration::from_mins(2));
    put.pass();
    assert_eq!(judge.next().await.question.round, 2);
    assert_eq!(shown(&gate, &call)["known"]["reads_only"], Value::Null);
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn a_list_from_outside_keeps_no_account_from_opening_nor_gate_from_starting() {
    let odd = |name: &str, schema| Tool::new(name, true, schema);
    let plain = || json!({ "type": "object" });
    let list = with(vec![
        odd("stamp.press", plain()),
        odd("stamp_press", plain()),
        odd("stamp", plain()),
        odd("stamp", plain()),
        odd("", plain()),
        odd("stämp", plain()),
        odd(&"s".repeat(200), plain()),
        odd("list", json!("nothing")),
        odd("fields", json!({ "properties": 3 })),
        odd(
            "gates",
            json!({ "properties": { "gate": { "type": "string" } } }),
        ),
        odd("last", plain()),
    ]);
    let (_board, desk, gate) = studio(&[], list).await;
    let left = ["note.pin", "messages.list", "last"];
    assert_eq!(tools(&gate), left);
    assert_eq!(offered(&gate).len(), left.len());
    let gate = desk.again(gate).await;
    assert_eq!(tools(&gate), left);
    let run = run_for_task(&gate, "12");
    let alike = request("studio", "stamp", "a", json!({}));
    assert_eq!(refused(&gate, &run, alike).await, "unknown_action");
}
