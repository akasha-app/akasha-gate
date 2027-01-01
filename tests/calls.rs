//! What becomes of a call, with a made-up service.

mod support;

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_core::{
    About, Answer, Ended, EventMark, Filter, Gate, Said, Settings, State, Subject,
};
use akasha_gate_vault::MasterKey;
use akasha_gate_vault::keys::KeyStore;
use jiff::SignedDuration;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use support::ai::{let_in, tools_of};
use support::board::{Board, Mood};
use support::*;

async fn studio() -> (Board, Desk, Gate) {
    studio_with(&[]).await
}

/// A Gate with a board, and with hooks asked in this order.
async fn studio_with(hooks: &[&Arc<Judge>]) -> (Board, Desk, Gate) {
    let board = Board::new();
    let mut desk = Desk::new(vec![Arc::new(board.clone())]);
    for hook in hooks {
        desk = desk.with(hook);
    }
    let gate = desk.gate().await;
    connect_board(&gate).await;
    (board, desk, gate)
}

async fn connect_board(gate: &Gate) {
    let asked = json!({ "op": "connect", "account": "studio", "kind": "board",
                        "person": "rin", "keys": { "pin": "rin-4711" } });
    person(gate, asked).await.unwrap();
}

fn pin(key: &str, to: &str, text: &str) -> akasha_gate_core::Request {
    request("studio", "note.pin", key, json!({ "to": to, "text": text }))
}

/// What the ledger holds of a call, by the names of its events and of the
/// states among them.
fn steps(gate: &Gate, call: &Value) -> Vec<String> {
    let filter = akasha_gate_core::LedgerFilter {
        call: Some(id_of(call)),
        ..Default::default()
    };
    let (entries, _) = gate.ledger(filter).unwrap();
    let entries = entries.iter().map(|entry| {
        let entry = json!(entry);
        let state = entry["state"].as_str();
        state.or(entry["event"].as_str()).unwrap().to_owned()
    });
    entries.collect()
}

#[tokio::test]
async fn where_no_hook_judges_a_call_is_carried_out_at_once_and_leaves_its_trace() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    let done = act(&gate, &run, pin("a", "#proofs", "for all")).await;
    assert_eq!(done["state"], "done");
    assert_eq!(done["result"], json!({ "id": "P1/1" }));
    assert_eq!(done["withheld"], false);
    assert_eq!(board.pinned(), ["for all"]);
    assert_eq!(steps(&gate, &done), ["called", "sending", "done"]);
}

#[tokio::test]
async fn a_hook_learns_of_a_call_all_that_gate_knows() {
    let judge = Judge::deciding("judge", &[About::Out], |_| Some(Answer::Pass));
    let (_board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let mut asked = pin("a", "#proofs", "for @jun");
    asked.said.reason = Some("They wait for it".into());
    let done = act(&gate, &run, asked).await;
    let question = judge.asked().remove(0);
    assert_eq!(question.call, Some(id_of(&done)));
    assert_eq!(question.round, 1);
    let akasha_gate_core::Asked::Out(call) = &question.about else {
        panic!("{question:?}")
    };
    let call = json!(call);
    assert_eq!(call["caller"]["kind"], "run");
    assert_eq!(call["caller"]["subject"], "task:12");
    assert_eq!(call["provenance"]["who"], "ai");
    assert_eq!(call["account"]["name"], "studio");
    assert_eq!(
        call["arguments"],
        json!({ "to": "#proofs", "text": "for @jun" })
    );
    assert_eq!(call["said"]["reason"], "They wait for it");
    let known = &call["known"];
    assert_eq!(known["shows"], "for @jun");
    assert_eq!(known["text_at"], "/text");
    assert_eq!(known["acts_as"], "app");
    assert_eq!(known["reads_only"], false);
    assert_eq!(known["reaches_others"], true);
    assert_eq!(known["undo"], false);
    assert_eq!(known["targets"], json!([{ "id": "P1", "name": "#proofs" }]));
    assert_eq!(known["reach"]["members"], json!(["mika", "jun"]));
    assert_eq!(known["notifies"], json!([{ "id": "jun", "name": "jun" }]));
}

#[tokio::test]
async fn a_key_stands_for_one_call_in_every_run_for_the_same_work() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    let first = act(&gate, &run, pin("a", "drawer", "once")).await;
    let later = run_for_task(&gate, "12");
    let again = act(&gate, &later, pin("a", "drawer", "once")).await;
    assert_eq!(again["id"], first["id"]);
    assert_eq!(again["state"], "done");
    assert_eq!(board.pinned(), ["once"]);
    assert_eq!(
        refused(&gate, &later, pin("a", "drawer", "other")).await,
        "key_reused"
    );
    // Other work has keys of its own.
    let other = run_for_task(&gate, "13");
    act(&gate, &other, pin("a", "drawer", "twice")).await;
    assert_eq!(board.pinned(), ["once", "twice"]);
}

#[tokio::test]
async fn many_callers_with_one_key_act_once() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    let calls = (0..20).map(|_| act(&gate, &run, pin("a", "drawer", "once")));
    let answers = futures_util::future::join_all(calls).await;
    let ids: std::collections::BTreeSet<_> = answers.iter().map(id_of).collect();
    assert_eq!(ids.len(), 1);
    assert_eq!(board.pinned(), ["once"]);
}

