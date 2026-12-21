//! The states of a request, with a made-up service.

mod support;

use akasha_gate::{Entrance, Gate};
use jiff::SignedDuration;
use serde_json::{Value, json};
use std::time::Duration;
use support::board::{Board, Mood};
use support::*;

async fn studio() -> (Board, Desk, Gate) {
    let board = Board::new();
    let desk = Desk::new(vec![std::sync::Arc::new(board.clone())]);
    let gate = desk.gate().await;
    connect(&gate).await;
    (board, desk, gate)
}

async fn connect(gate: &Gate) {
    person(
        gate,
        json!({ "op": "connect", "account": "studio", "kind": "board",
                "person": "rin", "keys": { "pin": "rin-4711" } }),
    )
    .await
    .unwrap();
}

fn pin(key: &str, to: &str, text: &str) -> Value {
    json!({ "op": "act", "account": "studio", "action": "note.pin", "key": key,
            "input": { "to": to, "text": text } })
}

#[tokio::test]
async fn what_only_the_person_sees_is_done_at_once_and_what_reaches_others_is_asked() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let private = act(&gate, &run, pin("a", "drawer", "for you")).await;
    assert_eq!(private["state"], "done");
    assert_eq!(private["decided"]["by"], "class");

    let public = asked(&gate, &run, pin("b", "#proofs", "for all")).await;
    assert_eq!(public["state"], "waiting");
    assert_eq!(board.pinned(), ["for you"]);

    approve(&gate, &public).await;
    let shown = until_state(&gate, &public["id"], "done").await;
    assert_eq!(board.pinned(), ["for you", "for all"]);
    assert_eq!(shown["request"]["decided"]["by"], "person");
    let states: Vec<_> = shown["record"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["event"] == "state")
        .map(|entry| entry["state"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        states,
        ["judging", "waiting", "approved", "sending", "done"]
    );
}

#[tokio::test]
async fn a_key_stands_for_one_request_in_every_run_for_the_same_work() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    act(&gate, &run, pin("a", "drawer", "once")).await;
    let later = run_for_task(&gate, "12").await;
    let again = gate
        .call(&later, &pin("a", "drawer", "once"))
        .await
        .unwrap();
    assert_eq!(again["repeat"], true);
    assert_eq!(again["request"]["state"], "done");
    assert_eq!(board.pinned(), ["once"]);
    assert_eq!(
        code(gate.call(&later, &pin("a", "drawer", "other")).await),
        "key_reused"
    );
    // Other work has keys of its own.
    let other = run_for_task(&gate, "13").await;
    act(&gate, &other, pin("a", "drawer", "twice")).await;
    assert_eq!(board.pinned(), ["once", "twice"]);
}

#[tokio::test]
async fn many_callers_with_one_key_act_once() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = pin("a", "drawer", "once");
    let calls = (0..20).map(|_| gate.call(&run, &request));
    let answers = futures_util::future::join_all(calls).await;
    let ids: std::collections::BTreeSet<_> = answers
        .into_iter()
        .map(|answer| answer.unwrap()["request"]["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids.len(), 1);
    assert_eq!(board.pinned(), ["once"]);
}

#[tokio::test]
async fn the_same_action_asked_twice_is_one_question() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let first = asked(&gate, &run, pin("a", "#proofs", "hello")).await;
    let second = asked(&gate, &run, pin("b", "#proofs", "hello")).await;
    assert_eq!(first["id"], second["id"]);
}

