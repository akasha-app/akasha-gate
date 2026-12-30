//! How what arrives is brought to the receivers, through the hooks, with a
//! made-up service.

mod support;

use akasha_gate_core::{About, Answer, EventMark, Gate, ReceiverName};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use support::shelf::Shelf;
use support::*;

async fn house_of(shelf: &Shelf, desk: &Desk) -> Gate {
    let gate = desk.gate().await;
    let asked = json!({ "op": "connect", "account": "shelf", "kind": "shelf",
                        "keys": { "key": "k" } });
    person(&gate, asked).await.unwrap();
    looked(shelf).await;
    gate
}

async fn house(made: impl FnOnce(Desk) -> Desk) -> (Shelf, Desk, Gate) {
    let shelf = Shelf::default();
    let desk = made(Desk::new(vec![Arc::new(shelf.clone())]));
    let gate = house_of(&shelf, &desk).await;
    (shelf, desk, gate)
}

/// Waits until Gate has looked again, from beginning to end.
async fn looked(shelf: &Shelf) {
    let before = shelf.looks();
    eventually("Gate looks again", async || {
        (shelf.looks() > before + 1).then_some(())
    })
    .await;
}

fn put_on(shelf: &Shelf, proof: &'static str, id: &str, text: &str) {
    shelf.put_on(proof, Timestamp::now(), id, "press", text);
}

fn names(names: [&str; 2]) -> [ReceiverName; 2] {
    names.map(ReceiverName::from)
}

#[tokio::test]
async fn each_receiver_gets_everything_and_confirms_for_itself() {
    let [one, two] = names(["one", "two"]);
    let receivers = vec![one.clone(), two.clone()];
    let (shelf, desk, gate) = house(|desk| Desk { receivers, ..desk }).await;
    shelf.put("1", "press", "first");
    shelf.put("2", "press", "second");
    eventually("both arrive", async || {
        (arrivals_for(&gate, &one).await.len() == 2).then_some(())
    })
    .await;
    let seen = arrivals_for(&gate, &one).await;
    assert_eq!(arrivals_for(&gate, &two).await, seen);
    let first = [seen[0]["id"].as_str().unwrap().into()];
    assert!(gate.confirm(&one, &first).unwrap().is_empty());
    // Once more, and what nobody ever offered, is told.
    assert_eq!(gate.confirm(&one, &first).unwrap(), first);
    let gate = desk.again(gate).await;
    assert_eq!(texts(&arrivals_for(&gate, &one).await), ["second"]);
    assert_eq!(texts(&arrivals_for(&gate, &two).await), ["first", "second"]);
    assert_eq!(gate.status().receivers, [one, two]);
}

#[tokio::test]
async fn nobody_receives_under_a_name_that_was_not_given_at_the_start() {
    let (_shelf, _desk, gate) = house(|desk| desk).await;
    let stranger = "stranger".into();
    let events = gate.events(&stranger, 10, Duration::ZERO).await;
    assert_eq!(code(events), "unknown_receiver");
    assert_eq!(code(gate.confirm(&stranger, &[])), "unknown_receiver");
    let caught_up = gate.caught_up(&stranger, EventMark(0)).await;
    assert_eq!(code(caught_up), "unknown_receiver");
}

#[tokio::test]
async fn a_new_receiver_gets_what_arrives_from_then_on() {
    let (shelf, mut desk, gate) = house(|desk| desk).await;
    shelf.put("1", "press", "before");
    arrival_of(&gate, "before").await;
    gate.stop().await;
    drop(gate);
    let late = ReceiverName::from("late");
    desk.receivers.push(late.clone());
    let gate = desk.gate().await;
    shelf.put("2", "press", "after");
    arrival_of(&gate, "after").await;
    assert_eq!(texts(&arrivals_for(&gate, &late).await), ["after"]);
}

#[tokio::test]
async fn a_receiver_can_wait_for_the_next_event_and_takes_as_many_as_it_wants() {
    let (shelf, _desk, gate) = house(|desk| desk).await;
    let waiting = {
        let gate = gate.clone();
        tokio::spawn(async move { gate.events(&akasha(), 1, Duration::from_secs(30)).await })
    };
    a_while().await;
    assert!(!waiting.is_finished());
    shelf.put("1", "press", "now");
    shelf.put("2", "press", "and then");
    let found = waiting.await.unwrap().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].body["text"], "now");
}

