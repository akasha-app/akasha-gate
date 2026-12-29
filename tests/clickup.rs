//! ClickUp, against a stand-in.

mod support;

use akasha_gate::Gate;
use jiff::SignedDuration;
use serde_json::{Value, json};
use std::time::Duration;
use support::clickup::{Fault, MIKA, Meanwhile, RIN, TOKEN, Task, Works, ago, now};
use support::*;

async fn works() -> (Works, Desk, Gate) {
    let works = Works::open().await;
    let desk = Desk::new(vec![works.connector()]);
    let gate = desk.gate().await;
    connect(&gate, "works", "clickup", TOKEN).await.unwrap();
    listens(&gate).await;
    (works, desk, gate)
}

async fn read(gate: &Gate, action: &str, input: Value) -> akasha_gate::Result<Value> {
    read_from(gate, "works", action, input).await
}

fn to_do(action: &str, input: Value) -> Value {
    act_in("works", action, input)
}

async fn done(gate: &Gate, action: &str, input: Value) -> Value {
    let run = run_for_task(gate, "t1").await;
    let mut asks = to_do(action, input.clone());
    asks["key"] = input.to_string().into();
    let request = asked(gate, &run, asks).await;
    approve(gate, &request).await;
    until_state(gate, &request["id"], "done").await["request"].clone()
}

async fn refused(gate: &Gate, action: &str, input: Value) -> &'static str {
    let run = run_for_task(gate, "t1").await;
    code(gate.call(&run, &to_do(action, input)).await)
}

async fn never(gate: &Gate, target: &str) {
    let rule = json!({ "op": "never", "account": "works", "action": "*", "to": [target] });
    person(gate, rule).await.unwrap();
}

#[tokio::test]
async fn it_connects_as_the_person_and_says_where() {
    let (_works, _desk, gate) = works().await;
    let accounts = person(&gate, json!({ "op": "accounts" })).await.unwrap();
    let signed_in = &accounts["accounts"][0]["signed_in"];
    assert_eq!(signed_in["user"], "rin");
    assert_eq!(signed_in["workspaces"], json!(["Studio"]));
    let refused = connect(&gate, "other", "clickup", "xoxb-1").await;
    assert_eq!(code(refused), "malformed_request");
}

#[tokio::test]
async fn only_what_comes_after_connecting_is_news() {
    let works = Works::open().await;
    let old = works.task("1", MIKA, "Old paper", ago(60));
    works.comment(&old, MIKA, "said before", None);
    for one in &mut works.room.lock().unwrap().comments {
        one.at = ago(50);
    }
    works.change(&old, |one| {
        one.updated = ago(50);
        one.due = Some(1_799_377_200_000);
    });
    let desk = Desk::new(vec![works.connector()]);
    let gate = desk.gate().await;
    connect(&gate, "works", "clickup", TOKEN).await.unwrap();
    listens(&gate).await;
    a_while().await;
    assert_eq!(arrivals(&gate).await, Vec::<Value>::new());

    works.task("1", MIKA, "New paper", now());
    works.comment(&old, MIKA, "said just now, @rin", None);
    let made = arrival(&gate, |one| one["what"] == "created").await;
    assert_eq!(made["service"], "clickup");
    assert_eq!(made["item"]["title"], "New paper");
    assert_eq!(made["item"]["state"], "to do");
    assert_eq!(made["place"]["name"], "Print/Orders/Paper");
    assert_eq!(made["text"], "About New paper");
    assert_eq!(made["by"], "other");
    assert_eq!(made["person"], false);
    let said = arrival(&gate, |one| one["what"] == "commented").await;
    assert_eq!(said["text"], "said just now, @rin");
    assert_eq!(said["item"]["due"], "2027-01-08T03:00:00Z");
    for one in [&made, &said] {
        ids_tell_nothing(one, &["paper", "mika", "Print"]);
    }
    assert_eq!(said["for_person"], true);
    a_while().await;
    assert_eq!(arrivals(&gate).await.len(), 2);
}

