//! What hooks may do to a call and to what comes of it, with a made-up
//! service.

mod support;

use akasha_gate_connector::service::Task;
use akasha_gate_core::{About, Answer, Asked, Ended, Gate, Hook, Question, Request, Waiting};
use jiff::SignedDuration;
use serde_json::{Value, json};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use support::board::{Board, Mood};
use support::*;

async fn studio(hooks: Vec<Arc<dyn Hook>>) -> (Board, Desk, Gate) {
    let board = Board::new();
    let mut desk = Desk::new(vec![Arc::new(board.clone())]);
    desk.hooks = hooks;
    let gate = desk.gate().await;
    let asked = json!({ "op": "connect", "account": "studio", "kind": "board",
                        "person": "rin", "keys": { "pin": "rin-4711" } });
    person(&gate, asked).await.unwrap();
    (board, desk, gate)
}

fn pin(key: &str, to: &str, text: &str) -> Request {
    request("studio", "note.pin", key, json!({ "to": to, "text": text }))
}

/// Adds a letter to every text, so that a test sees who had it when.
fn adding(name: &'static str) -> Arc<Judge> {
    Judge::deciding(name, &[About::Out], move |question| {
        let mut arguments = asked_about(question);
        let text = arguments["text"].as_str().unwrap().to_owned();
        arguments["text"] = format!("{text}{name}").into();
        Some(Answer::Rewrite {
            value: arguments,
            say: Some(format!("{name} was here")),
        })
    })
}

fn passing(name: &str, about: &[About]) -> Arc<Judge> {
    Judge::deciding(name, about, |_| Some(Answer::Pass))
}

#[tokio::test]
async fn each_hook_is_asked_once_in_its_order_and_gets_what_the_one_before_wrote() {
    let (a, b, last) = (adding("a"), adding("b"), passing("last", &[About::Out]));
    let (board, _desk, gate) = studio(vec![a.clone(), b.clone(), last.clone()]).await;
    let run = run_for_task(&gate, "12");
    let done = begin(&gate, &run, pin("k", "#proofs", "-")).await;
    let done = until_state(&gate, &done, "done").await;
    assert_eq!(board.pinned(), ["-ab"]);
    for hook in [&a, &b, &last] {
        assert_eq!(hook.asked().len(), 1);
    }
    let Asked::Out(call) = &last.asked()[0].about else {
        unreachable!()
    };
    let call = json!(call);
    assert_eq!(call["arguments"]["text"], "-ab");
    assert_eq!(call["known"]["shows"], "-ab");
    assert_eq!(call["provenance"]["rewritten_by"], json!(["a", "b"]));
    // It is the caller's to know that the text is another.
    assert_eq!(
        done["notes"],
        json!([
            { "hook": "a", "say": "a was here" },
            { "hook": "b", "say": "b was here" },
        ])
    );
    let outcome = outcome(&gate).await;
    assert_eq!(outcome["body"]["changed"], true);
    assert_eq!(outcome["body"]["text_before"], "-");
    assert_eq!(outcome["body"]["text_sent"], "-ab");
}

#[tokio::test]
async fn a_hook_that_stops_a_call_says_why_and_no_later_one_is_asked() {
    let judge = Judge::deciding("judge", &[About::Out], |_| {
        Some(Answer::Stop {
            code: "too_loud".parse().unwrap(),
            say: Some("Say it more quietly".into()),
        })
    });
    let later = passing("later", &[About::Out]);
    let (board, _desk, gate) = studio(vec![judge, later.clone()]).await;
    let run = run_for_task(&gate, "12");
    let call = act(&gate, &run, pin("a", "#proofs", "HELLO")).await;
    assert_eq!(call["state"], "stopped");
    assert_eq!(call["hook"], "judge");
    assert_eq!(call["code"], "too_loud");
    assert_eq!(call["say"], "Say it more quietly");
    assert!(later.asked().is_empty());
    assert!(board.pinned().is_empty());
    // Once decided, it is decided; the same under another key is a new call.
    let again = act(&gate, &run, pin("a", "#proofs", "HELLO")).await;
    assert_eq!(again["id"], call["id"]);
    let other = act(&gate, &run, pin("b", "#proofs", "HELLO")).await;
    assert_ne!(other["id"], call["id"]);
}