#[tokio::test]
async fn a_refusal_holds_for_the_same_work_until_the_person_takes_it_back() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let first = asked(&gate, &run, pin("a", "#proofs", "hello")).await;
    person(&gate, json!({ "op": "refuse", "request": first["id"] }))
        .await
        .unwrap();
    let again = asked(&gate, &run, pin("b", "#proofs", "hello")).await;
    assert_eq!(again["state"], "refused");
    assert_eq!(
        again["decided"],
        json!({ "by": "earlier_answer", "request": first["id"] })
    );
    let other = asked(&gate, &run, pin("c", "#proofs", "hello, shorter")).await;
    assert_eq!(other["state"], "waiting");

    person(&gate, json!({ "op": "lift", "request": again["id"] }))
        .await
        .unwrap();
    let asked = asked(&gate, &run, pin("d", "#proofs", "hello")).await;
    assert_eq!(asked["state"], "waiting");
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn nobody_answers_and_nothing_is_sent() {
    let (board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let mut soon = pin("a", "#proofs", "soon");
    soon["until"] = "+2h".into();
    let soon = act(&gate, &run, soon).await;
    let day = asked(&gate, &run, pin("b", "#proofs", "day")).await;
    desk.watch.turn(SignedDuration::from_mins(121));
    until_state(&gate, &soon["id"], "expired").await;
    assert_eq!(
        code(person(&gate, json!({ "op": "approve", "request": soon["ref"] })).await),
        "not_waiting"
    );
    until_state(&gate, &day["id"], "waiting").await;
    desk.watch.turn(SignedDuration::from_hours(22));
    until_state(&gate, &day["id"], "expired").await;
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn an_approval_in_the_last_moment_does_not_outlive_the_request() {
    let (board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = asked(&gate, &run, pin("a", "#proofs", "late")).await;
    board.set(Mood::Away);
    approve(&gate, &request).await;
    desk.watch.turn(SignedDuration::from_hours(25));
    board.set(Mood::Fine);
    until_state(&gate, &request["id"], "expired").await;
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn a_withdrawn_request_cannot_be_approved() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = asked(&gate, &run, pin("a", "#proofs", "hello")).await;
    gate.call(&run, &json!({ "op": "withdraw", "request": request["id"] }))
        .await
        .unwrap();
    assert_eq!(
        code(person(&gate, json!({ "op": "approve", "request": request["ref"] })).await),
        "not_waiting"
    );
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn gate_asks_anew_when_more_can_read_it_than_when_it_asked() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = asked(&gate, &run, pin("a", "#proofs", "hello")).await;
    board.0.lock().unwrap().readers.push("a stranger".into());
    approve(&gate, &request).await;
    let again = super_round(&gate, &request, 2).await;
    assert!(board.pinned().is_empty());
    // The old question was about fewer readers, so its answer is none.
    assert_eq!(
        code(person(&gate, json!({ "op": "approve", "request": request["ref"] })).await),
        "stale_version"
    );
    // Somebody leaving is no reason to ask again.
    board.0.lock().unwrap().readers.remove(0);
    approve(&gate, &again).await;
    until_state(&gate, &request["id"], "done").await;
}

async fn super_round(gate: &Gate, request: &Value, round: u32) -> Value {
    let expected = format!("{}@{round}", request["id"]);
    support::eventually("the question is asked anew", async || {
        let shown = person(gate, json!({ "op": "request", "request": request["id"] }))
            .await
            .unwrap();
        (shown["request"]["ref"] == expected && shown["request"]["state"] == "waiting")
            .then(|| shown["request"].clone())
    })
    .await
}

#[tokio::test]
async fn a_rule_written_after_the_question_stops_an_approved_action() {
    let (board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = asked(&gate, &run, pin("a", "#proofs", "hello")).await;
    desk.write(
        "rules.toml",
        "[[rule]]\naccount = \"studio\"\naction = \"*\"\nto = [\"#proofs\"]\ndecision = \"never\"\n",
    );
    approve(&gate, &request).await;
    let shown = until_state(&gate, &request["id"], "refused").await;
    assert_eq!(shown["request"]["decided"]["by"], "rule");
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn an_approval_for_one_account_is_none_for_another_under_its_name() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = asked(&gate, &run, pin("a", "#proofs", "hello")).await;
    person(&gate, json!({ "op": "disconnect", "account": "studio" }))
        .await
        .unwrap();
    connect(&gate).await;
    assert_eq!(
        code(person(&gate, json!({ "op": "approve", "request": request["ref"] })).await),
        "not_waiting"
    );
    let shown = until_state(&gate, &request["id"], "failed").await;
    assert_eq!(shown["request"]["why"], "account_removed");
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn what_the_service_refuses_failed_and_is_not_tried_again() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    board.set(Mood::Refuses);
    let request = act(&gate, &run, pin("a", "drawer", "hello")).await;
    assert_eq!(
        (&request["state"], &request["why"]),
        (&json!("failed"), &json!("board_full"))
    );
    board.set(Mood::Fine);
    let again = act(&gate, &run, pin("a", "drawer", "hello")).await;
    assert_eq!(again["state"], "failed");
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn an_unknown_action_is_looked_for_and_never_repeated() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    board.set(Mood::PinsAndBreaks);
    let arrived = act(&gate, &run, pin("a", "drawer", "arrived")).await;
    let shown = until_state(&gate, &arrived["id"], "done").await;
    assert_eq!(shown["request"]["why"], "found");

    board.set(Mood::Breaks);
    let lost = act(&gate, &run, pin("b", "drawer", "lost")).await;
    let shown = support::eventually("the search has ended", async || {
        let shown = until_state(&gate, &lost["id"], "unknown").await;
        (shown["request"]["why"] == "not_found").then_some(shown)
    })
    .await;
    assert_eq!(shown["request"]["reference"], Value::Null);
    board.set(Mood::Fine);
    let again = act(&gate, &run, pin("b", "drawer", "lost")).await;
    assert_eq!(again["state"], "unknown");
    assert_eq!(board.pinned(), ["arrived"]);
}

#[tokio::test]
async fn that_the_work_goes_on_belongs_to_the_request_and_comes_with_its_outcome() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let mut going = pin("a", "#proofs", "asked");
    going["goes_on"] = true.into();
    let request = asked(&gate, &run, going.clone()).await;
    assert_eq!(act(&gate, &run, going).await["id"], request["id"]);
    // Without it, it is another request under the same key.
    let plain = pin("a", "#proofs", "asked");
    assert_eq!(code(gate.call(&run, &plain).await), "key_reused");
    let mut wrong = pin("b", "#proofs", "asked");
    wrong["goes_on"] = "yes".into();
    assert_eq!(code(gate.call(&run, &wrong).await), "malformed_request");
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    let outcome = arrival(&gate, |one| one["kind"] == "outcome").await;
    assert_eq!(outcome["goes_on"], true);
}

#[tokio::test]
async fn the_same_request_under_another_key_keeps_that_the_work_goes_on() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = asked(&gate, &run, pin("a", "#proofs", "asked")).await;
    let mut going = pin("b", "#proofs", "asked");
    going["goes_on"] = true.into();
    assert_eq!(act(&gate, &run, going).await["id"], request["id"]);
    // Asked again without it, it stays.
    assert_eq!(
        act(&gate, &run, pin("c", "#proofs", "asked")).await["id"],
        request["id"]
    );
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    let outcome = arrival(&gate, |one| one["kind"] == "outcome").await;
    assert_eq!(outcome["goes_on"], true);
}

#[tokio::test]
async fn akasha_hears_how_a_request_ended_that_had_to_wait() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    act(&gate, &run, pin("a", "drawer", "at once")).await;
    let request = asked(&gate, &run, pin("b", "#proofs", "asked")).await;
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    let taken = akasha(&gate, json!({ "op": "arrivals" })).await.unwrap();
    let outcomes = taken["arrivals"].as_array().unwrap();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0]["request"], request["id"]);
    assert_eq!(outcomes[0]["subject"], "task:12");
    assert_eq!(outcomes[0]["state"], "done");
    // Nobody said the work goes on, and nothing in a conversation says it.
    assert_eq!(
        (&outcomes[0]["goes_on"], &outcomes[0]["told"]),
        (&json!(false), &json!(false))
    );

    let id = &outcomes[0]["id"];
    akasha(&gate, json!({ "op": "confirm", "ids": [id] }))
        .await
        .unwrap();
    let rest = akasha(&gate, json!({ "op": "arrivals" })).await.unwrap();
    assert_eq!(rest["arrivals"], json!([]));
}