#[tokio::test]
async fn a_new_status_arrives_as_a_change_by_nobody_named() {
    let (works, _desk, gate) = works().await;
    let task = works.task("2", MIKA, "Proof", ago(60));
    works.change(&task, |one| {
        one.status = "complete".into();
        one.assignees.push(RIN);
    });
    let changed = arrival(&gate, |_| true).await;
    assert_eq!(changed["what"], "changed");
    assert_eq!(changed["item"]["closed"], true);
    assert_eq!(changed["user"], Value::Null);
    assert_eq!(changed["for_person"], true);
}

#[tokio::test]
async fn a_reply_below_an_old_comment_arrives() {
    let (works, _desk, gate) = works().await;
    let task = works.task("2", MIKA, "Proof", ago(60));
    let old = works.comment(&task, RIN, "said before", None);
    for one in &mut works.room.lock().unwrap().comments {
        one.at = ago(50);
    }
    works.comment(&task, MIKA, "an answer", Some(old));
    let said = arrival(&gate, |one| one["what"] == "commented").await;
    assert_eq!(said["text"], "an answer");
}

#[tokio::test]
async fn a_look_that_is_cut_short_goes_on_where_it_stopped() {
    let (works, _desk, gate) = works().await;
    arrivals(&gate).await;
    works.room.lock().unwrap().stretch = Some(12);
    for number in 0..30 {
        works.task("2", MIKA, &format!("Proof {number}"), now());
    }
    eventually("all arrive", async || {
        (arrivals(&gate).await.len() == 30).then_some(())
    })
    .await;
}

#[tokio::test]
async fn never_for_a_space_hides_all_that_lies_in_it() {
    let (works, _desk, gate) = works().await;
    never(&gate, "Print").await;
    let hidden = works.task("1", MIKA, "Paper", now());
    // It lies in an open list and is shown in one that is not.
    let also = works.task("3", MIKA, "Both", now());
    works.change(&also, |one| one.also_in = vec!["2"]);
    works.task("3", MIKA, "Wages", now());
    arrival(&gate, |one| one["item"]["title"] == "Wages").await;
    a_while().await;
    for arrived in arrivals(&gate).await {
        assert_eq!(arrived["item"]["title"], "Wages");
    }
    let one = json!({ "task": hidden });
    for action in ["task.get", "comments.list"] {
        assert_eq!(code(read(&gate, action, one.clone()).await), "forbidden");
    }
    let everything = json!({ "in": "Studio" });
    let found = read(&gate, "tasks.list", everything).await.unwrap();
    let titles: Vec<_> = found["tasks"].as_array().unwrap().iter().collect();
    assert_eq!(titles.len(), 1, "{found}");
    assert_eq!(titles[0]["title"], "Wages");
    let found = read(&gate, "places.list", json!({})).await.unwrap();
    assert!(!found.to_string().contains("Print"), "{found}");
}

#[tokio::test]
async fn a_place_is_found_by_its_path_or_its_id() {
    let (works, _desk, gate) = works().await;
    works.task("1", MIKA, "Paper", now());
    works.task("2", MIKA, "Proof", now());
    for (place, count) in [
        ("Print/Orders/Paper", 1),
        ("list:1", 1),
        ("folder:11", 1),
        ("Print", 2),
        ("Studio", 2),
    ] {
        let found = read(&gate, "tasks.list", json!({ "in": place })).await;
        let found = found.unwrap_or_else(|error| panic!("{place}: {error}"));
        assert_eq!(found["tasks"].as_array().unwrap().len(), count, "{place}");
    }
    let nowhere = read(&gate, "tasks.list", json!({ "in": "Paper" })).await;
    assert_eq!(code(nowhere), "unknown_target");
}

#[tokio::test]
async fn a_task_is_read_with_its_comments_and_what_its_status_can_be() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    for number in 0..60 {
        works.comment(&task, MIKA, &format!("word {number}"), None);
    }
    let one = json!({ "task": task });
    let found = read(&gate, "task.get", one.clone()).await.unwrap();
    assert_eq!(found["task"]["text"], "About Paper");
    assert_eq!(found["task"]["statuses"][1], "at the press");
    let found = read(&gate, "comments.list", one).await.unwrap();
    assert_eq!(found["comments"].as_array().unwrap().len(), 60);
    assert_eq!(found["comments"][59]["text"], "word 59");
    assert_eq!(found["more"], false);
}

