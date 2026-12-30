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

fn tool(tool: &str, key: &str, input: Value) -> akasha_gate_core::Request {
    request("studio", tool, key, input)
}

fn metadata(message: &Value) -> &Value {
    &message["metadata"]["event_payload"]["mark"]
}

/// What is shown as under way in a thread, or nothing.
fn status(workspace: &Workspace, channel: &str, thread: &str) -> Value {
    let room = workspace.room.lock().unwrap();
    let place = (channel.to_owned(), thread.to_owned());
    room.statuses.get(&place).cloned().unwrap_or_default()
}

fn calls_of(workspace: &Workspace, method: &str) -> usize {
    let room = workspace.room.lock().unwrap();
    room.calls.iter().filter(|call| *call == method).count()
}

#[tokio::test]
async fn an_own_message_is_worded_anew_and_taken_away_by_its_time_or_its_reference() {
    let (workspace, _desk, gate) = office().await;
    let posted = act(&gate, &gate.akasha(), say_in("a", "#proofs", "Friday")).await;
    let (time, reference) = (thread_of(&posted), &posted["result"]["id"]);
    let mark = metadata(&workspace.messages("C1")[0]).clone();
    let input = json!({ "in": "#proofs", "message": time, "text": "Monday" });
    let done = act(&gate, &gate.akasha(), tool("message.update", "b", input)).await;
    assert_eq!(
        (&done["state"], &done["result"]["link"]),
        (&json!("done"), &posted["result"]["link"])
    );
    let updated = &done["result"]["id"];
    assert_eq!(workspace.texts("C1"), ["Monday"]);
    // By it a post whose answer was lost is still found.
    assert!(mark.is_string());
    assert_eq!(metadata(&workspace.messages("C1")[0]), &mark);

    for (key, message) in [("again", updated), ("once more", reference)] {
        let input = json!({ "in": "C1", "message": message, "text": key });
        let done = act(&gate, &gate.akasha(), tool("message.update", key, input)).await;
        assert_eq!(done["state"], "done", "{key}");
    }
    let input = json!({ "in": "C1", "message": reference });
    let done = act(&gate, &gate.akasha(), tool("message.remove", "c", input)).await;
    assert_eq!(done["state"], "done");
    assert!(workspace.texts("C1").is_empty());
    for (key, input, code) in [
        (
            "d",
            json!({ "in": "C1", "message": time }),
            "unknown_target",
        ),
        (
            "e",
            json!({ "in": "#payroll", "message": reference }),
            "malformed_request",
        ),
        (
            "f",
            json!({ "in": "C1", "message": "last" }),
            "malformed_request",
        ),
    ] {
        let request = tool("message.remove", key, input);
        assert_eq!(refused(&gate, &gate.akasha(), request).await, code, "{key}");
    }
}

#[tokio::test]
async fn a_message_of_somebody_else_is_refused_before_a_hook_is_asked() {
    let (judge, workspace, _desk, gate) = judged_office().await;
    let theirs = workspace.says("C1", "UMIKA", "Lunch?");
    let mut message = typed("UHELPER", "Backup done");
    message["bot_id"] = "B2".into();
    let programs = workspace.put("C1", message);
    let joined = workspace.put(
        "C1",
        json!({ "user": "UBOT", "subtype": "channel_join", "text": "joined" }),
    );
    let persons = workspace.says(DIRECT, PERSON, "Hello");
    for (place, time) in [
        ("C1", theirs),
        ("C1", programs),
        ("C1", joined),
        ("person", persons),
    ] {
        let mut input = json!({ "in": place, "message": time });
        let remove = tool("message.remove", "a", input.clone());
        assert_eq!(refused(&gate, &gate.akasha(), remove).await, "not_allowed");
        input["text"] = "Mine now".into();
        let update = tool("message.update", "b", input);
        assert_eq!(refused(&gate, &gate.akasha(), update).await, "not_allowed");
    }
    assert!(judge.asked().is_empty());
}

#[tokio::test]
async fn a_text_too_long_to_replace_another_is_refused_before_a_hook_is_asked() {
    let (_workspace, _desk, gate) = office().await;
    let posted = act(&gate, &gate.akasha(), say("a", "short")).await;
    let mut input = json!({ "message": thread_of(&posted), "text": "é".repeat(4001) });
    let long = tool("message.update", "b", input.clone());
    assert_eq!(
        refused(&gate, &gate.akasha(), long).await,
        "malformed_request"
    );
    input["text"] = "é".repeat(4000).into();
    let done = act(&gate, &gate.akasha(), tool("message.update", "c", input)).await;
    assert_eq!(done["state"], "done");
}