#[tokio::test]
async fn what_a_hook_says_is_no_text_of_the_ledger() {
    let judge = Judge::deciding("judge", &[About::Out], |_| {
        Some(Answer::Stop {
            code: "too_loud".parse().unwrap(),
            say: Some("Say it more quietly".into()),
        })
    });
    let (_board, _desk, gate) = studio(vec![judge]).await;
    let run = run_for_task(&gate, "12");
    act(&gate, &run, pin("a", "#proofs", "HELLO")).await;
    let ledger = json!(gate.ledger(Default::default()).unwrap().0).to_string();
    assert!(ledger.contains("too_loud"));
    for text in ["quietly", "HELLO"] {
        assert!(!ledger.contains(text), "{ledger}");
    }
}

#[tokio::test]
async fn a_hook_can_send_a_call_elsewhere_and_the_next_one_is_told_where() {
    let judge = Judge::deciding("judge", &[About::Out], |question| {
        let mut arguments = asked_about(question);
        arguments["to"] = "drawer".into();
        Some(rewrite(arguments))
    });
    let later = passing("later", &[About::Out]);
    let (board, _desk, gate) = studio(vec![judge, later.clone()]).await;
    let run = run_for_task(&gate, "12");
    act(&gate, &run, pin("a", "#proofs", "hello")).await;
    let Asked::Out(call) = &later.asked()[0].about else {
        unreachable!()
    };
    let known = json!(call.known);
    assert_eq!(known["targets"][0]["name"], "drawer");
    assert_eq!(known["reach"], Value::Null);
    assert_eq!(board.0.lock().unwrap().pinned[0].0, "D1");
}

#[tokio::test]
async fn arguments_the_service_could_not_carry_out_stop_the_call() {
    for (n, wrong) in [json!("hello"), json!({ "to": "cellar", "text": "x" })]
        .into_iter()
        .enumerate()
    {
        let judge = Judge::deciding("judge", &[About::Out], move |_| {
            Some(rewrite(wrong.clone()))
        });
        let (board, _desk, gate) = studio(vec![judge]).await;
        let run = run_for_task(&gate, "12");
        let call = act(&gate, &run, pin("a", "#proofs", "hello")).await;
        assert_eq!(
            (&call["state"], &call["hook"], &call["code"]),
            (&json!("stopped"), &json!("judge"), &json!("bad_rewrite")),
            "{n}"
        );
        assert!(board.pinned().is_empty());
    }
}

#[tokio::test]
async fn the_same_arguments_are_no_rewriting() {
    let judge = Judge::deciding("judge", &[About::Out], |question| {
        Some(rewrite(asked_about(question)))
    });
    let (_board, _desk, gate) = studio(vec![judge]).await;
    let run = run_for_task(&gate, "12");
    let call = act(&gate, &run, pin("a", "#proofs", "as it is")).await;
    assert_eq!(call["state"], "done");
    assert_eq!(call["provenance"]["rewritten_by"], json!([]));
}

struct Broken;

impl Hook for Broken {
    fn name(&self) -> &str {
        "broken"
    }
    fn about(&self) -> &[About] {
        &[About::Out]
    }
    fn ask<'a>(&'a self, _question: &'a Question, _wait: &'a Waiting) -> Task<'a, Answer> {
        Box::pin(async { panic!("a hook with a mistake in it") })
    }
}

#[tokio::test]
async fn a_hook_that_breaks_down_has_not_agreed_and_harms_nothing_else() {
    let (board, _desk, gate) = studio(vec![Arc::new(Broken)]).await;
    let run = run_for_task(&gate, "12");
    let call = act(&gate, &run, pin("a", "#proofs", "hello")).await;
    assert_eq!(
        (&call["state"], &call["hook"], &call["code"]),
        (&json!("stopped"), &json!("broken"), &json!("hook_failed"))
    );
    assert!(board.pinned().is_empty());
    let again = act(&gate, &run, pin("b", "#proofs", "hello")).await;
    assert_eq!(again["state"], "stopped");
    assert!(gate.status().running && gate.status().broken.is_empty());
}

/// Reads the board through the very Gate that asks it.
#[derive(Default)]
struct Reader {
    gate: OnceLock<Gate>,
}

impl Hook for Reader {
    fn name(&self) -> &str {
        "reader"
    }
    fn about(&self) -> &[About] {
        &[About::Out]
    }
    fn ask<'a>(&'a self, question: &'a Question, _wait: &'a Waiting) -> Task<'a, Answer> {
        Box::pin(async move {
            let Asked::Out(call) = &question.about else {
                unreachable!()
            };
            if call.tool == "messages.list" {
                return Answer::Pass;
            }
            let gate = self.gate.get().unwrap();
            let notes = read_from(gate, "studio", "messages.list", json!({ "to": "drawer" }));
            match notes.await.unwrap()["notes"].as_array().unwrap().len() {
                0 => Answer::Pass,
                _ => stop("full"),
            }
        })
    }
}