#[tokio::test]
async fn a_task_is_made_in_the_persons_name_and_known_again() {
    let (works, _desk, gate) = works().await;
    let run = run_for_task(&gate, "t1").await;
    let input = json!({ "in": "Print/Proofs", "title": "Read the proof", "text": "By Friday",
                        "status": "At the press", "assignees": "mika", "due": "2027-01-08" });
    let request = asked(&gate, &run, to_do("task.create", input)).await;
    let found = shown(&gate, &request).await;
    assert_eq!(found["class"], "reaching");
    assert_eq!(found["reach"]["people"], 2);
    assert_eq!(found["reach"]["outside"], 1);
    assert_eq!(found["reach"]["public"], false);
    assert_eq!(found["as"], "person");
    assert_eq!(found["notifies"], json!(["mika"]));
    assert!(found["summary"].as_str().unwrap().contains("in your name"));
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    let made = works.room.lock().unwrap().tasks[0].clone();
    assert_eq!(made.name, "Read the proof");
    assert_eq!(made.text, "By Friday");
    assert_eq!(made.status, "at the press");
    assert_eq!(made.assignees, [MIKA]);
    assert!(made.due.is_some());
    let own = arrival(&gate, |one| one["what"] == "created").await;
    assert_eq!(own["own"], request["id"]);
    works.comment(&made.id, MIKA, "read", None);
    let said = arrival(&gate, |one| one["what"] == "commented").await;
    assert_eq!(said["about"]["request"], request["id"]);
}

#[tokio::test]
async fn who_may_look_into_a_private_space_is_unknown() {
    let (_works, _desk, gate) = works().await;
    let run = run_for_task(&gate, "t1").await;
    let input = json!({ "in": "Office/Payroll", "title": "Wages" });
    let request = asked(&gate, &run, to_do("task.create", input)).await;
    assert_eq!(shown(&gate, &request).await["reach"], Value::Null);
}

#[tokio::test]
async fn a_task_is_changed_at_once_in_all_that_was_agreed_to() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    let input =
        json!({ "task": task, "status": "complete", "assign": "me", "title": "Thin paper" });
    let request = done(&gate, "task.update", input).await;
    let after = works.room.lock().unwrap().tasks[0].clone();
    assert_eq!(after.status, "complete");
    assert_eq!(after.assignees, [RIN]);
    assert_eq!(after.name, "Thin paper");
    assert_eq!(after.text, "About Paper");
    let own = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(own["own"], request["id"]);
}

#[tokio::test]
async fn what_makes_no_sense_is_refused_before_anybody_is_asked() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    for (action, input, why) in [
        ("task.update", json!({ "task": task }), "malformed_request"),
        (
            "task.update",
            json!({ "task": task, "status": "gone" }),
            "malformed_request",
        ),
        (
            "task.update",
            json!({ "task": task, "assign": "nobody" }),
            "malformed_request",
        ),
        (
            "task.update",
            json!({ "task": task, "due": "friday" }),
            "malformed_request",
        ),
        (
            "task.update",
            json!({ "task": "../user", "title": "x" }),
            "malformed_request",
        ),
        (
            "task.create",
            json!({ "in": "Print", "title": "x" }),
            "malformed_request",
        ),
        (
            "comment.post",
            json!({ "task": "86a9", "text": "x" }),
            "unknown_target",
        ),
        ("task.delete", json!({ "task": task }), "unknown_action"),
    ] {
        assert_eq!(refused(&gate, action, input.clone()).await, why, "{input}");
    }
}