#[tokio::test]
async fn an_old_reply_far_up_in_a_long_thread_is_found_and_changed() {
    let (workspace, _desk, gate) = office().await;
    let begun = workspace.says("C1", "UMIKA", "Which paper?");
    let mut reply = say_in("a", "C1", "Laid");
    reply.arguments["thread"] = begun.clone().into();
    let posted = act(&gate, &gate.akasha(), reply).await;
    for n in 0..450 {
        let mut message = typed("UMIKA", &format!("later {n}"));
        message["thread_ts"] = begun.clone().into();
        workspace.put("C1", message);
    }
    let input = json!({ "in": "C1", "message": thread_of(&posted), "text": "Wove" });
    let done = act(&gate, &gate.akasha(), tool("message.update", "b", input)).await;
    assert_eq!(done["state"], "done");
    assert_eq!(done["known"]["targets"][0]["thread"], begun);
    assert_eq!(workspace.texts("C1")[1], "Wove");
}

#[tokio::test]
async fn a_run_changes_with_the_person_only_what_stands_in_the_threads_of_its_work() {
    let (workspace, _desk, gate) = office().await;
    let first = workspace.says(DIRECT, PERSON, "First matter");
    let second = workspace.says(DIRECT, PERSON, "Second matter");
    let one = run_for(&gate, &arrival_of(&gate, "First matter").await);
    let other = run_for(&gate, &arrival_of(&gate, "Second matter").await);
    let mine = act(&gate, &one, say("a", "about the first")).await;
    let theirs = act(&gate, &other, say("a", "about the second")).await;
    let foreign = json!({ "message": thread_of(&theirs) });
    let remove = tool("message.remove", "b", foreign);
    assert_eq!(refused(&gate, &one, remove).await, "not_allowed");
    let foreign = json!({ "thread": second, "text": "is reading" });
    let show = tool("status.show", "c", foreign);
    assert_eq!(refused(&gate, &one, show).await, "not_allowed");
    // Nobody can say which thread it stands in.
    let claimed = json!({ "message": thread_of(&theirs), "thread": first });
    let remove = tool("message.remove", "d", claimed);
    assert_eq!(refused(&gate, &one, remove).await, "malformed_request");

    let input = json!({ "message": thread_of(&mine), "text": "about the first, anew" });
    let done = act(&gate, &one, tool("message.update", "e", input)).await;
    assert_eq!(done["state"], "done");
    let task = run_for_task(&gate, "12");
    let begun = act(&gate, &task, say("a", "The paper is late.")).await;
    let input = json!({ "message": begun["result"]["id"] });
    let done = act(&gate, &task, tool("message.remove", "b", input)).await;
    assert_eq!(done["state"], "done");
    let texts = workspace.texts(DIRECT);
    assert_eq!(texts[2..], ["about the first, anew", "about the second"]);
}

