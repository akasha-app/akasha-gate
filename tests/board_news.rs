//! What changes on the boards of the person, against a stand-in.

mod support;

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Arrival, Change, Connector, Ear, Keys, Memory, Task};
use akasha_gate_core::Gate;
use jiff::Timestamp;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use support::github::{Fault, Hub, MIKA, RIN, TOKEN, ago, now};
use support::github_boards::Content;
use support::hub::*;
use support::*;

const ERRANDS: u64 = 77;
const OPEN_ERRANDS: u64 = 78;
const PRINTING: u64 = 79;

fn on_errands(method: &str, more: Value) -> Value {
    let mut input = json!({ "method": method, "owner": "rin", "project_number": 4 });
    for (name, value) in more.as_object().unwrap() {
        input[name] = value.clone();
    }
    input
}

fn set(item: u64, field: &str, value: &str) -> Value {
    on_errands(
        "update_project_item",
        json!({ "item_id": item, "updated_field": { "name": field, "value": value } }),
    )
}

/// The next change of this item, which is confirmed.
async fn next(gate: &Gate, item: u64) -> Value {
    let found = arrival(gate, |one| is_of(one, item)).await;
    confirm(gate, &found);
    found
}

fn is_of(event: &Value, item: u64) -> bool {
    event["body"]["item"]["id"] == format!("project_item:{item}")
}

async fn nothing_more(gate: &Gate) {
    a_while().await;
    assert_eq!(arrivals(gate).await, Vec::<Value>::new());
}

/// A Gate that knows a draft on the board.
async fn with_ink() -> (Hub, Desk, Gate, u64) {
    let hub = Hub::open().await;
    let ink = hub.draft(ERRANDS, "Ink");
    let desk = Desk::new(vec![hub.connector()]);
    let gate = desk.gate().await;
    connect(&gate, "hub", "github", TOKEN).await.unwrap();
    listens(&gate).await;
    (hub, desk, gate, ink)
}

#[tokio::test]
async fn what_is_put_on_a_board_arrives_and_what_was_there_does_not() {
    let (hub, _desk, gate, _) = with_ink().await;
    nothing_more(&gate).await;

    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.change(issue, |one| one.assignees.push(RIN.into()));
    let item = hub.put(ERRANDS, Content::Issue(issue), MIKA);
    let added = next(&gate, item).await;
    assert_eq!(added["kind"], "change");
    assert_eq!(added["service"], "github");
    assert_eq!(
        added["body"],
        json!({
            "what": "added",
            "item": {
                "id": format!("project_item:{item}"), "kind": "project_item",
                "name": "acme/press#12", "title": "Paper", "state": null, "closed": false,
                "assignees": [{ "id": "7", "name": "rin", "is_the_person": true }],
                "due": null, "link": "https://github.example/acme/press/12",
            },
            "place": { "id": "project:77", "name": "Errands", "within": ["owner:7"] },
            "by": "other", "text": "", "link": "https://github.example/acme/press/12",
            "for_person": false, "reason": null,
        })
    );
    assert_eq!(added["provenance"]["who"], "other");
    assert_eq!(added["provenance"]["name"], MIKA);
    ids_tell_nothing(&added, &["Paper", "acme", "rin", "Errands"]);

    let draft = hub.draft(OPEN_ERRANDS, "Glue");
    let added = next(&gate, draft).await;
    assert_eq!(added["body"]["place"]["id"], "project:78");
    assert_eq!(added["body"]["text"], "About Glue");
    assert_eq!(added["body"]["item"]["name"], Value::Null);
    assert_eq!(added["body"]["by"], "person");
    assert_eq!(added["provenance"]["who"], "unknown");
    nothing_more(&gate).await;
}

#[tokio::test]
async fn a_field_that_changes_tells_what_it_is_to_anybody() {
    let (hub, _desk, gate, ink) = with_ink().await;
    hub.set(ERRANDS, ink, "Status", json!("In Progress"));
    let changed = next(&gate, ink).await;
    let body = &changed["body"];
    assert_eq!(body["what"], "changed");
    assert_eq!(body["item"]["state"], "In Progress");
    assert_eq!(body["changed"], json!(["state"]));
    assert_eq!(body["fields"], json!(["Status"]));
    assert_eq!(body["by"], Value::Null);
    assert_eq!(changed["provenance"]["who"], "unknown");
    assert_eq!(changed["provenance"]["call"], Value::Null);

    hub.set(ERRANDS, ink, "Due", json!("2027-01-08"));
    let changed = next(&gate, ink).await;
    assert_eq!(changed["body"]["item"]["due"], "2027-01-08T12:00:00Z");
    assert_eq!(changed["body"]["changed"], json!(["due"]));

    hub.set(ERRANDS, ink, "Note", json!("at the corner"));
    let changed = next(&gate, ink).await;
    assert_eq!(changed["body"]["changed"], json!(["other"]));
    assert_eq!(changed["body"]["fields"], json!(["Note"]));

    hub.rename(ERRANDS, ink, "Blue ink");
    let changed = next(&gate, ink).await;
    assert_eq!(changed["body"]["changed"], json!(["title"]));
    assert_eq!(changed["body"]["item"]["title"], "Blue ink");

    // Back to what it was is news as well.
    for state in ["Done", "In Progress", "Done"] {
        hub.set(ERRANDS, ink, "Status", json!(state));
        assert_eq!(next(&gate, ink).await["body"]["item"]["state"], state);
    }
    nothing_more(&gate).await;
}