#[tokio::test]
async fn a_text_somebody_changed_or_a_task_somebody_moved_is_left_alone() {
    let (works, _desk, gate) = works().await;
    let run = run_for_task(&gate, "t1").await;
    let text = works.task("1", MIKA, "Paper", ago(60));
    let moved = works.task("1", MIKA, "Ink", ago(60));
    let shorter = json!({ "task": text, "text": "Shorter" });
    let shorter = asked(&gate, &run, to_do("task.update", shorter)).await;
    let mut said = to_do("comment.post", json!({ "task": moved, "text": "Blue" }));
    said["key"] = "other".into();
    let said = asked(&gate, &run, said).await;
    works.change(&text, |one| one.text = "Much longer".into());
    works.change(&moved, |one| one.list = "3");
    for (request, why) in [(shorter, "changed_meanwhile"), (said, "moved")] {
        approve(&gate, &request).await;
        let failed = until_state(&gate, &request["id"], "failed").await;
        assert_eq!(failed["request"]["why"], why);
    }
    assert!(works.room.lock().unwrap().comments.is_empty());
}

#[tokio::test]
async fn a_comment_names_whom_it_tells_and_can_be_put_another_way() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    works.change(&task, |one| one.public = true);
    let first = works.comment(&task, MIKA, "Which one?", None);
    let run = run_for_task(&gate, "t1").await;
    let input = json!({ "task": task, "text": "90 g", "reply_to": first.to_string() });
    let request = asked(&gate, &run, to_do("comment.post", input)).await;
    let told = shown(&gate, &request).await["notifies"].to_string();
    assert!(
        told.contains("mika") && told.contains("public link"),
        "{told}"
    );
    let answer = json!({ "op": "approve", "request": request["ref"], "text": "80 g" });
    person(&gate, answer).await.unwrap();
    until_state(&gate, &request["id"], "done").await;
    assert_eq!(shown(&gate, &request).await["notifies"].to_string(), told);
    let said = works.room.lock().unwrap().comments[1].clone();
    assert_eq!((said.text.as_str(), said.below), ("80 g", Some(first)));
    let own = arrival(&gate, |one| one["text"] == "80 g").await;
    assert_eq!(own["own"], request["id"]);
}

#[tokio::test]
async fn an_answer_that_was_lost_is_looked_for() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    works.comment(&task, MIKA, "90 g", None);
    let run = run_for_task(&gate, "t1").await;
    for (action, input) in [
        (
            "task.create",
            json!({ "in": "Print/Proofs", "title": "Proof" }),
        ),
        ("comment.post", json!({ "task": task, "text": "90 g" })),
        (
            "task.update",
            json!({ "task": task, "status": "complete", "due": "2027-01-08" }),
        ),
    ] {
        let request = asked(&gate, &run, to_do(action, input)).await;
        works.room.lock().unwrap().fault = Some(Fault::LosesTheAnswer);
        approve(&gate, &request).await;
        until_state(&gate, &request["id"], "done").await;
    }
    let room = works.room.lock().unwrap();
    assert_eq!((room.tasks.len(), room.comments.len()), (2, 2));
}

#[tokio::test]
async fn what_was_not_done_is_not_taken_for_done() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    // The person wrote the same themselves a moment ago.
    works.comment(&task, RIN, "90 g", None);
    works.task("2", RIN, "Proof", now());
    let run = run_for_task(&gate, "t1").await;
    for (action, input) in [
        (
            "task.create",
            json!({ "in": "Print/Proofs", "title": "Proof" }),
        ),
        ("comment.post", json!({ "task": task, "text": "90 g" })),
        ("task.update", json!({ "task": task, "status": "complete" })),
    ] {
        let request = asked(&gate, &run, to_do(action, input)).await;
        works.room.lock().unwrap().fault = Some(Fault::Breaks);
        approve(&gate, &request).await;
        eventually("Gate has looked", async || {
            (shown(&gate, &request).await["why"] == "not_found").then_some(())
        })
        .await;
    }
}

#[tokio::test]
async fn nothing_is_made_in_a_list_that_was_moved() {
    let (works, _desk, gate) = works().await;
    never(&gate, "Print/Orders").await;
    let run = run_for_task(&gate, "t1").await;
    let input = json!({ "in": "Print/Proofs", "title": "Proof" });
    let request = asked(&gate, &run, to_do("task.create", input)).await;
    works.move_list("2", |one| one.folder = Some(("11", "Orders")));
    approve(&gate, &request).await;
    let failed = until_state(&gate, &request["id"], "failed").await;
    assert_eq!(failed["request"]["why"], "moved");
    assert!(works.room.lock().unwrap().tasks.is_empty());
}