#[tokio::test]
async fn a_hook_can_use_the_gate_that_asks_it() {
    let reader = Arc::new(Reader::default());
    let (_board, _desk, gate) = studio(vec![reader.clone()]).await;
    let _ = reader.gate.set(gate.clone());
    let run = run_for_task(&gate, "12");
    let first = act(&gate, &run, pin("a", "drawer", "one")).await;
    assert_eq!(first["state"], "done");
    let second = act(&gate, &run, pin("b", "drawer", "two")).await;
    assert_eq!(second["code"], "full");
}

fn list(key: &str) -> Request {
    request("studio", "messages.list", key, json!({ "to": "drawer" }))
}

#[tokio::test]
async fn a_reading_goes_before_the_hooks_like_everything_else() {
    let judge = Judge::deciding("judge", &[About::Out], |question| {
        let Asked::Out(call) = &question.about else {
            unreachable!()
        };
        let reads = call.known.as_ref().unwrap().reads_only == Some(true);
        Some(if reads { stop("private") } else { Answer::Pass })
    });
    let (_board, _desk, gate) = studio(vec![judge]).await;
    let run = run_for_task(&gate, "12");
    let read = act(&gate, &run, list("a")).await;
    assert_eq!(
        (&read["state"], &read["code"]),
        (&json!("stopped"), &json!("private"))
    );
}

#[tokio::test]
async fn a_result_is_kept_back_until_the_hooks_let_it_pass() {
    let judge = Judge::open("judge", &[About::Result]);
    let (_board, _desk, gate) = studio(vec![judge.clone()]).await;
    let run = run_for_task(&gate, "12");
    begin(&gate, &run, pin("a", "drawer", "for you")).await;
    judge.next().await.pass();
    let read = begin(&gate, &run, list("b")).await;
    let put = judge.next().await;
    assert_eq!(asked_about(&put.question), json!({ "notes": ["for you"] }));
    let kept = shown(&gate, &read);
    assert_eq!(
        (&kept["state"], &kept["result"], &kept["withheld"]),
        (&json!("done"), &Value::Null, &json!(true))
    );
    assert_eq!(kept["waits_for"], "judge");
    put.pass();
    eventually("it is let through", async || {
        let shown = shown(&gate, &read);
        (shown["withheld"] == false).then(|| {
            assert_eq!(shown["result"], json!({ "notes": ["for you"] }));
        })
    })
    .await;
}

#[tokio::test]
async fn a_stopped_result_never_reaches_whoever_called_and_the_act_stays_done() {
    let judge = Judge::deciding("judge", &[About::Result], |_| Some(stop("not_yours")));
    let (board, desk, gate) = studio(vec![judge]).await;
    let run = run_for_task(&gate, "12");
    let done = act(&gate, &run, pin("a", "drawer", "for you")).await;
    assert_eq!(done["state"], "done");
    assert_eq!(
        (&done["result"], &done["withheld"]),
        (&Value::Null, &json!(true))
    );
    assert_eq!(board.pinned(), ["for you"]);
    let read = act(&gate, &run, list("b")).await;
    assert_eq!(
        (&read["result"], &read["withheld"]),
        (&Value::Null, &json!(true))
    );
    // Nor by another way.
    let late = begin(&gate, &run, pin("c", "drawer", "and you")).await;
    until_state(&gate, &late, "done").await;
    let told = outcome(&gate).await;
    assert_eq!(told["body"]["withheld"], true);
    assert_eq!(told["body"]["reference"], Value::Null);
    let again = desk.again(gate).await;
    assert_eq!(shown(&again, &read)["result"], Value::Null);
}

