//! GitHub, against a stand-in.

mod support;

use akasha_gate::github::GitHub;
use akasha_gate::service::{Arrival, Change, Connector, Ear, Keys, Memory};
use akasha_gate::{Gate, GateError};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::github::{Fault, Hub, MIKA, RIN, Review, Room, TOKEN, Thread, ago, now};
use support::*;

/// A Gate that has looked once, so that what happens from now on is news.
async fn hub() -> (Hub, Desk, Gate) {
    let hub = Hub::open().await;
    let desk = Desk::new(vec![hub.connector()]);
    let gate = desk.gate().await;
    connect(&gate, "hub", "github", TOKEN).await.unwrap();
    listens(&gate).await;
    (hub, desk, gate)
}

async fn read(gate: &Gate, action: &str, input: Value) -> akasha_gate::Result<Value> {
    read_from(gate, "hub", action, input).await
}

fn to_do(action: &str, input: Value) -> Value {
    act_in("hub", action, input)
}

/// Has it done with the person's leave, and returns the request.
async fn done(gate: &Gate, action: &str, input: Value) -> Value {
    let run = run_for_task(gate, "t1").await;
    let request = asked(gate, &run, to_do(action, input)).await;
    approve(gate, &request).await;
    until_state(gate, &request["id"], "done").await["request"].clone()
}

async fn refused(gate: &Gate, action: &str, input: Value) -> &'static str {
    let run = run_for_task(gate, "t1").await;
    code(gate.call(&run, &to_do(action, input)).await)
}

async fn never(gate: &Gate, target: &str) {
    let rule = json!({ "op": "never", "account": "hub", "action": "*", "to": [target] });
    person(gate, rule).await.unwrap();
}

fn at_12(more: Value) -> Value {
    let mut input = json!({ "in": "acme/press", "number": "12" });
    for (name, value) in more.as_object().unwrap() {
        input[name] = value.clone();
    }
    input
}

#[tokio::test]
async fn it_connects_as_the_person_and_says_whom() {
    let (_hub, _desk, gate) = hub().await;
    let accounts = person(&gate, json!({ "op": "accounts" })).await.unwrap();
    assert_eq!(accounts["accounts"][0]["signed_in"]["user"], RIN);
}

#[tokio::test]
async fn a_token_that_cannot_do_it_is_refused() {
    let hub = Hub::open().await;
    let desk = Desk::new(vec![hub.connector()]);
    let gate = desk.gate().await;
    hub.room.lock().unwrap().scopes = Some("notifications");
    assert_eq!(
        code(connect(&gate, "hub", "github", TOKEN).await),
        "missing_permission"
    );
    for token in ["github_pat_1", "nonsense"] {
        let request = json!({ "op": "connect", "account": "hub", "kind": "github",
                              "keys": { "token": token } });
        let error = person(&gate, request).await.unwrap_err();
        assert_eq!(error.code(), "malformed_request");
        assert!(!error.to_string().contains(token), "{error}");
    }
}

#[tokio::test]
async fn what_was_there_before_is_no_news_and_what_comes_after_is() {
    let hub = Hub::open().await;
    let old = hub.issue("acme/press", 11, MIKA, "Old paper", ago(60));
    hub.comment(old, MIKA, "said long ago", ago(50));
    hub.notify(old, "subscribed", ago(50));
    let desk = Desk::new(vec![hub.connector()]);
    let gate = desk.gate().await;
    connect(&gate, "hub", "github", TOKEN).await.unwrap();
    listens(&gate).await;
    a_while().await;
    assert_eq!(arrivals(&gate).await, Vec::<Value>::new());

    let new = hub.issue("acme/press", 12, MIKA, "New paper", now());
    hub.notify(new, "subscribed", now());
    hub.comment(old, MIKA, "said just now", now());
    hub.notify(old, "mention", now());
    let made = arrival(&gate, |one| one["what"] == "created").await;
    assert_eq!(made["kind"], "change");
    assert_eq!(made["service"], "github");
    assert_eq!(made["item"]["name"], "acme/press#12");
    assert_eq!(made["item"]["kind"], "issue");
    assert_eq!(made["item"]["title"], "New paper");
    assert_eq!(
        made["place"],
        json!({ "id": "repo:3", "name": "acme/press" })
    );
    assert_eq!(made["text"], "About New paper");
    ids_tell_nothing(&made, &["paper", MIKA, "acme"]);
    assert_eq!(made["user_name"], MIKA);
    assert_eq!(made["by"], "other");
    assert_eq!(made["for_person"], false);
    let said = arrival(&gate, |one| one["what"] == "commented").await;
    assert_eq!(said["text"], "said just now");
    assert_eq!(said["for_person"], true);
    assert_eq!(said["reason"], "mention");
    a_while().await;
    assert_eq!(arrivals(&gate).await.len(), 2);
}