#[tokio::test]
async fn a_hook_is_told_what_a_change_to_a_message_or_a_status_means() {
    let (judge, workspace, _desk, gate) = judged_office().await;
    let begun = workspace.says("C1", "UMIKA", "Which paper?");
    let mut posted = Vec::new();
    for (key, place) in [("a", "C1"), ("b", "person")] {
        let call = begin(&gate, &gate.akasha(), say_in(key, place, "Laid")).await;
        judge.next().await.pass();
        posted.push(thread_of(&until_state(&gate, &call, "done").await));
    }
    let text = "Wove <@UMIKA>";
    let mut seen = Vec::new();
    for (n, (name, input)) in [
        (
            "message.update",
            json!({ "in": "C1", "message": posted[0], "text": text }),
        ),
        (
            "message.remove",
            json!({ "in": "C1", "message": posted[0] }),
        ),
        (
            "status.show",
            json!({ "in": "C1", "thread": begun, "text": "looks <it> up" }),
        ),
        ("status.show", json!({ "in": "C1", "thread": begun })),
        (
            "message.update",
            json!({ "message": posted[1], "text": text }),
        ),
        ("message.remove", json!({ "message": posted[1] })),
        (
            "status.show",
            json!({ "thread": posted[1], "text": "looks it up" }),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        begin(&gate, &gate.akasha(), tool(name, &format!("c{n}"), input)).await;
        let put = judge.next().await;
        let known = known(&put.question);
        assert_eq!(known["reads_only"], false);
        seen.push(json!([
            name,
            known["reaches_others"],
            known["undo"],
            known["reach"]["people"],
            known["notifies"].as_array().unwrap().len(),
            known["shows"],
            known["text_at"]
        ]));
    }
    assert_eq!(
        seen,
        [
            json!(["message.update", true, false, 3, 1, text, "/text"]),
            json!(["message.remove", true, false, 3, 0, "Laid", null]),
            json!(["status.show", true, true, 3, 0, "looks it up", "/text"]),
            json!(["status.show", true, true, 3, 0, "", null]),
            json!(["message.update", false, true, null, 0, text, "/text"]),
            json!(["message.remove", false, false, null, 0, "Laid", null]),
            json!(["status.show", false, true, null, 0, "looks it up", "/text"]),
        ]
    );
}

#[tokio::test]
async fn how_a_change_went_is_told_apart_by_how_the_message_stands() {
    let (workspace, _desk, gate) = office().await;
    let mut n = 0;
    for (method, fault, state, code) in [
        ("chat.update", Fault::LostAfter, "done", Value::Null),
        ("chat.update", Fault::LostBefore, "unknown", Value::Null),
        (
            "chat.update",
            Fault::Error("edit_window_closed"),
            "failed",
            json!("edit_window_closed"),
        ),
        ("chat.delete", Fault::LostAfter, "done", Value::Null),
        ("chat.delete", Fault::LostBefore, "unknown", Value::Null),
        (
            "chat.delete",
            Fault::Error("cant_delete_message"),
            "failed",
            json!("cant_delete_message"),
        ),
    ] {
        n += 1;
        let posted = act(&gate, &gate.akasha(), say(&format!("a{n}"), "Friday")).await;
        workspace.fault(method, fault.clone());
        let mut input = json!({ "message": thread_of(&posted) });
        let name = match method {
            "chat.update" => {
                input["text"] = "ink & paper".into();
                "message.update"
            }
            _ => "message.remove",
        };
        let call = act(&gate, &gate.akasha(), tool(name, &format!("b{n}"), input)).await;
        if state == "unknown" {
            settled(&gate, &call, "unknown").await;
        }
        let shown = until_state(&gate, &call, state).await;
        assert_eq!(shown["code"], code, "{method} {fault:?}");
        assert_eq!(calls_of(&workspace, method), (n - 1) % 3 + 1);
    }
}

#[tokio::test]
async fn a_removal_is_not_taken_for_done_because_nobody_could_look() {
    let (workspace, _desk, gate) = office().await;
    let posted = act(&gate, &gate.akasha(), say_in("a", "C1", "Friday")).await;
    // It is planned by the first look, so only the one after it fails.
    let room = workspace.room.clone();
    workspace.room.lock().unwrap().hook = Some(Arc::new(move |method, after| {
        if (method, after) == ("chat.delete", false) {
            let mut room = room.lock().unwrap();
            let faults = room.faults.entry("conversations.replies".into());
            faults.or_default().push_back(Fault::Error("missing_scope"));
        }
    }));
    workspace.fault("chat.delete", Fault::LostBefore);
    let input = json!({ "in": "C1", "message": thread_of(&posted) });
    let call = act(&gate, &gate.akasha(), tool("message.remove", "b", input)).await;
    settled(&gate, &call, "unknown").await;
    a_while().await;
    assert_eq!(shown(&gate, &call)["state"], "unknown");
}

#[tokio::test]
async fn a_message_removed_above_its_replies_counts_as_gone() {
    let (workspace, _desk, gate) = office().await;
    let posted = act(&gate, &gate.akasha(), say_in("a", "C1", "Who has it?")).await;
    let time = thread_of(&posted);
    workspace.says_in("C1", "UMIKA", "I do", Some(&time));
    workspace.fault("chat.delete", Fault::LostAfter);
    let input = json!({ "in": "C1", "message": time });
    let call = act(&gate, &gate.akasha(), tool("message.remove", "b", input)).await;
    until_state(&gate, &call, "done").await;
    assert_eq!(calls_of(&workspace, "chat.delete"), 1);
}

#[tokio::test]
async fn a_change_cut_off_by_a_stop_is_looked_for_and_not_made_again() {
    for (name, method, state) in [
        ("message.update", "chat.update", "done"),
        ("message.remove", "chat.delete", "done"),
        ("status.show", "assistant.threads.setStatus", "unknown"),
    ] {
        let (workspace, desk, gate) = office().await;
        let posted = act(&gate, &gate.akasha(), say("a", "Friday")).await;
        let time = thread_of(&posted);
        let input = match name {
            "message.update" => json!({ "message": time, "text": "Monday" }),
            "message.remove" => json!({ "message": time }),
            _ => json!({ "thread": time, "text": "looks it up" }),
        };
        workspace.fault(method, Fault::LostAfter);
        let room = workspace.room.clone();
        workspace.room.lock().unwrap().hook = Some(Arc::new(move |called, after| {
            // Slack answers no look until Gate stopped.
            if (called, after) == (method, false) {
                let mut room = room.lock().unwrap();
                let faults = room.faults.entry("conversations.replies".into());
                faults.or_default().extend(vec![Fault::Status(503); 1000]);
            }
        }));
        let call = begin(&gate, &gate.akasha(), tool(name, "b", input)).await;
        eventually("it is sent", async || {
            (calls_of(&workspace, method) == 1).then_some(())
        })
        .await;
        gate.stop().await;
        drop(gate);
        {
            let mut room = workspace.room.lock().unwrap();
            room.faults.clear();
            room.hook = None;
        }
        let gate = desk.gate().await;
        until_state(&gate, &call, state).await;
        a_while().await;
        assert_eq!(calls_of(&workspace, method), 1, "{method}");
    }
}

#[tokio::test]
async fn a_text_that_goes_back_and_forth_is_changed_every_time() {
    let (workspace, _desk, gate) = office().await;
    let posted = act(&gate, &gate.akasha(), say("a", "zero")).await;
    let ask = async |key: &str, text: &str| {
        let input = json!({ "message": thread_of(&posted), "text": text });
        act(&gate, &gate.akasha(), tool("message.update", key, input)).await
    };
    for (key, text) in [("b", "one"), ("c", "two"), ("d", "one")] {
        assert_eq!(ask(key, text).await["state"], "done");
        assert_eq!(workspace.texts(DIRECT), [text]);
    }
}

#[tokio::test]
async fn a_status_is_shown_as_worded_and_goes_without_a_text_or_with_the_answer() {
    let (workspace, _desk, gate) = office().await;
    let asked = workspace.says(DIRECT, PERSON, "Is the paper here?");
    let there = workspace.says("C1", "UMIKA", "<@UBOT> and the ink?");
    let direct = run_for(&gate, &arrival_of(&gate, "Is the paper here?").await);
    let channel = run_for(&gate, &arrival_of(&gate, "<@UBOT> and the ink?").await);
    for (run, place, thread) in [(&direct, DIRECT, &asked), (&channel, "C1", &there)] {
        let show = |key: &str, input| tool("status.show", key, input);
        let looks = json!({ "text": "looks <it> up" });
        let done = act(&gate, run, show("a", looks.clone())).await;
        assert_eq!(done["state"], "done", "{done}");
        assert_eq!(status(&workspace, place, thread), json!(["looks it up"]));
        act(&gate, run, show("b", json!({}))).await;
        assert_eq!(status(&workspace, place, thread), Value::Null);
        act(&gate, run, show("c", looks)).await;
        assert_eq!(status(&workspace, place, thread), json!(["looks it up"]));
        act(&gate, run, say("d", "Yes")).await;
        assert_eq!(status(&workspace, place, thread), Value::Null);
    }
}

#[tokio::test]
async fn a_status_that_cannot_be_shown_as_it_is_worded_is_refused() {
    let (workspace, _desk, gate) = office().await;
    let begun = workspace.says("C1", "UMIKA", "Which paper?");
    for (key, input, code) in [
        ("a", json!({ "text": "looks" }), "malformed_request"),
        (
            "b",
            json!({ "in": "C1", "thread": begun, "text": "x".repeat(51) }),
            "malformed_request",
        ),
        (
            "c",
            json!({ "in": "C1", "thread": begun, "text": "<>" }),
            "malformed_request",
        ),
        (
            "d",
            json!({ "in": "C1", "thread": "1.2", "text": "looks" }),
            "unknown_target",
        ),
    ] {
        let show = tool("status.show", key, input);
        assert_eq!(refused(&gate, &gate.akasha(), show).await, code, "{key}");
    }
    assert_eq!(calls_of(&workspace, "assistant.threads.setStatus"), 0);
}

#[tokio::test]
async fn a_status_nobody_knows_the_outcome_of_is_shown_again_once_a_hook_lets_it_pass() {
    let (judge, workspace, _desk, gate) = judged_office().await;
    let begun = workspace.says("C1", "UMIKA", "Which paper?");
    let show = |key: &str| {
        let input = json!({ "in": "C1", "thread": begun, "text": "looks it up" });
        tool("status.show", key, input)
    };
    workspace.fault("assistant.threads.setStatus", Fault::LostBefore);
    let lost = begin(&gate, &gate.akasha(), show("a")).await;
    judge.next().await.pass();
    settled(&gate, &lost, "unknown").await;
    assert_eq!(calls_of(&workspace, "assistant.threads.setStatus"), 1);
    let again = begin(&gate, &gate.akasha(), show("b")).await;
    judge.next().await.pass();
    until_state(&gate, &again, "done").await;
    assert_ne!(again["id"], lost["id"]);
    assert_eq!(status(&workspace, "C1", &begun), json!(["looks it up"]));
}

#[tokio::test]
async fn the_same_status_asked_for_twice_is_put_before_a_hook_once() {
    let (judge, workspace, _desk, gate) = judged_office().await;
    let begun = workspace.says("C1", "UMIKA", "Which paper?");
    let input = json!({ "in": "C1", "thread": begun, "text": "looks it up" });
    let first = begin(
        &gate,
        &gate.akasha(),
        tool("status.show", "a", input.clone()),
    )
    .await;
    let second = begin(&gate, &gate.akasha(), tool("status.show", "b", input)).await;
    assert_eq!(first["id"], second["id"]);
    judge.next().await.pass();
    until_state(&gate, &first, "done").await;
    assert_eq!(calls_of(&workspace, "assistant.threads.setStatus"), 1);
}

#[tokio::test]
async fn a_reply_below_a_message_belongs_to_its_post_and_not_to_a_later_change_or_status() {
    let (workspace, _desk, gate) = office().await;
    let run = run_for_task(&gate, "12");
    let posted = act(&gate, &run, say_in("a", "#proofs", "Who has the plates?")).await;
    let time = thread_of(&posted);
    let theirs = workspace.says("C1", "UMIKA", "Lunch?");
    let update = json!({ "in": "C1", "message": time, "text": "Who has all the plates?" });
    act(&gate, &gate.akasha(), tool("message.update", "b", update)).await;
    for (key, thread) in [("c", &time), ("d", &theirs)] {
        let input = json!({ "in": "C1", "thread": thread, "text": "waits" });
        act(&gate, &gate.akasha(), tool("status.show", key, input)).await;
    }
    workspace.says_in("C1", "UMIKA", "I do", Some(&time));
    let reply = arrival_of(&gate, "I do").await;
    let about = json!({ "call": posted["id"], "subject": "task:12" });
    assert_eq!(reply["body"]["about"], about);
    workspace.says_in("C1", "UMIKA", "Noon", Some(&theirs));
    let reply = arrival_of(&gate, "Noon").await;
    assert_eq!(reply["body"]["about"], Value::Null);
}

#[tokio::test]
async fn a_change_that_waits_is_the_same_call_however_the_message_changes_meanwhile() {
    let (judge, workspace, _desk, gate) = judged_office().await;
    let theirs = workspace.says("C1", "UMIKA", "Which paper?");
    let posted = begin(&gate, &gate.akasha(), say_in("a", "C1", "Friday")).await;
    judge.next().await.pass();
    let posted = until_state(&gate, &posted, "done").await;
    let time = thread_of(&posted);
    let to = |key: &str, text: &str| {
        let input = json!({ "in": "C1", "message": time, "text": text });
        tool("message.update", key, input)
    };
    let show = |key: &str, thread: &str| {
        let input = json!({ "in": "C1", "thread": thread, "text": "looks it up" });
        tool("status.show", key, input)
    };
    let update = begin(&gate, &gate.akasha(), to("b", "Monday")).await;
    let _waits = judge.next().await;
    let status = begin(&gate, &gate.akasha(), show("c", &time)).await;
    let _waits_too = judge.next().await;

    let other = begin(&gate, &gate.akasha(), to("d", "Tuesday")).await;
    judge.next().await.pass();
    until_state(&gate, &other, "done").await;
    workspace.fault("assistant.threads.setStatus", Fault::LostBefore);
    let other = begin(&gate, &gate.akasha(), show("e", &theirs)).await;
    judge.next().await.pass();
    settled(&gate, &other, "unknown").await;

    let again = begin(&gate, &gate.akasha(), to("f", "Monday")).await;
    assert_eq!(again["id"], update["id"]);
    let again = begin(&gate, &gate.akasha(), show("g", &time)).await;
    assert_eq!(again["id"], status["id"]);
}

#[tokio::test]
async fn an_update_does_not_hide_the_post_whose_answer_was_lost() {
    let (workspace, desk, gate) = office().await;
    workspace.room.lock().unwrap().no_metadata = true;
    let room = workspace.room.clone();
    workspace.room.lock().unwrap().hook = Some(Arc::new(move |called, after| {
        if (called, after) == ("chat.postMessage", false) {
            let mut room = room.lock().unwrap();
            let faults = room.faults.entry("conversations.history".into());
            faults.or_default().extend(vec![Fault::Status(503); 1000]);
        }
    }));
    workspace.fault("chat.postMessage", Fault::LostAfter);
    let lost = begin(&gate, &gate.akasha(), say_in("a", "C1", "Friday")).await;
    eventually("Slack took it", async || {
        (workspace.texts("C1") == ["Friday"]).then_some(())
    })
    .await;
    let time = &workspace.messages("C1")[0]["ts"];
    let input = json!({ "in": "C1", "message": time, "text": "Friday" });
    let update = act(&gate, &gate.akasha(), tool("message.update", "b", input)).await;
    assert_eq!(update["state"], "done");
    // The next look knows of the update.
    gate.stop().await;
    drop(gate);
    workspace.room.lock().unwrap().faults.clear();
    let gate = desk.gate().await;
    until_state(&gate, &lost, "done").await;
}

#[tokio::test]
async fn an_edit_or_a_deletion_belongs_to_the_call_that_made_it_and_not_to_the_post() {
    let (workspace, _desk, gate) = office().await;
    let posted = act(&gate, &gate.akasha(), say_in("a", "C1", "Friday")).await;
    let time = thread_of(&posted);
    let input = json!({ "in": "C1", "message": time, "text": "Monday" });
    let update = act(&gate, &gate.akasha(), tool("message.update", "b", input)).await;
    workspace.send_event(workspace.edit("C1", &time, "Monday"));
    let edit = arrival(&gate, |one| one["kind"] == "edit").await;
    assert_eq!(edit["provenance"]["call"], update["id"]);
    let gone = workspace.delete("C1", &time);
    workspace.send_event(gone);
    let gone = arrival(&gate, |one| one["kind"] == "delete").await;
    // Somebody else removed it.
    assert_eq!(gone["provenance"]["call"], Value::Null);

    let posted = act(&gate, &gate.akasha(), say_in("c", "C1", "Tuesday")).await;
    let time = thread_of(&posted);
    let event = json!({ "type": "message", "subtype": "message_deleted", "channel": "C1",
                        "deleted_ts": time, "previous_message": workspace.messages("C1")[0],
                        "event_ts": "1797671999.000100", "ts": "1797671999.000100" });
    let input = json!({ "in": "C1", "message": time });
    let removal = act(&gate, &gate.akasha(), tool("message.remove", "d", input)).await;
    workspace.send_event(event);
    let gone = arrival(&gate, |one| {
        one["kind"] == "delete" && one["body"]["ts"] == json!(time)
    })
    .await;
    assert_eq!(gone["provenance"]["call"], removal["id"]);
}

async fn no_more_channels(gate: &Gate) {
    let mut left = arrivals(gate).await;
    left.retain(|one| one["kind"] == "change");
    assert_eq!(left, Vec::<Value>::new());
}

async fn new_channel(gate: &Gate, id: &str) -> Value {
    let made = arrival(gate, |one| one["body"]["item"]["id"] == id).await;
    confirm(gate, &made);
    made
}

/// Whether the channels there are were looked at for this many times.
async fn looked_at_channels(workspace: &Workspace, times: usize) {
    eventually("the channels were looked at", async || {
        (times_looked_at_channels(workspace) >= times).then_some(())
    })
    .await;
    a_while().await;
}

fn times_looked_at_channels(workspace: &Workspace) -> usize {
    let room = workspace.room.lock().unwrap();
    let asked = room.calls.iter();
    asked
        .filter(|one| one.contains("conversations.list"))
        .count()
}

#[tokio::test]
async fn a_new_public_channel_arrives_with_who_made_it() {
    let (workspace, _desk, gate) = office().await;
    looked_at_channels(&workspace, 1).await;
    no_more_channels(&gate).await;
    workspace.make_channel("C7", "plates", "UMIKA", true);
    let made = new_channel(&gate, "C7").await;
    assert_eq!(made["kind"], "change");
    assert_eq!(made["service"], "slack");
    assert_eq!(
        made["body"],
        json!({
            "what": "created",
            "item": { "id": "C7", "kind": "channel", "name": "#plates", "title": "plates",
                      "state": null, "closed": null, "assignees": [], "due": null, "link": null },
            "place": { "id": "T1", "name": "Studio" },
            "by": "other", "text": "", "link": null, "for_person": false, "reason": null,
        })
    );
    assert_eq!(made["provenance"]["user"], "UMIKA");
    assert_eq!(made["provenance"]["name"], "Mika");
    ids_tell_nothing(&made, &["plates", "Mika"]);
    for (id, creator, by) in [
        ("C8", PERSON, json!("person")),
        ("C9", "UHELPER", Value::Null),
    ] {
        workspace.make_channel(id, "ink", creator, true);
        assert_eq!(new_channel(&gate, id).await["body"]["by"], by);
    }
    // The list has them, too, and they are no news again.
    workspace.hang_up();
    looked_at_channels(&workspace, 2).await;
    no_more_channels(&gate).await;
    assert_eq!(workspace.unconfirmed(), 0);
}

#[tokio::test]
async fn a_channel_made_while_nobody_listened_arrives_later() {
    let (workspace, desk, gate) = office().await;
    looked_at_channels(&workspace, 1).await;
    // An app that is not subscribed to new channels learns of one with the next
    // socket.
    workspace.make_channel("C7", "plates", "UMIKA", false);
    workspace.hang_up();
    new_channel(&gate, "C7").await;

    gate.stop().await;
    drop(gate);
    workspace.make_channel("C8", "ink", "UMIKA", false);
    let gate = desk.gate().await;
    new_channel(&gate, "C8").await;
    looked_at_channels(&workspace, 3).await;
    no_more_channels(&gate).await;
}

#[tokio::test]
async fn a_new_channel_is_not_lost_where_slack_showed_none_at_first() {
    let workspace = Workspace::open().await;
    workspace.fault("conversations.list", Fault::Limited);
    workspace.fault("conversations.list", Fault::Error("internal_error"));
    let desk = Desk::new(vec![workspace.connector()]);
    let gate = desk.gate().await;
    connect_slack(&gate).await;
    looked_at_channels(&workspace, 1).await;
    workspace.make_channel("C7", "plates", "UMIKA", false);
    workspace.hang_up();
    new_channel(&gate, "C7").await;
}

#[tokio::test]
async fn slack_is_not_asked_for_channels_before_it_wants_to_be() {
    let (workspace, _desk, gate) = office().await;
    looked_at_channels(&workspace, 1).await;
    workspace.fault("conversations.list", Fault::LimitedForLong);
    workspace.hang_up();
    looked_at_channels(&workspace, 2).await;
    // Longer than it takes until Gate asks again after another failure.
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    assert_eq!(times_looked_at_channels(&workspace), 2);
    workspace.says(DIRECT, PERSON, "Hello");
    arrival_of(&gate, "Hello").await;
}

#[tokio::test]
async fn channels_slack_does_not_show_hold_up_no_message() {
    let (workspace, _desk, gate) = office().await;
    looked_at_channels(&workspace, 1).await;
    workspace.fault("conversations.list", Fault::Error("missing_scope"));
    workspace.hang_up();
    looked_at_channels(&workspace, 2).await;
    workspace.says(DIRECT, PERSON, "Hello");
    arrival_of(&gate, "Hello").await;
}