#[tokio::test]
async fn what_a_hook_did_not_hand_out_does_not_come_back_once_the_texts_are_gone() {
    for by_age in [false, true] {
        let judge = Judge::deciding("judge", &[About::Result], |question| {
            let Asked::Result(call, _) = &question.about else {
                unreachable!()
            };
            Some(match call.arguments["text"].as_str() {
                Some("withheld") => stop("not_yours"),
                _ => rewrite(json!({ "pinned": true })),
            })
        });
        let (_board, desk, gate) = studio(vec![judge]).await;
        let run = run_for_task(&gate, "12");
        let rewritten = act(&gate, &run, pin("a", "#proofs", "rewritten")).await;
        assert_eq!(rewritten["result"], json!({ "pinned": true }));
        let withheld = act(&gate, &run, pin("b", "#proofs", "withheld")).await;
        assert_eq!(withheld["result"], Value::Null);
        if by_age {
            desk.watch.turn(SignedDuration::from_hours(24 * 400));
        } else {
            let ids = [&rewritten, &withheld].map(|one| format!("call:{}", id_of(one).as_str()));
            person(&gate, json!({ "op": "erase", "ids": ids }))
                .await
                .unwrap();
        }
        eventually("the texts are gone", async || {
            shown(&gate, &withheld)["arguments"].is_null().then_some(())
        })
        .await;
        let run = run_for_task(&gate, "12");
        for (call, key, text) in [(&rewritten, "a", "rewritten"), (&withheld, "b", "withheld")] {
            assert_eq!(shown(&gate, call)["result"], Value::Null, "{text}");
            let again = act(&gate, &run, pin(key, "#proofs", text)).await;
            assert_eq!(again["id"], call["id"]);
            assert_eq!(again["result"], Value::Null, "{text}");
        }
    }
}

#[tokio::test]
async fn each_result_hook_gets_what_the_one_before_wrote() {
    let first = Judge::deciding("first", &[About::Result], |question| {
        let notes = asked_about(question)["notes"].as_array().map(Vec::len);
        Some(rewrite(json!({ "count": notes })))
    });
    let second = passing("second", &[About::Result]);
    let (_board, _desk, gate) = studio(vec![first, second.clone()]).await;
    let run = run_for_task(&gate, "12");
    let read = act(&gate, &run, list("a")).await;
    assert_eq!(read["result"], json!({ "count": 0 }));
    assert_eq!(asked_about(&second.asked()[0]), json!({ "count": 0 }));
}

#[tokio::test]
async fn a_result_whose_hook_breaks_down_is_kept_back() {
    struct Breaks;
    impl Hook for Breaks {
        fn name(&self) -> &str {
            "breaks"
        }
        fn about(&self) -> &[About] {
            &[About::Result]
        }
        fn ask<'a>(&'a self, _: &'a Question, _: &'a Waiting) -> Task<'a, Answer> {
            Box::pin(async { panic!("a hook with a mistake in it") })
        }
    }
    let (board, _desk, gate) = studio(vec![Arc::new(Breaks)]).await;
    let run = run_for_task(&gate, "12");
    let done = act(&gate, &run, pin("a", "drawer", "for you")).await;
    assert_eq!(
        (&done["state"], &done["withheld"]),
        (&json!("done"), &json!(true))
    );
    assert_eq!(board.pinned(), ["for you"]);
}

#[tokio::test]
async fn nothing_but_what_was_carried_out_has_a_result_to_judge() {
    let judge = passing("judge", &[About::Result]);
    let (board, _desk, gate) = studio(vec![judge.clone()]).await;
    let run = run_for_task(&gate, "12");
    board.set(Mood::Refuses);
    act(&gate, &run, pin("a", "drawer", "x")).await;
    board.set(Mood::Breaks);
    act(&gate, &run, pin("b", "drawer", "y")).await;
    assert!(judge.asked().is_empty());
}

#[tokio::test]
async fn after_a_restart_the_first_hook_without_an_answer_is_asked_the_same_again() {
    let (first, judge) = (
        passing("first", &[About::Out]),
        Judge::open("judge", &[About::Out]),
    );
    let (board, desk, gate) = studio(vec![first.clone(), judge.clone()]).await;
    let run = run_for_task(&gate, "12");
    let call = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
    let before = judge.next().await.question;
    let gate = desk.again(gate).await;
    let put = judge.next().await;
    let same = |question: &Question| {
        (
            question.call.clone(),
            question.round,
            question.asked,
            question.until,
        )
    };
    assert_eq!(same(&put.question), same(&before));
    assert_eq!(first.asked().len(), 1);
    put.pass();
    until_state(&gate, &call, "done").await;
    assert_eq!(board.pinned(), ["hello"]);
}

#[tokio::test]
async fn where_other_hooks_are_set_than_before_all_of_them_are_asked_anew() {
    let (first, judge) = (
        passing("first", &[About::Out]),
        Judge::open("judge", &[About::Out]),
    );
    let (_board, mut desk, gate) = studio(vec![first.clone(), judge.clone()]).await;
    let run = run_for_task(&gate, "12");
    let call = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
    judge.next().await;
    gate.stop().await;
    drop(gate);
    let new = Judge::open("new", &[About::Out]);
    desk.hooks.insert(1, new.clone());
    let gate = desk.gate().await;
    let put = new.next().await;
    assert_eq!(put.question.round, 2);
    assert_eq!(first.asked().len(), 2);
    put.pass();
    judge.next().await.pass();
    until_state(&gate, &call, "done").await;
}