#[tokio::test]
async fn nothing_that_arrives_is_the_persons_word_not_even_their_own() {
    let (hub, _desk, gate) = hub().await;
    let issue = hub.issue("acme/press", 12, RIN, "Paper", now());
    hub.comment(issue, "helper[bot]", "beep", now());
    hub.notify(issue, "author", now());
    let made = arrival(&gate, |one| one["what"] == "created").await;
    assert_eq!(made["by"], "person");
    assert_eq!(made["person"], false);
    assert!(made.get("conversation").is_none());
    let said = arrival(&gate, |one| one["what"] == "commented").await;
    assert_eq!(said["by"], Value::Null);
}

#[tokio::test]
async fn a_change_nothing_else_explains_arrives_as_one() {
    let (hub, _desk, gate) = hub().await;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.change(issue, |one| one.assignees.push(RIN.into()));
    hub.notify(issue, "assign", now());
    let changed = arrival(&gate, |_| true).await;
    assert_eq!(changed["what"], "changed");
    assert_eq!(changed["user"], Value::Null);
    assert_eq!(changed["for_person"], true);
    assert_eq!(changed["item"]["assignees"][0]["is_the_person"], true);
}

#[tokio::test]
async fn an_assignment_minutes_after_a_comment_is_not_taken_for_it() {
    let (hub, desk, gate) = hub().await;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    // Gate looked last some minutes ago.
    gate.stop().await;
    drop(gate);
    hub.comment(issue, MIKA, "who takes it?", ago(3));
    hub.change(issue, |one| one.assignees.push(RIN.into()));
    hub.notify(issue, "assign", now());
    let gate = desk.gate().await;
    let changed = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(changed["item"]["assignees"][0]["is_the_person"], true);
}

#[tokio::test]
async fn one_issue_github_fails_on_does_not_hold_up_the_others() {
    let (hub, _desk, gate) = hub().await;
    let broken = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.room.lock().unwrap().broken = Some(12);
    hub.notify(broken, "mention", now());
    let other = hub.issue("acme/press", 14, MIKA, "Ink", now());
    hub.notify(other, "subscribed", now());
    arrival(&gate, |one| one["item"]["title"] == "Ink").await;
    let unopened = arrival(&gate, |one| one["item"]["title"] == "Paper").await;
    assert_eq!(unopened["what"], "changed");
}

#[tokio::test]
async fn closing_arrives_beside_the_comment_that_came_with_it() {
    let (hub, _desk, gate) = hub().await;
    let issue = hub.issue("acme/press", 12, RIN, "Paper", ago(90));
    hub.comment(issue, MIKA, "done with it", now());
    hub.change(issue, |one| {
        one.state = "closed".into();
        one.closed = Some((now(), MIKA.into()));
    });
    hub.notify(issue, "author", now());
    arrival(&gate, |one| one["what"] == "commented").await;
    let closed = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(closed["item"]["closed"], true);
    assert_eq!(closed["user_name"], MIKA);
}

#[tokio::test]
async fn a_review_and_a_comment_on_code_arrive_for_a_pull_request() {
    let (hub, _desk, gate) = hub().await;
    let pull = hub.issue("acme/press", 13, RIN, "Thicker paper", ago(90));
    hub.change(pull, |one| one.pull = Some(false));
    let review = |id, state: &str| Review {
        id,
        issue: pull,
        user: MIKA.into(),
        body: String::new(),
        state: state.into(),
        at: now(),
    };
    // The second is what GitHub makes around a comment on code.
    hub.room.lock().unwrap().reviews = vec![review(1, "APPROVED"), review(2, "COMMENTED")];
    hub.comment(pull, MIKA, "too thick here", now());
    hub.room.lock().unwrap().comments[0].on_code = true;
    hub.notify(pull, "author", now());
    let approved = arrival(&gate, |one| one["what"] == "approved").await;
    assert_eq!(approved["item"]["kind"], "pull_request");
    assert_eq!(approved["reason"], "author");
    let said = arrival(&gate, |one| one["what"] == "commented").await;
    assert_eq!(said["text"], "too thick here");
    a_while().await;
    assert_eq!(arrivals(&gate).await.len(), 2);
}