#[tokio::test]
async fn never_holds_for_a_list_that_was_just_moved_there() {
    let (works, _desk, gate) = works().await;
    never(&gate, "Office").await;
    read(&gate, "places.list", json!({})).await.unwrap();
    works.move_list("2", |one| one.space = "22");
    let found = read(&gate, "places.list", json!({})).await.unwrap();
    assert!(!found.to_string().contains("Proofs"), "{found}");
    let both = works.task("1", MIKA, "Both", ago(60));
    works.change(&both, |one| {
        one.also_in = vec!["2"];
        one.created = now();
    });
    works.task("1", MIKA, "Paper", now());
    arrival(&gate, |one| one["item"]["title"] == "Paper").await;
    a_while().await;
    let arrived = arrivals(&gate).await;
    assert!(arrived.iter().all(|one| one["item"]["title"] == "Paper"));
    let found = read(&gate, "task.get", json!({ "task": both })).await;
    assert_eq!(code(found), "forbidden");
}

#[tokio::test]
async fn what_is_said_after_a_task_was_moved_out_of_sight_does_not_arrive() {
    let (works, _desk, gate) = works().await;
    never(&gate, "Office").await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    let id = task.clone();
    works.room.lock().unwrap().meanwhile = Some((
        format!("/task/{task}/comment"),
        1,
        Box::new(move |room| {
            let task = room.tasks.iter_mut().find(|one| one.id == id).unwrap();
            task.list = "3";
            room.comments[0].text = "The wages".into();
        }),
    ));
    works.comment(&task, MIKA, "The paper", None);
    eventually("it is looked at", async || {
        works.room.lock().unwrap().meanwhile.is_none().then_some(())
    })
    .await;
    works.task("1", MIKA, "Ink", now());
    arrival(&gate, |one| one["item"]["title"] == "Ink").await;
    a_while().await;
    assert_eq!(arrivals(&gate).await.len(), 1);
}

#[tokio::test]
async fn never_for_a_workspace_hides_who_is_there() {
    let (_works, _desk, gate) = works().await;
    let found = read(&gate, "people.list", json!({})).await.unwrap();
    assert_eq!(found["people"].as_array().unwrap().len(), 3);
    never(&gate, "Studio").await;
    let found = read(&gate, "people.list", json!({})).await.unwrap();
    assert_eq!(found["people"], json!([]));
}

#[tokio::test]
async fn what_a_task_said_while_it_was_out_of_sight_does_not_arrive() {
    let (works, _desk, gate) = works().await;
    never(&gate, "Office").await;
    works.room.lock().unwrap().meanwhile = Some((
        "/task/86a101/comment".into(),
        1,
        Box::new(|room| {
            let task = &mut room.tasks[0];
            task.list = "1";
            task.name = "Paper".into();
            task.text = "90 g".into();
        }),
    ));
    let task = works.task("3", MIKA, "Wages", now());
    assert_eq!(task, "86a101");
    works.comment(&task, MIKA, "Now open", None);
    arrival(&gate, |one| one["text"] == "Now open").await;
    a_while().await;
    let arrived = json!(arrivals(&gate).await).to_string();
    assert!(!arrived.contains("Wages"), "{arrived}");
}

#[tokio::test]
async fn a_task_that_cannot_be_opened_does_not_hold_up_the_others() {
    for broken in ["/task/86a101?", "/list/2"] {
        let (works, _desk, gate) = works().await;
        works.room.lock().unwrap().broken = Some(broken.into());
        let task = works.task("1", MIKA, "Paper", now());
        assert_eq!(task, "86a101");
        works.change(&task, |one| one.also_in = vec!["2"]);
        works.comment(&task, MIKA, "90 g", None);
        works.task("1", MIKA, "Ink", now());
        arrival(&gate, |one| one["item"]["title"] == "Ink").await;
        arrival(&gate, |one| one["item"]["title"] == "Paper").await;
        arrival(&gate, |one| one["kind"] == "gap").await;
    }
}