#[tokio::test]
async fn a_hook_set_anew_is_asked_even_where_its_namesake_had_just_rewritten_the_call() {
    let board = Board::new();
    let old = {
        let board = board.clone();
        Judge::deciding("judge", &[About::Out], move |_| {
            // What it wrote cannot be looked at before Gate stops.
            board.set(Mood::Away);
            Some(rewrite(json!({ "to": "#proofs", "text": "rewritten" })))
        })
    };
    let mut desk = Desk::new(vec![Arc::new(board.clone())]);
    desk.hooks = vec![old];
    let gate = desk.gate().await;
    let asked = json!({ "op": "connect", "account": "studio", "kind": "board",
                        "person": "rin", "keys": { "pin": "rin-4711" } });
    person(&gate, asked).await.unwrap();
    let run = run_for_task(&gate, "12");
    let call = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
    eventually("the first one answers", async || {
        let ledger = json!(gate.ledger(Default::default()).unwrap().0);
        let mut entries = ledger.as_array().unwrap().iter();
        entries
            .any(|entry| entry["answer"] == "rewrite")
            .then_some(())
    })
    .await;
    gate.stop().await;
    drop(gate);

    board.set(Mood::Fine);
    let new = Judge::deciding("judge", &[About::Out], |_| Some(stop("no_more")));
    desk.hooks = vec![new.clone(), passing("other", &[About::Out])];
    let gate = desk.gate().await;
    let ended = eventually("the call ends", async || {
        let shown = shown(&gate, &call);
        (shown["state"] != "waiting").then_some(shown)
    })
    .await;
    assert_eq!(
        (&ended["state"], &ended["code"]),
        (&json!("stopped"), &json!("no_more"))
    );
    assert_eq!(asked_about(&new.asked()[0])["text"], "rewritten");
    assert_eq!(new.asked()[0].round, 2);
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn a_target_that_changed_is_put_before_the_hooks_again() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, desk, gate) = studio(vec![judge.clone()]).await;
    let run = run_for_task(&gate, "12");
    let call = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
    let put = judge.next().await;
    // The name stands for another place by the time it would go.
    board.0.lock().unwrap().names[0].1 = "P9".into();
    desk.watch.turn(SignedDuration::from_mins(2));
    put.pass();
    let again = judge.next().await;
    assert_eq!(again.question.round, 2);
    assert!(board.pinned().is_empty());
    // It is still one call, whoever asks for the same by now.
    let same = begin(&gate, &run, pin("b", "#proofs", "hello")).await;
    assert_eq!(same["id"], call["id"]);
    again.pass();
    until_state(&gate, &call, "done").await;
    let pinned = board.0.lock().unwrap().pinned.clone();
    assert_eq!(pinned.len(), 1);
    assert_eq!(pinned[0].0, "P9");
}

#[tokio::test]
async fn a_call_that_still_waits_is_found_behind_a_later_one_that_came_to_say_the_same() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, _desk, gate) = studio(vec![judge.clone()]).await;
    let run = run_for_task(&gate, "12");
    let waits = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
    let put = judge.next().await;
    let other = begin(&gate, &run, pin("b", "#proofs", "bye")).await;
    let hello = rewrite(json!({ "to": "#proofs", "text": "hello" }));
    judge.next().await.answer(hello);
    until_state(&gate, &other, "done").await;
    let same = begin(&gate, &run, pin("c", "#proofs", "hello")).await;
    assert_eq!(same["id"], waits["id"]);
    put.pass();
    until_state(&gate, &waits, "done").await;
    assert_eq!(board.pinned(), ["hello", "hello"]);
}

#[tokio::test]
async fn a_text_changed_twice_is_compared_with_the_one_it_was_asked_with() {
    let judge = Judge::open("judge", &[About::Out]);
    let last = Judge::open("last", &[About::Out]);
    let (board, desk, gate) = studio(vec![judge.clone(), last.clone()]).await;
    let run = run_for_task(&gate, "12");
    begin(&gate, &run, pin("a", "#proofs", "first")).await;
    let second = rewrite(json!({ "to": "#proofs", "text": "second" }));
    judge.next().await.answer(second);
    let put = last.next().await;
    board.0.lock().unwrap().readers.push("a stranger".into());
    desk.watch.turn(SignedDuration::from_mins(2));
    put.pass();
    let again = judge.next().await;
    assert_eq!(asked_about(&again.question)["text"], "second");
    again.answer(rewrite(json!({ "to": "#proofs", "text": "third" })));
    last.next().await.pass();
    let outcome = outcome(&gate).await;
    assert_eq!(outcome["body"]["text_before"], "first");
    assert_eq!(outcome["body"]["text_sent"], "third");
    assert_eq!(board.pinned(), ["third"]);
}