#[tokio::test]
async fn what_is_neither_issue_nor_pull_request_arrives_as_the_notice_says_it() {
    let (hub, _desk, gate) = hub().await;
    hub.room.lock().unwrap().threads.push(Thread {
        id: "t9".into(),
        repo: "acme/press".into(),
        issue: None,
        kind: "Release".into(),
        title: "Second edition".into(),
        reason: "subscribed".into(),
        updated: now(),
    });
    let found = arrival(&gate, |_| true).await;
    assert_eq!(found["what"], "changed");
    assert_eq!(found["item"]["kind"], "release");
    assert_eq!(found["item"]["title"], "Second edition");
}

#[tokio::test]
async fn an_unchanged_notice_is_not_opened_again() {
    let (hub, _desk, gate) = hub().await;
    // By its clock the second of the notice is over.
    hub.room.lock().unwrap().behind = SignedDuration::from_secs(-5);
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", now());
    hub.notify(issue, "subscribed", now());
    arrival(&gate, |_| true).await;
    let asked = hub.asked("/issues/12");
    a_while().await;
    assert_eq!(hub.asked("/issues/12"), asked);
}

#[tokio::test]
async fn never_for_an_owner_hides_what_changes_and_what_is_read_there() {
    let (hub, _desk, gate) = hub().await;
    never(&gate, "acme").await;
    let hidden = hub.issue("acme/payroll", 1, MIKA, "Paper pay", now());
    let shown = hub.issue("elsewhere/open", 2, MIKA, "Paper open", now());
    for issue in [hidden, shown] {
        hub.change(issue, |one| one.assignees.push(RIN.into()));
        hub.notify(issue, "mention", now());
    }
    arrival(&gate, |_| true).await;
    a_while().await;
    let arrived = arrivals(&gate).await;
    assert!(
        arrived
            .iter()
            .all(|one| one["place"]["name"] == "elsewhere/open")
    );
    let one = json!({ "in": "acme/payroll", "number": "1" });
    for action in ["issue.get", "comments.list"] {
        assert_eq!(code(read(&gate, action, one.clone()).await), "forbidden");
    }
    for (action, input) in [
        ("issues.search", json!({ "query": "Paper" })),
        ("issues.list", json!({})),
        ("notifications.list", json!({})),
        ("repositories.list", json!({})),
    ] {
        let found = read(&gate, action, input).await.unwrap().to_string();
        assert!(found.contains("elsewhere/open"), "{action}: {found}");
        assert!(!found.contains("acme"), "{action}: {found}");
    }
}

#[tokio::test]
async fn an_issue_is_read_with_all_that_was_said_below_it() {
    let (hub, _desk, gate) = hub().await;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    for count in 0..120 {
        hub.comment(issue, MIKA, &format!("word {count}"), ago(80));
    }
    let found = read(&gate, "issue.get", at_12(json!({}))).await.unwrap();
    assert_eq!(found["issue"]["title"], "Paper");
    assert_eq!(found["issue"]["text"], "About Paper");
    let found = read(&gate, "comments.list", at_12(json!({})))
        .await
        .unwrap();
    assert_eq!(found["comments"].as_array().unwrap().len(), 120);
    assert_eq!(found["comments"][119]["text"], "word 119");
    assert_eq!(found["more"], false);
}

#[tokio::test]
async fn a_pull_request_tells_where_it_goes_and_who_is_to_review() {
    let (hub, _desk, gate) = hub().await;
    let pull = hub.issue("acme/press", 12, MIKA, "Thicker paper", ago(90));
    hub.change(pull, |one| {
        one.pull = Some(false);
        one.reviewers.push(RIN.into());
    });
    let found = read(&gate, "pull.get", at_12(json!({}))).await.unwrap();
    let found = &found["pull_request"];
    assert_eq!(found["from"], "paper");
    assert_eq!(found["into"], "main");
    assert_eq!(found["reviewers"][0], RIN);
    assert_eq!(found["merged"], false);
}

