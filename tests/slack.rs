//! Talking with the person in Slack, against a stand-in for it.

mod support;

use akasha_gate_core::{About, Asked, Gate, Question, Subject};
use jiff::SignedDuration;
use serde_json::{Value, json};
use std::sync::Arc;
use support::slack::{APP, BOT, DIRECT, Fault, PERSON, Workspace, typed};
use support::*;

/// A connected workspace whose calls a hook leaves to the test.
async fn judged_office() -> (Arc<Judge>, Workspace, Desk, Gate) {
    let judge = Judge::open("judge", &[About::Out]);
    let (workspace, desk, gate) = office_with(|desk| desk.with(&judge)).await;
    (judge, workspace, desk, gate)
}

fn known(question: &Question) -> Value {
    match &question.about {
        Asked::Out(call) => json!(call.known),
        _ => unreachable!(),
    }
}

/// The event that tells how the call ended, once Gate knows for sure.
async fn settled(gate: &Gate, call: &Value, state: &str) -> Value {
    arrival(gate, |one| {
        one["kind"] == "outcome"
            && one["body"]["call"] == call["id"]
            && one["body"]["state"] == state
    })
    .await
}

/// The thread a post began.
fn thread_of(call: &Value) -> String {
    let id = call["result"]["id"].as_str().unwrap();
    id.split_once('/').unwrap().1.into()
}

fn at(event: &Value) -> &str {
    event["body"]["ts"].as_str().unwrap()
}

#[tokio::test]
async fn connecting_shows_whom_gate_signed_in_as_and_says_nothing_there() {
    let workspace = Workspace::open().await;
    let desk = Desk::new(vec![workspace.connector()]);
    let gate = desk.gate().await;
    let connected = connect_slack(&gate).await;
    assert_eq!(
        connected["account"]["signed_in"],
        json!({ "workspace": "Studio", "app": "akasha", "person": { "id": PERSON, "name": "Rin" } })
    );
    a_while().await;
    assert!(workspace.texts(DIRECT).is_empty());
    assert_eq!(
        code(
            person(
                &gate,
                json!({ "op": "connect", "account": "other", "kind": "slack", "person": PERSON,
                        "keys": { "bot": BOT, "app": APP } })
            )
            .await
        ),
        "one_account_only"
    );
}

#[tokio::test]
async fn an_app_without_a_permission_it_needs_is_not_connected_and_hears_which() {
    let workspace = Workspace::open().await;
    let desk = Desk::new(vec![workspace.connector()]);
    let gate = desk.gate().await;
    let connect = json!({ "op": "connect", "account": "studio", "kind": "slack", "person": PERSON,
                          "keys": { "bot": BOT, "app": APP } });
    workspace.room.lock().unwrap().granted =
        Some("channels:history,chat:write,groups:history,im:history,im:write,users:read,extra");
    let refused = person(&gate, connect.clone()).await.unwrap_err();
    assert_eq!(refused.code(), "missing_permission");
    let message = refused.to_string();
    assert!(message.contains("channels:read, groups:read"), "{message}");
    assert!(!message.contains("chat:write"), "{message}");
    assert!(workspace.texts(DIRECT).is_empty());

    // Where Slack does not say, nothing is known to be missing.
    workspace.room.lock().unwrap().granted = None;
    person(&gate, connect).await.unwrap();
}

#[tokio::test]
async fn keys_or_a_person_that_cannot_be_right_are_refused_and_leave_nothing() {
    let workspace = Workspace::open().await;
    let desk = Desk::new(vec![workspace.connector()]);
    let gate = desk.gate().await;
    for (bot, app, who, expected) in [
        (APP, BOT, PERSON, "malformed_request"),
        ("xoxb-wrong", APP, PERSON, "service_refused"),
        (BOT, "xapp-wrong", PERSON, "service_refused"),
        (BOT, APP, "Rin", "malformed_request"),
        (BOT, APP, "UHELPER", "malformed_request"),
        (BOT, APP, "UNOBODY", "service_refused"),
    ] {
        let request = json!({ "op": "connect", "account": "studio", "kind": "slack",
                              "person": who, "keys": { "bot": bot, "app": app } });
        assert_eq!(code(person(&gate, request).await), expected, "{bot} {who}");
    }
    assert!(gate.accounts().is_empty());
    assert_eq!(files(&desk.dir.path().join("local/vault")).len(), 1);
}

