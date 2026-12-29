//! What becomes of an account whose service Gate has no code for any more.

mod support;

use akasha_gate::service::{Connector, Keys, Memory, Service, SignedIn, Task};
use akasha_gate::{Gate, Result};
use serde_json::{Value, json};
use std::sync::Arc;
use support::board::Board;
use support::shelf::Shelf;
use support::*;

/// Another service of which news arrives.
struct Annex(Shelf);

impl Connector for Annex {
    fn kind(&self) -> &'static str {
        "annex"
    }
    fn keys(&self) -> &'static [&'static str] {
        self.0.keys()
    }
    fn reading(&self) -> &'static str {
        self.0.reading()
    }
    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>> {
        self.0.sign_in(keys, person)
    }
    fn open(
        &self,
        account: &str,
        profile: &Value,
        keys: Keys,
        memory: Arc<dyn Memory>,
    ) -> Result<Arc<dyn Service>> {
        self.0.open(account, profile, keys, memory)
    }
}

/// A Gate with a board and a shelf, which hears from the shelf.
async fn house() -> (Shelf, Desk, Gate) {
    let (shelf, _board, desk, gate) = house_with_board().await;
    (shelf, desk, gate)
}

async fn house_with_board() -> (Shelf, Board, Desk, Gate) {
    let shelf = Shelf::default();
    let board = Board::new();
    // Here the person is told what Gate has to say.
    board.0.lock().unwrap().talks = true;
    let desk = Desk::new(vec![Arc::new(shelf.clone()), Arc::new(board.clone())]);
    let gate = desk.gate().await;
    let studio = json!({ "account": "studio", "kind": "board", "person": "rin",
                         "keys": { "pin": "rin-4711" } });
    connect_with(&gate, studio).await;
    let rooms = json!({ "account": "shelf", "kind": "shelf", "keys": { "key": "k" } });
    connect_with(&gate, rooms).await;
    eventually("Gate looked", async || (shelf.looks() > 1).then_some(())).await;
    (shelf, board, desk, gate)
}

async fn connect_with(gate: &Gate, asked: Value) {
    let mut asked = asked;
    asked["op"] = "connect".into();
    person(gate, asked).await.unwrap();
}

/// Has Gate hear from an annex as well.
async fn with_an_annex(desk: &mut Desk, gate: Gate) -> (Shelf, Gate) {
    let annex = Shelf::default();
    desk.connectors.push(Arc::new(Annex(annex.clone())));
    gate.stop().await;
    drop(gate);
    let gate = desk.gate().await;
    let rooms = json!({ "account": "annex", "kind": "annex", "keys": { "key": "k" } });
    connect_with(&gate, rooms).await;
    eventually("Gate looked", async || (annex.looks() > 1).then_some(())).await;
    (annex, gate)
}

/// The next version of Gate, which has no code for the shelf.
async fn without_the_shelf(desk: &mut Desk, gate: Gate) -> Gate {
    gate.stop().await;
    drop(gate);
    desk.connectors.remove(0);
    desk.gate().await
}

fn pin_up(key: &str) -> Value {
    json!({ "op": "act", "account": "studio", "action": "note.pin", "key": key,
            "input": { "to": "drawer", "text": "for you" } })
}

fn never(action: &str, place: &str) -> String {
    format!(
        "[[rule]]\naccount = \"shelf\"\naction = \"{action}\"\nto = [\"{place}\"]\ndecision = \"never\"\n"
    )
}

async fn works_on_the_board(gate: &Gate, key: &str) {
    let run = run_for_task(gate, "7").await;
    assert_eq!(act(gate, &run, pin_up(key)).await["state"], "done");
}

async fn account(gate: &Gate, name: &str) -> Value {
    let accounts = person(gate, json!({ "op": "accounts" })).await.unwrap();
    let mut accounts = accounts["accounts"].as_array().unwrap().iter();
    accounts.find(|one| one["name"] == name).unwrap().clone()
}

#[tokio::test]
async fn gate_starts_and_the_other_accounts_work() {
    let (_shelf, mut desk, gate) = house().await;
    let gate = without_the_shelf(&mut desk, gate).await;
    works_on_the_board(&gate, "a").await;
    let read = json!({ "op": "read", "account": "shelf", "action": "proof.get",
                       "input": { "in": "press" } });
    assert_eq!(code(akasha(&gate, read).await), "unknown_account");
}

#[tokio::test]
async fn the_account_and_its_keys_are_kept_until_gate_knows_the_service_again() {
    let (shelf, mut desk, gate) = house().await;
    let connector = desk.connectors[0].clone();
    let gate = without_the_shelf(&mut desk, gate).await;
    let kept = account(&gate, "shelf").await;
    assert_eq!(
        (&kept["kind"], &kept["listening"], &kept["actions"]),
        (&json!("shelf"), &json!(false), &json!([]))
    );
    shelf.put("1", "press", "meanwhile");
    gate.stop().await;
    drop(gate);
    desk.connectors.push(connector);
    let gate = desk.gate().await;
    arrival(&gate, |one| one["text"] == "meanwhile").await;
}