#[tokio::test]
async fn a_comment_goes_out_in_the_persons_name_once_they_agree() {
    let (hub, _desk, gate) = hub().await;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let run = run_for_task(&gate, "t1").await;
    let input = at_12(json!({ "text": "Take 90 g, @mika" }));
    let request = asked(&gate, &run, to_do("comment.post", input)).await;
    let found = shown(&gate, &request).await;
    assert_eq!(found["class"], "reaching");
    assert_eq!(found["target"]["name"], "acme/press");
    assert_eq!(found["reach"]["people"], 2);
    assert_eq!(found["reach"]["outside"], 1);
    assert_eq!(found["reach"]["public"], false);
    assert_eq!(found["as"], "person");
    assert_eq!(found["notifies"], json!(["@mika"]));
    let summary = found["summary"].as_str().unwrap();
    assert!(summary.contains("in your name"), "{summary}");
    assert_eq!(hub.room.lock().unwrap().comments.len(), 0);
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    assert_eq!(
        hub.room.lock().unwrap().comments[0].body,
        "Take 90 g, @mika"
    );
    // It comes back as Gate's own doing.
    hub.notify(issue, "comment", now());
    let own = arrival(&gate, |one| one["what"] == "commented").await;
    assert_eq!(own["own"], request["id"]);
}

#[tokio::test]
async fn the_person_can_put_their_own_words_in_a_comment() {
    let (hub, _desk, gate) = hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let run = run_for_task(&gate, "t1").await;
    let input = at_12(json!({ "text": "Take 90 g" }));
    let request = asked(&gate, &run, to_do("comment.post", input)).await;
    let answer = json!({ "op": "approve", "request": request["ref"], "text": "Take 80 g" });
    person(&gate, answer).await.unwrap();
    until_state(&gate, &request["id"], "done").await;
    assert_eq!(hub.room.lock().unwrap().comments[0].body, "Take 80 g");
}

#[tokio::test]
async fn an_issue_is_made_with_labels_and_assignees() {
    let (hub, _desk, gate) = hub().await;
    let input = json!({ "in": "acme/press", "title": "Paper is out", "text": "Order more",
                        "labels": "bug, needs paper", "assignees": "mika" });
    let request = done(&gate, "issue.create", input).await;
    let made = hub.room.lock().unwrap().issues[0].clone();
    assert_eq!(made.title, "Paper is out");
    assert_eq!(made.body, "Order more");
    assert_eq!(made.labels, ["bug", "needs paper"]);
    assert_eq!(made.assignees, [MIKA]);
    // What others do to it later is known to belong to that work.
    hub.comment(made.id, MIKA, "ordered", now());
    hub.notify(made.id, "author", now());
    let said = arrival(&gate, |one| one["what"] == "commented").await;
    assert_eq!(said["about"]["request"], request["id"]);
    let own = arrival(&gate, |one| one["what"] == "created").await;
    assert_eq!(own["own"], request["id"]);
}

#[tokio::test]
async fn labels_and_assignees_github_would_drop_or_invent_are_refused_before() {
    let (_hub, _desk, gate) = hub().await;
    for (place, field, value, why) in [
        ("acme/press", "labels", "unheard", "malformed_request"),
        ("acme/press", "assignees", "nobody", "malformed_request"),
        ("elsewhere/open", "labels", "bug", "service_refused"),
    ] {
        let mut input = json!({ "in": place, "title": "Paper" });
        input[field] = value.into();
        assert_eq!(refused(&gate, "issue.create", input).await, why);
    }
}

#[tokio::test]
async fn an_issue_is_changed_closed_and_opened_again() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let issue = || hub.room.lock().unwrap().issues[0].clone();
    done(
        &gate,
        "issue.update",
        at_12(json!({ "title": "Thin paper" })),
    )
    .await;
    assert_eq!(issue().title, "Thin paper");
    assert_eq!(issue().body, "About Paper");
    let closing = at_12(json!({ "reason": "not_planned" }));
    let closed = done(&gate, "issue.close", closing).await;
    assert_eq!(issue().state, "closed");
    assert_eq!(issue().state_reason.as_deref(), Some("not_planned"));
    hub.notify(id, "subscribed", now());
    let own = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(own["own"], closed["id"]);
    done(&gate, "issue.reopen", at_12(json!({}))).await;
    assert_eq!(issue().state, "open");
    done(&gate, "labels.add", at_12(json!({ "labels": "bug" }))).await;
    assert_eq!(issue().labels, ["bug"]);
    done(&gate, "labels.remove", at_12(json!({ "label": "bug" }))).await;
    assert!(issue().labels.is_empty());
    let mika = at_12(json!({ "assignees": MIKA }));
    done(&gate, "assignees.add", mika.clone()).await;
    assert_eq!(issue().assignees, [MIKA]);
    done(&gate, "assignees.remove", mika).await;
    assert!(issue().assignees.is_empty());
}

