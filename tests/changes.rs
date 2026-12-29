//! What arrives from services that are no chats, with a made-up one.

mod support;

use akasha_gate::Gate;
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

fn texts(arrivals: &[Value]) -> Vec<&str> {
    arrivals
        .iter()
        .map(|one| one["text"].as_str().unwrap_or("(gap)"))
        .collect()
}

fn never(place: &str) -> String {
    format!(
        "[[rule]]\naccount = \"shelf\"\naction = \"*\"\nto = [\"{place}\"]\ndecision = \"never\"\n"
    )
}

#[tokio::test]
async fn a_change_arrives_once_and_is_nobodys_words() {
    let (shelf, _desk, gate) = house().await;
    shelf.put("1", "press", "Please print it");
    let change = arrival(&gate, |one| one["kind"] == "change").await;
    for (field, expected) in [
        ("id", json!("shelf:note:1")),
        ("service", json!("shelf")),
        ("account", json!("shelf")),
        ("what", json!("commented")),
        ("place", json!({ "id": "R1", "name": "press" })),
        ("by", json!("person")),
        ("text", json!("Please print it")),
        ("person", json!(false)),
        ("direct", json!(false)),
        ("for_person", json!(false)),
    ] {
        assert_eq!(change[field], expected, "{field}");
    }
    assert_eq!(change["item"]["id"], "px17");
    let fields = change.as_object().unwrap();
    for absent in ["own", "about", "conversation", "channel", "mentions", "cut"] {
        assert!(!fields.contains_key(absent), "{absent}");
    }
    looked(&shelf).await;
    assert_eq!(arrivals(&gate).await.len(), 1);
    akasha(&gate, json!({ "op": "confirm", "ids": [change["id"]] }))
        .await
        .unwrap();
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
    arrival(&gate, |one| one["text"] == "new").await;
    assert_eq!(texts(&arrivals(&gate).await), ["new"]);
}

#[tokio::test]
async fn what_changed_while_gate_was_stopped_is_fetched_and_leaves_no_gap() {
    let (shelf, desk, gate) = house().await;
    gate.stop().await;
    drop(gate);
    shelf.put("1", "press", "meanwhile");
    let gate = desk.gate().await;
    arrival(&gate, |one| one["text"] == "meanwhile").await;
    looked(&shelf).await;
    assert_eq!(texts(&arrivals(&gate).await), ["meanwhile"]);
}

#[tokio::test]
async fn what_changed_while_the_service_was_away_is_fetched_when_it_is_back() {
    let (shelf, _desk, gate) = house().await;
    let listening = async || {
        let accounts = akasha(&gate, json!({ "op": "accounts" })).await.unwrap();
        accounts["accounts"][0]["listening"] == true
    };
    assert!(listening().await);
    shelf.0.lock().unwrap().away = true;
    eventually("Gate notices", async || (!listening().await).then_some(())).await;
    shelf.put("1", "press", "meanwhile");
    looked(&shelf).await;
    assert!(arrivals(&gate).await.is_empty());
    shelf.0.lock().unwrap().away = false;
    arrival(&gate, |one| one["text"] == "meanwhile").await;
    assert!(listening().await);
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
        (&gap["why"], &gap["account"]),
        (&json!("away"), &json!("shelf"))
    );
    let arrived = arrivals(&gate).await;
    assert!(arrived.iter().any(|one| one["text"] == "note 4"));
    assert!(!arrived.iter().any(|one| one["text"] == "note 0"));
}

#[tokio::test]
async fn a_rule_that_forbids_a_place_or_what_it_lies_in_keeps_its_changes_back() {
    let (shelf, desk, gate) = house().await;
    shelf.put("1", "press", "waiting");
    shelf.put("2", "yard", "outside");
    arrival(&gate, |one| one["text"] == "outside").await;
    desk.write("rules.toml", &never("house"));
    eventually("the rule holds", async || {
        (texts(&arrivals(&gate).await) == ["outside"]).then_some(())
    })
    .await;
    shelf.put("3", "office", "later");
    shelf.put("4", "yard", "outside again");
    arrival(&gate, |one| one["text"] == "outside again").await;
    assert_eq!(texts(&arrivals(&gate).await), ["outside", "outside again"]);
}