#[tokio::test]
async fn the_person_is_told_once_that_the_account_rests() {
    let (_shelf, board, mut desk, gate) = house_with_board().await;
    let told = || {
        let state = board.0.lock().unwrap();
        let said = state.said.iter();
        said.filter(|text| text.contains("shelf rests")).count()
    };
    let gate = without_the_shelf(&mut desk, gate).await;
    eventually("the person is told", async || (told() == 1).then_some(())).await;
    gate.stop().await;
    drop(gate);
    let _gate = desk.gate().await;
    a_while().await;
    assert_eq!(told(), 1);
}

#[tokio::test]
async fn the_person_can_remove_the_account() {
    let (_shelf, mut desk, gate) = house().await;
    let gate = without_the_shelf(&mut desk, gate).await;
    let remove = json!({ "op": "disconnect", "account": "shelf" });
    person(&gate, remove).await.unwrap();
    let accounts = person(&gate, json!({ "op": "accounts" })).await.unwrap();
    assert_eq!(accounts["accounts"].as_array().unwrap().len(), 1);
    works_on_the_board(&gate, "a").await;
}

#[tokio::test]
async fn rules_that_name_it_stay_and_stop_nothing_else() {
    let (_shelf, mut desk, gate) = house().await;
    let text = never("proof.get", "press")
        + &never("*", "yard").replace("\"shelf\"", "\"*\"")
        + &never("note.put", "office").replace("\"shelf\"", "\"*\"");
    desk.write("rules.toml", &text);
    let rules = json!({ "op": "rules" });
    let before = person(&gate, rules.clone()).await.unwrap();
    let gate = without_the_shelf(&mut desk, gate).await;
    works_on_the_board(&gate, "a").await;
    assert_eq!(person(&gate, rules.clone()).await.unwrap(), before);
    let add = json!({ "op": "never", "account": "studio", "action": "*", "to": ["#payroll"] });
    person(&gate, add).await.unwrap();
    works_on_the_board(&gate, "b").await;

    let unknown = json!({ "op": "never", "account": "shelf", "action": "*", "to": ["cellar"] });
    assert_eq!(code(person(&gate, unknown).await), "malformed_request");
}

#[tokio::test]
async fn a_rule_that_names_it_is_a_mistake_once_it_is_removed() {
    let (_shelf, mut desk, gate) = house().await;
    desk.write("rules.toml", &never("*", "press"));
    person(&gate, json!({ "op": "rules" })).await.unwrap();
    let gate = without_the_shelf(&mut desk, gate).await;
    person(&gate, json!({ "op": "rules" })).await.unwrap();
    let remove = json!({ "op": "disconnect", "account": "shelf" });
    person(&gate, remove).await.unwrap();
    let rules = person(&gate, json!({ "op": "rules" })).await;
    assert_eq!(code(rules), "rules_unusable");
}

#[tokio::test]
async fn what_arrived_from_it_is_still_handed_over() {
    let (shelf, mut desk, gate) = house().await;
    shelf.put("1", "press", "waiting");
    arrival(&gate, |one| one["text"] == "waiting").await;
    let gate = without_the_shelf(&mut desk, gate).await;
    let waiting = arrival(&gate, |one| one["text"] == "waiting").await;
    let confirm = json!({ "op": "confirm", "ids": [waiting["id"]] });
    akasha(&gate, confirm).await.unwrap();
    assert!(arrivals(&gate).await.is_empty());
}

/// Which reading a rule has to forbid for that is known to the code that is
/// gone.
#[tokio::test]
async fn what_any_rule_may_forbid_is_held_back_and_not_deleted() {
    let (shelf, mut desk, gate) = house().await;
    // So that the names are known.
    desk.write("rules.toml", &never("note.put", "press"));
    person(&gate, json!({ "op": "rules" })).await.unwrap();
    shelf.put("1", "press", "in the press");
    shelf.put("2", "press", "in the press too");
    shelf.put("3", "yard", "outside");
    shelf.put("4", "yard", "outside too");
    arrival(&gate, |one| one["text"] == "outside too").await;
    let gate = without_the_shelf(&mut desk, gate).await;
    // It is not in the way of what comes after it.
    let one = json!({ "op": "arrivals", "limit": 1 });
    let offered = akasha(&gate, one).await.unwrap();
    let texts = offered["arrivals"].as_array().unwrap().iter();
    let texts: Vec<_> = texts.map(|one| &one["text"]).collect();
    assert_eq!(
        (texts, &offered["more"]),
        (vec![&json!("outside")], &json!(true))
    );
    assert_eq!(arrivals(&gate).await.len(), 2);
    desk.write("rules.toml", "");
    assert_eq!(arrivals(&gate).await.len(), 4);
}

