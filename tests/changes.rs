//! What arrives from services that are no chats, with a made-up one.

mod support;

use akasha_gate_core::{Gate, Request};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use support::shelf::Shelf;
use support::*;

async fn connect(gate: &Gate) {
    let request = json!({ "op": "connect", "account": "shelf", "kind": "shelf",
                          "keys": { "key": "k" } });
    person(gate, request).await.unwrap();
}

/// Waits until Gate has looked again, from beginning to end.
async fn looked(shelf: &Shelf) {
    let before = shelf.looks();
    eventually("Gate looks again", async || {
        (shelf.looks() > before + 1).then_some(())
    })
    .await;
}

async fn house() -> (Shelf, Desk, Gate) {
    let shelf = Shelf::default();
    let desk = Desk::new(vec![std::sync::Arc::new(shelf.clone())]);
    let gate = desk.gate().await;
    connect(&gate).await;
    looked(&shelf).await;
    (shelf, desk, gate)
}

#[tokio::test]
async fn a_change_arrives_once_and_is_nobodys_words() {
    let (shelf, _desk, gate) = house().await;
    shelf.put("1", "press", "Please print it");
    let change = arrival(&gate, |one| one["kind"] == "change").await;
    assert_eq!(change["id"], "shelf:note:1");
    assert_eq!(change["service"], "shelf");
    assert_eq!(change["account"]["name"], "shelf");
    let body = &change["body"];
    for (field, expected) in [
        ("what", json!("commented")),
        (
            "place",
            json!({ "id": "R1", "name": "press", "within": ["H"] }),
        ),
        ("by", json!("person")),
        ("text", json!("Please print it")),
        ("for_person", json!(false)),
    ] {
        assert_eq!(body[field], expected, "{field}");
    }
    assert_eq!(body["item"]["id"], "px17");
    // A program may have used the person's account.
    assert_eq!(change["provenance"]["who"], "unknown");
    assert_eq!(change["provenance"]["name"], "rin");
    let fields = body.as_object().unwrap();
    for absent in ["own", "about", "conversation", "channel", "mentions", "cut"] {
        assert!(!fields.contains_key(absent), "{absent}");
    }
    looked(&shelf).await;
    assert_eq!(arrivals(&gate).await.len(), 1);
    confirm(&gate, &change);
    looked(&shelf).await;
    assert!(arrivals(&gate).await.is_empty());
}

#[tokio::test]
async fn what_was_there_before_the_account_was_connected_is_no_news() {
    let shelf = Shelf::default();
    let ago = |minutes| Timestamp::now() - SignedDuration::from_mins(minutes);
    shelf.put_at(ago(60 * 24), "old", "press", "old");
    shelf.put_at(ago(1), "just", "press", "just before");
    let desk = Desk::new(vec![std::sync::Arc::new(shelf.clone())]);
    let gate = desk.gate().await;
    connect(&gate).await;
    looked(&shelf).await;
    shelf.put("new", "press", "new");
    arrival_of(&gate, "new").await;
    assert_eq!(texts(&arrivals(&gate).await), ["new"]);
}

#[tokio::test]
async fn what_changed_while_gate_was_stopped_is_fetched_and_leaves_no_gap() {
    let (shelf, desk, gate) = house().await;
    gate.stop().await;
    drop(gate);
    shelf.put("1", "press", "meanwhile");
    let gate = desk.gate().await;
    arrival_of(&gate, "meanwhile").await;
    looked(&shelf).await;
    assert_eq!(texts(&arrivals(&gate).await), ["meanwhile"]);
}

#[tokio::test]
async fn what_changed_while_the_service_was_away_is_fetched_when_it_is_back() {
    let (shelf, _desk, gate) = house().await;
    let listening = || gate.accounts()[0].listening;
    assert!(listening());
    shelf.0.lock().unwrap().away = true;
    eventually("Gate notices", async || (!listening()).then_some(())).await;
    let silent = gate.accounts().remove(0);
    assert!(silent.tells_news && silent.trouble.is_none());
    shelf.put("1", "press", "meanwhile");
    looked(&shelf).await;
    assert!(arrivals(&gate).await.is_empty());
    shelf.0.lock().unwrap().away = false;
    arrival_of(&gate, "meanwhile").await;
    assert!(listening());
    // However often it tried, it began to listen twice.
    let record = person(&gate, json!({ "op": "record", "limit": 500 }))
        .await
        .unwrap();
    let began = record["record"].as_array().unwrap().iter();
    assert_eq!(began.filter(|one| one["event"] == "listening").count(), 2);
}