#[tokio::test]
async fn what_somebody_changed_meanwhile_is_not_written_over() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let run = run_for_task(&gate, "t1").await;
    let input = at_12(json!({ "text": "Shorter" }));
    let request = asked(&gate, &run, to_do("issue.update", input)).await;
    hub.change(id, |one| one.body = "Much longer".into());
    approve(&gate, &request).await;
    let failed = until_state(&gate, &request["id"], "failed").await;
    assert_eq!(failed["request"]["why"], "changed_meanwhile");
    assert_eq!(hub.room.lock().unwrap().issues[0].body, "Much longer");
}

#[tokio::test]
async fn a_pull_request_is_commented_on_and_never_closed_or_merged() {
    let (hub, _desk, gate) = hub().await;
    let pull = hub.issue("acme/press", 12, MIKA, "Thicker paper", ago(90));
    hub.change(pull, |one| one.pull = Some(false));
    for (action, why) in [
        ("issue.close", "malformed_request"),
        ("issue.reopen", "malformed_request"),
        ("pull.merge", "unknown_action"),
        ("issue.delete", "unknown_action"),
    ] {
        assert_eq!(refused(&gate, action, at_12(json!({}))).await, why);
    }
    done(&gate, "comment.post", at_12(json!({ "text": "Good" }))).await;
}

#[tokio::test]
async fn an_answer_that_was_lost_is_looked_for_and_nothing_is_done_twice() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    // The same words, said by somebody else and long ago.
    hub.comment(id, RIN, "Take 90 g", ago(60));
    hub.comment(id, MIKA, "Take 90 g", now());
    let run = run_for_task(&gate, "t1").await;
    let input = at_12(json!({ "text": "Take 90 g" }));
    let request = asked(&gate, &run, to_do("comment.post", input)).await;
    hub.room.lock().unwrap().fault = Some(Fault::LosesTheAnswer);
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
    assert_eq!(hub.room.lock().unwrap().comments.len(), 3);
    hub.notify(id, "comment", now());
    let own = arrival(&gate, |one| one["by"] == "person").await;
    assert_eq!(own["own"], request["id"]);
}

#[tokio::test]
async fn what_was_not_done_is_not_taken_for_done() {
    let (hub, _desk, gate) = hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let run = run_for_task(&gate, "t1").await;
    let request = asked(&gate, &run, to_do("issue.close", at_12(json!({})))).await;
    hub.room.lock().unwrap().fault = Some(Fault::Breaks);
    approve(&gate, &request).await;
    eventually("Gate has looked", async || {
        let found = shown(&gate, &request).await;
        (found["state"] == "unknown" && found["why"] == "not_found").then_some(())
    })
    .await;
    assert_eq!(hub.room.lock().unwrap().issues[0].state, "open");
}

#[tokio::test]
async fn a_repository_that_became_another_gets_nothing() {
    let (hub, _desk, gate) = hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let run = run_for_task(&gate, "t1").await;
    let input = at_12(json!({ "text": "Take 90 g" }));
    let request = asked(&gate, &run, to_do("comment.post", input)).await;
    hub.room.lock().unwrap().repos[0].id = 77;
    approve(&gate, &request).await;
    let failed = until_state(&gate, &request["id"], "failed").await;
    assert_eq!(failed["request"]["why"], "target_gone");
}