#[tokio::test]
async fn what_is_held_back_is_not_announced_as_more() {
    let (shelf, mut desk, gate) = house().await;
    desk.write("rules.toml", &never("note.put", "press"));
    person(&gate, json!({ "op": "rules" })).await.unwrap();
    shelf.put("1", "yard", "outside");
    arrival(&gate, |one| one["text"] == "outside").await;
    shelf.put("2", "press", "held back");
    arrival(&gate, |one| one["text"] == "held back").await;
    let gate = without_the_shelf(&mut desk, gate).await;
    let one = json!({ "op": "arrivals", "limit": 1 });
    let offered = akasha(&gate, one).await.unwrap();
    assert_eq!(offered["arrivals"][0]["text"], "outside");
    assert_eq!(offered["more"], false);
}

#[tokio::test]
async fn what_is_held_back_hides_nothing_a_rule_forbids_behind_it() {
    let (shelf, mut desk, gate) = house().await;
    let (annex, gate) = with_an_annex(&mut desk, gate).await;
    let held = never("note.put", "press");
    desk.write("rules.toml", &held);
    person(&gate, json!({ "op": "rules" })).await.unwrap();
    shelf.put("1", "press", "held back");
    arrival(&gate, |one| one["text"] == "held back").await;
    annex.put("1", "press", "forbidden");
    annex.put("2", "yard", "outside");
    arrival(&gate, |one| one["text"] == "outside").await;
    let gate = without_the_shelf(&mut desk, gate).await;
    let forbidden = never("proof.get", "press").replace("\"shelf\"", "\"annex\"");
    desk.write("rules.toml", &(held + &forbidden));
    let one = json!({ "op": "arrivals", "limit": 1 });
    let offered = akasha(&gate, one).await.unwrap();
    let offered = offered["arrivals"].as_array().unwrap();
    let texts: Vec<_> = offered.iter().map(|one| &one["text"]).collect();
    assert_eq!(texts, ["outside"]);
}

#[tokio::test]
async fn what_is_held_back_makes_no_room_for_what_comes_from_elsewhere() {
    let (shelf, mut desk, gate) = house().await;
    desk.write("config.toml", "arrivals = 1\n");
    let (annex, gate) = with_an_annex(&mut desk, gate).await;
    desk.write("rules.toml", &never("note.put", "press"));
    person(&gate, json!({ "op": "rules" })).await.unwrap();
    shelf.put("1", "press", "held back");
    arrival(&gate, |one| one["text"] == "held back").await;
    let gate = without_the_shelf(&mut desk, gate).await;
    annex.put("1", "yard", "older");
    arrival(&gate, |one| one["text"] == "older").await;
    annex.put("2", "yard", "newer");
    arrival(&gate, |one| one["text"] == "newer").await;
    desk.write("rules.toml", "");
    let left = arrivals(&gate).await;
    let left = left.iter().filter(|one| one["kind"] == "change");
    let left: Vec<_> = left.map(|one| &one["text"]).collect();
    assert_eq!(left, ["held back", "newer"]);
}

#[tokio::test]
async fn what_was_approved_for_it_fails_and_says_so() {
    let (_shelf, mut desk, gate) = house().await;
    desk.write(
        "rules.toml",
        &never("note.put", "press").replace("never", "ask"),
    );
    let run = run_for_task(&gate, "12").await;
    let put = json!({ "op": "act", "account": "shelf", "action": "note.put", "key": "a",
                      "input": { "in": "press", "text": "printed" } });
    let waiting = act(&gate, &run, put).await;
    assert_eq!(waiting["state"], "waiting");
    let gate = without_the_shelf(&mut desk, gate).await;
    assert_eq!(shown(&gate, &waiting).await["state"], "waiting");
    approve(&gate, &waiting).await;
    let failed = until_state(&gate, &waiting["id"], "failed").await;
    assert_eq!(failed["request"]["why"], "service_unsupported");
}

#[tokio::test]
async fn what_may_have_been_done_there_stays_unknown_and_the_person_is_told() {
    let (shelf, mut desk, gate) = house().await;
    {
        let mut state = shelf.0.lock().unwrap();
        state.breaks = true;
        state.finds_nothing_yet = true;
    }
    let run = run_for_task(&gate, "12").await;
    let put = json!({ "op": "act", "account": "shelf", "action": "note.put", "key": "a",
                      "input": { "in": "press", "text": "printed" } });
    let unknown = act(&gate, &run, put).await;
    assert_eq!(unknown["state"], "unknown");
    let gate = without_the_shelf(&mut desk, gate).await;
    let outcome = arrival(&gate, |one| one["kind"] == "outcome").await;
    assert_eq!(
        (&outcome["state"], &outcome["request"]),
        (&json!("unknown"), &unknown["id"])
    );
}