#[tokio::test]
async fn too_many_questions_are_not_asked() {
    let (_board, _desk, gate) = studio().await;
    for n in 0..10 {
        let run = run_for_task(&gate, &n.to_string()).await;
        asked(&gate, &run, pin("a", "#proofs", "hello")).await;
    }
    let run = run_for_task(&gate, "12").await;
    assert_eq!(
        code(gate.call(&run, &pin("x", "#proofs", "x")).await),
        "too_many_waiting"
    );
}

#[tokio::test]
async fn an_action_without_code_is_refused_and_no_rule_can_allow_it() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let mut unknown = pin("a", "drawer", "x");
    unknown["action"] = "note.burn".into();
    assert_eq!(code(gate.call(&run, &unknown).await), "unknown_action");
    let rule = json!({ "op": "allow", "account": "studio", "action": "note.burn",
                       "to": ["#proofs"], "per_day": 1 });
    assert_eq!(code(person(&gate, rule).await), "malformed_request");
}

#[tokio::test]
async fn the_text_goes_after_its_time_and_the_rest_of_the_record_stays() {
    let (_board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = act(&gate, &run, pin("a", "drawer", "a passing word")).await;
    let show = json!({ "op": "request", "request": request["id"] });
    assert_eq!(
        person(&gate, show.clone()).await.unwrap()["content"],
        "a passing word"
    );
    desk.watch.turn(SignedDuration::from_hours(91 * 24));
    let shown = support::eventually("the text is removed", async || {
        let shown = person(&gate, show.clone()).await.unwrap();
        shown["content"].is_null().then_some(shown)
    })
    .await;
    assert_eq!(shown["request"]["state"], "done");
    assert!(!shown["record"].as_array().unwrap().is_empty());
    gate.stop().await;
    drop(gate);
    for (path, bytes) in files(desk.dir.path()) {
        let found = bytes.windows(14).any(|part| part == b"a passing word");
        assert!(!found, "{}", path.display());
    }
}

#[tokio::test]
async fn no_key_is_shown_or_written_in_the_clear() {
    let (_board, desk, gate) = studio().await;
    let wrong = person(
        &gate,
        json!({ "op": "rekey", "account": "studio", "keys": { "pin": "nodash4712" } }),
    )
    .await
    .unwrap_err();
    assert_eq!(wrong.to_string(), "the service refused (wrong_pin)");
    assert_eq!(
        code(
            person(
                &gate,
                json!({ "op": "rekey", "account": "studio", "keys": { "pin": "someone-4713" } })
            )
            .await
        ),
        "account_differs"
    );
    person(
        &gate,
        json!({ "op": "rekey", "account": "studio", "keys": { "pin": "rin-4714" } }),
    )
    .await
    .unwrap();
    for (path, bytes) in files(desk.dir.path()) {
        for key in ["4711", "4712", "4713", "4714"] {
            // Sealed bytes hold four digits by chance; text does not.
            let found = !path.extension().is_some_and(|ending| ending == "age")
                && bytes
                    .windows(key.len() + 1)
                    .any(|part| part[0] == b'-' && &part[1..] == key.as_bytes());
            assert!(!found, "{key} in {}", path.display());
        }
    }
    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    assert!(record.to_string().contains("keys_replaced"));
}

#[tokio::test]
async fn one_gate_at_a_time_and_a_run_outlives_it() {
    let (_board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let second = akasha_gate::Gate::start(desk.settings()).await;
    assert_eq!(second.err().unwrap().code(), "already_running");
    gate.stop().await;
    drop(gate);
    let gate = desk.gate().await;
    let about = gate.call(&run, &json!({ "op": "self" })).await.unwrap();
    assert_eq!(about["run"]["subject"], "task:12");
}

async fn allow_proofs(gate: &Gate) {
    let rule = json!({ "op": "allow", "account": "studio", "action": "note.pin",
                       "to": ["#proofs"], "per_day": 5 });
    person(gate, rule).await.unwrap();
}

#[tokio::test]
async fn a_rule_written_while_an_action_is_planned_holds_for_it() {
    let (board, desk, gate) = studio().await;
    allow_proofs(&gate).await;
    let rules = desk.dir.path().join("rules.toml");
    board.0.lock().unwrap().meanwhile = Some(Box::new(move || {
        let never = "[[rule]]\naccount = \"studio\"\naction = \"*\"\ndecision = \"never\"\n";
        std::fs::write(rules, never).unwrap();
    }));
    let run = run_for_task(&gate, "12").await;
    let request = asked(&gate, &run, pin("a", "#proofs", "hello")).await;
    assert_eq!(request["state"], "refused");
    assert!(board.pinned().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_run_is_not_held_up_by_a_service_that_takes_long() {
    let (board, _desk, gate) = studio().await;
    allow_proofs(&gate).await;
    board.set(Mood::Slow);
    let run = run_for_task(&gate, "12").await;
    let before = tokio::time::Instant::now();
    let request = act(&gate, &run, pin("a", "#proofs", "hello")).await;
    assert_eq!(request["state"], "sending");
    assert!(before.elapsed() < Duration::from_secs(61));
    tokio::time::sleep(Duration::from_secs(3600)).await;
    let outcome = arrival(&gate, |one| one["kind"] == "outcome").await;
    assert_eq!(
        (&outcome["request"], &outcome["state"]),
        (&request["id"], &json!("done"))
    );
}

#[tokio::test]
async fn the_same_under_a_new_key_is_not_sent_again_while_the_first_may_have_arrived() {
    let (board, _desk, gate) = studio().await;
    allow_proofs(&gate).await;
    board.set(Mood::Breaks);
    let run = run_for_task(&gate, "12").await;
    let lost = asked(&gate, &run, pin("a", "#proofs", "for all")).await;
    assert_eq!(lost["state"], "unknown");
    let private = act(&gate, &run, pin("b", "drawer", "for you")).await;
    board.set(Mood::Fine);

    // Others would read it twice, so the person decides, whatever the rule.
    let again = asked(&gate, &run, pin("c", "#proofs", "for all")).await;
    assert_eq!(again["state"], "waiting");
    assert_eq!(again["earlier"], lost["id"]);
    let same = act(&gate, &run, pin("d", "drawer", "for you")).await;
    assert_eq!(same["id"], private["id"]);
    assert!(board.pinned().is_empty());
    approve(&gate, &again).await;
    until_state(&gate, &again["id"], "done").await;
    assert_eq!(board.pinned(), ["for all"]);
}

#[tokio::test]
async fn a_refusal_outlives_a_rule_that_refused_the_same() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let first = asked(&gate, &run, pin("a", "#proofs", "hello")).await;
    person(&gate, json!({ "op": "refuse", "request": first["id"] }))
        .await
        .unwrap();
    let never = json!({ "op": "never", "account": "studio", "action": "*" });
    person(&gate, never).await.unwrap();
    asked(&gate, &run, pin("b", "#proofs", "hello")).await;
    person(&gate, json!({ "op": "drop-rule", "rule": 1 }))
        .await
        .unwrap();
    allow_proofs(&gate).await;
    let third = asked(&gate, &run, pin("c", "#proofs", "hello")).await;
    assert_eq!(third["state"], "refused");
    assert_eq!(third["decided"]["request"], first["id"]);
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn one_piece_of_work_leaves_room_for_the_questions_of_others() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    for n in 0..5 {
        let text = n.to_string();
        asked(&gate, &run, pin(&text, "#proofs", &text)).await;
    }
    let more = gate.call(&run, &pin("more", "#proofs", "more")).await;
    assert_eq!(code(more), "too_many_waiting");
    let other = run_for_task(&gate, "13").await;
    let request = asked(&gate, &other, pin("a", "#proofs", "other")).await;
    assert_eq!(request["state"], "waiting");
}

#[tokio::test]
async fn a_run_in_a_loop_is_stopped_and_other_work_is_not() {
    let (board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    for n in 0..60 {
        let text = n.to_string();
        act(&gate, &run, pin(&text, "drawer", &text)).await;
    }
    // Neither a new run for the same work nor another place helps.
    let next = run_for_task(&gate, "12").await;
    let more = gate.call(&next, &pin("more", "drawer", "more")).await;
    assert_eq!(code(more), "too_often");
    let other = run_for_task(&gate, "13").await;
    act(&gate, &other, pin("a", "drawer", "other")).await;
    desk.watch.turn(SignedDuration::from_hours(2));
    act(&gate, &next, pin("more", "drawer", "more")).await;
    assert_eq!(board.pinned().len(), 62);
}

const LONG: std::time::Duration = std::time::Duration::from_secs(20);

/// A run that asks while somebody else decides.
fn act_meanwhile(gate: &Gate, run: &Entrance, request: Value) -> tokio::task::JoinHandle<Value> {
    let (gate, run) = (gate.clone(), run.clone());
    tokio::spawn(async move { act(&gate, &run, request).await })
}

async fn to_judge(gate: &Gate) -> Value {
    eventually("there is something to judge", async || {
        let pending = pending(gate).await;
        (!pending["judge"][0].is_null()).then(|| pending["judge"][0].clone())
    })
    .await
}

async fn patient_studio() -> (Board, Desk, Gate) {
    let board = Board::new();
    let mut desk = Desk::new(vec![std::sync::Arc::new(board.clone())]);
    desk.patience = LONG;
    let gate = desk.gate().await;
    connect(&gate).await;
    (board, desk, gate)
}

#[tokio::test]
async fn a_run_that_waits_hears_itself_what_the_model_let_pass() {
    let (board, _desk, gate) = patient_studio().await;
    let run = run_for_task(&gate, "12").await;
    let mut request = pin("a", "#proofs", "hello");
    request["reason"] = "They wait for it".into();
    let acting = act_meanwhile(&gate, &run, request);
    let asked = to_judge(&gate).await;
    assert_eq!(asked["shows"], "hello");
    assert_eq!(asked["reason"], "They wait for it");
    assert_eq!(asked["editable"], true);
    assert_eq!(
        (&asked["judged"], &asked["words"]),
        (&Value::Null, &json!([]))
    );
    assert_eq!(asked["reach"]["people"], 2);
    let judged = judge(&gate, &asked, "pass").await.unwrap();
    assert_eq!(
        judged["request"]["judged"],
        json!({ "verdict": "pass", "why": "because it follows" })
    );
    let done = acting.await.unwrap();
    assert_eq!(done["state"], "done");
    // What the model thought can tell of words the run was not given.
    assert_eq!(done["decided"], json!({ "by": "model" }));
    let whole = until_state(&gate, &done["id"], "done").await;
    assert_eq!(
        whole["request"]["decided"],
        json!({ "by": "model", "why": "because it follows" })
    );
    assert_eq!(board.pinned(), ["hello"]);
    assert!(arrivals(&gate).await.is_empty());
    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    let record = record.to_string();
    assert!(record.contains("judged") && !record.contains("because it follows"));
}

#[tokio::test]
async fn a_run_stops_waiting_once_the_person_is_asked() {
    let (_board, _desk, gate) = patient_studio().await;
    let run = run_for_task(&gate, "12").await;
    let acting = act_meanwhile(&gate, &run, pin("a", "#proofs", "hello"));
    let asked = to_judge(&gate).await;
    judge(&gate, &asked, "ask").await.unwrap();
    let waiting = acting.await.unwrap();
    assert_eq!(waiting["state"], "waiting");
    // What the model thinks of it is for the person and not for the run.
    assert!(waiting.get("judged").is_none());
    let own = gate
        .call(&run, &json!({ "op": "request", "request": waiting["id"] }))
        .await
        .unwrap();
    assert!(!own.to_string().contains("because it follows"), "{own}");
    approve(&gate, &waiting).await;
    let outcome = arrival(&gate, |one| one["kind"] == "outcome").await;
    assert_eq!(
        (&outcome["state"], &outcome["changed"]),
        (&json!("done"), &json!(false))
    );
}

#[tokio::test]
async fn what_ends_after_a_run_gave_up_waiting_arrives() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = act(&gate, &run, pin("a", "#proofs", "hello")).await;
    assert_eq!(request["state"], "judging");
    judge(&gate, &request, "pass").await.unwrap();
    let outcome = arrival(&gate, |one| one["kind"] == "outcome").await;
    assert_eq!(
        (
            &outcome["request"],
            &outcome["state"],
            &outcome["decided"]["by"]
        ),
        (&request["id"], &json!("done"), &json!("model"))
    );
}

#[tokio::test]
async fn a_verdict_is_for_one_version_of_what_is_to_be_judged() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = act(&gate, &run, pin("a", "#proofs", "hello")).await;
    let verdict = |request: &str, verdict: &str, why: &str| json!({ "op": "judge", "request": request, "verdict": verdict, "why": why });
    let name = request["ref"].as_str().unwrap();
    for (asked, expected) in [
        (verdict("1", "pass", "x"), "malformed_request"),
        (verdict("1@7", "pass", "x"), "stale_version"),
        (verdict(name, "maybe", "x"), "malformed_request"),
        (verdict(name, "pass", ""), "malformed_request"),
        (verdict("99@1", "pass", "x"), "unknown_request"),
    ] {
        assert_eq!(
            code(akasha(&gate, asked.clone()).await),
            expected,
            "{asked}"
        );
    }
    // Neither the secretary nor the person can speak for the model.
    for entrance in [&run, &Entrance::Person] {
        let asked = verdict(name, "pass", "x");
        assert_eq!(code(gate.call(entrance, &asked).await), "not_allowed");
    }
    judge(&gate, &request, "ask").await.unwrap();
    assert_eq!(code(judge(&gate, &request, "pass").await), "not_waiting");
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn what_nobody_judges_in_time_is_for_the_person() {
    let (_board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = act(&gate, &run, pin("a", "#proofs", "hello")).await;
    desk.watch.turn(SignedDuration::from_secs(100));
    a_while().await;
    until_state(&gate, &request["id"], "judging").await;
    desk.watch.turn(SignedDuration::from_secs(21));
    let shown = until_state(&gate, &request["id"], "waiting").await;
    assert_eq!(shown["request"]["why"], "not_judged");
    assert_eq!(code(judge(&gate, &request, "pass").await), "not_waiting");
}

#[tokio::test]
async fn no_verdict_lifts_a_rule() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let rule = |decision: &str, to: &str| json!({ "op": decision, "account": "studio", "action": "note.pin", "to": [to] });
    // A rule that was there is not put before the model at all.
    akasha(&gate, rule("ask", "#payroll")).await.unwrap();
    let asked = act(&gate, &run, pin("a", "#payroll", "hello")).await;
    assert_eq!(
        (&asked["state"], &asked["why"]),
        (&json!("waiting"), &json!("rule"))
    );

    // One that came later holds all the same.
    for (decision, state) in [("ask", "waiting"), ("never", "refused")] {
        let request = act(&gate, &run, pin(decision, "#proofs", decision)).await;
        assert_eq!(request["state"], "judging");
        akasha(&gate, rule(decision, "#proofs")).await.unwrap();
        judge(&gate, &request, "pass").await.unwrap();
        let shown = until_state(&gate, &request["id"], state).await;
        assert_eq!(shown["request"]["why"], "rule");
        person(&gate, json!({ "op": "drop-rule", "rule": 2 }))
            .await
            .unwrap();
    }
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn the_text_the_person_wrote_is_what_is_sent() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = act(&gate, &run, pin("a", "#proofs", "helo")).await;
    let approve = |request: &Value, text: &str| json!({ "op": "approve", "request": request["ref"], "text": text });
    // Before the model has said anything, too.
    let answered = akasha(&gate, approve(&request, "hello")).await.unwrap();
    assert_eq!(answered["request"]["notifies"], json!(["jun"]));
    let shown = until_state(&gate, &request["id"], "done").await;
    assert_eq!(board.pinned(), ["hello"]);
    assert_eq!(shown["content"], "hello");
    let outcome = arrival(&gate, |one| one["kind"] == "outcome").await;
    assert_eq!(
        [
            &outcome["changed"],
            &outcome["text_before"],
            &outcome["text_sent"]
        ],
        [&json!(true), &json!("helo"), &json!("hello")]
    );

    // The same text is no change.
    let same = asked(&gate, &run, pin("b", "#proofs", "as it is")).await;
    let answered = akasha(&gate, approve(&same, "as it is")).await.unwrap();
    assert_eq!(answered["request"]["decided"]["changed"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_is_changed_only_together_with_the_answer() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let mut inked = pin("a", "#proofs", "in ink");
    inked["input"]["ink"] = "yes".into();
    let inked = asked(&gate, &run, inked).await;
    let change = |request: &Value| json!({ "op": "approve", "request": request, "text": "other" });
    assert_eq!(
        code(person(&gate, change(&inked["ref"])).await),
        "malformed_request"
    );
    let request = asked(&gate, &run, pin("b", "#proofs", "hello")).await;
    let old = format!("{}@9", request["id"]).into();
    assert_eq!(code(person(&gate, change(&old)).await), "stale_version");

    // Withdrawn while the new text was being made ready.
    let withdrawing = {
        let (gate, run) = (gate.clone(), run.clone());
        let withdraw = json!({ "op": "withdraw", "request": request["id"] });
        let (done, wait) = std::sync::mpsc::channel();
        let runtime = tokio::runtime::Handle::current();
        move || {
            runtime.spawn(async move {
                done.send(gate.call(&run, &withdraw).await.is_ok()).unwrap();
            });
            assert!(wait.recv().unwrap());
        }
    };
    board.0.lock().unwrap().meanwhile =
        Some(Box::new(move || tokio::task::block_in_place(withdrawing)));
    assert_eq!(
        code(person(&gate, change(&request["ref"])).await),
        "not_waiting"
    );
    for (request, text) in [(&inked, "in ink"), (&request, "hello")] {
        let shown = person(&gate, json!({ "op": "request", "request": request["id"] }));
        assert_eq!(shown.await.unwrap()["content"], text);
    }
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn whoever_watches_hears_at_once_what_is_to_be_decided() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let seen = pending(&gate).await;
    assert_eq!((&seen["judge"], &seen["waiting"]), (&json!([]), &json!([])));
    let watch = |seen: &Value| {
        let gate = gate.clone();
        let request = json!({ "op": "pending", "seen": seen["revision"], "wait": 30 });
        tokio::spawn(async move { akasha(&gate, request).await.unwrap() })
    };
    let watching = watch(&seen);
    a_while().await;
    assert!(!watching.is_finished());
    let request = act(&gate, &run, pin("a", "#proofs", "hello")).await;
    let news = watching.await.unwrap();
    assert_eq!(news["judge"][0]["id"], request["id"]);
    judge(&gate, &request, "ask").await.unwrap();
    // What changed between two looks is told without waiting.
    let news = watch(&news).await.unwrap();
    assert_eq!(news["judge"], json!([]));
    assert_eq!(news["waiting"][0]["id"], request["id"]);
    assert_eq!(news["waiting"][0]["judged"]["verdict"], "ask");
}

#[tokio::test]
async fn a_text_goes_for_good_and_the_bare_record_stays() {
    let (_board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let mut request = pin("a", "#proofs", "the secret recipe");
    request["reason"] = "you asked for the secret recipe".into();
    let request = asked(&gate, &run, request).await;
    let find = || json!({ "op": "erase", "find": "SECRET recipe" });
    let name = format!("request:{}", request["id"]);
    let ids = json!({ "op": "erase", "ids": [name] });
    assert_eq!(
        akasha(&gate, find()).await.unwrap()["items"],
        json!([{ "id": name, "under_way": true }])
    );
    assert_eq!(code(akasha(&gate, ids.clone()).await), "under_way");
    let changed = json!({ "op": "approve", "request": request["ref"], "text": "a recipe" });
    akasha(&gate, changed).await.unwrap();
    until_state(&gate, &request["id"], "done").await;

    // The text before the change is kept too, until now.
    let found = akasha(&gate, find()).await.unwrap();
    assert_eq!(found["items"][0], json!({ "id": name }));
    akasha(&gate, ids).await.unwrap();
    assert_eq!(akasha(&gate, find()).await.unwrap()["items"], json!([]));
    let outcome = arrival(&gate, |one| one["kind"] == "outcome").await;
    assert_eq!(outcome["text_before"], "");
    let shown = until_state(&gate, &request["id"], "done").await;
    assert_eq!(shown["content"], Value::Null);
    assert_eq!(shown["request"]["reason"], Value::Null);
    for (path, bytes) in files(desk.dir.path()) {
        let found = bytes.windows(13).any(|part| part == b"secret recipe");
        assert!(!found, "{}", path.display());
    }
    let unknown = json!({ "op": "erase", "ids": ["request:99", "nothing"] });
    let answer = akasha(&gate, unknown).await.unwrap();
    assert_eq!(answer["unknown"], json!(["request:99", "nothing"]));
}

#[tokio::test]
async fn the_policy_is_the_persons_file_as_it_stands() {
    let (_board, desk, gate) = studio().await;
    let policy = async || akasha(&gate, json!({ "op": "policy" })).await.unwrap();
    assert_eq!(policy().await, json!({ "policy": "" }));
    desk.write("policy.md", "Thanks may go out.\n");
    assert_eq!(policy().await, json!({ "policy": "Thanks may go out.\n" }));
    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    let record = record.to_string();
    assert!(record.contains("policy_changed") && !record.contains("Thanks"));
}

#[tokio::test]
async fn a_text_changed_twice_is_compared_with_the_one_it_was_asked_with() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = asked(&gate, &run, pin("a", "#proofs", "first")).await;
    let change = |request: &Value, text: &str| json!({ "op": "approve", "request": request["ref"], "text": text });
    board.0.lock().unwrap().readers.push("a stranger".into());
    akasha(&gate, change(&request, "second")).await.unwrap();
    let again = super_round(&gate, &request, 2).await;
    akasha(&gate, change(&again, "third")).await.unwrap();
    let outcome = arrival(&gate, |one| one["kind"] == "outcome").await;
    assert_eq!(
        (&outcome["text_before"], &outcome["text_sent"]),
        (&json!("first"), &json!("third"))
    );
    assert_eq!(board.pinned(), ["third"]);
}

#[tokio::test]
async fn what_the_model_refuses_is_not_done_and_never_put_before_the_person() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12").await;
    let request = act(&gate, &run, pin("a", "#proofs", "wipe it all")).await;
    assert_eq!(request["state"], "judging");
    judge(&gate, &request, "refuse").await.unwrap();
    let shown = until_state(&gate, &request["id"], "refused").await;
    assert_eq!(
        (&shown["request"]["why"], &shown["request"]["decided"]["by"]),
        (&json!("model"), &json!("model"))
    );
    let pending = pending(&gate).await;
    assert_eq!(
        (&pending["judge"], &pending["waiting"]),
        (&json!([]), &json!([]))
    );
    // Once decided, it is decided.
    assert_eq!(code(judge(&gate, &request, "pass").await), "not_waiting");
    assert!(board.pinned().is_empty());
}