#[tokio::test]
async fn a_repository_made_public_is_asked_about_again() {
    let (hub, _desk, gate) = hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let run = run_for_task(&gate, "t1").await;
    let input = at_12(json!({ "text": "Take 90 g" }));
    let request = asked(&gate, &run, to_do("comment.post", input)).await;
    hub.room.lock().unwrap().repos[0].private = false;
    approve(&gate, &request).await;
    let found = eventually("it is asked again", async || {
        let found = shown(&gate, &request).await;
        (found["why"] == "reach_grew").then_some(found)
    })
    .await;
    assert_eq!(found["reach"]["public"], true);
    let kind = found["reach"]["kind"].as_str().unwrap();
    assert!(kind.contains("everyone on the internet"), "{kind}");
}

#[tokio::test]
async fn once_github_wants_rest_it_is_left_alone() {
    let (hub, _desk, gate) = hub().await;
    let before = {
        let mut room = hub.room.lock().unwrap();
        room.down = Some(Fault::Limited);
        room.asked.len()
    };
    let asked = eventually("GitHub refuses a call", async || {
        Some(hub.asked("")).filter(|asked| *asked > before)
    })
    .await;
    a_while().await;
    assert_eq!(hub.asked(""), asked);
    let why = read(&gate, "repositories.list", json!({})).await;
    assert_eq!(code(why), "service_unreachable");
}

#[tokio::test]
async fn what_happened_while_gate_was_away_arrives_later() {
    let (hub, desk, gate) = hub().await;
    gate.stop().await;
    drop(gate);
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", now());
    hub.notify(issue, "subscribed", now());
    let gate = desk.gate().await;
    arrival(&gate, |one| one["what"] == "created").await;
    assert!(arrivals(&gate).await.iter().all(|one| one["kind"] != "gap"));
}

#[tokio::test]
async fn more_than_gate_takes_at_once_leaves_a_gap() {
    let (hub, _desk, gate) = hub().await;
    let at = now();
    hub.room
        .lock()
        .unwrap()
        .threads
        .extend((0..260).map(|count| Thread {
            id: format!("r{count}"),
            repo: "acme/press".into(),
            issue: None,
            kind: "Release".into(),
            title: format!("Edition {count}"),
            reason: "subscribed".into(),
            updated: at,
        }));
    let gap = eventually("a gap", async || {
        let asked = json!({ "op": "arrivals", "limit": 500 });
        let found = akasha(&gate, asked).await.unwrap()["arrivals"].clone();
        let mut found = found.as_array().unwrap().clone().into_iter();
        found.find(|one| one["kind"] == "gap")
    })
    .await;
    let to: Timestamp = gap["to"].as_str().unwrap().parse().unwrap();
    assert!(to >= at);
}

#[tokio::test]
async fn more_comments_than_gate_takes_at_once_leave_a_gap() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    for number in 0..1001 {
        hub.comment(id, MIKA, &format!("word {number}"), now());
    }
    hub.notify(id, "subscribed", now());
    eventually("a gap", async || {
        let all = json!({ "op": "arrivals", "limit": 2000 });
        let found = akasha(&gate, all).await.unwrap();
        let mut found = found["arrivals"].as_array().unwrap().iter();
        found.any(|one| one["kind"] == "gap").then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_change_seconds_after_a_comment_that_arrived_arrives_too() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let at = now();
    hub.comment(id, MIKA, "who takes it?", at);
    hub.change(id, |one| one.updated = at);
    hub.notify(id, "comment", at);
    arrival(&gate, |one| one["what"] == "commented").await;
    let later = at + SignedDuration::from_secs(5);
    hub.change(id, |one| {
        one.updated = later;
        one.assignees.push(RIN.into());
    });
    hub.notify(id, "assign", later);
    let changed = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(changed["item"]["assignees"][0]["is_the_person"], true);
}

#[tokio::test]
async fn what_the_person_wrote_just_before_is_not_taken_for_what_was_sent() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.comment(id, RIN, "Take 90 g", ago(1));
    hub.comment(id, RIN, "Take 90 g", now());
    let run = run_for_task(&gate, "t1").await;
    let input = at_12(json!({ "text": "Take 90 g" }));
    let request = asked(&gate, &run, to_do("comment.post", input)).await;
    hub.room.lock().unwrap().fault = Some(Fault::Breaks);
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "unknown").await;
    a_while().await;
    assert_eq!(shown(&gate, &request).await["state"], "unknown");
}