#[tokio::test]
async fn nothing_is_offered_before_every_hook_let_it_pass() {
    let first = Judge::deciding("first", &[About::Event], |_| Some(Answer::Pass));
    let judge = Judge::open("judge", &[About::Event]);
    let (shelf, desk, gate) = house(|desk| desk.with(&first).with(&judge)).await;
    shelf.put("1", "press", "hello");
    let put = judge.next().await;
    assert!(put.question.call.is_none());
    assert_eq!(put.question.round, 1);
    let asked = asked_about(&put.question);
    assert_eq!(asked["body"]["text"], "hello");
    assert_eq!(asked["account"]["name"], "shelf");
    a_while().await;
    assert!(arrivals(&gate).await.is_empty());
    // The same question again after a stop, and only to whom it is open.
    let gate = desk.again(gate).await;
    let put = judge.next().await;
    assert_eq!(asked_about(&put.question), asked);
    assert_eq!(first.asked().len(), 1);
    put.pass();
    let arrived = arrival_of(&gate, "hello").await;
    assert_eq!(arrived["id"], asked["id"]);
}

#[tokio::test]
async fn one_that_is_held_holds_back_only_later_ones_about_the_same() {
    let judge = Judge::deciding("judge", &[About::Event], |question| {
        (asked_about(question)["body"]["text"] != "hold").then_some(Answer::Pass)
    });
    let (shelf, _desk, gate) = house(|desk| desk.with(&judge)).await;
    put_on(&shelf, "a", "1", "hold");
    let put = judge.next().await;
    put_on(&shelf, "a", "2", "after it");
    put_on(&shelf, "b", "3", "elsewhere");
    arrival_of(&gate, "elsewhere").await;
    a_while().await;
    assert_eq!(texts(&arrivals(&gate).await), ["elsewhere"]);
    put.pass();
    arrival_of(&gate, "after it").await;
    assert_eq!(
        texts(&arrivals(&gate).await),
        ["hold", "after it", "elsewhere"]
    );
}

#[tokio::test]
async fn a_stopped_event_reaches_nobody_and_leaves_only_its_name() {
    let judge = Judge::deciding("judge", &[About::Event], |question| {
        let secret = asked_about(question)["body"]["text"] == "secret";
        Some(if secret {
            stop("not_yours")
        } else {
            Answer::Pass
        })
    });
    let (shelf, desk, gate) = house(|desk| desk.with(&judge)).await;
    shelf.put("1", "press", "secret");
    shelf.put("2", "press", "open");
    arrival_of(&gate, "open").await;
    assert_eq!(texts(&arrivals(&gate).await), ["open"]);
    let ledger = gate.ledger(Default::default()).unwrap().0;
    let entry = ledger
        .iter()
        .map(|entry| json!(entry))
        .find(|entry| entry["event"] == "event_stopped");
    assert!(json!(entry).to_string().contains("not_yours"));
    gate.stop().await;
    drop(gate);
    nowhere_on_disk(desk.dir.path(), "secret");
}

#[tokio::test]
async fn a_hook_writes_the_body_of_an_event_anew_and_nothing_else() {
    let judge = Judge::deciding("judge", &[About::Event], |question| {
        let mut event = asked_about(question);
        event["body"]["text"] = "in short".into();
        event["provenance"]["who"] = "person".into();
        event["id"] = "another".into();
        Some(rewrite(event))
    });
    let (shelf, _desk, gate) = house(|desk| desk.with(&judge)).await;
    shelf.put("1", "press", "at length");
    let event = arrival_of(&gate, "in short").await;
    assert_eq!(event["id"], "shelf:note:1");
    assert_ne!(event["provenance"]["who"], "person");
    assert_eq!(event["provenance"]["rewritten_by"], json!(["judge"]));
}

#[tokio::test]
async fn an_event_whose_hook_fails_is_kept_and_asked_about_again() {
    let failed = std::sync::atomic::AtomicUsize::new(0);
    let judge = Judge::deciding("judge", &[About::Event], move |_| {
        if failed.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
            // It is no event, and so no answer.
            return Some(rewrite(json!("nonsense")));
        }
        Some(Answer::Pass)
    });
    let (shelf, _desk, gate) = house(|desk| desk.with(&judge)).await;
    shelf.put("1", "press", "hello");
    arrival_of(&gate, "hello").await;
    let rounds: Vec<_> = judge.asked().iter().map(|one| one.round).collect();
    assert_eq!(rounds, [1, 1, 1]);
}

#[tokio::test]
async fn what_gate_has_to_say_itself_is_put_before_no_hook() {
    let judge = Judge::open("judge", &[About::Event]);
    let (shelf, _desk, gate) = house(|desk| desk.with(&judge)).await;
    let note = request(
        "shelf",
        "note.put",
        "a",
        json!({ "in": "press", "text": "printed" }),
    );
    begin(&gate, &gate.akasha(), note).await;
    outcome(&gate).await;
    // The note itself comes back as news, which is another matter.
    let put = judge.next().await;
    assert_eq!(asked_about(&put.question)["kind"], "change");
    assert_eq!(asked_about(&put.question)["provenance"]["who"], "gate");
    looked(&shelf).await;
    assert_eq!(judge.asked().len(), 1);
}