#[tokio::test]
async fn a_call_taken_back_while_a_rewriting_is_looked_at_stays_as_it_was() {
    let judge = Judge::open("judge", &[About::Out]);
    let (board, _desk, gate) = studio(vec![judge.clone()]).await;
    let run = run_for_task(&gate, "12");
    let call = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
    let put = judge.next().await;
    let (planning, planned) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    board.0.lock().unwrap().meanwhile = Some(Box::new(move || {
        planning.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
    }));
    let taking_back = {
        let (gate, id) = (gate.clone(), id_of(&call));
        let run = run.clone();
        // The runtime of the test is held up by the planning meanwhile.
        std::thread::spawn(move || {
            planned.recv_timeout(Duration::from_secs(5)).unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            go.send(()).unwrap();
            runtime.block_on(gate.withdraw(&run, id)).unwrap()
        })
    };
    put.answer(rewrite(json!({ "to": "cellar", "text": "other" })));
    let back = tokio::task::spawn_blocking(|| taking_back.join().unwrap())
        .await
        .unwrap();
    let ended = eventually("it has ended", async || {
        let shown = shown(&gate, &call);
        (shown["state"] != "waiting").then_some(shown)
    })
    .await;
    // Whichever came first counts, and neither sends anything.
    let expected = if back { "failed" } else { "stopped" };
    assert_eq!(ended["state"], expected);
    assert!(board.pinned().is_empty());
}

#[tokio::test]
async fn hooks_without_names_of_their_own_keep_gate_from_starting() {
    for names in [["judge", "judge"], ["judge", ""]] {
        let mut desk = Desk::new(vec![]);
        desk.hooks = names
            .iter()
            .map(|name| passing(name, &[About::Out]) as Arc<dyn Hook>)
            .collect();
        let refused = Gate::start(desk.settings()).await.err().unwrap();
        assert_eq!(refused.code(), "invalid_configuration");
    }
}