#[tokio::test]
async fn what_was_sent_is_found_by_the_clock_of_github() {
    let (hub, _desk, gate) = hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.room.lock().unwrap().behind = SignedDuration::from_mins(20);
    let run = run_for_task(&gate, "t1").await;
    let input = at_12(json!({ "text": "Take 90 g" }));
    let request = asked(&gate, &run, to_do("comment.post", input)).await;
    hub.room.lock().unwrap().fault = Some(Fault::LosesTheAnswer);
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "done").await;
}

#[tokio::test]
async fn what_was_searched_for_is_not_in_the_record() {
    let (_hub, _desk, gate) = hub().await;
    let query = json!({ "query": "wages of Mika" });
    read(&gate, "issues.search", query).await.unwrap();
    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    let kept = record["record"].as_array().unwrap();
    assert!(kept.iter().any(|one| one["event"] == "read"));
    assert!(!record.to_string().contains("wages"));
}

struct Nothing;

impl Memory for Nothing {
    fn keep_key(&self, _name: &str, _key: &str) -> akasha_gate::Result<()> {
        Ok(())
    }
    fn recall(&self, _item: &str) -> akasha_gate::Result<Option<String>> {
        Ok(None)
    }
    fn remember(&self, _item: &str, _what: &str) -> akasha_gate::Result<()> {
        Ok(())
    }
    fn forget(&self, _item: &str, _what: &str) -> akasha_gate::Result<()> {
        Ok(())
    }
}

/// Somebody who cannot keep the first thing they hear.
#[derive(Default)]
struct Forgetful {
    position: Mutex<Option<String>>,
    refused: Mutex<bool>,
    kept: Mutex<Vec<String>>,
}

impl Ear for Forgetful {
    fn position(&self) -> akasha_gate::Result<Option<String>> {
        Ok(self.position.lock().unwrap().clone())
    }
    fn changed(&self, changes: Vec<Change>) -> akasha_gate::Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        if !std::mem::replace(&mut *self.refused.lock().unwrap(), true) {
            return Err(GateError::Storage("full".into()));
        }
        let kept = changes.into_iter().map(|one| one.what);
        self.kept.lock().unwrap().extend(kept);
        Ok(())
    }
    fn caught_up(&self, until: &str) -> akasha_gate::Result<()> {
        *self.position.lock().unwrap() = Some(until.into());
        Ok(())
    }
    fn arrived(&self, _: Vec<Arrival>) -> akasha_gate::Result<()> {
        Ok(())
    }
    fn connected(&self) -> akasha_gate::Result<Option<String>> {
        self.position()
    }
    fn resumed(&self) -> akasha_gate::Result<()> {
        Ok(())
    }
    fn skipped(&self, _: Timestamp, _: Timestamp) -> akasha_gate::Result<()> {
        Ok(())
    }
    fn missed(&self, _: &str) -> akasha_gate::Result<()> {
        Ok(())
    }
    fn heard(&self) {}
    fn disconnected(&self) {}
}

#[tokio::test]
async fn what_could_not_be_kept_is_handed_over_again() {
    let hub = Hub::open().await;
    let keys = Keys([("token".to_owned(), TOKEN.to_owned())].into());
    let profile = json!({ "user": 7, "login": RIN });
    let connector = GitHub::at(hub.api().into(), Duration::from_millis(500));
    let service = connector.open("hub", &profile, keys, Arc::new(Nothing));
    let service = service.unwrap();
    let ear = Arc::new(Forgetful::default());
    let listening = tokio::spawn(service.listen(ear.clone()).unwrap());
    eventually("the first look", async || {
        ear.position.lock().unwrap().clone()
    })
    .await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let at = now();
    hub.change(id, |one| one.updated = at);
    hub.notify(id, "assign", at);
    eventually("it is refused", async || {
        ear.refused.lock().unwrap().then_some(())
    })
    .await;
    // The next version of the issue explains itself, but not this.
    let later = at + SignedDuration::from_secs(5);
    hub.comment(id, MIKA, "who takes it?", later);
    hub.change(id, |one| one.updated = later);
    hub.notify(id, "comment", later);
    eventually("both are kept", async || {
        let kept = ear.kept.lock().unwrap();
        (*kept == ["changed", "commented"]).then_some(())
    })
    .await;
    listening.abort();
}