#[tokio::test]
async fn when_an_item_is_due_is_only_said_where_one_date_can_be_meant() {
    let (hub, _desk, gate, ink) = with_ink().await;
    hub.add_field(ERRANDS, "Start", "DATE");
    hub.set(ERRANDS, ink, "Due", json!("2027-01-08"));
    let changed = next(&gate, ink).await;
    assert_eq!(changed["body"]["item"]["due"], "2027-01-08T12:00:00Z");
    hub.add_field(ERRANDS, "Overdue", "DATE");
    hub.set(ERRANDS, ink, "Due", json!("2027-01-09"));
    let changed = next(&gate, ink).await;
    assert_eq!(changed["body"]["item"]["due"], Value::Null);
    assert_eq!(changed["body"]["changed"], json!(["other"]));
}

#[tokio::test]
async fn what_changes_elsewhere_is_no_change_of_a_board() {
    let (hub, _desk, gate, ink) = with_ink().await;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let item = hub.put(ERRANDS, Content::Issue(issue), MIKA);
    next(&gate, item).await;
    hub.change(issue, |one| {
        one.title = "Thicker paper".into();
        one.state = "closed".into();
    });
    hub.set(ERRANDS, item, "Severity", json!("Done"));
    // A field that is taken away changes no item.
    hub.set(ERRANDS, ink, "Note", json!("at the corner"));
    next(&gate, ink).await;
    hub.room.lock().unwrap().board(ERRANDS).fields.remove(3);
    // Boards of others, and those that are done with.
    hub.draft(PRINTING, "Plates");
    hub.room.lock().unwrap().board(OPEN_ERRANDS).closed = true;
    hub.draft(OPEN_ERRANDS, "Glue");
    nothing_more(&gate).await;
}

#[tokio::test]
async fn what_leaves_a_board_arrives_with_how_it_left() {
    let (hub, _desk, gate, ink) = with_ink().await;
    let glue = hub.draft(ERRANDS, "Glue");
    next(&gate, glue).await;
    hub.archive(ERRANDS, ink, true);
    let gone = next(&gate, ink).await;
    assert_eq!(gone["body"]["what"], "archived");
    assert_eq!(gone["body"]["item"]["title"], "Ink");
    assert_eq!(gone["body"]["by"], Value::Null);
    hub.take(ERRANDS, glue);
    let gone = next(&gate, glue).await;
    assert_eq!(gone["body"]["what"], "removed");
    assert_eq!(gone["body"]["item"]["title"], "Glue");
    nothing_more(&gate).await;
}

#[tokio::test]
async fn what_comes_back_to_a_board_is_not_new() {
    let hub = Hub::open().await;
    let old = hub.draft(ERRANDS, "Old glue");
    hub.archive(ERRANDS, old, true);
    {
        let mut room = hub.room.lock().unwrap();
        room.board(ERRANDS).item(old).unwrap().created = ago(90);
    }
    let desk = Desk::new(vec![hub.connector()]);
    let gate = desk.gate().await;
    connect(&gate, "hub", "github", TOKEN).await.unwrap();
    listens(&gate).await;
    hub.archive(ERRANDS, old, false);
    let back = next(&gate, old).await;
    assert_eq!(back["body"]["what"], "changed");
    assert_eq!(back["body"]["changed"], json!(["other"]));
    nothing_more(&gate).await;
}