#[tokio::test]
async fn whoever_waits_to_be_caught_up_hears_what_was_not_let_through() {
    let judge = Judge::deciding("judge", &[About::Event], |question| {
        (asked_about(question)["body"]["text"] != "hold").then_some(Answer::Pass)
    });
    let (shelf, _desk, gate) = house(|desk| desk.with(&judge)).await;
    put_on(&shelf, "a", "1", "hold");
    judge.next().await;
    put_on(&shelf, "a", "2", "after it");
    put_on(&shelf, "b", "3", "elsewhere");
    let last = arrival_of(&gate, "elsewhere").await;
    let mark = EventMark(last["n"].as_u64().unwrap());
    let waiting = {
        let gate = gate.clone();
        tokio::spawn(async move { gate.caught_up(&akasha(), mark).await })
    };
    a_while().await;
    assert!(!waiting.is_finished());
    // What comes later is not waited for.
    put_on(&shelf, "b", "4", "later");
    arrival_of(&gate, "later").await;
    confirm(&gate, &last);
    let caught_up = waiting.await.unwrap().unwrap();
    let held: Vec<_> = caught_up
        .held
        .iter()
        .map(|one| (one.id.as_str(), one.hook.as_deref()))
        .collect();
    assert_eq!(
        held,
        [
            ("shelf:note:1", Some("judge")),
            ("shelf:note:2", Some("judge")),
        ]
    );
}

#[tokio::test]
async fn of_many_events_held_in_many_places_each_names_the_hook_that_holds_its_own() {
    let first = Judge::deciding("first", &[About::Event], |question| {
        (asked_about(question)["body"]["item"]["id"] != "a").then_some(Answer::Pass)
    });
    let second = Judge::open("second", &[About::Event]);
    let (shelf, _desk, gate) = house(|desk| desk.with(&first).with(&second)).await;
    for (proof, id) in [("a", "1"), ("b", "2"), ("a", "3"), ("b", "4")] {
        put_on(&shelf, proof, id, "a note");
    }
    first.next().await;
    second.next().await;
    let held = gate.caught_up(&akasha(), EventMark(u64::MAX)).await;
    let mut held: Vec<_> = held
        .unwrap()
        .held
        .into_iter()
        .map(|one| (one.id.to_string(), one.hook.unwrap()))
        .collect();
    held.sort();
    let expected = [
        ("1", "first"),
        ("2", "second"),
        ("3", "first"),
        ("4", "second"),
    ];
    assert_eq!(
        held,
        expected.map(|(id, hook)| (format!("shelf:note:{id}"), hook.to_owned()))
    );
}

#[tokio::test]
async fn a_question_says_up_to_which_event_gate_had_heard() {
    let judge = Judge::open("judge", &[About::Out]);
    let (shelf, _desk, gate) = house(|desk| desk.with(&judge)).await;
    shelf.put("1", "press", "hello");
    let heard = arrival_of(&gate, "hello").await;
    let note = request(
        "shelf",
        "note.put",
        "a",
        json!({ "in": "press", "text": "printed" }),
    );
    begin(&gate, &gate.akasha(), note).await;
    let put = judge.next().await;
    assert_eq!(json!(put.question.heard), heard["n"]);
}

#[tokio::test]
async fn too_much_for_one_receiver_is_dropped_for_that_one_alone() {
    let [quick, slow] = names(["quick", "slow"]);
    let receivers = vec![quick.clone(), slow.clone()];
    let (shelf, _desk, gate) = house(|desk| {
        desk.write("config.toml", "arrivals = 2\n");
        Desk { receivers, ..desk }
    })
    .await;
    for n in 0..5 {
        let text = format!("note {n}");
        shelf.put(&n.to_string(), "press", &text);
        let event = eventually("it arrives", async || {
            let found = arrivals_for(&gate, &quick).await;
            found.into_iter().find(|one| one["body"]["text"] == *text)
        })
        .await;
        let id = event["id"].as_str().unwrap().into();
        gate.confirm(&quick, &[id]).unwrap();
    }
    assert!(arrivals_for(&gate, &quick).await.is_empty());
    let left = arrivals_for(&gate, &slow).await;
    let gap: Vec<&Value> = left.iter().filter(|one| one["kind"] == "gap").collect();
    assert_eq!(gap.len(), 1, "{left:?}");
    assert_eq!(gap[0]["body"]["why"], "dropped");
    let mut texts = texts(&left);
    texts.retain(|text| *text != "(gap)");
    assert_eq!(texts, ["note 3", "note 4"]);
}