#[tokio::test]
async fn where_more_was_said_than_gate_looks_through_nothing_is_taken_for_what_was_sent() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    for number in 0..1000 {
        hub.comment(id, MIKA, &format!("word {number}"), ago(10));
    }
    hub.comment(id, RIN, "Take 90 g", now());
    let run = run_for_task(&gate, "t1").await;
    let input = at_12(json!({ "text": "Take 90 g" }));
    let request = asked(&gate, &run, to_do("comment.post", input)).await;
    hub.room.lock().unwrap().fault = Some(Fault::Breaks);
    approve(&gate, &request).await;
    until_state(&gate, &request["id"], "unknown").await;
    a_while().await;
    assert_eq!(shown(&gate, &request).await["state"], "unknown");
}

#[tokio::test]
async fn what_is_said_in_the_second_of_a_look_arrives_with_the_next() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    // Still that second, however long the looks in between take.
    let at = now() + SignedDuration::from_secs(5);
    for text in ["who takes it?", "never mind"] {
        hub.comment(id, MIKA, text, at);
        hub.notify(id, "comment", at);
        arrival(&gate, |one| one["text"] == text).await;
    }
    a_while().await;
    assert_eq!(arrivals(&gate).await.len(), 2);
}

#[tokio::test]
async fn a_change_of_somebody_else_is_never_taken_for_gates_own() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.change(id, |one| one.title = "Thin paper".into());
    // Its times have whole seconds, and the two are not to share one.
    hub.room.lock().unwrap().behind = SignedDuration::from_secs(-5);
    let input = at_12(json!({ "assignees": MIKA }));
    done(&gate, "assignees.add", input).await;
    hub.notify(id, "subscribed", now());
    let found = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(found["item"]["title"], "Thin paper");
    assert_eq!(found.get("own"), None);
}

#[tokio::test]
async fn a_change_only_gate_made_is_marked() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let input = at_12(json!({ "assignees": MIKA }));
    let request = done(&gate, "assignees.add", input).await;
    hub.notify(id, "subscribed", now());
    let own = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(own["own"], request["id"]);
}

#[tokio::test]
async fn what_somebody_changes_while_gate_does_is_not_gates_own() {
    // It is read, changed and read back, but for a closing, whose answer shows it.
    for (action, input, times, what) in [
        ("assignees.add", json!({ "assignees": MIKA }), 2, "changed"),
        ("assignees.add", json!({ "assignees": MIKA }), 3, "changed"),
        ("labels.add", json!({ "labels": "bug" }), 3, "changed"),
        ("issue.update", json!({ "text": "90 g" }), 3, "changed"),
        (
            "issue.close",
            json!({ "reason": "completed" }),
            2,
            "changed",
        ),
        ("comment.post", json!({ "text": "90 g" }), 4, "commented"),
    ] {
        let (hub, _desk, gate) = hub().await;
        let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
        let run = run_for_task(&gate, "t1").await;
        let request = asked(&gate, &run, to_do(action, at_12(input))).await;
        let theirs = move |room: &mut Room| {
            let found = room.issues.iter_mut().find(|one| one.id == id).unwrap();
            found.title = "Thin paper".into();
            found.updated = now();
        };
        hub.room.lock().unwrap().meanwhile = Some(("/issues/12".into(), times, Box::new(theirs)));
        approve(&gate, &request).await;
        until_state(&gate, &request["id"], "done").await;
        assert!(hub.room.lock().unwrap().meanwhile.is_none(), "{action}");
        hub.notify(id, "subscribed", now());
        let unmarked = |one: &Value| one["what"] == "changed" && one.get("own").is_none();
        arrival(&gate, unmarked).await;
        if action == "comment.post" || action == "issue.close" {
            let own = arrival(&gate, |one| one["own"] == request["id"]).await;
            assert_eq!(own["what"], what);
        }
    }
}

#[tokio::test]
async fn what_others_did_is_not_gates_own_after_a_restart_either() {
    let (hub, desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.change(id, |one| one.title = "Thin paper".into());
    // Its times have whole seconds, and the two are not to share one.
    hub.room.lock().unwrap().behind = SignedDuration::from_secs(-5);
    let input = at_12(json!({ "assignees": MIKA }));
    done(&gate, "assignees.add", input).await;
    gate.stop().await;
    drop(gate);
    hub.notify(id, "subscribed", now());
    let gate = desk.gate().await;
    let found = arrival(&gate, |one| one["what"] == "changed").await;
    assert_eq!(found.get("own"), None);
}