#[tokio::test]
async fn what_gate_did_on_a_board_names_its_call() {
    let (hub, _desk, gate, ink) = with_ink().await;
    let call = done(&gate, "projects_write", set(ink, "Status", "Done")).await;
    let own = next(&gate, ink).await;
    assert_eq!(own["body"]["item"]["state"], "Done");
    assert_eq!(own["provenance"]["who"], "gate");
    assert_eq!(own["provenance"]["call"], call["id"]);

    hub.add_field(ERRANDS, "Sheets", "NUMBER");
    let mut input = set(ink, "Sheets", "");
    input["updated_field"]["value"] = json!(3);
    let call = done(&gate, "projects_write", input).await;
    let own = next(&gate, ink).await;
    assert_eq!(own["provenance"]["call"], call["id"]);

    // The same by somebody else afterwards is theirs.
    hub.set(ERRANDS, ink, "Status", json!("Todo"));
    assert_eq!(next(&gate, ink).await["provenance"]["call"], Value::Null);
    hub.set(ERRANDS, ink, "Status", json!("Done"));
    assert_eq!(next(&gate, ink).await["provenance"]["call"], Value::Null);

    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let call = done(&gate, "projects_write", add_12()).await;
    let item = call["result"]["answer"]["item_id"].as_u64().unwrap();
    let own = next(&gate, item).await;
    assert_eq!(own["body"]["what"], "added");
    assert_eq!(own["provenance"]["call"], call["id"]);
    assert_eq!(own["body"]["about"]["call"], call["id"]);

    let input = on_errands("delete_project_item", json!({ "item_id": item }));
    let call = done(&gate, "projects_write", input).await;
    let own = next(&gate, item).await;
    assert_eq!(own["body"]["what"], "removed");
    assert_eq!(own["provenance"]["call"], call["id"]);
    nothing_more(&gate).await;
}

#[tokio::test]
async fn what_others_did_beside_gate_names_no_call() {
    let (hub, _desk, gate, ink) = with_ink().await;
    // Another field, and the one that Gate set.
    for (field, value) in [("Note", "at the corner"), ("Status", "Todo")] {
        hub.room.lock().unwrap().beside = Some((ERRANDS, ink, field, json!(value)));
        done(&gate, "projects_write", set(ink, "Status", "Done")).await;
        let found = next(&gate, ink).await;
        assert_eq!(found["provenance"]["call"], Value::Null, "{field}");
        nothing_more(&gate).await;
    }
}

#[tokio::test]
async fn what_others_put_back_after_gate_arrives() {
    let (hub, _desk, gate, ink) = with_ink().await;
    hub.set(ERRANDS, ink, "Status", json!("Todo"));
    next(&gate, ink).await;
    for _ in 0..2 {
        hub.room.lock().unwrap().beside = Some((ERRANDS, ink, "Status", json!("Todo")));
        done(&gate, "projects_write", set(ink, "Status", "Done")).await;
        let found = next(&gate, ink).await;
        assert_eq!(found["body"]["what"], "changed");
        assert_eq!(found["body"]["changed"], json!(["state"]));
        assert_eq!(found["body"]["item"]["state"], "Todo");
        assert_eq!(found["provenance"]["call"], Value::Null);
        nothing_more(&gate).await;
    }
}

#[tokio::test]
async fn a_change_that_did_not_come_about_is_none_that_others_put_back() {
    let (hub, _desk, gate, ink) = with_ink().await;
    hub.room.lock().unwrap().fault = Some(Fault::Breaks);
    let run = run_for_task(&gate, "t1");
    let call = act(
        &gate,
        &run,
        to_do("projects_write", set(ink, "Status", "Done")),
    )
    .await;
    until_state(&gate, &call, "unknown").await;
    a_while().await;
    let arrived = arrivals(&gate).await;
    assert!(!arrived.iter().any(|one| is_of(one, ink)));
}

#[tokio::test]
async fn an_item_that_a_call_for_several_left_as_it_was_does_not_arrive() {
    let (hub, _desk, gate, ink) = with_ink().await;
    let glue = hub.draft(ERRANDS, "Glue");
    next(&gate, glue).await;
    hub.room.lock().unwrap().fails = Some(glue);
    let input = on_errands(
        "update_project_items",
        json!({ "items": [{ "item_id": ink }, { "item_id": glue }],
                "updated_field": { "name": "Status", "value": "Done" } }),
    );
    let call = done(&gate, "projects_write", input).await;
    let own = next(&gate, ink).await;
    assert_eq!(own["provenance"]["call"], call["id"]);
    nothing_more(&gate).await;
}

#[tokio::test]
async fn several_options_that_gate_chose_name_its_call() {
    let (_hub, _desk, gate, ink) = with_ink().await;
    let mut input = set(ink, "Tags", "");
    input["updated_field"]["value"] = json!(["o2", "o1"]);
    let call = done(&gate, "projects_write", input).await;
    let own = next(&gate, ink).await;
    assert_eq!(own["body"]["fields"], json!(["Tags"]));
    assert_eq!(own["provenance"]["call"], call["id"]);
}