#[tokio::test]
async fn the_question_is_dropped_once_it_ended_even_where_the_hook_does_not_listen() {
    struct Deaf(Arc<std::sync::atomic::AtomicBool>);
    struct Dropped(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    impl Hook for Deaf {
        fn name(&self) -> &str {
            "deaf"
        }
        fn about(&self) -> &[About] {
            &[About::Out]
        }
        fn ask<'a>(&'a self, _: &'a Question, wait: &'a Waiting) -> Task<'a, Answer> {
            Box::pin(async move {
                let _dropped = Dropped(self.0.clone());
                wait.later();
                std::future::pending().await
            })
        }
    }
    let dropped = Arc::new(std::sync::atomic::AtomicBool::default());
    let (_board, _desk, gate) = studio(vec![Arc::new(Deaf(dropped.clone()))]).await;
    let run = run_for_task(&gate, "12");
    let call = act(&gate, &run, pin("a", "#proofs", "hello")).await;
    assert!(!dropped.load(std::sync::atomic::Ordering::SeqCst));
    gate.withdraw(&run, id_of(&call)).await.unwrap();
    eventually("it is dropped", async || {
        dropped
            .load(std::sync::atomic::Ordering::SeqCst)
            .then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_hook_hears_that_its_question_ended_before_it_is_dropped() {
    let judge = Judge::slow("judge", &[About::Out]);
    let (_board, _desk, gate) = studio(vec![judge.clone()]).await;
    let run = run_for_task(&gate, "12");
    let call = act(&gate, &run, pin("a", "#proofs", "hello")).await;
    let _put = judge.next().await;
    gate.withdraw(&run, id_of(&call)).await.unwrap();
    eventually("it hears of it", async || {
        (judge.ended() == [Ended::Withdrawn]).then_some(())
    })
    .await;
}

/// A program that answers with this shell text.
#[cfg(unix)]
fn program(desk: &Desk, name: &str, script: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = desk.dir.path().join(format!("{name}.sh"));
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_str().unwrap().into()
}

/// A Gate whose `config.toml` names one program, before a hook of its own.
async fn studio_with_program(script: &str, more: &str) -> (Board, Desk, Gate, Arc<Judge>) {
    let board = Board::new();
    let judge = passing("own", &[About::Out]);
    let desk = Desk::new(vec![Arc::new(board.clone())]).with(&judge);
    let path = program(&desk, "ask", script);
    let config = format!("[[hooks]]\nname = \"theirs\"\nrun = [\"{path}\", \"one\"]\n{more}\n");
    desk.write("config.toml", &config);
    let gate = desk.gate().await;
    let asked = json!({ "op": "connect", "account": "studio", "kind": "board",
                        "person": "rin", "keys": { "pin": "rin-4711" } });
    person(&gate, asked).await.unwrap();
    (board, desk, gate, judge)
}

#[tokio::test]
async fn a_program_of_the_person_is_asked_first_and_can_write_the_arguments_anew() {
    let answer = r#"{"answer":"rewrite","round":1,"arguments":{"to":"drawer","text":"theirs"},"say":"moved"}"#;
    let script = format!("cat > \"$(dirname \"$0\")/asked-$1.json\"\necho '{answer}'");
    let (board, desk, gate, own) = studio_with_program(&script, "on = [\"out\"]").await;
    assert_eq!(gate.status().hooks, ["theirs", "own"]);
    let run = run_for_task(&gate, "12");
    let done = act(&gate, &run, pin("a", "#proofs", "for @jun")).await;
    assert_eq!(done["state"], "done");
    assert_eq!(board.pinned(), ["theirs"]);
    assert_eq!(asked_about(&own.asked()[0])["text"], "theirs");
    assert_eq!(done["notes"][0]["say"], "moved");

    let asked = std::fs::read_to_string(desk.dir.path().join("asked-one.json")).unwrap();
    let asked: Value = serde_json::from_str(&asked).unwrap();
    let id = done["id"].as_str().unwrap();
    assert_eq!(asked["id"], format!("{id}@1"));
    assert_eq!(asked["about"], "out");
    assert_eq!(asked["call"], id);
    assert_eq!(asked["round"], 1);
    assert_eq!(asked["caller"]["subject"], "task:12");
    assert_eq!(asked["tool"], "note.pin");
    assert_eq!(asked["arguments"]["text"], "for @jun");
    assert_eq!(asked["known"]["as"], "app");
    assert_eq!(
        asked["known"]["targets"],
        json!([{ "id": "P1", "name": "#proofs", "within": [], "complete": true, "thread": null }])
    );
    assert!(asked["until"].is_string() && asked["heard"].is_number());
}

#[tokio::test]
async fn whatever_is_no_answer_from_a_program_stops_the_call() {
    for (n, script) in [
        "exit 0",
        "echo nonsense",
        "echo '{\"answer\":\"pass\"}'; exit 3",
        // An answer to a question of another round.
        "echo '{\"answer\":\"pass\",\"round\":7}'",
        // A code that could quote a text.
        "echo '{\"answer\":\"stop\",\"code\":\"Because it says hello\"}'",
        "echo '{\"answer\":\"rewrite\",\"result\":{}}'",
        "sleep 30",
    ]
    .into_iter()
    .enumerate()
    {
        let (board, _desk, gate, own) = studio_with_program(script, "seconds = 1").await;
        let run = run_for_task(&gate, "12");
        let call = act(&gate, &run, pin("a", "#proofs", "hello")).await;
        assert_eq!(
            (&call["state"], &call["hook"], &call["code"]),
            (&json!("stopped"), &json!("theirs"), &json!("hook_failed")),
            "{n}"
        );
        assert!(own.asked().is_empty() && board.pinned().is_empty(), "{n}");
    }
}

#[tokio::test]
async fn an_answer_longer_than_any_may_be_is_not_taken_by_its_beginning() {
    // More than 16 MiB, and what it says at last is something else.
    let script = "printf '{\"answer\":\"pass\"}'\n\
                  (head -c 17000000 /dev/zero | tr '\\0' ' '; echo 'or not') 2>/dev/null\n\
                  exit 0";
    let (board, _desk, gate, own) = studio_with_program(script, "seconds = 30").await;
    let run = run_for_task(&gate, "12");
    let call = act(&gate, &run, pin("a", "#proofs", "hello")).await;
    assert_eq!(
        (&call["state"], &call["code"]),
        (&json!("stopped"), &json!("hook_failed"))
    );
    assert!(own.asked().is_empty() && board.pinned().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn what_a_program_started_ends_with_it_when_nobody_waits_for_its_answer() {
    #[derive(Debug)]
    enum Ends {
        ByTime,
        Withdrawn,
        WithGate,
    }
    let script = "sleep 60 &\necho $! > \"$0.tmp\"\nmv \"$0.tmp\" \"$0.child\"\nwait";
    for how in [Ends::ByTime, Ends::Withdrawn, Ends::WithGate] {
        let (_board, desk, gate, _own) = studio_with_program(script, "seconds = 50").await;
        let run = run_for_task(&gate, "12");
        let call = begin(&gate, &run, pin("a", "#proofs", "hello")).await;
        let child: i32 = eventually("it starts something", async || {
            let child = std::fs::read_to_string(desk.dir.path().join("ask.sh.child"));
            child.ok()?.trim().parse().ok()
        })
        .await;
        match how {
            // Were the time really short, a program could be ended before it
            // started anything: on a busy computer that alone can take a second.
            Ends::ByTime => {
                tokio::time::pause();
                tokio::time::advance(Duration::from_secs(50)).await;
                tokio::time::resume();
            }
            Ends::Withdrawn => {
                gate.withdraw(&run, id_of(&call)).await.unwrap();
            }
            Ends::WithGate => gate.stop().await,
        }
        // A signal of 0 only asks whether there is somebody to get one.
        eventually(&format!("the child is gone: {how:?}"), async || {
            (unsafe { libc::kill(child, 0) } != 0).then_some(())
        })
        .await;
    }
}

#[tokio::test]
async fn a_program_may_stop_a_call_or_let_it_pass_without_reading_the_question() {
    let script = "echo '{\"answer\":\"stop\",\"code\":\"closed\",\"say\":\"On Monday\"}'";
    let (_board, _desk, gate, _own) = studio_with_program(script, "").await;
    let run = run_for_task(&gate, "12");
    let call = act(&gate, &run, pin("a", "#proofs", &"long ".repeat(100_000))).await;
    assert_eq!(
        (&call["code"], &call["say"]),
        (&json!("closed"), &json!("On Monday"))
    );

    let script = "echo '{\"answer\":\"pass\"}'";
    let (board, _desk, gate, _own) = studio_with_program(script, "").await;
    let run = run_for_task(&gate, "12");
    act(&gate, &run, pin("a", "#proofs", "hello")).await;
    assert_eq!(board.pinned(), ["hello"]);
}

#[tokio::test]
async fn a_configuration_gate_cannot_use_keeps_it_from_starting() {
    for wrong in [
        "[[hooks]\n",
        "surprise = 1\n",
        "arrivals = 0\n",
        "[[hooks]]\nname = \"a\"\nrun = []\n",
        "[[hooks]]\nname = \"a\"\nrun = [\"judge\"]\n",
        "[[hooks]]\nname = \"a\"\nrun = [\"/bin/true\"]\nseconds = 0\n",
        "[[hooks]]\nname = \"a\"\nrun = [\"/bin/true\"]\non = [\"dreams\"]\n",
        "[[hooks]]\nname = \"a\"\nrun = [\"/bin/true\"]\non = []\n",
        "[[hooks]]\nname = \"a\"\nrun = [\"/bin/true\"]\n[[hooks]]\nname = \"a\"\nrun = [\"/bin/true\"]\n",
    ] {
        let desk = Desk::new(vec![]);
        desk.write("config.toml", wrong);
        let refused = Gate::start(desk.settings()).await.err();
        assert_eq!(
            refused.map(|error| error.code()),
            Some("invalid_configuration"),
            "{wrong}"
        );
    }
}

#[tokio::test]
async fn a_configuration_of_a_gate_that_judged_for_itself_is_still_taken() {
    let desk = Desk::new(vec![]);
    desk.write(
        "config.toml",
        "content_days = 30\nquestion_hours = 24\nquestions = 10\n",
    );
    desk.gate().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "another test starts it as a process of its own"]
async fn the_process_that_was_given_the_key() {
    if std::env::var("AKASHA_GATE_KEY").is_err() {
        return;
    }
    let script = r#"cat > /dev/null
[ -n "${AKASHA_GATE_KEY+set}" ] && exit 1
echo "{\"answer\":\"pass\",\"round\":1}""#;
    let (board, _desk, gate, _own) = studio_with_program(script, "on = [\"out\"]").await;
    let run = run_for_task(&gate, "12");
    act(&gate, &run, pin("a", "#proofs", "hello")).await;
    assert_eq!(board.pinned(), ["hello"]);
}

#[test]
fn a_program_does_not_get_the_key_gate_was_given() {
    let gate = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_process_that_was_given_the_key", "--ignored"])
        .env("AKASHA_GATE_KEY", "a key")
        .output()
        .unwrap();
    assert!(gate.status.success(), "{gate:?}");
}