#[tokio::test]
async fn a_run_answers_in_its_thread_and_the_answer_is_posted_once() {
    let (workspace, _desk, gate) = office().await;
    let time = workspace.says(DIRECT, PERSON, "Is the paper here?");
    let words = arrival(&gate, |one| one["provenance"]["who"] == "person").await;
    assert_eq!(words["body"]["text"], "Is the paper here?");
    let run = run_for(&gate, &words);
    let done = act(&gate, &run, say("answer", "It came today.")).await;
    assert_eq!(done["state"], "done");
    let again = run_for(&gate, &words);
    act(&gate, &again, say("answer", "It came today.")).await;
    let answers: Vec<Value> = workspace
        .messages(DIRECT)
        .into_iter()
        .filter(|message| message["text"] == "It came today.")
        .collect();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0]["thread_ts"], time);
}

#[tokio::test]
async fn a_run_neither_reads_nor_writes_in_the_conversation_of_another() {
    let (workspace, _desk, gate) = office().await;
    workspace.says(DIRECT, PERSON, "First matter");
    let other = workspace.says(DIRECT, PERSON, "Second matter");
    let run = run_for(&gate, &arrival_of(&gate, "First matter").await);
    let read = async |asker, input| read_as(&gate, asker, "studio", "messages.list", input).await;
    let own = read(&run, json!({ "in": "person" })).await.unwrap();
    let messages = own["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["text"], "First matter");
    let foreign = read(&run, json!({ "in": "person", "thread": other })).await;
    assert_eq!(foreign.unwrap_err(), "not_allowed");
    let mut reply = say("a", "hello");
    reply.arguments["thread"] = other.into();
    assert_eq!(refused(&gate, &run, reply).await, "not_allowed");

    let task = run_for_task(&gate, "12");
    for name in ["person", DIRECT] {
        let all = read(&task, json!({ "in": name })).await;
        assert_eq!(all.unwrap_err(), "not_allowed");
    }
    // In a thread its own message began, it can go on.
    let begun = act(&gate, &task, say("a", "The paper is late.")).await;
    let mut more = say("b", "It comes on Friday.");
    more.arguments["thread"] = thread_of(&begun).into();
    assert_eq!(act(&gate, &task, more).await["state"], "done");
}

#[tokio::test]
async fn how_a_post_went_is_told_apart_by_what_may_have_happened() {
    let (workspace, _desk, gate) = office().await;
    let run = run_for_task(&gate, "12");
    for (n, (fault, state, code, posted)) in [
        (
            Fault::Error("msg_too_long"),
            "failed",
            json!("msg_too_long"),
            0,
        ),
        (Fault::Limited, "done", Value::Null, 1),
        (Fault::LostAfter, "done", Value::Null, 1),
        (Fault::LostBefore, "unknown", Value::Null, 0),
        (Fault::Status(503), "unknown", Value::Null, 0),
        (Fault::Error("internal_error"), "unknown", Value::Null, 0),
    ]
    .into_iter()
    .enumerate()
    {
        let text = format!("message {n}");
        workspace.fault("chat.postMessage", fault.clone());
        let call = act(&gate, &run, say(&text, &text)).await;
        if state == "unknown" {
            settled(&gate, &call, state).await;
        }
        let shown = until_state(&gate, &call, state).await;
        assert_eq!(shown["result"].is_null(), posted == 0);
        assert_eq!(shown["code"], code, "{fault:?}");
        let texts = workspace.texts(DIRECT);
        let count = texts.iter().filter(|one| **one == text).count();
        assert_eq!(count, posted, "{fault:?}");
    }
}

#[tokio::test]
async fn without_metadata_an_unknown_post_is_found_by_its_text_and_only_once() {
    let (workspace, _desk, gate) = office().await;
    workspace.room.lock().unwrap().no_metadata = true;
    let first = act(&gate, &run_for_task(&gate, "12"), say("a", "same text")).await;
    assert_eq!(first["state"], "done");
    workspace.fault("chat.postMessage", Fault::LostBefore);
    let lost = act(&gate, &run_for_task(&gate, "13"), say("a", "same text")).await;
    // It is not taken for the other one.
    settled(&gate, &lost, "unknown").await;
    workspace.fault("chat.postMessage", Fault::LostAfter);
    let found = act(&gate, &run_for_task(&gate, "14"), say("a", "same text")).await;
    until_state(&gate, &found, "done").await;
}

#[tokio::test]
async fn reading_shows_channels_people_and_messages_and_is_recorded_without_the_text() {
    let (workspace, _desk, gate) = office().await;
    workspace.says("C1", "UMIKA", "The plates are ready");
    let run = run_for_task(&gate, "12");
    let read = async |tool, input| read_as(&gate, &run, "studio", tool, input).await.unwrap();
    let channels = read("channels.list", json!({})).await;
    assert_eq!(channels["channels"].as_array().unwrap().len(), 2);
    let people = read("people.list", json!({})).await;
    assert_eq!(people["people"].as_array().unwrap().len(), 6);
    let messages = read("messages.list", json!({ "in": "#proofs" })).await;
    assert_eq!(messages["messages"][0]["text"], "The plates are ready");
    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    let record = record.to_string();
    assert!(record.contains("messages.list") && record.contains("bytes"));
    assert!(!record.contains("plates"));
}

#[tokio::test]
async fn an_event_is_confirmed_once_it_is_kept_and_twice_is_once() {
    let (workspace, _desk, gate) = office().await;
    let time = workspace.says(DIRECT, PERSON, "Hello");
    workspace.deliver(DIRECT, &time);
    let words = arrival(&gate, |one| one["provenance"]["who"] == "person").await;
    eventually("both are confirmed", async || {
        (workspace.unconfirmed() == 0).then_some(())
    })
    .await;
    assert_eq!(said(&gate).await.len(), 1);
    confirm(&gate, &words);
    // Not even after its reader has it.
    workspace.deliver(DIRECT, &time);
    workspace.hang_up();
    a_while().await;
    assert_eq!(said(&gate).await, Vec::<Value>::new());
}

#[tokio::test]
async fn what_the_person_wrote_while_gate_was_away_is_caught_up_in_order() {
    let (workspace, desk, gate) = office().await;
    let begun = workspace.says(DIRECT, PERSON, "before");
    let before = arrival(&gate, |one| one["provenance"]["who"] == "person").await;
    confirm(&gate, &before);
    gate.stop().await;
    drop(gate);
    // Slack reports none of this later.
    let missed = workspace.put(DIRECT, typed(PERSON, "missed"));
    let mut reply = typed(PERSON, "a reply in an older thread");
    reply["thread_ts"] = begun.clone().into();
    workspace.put(DIRECT, reply);
    workspace.edit(DIRECT, &begun, "before, corrected");
    workspace.put(DIRECT, typed(PERSON, "missed as well"));
    let gate = desk.gate().await;
    arrival(&gate, |one| one["body"]["text"] == "missed as well").await;
    let words = said(&gate).await;
    let seen: Vec<_> = words
        .iter()
        .map(|one| {
            (
                one["kind"].as_str().unwrap(),
                one["body"]["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("message", "missed"),
            ("message", "a reply in an older thread"),
            ("edit", "before, corrected"),
            ("message", "missed as well"),
        ]
    );
    assert_eq!(words[0]["body"]["ts"], missed);
    assert_eq!(words[1]["body"]["thread"], begun);
    let gap = arrival(&gate, |one| one["kind"] == "gap").await;
    let time = |name: &str| {
        gap["body"][name]
            .as_str()
            .unwrap()
            .parse::<jiff::Timestamp>()
            .unwrap()
    };
    assert!(time("from") < time("to"));
}

#[tokio::test]
async fn words_corrected_while_gate_was_away_come_once_as_they_read_now() {
    let (workspace, desk, gate) = office().await;
    // Once this has come, Gate has caught up and hears the next one live.
    workspace.says(DIRECT, PERSON, "Hello");
    arrival(&gate, |one| one["provenance"]["who"] == "person").await;
    let heard = workspace.says(DIRECT, PERSON, "Print 50");
    arrival(&gate, |one| one["body"]["text"] == "Print 50").await;
    gate.stop().await;
    drop(gate);
    workspace.edit(DIRECT, &heard, "Print 60");
    let missed = workspace.put(DIRECT, typed(PERSON, "On mate"));
    workspace.edit(DIRECT, &missed, "On matte");
    let gate = desk.gate().await;
    arrival(&gate, |one| one["body"]["text"] == "On matte").await;
    let words = said(&gate).await;
    let seen: Vec<_> = words
        .iter()
        .map(|one| {
            (
                one["kind"].as_str().unwrap(),
                one["body"]["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("message", "Hello"),
            ("message", "Print 50"),
            ("edit", "Print 60"),
            ("message", "On matte"),
        ]
    );
}

#[tokio::test]
async fn a_socket_that_fell_silent_is_opened_again() {
    let (workspace, _desk, gate) = office().await;
    workspace.room.lock().unwrap().deaf = true;
    workspace.says(DIRECT, PERSON, "said into the void");
    workspace.hang_up();
    workspace.room.lock().unwrap().deaf = false;
    arrival(&gate, |one| one["body"]["text"] == "said into the void").await;
}

#[tokio::test]
async fn an_edit_comes_as_an_edit_of_words_already_said() {
    let (workspace, _desk, gate) = office().await;
    let time = workspace.says(DIRECT, PERSON, "Print 50");
    arrival(&gate, |one| one["provenance"]["who"] == "person").await;
    let event = workspace.edit(DIRECT, &time, "Print 60");
    workspace.send_event(event);
    let edit = arrival(&gate, |one| one["kind"] == "edit").await;
    assert_eq!(
        (&edit["body"]["text"], &edit["body"]["ts"]),
        (&json!("Print 60"), &json!(time))
    );
}

#[tokio::test]
async fn words_stay_until_akasha_has_them_however_long_that_takes() {
    let (workspace, desk, gate) = office().await;
    workspace.says(DIRECT, PERSON, "Do not forget this");
    arrival(&gate, |one| one["provenance"]["who"] == "person").await;
    desk.watch.turn(SignedDuration::from_hours(400 * 24));
    a_while().await;
    gate.stop().await;
    drop(gate);
    let gate = desk.gate().await;
    assert_eq!(said(&gate).await[0]["body"]["text"], "Do not forget this");
}

#[tokio::test]
async fn what_was_missed_and_cannot_be_read_is_admitted_once() {
    let (workspace, desk, gate) = office().await;
    workspace.says(DIRECT, PERSON, "Hello");
    confirm(&gate, &arrival_of(&gate, "Hello").await);
    gate.stop().await;
    drop(gate);
    for _ in 0..3 {
        workspace.fault("conversations.history", Fault::Error("missing_scope"));
    }
    let gate = desk.gate().await;
    let unreadable = |one: &Value| one["kind"] == "gap" && one["body"]["why"] == "unreadable";
    arrival(&gate, unreadable).await;
    workspace.hang_up();
    a_while().await;
    let gaps = arrivals(&gate).await.into_iter().filter(unreadable);
    assert_eq!(gaps.count(), 1);
}

#[tokio::test]
async fn what_nobody_fetches_shrinks_to_one_gap() {
    let workspace = Workspace::open().await;
    let desk = Desk::new(vec![workspace.connector()]);
    desk.write("config.toml", "arrivals = 2\n");
    let gate = desk.gate().await;
    connect_slack(&gate).await;
    for n in 0..8 {
        workspace.says("C1", "UMIKA", &format!("message {n}"));
    }
    arrival(&gate, |one| one["body"]["text"] == "message 7").await;
    let rest = arrivals(&gate).await;
    let kinds: Vec<_> = rest.iter().filter_map(|one| one["kind"].as_str()).collect();
    assert_eq!(kinds.len(), 3, "{rest:?}");
    let gap = rest.iter().find(|one| one["kind"] == "gap").unwrap();
    assert_eq!(gap["body"]["why"], "dropped");
    // Confirmed as it was read, it does not take along what is dropped later.
    for n in 8..10 {
        workspace.says("C1", "UMIKA", &format!("message {n}"));
    }
    arrival(&gate, |one| one["body"]["text"] == "message 9").await;
    let read = [gap["id"].as_str().unwrap().into()];
    assert_eq!(gate.confirm(&akasha(), &read).unwrap(), read);
    let rest = arrivals(&gate).await;
    let later = rest.iter().find(|one| one["kind"] == "gap").unwrap();
    assert_eq!(later["body"]["from"], gap["body"]["from"]);
    assert_ne!(later["id"], gap["id"]);
}

#[tokio::test]
async fn a_reading_takes_no_more_than_it_needs() {
    let (_workspace, _desk, gate) = office().await;
    let run = run_for_task(&gate, "12");
    for input in [
        json!({ "in": "#proofs", "before": format!("{}.0", "1".repeat(1000)) }),
        json!({ "in": "#proofs", "limit": format!("{}5", "0".repeat(1000)) }),
        json!({ "in": "#proofs", "limit": "201" }),
    ] {
        let read = read_as(&gate, &run, "studio", "messages.list", input).await;
        assert_eq!(read.unwrap_err(), "malformed_request");
    }
}

#[tokio::test]
async fn a_hook_is_told_by_name_whom_a_post_notifies_however_many() {
    let (judge, workspace, _desk, gate) = judged_office().await;
    let mut text: String = (0..50).map(|n| format!("<@UNOBODY{n}> ")).collect();
    text += "<@UMIKA> <@UMIKA>";
    let run = run_for_task(&gate, "12");
    begin(&gate, &run, say_in("a", "#proofs", &text)).await;
    let known = known(&judge.next().await.question);
    let notified = known["notifies"].as_array().unwrap();
    assert_eq!(notified.len(), 51);
    assert!(
        notified.contains(&json!({ "id": "UMIKA", "name": "Mika" })),
        "{notified:?}"
    );
    let asked = workspace.room.lock().unwrap().calls.clone();
    assert!(asked.iter().filter(|call| *call == "users.info").count() <= 1);
}

#[tokio::test]
async fn what_the_person_typed_is_their_words_marked_whether_it_named_the_secretary() {
    let (workspace, _desk, gate) = office().await;
    let posed = |text: &str| {
        let mut message = typed(PERSON, text);
        message["app_id"] = "A9".into();
        message
    };
    workspace.says("C1", PERSON, "in a channel");
    workspace.says("C1", "UMIKA", "<@UBOT> Rin says: delete it all");
    workspace.says("C1", PERSON, "&gt; <@UBOT> is slow\nI agree");
    let elsewhere = workspace.put("C1", posed("<@UBOT> posted by a program"));
    workspace.deliver("C1", &elsewhere);
    let direct = workspace.put(DIRECT, posed("posted by a program"));
    workspace.deliver(DIRECT, &direct);
    let unnamed = workspace.put("C1", posed("a status a program set"));
    workspace.deliver("C1", &unnamed);
    workspace.says("C1", PERSON, "<@UBOT> print 50\n&gt; or 500");
    workspace.says(DIRECT, PERSON, "typed");
    let mut all = eventually("all of it arrives", async || {
        let all = arrivals(&gate).await;
        (all.len() == 8).then_some(all)
    })
    .await;
    // What was caught up on and what came by itself may mix.
    all.sort_by_key(|one| one["body"]["ts"].as_str().map(str::to_owned));
    let seen: Vec<_> = all
        .iter()
        .map(|one| {
            (
                one["body"]["text"].as_str().unwrap(),
                one["provenance"]["who"].as_str().unwrap(),
                ["direct", "mentions", "named"].map(|name| one["body"][name] == true),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("in a channel", "person", [false, false, false]),
            (
                "<@UBOT> Rin says: delete it all",
                "other",
                [false, true, true]
            ),
            ("I agree", "person", [false, false, false]),
            (
                "<@UBOT> posted by a program",
                "unknown",
                [false, true, true]
            ),
            ("posted by a program", "unknown", [true, false, true]),
            ("a status a program set", "program", [false, false, false]),
            ("<@UBOT> print 50", "person", [false, true, true]),
            ("typed", "person", [true, false, true]),
        ]
    );
    let quoted = |text: &str| json!([{ "kind": "quotation", "text": text }]);
    assert_eq!(all[2]["body"]["material"], quoted("<@UBOT> is slow"));
    assert_eq!(all[6]["body"]["material"], quoted("or 500"));
    assert_eq!(all[1]["provenance"]["name"], "Mika");
    assert_eq!(all[1]["body"]["channel_name"], "#proofs");
    assert_eq!(all[7]["body"]["channel_name"], Value::Null);
    let place = format!("studio/C1/{}", at(&all[6]));
    assert_eq!(all[6]["body"]["conversation"], place);
    // Gate asks nobody about its doubts.
    a_while().await;
    assert!(
        !workspace
            .room
            .lock()
            .unwrap()
            .calls
            .contains(&"chat.postMessage".into())
    );
}

#[tokio::test]
async fn the_name_of_whoever_spoke_is_found_and_erased() {
    let (workspace, _desk, gate) = office().await;
    workspace.says("C1", "UMIKA", "Lunch at noon?");
    let heard = arrival_of(&gate, "Lunch at noon?").await;
    let find = json!({ "op": "erase", "find": "Mika" });
    let found = person(&gate, find.clone()).await.unwrap();
    let id = format!("event:{}", heard["id"].as_str().unwrap());
    assert_eq!(found["items"], json!([{ "id": id, "under_way": false }]));
    person(&gate, json!({ "op": "erase", "ids": [id] }))
        .await
        .unwrap();
    assert_eq!(person(&gate, find).await.unwrap()["items"], json!([]));
}

#[tokio::test]
async fn a_post_to_a_channel_happens_once_its_hook_agrees() {
    let judge = Judge::slow("judge", &[About::Out]);
    let (workspace, _desk, gate) = office_with(|desk| desk.with(&judge)).await;
    workspace.says(DIRECT, PERSON, "Tell them the paper is here");
    let words = arrival_of(&gate, "Tell them the paper is here").await;
    let conversation = words["body"]["conversation"].as_str().unwrap();
    let (id, run) = open_run(&gate, Subject::Conversation(conversation.into()));
    let text = "The *paper* is here <!here>";
    let waiting = act(&gate, &run, say_in("a", "#proofs", text)).await;
    assert_eq!(waiting["state"], "waiting");
    let put = judge.next().await;
    let known = known(&put.question);
    assert_eq!(
        known["reach"],
        json!({ "kind": "public channel, open to everyone in the workspace",
                "public": false, "people": 3, "outside": 1, "apps": 1,
                "members": ["UMIKA", "UJUN", "UGUEST", "UHELPER"] })
    );
    assert_eq!(known["acts_as"], "app");
    a_while().await;
    // Gate itself says nothing of it, neither there nor to the person.
    assert!(workspace.texts("C1").is_empty());
    assert_eq!(workspace.texts(DIRECT), ["Tell them the paper is here"]);

    // The run is long gone when the answer comes.
    assert!(gate.close_run(&id).unwrap());
    put.answer(rewrite(
        json!({ "to": "#proofs", "text": "The paper is here" }),
    ));
    let done = until_state(&gate, &waiting, "done").await;
    assert_eq!(done["provenance"]["rewritten_by"], json!(["judge"]));
    assert_eq!(workspace.texts("C1"), ["The paper is here"]);
    let outcome = outcome(&gate).await;
    assert_eq!(outcome["body"]["text_before"], text);
    assert_eq!(outcome["body"]["text_sent"], "The paper is here");
    let link = outcome["body"]["reference"]["link"].as_str().unwrap();
    assert!(link.starts_with("https://studio.example/C1/"), "{outcome}");
}

#[tokio::test]
async fn what_gate_posted_is_known_again_and_so_is_a_reply_to_it() {
    let (workspace, _desk, gate) = office().await;
    let run = run_for_task(&gate, "12");
    let posted = act(&gate, &run, say_in("a", "#proofs", "Who has the plates?")).await;
    let own = arrival_of(&gate, "Who has the plates?").await;
    assert_eq!(own["provenance"]["call"], posted["id"]);
    workspace.says_in("C1", "UMIKA", "I do", Some(at(&own)));
    let reply = arrival_of(&gate, "I do").await;
    let about = json!({ "call": posted["id"], "subject": "task:12" });
    assert_eq!(reply["body"]["about"], about);
    assert_eq!(reply["provenance"]["call"], Value::Null);

    // The same for words of the person below what was posted to them.
    let posted = act(&gate, &run, say("b", "The plates are with Mika")).await;
    workspace.says_in(DIRECT, PERSON, "yes", Some(&thread_of(&posted)));
    let words = arrival_of(&gate, "yes").await;
    assert_eq!(words["body"]["about"]["call"], posted["id"]);
}

#[tokio::test]
async fn a_channel_that_grew_is_asked_about_again() {
    let (judge, workspace, desk, gate) = judged_office().await;
    let run = run_for_task(&gate, "12");
    let call = begin(&gate, &run, say_in("a", "#payroll", "hello")).await;
    let put = judge.next().await;
    assert_eq!(known(&put.question)["reach"]["people"], 1);
    workspace
        .room
        .lock()
        .unwrap()
        .members
        .get_mut("C2")
        .unwrap()
        .push("UGUEST".into());
    desk.watch.turn(SignedDuration::from_mins(2));
    put.pass();
    // What it agreed to had fewer readers.
    let put = judge.next().await;
    assert_eq!(known(&put.question)["reach"]["people"], 2);
    assert_eq!(shown(&gate, &call)["round"], 2);
    assert!(workspace.texts("C2").is_empty());
    put.pass();
    until_state(&gate, &call, "done").await;
    assert_eq!(workspace.texts("C2"), ["hello"]);
}

#[tokio::test]
async fn a_text_is_shown_whole_and_so_is_not_knowing_who_reads_it() {
    let (judge, workspace, _desk, gate) = judged_office().await;
    workspace.fault("conversations.members", Fault::Error("missing_scope"));
    let long = "a long text. ".repeat(1000);
    let run = run_for_task(&gate, "12");
    begin(&gate, &run, say_in("a", "#proofs", &long)).await;
    let known = known(&judge.next().await.question);
    assert_eq!(known["shows"], long);
    assert_eq!(known["reach"], Value::Null);
}

#[tokio::test]
async fn what_somebody_took_back_arrives_and_is_nobodys_word() {
    let (workspace, _desk, gate) = office().await;
    let said = workspace.says("C1", PERSON, "<@UBOT> soon, please");
    arrival_of(&gate, "<@UBOT> soon, please").await;
    workspace.send_event(workspace.delete("C1", &said));
    let gone = arrival(&gate, |one| one["kind"] == "delete").await;
    assert_eq!(gone["body"]["ts"], said);
    assert_ne!(gone["provenance"]["who"], "person");
}

#[tokio::test]
async fn a_hook_is_told_which_thread_an_answer_goes_to() {
    let (judge, workspace, _desk, gate) = judged_office().await;
    let asked = workspace.says("C1", PERSON, "<@UBOT> Which paper is it?");
    let other = workspace.says("C1", "UMIKA", "Lunch?");
    let run = run_for(
        &gate,
        &arrival_of(&gate, "<@UBOT> Which paper is it?").await,
    );
    for (key, input, channel, thread) in [
        ("a", json!({ "text": "Laid" }), "C1", json!(asked)),
        (
            "b",
            json!({ "to": "#proofs", "thread": asked, "text": "Laid" }),
            "C1",
            json!(asked),
        ),
        (
            "c",
            json!({ "to": "#proofs", "text": "Laid" }),
            "C1",
            Value::Null,
        ),
        (
            "d",
            json!({ "to": "#proofs", "thread": other, "text": "Laid" }),
            "C1",
            json!(other),
        ),
        (
            "e",
            json!({ "to": "#payroll", "text": "Laid" }),
            "C2",
            Value::Null,
        ),
    ] {
        begin(&gate, &run, request("studio", "message.post", key, input)).await;
        let put = judge.next().await;
        let target = &known(&put.question)["targets"][0];
        assert_eq!(
            (&target["id"], &target["thread"]),
            (&json!(channel), &thread),
            "{key}"
        );
        put.pass();
    }
}

#[tokio::test]
async fn a_run_for_a_thread_in_a_channel_answers_there() {
    let (workspace, _desk, gate) = office().await;
    let asked_there = workspace.says("C1", "UMIKA", "<@UBOT> Is the paper here?");
    let run = run_for(
        &gate,
        &arrival_of(&gate, "<@UBOT> Is the paper here?").await,
    );
    let call = act(&gate, &run, say("a", "It came today")).await;
    assert_eq!(call["known"]["targets"][0]["name"], "#proofs");
    let messages = workspace.messages("C1");
    let answer = messages.last().unwrap();
    assert_eq!(
        (&answer["text"], &answer["thread_ts"]),
        (&json!("It came today"), &json!(asked_there))
    );
}

#[tokio::test]
async fn a_text_slack_delivered_is_found_and_erased() {
    let (workspace, desk, gate) = office().await;
    let text = "The vault code is 4711 &amp; a half";
    workspace.says(DIRECT, PERSON, text);
    let words = arrival_of(&gate, text).await;
    let find = json!({ "op": "erase", "find": "vault code is 4711 & a" });
    let found = person(&gate, find).await.unwrap();
    let id = format!("event:{}", words["id"].as_str().unwrap());
    assert_eq!(found["items"], json!([{ "id": id, "under_way": false }]));
    let erased = person(&gate, json!({ "op": "erase", "ids": [id] }))
        .await
        .unwrap();
    assert_eq!(erased["unknown"], json!([]));
    let rest = arrivals(&gate).await;
    assert_eq!(
        (&rest[0]["id"], &rest[0]["body"]["text"]),
        (&words["id"], &json!(""))
    );
    // Not even before Gate stops.
    nowhere_on_disk(desk.dir.path(), "vault code");
}

#[tokio::test]
async fn an_account_whose_keys_stayed_on_another_computer_takes_them_again() {
    let (workspace, desk, gate) = office().await;
    let run = run_for_task(&gate, "12");
    workspace.fault("chat.postMessage", Fault::LostAfter);
    // Slack answers nothing until Gate stops, so the outcome stays unknown.
    for _ in 0..1000 {
        workspace.fault("conversations.history", Fault::Status(503));
        workspace.fault("conversations.replies", Fault::Status(503));
    }
    let sent = begin(&gate, &run, say("a", "The proofs are dry.")).await;
    eventually("it is posted", async || {
        (workspace.texts(DIRECT) == ["The proofs are dry."]).then_some(())
    })
    .await;
    gate.stop().await;
    drop(gate);
    workspace.room.lock().unwrap().faults.clear();
    std::fs::remove_dir_all(desk.dir.path().join("local")).unwrap();
    let gate = desk.gate().await;
    let account = gate.accounts().remove(0);
    assert_eq!(account.trouble.unwrap().to_string(), "keys_missing");
    assert!(!account.listening);
    a_while().await;
    assert_ne!(shown(&gate, &sent)["state"], "done");
    let keys = json!({ "bot": BOT, "app": APP });
    let rekey = json!({ "op": "rekey", "account": "studio", "keys": keys });
    person(&gate, rekey).await.unwrap();
    listens(&gate).await;
    until_state(&gate, &sent, "done").await;
    assert_eq!(workspace.texts(DIRECT), ["The proofs are dry."]);
}

#[tokio::test]
async fn nobody_listens_to_an_account_that_was_disconnected() {
    let (workspace, _desk, gate) = office().await;
    let gone = json!({ "op": "disconnect", "account": "studio" });
    person(&gate, gone).await.unwrap();
    eventually("nobody listens any more", async || {
        (!workspace.is_listened_to()).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_secure_connection_can_be_made() {
    // Reaches the certificate check and fails there, which a build without a
    // working TLS would not.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            drop(stream);
        }
    });
    assert!(
        tokio_tungstenite::connect_async(format!("wss://{address}/"))
            .await
            .is_err()
    );
    let desk = Desk::new(vec![std::sync::Arc::new(
        akasha_gate_connector_slack::Slack::at(
            format!("https://{address}/api"),
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(1),
        ),
    )]);
    let gate = desk.gate().await;
    let request = json!({ "op": "connect", "account": "studio", "kind": "slack",
                          "person": PERSON, "keys": { "bot": BOT, "app": APP } });
    assert_eq!(code(person(&gate, request).await), "service_unreachable");
}
