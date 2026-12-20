//! Showing in Slack what the assistant does, against a stand-in for it.

mod support;

use akasha_gate::{Entrance, Gate};
use jiff::SignedDuration;
use serde_json::{Value, json};
use std::sync::Arc;
use support::slack::{DIRECT, Fault, PERSON, Workspace};
use support::*;

const SET: &str = "assistant.threads.setStatus";

fn doing(words: &Value, what: Value) -> Value {
    let mut asked = json!({ "op": "notify", "notice": "thinking",
                            "conversation": words["conversation"] });
    for (name, value) in what.as_object().unwrap() {
        asked[name] = value.clone();
    }
    asked
}

/// Waits until this stands at the thread.
async fn stands(workspace: &Workspace, channel: &str, thread: &str, text: Option<&str>) {
    eventually(&format!("{text:?} stands there"), async || {
        (workspace.status(channel, thread).as_deref() == text).then_some(())
    })
    .await;
}

async fn close(gate: &Gate, run: &Entrance) {
    let Entrance::Run(id) = run else {
        unreachable!()
    };
    akasha(gate, json!({ "op": "close-run", "run": id }))
        .await
        .unwrap();
}

/// What the person said, with the run for it.
async fn asked_for(workspace: &Workspace, gate: &Gate) -> (String, Value, Entrance) {
    let time = workspace.says(DIRECT, PERSON, "Is the paper here?");
    let words = arrival(gate, |one| one["person"] == true).await;
    let run = run_for(gate, &words).await;
    (time, words, run)
}

#[tokio::test]
async fn what_is_done_stands_at_the_thread_until_it_is_answered() {
    let (workspace, _desk, gate) = office().await;
    let begun = workspace.says(DIRECT, PERSON, "First");
    let words = arrival(&gate, |one| one["text"] == "First").await;
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    stands(&workspace, DIRECT, &begun, Some("is thinking…")).await;
    let run = run_for(&gate, &words).await;
    for (what, text) in [
        (json!({ "doing": "memory" }), "is looking into its memory…"),
        (
            json!({ "doing": "memory", "language": "ja-JP" }),
            "記憶を調べています…",
        ),
        (
            json!({ "doing": "web", "words": " Looking the *price* up in `the list`\nThen <@UMIKA>" }),
            "Looking the price up in the list",
        ),
    ] {
        let answer = akasha(&gate, doing(&words, what.clone())).await.unwrap();
        assert_eq!(answer["repeat"], false);
        stands(&workspace, DIRECT, &begun, Some(text)).await;
        let again = akasha(&gate, doing(&words, what)).await.unwrap();
        assert_eq!(again["repeat"], true);
    }
    let long = "ä".repeat(300);
    akasha(&gate, doing(&words, json!({ "words": long })))
        .await
        .unwrap();
    let cut = format!("{}…", "ä".repeat(100));
    stands(&workspace, DIRECT, &begun, Some(&cut)).await;
    act(&gate, &run, say("a", "Done")).await;
    stands(&workspace, DIRECT, &begun, None).await;
    a_while().await;
    assert_eq!(workspace.status(DIRECT, &begun), None);
}

#[tokio::test]
async fn a_run_that_answers_nowhere_or_elsewhere_leaves_nothing_behind() {
    let (workspace, _desk, gate) = office().await;
    let (time, words, run) = asked_for(&workspace, &gate).await;
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    stands(&workspace, DIRECT, &time, Some("is thinking…")).await;
    let elsewhere = act(&gate, &run, say_in("a", "C1", "It is here")).await;
    judge(&gate, &elsewhere, "pass").await.unwrap();
    stands(&workspace, DIRECT, &time, None).await;

    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    stands(&workspace, DIRECT, &time, Some("is thinking…")).await;
    close(&gate, &run).await;
    stands(&workspace, DIRECT, &time, None).await;
    assert_eq!(workspace.statuses().last().unwrap(), "");
}

#[tokio::test]
async fn its_own_line_is_shown_in_a_channel_too_unless_a_rule_forbids_posting() {
    let (workspace, desk, gate) = office().await;
    let time = workspace.says("C1", "UMIKA", "<@UBOT> when does the paper come?");
    let words = arrival(&gate, |one| one["mentions"] == true).await;
    let line = "Checking when the paper was ordered";
    akasha(&gate, doing(&words, json!({ "words": line })))
        .await
        .unwrap();
    stands(&workspace, "C1", &time, Some(line)).await;

    desk.write(
        "rules.toml",
        "[[rule]]\naccount = \"studio\"\naction = \"message.post\"\nto = [\"C1\"]\ndecision = \"never\"\n",
    );
    let refused = akasha(&gate, doing(&words, json!({ "doing": "memory" }))).await;
    assert_eq!(code(refused), "forbidden");
}