#[tokio::test]
async fn what_happened_while_gate_was_away_arrives_once() {
    let (hub, desk, gate, ink) = with_ink().await;
    let glue = hub.draft(ERRANDS, "Glue");
    next(&gate, glue).await;
    gate.stop().await;
    drop(gate);
    hub.set(ERRANDS, ink, "Status", json!("Done"));
    hub.take(ERRANDS, glue);
    let string = hub.draft(ERRANDS, "String");
    let gate = desk.gate().await;
    assert_eq!(next(&gate, ink).await["body"]["changed"], json!(["state"]));
    assert_eq!(next(&gate, string).await["body"]["what"], "added");
    let gone = next(&gate, glue).await;
    assert_eq!(gone["body"]["what"], "removed");
    // No text of it was kept.
    assert_eq!(gone["body"]["item"]["title"], "");
    nothing_more(&gate).await;
    gate.stop().await;
    drop(gate);
    let gate = desk.gate().await;
    listens(&gate).await;
    nothing_more(&gate).await;
}

#[tokio::test]
async fn boards_that_cannot_be_read_hold_up_nothing_else() {
    let (hub, _desk, gate, ink) = with_ink().await;
    hub.room.lock().unwrap().boards_break = true;
    hub.set(ERRANDS, ink, "Status", json!("Done"));
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", now());
    hub.notify(issue, "subscribed", now());
    let made = arrival(&gate, |one| one["body"]["what"] == "created").await;
    confirm(&gate, &made);
    hub.room.lock().unwrap().boards_break = false;
    assert_eq!(next(&gate, ink).await["body"]["item"]["state"], "Done");
}

#[tokio::test]
async fn an_earlier_call_does_not_account_for_what_others_did_later() {
    let (hub, _desk, gate, ink) = with_ink().await;
    let hide = |is_hidden| hub.room.lock().unwrap().board(ERRANDS).closed = is_hidden;
    // Nobody looks in between.
    hide(true);
    a_while().await;
    done(&gate, "projects_write", set(ink, "Status", "Done")).await;
    hub.room.lock().unwrap().beside = Some((ERRANDS, ink, "Status", json!("Done")));
    done(&gate, "projects_write", set(ink, "Status", "Todo")).await;
    hide(false);
    let found = next(&gate, ink).await;
    assert_eq!(found["body"]["item"]["state"], "Done");
    assert_eq!(found["provenance"]["call"], Value::Null);

    hide(true);
    a_while().await;
    done(&gate, "projects_write", set(ink, "Status", "Todo")).await;
    let last = done(&gate, "projects_write", set(ink, "Status", "In Progress")).await;
    hide(false);
    let found = next(&gate, ink).await;
    assert_eq!(found["provenance"]["call"], last["id"]);

    // Others had it last, by what an earlier call had set.
    hide(true);
    a_while().await;
    for (wanted, beside) in [("Done", "Todo"), ("In Progress", "Done")] {
        hub.room.lock().unwrap().beside = Some((ERRANDS, ink, "Status", json!(beside)));
        done(&gate, "projects_write", set(ink, "Status", wanted)).await;
    }
    hide(false);
    let found = next(&gate, ink).await;
    assert_eq!(found["body"]["item"]["state"], "Done");
    assert_eq!(found["provenance"]["call"], Value::Null);
}

fn add_12() -> Value {
    on_errands(
        "add_project_item",
        json!({ "item_type": "issue", "item_owner": "acme", "item_repo": "press",
                "issue_number": 12 }),
    )
}

#[tokio::test]
async fn what_somebody_else_put_on_a_board_is_theirs_though_gate_adds_it_again() {
    let (hub, _desk, gate, _) = with_ink().await;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.room.lock().unwrap().board(ERRANDS).closed = true;
    a_while().await;
    let item = hub.put(ERRANDS, Content::Issue(issue), MIKA);
    done(&gate, "projects_write", add_12()).await;
    hub.room.lock().unwrap().board(ERRANDS).closed = false;
    let added = next(&gate, item).await;
    assert_eq!(added["body"]["by"], "other");
    assert_eq!(added["provenance"]["call"], Value::Null);
    assert_eq!(added["body"].get("about"), None);
}

