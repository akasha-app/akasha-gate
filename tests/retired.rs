//! What becomes of an account whose service Gate has no code for any more.

mod support;

use akasha_gate_core::{About, Gate, Request};
use serde_json::{Value, json};
use std::sync::Arc;
use support::board::Board;
use support::shelf::Shelf;
use support::*;

/// A Gate with a board and a shelf, which hears from the shelf.
async fn house() -> (Shelf, Desk, Gate) {
    house_with(&[]).await
}

async fn house_with(hooks: &[&Arc<Judge>]) -> (Shelf, Desk, Gate) {
    let shelf = Shelf::default();
    let mut desk = Desk::new(vec![Arc::new(shelf.clone()), Arc::new(Board::new())]);
    for hook in hooks {
        desk = desk.with(hook);
    }
    let gate = desk.gate().await;
    let studio = json!({ "account": "studio", "kind": "board", "person": "rin",
                         "keys": { "pin": "rin-4711" } });
    connect_with(&gate, studio).await;
    let rooms = json!({ "account": "shelf", "kind": "shelf", "keys": { "key": "k" } });
    connect_with(&gate, rooms).await;
    eventually("Gate looked", async || (shelf.looks() > 1).then_some(())).await;
    (shelf, desk, gate)
}

async fn connect_with(gate: &Gate, asked: Value) {
    let mut asked = asked;
    asked["op"] = "connect".into();
    person(gate, asked).await.unwrap();
}

/// The next version of Gate, which has no code for the shelf.
async fn without_the_shelf(desk: &mut Desk, gate: Gate) -> Gate {
    gate.stop().await;
    drop(gate);
    desk.connectors.remove(0);
    desk.gate().await
}

fn put(key: &str) -> Request {
    let note = json!({ "in": "press", "text": "printed" });
    request("shelf", "note.put", key, note)
}

async fn works_on_the_board(gate: &Gate) {
    let run = run_for_task(gate, "7");
    let note = json!({ "to": "drawer", "text": "for you" });
    let done = act(gate, &run, request("studio", "note.pin", "a", note)).await;
    assert_eq!(done["state"], "done");
}

#[tokio::test]
async fn gate_starts_and_the_other_accounts_work() {
    let (_shelf, mut desk, gate) = house().await;
    let gate = without_the_shelf(&mut desk, gate).await;
    works_on_the_board(&gate).await;
    let read = read_from(&gate, "shelf", "proof.get", json!({ "in": "press" })).await;
    assert_eq!(read.unwrap_err(), "unknown_account");
}

#[tokio::test]
async fn the_account_and_its_keys_are_kept_until_gate_knows_the_service_again() {
    let (shelf, mut desk, gate) = house().await;
    let connector = desk.connectors[0].clone();
    let gate = without_the_shelf(&mut desk, gate).await;
    let accounts = gate.accounts();
    let kept = accounts.iter().find(|one| one.name == "shelf").unwrap();
    assert_eq!((kept.service.as_str(), kept.listening), ("shelf", false));
    assert_eq!(
        kept.trouble.as_ref().map(|why| why.as_str()),
        Some("service_unsupported")
    );
    assert_eq!(code(gate.tools(&kept.id)), "unknown_account");
    shelf.put("1", "press", "meanwhile");
    gate.stop().await;
    drop(gate);
    desk.connectors.push(connector);
    let gate = desk.gate().await;
    arrival_of(&gate, "meanwhile").await;
    assert!(gate.accounts().iter().all(|one| one.trouble.is_none()));
}

#[tokio::test]
async fn the_person_can_remove_the_account() {
    let (_shelf, mut desk, gate) = house().await;
    let gate = without_the_shelf(&mut desk, gate).await;
    let remove = json!({ "op": "disconnect", "account": "shelf" });
    person(&gate, remove).await.unwrap();
    assert_eq!(gate.status().accounts.len(), 1);
    works_on_the_board(&gate).await;
}

#[tokio::test]
async fn what_arrived_from_it_is_still_handed_over() {
    let (shelf, mut desk, gate) = house().await;
    shelf.put("1", "press", "waiting");
    arrival_of(&gate, "waiting").await;
    let gate = without_the_shelf(&mut desk, gate).await;
    let waiting = arrival_of(&gate, "waiting").await;
    confirm(&gate, &waiting);
    assert!(arrivals(&gate).await.is_empty());
}

#[tokio::test]
async fn what_a_hook_lets_pass_for_it_fails_and_says_so() {
    let judge = Judge::open("judge", &[About::Out]);
    let (_shelf, mut desk, gate) = house_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let waiting = begin(&gate, &run, put("a")).await;
    judge.next().await;
    let gate = without_the_shelf(&mut desk, gate).await;
    let again = judge.next().await;
    assert_eq!(shown(&gate, &waiting)["state"], "waiting");
    again.pass();
    let failed = until_state(&gate, &waiting, "failed").await;
    assert_eq!(failed["code"], "service_unsupported");
}

#[tokio::test]
async fn what_may_have_been_done_there_stays_unknown_and_says_so() {
    let (shelf, mut desk, gate) = house().await;
    {
        let mut state = shelf.0.lock().unwrap();
        state.breaks = true;
        state.finds_nothing_yet = true;
    }
    let run = run_for_task(&gate, "12");
    let unknown = begin(&gate, &run, put("a")).await;
    a_while().await;
    let gate = without_the_shelf(&mut desk, gate).await;
    until_state(&gate, &unknown, "unknown").await;
    let outcome = outcome(&gate).await;
    assert_eq!(
        (&outcome["body"]["state"], &outcome["body"]["call"]),
        (&json!("unknown"), &unknown["id"])
    );
}
