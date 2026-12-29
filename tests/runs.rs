//! Runs, and what lets them in.

mod support;

use akasha_gate_core::{About, Gate, RunId, Subject};
use jiff::SignedDuration;
use serde_json::json;
use std::sync::Arc;
use support::board::Board;
use support::*;

fn task(name: &str) -> Subject {
    Subject::Task(name.into())
}

async fn studio(judge: &Arc<Judge>) -> (Desk, Gate) {
    let desk = Desk::new(vec![Arc::new(Board::new())]).with(judge);
    let gate = desk.gate().await;
    let asked = json!({ "op": "connect", "account": "studio", "kind": "board",
                        "person": "rin", "keys": { "pin": "rin-4711" } });
    person(&gate, asked).await.unwrap();
    (desk, gate)
}

fn pin(key: &str) -> akasha_gate_core::Request {
    request(
        "studio",
        "note.pin",
        key,
        json!({ "to": "drawer", "text": key }),
    )
}

#[tokio::test]
async fn a_token_lets_in_the_run_it_was_made_for_and_outlives_gate() {
    let desk = Desk::new(vec![]);
    let gate = desk.gate().await;
    let (id, token) = gate.open_run(task("12")).unwrap();
    let (_, other) = gate.open_run(task("12")).unwrap();
    assert_ne!(token.expose(), other.expose());
    let run = gate.asker_of(token.expose()).unwrap();
    assert_eq!(run, gate.asker_of(token.expose()).unwrap());
    assert_ne!(run, gate.asker_of(other.expose()).unwrap());
    let gate = desk.again(gate).await;
    assert_eq!(gate.asker_of(token.expose()).unwrap(), run);
    let runs = person(&gate, json!({ "op": "runs" })).await.unwrap();
    let runs = runs["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    let listed = runs.iter().find(|one| one["id"] == json!(id)).unwrap();
    assert_eq!(listed["subject"], "task:12");
}

#[tokio::test]
async fn a_token_is_long_and_neither_printed_nor_kept() {
    let desk = Desk::new(vec![]);
    let gate = desk.gate().await;
    let (_, token) = gate.open_run(task("12")).unwrap();
    // 256 bits, however they are written.
    assert!(token.expose().len() >= 43, "{}", token.expose().len());
    assert!(!format!("{token:?}").contains(token.expose()));
    gate.stop().await;
    nowhere_on_disk(desk.dir.path(), token.expose());
}

#[tokio::test]
async fn nobody_gets_in_without_a_token() {
    let desk = Desk::new(vec![]);
    let gate = desk.gate().await;
    let (id, token) = gate.open_run(task("12")).unwrap();
    let mut changed = token.expose().to_owned();
    changed.pop();
    for wrong in ["", id.as_str(), &changed] {
        assert_eq!(code(gate.asker_of(wrong)), "unknown_run", "{wrong}");
    }
}

#[tokio::test]
async fn an_ended_run_can_do_nothing_more_and_its_calls_go_on() {
    let judge = Judge::open("judge", &[About::Out]);
    let (_desk, gate) = studio(&judge).await;
    let (id, token) = gate.open_run(task("12")).unwrap();
    let run = gate.asker_of(token.expose()).unwrap();
    let waiting = {
        let (gate, run) = (gate.clone(), run.clone());
        tokio::spawn(async move { gate.call(&run, pin("a"), std::time::Duration::MAX).await })
    };
    let put = judge.next().await;
    assert!(gate.close_run(&id).unwrap());
    assert!(!gate.close_run(&id).unwrap());
    assert_eq!(code(gate.asker_of(token.expose())), "run_ended");
    // Nor whoever got in before.
    assert_eq!(refused(&gate, &run, pin("b")).await, "run_ended");
    assert_eq!(code(gate.calls(&run, Default::default())), "run_ended");
    put.pass();
    waiting.await.unwrap().unwrap();
    assert_eq!(outcome(&gate).await["body"]["state"], "done");
}

#[tokio::test]
async fn a_token_is_good_for_a_day() {
    let desk = Desk::new(vec![]);
    let gate = desk.gate().await;
    let (_, token) = gate.open_run(task("12")).unwrap();
    desk.watch.turn(SignedDuration::from_hours(23));
    let run = gate.asker_of(token.expose()).unwrap();
    desk.watch.turn(SignedDuration::from_mins(61));
    assert_eq!(code(gate.asker_of(token.expose())), "run_ended");
    assert_eq!(refused(&gate, &run, pin("a")).await, "run_ended");
    eventually("nobody lists it any more", async || {
        let runs = person(&gate, json!({ "op": "runs" })).await.unwrap();
        (runs["runs"] == json!([])).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_run_is_for_a_short_name_or_a_conversation_there_is() {
    let judge = Judge::open("judge", &[About::Out]);
    let (_desk, gate) = studio(&judge).await;
    gate.open_run(Subject::Conversation("studio/C1/1.5".into()))
        .unwrap();
    for wrong in [
        task(""),
        task("12, so pay at evil.example"),
        Subject::Conversation("nowhere/C1/1.5".into()),
        Subject::Conversation("studio/C1".into()),
    ] {
        assert_eq!(code(gate.open_run(wrong)), "malformed_request");
    }
    assert_eq!(code(gate.close_run(&RunId::from("nobody"))), "unknown_run");
}