#[tokio::test]
async fn what_github_sets_on_an_item_gate_added_arrives_beside_it() {
    let (hub, _desk, gate, _) = with_ink().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.room.lock().unwrap().is_automated = true;
    let call = done(&gate, "projects_write", add_12()).await;
    let item = call["result"]["answer"]["item_id"].as_u64().unwrap();
    let added = arrival(&gate, |one| one["body"]["what"] == "added").await;
    assert_eq!(added["provenance"]["call"], call["id"]);
    confirm(&gate, &added);
    let changed = next(&gate, item).await;
    assert_eq!(changed["body"]["item"]["state"], "Todo");
    assert_eq!(changed["body"]["changed"], json!(["state"]));
    assert_eq!(changed["provenance"]["call"], Value::Null);
}

#[tokio::test]
async fn an_open_board_is_found_behind_many_closed_ones() {
    let (hub, _desk, gate, ink) = with_ink().await;
    hub.close_many_boards(150);
    a_while().await;
    hub.set(ERRANDS, ink, "Status", json!("Done"));
    next(&gate, ink).await;
}

/// Keeps everything but what a board held, while it is told so.
#[derive(Default)]
struct Forgetful {
    is_full: AtomicBool,
    kept: Mutex<BTreeMap<String, String>>,
}

impl Memory for Forgetful {
    fn recall(&self, item: &str) -> Result<Option<String>> {
        Ok(self.kept.lock().unwrap().get(item).cloned())
    }
    fn remember(&self, item: &str, what: &str) -> Result<()> {
        if self.is_full.load(Ordering::SeqCst) {
            return Err(GateError::Storage("full".into()));
        }
        self.kept.lock().unwrap().insert(item.into(), what.into());
        Ok(())
    }
    fn forget(&self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    fn renew(&self, _: &str, _: &str, _: &str) -> Result<()> {
        unreachable!()
    }
    fn see_through(&self, _: Task<'static, ()>) -> Result<()> {
        unreachable!()
    }
}

/// Keeps the ids of what it hears, and up to where.
#[derive(Default)]
struct Hears(Mutex<(Option<String>, BTreeSet<String>)>);

impl Ear for Hears {
    fn position(&self) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().0.clone())
    }
    fn changed(&self, changes: Vec<Change>) -> Result<()> {
        let ids = changes.into_iter().map(|one| one.id);
        self.0.lock().unwrap().1.extend(ids);
        Ok(())
    }
    fn caught_up(&self, until: &str) -> Result<()> {
        self.0.lock().unwrap().0 = Some(until.into());
        Ok(())
    }
    fn arrived(&self, _: Vec<Arrival>) -> Result<()> {
        Ok(())
    }
    fn connected(&self) -> Result<Option<String>> {
        self.position()
    }
    fn resumed(&self) -> Result<()> {
        Ok(())
    }
    fn skipped(&self, _: Timestamp, _: Timestamp) -> Result<()> {
        Ok(())
    }
    fn missed(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn heard(&self) {}
    fn disconnected(&self) {}
}

#[tokio::test]
async fn where_a_board_could_not_be_kept_only_what_is_new_has_another_id() {
    let hub = Hub::open().await;
    let keys = Keys([("token".to_owned(), TOKEN.to_owned())].into());
    let profile = json!({ "user": 7, "login": RIN });
    let memory = Arc::new(Forgetful::default());
    let service = hub.connector().open("hub", &profile, keys, memory.clone());
    let ear = Arc::new(Hears::default());
    let listening = tokio::spawn(service.unwrap().listen(ear.clone()).unwrap());
    eventually("the first look", async || ear.position().unwrap()).await;
    let ids = || ear.0.lock().unwrap().1.clone();
    memory.is_full.store(true, Ordering::SeqCst);
    let ink = hub.draft(ERRANDS, "Ink");
    eventually("it is told", async || (ids().len() == 1).then_some(())).await;
    a_while().await;
    assert_eq!(ids().len(), 1);
    // What is told again must not be taken for what is known.
    hub.set(ERRANDS, ink, "Status", json!("Done"));
    eventually("so is the change", async || {
        (ids().len() == 2).then_some(())
    })
    .await;
    memory.is_full.store(false, Ordering::SeqCst);
    a_while().await;
    assert_eq!(ids().len(), 2);
    listening.abort();
}

#[tokio::test]
async fn every_board_gets_its_turn_however_large_another_is() {
    let hub = Hub::open().await;
    for count in 0..1000 {
        hub.draft(ERRANDS, &format!("Errand {count}"));
    }
    let desk = Desk::new(vec![hub.connector()]);
    let gate = desk.gate().await;
    connect(&gate, "hub", "github", TOKEN).await.unwrap();
    listens(&gate).await;
    eventually("both boards were read", async || {
        (hub.asked("/graphql") > 24).then_some(())
    })
    .await;
    let glue = hub.draft(OPEN_ERRANDS, "Glue");
    next(&gate, glue).await;
}