#[tokio::test]
async fn a_place_nobody_can_locate_is_kept_back_by_every_rule_that_forbids_one() {
    let (shelf, desk, gate) = house().await;
    desk.write("rules.toml", &never("press"));
    shelf.put("1", "attic", "somewhere");
    shelf.put("2", "yard", "outside");
    arrival(&gate, |one| one["text"] == "outside").await;
    eventually("the rule holds", async || {
        (texts(&arrivals(&gate).await) == ["outside"]).then_some(())
    })
    .await;
}

#[tokio::test]
async fn reading_across_places_leaves_out_what_a_rule_keeps_back() {
    let (_shelf, desk, gate) = house().await;
    let rooms = async || {
        let search = json!({ "op": "read", "account": "shelf", "action": "search" });
        akasha(&gate, search).await.unwrap()["result"]["rooms"].clone()
    };
    assert_eq!(rooms().await, json!(["press", "office", "yard", "attic"]));
    desk.write("rules.toml", &never("yard"));
    assert_eq!(rooms().await, json!(["press", "office"]));
    desk.write("rules.toml", &never("house"));
    assert_eq!(rooms().await, json!(["yard"]));
    let press = json!({ "op": "read", "account": "shelf", "action": "proof.get",
                        "input": { "in": "press" } });
    assert_eq!(code(akasha(&gate, press).await), "forbidden");
}

fn put(key: &str, text: &str) -> Value {
    json!({ "op": "act", "account": "shelf", "action": "note.put", "key": key,
            "input": { "in": "press", "text": text } })
}

#[tokio::test]
async fn what_gate_did_itself_is_marked_with_its_request() {
    let (shelf, _desk, gate) = house().await;
    let run = run_for_task(&gate, "12").await;
    let done = act(&gate, &run, put("a", "printed")).await;
    assert_eq!(done["state"], "done");
    shelf.put("1", "press", "thanks");
    let own = arrival(&gate, |one| one["text"] == "printed").await;
    assert_eq!(own["own"], done["id"]);
    let other = arrival(&gate, |one| one["text"] == "thanks").await;
    assert!(other.get("own").is_none());
}

#[tokio::test]
async fn a_change_waits_while_it_is_open_whether_gate_made_it() {
    let (shelf, _desk, gate) = house().await;
    {
        let mut state = shelf.0.lock().unwrap();
        state.breaks = true;
        state.finds_nothing_yet = true;
    }
    let run = run_for_task(&gate, "12").await;
    let unknown = act(&gate, &run, put("a", "printed")).await;
    assert_eq!(unknown["state"], "unknown");
    looked(&shelf).await;
    looked(&shelf).await;
    assert!(arrivals(&gate).await.is_empty());
    shelf.0.lock().unwrap().finds_nothing_yet = false;
    let own = arrival(&gate, |one| one["text"] == "printed").await;
    assert_eq!(own["own"], unknown["id"]);
}

#[tokio::test]
async fn a_long_text_arrives_as_its_beginning_and_says_so() {
    let (shelf, _desk, gate) = house().await;
    shelf.put("1", "press", &"紙".repeat(30_000));
    let change = arrival(&gate, |one| one["kind"] == "change").await;
    assert_eq!(change["cut"], true);
    let text = change["text"].as_str().unwrap();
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
        assert_eq!(found["items"], json!([{ "id": "arrival:shelf:note:1" }]));
    }
    let erase = json!({ "op": "erase", "ids": ["arrival:shelf:note:1"] });
    person(&gate, erase).await.unwrap();
    let left = arrivals(&gate).await;
    assert_eq!(
        (&left[0]["erased"], &left[0]["text"]),
        (&json!(true), &json!(""))
    );
    assert_eq!(left[0]["item"]["id"], "px17");
    assert!(!left[0].to_string().contains("PX-17"));
}