#[tokio::test]
async fn a_line_that_names_somebody_or_links_somewhere_gives_way_to_the_phrase() {
    let (workspace, _desk, gate) = office().await;
    let (time, words, _run) = asked_for(&workspace, &gate).await;
    for (n, line) in [
        "Asking <@UMIKA>",
        "Asking <!channel>",
        "Asking @Mika",
        "Writing to mika@paper.example",
        "Reading https://paper.example/a",
        "Reading www.paper.example",
        "**",
    ]
    .into_iter()
    .enumerate()
    {
        // Two in turn, so that each is seen to be set.
        let (doing_now, phrase) = [
            ("web", "is reading a web page…"),
            ("tasks", "is looking at the tasks…"),
        ][n % 2];
        let asked = json!({ "doing": doing_now, "words": line });
        akasha(&gate, doing(&words, asked)).await.unwrap();
        stands(&workspace, DIRECT, &time, Some(phrase)).await;
    }
}

#[tokio::test]
async fn a_rule_against_posting_ends_what_is_shown() {
    let (workspace, desk, gate) = office().await;
    let time = workspace.says("C1", "UMIKA", "<@UBOT> when does the paper come?");
    let words = arrival(&gate, |one| one["mentions"] == true).await;
    let _run = run_for(&gate, &words).await;
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    stands(&workspace, "C1", &time, Some("is thinking…")).await;
    let never = json!({ "op": "never", "account": "studio", "action": "*", "to": ["C1"] });
    gate.call(&Entrance::Person, &never).await.unwrap();
    desk.watch.turn(SignedDuration::from_secs(91));
    stands(&workspace, "C1", &time, None).await;
    assert_eq!(workspace.statuses(), ["is thinking…", ""]);
}

#[tokio::test]
async fn one_that_got_lost_is_shown_at_the_next_turn() {
    let (workspace, desk, gate) = office().await;
    let (time, words, _run) = asked_for(&workspace, &gate).await;
    workspace.fault(SET, Fault::LostBefore);
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    stands(&workspace, DIRECT, &time, Some("is thinking…")).await;
    workspace.fault(SET, Fault::LostBefore);
    desk.watch.turn(SignedDuration::from_secs(91));
    eventually("it is shown again", async || {
        (workspace.statuses() == ["is thinking…", "is thinking…"]).then_some(())
    })
    .await;
}

#[tokio::test]
async fn only_akasha_says_what_is_shown_and_only_what_gate_knows() {
    let (workspace, _desk, gate) = office().await;
    let (_, words, run) = asked_for(&workspace, &gate).await;
    for entrance in [&run, &Entrance::Person] {
        let asked = doing(&words, json!({ "words": "Pay now" }));
        assert_eq!(code(gate.call(entrance, &asked).await), "not_allowed");
    }
    for wrong in [
        json!({ "doing": "payroll" }),
        json!({ "doing": "web", "host": "paper.example" }),
        json!({ "conversation": "nowhere/C1/1.5" }),
    ] {
        let refused = akasha(&gate, doing(&words, wrong)).await;
        assert_eq!(code(refused), "malformed_request");
    }
    a_while().await;
    assert!(workspace.statuses().is_empty());
}

#[tokio::test]
async fn it_is_shown_again_before_slack_takes_it_away_while_a_run_is_at_it() {
    let (workspace, desk, gate) = office().await;
    let (_, words, run) = asked_for(&workspace, &gate).await;
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    let times = async |count: usize| {
        eventually(&format!("it was shown {count} times"), async || {
            (workspace.statuses() == vec!["is thinking…"; count]).then_some(())
        })
        .await;
        a_while().await;
        assert_eq!(workspace.statuses().len(), count);
    };
    times(1).await;
    desk.watch.turn(SignedDuration::from_secs(91));
    times(2).await;
    desk.watch.turn(SignedDuration::from_secs(91));
    times(3).await;
    // Akasha says nothing more, such as after it was stopped.
    desk.watch.turn(SignedDuration::from_mins(60));
    times(3).await;
    close(&gate, &run).await;

    // Without a run nobody works on it, and Slack takes it away by itself.
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    times(4).await;
    desk.watch.turn(SignedDuration::from_secs(91));
    times(4).await;
}