#[tokio::test]
async fn more_than_gate_takes_at_once_leaves_a_gap_that_says_so() {
    let (shelf, desk, gate) = house().await;
    gate.stop().await;
    drop(gate);
    for n in 0..5 {
        shelf.put(&n.to_string(), "press", &format!("note {n}"));
    }
    shelf.0.lock().unwrap().most = Some(2);
    let gate = desk.gate().await;
    let gap = arrival(&gate, |one| one["kind"] == "gap").await;
    assert_eq!(
        (&gap["body"]["why"], &gap["account"]["name"]),
        (&json!("away"), &json!("shelf"))
    );
    let arrived = arrivals(&gate).await;
    assert!(arrived.iter().any(|one| one["body"]["text"] == "note 4"));
    assert!(!arrived.iter().any(|one| one["body"]["text"] == "note 0"));
}

fn put(key: &str, text: &str) -> Request {
    let note = json!({ "in": "press", "text": text });
    request("shelf", "note.put", key, note)
}

#[tokio::test]
async fn what_gate_did_itself_is_marked_with_its_call() {
    let (shelf, _desk, gate) = house().await;
    let run = run_for_task(&gate, "12");
    let done = act(&gate, &run, put("a", "printed")).await;
    assert_eq!(done["state"], "done");
    shelf.put("1", "press", "thanks");
    let own = arrival_of(&gate, "printed").await;
    assert_eq!(own["provenance"]["who"], "gate");
    assert_eq!(own["provenance"]["call"], done["id"]);
    let other = arrival_of(&gate, "thanks").await;
    assert_eq!(other["provenance"]["call"], Value::Null);
}

#[tokio::test]
async fn a_change_waits_while_it_is_open_whether_gate_made_it() {
    let (shelf, _desk, gate) = house().await;
    {
        let mut state = shelf.0.lock().unwrap();
        state.breaks = true;
        state.finds_nothing_yet = true;
    }
    let run = run_for_task(&gate, "12");
    let unknown = begin(&gate, &run, put("a", "printed")).await;
    looked(&shelf).await;
    looked(&shelf).await;
    assert_eq!(shown(&gate, &unknown)["state"], "waiting");
    let told = arrivals(&gate).await;
    assert!(told.iter().all(|one| one["kind"] == "outcome"), "{told:?}");
    shelf.0.lock().unwrap().finds_nothing_yet = false;
    let own = arrival_of(&gate, "printed").await;
    assert_eq!(own["provenance"]["call"], unknown["id"]);
}

#[tokio::test]
async fn a_long_text_arrives_as_its_beginning_and_says_so() {
    let (shelf, _desk, gate) = house().await;
    shelf.put("1", "press", &"紙".repeat(30_000));
    let change = arrival(&gate, |one| one["kind"] == "change").await;
    assert_eq!(change["body"]["cut"], true);
    let text = change["body"]["text"].as_str().unwrap();
    assert!(text.chars().count() < 30_000 && text.starts_with('紙'));
}

#[tokio::test]
async fn a_text_that_arrived_with_a_change_can_be_erased() {
    let (shelf, _desk, gate) = house().await;
    shelf.put("1", "press", "The secret price");
    arrival(&gate, |one| one["kind"] == "change").await;
    for sought in ["secret price", "PX-17"] {
        let find = json!({ "op": "erase", "find": sought });
        let found = person(&gate, find).await.unwrap();
        assert_eq!(
            found["items"],
            json!([{ "id": "event:shelf:note:1", "under_way": false }])
        );
    }
    let erase = json!({ "op": "erase", "ids": ["event:shelf:note:1"] });
    person(&gate, erase).await.unwrap();
    let left = arrivals(&gate).await;
    assert_eq!(
        (&left[0]["body"]["erased"], &left[0]["body"]["text"]),
        (&json!(true), &json!(""))
    );
    assert_eq!(left[0]["body"]["item"]["id"], "px17");
    assert!(!left[0].to_string().contains("PX-17"));
}