#[tokio::test]
async fn the_same_action_asked_twice_is_one_question() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let first = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
    let second = begin(&gate, &run, pin("b", "#proofs", "hello")).await;
    assert_eq!(first["id"], second["id"]);
    assert!(judge.next().await.pass());
    until_state(&gate, &first, "done").await;
    assert_eq!(judge.asked().len(), 1);
    assert_eq!(board.pinned(), ["hello"]);
}

#[tokio::test]
async fn nobody_answers_and_nothing_is_sent() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let mut soon = pin("a", "#proofs", "soon");
    soon.said.until = Some(desk.watch.now() + SignedDuration::from_hours(2));
    let soon = begin(&gate, &run, soon).await;
    let week = begin(&gate, &run, pin("b", "#proofs", "week")).await;
    eventually("both are asked", async || {
        (judge.asked().len() == 2).then_some(())
    })
    .await;
    desk.watch.turn(SignedDuration::from_mins(121));
    let failed = until_state(&gate, &soon, "failed").await;
    assert_eq!(failed["code"], "expired");
    a_while().await;
    assert_eq!(shown(&gate, &week)["state"], "waiting");
    desk.watch.turn(SignedDuration::from_hours(7 * 24 - 3));
    a_while().await;
    assert_eq!(shown(&gate, &week)["state"], "waiting");
    desk.watch.turn(SignedDuration::from_hours(2));
    until_state(&gate, &week, "failed").await;
    assert_eq!(judge.ended(), [Ended::Expired, Ended::Expired]);
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn a_call_that_is_wanted_until_a_time_gone_by_is_refused() {
    let (_board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    let mut late = pin("a", "#proofs", "late");
    late.said.until = Some(desk.watch.now() - SignedDuration::from_secs(1));
    assert_eq!(refused(&gate, &run, late).await, "malformed_request");
}

#[tokio::test]
async fn an_answer_in_the_last_moment_does_not_outlive_the_call() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let mut late = pin("a", "#proofs", "late");
    late.said.until = Some(desk.watch.now() + SignedDuration::from_hours(2));
    let call = begin(&gate, &run, late).await;
    let put = judge.next().await;
    board.set(Mood::Away);
    desk.watch.turn(SignedDuration::from_mins(90));
    put.pass();
    a_while().await;
    assert_eq!(shown(&gate, &call)["state"], "waiting");
    desk.watch.turn(SignedDuration::from_hours(1));
    let failed = until_state(&gate, &call, "failed").await;
    assert_eq!(failed["code"], "expired");
    board.set(Mood::Fine);
    a_while().await;
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn a_call_taken_back_is_not_carried_out_whatever_the_hook_says() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let call = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
    let put = judge.next().await;
    assert!(gate.withdraw(&run, id_of(&call)).await.unwrap());
    let ended = shown(&gate, &call);
    assert_eq!(
        (&ended["state"], &ended["code"]),
        (&json!("failed"), &json!("withdrawn"))
    );
    eventually("the hook hears of it", async || {
        (judge.ended() == [Ended::Withdrawn]).then_some(())
    })
    .await;
    assert!(!put.pass());
    assert!(!gate.withdraw(&run, id_of(&call)).await.unwrap());
    a_while().await;
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn every_hook_is_asked_anew_when_more_can_read_it_than_when_it_was_asked() {
    let (first, judge) = (
        Judge::deciding("first", &[About::Out], |_| Some(Answer::Pass)),
        Judge::open("judge", &[About::Out]),
    );
    let (board, desk, gate) = studio_with(&[&first, &judge]).await;
    let run = run_for_task(&gate, "12");
    let call = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
    let put = judge.next().await;
    board.0.lock().unwrap().readers.push("a stranger".into());
    desk.watch.turn(SignedDuration::from_mins(2));
    put.pass();
    let again = judge.next().await;
    assert_eq!(again.question.round, 2);
    assert_eq!(again.question.call, Some(id_of(&call)));
    assert_eq!(first.asked().len(), 2);
    assert!(board.pinned().is_empty());
    // Somebody leaving is no reason to ask again.
    board.0.lock().unwrap().readers.remove(0);
    desk.watch.turn(SignedDuration::from_mins(2));
    again.pass();
    until_state(&gate, &call, "done").await;
    assert_eq!(judge.asked().len(), 2);
}

#[tokio::test]
async fn what_was_let_pass_for_one_account_is_not_for_another_under_its_name() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let call = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
    let put = judge.next().await;
    let before = gate.accounts().remove(0).id;
    person(&gate, json!({ "op": "disconnect", "account": "studio" }))
        .await
        .unwrap();
    connect_board(&gate).await;
    assert_ne!(gate.accounts()[0].id, before);
    let failed = until_state(&gate, &call, "failed").await;
    assert_eq!(failed["code"], "account_removed");
    eventually("the hook hears of it", async || {
        (judge.ended() == [Ended::Gone]).then_some(())
    })
    .await;
    assert!(!put.pass());
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn what_the_service_refuses_failed_and_is_not_tried_again() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    board.set(Mood::Refuses);
    let call = act(&gate, &run, pin("a", "drawer", "hello")).await;
    assert_eq!(
        (&call["state"], &call["code"]),
        (&json!("failed"), &json!("board_full"))
    );
    board.set(Mood::Fine);
    let again = act(&gate, &run, pin("a", "drawer", "hello")).await;
    assert_eq!(again["state"], "failed");
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn an_action_of_unknown_outcome_is_looked_for_and_never_repeated() {
    let (board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    board.set(Mood::PinsAndBreaks);
    let arrived = act(&gate, &run, pin("a", "drawer", "arrived")).await;
    assert_eq!(arrived["state"], "done");
    assert_eq!(arrived["result"], json!({ "id": "D1/1" }));

    board.set(Mood::Breaks);
    let lost = act(&gate, &run, pin("b", "drawer", "lost")).await;
    assert_eq!(lost["state"], "unknown");
    board.set(Mood::Fine);
    let again = act(&gate, &run, pin("b", "drawer", "lost")).await;
    assert_eq!(again["state"], "unknown");
    assert_eq!(board.pinned(), ["arrived"]);
}

#[tokio::test]
async fn that_the_work_goes_on_belongs_to_the_call_and_comes_with_its_outcome() {
    let judge = Judge::slow("judge", &[About::Out]);
    let (_board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let going = |key: &str| {
        let mut request = pin(key, "#proofs", "asked");
        request.said.goes_on = true;
        request
    };
    let call = act(&gate, &run, pin("a", "#proofs", "asked")).await;
    // Asked again with it, it goes on; asked again without it, it stays.
    assert_eq!(act(&gate, &run, going("b")).await["id"], call["id"]);
    let without = act(&gate, &run, pin("c", "#proofs", "asked")).await;
    assert_eq!(without["id"], call["id"]);
    judge.next().await.pass();
    let outcome = outcome(&gate).await;
    assert_eq!(outcome["body"]["goes_on"], true);
    assert_eq!(outcome["body"]["key"], "a");
}

#[tokio::test]
async fn whoever_did_not_wait_hears_how_a_call_ended_and_nobody_else_does() {
    let judge = Judge::deciding("judge", &[About::Out], |question| {
        (asked_about(question)["text"] == "at once").then_some(Answer::Pass)
    });
    let (_board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    act(&gate, &run, pin("a", "drawer", "at once")).await;
    let call = begin(&gate, &run, pin("b", "#proofs", "asked")).await;
    judge.next().await.pass();
    until_state(&gate, &call, "done").await;
    let arrived = arrivals(&gate).await;
    assert_eq!(arrived.len(), 1);
    let outcome = &arrived[0];
    assert_eq!(outcome["kind"], "outcome");
    assert_eq!(outcome["provenance"]["who"], "gate");
    assert_eq!(outcome["provenance"]["call"], call["id"]);
    for (field, expected) in [
        ("call", call["id"].clone()),
        ("subject", json!("task:12")),
        ("tool", json!("note.pin")),
        ("state", json!("done")),
        ("withheld", json!(false)),
        ("reference", json!({ "id": "P1/2" })),
        ("changed", json!(false)),
        ("goes_on", json!(false)),
    ] {
        assert_eq!(outcome["body"][field], expected, "{field}");
    }
    confirm(&gate, outcome);
    assert!(arrivals(&gate).await.is_empty());
}

#[tokio::test]
async fn an_unknown_tool_or_wrong_arguments_are_refused_before_any_hook_is_asked() {
    let judge = Judge::deciding("judge", &[About::Out], |_| Some(Answer::Pass));
    let (_board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let mut unknown = pin("a", "drawer", "x");
    unknown.tool = "note.burn".into();
    assert_eq!(refused(&gate, &run, unknown).await, "unknown_action");
    let mut elsewhere = pin("a", "drawer", "x");
    elsewhere.account = "nowhere".into();
    assert_eq!(refused(&gate, &run, elsewhere).await, "unknown_account");
    assert_eq!(
        refused(&gate, &run, pin("a", "cellar", "x")).await,
        "unknown_target"
    );
    let mut list = pin("a", "drawer", "x");
    list.arguments = json!(["x"]);
    assert_eq!(refused(&gate, &run, list).await, "malformed_request");
    assert!(judge.asked().is_empty());
    assert!(gate.calls(&run, Filter::default()).unwrap().is_empty());
}

#[tokio::test]
async fn the_text_goes_after_its_time_and_the_rest_of_the_record_stays() {
    let (_board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    let call = act(&gate, &run, pin("a", "drawer", "a passing word")).await;
    let show = || shown(&gate, &call);
    assert_eq!(show()["arguments"]["text"], "a passing word");
    desk.watch.turn(SignedDuration::from_hours(91 * 24));
    let shown = eventually("the text is removed", async || {
        let shown = show();
        shown["arguments"].is_null().then_some(shown)
    })
    .await;
    assert_eq!(shown["state"], "done");
    assert!(!steps(&gate, &call).is_empty());
    gate.stop().await;
    drop(gate);
    nowhere_on_disk(desk.dir.path(), "a passing word");
}

#[tokio::test]
async fn what_was_read_is_kept_for_a_day_and_never_in_the_ledger() {
    let (board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    act(&gate, &run, pin("a", "drawer", "a passing word")).await;
    let list = || request("studio", "messages.list", "b", json!({ "to": "drawer" }));
    let read = act(&gate, &run, list()).await;
    assert_eq!(read["result"], json!({ "notes": ["a passing word"] }));
    board.0.lock().unwrap().pinned.clear();
    // The same call has the same result.
    assert_eq!(
        act(&gate, &run, list()).await["result"],
        json!({ "notes": ["a passing word"] })
    );
    let ledger = gate.ledger(Default::default()).unwrap().0;
    assert!(!json!(ledger).to_string().contains("passing"));
    desk.watch.turn(SignedDuration::from_hours(25));
    eventually("it is removed", async || {
        shown(&gate, &read)["result"].is_null().then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_reading_under_way_is_in_the_ledger_and_cannot_be_taken_back() {
    let judge = Judge::deciding("judge", &[About::Out], |_| Some(Answer::Pass));
    let (board, desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    act(&gate, &run, pin("a", "drawer", "a passing word")).await;
    board.set(Mood::Slow);
    let list = request("studio", "messages.list", "b", json!({ "to": "drawer" }));
    let call = begin(&gate, &run, list).await;
    eventually("it is about to be read", async || {
        (steps(&gate, &call).last()? == "reading").then_some(())
    })
    .await;
    assert!(!gate.withdraw(&run, id_of(&call)).await.unwrap());
    assert_eq!(shown(&gate, &call)["state"], "waiting");

    // Nothing is lost by reading again what a stop cut off.
    gate.stop().await;
    drop(gate);
    board.set(Mood::Fine);
    let gate = desk.gate().await;
    let done = until_state(&gate, &call, "done").await;
    assert_eq!(done["result"], json!({ "notes": ["a passing word"] }));
    assert_eq!(judge.asked().len(), 2);
}

#[tokio::test]
async fn a_reading_cut_off_is_put_before_the_hooks_that_are_set_by_then() {
    let judge = Judge::deciding("judge", &[About::Out], |_| Some(Answer::Pass));
    let (board, mut desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    board.set(Mood::Slow);
    let list = request("studio", "messages.list", "b", json!({ "to": "drawer" }));
    let call = begin(&gate, &run, list).await;
    eventually("it is about to be read", async || {
        (steps(&gate, &call).last()? == "reading").then_some(())
    })
    .await;
    gate.stop().await;
    drop(gate);
    board.set(Mood::Fine);
    let new = Judge::deciding("judge", &[About::Out], |_| Some(stop("no_more")));
    let other = Judge::deciding("other", &[About::Out], |_| Some(Answer::Pass));
    desk.hooks = vec![new, other];
    let gate = desk.gate().await;
    until_state(&gate, &call, "stopped").await;
}

#[tokio::test]
async fn no_key_is_shown_or_written_in_the_clear() {
    let (_board, desk, gate) = studio().await;
    let rekey = |key: &str| json!({ "op": "rekey", "account": "studio", "keys": { "pin": key } });
    let wrong = person(&gate, rekey("nodash4712")).await.unwrap_err();
    assert_eq!(wrong.to_string(), "the service refused (wrong_pin)");
    let other = person(&gate, rekey("someone-4713")).await;
    assert_eq!(code(other), "account_differs");
    person(&gate, rekey("rin-4714")).await.unwrap();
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

#[tokio::test(start_paused = true)]
async fn whoever_calls_is_not_held_up_by_a_service_that_takes_long() {
    let (board, _desk, gate) = studio().await;
    board.set(Mood::Slow);
    let run = run_for_task(&gate, "12");
    let before = tokio::time::Instant::now();
    let patience = Duration::from_secs(60);
    let call = call_for(&gate, &run, pin("a", "#proofs", "hello"), patience)
        .await
        .unwrap();
    assert_eq!(call["state"], "waiting");
    assert!(before.elapsed() < Duration::from_secs(61));
    tokio::time::sleep(Duration::from_secs(3600)).await;
    let outcome = outcome(&gate).await;
    assert_eq!(
        (&outcome["body"]["call"], &outcome["body"]["state"]),
        (&call["id"], &json!("done"))
    );
}

#[tokio::test]
async fn the_same_under_a_new_key_is_judged_as_what_may_be_done_twice() {
    let judge = Judge::deciding("judge", &[About::Out], |question| {
        let akasha_gate_core::Asked::Out(call) = &question.about else {
            unreachable!()
        };
        call.earlier.is_none().then_some(Answer::Pass)
    });
    let (board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    board.set(Mood::Breaks);
    let lost = act(&gate, &run, pin("a", "#proofs", "for all")).await;
    assert_eq!(lost["state"], "unknown");
    board.set(Mood::Fine);
    let again = begin(&gate, &run, pin("b", "#proofs", "for all")).await;
    assert_ne!(again["id"], lost["id"]);
    assert_eq!(again["earlier"], lost["id"]);
    let put = judge.next().await;
    assert!(board.pinned().is_empty());
    put.pass();
    until_state(&gate, &again, "done").await;
    assert_eq!(board.pinned(), ["for all"]);
}

#[tokio::test]
async fn without_a_hook_to_ask_what_may_have_been_done_is_done_again_only_under_another_key() {
    // This one is never asked before something goes out.
    let judge = Judge::deciding("judge", &[About::Event], |_| Some(Answer::Pass));
    let (board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    board.set(Mood::Breaks);
    let lost = act(&gate, &run, pin("a", "#proofs", "for all")).await;
    board.set(Mood::Fine);
    let same = act(&gate, &run, pin("a", "#proofs", "for all")).await;
    assert_eq!(
        (&same["id"], &same["state"]),
        (&lost["id"], &json!("unknown"))
    );
    assert!(board.pinned().is_empty());

    let again = act(&gate, &run, pin("b", "#proofs", "for all")).await;
    assert_eq!(
        (&again["earlier"], &again["state"]),
        (&lost["id"], &json!("done"))
    );
    assert_eq!(board.pinned(), ["for all"]);
}

#[tokio::test]
async fn an_assistant_in_a_loop_is_stopped_and_other_work_is_not() {
    let (board, desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    for n in 0..60 {
        let text = n.to_string();
        act(&gate, &run, pin(&text, "drawer", &text)).await;
    }
    // Neither a new run for the same work nor another place helps.
    let next = run_for_task(&gate, "12");
    let more = || pin("more", "#proofs", "more");
    assert_eq!(refused(&gate, &next, more()).await, "too_often");
    let other = run_for_task(&gate, "13");
    act(&gate, &other, pin("a", "drawer", "other")).await;
    // The program itself is no assistant.
    for n in 0..61 {
        let text = format!("own {n}");
        act(&gate, &gate.akasha(), pin(&text, "drawer", &text)).await;
    }
    desk.watch.turn(SignedDuration::from_hours(2));
    act(&gate, &next, more()).await;
    assert_eq!(board.pinned().len(), 123);
}

#[tokio::test]
async fn whoever_waits_hears_itself_what_a_hook_let_pass() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let acting = {
        let (gate, run) = (gate.clone(), run.clone());
        tokio::spawn(async move { act(&gate, &run, pin("a", "#proofs", "hello")).await })
    };
    let put = judge.next().await;
    let waits = json!(gate.calls(&run, Filter::default()).unwrap());
    assert_eq!(waits[0]["waits_for"], "judge");
    put.pass();
    assert_eq!(acting.await.unwrap()["state"], "done");
    assert_eq!(board.pinned(), ["hello"]);
    a_while().await;
    assert!(arrivals(&gate).await.is_empty());
}

#[tokio::test]
async fn whoever_waits_is_let_go_once_a_hook_says_that_it_takes_long() {
    let judge = Judge::slow("judge", &[About::Out]);
    let (_board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let before = std::time::Instant::now();
    let waiting = act(&gate, &run, pin("a", "#proofs", "hello")).await;
    assert_eq!(waiting["state"], "waiting");
    assert!(before.elapsed() < Duration::from_secs(5));
    judge.next().await.pass();
    let outcome = outcome(&gate).await;
    assert_eq!(outcome["body"]["state"], "done");
}

#[tokio::test]
async fn whoever_goes_away_while_it_waits_hears_of_the_end_as_well() {
    let judge = Judge::open("judge", &[About::Out]);
    let (_board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let acting = {
        let (gate, run) = (gate.clone(), run.clone());
        tokio::spawn(async move { act(&gate, &run, pin("a", "#proofs", "hello")).await })
    };
    let put = judge.next().await;
    acting.abort();
    let _ = acting.await;
    a_while().await;
    put.pass();
    assert_eq!(outcome(&gate).await["body"]["state"], "done");
}

#[tokio::test]
async fn a_text_goes_for_good_and_the_bare_record_stays() {
    let judge = Judge::open("judge", &[About::Out]);
    let (_board, desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let mut request = pin("a", "#proofs", "the secret recipe");
    request.said.reason = Some("you asked for the secret recipe".into());
    let call = begin(&gate, &run, request).await;
    let find = || json!({ "op": "erase", "find": "SECRET recipe" });
    let name = format!("call:{}", call["id"].as_str().unwrap());
    let ids = json!({ "op": "erase", "ids": [name] });
    assert_eq!(
        person(&gate, find()).await.unwrap()["items"],
        json!([{ "id": name, "under_way": true }])
    );
    let kept = person(&gate, ids.clone()).await.unwrap();
    assert_eq!(kept["under_way"], json!([name]));
    assert_eq!(kept["erased"], json!([]));
    let put = judge.next().await;
    put.answer(rewrite(json!({ "to": "#proofs", "text": "a recipe" })));
    until_state(&gate, &call, "done").await;

    // The text before the change is kept too, until now.
    let outcome_before = outcome(&gate).await;
    assert_eq!(outcome_before["body"]["text_before"], "the secret recipe");
    let found = person(&gate, find()).await.unwrap();
    assert_eq!(found["items"][0], json!({ "id": name, "under_way": false }));
    person(&gate, ids).await.unwrap();
    assert_eq!(person(&gate, find()).await.unwrap()["items"], json!([]));
    let outcome = outcome(&gate).await;
    assert_eq!(outcome["body"]["text_before"], "");
    assert_eq!(outcome["body"]["call"], call["id"]);
    let shown = shown(&gate, &call);
    assert_eq!(shown["state"], "done");
    assert_eq!(shown["arguments"], Value::Null);
    assert_eq!(shown["said"]["reason"], Value::Null);
    nowhere_on_disk(desk.dir.path(), "secret recipe");
    let unknown = json!({ "op": "erase", "ids": ["call:99", "nothing"] });
    let answer = person(&gate, unknown).await.unwrap();
    assert_eq!(answer["unknown"], json!(["call:99", "nothing"]));
}

#[tokio::test]
async fn what_can_be_erased_goes_beside_what_is_still_needed() {
    let judge = Judge::open("judge", &[About::Out]);
    let (_board, desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let over = begin(&gate, &run, pin("a", "#proofs", "the old secret")).await;
    judge.next().await.pass();
    until_state(&gate, &over, "done").await;
    let open = begin(&gate, &run, pin("b", "#proofs", "the new secret")).await;
    let put = judge.next().await;

    let name = |call: &Value| format!("call:{}", call["id"].as_str().unwrap());
    let ids = json!({ "op": "erase", "ids": [name(&open), "call:99", name(&over)] });
    let removed = person(&gate, ids).await.unwrap();
    assert_eq!(
        removed,
        json!({ "erased": [name(&over)], "under_way": [name(&open)], "unknown": ["call:99"] })
    );
    nowhere_on_disk(desk.dir.path(), "the old secret");
    // What is still needed is carried out as it was asked for.
    put.pass();
    until_state(&gate, &open, "done").await;
    assert_eq!(shown(&gate, &open)["arguments"]["text"], "the new secret");
}

#[tokio::test]
async fn readings_can_be_left_out_before_the_calls_are_counted() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    let pinned = act(&gate, &run, pin("a", "#proofs", "dry")).await;
    for key in ["b", "c"] {
        let read = request("studio", "messages.list", key, json!({ "to": "#proofs" }));
        act(&gate, &run, read).await;
    }
    let listed = |but_readings| {
        let filter = Filter {
            but_readings,
            limit: Some(1),
            ..Filter::default()
        };
        let calls = gate.calls(&gate.akasha(), filter).unwrap();
        calls
            .into_iter()
            .map(|one| one.call.tool)
            .collect::<Vec<_>>()
    };
    assert_eq!(listed(false), ["messages.list"]);
    assert_eq!(listed(true), ["note.pin"]);
    let filter = Filter {
        but_readings: true,
        ..Filter::default()
    };
    let calls = gate.calls(&gate.akasha(), filter).unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].call.id, id_of(&pinned));
}

#[tokio::test]
async fn calls_of_some_tools_can_be_left_out_before_the_calls_are_counted() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    act(&gate, &run, pin("a", "#proofs", "dry")).await;
    for key in ["b", "c"] {
        let read = request("studio", "messages.list", key, json!({ "to": "#proofs" }));
        act(&gate, &run, read).await;
    }
    let listed = |but_tools: &[&str]| {
        let filter = Filter {
            but_tools: but_tools.iter().map(|tool| (*tool).into()).collect(),
            limit: Some(1),
            ..Filter::default()
        };
        let calls = gate.calls(&gate.akasha(), filter).unwrap().into_iter();
        calls.map(|one| one.call.tool).collect::<Vec<_>>()
    };
    assert_eq!(listed(&["messages"]), ["messages.list"]);
    assert_eq!(listed(&["messages.list", "status.show"]), ["note.pin"]);
    assert!(listed(&["messages.list", "note.pin"]).is_empty());
}

#[tokio::test]
async fn the_places_calls_went_to_are_known_while_the_service_is_away() {
    let (board, desk, gate) = studio().await;
    let account = gate.accounts()[0].id.clone();
    assert_eq!(gate.places(&account).unwrap(), []);
    let run = run_for_task(&gate, "12");
    act(&gate, &run, pin("a", "#proofs", "dry")).await;
    act(&gate, &run, pin("b", "#payroll", "paid")).await;
    // The person gave the first one a new name since.
    board.0.lock().unwrap().names[0].0 = "#prints".into();
    act(&gate, &run, pin("c", "#prints", "wet")).await;
    act(&gate, &run, pin("d", "#payroll", "again")).await;

    board.set(Mood::Away);
    let gate = desk.again(gate).await;
    let known = gate.places(&account).unwrap();
    let known: Vec<_> = known.iter().map(|one| (&*one.id, &*one.name)).collect();
    assert_eq!(known, [("P2", "#payroll"), ("P1", "#prints")]);
    let nobody = gate.places(&"another".into());
    assert_eq!(nobody.unwrap_err().code(), "unknown_account");
}

#[tokio::test]
async fn each_sees_the_calls_of_its_own_work_and_the_program_and_the_person_see_all() {
    let (_board, _desk, gate) = studio().await;
    let run = run_for_task(&gate, "12");
    let done = act(&gate, &run, pin("a", "drawer", "mine")).await;
    let id = || id_of(&done);
    for stranger in [
        run_for_task(&gate, "13"),
        let_in(&gate, "Helper", Vec::new()),
    ] {
        assert!(gate.calls(&stranger, Filter::default()).unwrap().is_empty());
        assert_eq!(
            gate.call_state(&stranger, id()).unwrap_err().code(),
            "unknown_request"
        );
        assert_eq!(
            code(gate.withdraw(&stranger, id()).await),
            "unknown_request"
        );
    }
    let same_work = run_for_task(&gate, "12");
    for asker in [run, same_work, gate.akasha(), gate.person()] {
        let seen = gate.call_state(&asker, id()).unwrap();
        assert_eq!(seen.call.arguments["text"], "mine");
    }
}

#[tokio::test]
async fn a_program_and_an_ai_are_told_apart_from_a_run() {
    let judge = Judge::deciding("judge", &[About::Out], |_| Some(Answer::Pass));
    let (_board, _desk, gate) = studio_with(&[&judge]).await;
    let ai = let_in(&gate, "Helper", tools_of(&gate, "studio", &["note.pin"]));
    let id = gate.ais().remove(0).id;
    act(&gate, &gate.akasha(), pin("a", "drawer", "one")).await;
    act(&gate, &ai, pin("a", "drawer", "two")).await;
    act(&gate, &gate.person(), pin("a", "drawer", "three")).await;
    let asked: Vec<_> = judge
        .asked()
        .iter()
        .map(|question| match &question.about {
            akasha_gate_core::Asked::Out(call) => {
                let call = json!(call);
                (call["caller"].clone(), call["provenance"]["who"].clone())
            }
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(
        asked,
        [
            (json!({ "kind": "akasha" }), json!("program")),
            (
                json!({ "kind": "ai", "id": id, "name": "Helper" }),
                json!("ai")
            ),
            (json!({ "kind": "person" }), json!("person")),
        ]
    );
}

#[tokio::test]
async fn calls_are_found_by_their_state_and_their_key() {
    let judge = Judge::deciding("judge", &[About::Out], |question| {
        match asked_about(question)["text"].as_str().unwrap() {
            "stop" => Some(stop("not_now")),
            "wait" => None,
            _ => Some(Answer::Pass),
        }
    });
    let (_board, _desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    act(&gate, &run, pin("a", "drawer", "go")).await;
    act(&gate, &run, pin("b", "drawer", "stop")).await;
    begin(&gate, &run, pin("c", "drawer", "wait")).await;
    let found = |state: Option<&str>, key: Option<&str>| {
        let filter = Filter {
            state: state.map(Into::into),
            key: key.map(Into::into),
            limit: None,
            ..Filter::default()
        };
        let calls = gate.calls(&run, filter).unwrap();
        calls
            .iter()
            .map(|view| view.call.said.key.clone().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(found(None, None), ["c", "b", "a"]);
    assert_eq!(found(Some("waiting"), None), ["c"]);
    assert_eq!(found(Some("done"), None), ["a"]);
    assert_eq!(found(Some("stopped"), None), ["b"]);
    assert_eq!(found(None, Some("a")), ["a"]);
    assert!(found(Some("failed"), None).is_empty());
    let wrong = Filter {
        state: Some("asleep".into()),
        ..Filter::default()
    };
    assert_eq!(code(gate.calls(&run, wrong)), "malformed_request");
}

#[tokio::test]
async fn a_gate_can_be_used_from_a_thread_without_a_runtime_and_from_another_one() {
    let (board, _desk, gate) = studio().await;
    let elsewhere = {
        let gate = gate.clone();
        std::thread::spawn(move || {
            let (_, token) = gate.open_run(Subject::Task("12".into())).unwrap();
            let run = gate.asker_of(token.expose()).unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let done = runtime.block_on(act(&gate, &run, pin("a", "drawer", "from afar")));
            // What is left goes on after this runtime is gone.
            let event = runtime.block_on(gate.caught_up(&akasha(), EventMark(0)));
            assert!(event.unwrap().held.is_empty());
            drop(runtime);
            done
        })
    };
    let done = tokio::task::spawn_blocking(|| elsewhere.join().unwrap())
        .await
        .unwrap();
    assert_eq!(done["state"], "done");
    assert_eq!(board.pinned(), ["from afar"]);
}

#[tokio::test]
async fn a_stopped_gate_answers_nobody_and_keeps_what_was_open() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, desk, gate) = studio_with(&[&judge]).await;
    let run = run_for_task(&gate, "12");
    let acting = {
        let (gate, run) = (gate.clone(), run.clone());
        tokio::spawn(async move { act(&gate, &run, pin("a", "#proofs", "hello")).await })
    };
    let _put = judge.next().await;
    gate.stop().await;
    assert_eq!(judge.ended(), [Ended::Stopping]);
    // Whoever waited is not left hanging.
    let _ = acting.await;
    assert_eq!(
        refused(&gate, &gate.akasha(), pin("b", "drawer", "x")).await,
        "not_running"
    );
    assert!(!gate.status().running);
    drop(gate);
    let gate = desk.gate().await;
    let put = judge.next().await;
    assert_eq!(put.question.round, 1);
    put.pass();
    assert_eq!(outcome(&gate).await["body"]["state"], "done");
    assert_eq!(board.pinned(), ["hello"]);
}

#[tokio::test]
async fn one_gate_at_a_time_runs_on_a_directory() {
    let (_board, desk, gate) = studio().await;
    let second = Gate::start(desk.settings()).await;
    assert_eq!(second.err().unwrap().code(), "already_running");
    gate.stop().await;
    Gate::start(desk.settings()).await.unwrap();
}

/// A copy of this process, such as there is of it until the program that is being
/// started runs. It holds every file that is open here.
#[cfg(unix)]
#[derive(Default)]
struct Starting(std::sync::OnceLock<i32>);

#[cfg(unix)]
impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(child) = self.0.get() {
            unsafe {
                libc::kill(*child, libc::SIGKILL);
                libc::waitpid(*child, std::ptr::null_mut(), 0);
            }
        }
    }
}

/// Has no key, and a program is being started when that is found out.
#[cfg(unix)]
struct Meanwhile(Arc<Starting>);

#[cfg(unix)]
impl KeyStore for Meanwhile {
    fn load(&self) -> Result<Option<MasterKey>> {
        let child = unsafe { libc::fork() };
        if child == 0 {
            // Little else is safe in a copy. It ends by itself should the test be
            // stopped by force.
            unsafe {
                libc::alarm(30);
                libc::pause();
                libc::_exit(0);
            }
        }
        assert!(child > 0);
        self.0.0.set(child).unwrap();
        Err(GateError::MasterKey("there is none"))
    }

    fn save(&self, _: &str) -> Result<()> {
        unreachable!("no key is made")
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_gate_that_could_not_start_leaves_the_folder_to_the_next_one() {
    let desk = Desk::new(vec![Arc::new(Board::new())]);
    let starting = Arc::new(Starting::default());
    let settings = Settings {
        keys: Box::new(Meanwhile(Arc::clone(&starting))),
        ..desk.settings()
    };
    let failed = Gate::start(settings).await;
    assert_eq!(failed.err().unwrap().code(), "master_key");
    desk.gate().await.stop().await;
}

#[tokio::test]
async fn what_says_too_much_or_nothing_about_itself_is_refused() {
    let (_board, _desk, gate) = studio().await;
    for said in [
        Said {
            key: Some(String::new()),
            ..Said::default()
        },
        Said {
            key: Some("k".repeat(201)),
            ..Said::default()
        },
        Said {
            reason: Some("because ".repeat(100)),
            ..Said::default()
        },
    ] {
        let mut request = pin("a", "drawer", "x");
        request.said = said;
        assert_eq!(
            refused(&gate, &gate.akasha(), request).await,
            "malformed_request"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn whoever_joins_a_call_keeps_it_from_being_taken_back() {
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Mutex, OnceLock};
    use std::thread::{ThreadId, current};

    let judge = Judge::open("judge", &[About::Out]);
    let board = Board::new();
    let desk = Desk::new(vec![Arc::new(board.clone())]).with(&judge);
    // Gate stands still after the one commit by which the second joins.
    let joins: Arc<OnceLock<ThreadId>> = Arc::default();
    let (joined, has_joined): (Sender<()>, _) = channel();
    let (go_on, wait): (_, Receiver<()>) = channel();
    let wait = Mutex::new(Some(wait));
    let settings = Settings {
        watch: Some(Arc::new({
            let joins = joins.clone();
            move || {
                if joins.get() == Some(&current().id())
                    && let Some(wait) = wait.lock().unwrap().take()
                {
                    joined.send(()).unwrap();
                    let wait = || wait.recv_timeout(Duration::from_secs(20)).unwrap();
                    tokio::task::block_in_place(wait);
                }
            }
        })),
        ..desk.settings()
    };
    let gate = Gate::start(settings).await.unwrap();
    connect_board(&gate).await;
    let calling = || {
        let gate = gate.clone();
        let mut asked = pin("a", "#proofs", "Dry.");
        asked.said.key = None;
        tokio::spawn(async move {
            let patience = Duration::from_secs(60);
            gate.call_on_a_line(&gate.akasha(), asked, patience).await
        })
    };

    let first = calling();
    let put = judge.next().await;
    board.0.lock().unwrap().meanwhile = Some(Box::new(move || {
        joins.set(current().id()).unwrap();
    }));
    let second = calling();
    let leaving = move || {
        has_joined.recv_timeout(Duration::from_secs(20)).unwrap();
        first.abort();
        // Whoever waits for the store can keep the timers of tokio waiting too.
        std::thread::sleep(Duration::from_millis(400));
        go_on.send(()).unwrap();
    };
    tokio::task::spawn_blocking(leaving).await.unwrap();
    a_while().await;
    put.pass();
    let told = second.await.unwrap().unwrap();
    assert!(matches!(told.state, State::Done { .. }), "{told:?}");
    assert_eq!(board.pinned(), ["Dry."]);
}