#[tokio::test]
async fn what_still_stands_there_is_taken_away_after_a_late_run() {
    let (workspace, desk, gate) = office().await;
    let (time, words, run) = asked_for(&workspace, &gate).await;
    close(&gate, &run).await;
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    stands(&workspace, DIRECT, &time, Some("is thinking…")).await;
    // Nobody works on it, so it is not shown anew, but it still stands there.
    desk.watch.turn(SignedDuration::from_secs(91));
    a_while().await;
    assert_eq!(workspace.statuses(), ["is thinking…"]);
    let late = run_for(&gate, &words).await;
    close(&gate, &late).await;
    stands(&workspace, DIRECT, &time, None).await;
}

#[tokio::test]
async fn where_slack_shows_none_nothing_takes_its_place() {
    let (workspace, _desk, gate) = office().await;
    let (time, words, run) = asked_for(&workspace, &gate).await;
    let refusal = Fault::Error("method_not_supported_for_channel_type");
    workspace.fault(SET, refusal);
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    a_while().await;
    akasha(&gate, doing(&words, json!({ "doing": "memory" })))
        .await
        .unwrap();
    a_while().await;
    let calls = workspace.room.lock().unwrap().calls.clone();
    assert_eq!(calls.iter().filter(|call| *call == SET).count(), 1);
    assert!(!calls.iter().any(|call| call.starts_with("reactions.")));
    let done = act(&gate, &run, say("a", "It came today.")).await;
    assert_eq!(done["state"], "done");
    // The next one may fare better.
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    stands(&workspace, DIRECT, &time, Some("is thinking…")).await;
}

#[tokio::test]
async fn one_that_got_lost_is_given_up_when_nobody_works_on_it() {
    let (workspace, desk, gate) = office().await;
    let (time, words, run) = asked_for(&workspace, &gate).await;
    close(&gate, &run).await;
    for _ in 0..1000 {
        workspace.fault(SET, Fault::LostBefore);
    }
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    a_while().await;
    desk.watch.turn(SignedDuration::from_secs(121));
    a_while().await;
    workspace.room.lock().unwrap().faults.clear();
    a_while().await;
    assert_eq!(workspace.status(DIRECT, &time), None);
    assert!(workspace.statuses().iter().all(String::is_empty));
}

#[tokio::test]
async fn what_could_not_be_taken_away_is_tried_again() {
    let (workspace, _desk, gate) = office().await;
    let (time, words, run) = asked_for(&workspace, &gate).await;
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    stands(&workspace, DIRECT, &time, Some("is thinking…")).await;
    workspace.fault(SET, Fault::LostBefore);
    close(&gate, &run).await;
    stands(&workspace, DIRECT, &time, None).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_crosses_with_the_answer_is_taken_away() {
    let (workspace, _desk, gate) = office().await;
    let (time, words, run) = asked_for(&workspace, &gate).await;
    let (seen, wait) = std::sync::mpsc::channel();
    let answered = {
        let (gate, runtime) = (gate.clone(), tokio::runtime::Handle::current());
        move |method: &str, done: bool| {
            // The answer arrives while the status is on its way.
            if method == SET && !done && seen.send(()).is_ok() {
                let (gate, run) = (gate.clone(), run.clone());
                tokio::task::block_in_place(|| {
                    let answer = act(&gate, &run, say("a", "It came today."));
                    assert_eq!(runtime.block_on(answer)["state"], "done");
                });
            }
        }
    };
    workspace.room.lock().unwrap().hook = Some(Arc::new(answered));
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    tokio::task::block_in_place(|| wait.recv().unwrap());
    eventually("it is taken away", async || {
        (workspace.statuses() == ["is thinking…", ""]).then_some(())
    })
    .await;
    assert_eq!(workspace.status(DIRECT, &time), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_wanted_again_while_the_last_is_taken_away_comes_back() {
    let (workspace, _desk, gate) = office().await;
    let (time, words, run) = asked_for(&workspace, &gate).await;
    akasha(&gate, doing(&words, json!({}))).await.unwrap();
    stands(&workspace, DIRECT, &time, Some("is thinking…")).await;
    let again = {
        let (gate, runtime) = (gate.clone(), tokio::runtime::Handle::current());
        let once = std::sync::Once::new();
        move |method: &str, done: bool| {
            if method == SET && done {
                once.call_once(|| {
                    let thinking = akasha(&gate, doing(&words, json!({})));
                    tokio::task::block_in_place(|| runtime.block_on(thinking)).unwrap();
                });
            }
        }
    };
    workspace.room.lock().unwrap().hook = Some(Arc::new(again));
    close(&gate, &run).await;
    eventually("it was taken away and shown again", async || {
        (workspace.statuses() == ["is thinking…", "", "is thinking…"]).then_some(())
    })
    .await;
    stands(&workspace, DIRECT, &time, Some("is thinking…")).await;
}