/// While they are deaf, looks find nothing.
fn deaf(works: &Works, is_so: bool) {
    works.room.lock().unwrap().broken = is_so.then(|| "order_by".into());
}

#[tokio::test]
async fn a_change_of_somebody_else_is_never_taken_for_gates_own() {
    let (works, _desk, gate) = works().await;
    let titles = ["Paper", "Ink", "Glue"];
    let [before, after, said] = titles.map(|title| works.task("1", MIKA, title, ago(60)));
    let theirs = |task: &str| works.change(task, |one| one.status = "complete".into());
    deaf(&works, true);
    theirs(&before);
    let input = json!({ "task": before, "assign": "me" });
    done(&gate, "task.update", input).await;
    let input = json!({ "task": after, "assign": "me" });
    done(&gate, "task.update", input).await;
    theirs(&after);
    theirs(&said);
    let input = json!({ "task": said, "text": "90 g" });
    let comment = done(&gate, "comment.post", input).await;
    deaf(&works, false);
    for title in titles {
        let is_it = |one: &Value| one["item"]["title"] == title && one["what"] == "changed";
        let found = arrival(&gate, is_it).await;
        assert_eq!(found.get("own"), None, "{title}");
    }
    let own = arrival(&gate, |one| one["what"] == "commented").await;
    assert_eq!(own["own"], comment["id"]);
}

#[tokio::test]
async fn all_that_only_gate_did_is_marked_however_quickly_it_came() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    deaf(&works, true);
    let input = json!({ "task": task, "text": "90 g" });
    done(&gate, "comment.post", input).await;
    for status in ["at the press", "complete"] {
        let input = json!({ "task": task, "status": status });
        done(&gate, "task.update", input).await;
    }
    deaf(&works, false);
    arrival(&gate, |one| one["what"] == "commented").await;
    a_while().await;
    for one in arrivals(&gate).await {
        assert!(one["kind"] != "change" || one["own"].is_number(), "{one}");
    }
}

#[tokio::test]
async fn somebody_elses_comment_before_gates_change_arrives_once() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    deaf(&works, true);
    works.comment(&task, MIKA, "80 g?", None);
    let input = json!({ "task": task, "status": "complete" });
    done(&gate, "task.update", input).await;
    deaf(&works, false);
    arrival(&gate, |one| one["text"] == "80 g?").await;
    a_while().await;
    let found = arrivals(&gate).await;
    let changes = found.iter().filter(|one| one["kind"] == "change");
    let theirs: Vec<_> = changes.filter(|one| one.get("own").is_none()).collect();
    assert_eq!(theirs.len(), 1, "{theirs:?}");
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

/// ClickUp says that the task was updated, and nothing in it is new.
fn touch(works: &Works, task: &str) {
    let later = now() + SignedDuration::from_secs(60);
    works.change(task, |one| one.updated = one.updated.max(later));
}

#[tokio::test]
async fn a_time_that_moves_on_after_gates_change_is_no_news() {
    for is_seen in [true, false] {
        let (works, desk, gate) = works().await;
        let task = works.task("1", MIKA, "Paper", ago(60));
        deaf(&works, !is_seen);
        let input = json!({ "task": task, "status": "complete" });
        let request = done(&gate, "task.update", input).await;
        if is_seen {
            arrival(&gate, |one| one["what"] == "changed").await;
        }
        touch(&works, &task);
        a_while().await;
        works.change(&task, |one| {
            one.updated = now() + SignedDuration::from_secs(120)
        });
        gate.stop().await;
        drop(gate);
        deaf(&works, false);
        let gate = desk.gate().await;
        listens(&gate).await;
        works.change(&task, |one| {
            one.updated = now() + SignedDuration::from_secs(180)
        });
        let found = changes(&gate).await;
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["own"], request["id"]);

        works.change(&task, |one| {
            one.updated = now() + SignedDuration::from_secs(240);
            one.due = Some(1_800_000_000_000);
        });
        let theirs = arrival(&gate, |one| one["item"]["due"].is_string()).await;
        assert_eq!(theirs.get("own"), None);
        // What they came back to is as new as what they left.
        works.change(&task, |one| {
            one.updated = now() + SignedDuration::from_secs(300);
            one.due = None;
        });
        eventually("that arrives too", async || {
            (arrivals(&gate).await.len() == 3).then_some(())
        })
        .await;
    }
}

