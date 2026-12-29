//! Slite, against a stand-in.

mod support;

use akasha_gate::Gate;
use jiff::SignedDuration;
use serde_json::{Value, json};
use support::slite::{Fault, Meanwhile, Note, Room, Shelves, TOKEN, ago, now};
use support::*;

async fn shelves() -> (Shelves, Desk, Gate) {
    let shelves = Shelves::open().await;
    let desk = Desk::new(vec![shelves.connector()]);
    let gate = desk.gate().await;
    connect(&gate, "notes", "slite", TOKEN).await.unwrap();
    listens(&gate).await;
    (shelves, desk, gate)
}

async fn read(gate: &Gate, action: &str, input: Value) -> akasha_gate::Result<Value> {
    read_from(gate, "notes", action, input).await
}

fn to_do(action: &str, input: Value) -> Value {
    act_in("notes", action, input)
}

async fn never(gate: &Gate, target: &str) {
    let rule = json!({ "op": "never", "account": "notes", "action": "*", "to": [target] });
    person(gate, rule).await.unwrap();
}

fn titles(found: &Value) -> Vec<&str> {
    let notes = found["notes"].as_array().unwrap().iter();
    notes.map(|one| one["title"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn it_connects_as_the_person_and_says_where() {
    let (_shelves, _desk, gate) = shelves().await;
    let accounts = person(&gate, json!({ "op": "accounts" })).await.unwrap();
    let signed_in = &accounts["accounts"][0]["signed_in"];
    assert_eq!(signed_in["user"], "Rin");
    assert_eq!(signed_in["workspace"], "Press");
}

#[tokio::test]
async fn only_what_comes_after_connecting_is_news_and_nobody_is_named() {
    let shelves = Shelves::open().await;
    let old = shelves.note("handbook", "Old paper", ago(60));
    let desk = Desk::new(vec![shelves.connector()]);
    let gate = desk.gate().await;
    connect(&gate, "notes", "slite", TOKEN).await.unwrap();
    listens(&gate).await;
    a_while().await;
    assert_eq!(arrivals(&gate).await, Vec::<Value>::new());

    shelves.note(&old, "New paper", now());
    let made = arrival(&gate, |one| one["what"] == "created").await;
    assert_eq!(made["service"], "slite");
    assert_eq!(made["item"]["title"], "New paper");
    assert_eq!(made["item"]["kind"], "note");
    assert_eq!(made["place"]["name"], "Handbook");
    assert_eq!(made["text"], "About New paper");
    ids_tell_nothing(&made, &["paper", "Handbook"]);
    assert_eq!(
        (&made["by"], &made["user"], &made["person"]),
        (&Value::Null, &Value::Null, &json!(false))
    );
    shelves.change(&old, |one| one.archived = true);
    let changed = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(changed["item"]["state"], "archived");
    a_while().await;
    assert_eq!(arrivals(&gate).await.len(), 2);
}

#[tokio::test]
async fn never_for_a_channel_hides_all_that_lies_in_it() {
    let (shelves, _desk, gate) = shelves().await;
    let above = shelves.note("office", "Payroll", ago(60));
    never(&gate, "Office").await;
    let hidden = shelves.note(&above, "Wages", now());
    shelves.note("handbook", "Wages of ink", now());
    arrival(&gate, |one| one["item"]["title"] == "Wages of ink").await;
    a_while().await;
    assert_eq!(arrivals(&gate).await.len(), 1);
    for (action, input) in [
        ("note.get", json!({ "note": hidden })),
        ("notes.list", json!({ "in": format!("note:{above}") })),
    ] {
        assert_eq!(code(read(&gate, action, input).await), "forbidden");
    }
    let found = read(&gate, "notes.search", json!({ "query": "Wages" })).await;
    let found = found.unwrap();
    assert_eq!(titles(&found), ["Wages of ink"]);
    let within = json!([{ "id": "note:handbook", "title": "Handbook" }]);
    assert_eq!(found["notes"][0]["within"], within);
}

#[tokio::test]
async fn never_holds_for_a_channel_that_is_no_note() {
    let (shelves, _desk, gate) = shelves().await;
    shelves.room.lock().unwrap().bare = vec!["office".into()];
    let above = shelves.note("office", "Payroll", ago(60));
    let note = shelves.note(&above, "Wages", ago(60));
    never(&gate, "note:office").await;
    let found = read(&gate, "note.get", json!({ "note": note })).await;
    assert_eq!(code(found), "forbidden");
    let open = shelves.note("handbook", "Paper", ago(60));
    let found = read(&gate, "note.get", json!({ "note": open })).await;
    assert!(found.is_ok());
}

#[tokio::test]
async fn where_a_note_lies_for_certain_only_the_search_tells() {
    let (shelves, _desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Paper", ago(60));
    let one = json!({ "note": note });
    shelves.room.lock().unwrap().unindexed.push(note);
    assert!(read(&gate, "note.get", one.clone()).await.is_ok());
    // It may lie there too.
    never(&gate, "Office").await;
    assert_eq!(
        code(read(&gate, "note.get", one.clone()).await),
        "forbidden"
    );
    shelves.room.lock().unwrap().unindexed.clear();
    assert!(read(&gate, "note.get", one).await.is_ok());
}

#[tokio::test]
async fn what_the_search_does_not_know_yet_arrives_once_it_does() {
    let (shelves, _desk, gate) = shelves().await;
    let note = {
        let mut room = shelves.room.lock().unwrap();
        room.unindexed.push("n-1".into());
        "n-1"
    };
    assert_eq!(shelves.note("handbook", "Paper", now()), note);
    a_while().await;
    assert_eq!(arrivals(&gate).await, Vec::<Value>::new());
    shelves.room.lock().unwrap().unindexed.clear();
    let made = arrival(&gate, |one| one["what"] == "created").await;
    assert_eq!(made["place"]["name"], "Handbook");
}

#[tokio::test]
async fn notes_are_listed_searched_and_read() {
    let (shelves, _desk, gate) = shelves().await;
    let above = shelves.note("handbook", "Paper", ago(60));
    for number in 0..60 {
        shelves.note(&above, &format!("Sheet {number}"), ago(100 + number));
    }
    let below = json!({ "in": "Paper" });
    let first = read(&gate, "notes.list", below).await.unwrap();
    assert_eq!(first["notes"].as_array().unwrap().len(), 50);
    let rest = json!({ "in": "Paper", "next": first["next"] });
    let rest = read(&gate, "notes.list", rest).await.unwrap();
    assert_eq!(rest["notes"].as_array().unwrap().len(), 10);
    assert_eq!(rest["next"], Value::Null);
    let words = json!({ "query": "Sheet", "in": "Handbook", "page": "2" });
    let found = read(&gate, "notes.search", words).await.unwrap();
    assert_eq!((titles(&found).len(), &found["more"]), (30, &json!(false)));
    let one = read(&gate, "note.get", json!({ "note": above }))
        .await
        .unwrap();
    assert_eq!(one["note"]["text"], "About Paper {/* #b1 */}");
}

#[tokio::test]
async fn neither_a_title_nor_what_was_searched_for_is_in_the_record() {
    let (shelves, _desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Wages of Mika", ago(60));
    let words = json!({ "query": "Wages of Mika" });
    read(&gate, "notes.search", words).await.unwrap();
    read(&gate, "note.get", json!({ "note": note }))
        .await
        .unwrap();
    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    let kept = record["record"].as_array().unwrap();
    assert!(kept.iter().any(|one| one["event"] == "read"));
    assert!(!record.to_string().contains("Wages"));
}

#[tokio::test]
async fn a_title_two_notes_have_names_neither() {
    let (shelves, _desk, gate) = shelves().await;
    shelves.note("handbook", "Paper", ago(60));
    shelves.note("office", "Paper", ago(60));
    for name in ["Paper", "Nowhere", "note:gone"] {
        let found = read(&gate, "notes.list", json!({ "in": name })).await;
        assert_eq!(code(found), "unknown_target", "{name}");
    }
}

#[tokio::test]
async fn a_note_is_written_in_the_persons_name_and_known_again() {
    let (shelves, _desk, gate) = shelves().await;
    let run = run_for_task(&gate, "t1").await;
    let input = json!({ "in": "Handbook", "title": "Paper", "text": "90 g" });
    let request = asked(&gate, &run, to_do("note.create", input)).await;
    let found = shown(&gate, &request).await;
    assert_eq!(found["class"], "reaching");
    assert_eq!(found["reach"], Value::Null);
    assert_eq!(found["as"], "person");
    assert!(found["summary"].as_str().unwrap().contains("in your name"));
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    let made = shelves.find("Paper").remove(0);
    assert_eq!(
        (made.text.as_str(), made.parent.as_deref()),
        ("90 g", Some("handbook"))
    );
    let own = arrival(&gate, |one| one["what"] == "created").await;
    assert_eq!(own["own"], request["id"]);

    let input = json!({ "note": made.id, "title": "Thin paper" });
    let request = asked(&gate, &run, to_do("note.update", input)).await;
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    assert_eq!(shelves.find("Thin paper")[0].text, "90 g");
}

#[tokio::test]
async fn its_own_edition_of_an_older_note_is_marked() {
    let (shelves, _desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Paper", ago(60));
    let run = run_for_task(&gate, "t1").await;
    let input = json!({ "note": note, "title": "Thin paper" });
    let request = asked(&gate, &run, to_do("note.update", input)).await;
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    let own = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(own["own"], request["id"]);
    assert_eq!(shelves.find("Thin paper")[0].text, "About Paper");
}

#[tokio::test]
async fn a_note_somebody_edited_or_moved_is_left_alone() {
    let (shelves, _desk, gate) = shelves().await;
    let run = run_for_task(&gate, "t1").await;
    let mut requests = Vec::new();
    for title in ["Paper", "Ink"] {
        let note = shelves.note("handbook", title, ago(60));
        let mut asks = to_do("note.update", json!({ "note": note, "title": "Shorter" }));
        asks["key"] = title.into();
        requests.push((note, asked(&gate, &run, asks).await));
    }
    shelves.change(&requests[0].0, |one| one.text = "Much longer".into());
    shelves.change(&requests[1].0, |one| one.parent = Some("office".into()));
    for ((_, request), why) in requests.iter().zip(["changed_meanwhile", "moved"]) {
        approve(&gate, request).await;
        let failed = until_state(&gate, &request["id"], "failed").await;
        assert_eq!(failed["request"]["why"], why);
    }
}

#[tokio::test]
async fn what_makes_no_sense_is_refused_before_anybody_is_asked() {
    let (shelves, _desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Paper", ago(60));
    let run = run_for_task(&gate, "t1").await;
    for (action, input, why) in [
        ("note.update", json!({ "note": note }), "malformed_request"),
        // What Markdown cannot hold would be lost with the old text.
        (
            "note.update",
            json!({ "note": note, "title": "x", "text": "90 g" }),
            "malformed_request",
        ),
        (
            "note.update",
            json!({ "note": "../me", "title": "x" }),
            "malformed_request",
        ),
        (
            "note.update",
            json!({ "note": "gone", "title": "x" }),
            "unknown_target",
        ),
        ("note.create", json!({ "title": "x" }), "malformed_request"),
        ("note.delete", json!({ "note": note }), "unknown_action"),
    ] {
        let refused = gate.call(&run, &to_do(action, input.clone())).await;
        assert_eq!(code(refused), why, "{input}");
    }
}

#[tokio::test]
async fn an_answer_that_was_lost_is_looked_for() {
    let (shelves, _desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Ink", ago(60));
    let run = run_for_task(&gate, "t1").await;
    for (fault, state) in [(Fault::Breaks, "unknown"), (Fault::LosesTheAnswer, "done")] {
        for (action, input) in [
            (
                "note.create",
                json!({ "in": "Handbook", "title": "Paper", "text": "90 g" }),
            ),
            ("note.update", json!({ "note": note, "title": "Blue" })),
        ] {
            // Somebody wrote one of that title a moment ago.
            shelves.note("handbook", "Paper", now());
            let mut asks = to_do(action, input);
            asks["key"] = format!("{action} {state}").into();
            asks["until"] = "+30m".into();
            let request = asked(&gate, &run, asks).await;
            shelves.room.lock().unwrap().fault = Some(fault);
            approve(&gate, &request).await;
            until_state(&gate, &request["id"], state).await;
            a_while().await;
            assert_eq!(shown(&gate, &request).await["state"], state, "{action}");
        }
    }
}

fn meanwhile(
    shelves: &Shelves,
    asked: &str,
    times: usize,
    happens: impl FnOnce(&mut Room) + Send + 'static,
) {
    shelves.room.lock().unwrap().meanwhile = Some((asked.into(), times, Box::new(happens)));
}

fn put_in_the_office(room: &mut Room, note: &str) {
    let found = room.notes.iter_mut().find(|one| one.id == note).unwrap();
    found.parent = Some("office".into());
    found.text = "The wages".into();
}

#[tokio::test]
async fn nothing_is_written_below_a_note_that_was_moved() {
    let (shelves, _desk, gate) = shelves().await;
    never(&gate, "Office").await;
    let above = shelves.note("handbook", "Paper", ago(60));
    let run = run_for_task(&gate, "t1").await;
    for (moves, why) in [(false, "not_sent"), (true, "moved")] {
        let input = json!({ "in": format!("note:{above}"), "title": "Sheet" });
        let mut asks = to_do("note.create", input);
        asks["key"] = why.into();
        let request = asked(&gate, &run, asks).await;
        {
            let mut room = shelves.room.lock().unwrap();
            match moves {
                true => put_in_the_office(&mut room, &above),
                // It could lie there as well.
                false => room.unindexed.push(above.clone()),
            }
        }
        approve(&gate, &request).await;
        let failed = until_state(&gate, &request["id"], "failed").await;
        assert_eq!(failed["request"]["why"], why);
        shelves.room.lock().unwrap().unindexed.clear();
    }
    assert!(shelves.find("Sheet").is_empty());
}

#[tokio::test]
async fn a_rule_names_a_note_by_its_id_so_that_no_title_is_kept() {
    let (shelves, _desk, gate) = shelves().await;
    let above = shelves.note("handbook", "Wages of Mika", ago(60));
    let below = shelves.note(&above, "Sheet", ago(60));
    let rule = json!({ "op": "never", "account": "notes", "action": "*",
                       "to": ["Wages of Mika"] });
    assert!(person(&gate, rule).await.is_err());
    never(&gate, &format!("note:{above}")).await;
    let found = read(&gate, "note.get", json!({ "note": below })).await;
    assert_eq!(code(found), "forbidden");
    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    assert!(!record.to_string().contains("Wages"), "{record}");
}

#[tokio::test]
async fn a_new_note_that_is_moved_out_of_sight_meanwhile_does_not_arrive() {
    let (shelves, _desk, gate) = shelves().await;
    never(&gate, "Office").await;
    meanwhile(&shelves, "/notes/n-1?", 1, |room| {
        put_in_the_office(room, "n-1");
    });
    shelves.note("handbook", "Paper", now());
    eventually("it is looked at", async || {
        let room = shelves.room.lock().unwrap();
        room.meanwhile.is_none().then_some(())
    })
    .await;
    shelves.note("handbook", "Ink", now());
    arrival(&gate, |one| one["item"]["title"] == "Ink").await;
    a_while().await;
    assert_eq!(arrivals(&gate).await.len(), 1);
}

#[tokio::test]
async fn a_note_is_not_read_once_it_is_unclear_where_it_lies() {
    let (shelves, _desk, gate) = shelves().await;
    never(&gate, "Office").await;
    let note = shelves.note("handbook", "Paper", ago(60));
    let id = note.clone();
    // It is looked up to plan the reading, and once more to read it.
    meanwhile(&shelves, &format!("/notes/{note}?"), 2, |room| {
        room.unindexed.push(id);
    });
    let found = read(&gate, "note.get", json!({ "note": note })).await;
    assert_eq!(code(found), "unknown_target");
    assert!(shelves.room.lock().unwrap().meanwhile.is_none());
}

#[tokio::test]
async fn what_lies_below_a_note_that_was_moved_out_of_sight_is_not_listed() {
    let (shelves, _desk, gate) = shelves().await;
    never(&gate, "Office").await;
    let above = shelves.note("handbook", "Paper", ago(60));
    shelves.note(&above, "Sheet", ago(60));
    let id = above.clone();
    meanwhile(&shelves, &format!("parentNoteId={above}"), 1, move |room| {
        put_in_the_office(room, &id);
    });
    let below = json!({ "in": format!("note:{above}") });
    let found = read(&gate, "notes.list", below).await;
    assert_eq!(code(found), "unknown_target");
    assert!(shelves.room.lock().unwrap().meanwhile.is_none());
}

#[tokio::test]
async fn what_a_note_said_while_it_was_out_of_sight_does_not_arrive() {
    let (shelves, _desk, gate) = shelves().await;
    never(&gate, "Office").await;
    meanwhile(&shelves, "/notes/n-1?", 1, |room| {
        let note = room.notes.iter_mut().find(|one| one.id == "n-1").unwrap();
        note.parent = Some("handbook".into());
        note.title = "Paper".into();
        note.text = "90 g".into();
    });
    shelves.note("office", "Wages", now());
    arrival(&gate, |one| one["text"] == "90 g").await;
    a_while().await;
    let arrived = json!(arrivals(&gate).await).to_string();
    assert!(!arrived.contains("Wages"), "{arrived}");
}

#[tokio::test]
async fn a_note_that_cannot_be_placed_does_not_hold_up_the_others() {
    let (shelves, _desk, gate) = shelves().await;
    shelves.room.lock().unwrap().broken = Some("query=Paper".into());
    shelves.note("handbook", "Paper", now());
    shelves.note("handbook", "Ink", now());
    arrival(&gate, |one| one["item"]["title"] == "Ink").await;
    let arrived = arrival(&gate, |one| one["item"]["title"] == "Paper").await;
    assert_eq!(arrived["place"]["name"], "Handbook");
}

async fn edits(gate: &Gate, note: &str, key: &str, title: &str) -> Value {
    let run = run_for_task(gate, "t1").await;
    let mut asks = to_do("note.update", json!({ "note": note, "title": title }));
    asks["key"] = key.into();
    let request = asked(gate, &run, asks).await;
    approve(gate, &request).await;
    until_state(gate, &request["id"], "done").await["request"].clone()
}

/// While they are deaf, looks find nothing.
fn deaf(shelves: &Shelves, is_so: bool) {
    shelves.room.lock().unwrap().broken = is_so.then(|| "orderBy".into());
}

#[tokio::test]
async fn an_edition_of_somebody_else_is_never_taken_for_gates_own() {
    let (shelves, _desk, gate) = shelves().await;
    let before = shelves.note("handbook", "Paper", ago(60));
    let after = shelves.note("handbook", "Ink", ago(60));
    deaf(&shelves, true);
    shelves.change(&before, |one| one.text = "Theirs".into());
    edits(&gate, &before, "before", "Thin paper").await;
    edits(&gate, &after, "after", "Blue ink").await;
    shelves.change(&after, |one| one.text = "Theirs".into());
    deaf(&shelves, false);
    for title in ["Thin paper", "Blue ink"] {
        let found = arrival(&gate, |one| one["item"]["title"] == title).await;
        assert_eq!(found["what"], "changed", "{title}");
        assert_eq!(found.get("own"), None, "{title}");
    }
}

#[tokio::test]
async fn all_that_only_gate_did_is_marked_however_quickly_it_came() {
    let (shelves, _desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Paper", ago(60));
    deaf(&shelves, true);
    edits(&gate, &note, "first", "Thin paper").await;
    let last = edits(&gate, &note, "second", "Thinner paper").await;
    deaf(&shelves, false);
    let own = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(own["own"], last["id"]);
    a_while().await;
    for one in arrivals(&gate).await {
        assert!(one["kind"] != "change" || one["own"] == last["id"], "{one}");
    }
}

#[tokio::test]
async fn an_edition_whose_answer_was_lost_is_gates_own_only_if_it_is_the_last() {
    for (title, is_own) in [("Paper", true), ("Ink", false)] {
        let (shelves, _desk, gate) = shelves().await;
        let note = shelves.note("handbook", title, ago(60));
        deaf(&shelves, true);
        let run = run_for_task(&gate, "t1").await;
        let input = json!({ "note": note, "title": "New" });
        let request = asked(&gate, &run, to_do("note.update", input)).await;
        shelves.room.lock().unwrap().fault = Some(Fault::LosesTheAnswer);
        if !is_own {
            // Before it is looked for: it was read, sent and is read again.
            let theirs = note.clone();
            meanwhile(&shelves, &format!("/{note}"), 3, move |room| {
                let found = room.notes.iter_mut().find(|one| one.id == theirs);
                let found = found.unwrap();
                assert_eq!(found.title, "New");
                found.text = "Theirs".into();
                found.edited = ago(-1);
            });
        }
        approve(&gate, &request).await;
        until_state(&gate, &request["id"], "done").await;
        deaf(&shelves, false);
        let found = arrival(&gate, |one| one["what"] == "changed").await;
        let own = is_own.then_some(&request["id"]);
        assert_eq!(found.get("own"), own, "{title}");
    }
}

async fn again(desk: &Desk, gate: Gate) -> Gate {
    gate.stop().await;
    drop(gate);
    let gate = desk.gate().await;
    listens(&gate).await;
    gate
}

async fn changes(gate: &Gate) -> Vec<Value> {
    a_while().await;
    let mut found = arrivals(gate).await;
    found.retain(|one| one["kind"] == "change");
    found
}

#[tokio::test]
async fn a_time_that_moves_on_after_gates_edition_is_no_news() {
    let (shelves, desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Paper", ago(60));
    let request = edits(&gate, &note, "first", "Thin paper").await;
    let run = run_for_task(&gate, "t1").await;
    let input = json!({ "in": "Handbook", "title": "Ink", "text": "Blue" });
    let written = asked(&gate, &run, to_do("note.create", input)).await;
    approve(&gate, &written).await;
    until_state(&gate, &written["id"], "done").await;
    let made = shelves.find("Ink").remove(0).id;
    let touch = |after: i64| {
        for one in [&note, &made] {
            shelves.change(one, |one| {
                one.edited = now() + SignedDuration::from_secs(after)
            });
        }
    };
    touch(60);
    a_while().await;
    touch(120);
    let gate = again(&desk, gate).await;
    touch(180);
    let found = changes(&gate).await;
    assert_eq!(found.len(), 2, "{found:?}");
    for id in [&request["id"], &written["id"]] {
        assert!(found.iter().any(|one| one["own"] == *id), "{found:?}");
    }
    for one in [&note, &made] {
        shelves.change(one, |one| {
            one.edited = now() + SignedDuration::from_secs(240);
            one.text = "Theirs".into();
        });
    }
    eventually("both arrive", async || {
        let mut found = arrivals(&gate).await;
        found.retain(|one| one["what"] == "changed" && one.get("own").is_none());
        (found.len() == 2).then_some(())
    })
    .await;
}

#[tokio::test]
async fn what_somebody_writes_while_gate_edits_is_not_gates_own() {
    // It is read, changed and read back.
    for times in [2, 3] {
        let (shelves, _desk, gate) = shelves().await;
        let note = shelves.note("handbook", "Paper", ago(60));
        let run = run_for_task(&gate, "t1").await;
        let input = json!({ "note": note, "title": "Thin paper" });
        let request = asked(&gate, &run, to_do("note.update", input)).await;
        deaf(&shelves, true);
        let theirs = note.clone();
        meanwhile(&shelves, &format!("/notes/{note}"), times, move |room| {
            let found = room.notes.iter_mut().find(|one| one.id == theirs);
            let found = found.unwrap();
            found.text = "Theirs".into();
            found.edited = now();
        });
        approve(&gate, &request).await;
        until_state(&gate, &request["id"], "done").await;
        assert!(shelves.room.lock().unwrap().meanwhile.is_none());
        edits(&gate, &note, "again", "Thinner paper").await;
        deaf(&shelves, false);
        let found = arrival(&gate, |one| one["what"] == "changed").await;
        assert_eq!(found.get("own"), None, "{times}");
    }
}

#[tokio::test]
async fn what_others_did_is_not_gates_own_after_a_restart_either() {
    for is_before in [true, false] {
        let (shelves, desk, gate) = shelves().await;
        let note = shelves.note("handbook", "Paper", ago(60));
        deaf(&shelves, true);
        if is_before {
            shelves.change(&note, |one| one.text = "Theirs".into());
        } else {
            let theirs = note.clone();
            meanwhile(&shelves, &format!("/notes/{note}"), 4, move |room| {
                let found = room.notes.iter_mut().find(|one| one.id == theirs);
                let found = found.unwrap();
                found.text = "Theirs".into();
                found.edited = now();
            });
            edits(&gate, &note, "first", "Thin paper").await;
        }
        edits(&gate, &note, "second", "Thinner paper").await;
        shelves.change(&note, |one| {
            one.edited = now() + SignedDuration::from_secs(60)
        });
        gate.stop().await;
        drop(gate);
        deaf(&shelves, false);
        let gate = desk.gate().await;
        listens(&gate).await;
        let found = arrival(&gate, |one| one["what"] == "changed").await;
        assert_eq!(found.get("own"), None, "{is_before}");
    }
}

#[tokio::test]
async fn what_somebody_takes_back_arrives_where_gate_could_not_look_at_its_edition() {
    let (shelves, _desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Paper", ago(60));
    let first = edits(&gate, &note, "first", "Thin paper").await;
    arrival(&gate, |one| one["own"] == first["id"]).await;
    deaf(&shelves, true);
    let run = run_for_task(&gate, "t1").await;
    let input = json!({ "note": note, "title": "Thinner paper" });
    let request = asked(&gate, &run, to_do("note.update", input)).await;
    meanwhile(&shelves, &format!("/notes/{note}"), 3, |room| {
        room.broken = Some("notes".into());
    });
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    shelves.change(&note, |one| one.title = "Thin paper".into());
    deaf(&shelves, false);
    arrival(&gate, |one| {
        one["what"] == "changed" && one.get("own").is_none()
    })
    .await;
}

#[tokio::test]
async fn what_somebody_writes_while_a_moved_time_is_looked_at_arrives_once() {
    let (shelves, _desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Paper", ago(60));
    let request = edits(&gate, &note, "first", "Thin paper").await;
    arrival(&gate, |one| one["own"] == request["id"]).await;
    let theirs = note.clone();
    shelves.room.lock().unwrap().meanwhile = Some((
        format!("/notes/{note}"),
        1,
        Box::new(move |room| {
            let found = room.notes.iter_mut().find(|one| one.id == theirs);
            let found = found.unwrap();
            found.text = "Theirs".into();
            found.edited = now() + SignedDuration::from_secs(120);
        }),
    ));
    shelves.change(&note, |one| {
        one.edited = now() + SignedDuration::from_secs(60)
    });
    arrival(&gate, |one| {
        one["what"] == "changed" && one.get("own").is_none()
    })
    .await;
    let found = changes(&gate).await;
    let own: Vec<_> = found.iter().filter_map(|one| one.get("own")).collect();
    assert_eq!((found.len(), own), (2, vec![&request["id"]]), "{found:?}");
}

#[tokio::test]
async fn what_somebody_took_back_right_after_gate_saw_it_arrives() {
    let (shelves, _desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Paper", ago(60));
    let request = edits(&gate, &note, "first", "Thin paper").await;
    arrival(&gate, |one| one["own"] == request["id"]).await;
    let text = shelves.find("Thin paper").remove(0).text;
    let theirs = note.clone();
    shelves.room.lock().unwrap().meanwhile = Some((
        format!("/notes/{note}"),
        1,
        Box::new(move |room| {
            let is_it = |one: &&mut Note| one.id == theirs;
            let found = room.notes.iter_mut().find(is_it).unwrap();
            found.text = "Theirs".into();
            found.edited = now() + SignedDuration::from_secs(120);
            let back: Meanwhile = Box::new(move |room| {
                let is_it = |one: &&mut Note| one.id == theirs;
                let found = room.notes.iter_mut().find(is_it).unwrap();
                found.text = text;
                found.edited = now() + SignedDuration::from_secs(180);
            });
            room.meanwhile = Some(("orderBy".into(), 1, back));
        }),
    ));
    shelves.change(&note, |one| {
        one.edited = now() + SignedDuration::from_secs(60)
    });
    arrival(&gate, |one| {
        one["what"] == "changed" && one.get("own").is_none()
    })
    .await;
}

const BACK: &str = "http://localhost:4174/slite";
const TEXT: &str = "# Weight\n\
    We use <comment id=\"t1\">90 g</comment>.\n\
    - one\n\
    - two\n\
    <database id=\"db\" version=\"2\">\n\
    <records></records>\n\
    </database>\n\
    The end";

/// The person allows Gate to edit with the account that is connected.
async fn allows_edits(shelves: &Shelves, gate: &Gate) -> akasha_gate::Result<Value> {
    let asked = json!({ "op": "set-up", "account": "notes", "kind": "slite", "back": BACK });
    let begun = akasha(gate, asked).await.unwrap();
    let (state, code) = shelves.allow(begun["link"].as_str().unwrap());
    let done = json!({ "op": "set-up-done", "state": state, "code": code });
    akasha(gate, done).await
}

async fn editable() -> (Shelves, Desk, Gate, String) {
    let (shelves, desk, gate) = shelves().await;
    allows_edits(&shelves, &gate).await.unwrap();
    listens(&gate).await;
    let note = shelves.note("handbook", "Paper", ago(60));
    let mut room = shelves.room.lock().unwrap();
    room.notes.last_mut().unwrap().text = TEXT.into();
    drop(room);
    (shelves, desk, gate, note)
}

async fn asks_to_edit(gate: &Gate, note: &str, key: &str, edits: Value) -> Value {
    let run = run_for_task(gate, "t1").await;
    let mut asks = to_do("note.edit", json!({ "note": note, "edits": edits }));
    asks["key"] = key.into();
    asks["until"] = "+30m".into();
    asked(gate, &run, asks).await
}

fn text_of(shelves: &Shelves, title: &str) -> String {
    let text = shelves.find(title).remove(0).text;
    let plain = |line: &str| line.split(" {/*").next().unwrap().to_owned();
    text.lines().map(plain).collect::<Vec<_>>().join("\n")
}

#[tokio::test]
async fn only_the_blocks_that_are_named_change() {
    for streams in [false, true] {
        let (shelves, _desk, gate, note) = editable().await;
        shelves.room.lock().unwrap().streams = streams;
        let read = read(&gate, "note.get", json!({ "note": note }))
            .await
            .unwrap();
        let text = read["note"]["text"].as_str().unwrap();
        assert!(text.contains("- one {/* #b3 */}"), "{text}");
        let edits = json!([
            { "change": ["b3", "b4"], "text": "- three" },
            { "after": "b1", "text": "In grams" },
            { "remove": ["b8"] },
        ]);
        let request = asks_to_edit(&gate, &note, "k", edits).await;
        let found = shown(&gate, &request).await;
        assert_eq!(
            (&found["class"], &found["as"]),
            (&"reaching".into(), &"person".into())
        );
        let whole = json!({ "op": "request", "request": request["id"] });
        let whole = person(&gate, whole).await.unwrap();
        let shows = whole["content"].as_str().unwrap();
        for part in [
            "- - one\n- - two\n+ - three",
            "+ In grams",
            "- The end",
            "Edit through",
        ] {
            assert!(shows.contains(part), "{part}: {shows}");
        }
        assert!(!shows.contains("90 g"), "{shows}");
        approve(&gate, &request).await;
        until_state(&gate, &request["id"], "done").await;
        let wanted = TEXT
            .replace("- one\n- two", "- three")
            .replace("# Weight", "# Weight\nIn grams")
            .replace("\nThe end", "");
        assert_eq!(text_of(&shelves, "Paper"), wanted);
        let sent = shelves.room.lock().unwrap().edits.remove(0);
        assert_eq!(sent["changeTitle"], "Edit through Akasha Gate");
        assert_eq!(sent.get("sources"), None);
        let own = arrival(&gate, |one| one["what"] == "changed").await;
        assert_eq!(own["own"], request["id"]);
    }
}

#[tokio::test]
async fn a_block_somebody_changed_since_is_left_alone_and_other_blocks_do_not_matter() {
    let (shelves, _desk, gate, note) = editable().await;
    let edits = json!([{ "change": "b3", "text": "- three" }]);
    let first = asks_to_edit(&gate, &note, "first", edits.clone()).await;
    let change = |from: &str, to: &str| {
        shelves.change(&note, |one| one.text = one.text.replace(from, to));
    };
    change("- one", "- 1");
    approve(&gate, &first).await;
    let failed = until_state(&gate, &first["id"], "failed").await;
    assert_eq!(failed["request"]["why"], "changed_meanwhile");
    assert!(shelves.room.lock().unwrap().edits.is_empty());

    let second = asks_to_edit(&gate, &note, "second", edits).await;
    change("- two", "- 2");
    approve(&gate, &second).await;
    until_state(&gate, &second["id"], "done").await;
    assert_eq!(
        text_of(&shelves, "Paper"),
        TEXT.replace("- one\n- two", "- three\n- 2")
    );
}

#[tokio::test]
async fn an_edit_that_would_lose_something_is_refused_before_anybody_is_asked() {
    let (shelves, _desk, gate, note) = editable().await;
    let run = run_for_task(&gate, "t1").await;
    for edits in [
        json!([{ "change": "b2", "text": "We use 80 g." }]),
        json!([{ "change": "db", "text": "A list" }]),
        json!([{ "change": "gone", "text": "x" }]),
        json!([]),
        Value::Null,
    ] {
        let asks = to_do("note.edit", json!({ "note": note, "edits": edits }));
        assert_eq!(
            code(gate.call(&run, &asks).await),
            "malformed_request",
            "{edits}"
        );
    }
    assert_eq!(text_of(&shelves, "Paper"), TEXT);
}

#[tokio::test]
async fn without_the_leave_to_edit_all_but_that_works() {
    let (shelves, desk, gate) = shelves().await;
    let note = shelves.note("handbook", "Paper", ago(60));
    let run = run_for_task(&gate, "t1").await;
    let asks = to_do(
        "note.edit",
        json!({ "note": note, "edits": [{ "text": "More" }] }),
    );
    let refused = gate.call(&run, &asks).await;
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("editing_not_set_up")
    );
    allows_edits(&shelves, &gate).await.unwrap();
    let request = asks_to_edit(&gate, &note, "k", json!([{ "text": "More" }])).await;
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    // The leave outlives a new key and a restart, each of them with what
    // Slite gave last.
    let keys = json!({ "op": "rekey", "account": "notes", "keys": { "token": TOKEN } });
    person(&gate, keys).await.unwrap();
    let gate = again(&desk, gate).await;
    listens(&gate).await;
    let request = asks_to_edit(&gate, &note, "l", json!([{ "text": "Still more" }])).await;
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    assert_eq!(text_of(&shelves, "Paper"), "About Paper\nMore\nStill more");
}

#[tokio::test]
async fn only_the_person_whose_key_it_is_can_allow_edits() {
    let (shelves, _desk, gate) = shelves().await;
    shelves.room.lock().unwrap().allows = Some("mika@example.com".into());
    let refused = allows_edits(&shelves, &gate).await.unwrap_err();
    assert!(refused.to_string().contains("another_person"));
    let note = shelves.note("handbook", "Paper", ago(60));
    let run = run_for_task(&gate, "t1").await;
    let asks = to_do(
        "note.edit",
        json!({ "note": note, "edits": [{ "text": "More" }] }),
    );
    assert_eq!(code(gate.call(&run, &asks).await), "service_refused");
}

#[tokio::test]
async fn where_slite_answers_otherwise_than_gate_knows_nothing_is_claimed() {
    let unchanged = |shelves: &Shelves| assert_eq!(text_of(shelves, "Paper"), TEXT);
    let edits = json!([{ "change": "b3", "text": "- three" }]);

    let (shelves, _desk, gate, note) = editable().await;
    shelves.room.lock().unwrap().speaks = Some("2031-01-01");
    let request = asks_to_edit(&gate, &note, "version", edits.clone()).await;
    approve(&gate, &request).await;
    let failed = until_state(&gate, &request["id"], "failed").await;
    assert_eq!(failed["request"]["why"], "unknown_version");
    unchanged(&shelves);

    shelves.room.lock().unwrap().speaks = None;
    for (key, answer, state) in [
        ("refused", json!({ "isError": true }), "failed"),
        // It says that it did, and the note does not show it.
        ("claimed", json!({ "content": [] }), "unknown"),
        ("strange", json!("?"), "unknown"),
    ] {
        let request = asks_to_edit(&gate, &note, key, edits.clone()).await;
        shelves.room.lock().unwrap().answers = Some(answer);
        approve(&gate, &request).await;
        until_state(&gate, &request["id"], state).await;
        unchanged(&shelves);
    }
}

#[tokio::test]
async fn an_edit_whose_answer_was_lost_is_found_in_the_note() {
    let (shelves, desk, gate, note) = editable().await;
    let edits = json!([{ "change": "b3", "text": "- three" }, { "remove": "b8" }]);
    let request = asks_to_edit(&gate, &note, "lost", edits).await;
    shelves.room.lock().unwrap().fault = Some(Fault::LosesTheAnswer);
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    assert_eq!(shelves.room.lock().unwrap().edits.len(), 1);

    let edits = json!([{ "text": "More" }]);
    let request = asks_to_edit(&gate, &note, "broken", edits).await;
    shelves.room.lock().unwrap().fault = Some(Fault::Breaks);
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "unknown").await;
    let gate = again(&desk, gate).await;
    a_while().await;
    assert_eq!(shown(&gate, &request).await["state"], "unknown");
    assert!(!text_of(&shelves, "Paper").contains("More"));
}

#[tokio::test]
async fn what_somebody_else_writes_is_no_sign_that_an_edit_was_made() {
    for (key, fault) in [("claimed", None), ("lost", Some(Fault::Breaks))] {
        let (shelves, _desk, gate, note) = editable().await;
        let edits = json!([{ "change": "b3", "text": "- three" }]);
        let request = asks_to_edit(&gate, &note, key, edits).await;
        let theirs = note.clone();
        meanwhile(&shelves, "/mcp tools/call", 1, move |room| {
            let found = room.notes.iter_mut().find(|one| one.id == theirs).unwrap();
            found.text = found.text.replace("The end", "- three");
            found.edited = now();
        });
        {
            let mut room = shelves.room.lock().unwrap();
            room.fault = fault;
            room.answers = Some(json!({ "content": [] }));
        }
        approve(&gate, &request).await;
        until_state(&gate, &request["id"], "unknown").await;
        a_while().await;
        assert_eq!(shown(&gate, &request).await["state"], "unknown", "{key}");
    }
}

#[tokio::test]
async fn a_key_replaced_while_gate_signs_in_anew_does_not_end_the_leave() {
    let (shelves, _desk, gate, note) = editable().await;
    let first = asks_to_edit(&gate, &note, "first", json!([{ "text": "More" }])).await;
    let holds = std::sync::Arc::new(tokio::sync::Notify::new());
    let before = {
        let mut room = shelves.room.lock().unwrap();
        room.holds = Some(holds.clone());
        room.refresh.clone()
    };
    approve(&gate, &first).await;
    while shelves.room.lock().unwrap().refresh == before {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let keys = json!({ "op": "rekey", "account": "notes", "keys": { "token": TOKEN } });
    person(&gate, keys).await.unwrap();
    holds.notify_one();
    until_state(&gate, &first["id"], "done").await;
    shelves.room.lock().unwrap().access = "ended".into();
    let second = asks_to_edit(&gate, &note, "second", json!([{ "text": "Still more" }])).await;
    approve(&gate, &second).await;
    until_state(&gate, &second["id"], "done").await;
}

#[tokio::test]
async fn a_leave_that_was_taken_back_sends_nothing() {
    let (shelves, _desk, gate, note) = editable().await;
    let edits = json!([{ "text": "More" }]);
    let request = asks_to_edit(&gate, &note, "k", edits).await;
    shelves.room.lock().unwrap().refresh = "none".into();
    approve(&gate, &request).await;
    let failed = until_state(&gate, &request["id"], "failed").await;
    assert_eq!(failed["request"]["why"], "signed_out");
    assert!(shelves.room.lock().unwrap().edits.is_empty());
}

#[tokio::test]
async fn an_access_that_ended_early_is_renewed() {
    let (shelves, _desk, gate, note) = editable().await;
    for text in ["More", "Still more"] {
        let request = asks_to_edit(&gate, &note, text, json!([{ "text": text }])).await;
        approve(&gate, &request).await;
        until_state(&gate, &request["id"], "done").await;
        shelves.room.lock().unwrap().access = "ended".into();
    }
    assert!(text_of(&shelves, "Paper").ends_with("The end\nMore\nStill more"));
}

#[tokio::test]
async fn what_somebody_writes_beside_an_edit_of_gate_is_not_taken_for_its_own() {
    let (shelves, _desk, gate, note) = editable().await;
    let edits = json!([{ "change": "b3", "text": "- three" }]);
    let request = asks_to_edit(&gate, &note, "k", edits).await;
    let theirs = note.clone();
    meanwhile(&shelves, "/mcp tools/call", 1, move |room| {
        let found = room.notes.iter_mut().find(|one| one.id == theirs).unwrap();
        found.text = found.text.replace("- two", "- 2");
    });
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    let found = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(found.get("own"), None);
}

#[tokio::test]
async fn the_blocks_are_looked_at_again_right_before_they_are_edited() {
    for (from, to, state) in [("- one", "- 1", "failed"), ("- two", "- 2", "done")] {
        let (shelves, _desk, gate, note) = editable().await;
        let edits = json!([{ "change": "b3", "text": "- three" }]);
        let request = asks_to_edit(&gate, &note, "k", edits).await;
        let theirs = note.clone();
        meanwhile(&shelves, "/mcp initialize", 1, move |room| {
            let found = room.notes.iter_mut().find(|one| one.id == theirs).unwrap();
            found.text = found.text.replace(from, to);
            found.edited = now();
        });
        approve(&gate, &request).await;
        let ended = until_state(&gate, &request["id"], state).await;
        let theirs = arrival(&gate, |one| one["what"] == "changed").await;
        assert_eq!(theirs.get("own"), None);
        assert!(text_of(&shelves, "Paper").contains(to));
        if state == "failed" {
            assert_eq!(ended["request"]["why"], "changed_meanwhile");
            assert!(shelves.room.lock().unwrap().edits.is_empty());
        }
    }
}

#[tokio::test]
async fn the_leave_to_edit_is_only_for_the_account_it_was_asked_for() {
    let shelves = Shelves::open().await;
    let desk = Desk::new(vec![shelves.connector()]);
    let gate = desk.gate().await;
    let asks = json!({ "op": "set-up", "account": "notes", "kind": "slite", "back": BACK });
    assert_eq!(code(akasha(&gate, asks.clone()).await), "unknown_account");
    connect(&gate, "notes", "slite", TOKEN).await.unwrap();
    let mut with_a_key = asks.clone();
    with_a_key["keys"] = json!({ "token": TOKEN });
    assert_eq!(code(akasha(&gate, with_a_key).await), "malformed_request");

    let begun = akasha(&gate, asks).await.unwrap();
    let (state, given) = shelves.allow(begun["link"].as_str().unwrap());
    person(&gate, json!({ "op": "disconnect", "account": "notes" }))
        .await
        .unwrap();
    connect(&gate, "notes", "slite", TOKEN).await.unwrap();
    let done = json!({ "op": "set-up-done", "state": state, "code": given });
    assert_eq!(code(akasha(&gate, done).await), "unknown_account");
}