#[tokio::test]
async fn a_time_that_moves_on_after_gate_made_or_said_something_is_no_news() {
    let (works, desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    let input = json!({ "task": task, "text": "90 g" });
    done(&gate, "comment.post", input).await;
    let input = json!({ "in": "Print/Proofs", "title": "Proof", "text": "By Monday" });
    done(&gate, "task.create", input).await;
    let made = works.room.lock().unwrap().tasks[1].id.clone();
    let gate = again(&desk, gate).await;
    for one in [&task, &made] {
        touch(&works, one);
    }
    let found = changes(&gate).await;
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().all(|one| one["own"].is_number()), "{found:?}");
    // Seconds after it is told from what Gate did as well.
    works.change(&made, |one| one.watchers.push(MIKA));
    let theirs = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(theirs["item"]["title"], "Proof");
    assert_eq!(theirs.get("own"), None);
}

#[tokio::test]
async fn what_somebody_changed_seconds_after_gates_comment_arrives() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    let input = json!({ "task": task, "text": "90 g" });
    done(&gate, "comment.post", input).await;
    works.change(&task, |one| one.name = "Thin paper".into());
    let theirs = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(theirs["item"]["title"], "Thin paper");
    assert_eq!(theirs.get("own"), None);
}

#[tokio::test]
async fn what_somebody_changes_while_gate_does_is_not_gates_own() {
    // It is read, changed and read back.
    for (action, input, times) in [
        ("task.update", json!({ "assign": "me" }), 3),
        ("task.update", json!({ "assign": "me" }), 2),
        ("comment.post", json!({ "text": "90 g" }), 5),
    ] {
        let (works, _desk, gate) = works().await;
        let task = works.task("1", MIKA, "Paper", ago(60));
        let mut input = input.clone();
        input["task"] = task.clone().into();
        let run = run_for_task(&gate, "t1").await;
        let request = asked(&gate, &run, to_do(action, input)).await;
        let theirs = task.clone();
        works.room.lock().unwrap().meanwhile = Some((
            format!("/task/{task}"),
            times,
            Box::new(move |room| {
                let found = room.tasks.iter_mut().find(|one| one.id == theirs);
                let found = found.unwrap();
                // Gate never touches this one.
                found.public = true;
                found.updated = now();
            }),
        ));
        deaf(&works, true);
        approve(&gate, &request).await;
        until_state(&gate, &request["id"], "done").await;
        assert!(works.room.lock().unwrap().meanwhile.is_none(), "{action}");
        // Another change of Gate's does not cover it.
        let input = json!({ "task": task, "status": "complete" });
        done(&gate, "task.update", input).await;
        deaf(&works, false);
        let found = arrival(&gate, |one| one["what"] == "changed").await;
        assert_eq!(found.get("own"), None, "{action} {times}");
    }
}

#[tokio::test]
async fn what_somebody_changed_beside_gates_comment_is_not_lost_with_a_restart() {
    let (works, desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    let run = run_for_task(&gate, "t1").await;
    let input = json!({ "task": task, "text": "90 g" });
    let request = asked(&gate, &run, to_do("comment.post", input)).await;
    let theirs = task.clone();
    works.room.lock().unwrap().meanwhile = Some((
        format!("/task/{task}"),
        5,
        Box::new(move |room| {
            let found = room.tasks.iter_mut().find(|one| one.id == theirs);
            let found = found.unwrap();
            found.name = "Thin paper".into();
            found.updated = now();
        }),
    ));
    deaf(&works, true);
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    gate.stop().await;
    drop(gate);
    deaf(&works, false);
    let gate = desk.gate().await;
    let theirs = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(theirs.get("own"), None);
}

#[tokio::test]
async fn a_time_that_moves_on_while_gate_changes_the_task_again_is_no_news() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    let input = json!({ "task": task, "status": "at the press" });
    let first = done(&gate, "task.update", input).await;
    arrival(&gate, |one| one["own"] == first["id"]).await;
    let run = run_for_task(&gate, "t1").await;
    let input = json!({ "task": task, "status": "complete" });
    let request = asked(&gate, &run, to_do("task.update", input)).await;
    let touched = task.clone();
    {
        let mut room = works.room.lock().unwrap();
        room.slow = Some(Duration::from_millis(400));
        room.meanwhile = Some((
            format!("/task/{task}"),
            2,
            Box::new(move |room| {
                let found = room.tasks.iter_mut().find(|one| one.id == touched);
                found.unwrap().updated = now();
            }),
        ));
    }
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    arrival(&gate, |one| one["own"] == request["id"]).await;
    let found = changes(&gate).await;
    assert!(found.iter().all(|one| one["own"].is_number()), "{found:?}");
}

#[tokio::test]
async fn what_somebody_changed_before_two_comments_of_gate_outlives_a_restart() {
    let (works, desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    deaf(&works, true);
    works.change(&task, |one| one.name = "Thin paper".into());
    a_while().await;
    let input = |text: &str| json!({ "task": task, "text": text });
    done(&gate, "comment.post", input("90 g")).await;
    gate.stop().await;
    drop(gate);
    // The first look after the restart finds nothing yet either.
    let gate = desk.gate().await;
    done(&gate, "comment.post", input("80 g")).await;
    deaf(&works, false);
    let theirs = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(theirs["item"]["title"], "Thin paper");
    assert_eq!(theirs.get("own"), None);
}

#[tokio::test]
async fn what_somebody_changes_while_a_moved_time_is_looked_at_arrives_once() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    let input = json!({ "task": task, "status": "complete" });
    let request = done(&gate, "task.update", input).await;
    arrival(&gate, |one| one["own"] == request["id"]).await;
    let theirs = task.clone();
    works.room.lock().unwrap().meanwhile = Some((
        format!("/task/{task}"),
        1,
        Box::new(move |room| {
            let found = room.tasks.iter_mut().find(|one| one.id == theirs);
            let found = found.unwrap();
            found.due = Some(1_800_000_000_000);
            found.updated = now() + SignedDuration::from_secs(120);
        }),
    ));
    touch(&works, &task);
    arrival(&gate, |one| one["item"]["due"].is_string()).await;
    let found = changes(&gate).await;
    let own: Vec<_> = found.iter().filter_map(|one| one.get("own")).collect();
    assert_eq!((found.len(), own), (2, vec![&request["id"]]), "{found:?}");
}

#[tokio::test]
async fn what_somebody_took_back_right_after_gate_saw_it_arrives() {
    let (works, _desk, gate) = works().await;
    let task = works.task("1", MIKA, "Paper", ago(60));
    let input = json!({ "task": task, "status": "complete" });
    let request = done(&gate, "task.update", input).await;
    arrival(&gate, |one| one["own"] == request["id"]).await;
    let theirs = task.clone();
    works.room.lock().unwrap().meanwhile = Some((
        format!("/task/{task}"),
        1,
        Box::new(move |room| {
            let is_it = |one: &&mut Task| one.id == theirs;
            let found = room.tasks.iter_mut().find(is_it).unwrap();
            found.due = Some(1_800_000_000_000);
            found.updated = now() + SignedDuration::from_secs(120);
            let back: Meanwhile = Box::new(move |room| {
                let is_it = |one: &&mut Task| one.id == theirs;
                let found = room.tasks.iter_mut().find(is_it).unwrap();
                found.due = None;
                found.updated = now() + SignedDuration::from_secs(180);
            });
            room.meanwhile = Some(("order_by".into(), 1, back));
        }),
    ));
    touch(&works, &task);
    let theirs = arrival(&gate, |one| {
        one["what"] == "changed" && one.get("own").is_none()
    })
    .await;
    assert_eq!(theirs["item"]["due"], Value::Null);
}
