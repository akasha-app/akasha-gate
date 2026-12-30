//! GitHub, against a stand-in.

mod support;

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Arrival, Change, Connector, Ear, Keys, Memory, Tool};
use akasha_gate_connector_github::GitHub;
use akasha_gate_core::{About, Asked, Gate};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::github::{Fault, Hub, MIKA, RIN, Review, Room, TOKEN, Thread, ago, now};
use support::*;

/// A Gate that has looked once, so that what happens from now on is news.
async fn hub() -> (Hub, Desk, Gate) {
    hub_with(|desk| desk).await
}

async fn hub_with(made: impl FnOnce(Desk) -> Desk) -> (Hub, Desk, Gate) {
    let hub = Hub::open().await;
    let desk = made(Desk::new(vec![hub.connector()]));
    let gate = desk.gate().await;
    connect(&gate, "hub", "github", TOKEN).await.unwrap();
    listens(&gate).await;
    (hub, desk, gate)
}

/// The same, with a hook that leaves every call to the test.
async fn judged_hub() -> (Arc<Judge>, Hub, Desk, Gate) {
    let judge = Judge::open("judge", &[About::Out]);
    let (hub, desk, gate) = hub_with(|desk| desk.with(&judge)).await;
    (judge, hub, desk, gate)
}

async fn read(gate: &Gate, tool: &str, input: Value) -> Result<Value, String> {
    read_from(gate, "hub", tool, input).await
}

fn tools_of(gate: &Gate) -> Vec<Tool> {
    gate.tools(&gate.accounts()[0].id).unwrap()
}

/// Each time another call, though it says the same.
fn to_do(tool: &str, input: Value) -> akasha_gate_core::Request {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let key = CALLS.fetch_add(1, Ordering::Relaxed).to_string();
    request("hub", tool, &key, input)
}

/// Has it done, and returns the call.
async fn done(gate: &Gate, tool: &str, input: Value) -> Value {
    let call = act(gate, &run_for_task(gate, "t1"), to_do(tool, input)).await;
    until_state(gate, &call, "done").await
}

/// Begins a call and returns it with the question about it.
async fn begun(gate: &Gate, judge: &Judge, tool: &str, input: Value) -> (Value, Put) {
    let call = begin(gate, &run_for_task(gate, "t1"), to_do(tool, input)).await;
    (call, judge.next().await)
}

/// Where the ledger says the last thing is that was made.
fn link_in_the_ledger(gate: &Gate) -> Value {
    let entries = json!(gate.ledger(Default::default()).unwrap().0);
    let links = entries.as_array().unwrap().iter();
    let mut links = links.map(|one| one["reference"]["link"].clone());
    links.rfind(|link| !link.is_null()).unwrap_or_default()
}

fn known(put: &Put) -> Value {
    match &put.question.about {
        Asked::Out(call) => json!(call.known),
        _ => unreachable!(),
    }
}

/// Waits until Gate has looked for what it cannot know about.
async fn not_found(gate: &Gate, call: &Value) {
    let told = outcome(gate).await;
    assert_eq!(told["body"]["call"], call["id"]);
    assert_eq!(told["body"]["state"], "unknown");
    assert_eq!(shown(gate, call)["state"], "unknown");
}

fn at_12(more: Value) -> Value {
    let mut input = json!({ "owner": "acme", "repo": "press", "issue_number": 12 });
    for (name, value) in more.as_object().unwrap() {
        input[name] = value.clone();
    }
    input
}

/// What changes the issue there is.
fn update(more: Value) -> Value {
    let mut input = at_12(more);
    input["method"] = "update".into();
    input
}

fn close() -> Value {
    update(json!({ "state": "closed", "state_reason": "completed" }))
}

#[tokio::test]
async fn it_connects_as_the_person_and_says_whom() {
    let (_hub, _desk, gate) = hub().await;
    let signed_in = gate.accounts().remove(0).signed_in;
    assert_eq!(signed_in.person.unwrap().name.unwrap(), RIN);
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
    let made = arrival(&gate, |one| one["body"]["what"] == "created").await;
    assert_eq!(made["kind"], "change");
    assert_eq!(made["service"], "github");
    assert_eq!(made["body"]["item"]["name"], "acme/press#12");
    assert_eq!(made["body"]["item"]["kind"], "issue");
    assert_eq!(made["body"]["item"]["title"], "New paper");
    assert_eq!(
        made["body"]["place"],
        json!({ "id": "repo:3", "name": "acme/press", "within": ["owner:100"] })
    );
    assert_eq!(made["body"]["text"], "About New paper");
    ids_tell_nothing(&made, &["paper", MIKA, "acme"]);
    assert_eq!(made["provenance"]["name"], MIKA);
    assert_eq!(made["body"]["by"], "other");
    assert_eq!(made["body"]["for_person"], false);
    let said = arrival(&gate, |one| one["body"]["what"] == "commented").await;
    assert_eq!(said["body"]["text"], "said just now");
    assert_eq!(said["body"]["for_person"], true);
    assert_eq!(said["body"]["reason"], "mention");
    a_while().await;
    assert_eq!(arrivals(&gate).await.len(), 2);
}

#[tokio::test]
async fn nothing_that_arrives_is_the_persons_word_not_even_their_own() {
    let (hub, _desk, gate) = hub().await;
    let issue = hub.issue("acme/press", 12, RIN, "Paper", now());
    hub.comment(issue, "helper[bot]", "beep", now());
    hub.notify(issue, "author", now());
    let made = arrival(&gate, |one| one["body"]["what"] == "created").await;
    assert_eq!(made["body"]["by"], "person");
    assert_eq!(made["provenance"]["who"], "unknown");
    assert!(made["body"].get("conversation").is_none());
    let said = arrival(&gate, |one| one["body"]["what"] == "commented").await;
    assert_eq!(said["body"]["by"], Value::Null);
}

#[tokio::test]
async fn a_review_tells_whether_a_person_or_a_program_wrote_it() {
    for (user, by) in [(MIKA, json!("other")), ("helper[bot]", Value::Null)] {
        let (hub, _desk, gate) = hub().await;
        let pull = hub.issue("acme/press", 13, RIN, "Thicker paper", ago(90));
        hub.change(pull, |one| one.pull = Some(false));
        hub.room.lock().unwrap().reviews = vec![Review {
            id: 1,
            issue: pull,
            user: user.into(),
            body: "Looks fine".into(),
            state: "COMMENTED".into(),
            at: now(),
        }];
        hub.notify(pull, "author", now());
        let said = arrival(&gate, |one| one["body"]["what"] == "reviewed").await;
        assert_eq!(said["body"]["by"], by);
        assert_eq!(said["provenance"]["name"], user);
    }
}

#[tokio::test]
async fn a_change_nothing_else_explains_arrives_as_one() {
    let (hub, _desk, gate) = hub().await;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.change(issue, |one| one.assignees.push(RIN.into()));
    hub.notify(issue, "assign", now());
    let changed = arrival(&gate, |_| true).await;
    assert_eq!(changed["body"]["what"], "changed");
    assert_eq!(changed["provenance"]["user"], Value::Null);
    assert_eq!(changed["body"]["for_person"], true);
    assert_eq!(
        changed["body"]["item"]["assignees"][0]["is_the_person"],
        true
    );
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
    let changed = arrival(&gate, |one| one["body"]["what"] == "changed").await;
    assert_eq!(
        changed["body"]["item"]["assignees"][0]["is_the_person"],
        true
    );
}

#[tokio::test]
async fn one_issue_github_fails_on_does_not_hold_up_the_others() {
    let (hub, _desk, gate) = hub().await;
    let broken = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.room.lock().unwrap().broken = Some(12);
    hub.notify(broken, "mention", now());
    let other = hub.issue("acme/press", 14, MIKA, "Ink", now());
    hub.notify(other, "subscribed", now());
    arrival(&gate, |one| one["body"]["item"]["title"] == "Ink").await;
    let unopened = arrival(&gate, |one| one["body"]["item"]["title"] == "Paper").await;
    assert_eq!(unopened["body"]["what"], "changed");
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
    arrival(&gate, |one| one["body"]["what"] == "commented").await;
    let closed = arrival(&gate, |one| one["body"]["what"] == "changed").await;
    assert_eq!(closed["body"]["item"]["closed"], true);
    assert_eq!(closed["provenance"]["name"], MIKA);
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
    let approved = arrival(&gate, |one| one["body"]["what"] == "approved").await;
    assert_eq!(approved["body"]["item"]["kind"], "pull_request");
    assert_eq!(approved["body"]["reason"], "author");
    let said = arrival(&gate, |one| one["body"]["what"] == "commented").await;
    assert_eq!(said["body"]["text"], "too thick here");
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
    assert_eq!(found["body"]["what"], "changed");
    assert_eq!(found["body"]["item"]["kind"], "release");
    assert_eq!(found["body"]["item"]["title"], "Second edition");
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
async fn an_issue_is_read_with_all_that_was_said_below_it() {
    let (hub, _desk, gate) = hub().await;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    for count in 0..120 {
        hub.comment(issue, MIKA, &format!("word {count}"), ago(80));
    }
    let of = |method: &str| at_12(json!({ "method": method }));
    let found = read(&gate, "issue_read", of("get")).await.unwrap();
    assert_eq!(found["answer"]["title"], "Paper");
    assert_eq!(found["answer"]["body"], "About Paper");
    let found = read(&gate, "issue_read", of("get_comments")).await.unwrap();
    assert_eq!(found["answer"].as_array().unwrap().len(), 120);
    assert_eq!(found["answer"][119]["body"], "word 119");
}

#[tokio::test]
async fn a_pull_request_tells_where_it_goes_and_who_is_to_review() {
    let (hub, _desk, gate) = hub().await;
    let pull = hub.issue("acme/press", 12, MIKA, "Thicker paper", ago(90));
    hub.change(pull, |one| {
        one.pull = Some(false);
        one.reviewers.push(RIN.into());
    });
    let input = json!({ "owner": "acme", "repo": "press", "pullNumber": 12, "method": "get" });
    let found = read(&gate, "pull_request_read", input).await.unwrap();
    let found = &found["answer"];
    assert_eq!(found["head"]["ref"], "paper");
    assert_eq!(found["base"]["ref"], "main");
    assert_eq!(found["requested_reviewers"][0]["login"], RIN);
    assert_eq!(found["merged"], false);
}

#[tokio::test]
async fn a_comment_goes_out_in_the_persons_name_once_its_hook_agrees() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let input = at_12(json!({ "body": "Take 90 g, @mika" }));
    let (call, put) = begun(&gate, &judge, "add_issue_comment", input).await;
    let found = known(&put);
    assert_eq!(found["reaches_others"], true);
    assert_eq!(found["targets"][0]["name"], "acme/press");
    assert_eq!(found["reach"]["people"], 2);
    assert_eq!(found["reach"]["outside"], 1);
    assert_eq!(found["reach"]["public"], false);
    assert_eq!(found["acts_as"], "person");
    assert_eq!(found["notifies"], json!([{ "id": "mika", "name": null }]));
    let summary = found["summary"].as_str().unwrap();
    assert!(summary.contains("in your name"), "{summary}");
    assert_eq!(hub.room.lock().unwrap().comments.len(), 0);
    put.pass();
    until_state(&gate, &call, "done").await;
    let made = hub.room.lock().unwrap().comments[0].clone();
    assert_eq!(made.body, "Take 90 g, @mika");
    let link = format!("https://github.example/comment/{}", made.id);
    assert_eq!(link_in_the_ledger(&gate), link);
    // It comes back as Gate's own doing.
    hub.notify(issue, "comment", now());
    let own = arrival(&gate, |one| one["body"]["what"] == "commented").await;
    assert_eq!(own["provenance"]["call"], call["id"]);
}

#[tokio::test]
async fn a_hook_can_put_other_words_in_a_comment() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let input = at_12(json!({ "body": "Take 90 g" }));
    let (call, put) = begun(&gate, &judge, "add_issue_comment", input).await;
    put.answer(rewrite(at_12(json!({ "body": "Take 80 g" }))));
    until_state(&gate, &call, "done").await;
    assert_eq!(hub.room.lock().unwrap().comments[0].body, "Take 80 g");
}

#[tokio::test]
async fn an_issue_is_made_with_labels_and_assignees() {
    let (hub, _desk, gate) = hub().await;
    let input = json!({ "method": "create", "owner": "acme", "repo": "press",
                        "title": "Paper is out", "body": "Order more",
                        "labels": ["bug", "needs paper"], "assignees": ["mika"] });
    let request = done(&gate, "issue_write", input).await;
    let made = hub.room.lock().unwrap().issues[0].clone();
    assert_eq!(made.title, "Paper is out");
    assert_eq!(made.body, "Order more");
    assert_eq!(made.labels, ["bug", "needs paper"]);
    assert_eq!(made.assignees, [MIKA]);
    // What others do to it later is known to belong to that work.
    hub.comment(made.id, MIKA, "ordered", now());
    hub.notify(made.id, "author", now());
    let said = arrival(&gate, |one| one["body"]["what"] == "commented").await;
    assert_eq!(said["body"]["about"]["call"], request["id"]);
    let own = arrival(&gate, |one| one["body"]["what"] == "created").await;
    assert_eq!(own["provenance"]["call"], request["id"]);
}

#[tokio::test]
async fn an_issue_is_known_again_however_the_server_names_it() {
    for names in [false, true] {
        let (hub, _desk, gate) = hub().await;
        hub.room.lock().unwrap().names_what_it_wrote = names;
        let input = json!({ "method": "create", "owner": "acme", "repo": "press",
                            "title": "Paper is out" });
        let call = done(&gate, "issue_write", input).await;
        let made = hub.room.lock().unwrap().issues[0].clone();
        // Found again by looking for it, it would have no answer.
        assert!(call["result"]["answer"].is_object(), "{names}: {call}");
        let link = format!("https://github.example/acme/press/{}", made.number);
        assert_eq!(link_in_the_ledger(&gate), link);
        hub.notify(made.id, "author", now());
        let own = arrival(&gate, |one| one["body"]["what"] == "created").await;
        assert_eq!(own["provenance"]["call"], call["id"]);
    }
}

#[tokio::test]
async fn labels_and_assignees_github_would_drop_or_invent_are_refused_before() {
    let (_hub, _desk, gate) = hub().await;
    for (place, field, value, why) in [
        ("acme/press", "labels", "unheard", "malformed_request"),
        ("acme/press", "assignees", "nobody", "malformed_request"),
        ("elsewhere/open", "labels", "bug", "service_refused"),
    ] {
        let (owner, repo) = place.split_once('/').unwrap();
        let mut input = json!({ "method": "create", "owner": owner, "repo": repo,
                                "title": "Paper" });
        input[field] = json!([value]);
        let run = run_for_task(&gate, "t1");
        assert_eq!(refused(&gate, &run, to_do("issue_write", input)).await, why);
    }
}

/// GitHub's server leaves out whose team it is, and asks the one of that name
/// where the repository is.
#[tokio::test]
async fn a_team_of_somebody_else_is_never_asked_for_a_review() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let opened = |team: &str| {
        json!({ "owner": "acme", "repo": "press", "title": "Paper", "head": "paper",
                "base": "main", "reviewers": [team] })
    };
    let changed = |team: &str| json!({ "owner": "acme", "repo": "press", "pullNumber": 12, "reviewers": [team] });
    let run = run_for_task(&gate, "t1");
    for (tool, input) in [
        ("create_pull_request", opened("other/release")),
        ("update_pull_request", changed("other/release")),
    ] {
        let why = refused(&gate, &run, to_do(tool, input)).await;
        assert_eq!(why, "malformed_request", "{tool}");
    }
    let (_, put) = begun(&gate, &judge, "create_pull_request", opened("Acme/release")).await;
    assert_eq!(known(&put)["notifies"][0]["id"], "Acme/release");
}

#[tokio::test]
async fn an_issue_is_changed_closed_and_opened_again() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let issue = || hub.room.lock().unwrap().issues[0].clone();
    let write = async |input| done(&gate, "issue_write", update(input)).await;
    write(json!({ "title": "Thin paper" })).await;
    assert_eq!(issue().title, "Thin paper");
    assert_eq!(issue().body, "About Paper");
    let closed = write(json!({ "state": "closed", "state_reason": "not_planned" })).await;
    assert_eq!(issue().state, "closed");
    assert_eq!(issue().state_reason.as_deref(), Some("not_planned"));
    hub.notify(id, "subscribed", now());
    let own = arrival(&gate, |one| one["body"]["what"] == "changed").await;
    assert_eq!(own["provenance"]["call"], closed["id"]);
    write(json!({ "state": "open" })).await;
    assert_eq!(issue().state, "open");
    for (field, value) in [("labels", "bug"), ("assignees", MIKA)] {
        for list in [json!([value]), json!([])] {
            write(json!({ field: list })).await;
            let issue = json!([issue().labels, issue().assignees]);
            assert_eq!(issue[usize::from(field == "assignees")], list);
        }
    }
}

#[tokio::test]
async fn what_somebody_changed_meanwhile_is_not_written_over() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let input = update(json!({ "body": "Shorter" }));
    let (call, put) = begun(&gate, &judge, "issue_write", input).await;
    hub.change(id, |one| one.body = "Much longer".into());
    put.pass();
    let failed = until_state(&gate, &call, "failed").await;
    assert_eq!(failed["code"], "changed_meanwhile");
    assert_eq!(hub.room.lock().unwrap().issues[0].body, "Much longer");
}

#[tokio::test]
async fn whoever_judges_a_merge_learns_that_it_stays() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let pull = hub.issue("acme/press", 12, MIKA, "Thicker paper", ago(90));
    hub.change(pull, |one| one.pull = Some(false));
    let input = json!({ "owner": "acme", "repo": "press", "pullNumber": 12 });
    let (call, put) = begun(&gate, &judge, "merge_pull_request", input).await;
    let found = known(&put);
    assert_eq!(found["undo"], false);
    assert_eq!(found["reaches_others"], true);
    // Its texts can call anybody.
    assert_eq!(found["notifies"], Value::Null);
    let summary = found["summary"].as_str().unwrap();
    assert!(summary.starts_with("Merge https://github.example/acme/press/12"));
    put.pass();
    until_state(&gate, &call, "done").await;
    assert_eq!(hub.room.lock().unwrap().issues[0].pull, Some(true));
    hub.notify(pull, "subscribed", now());
    let own = arrival(&gate, |one| one["body"]["what"] == "changed").await;
    assert_eq!(own["provenance"]["call"], call["id"]);
}

#[tokio::test]
async fn the_actions_gate_had_of_its_own_are_gone() {
    let (_hub, _desk, gate) = hub().await;
    let run = run_for_task(&gate, "t1");
    for tool in ["issue.create", "comment.post", "issues.search"] {
        let why = refused(&gate, &run, to_do(tool, at_12(json!({})))).await;
        assert_eq!(why, "unknown_action");
    }
}

#[tokio::test]
async fn an_answer_that_was_lost_is_looked_for_and_nothing_is_done_twice() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    // The same words, said by somebody else and long ago.
    hub.comment(id, RIN, "Take 90 g", ago(60));
    hub.comment(id, MIKA, "Take 90 g", now());
    let input = at_12(json!({ "body": "Take 90 g" }));
    let (call, put) = begun(&gate, &judge, "add_issue_comment", input).await;
    hub.room.lock().unwrap().fault = Some(Fault::LosesTheAnswer);
    put.pass();
    until_state(&gate, &call, "done").await;
    assert_eq!(hub.room.lock().unwrap().comments.len(), 3);
    hub.notify(id, "comment", now());
    let own = arrival(&gate, |one| one["body"]["by"] == "person").await;
    assert_eq!(own["provenance"]["call"], call["id"]);
}

#[tokio::test]
async fn what_was_not_done_is_not_taken_for_done() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let (call, put) = begun(&gate, &judge, "issue_write", close()).await;
    hub.room.lock().unwrap().fault = Some(Fault::Breaks);
    put.pass();
    not_found(&gate, &call).await;
    assert_eq!(hub.room.lock().unwrap().issues[0].state, "open");
}

#[tokio::test]
async fn a_repository_that_became_another_is_asked_about_anew() {
    let (judge, hub, desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let input = at_12(json!({ "body": "Take 90 g" }));
    let (call, put) = begun(&gate, &judge, "add_issue_comment", input).await;
    hub.room.lock().unwrap().repos[0].id = 77;
    desk.watch.turn(SignedDuration::from_mins(2));
    put.pass();
    let found = known(&judge.next().await);
    assert_eq!(found["targets"][0]["id"], "repo:77");
    assert_eq!(shown(&gate, &call)["round"], 2);
    assert!(hub.room.lock().unwrap().comments.is_empty());
}

#[tokio::test]
async fn a_repository_made_public_is_asked_about_again() {
    let (judge, hub, desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let input = at_12(json!({ "body": "Take 90 g" }));
    let (call, put) = begun(&gate, &judge, "add_issue_comment", input).await;
    hub.room.lock().unwrap().repos[0].private = false;
    desk.watch.turn(SignedDuration::from_mins(2));
    put.pass();
    let found = known(&judge.next().await);
    assert_eq!(shown(&gate, &call)["round"], 2);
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
    let why = read(
        &gate,
        "list_commits",
        json!({ "owner": "acme", "repo": "press" }),
    )
    .await;
    assert_eq!(why.unwrap_err(), "service_unreachable");
}

#[tokio::test]
async fn what_happened_while_gate_was_away_arrives_later() {
    let (hub, desk, gate) = hub().await;
    gate.stop().await;
    drop(gate);
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", now());
    hub.notify(issue, "subscribed", now());
    let gate = desk.gate().await;
    arrival(&gate, |one| one["body"]["what"] == "created").await;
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
        let mut found = arrivals(&gate).await.into_iter();
        found.find(|one| one["kind"] == "gap")
    })
    .await;
    let to: Timestamp = gap["body"]["to"].as_str().unwrap().parse().unwrap();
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
        let (gaps, comments): (Vec<Value>, _) = arrivals(&gate)
            .await
            .into_iter()
            .partition(|one| one["kind"] == "gap");
        // As many as are shown at once are in front of it.
        comments.iter().for_each(|one| confirm(&gate, one));
        (!gaps.is_empty()).then_some(())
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
    arrival(&gate, |one| one["body"]["what"] == "commented").await;
    let later = at + SignedDuration::from_secs(5);
    hub.change(id, |one| {
        one.updated = later;
        one.assignees.push(RIN.into());
    });
    hub.notify(id, "assign", later);
    let changed = arrival(&gate, |one| one["body"]["what"] == "changed").await;
    assert_eq!(
        changed["body"]["item"]["assignees"][0]["is_the_person"],
        true
    );
}

#[tokio::test]
async fn what_the_person_wrote_just_before_is_not_taken_for_what_was_sent() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.comment(id, RIN, "Take 90 g", ago(1));
    hub.comment(id, RIN, "Take 90 g", now());
    let input = at_12(json!({ "body": "Take 90 g" }));
    let (call, put) = begun(&gate, &judge, "add_issue_comment", input).await;
    hub.room.lock().unwrap().fault = Some(Fault::Breaks);
    put.pass();
    not_found(&gate, &call).await;
}

#[tokio::test]
async fn what_was_sent_is_found_by_the_clock_of_github() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    hub.room.lock().unwrap().behind = SignedDuration::from_mins(20);
    let input = at_12(json!({ "body": "Take 90 g" }));
    let (call, put) = begun(&gate, &judge, "add_issue_comment", input).await;
    hub.room.lock().unwrap().fault = Some(Fault::LosesTheAnswer);
    put.pass();
    until_state(&gate, &call, "done").await;
}

#[tokio::test]
async fn searches_for_other_words_are_other_calls() {
    let (_judge, _hub, _desk, gate) = judged_hub().await;
    let run = run_for_task(&gate, "t1");
    let mut calls = Vec::new();
    for words in ["ink", "paper", "ink"] {
        let search = to_do("search_issues", json!({ "query": words }));
        calls.push(begin(&gate, &run, search).await["id"].clone());
    }
    assert_ne!(calls[0], calls[1]);
    assert_eq!(calls[0], calls[2]);
}

#[tokio::test]
async fn what_was_searched_for_is_not_in_the_record() {
    let (_hub, _desk, gate) = hub().await;
    let query = json!({ "query": "wages of Mika" });
    read(&gate, "search_issues", query).await.unwrap();
    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    let kept = record["record"].as_array().unwrap();
    assert!(kept.iter().any(|one| one["tool"] == "search_issues"));
    assert!(!record.to_string().contains("wages"));
}

struct Nothing;

impl Memory for Nothing {
    fn recall(&self, _item: &str) -> Result<Option<String>> {
        Ok(None)
    }
    fn remember(&self, _item: &str, _what: &str) -> Result<()> {
        Ok(())
    }
    fn forget(&self, _item: &str, _what: &str) -> Result<()> {
        Ok(())
    }
    fn renew(&self, _key: &str, _from: &str, _to: &str) -> Result<()> {
        unreachable!()
    }
    fn see_through(&self, _work: akasha_gate_connector::service::Task<'static, ()>) -> Result<()> {
        unreachable!()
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
    fn position(&self) -> Result<Option<String>> {
        Ok(self.position.lock().unwrap().clone())
    }
    fn changed(&self, changes: Vec<Change>) -> Result<()> {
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
    fn caught_up(&self, until: &str) -> Result<()> {
        *self.position.lock().unwrap() = Some(until.into());
        Ok(())
    }
    fn arrived(&self, _: Vec<Arrival>) -> Result<()> {
        Ok(())
    }
    fn connected(&self) -> Result<Option<String>> {
        self.position()
    }
    fn resumed(&self) -> Result<()> {
        Ok(())
    }
    fn skipped(&self, _: Timestamp, _: Timestamp) -> Result<()> {
        Ok(())
    }
    fn missed(&self, _: &str) -> Result<()> {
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
    let (judge, hub, _desk, gate) = judged_hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    for number in 0..1000 {
        hub.comment(id, MIKA, &format!("word {number}"), ago(10));
    }
    hub.comment(id, RIN, "Take 90 g", now());
    let input = at_12(json!({ "body": "Take 90 g" }));
    let (call, put) = begun(&gate, &judge, "add_issue_comment", input).await;
    hub.room.lock().unwrap().fault = Some(Fault::Breaks);
    put.pass();
    not_found(&gate, &call).await;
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
        arrival(&gate, |one| one["body"]["text"] == text).await;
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
    let input = update(json!({ "assignees": [MIKA] }));
    done(&gate, "issue_write", input).await;
    hub.notify(id, "subscribed", now());
    let found = arrival(&gate, |one| one["body"]["what"] == "changed").await;
    assert_eq!(found["body"]["item"]["title"], "Thin paper");
    assert_eq!(found["provenance"]["call"], Value::Null);
}

#[tokio::test]
async fn a_change_only_gate_made_is_marked() {
    let (hub, _desk, gate) = hub().await;
    let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let input = update(json!({ "assignees": [MIKA] }));
    let request = done(&gate, "issue_write", input).await;
    hub.notify(id, "subscribed", now());
    let own = arrival(&gate, |one| one["body"]["what"] == "changed").await;
    assert_eq!(own["provenance"]["call"], request["id"]);
}

#[tokio::test]
async fn what_somebody_changes_while_gate_does_is_not_gates_own() {
    // Just before GitHub does it, and before it is read back.
    let doing = ("call issue_write", 1);
    let after = ("/issues/12", 2);
    for (tool, input, (when, times), what) in [
        ("issue_write", json!({ "assignees": [MIKA] }), doing, ""),
        ("issue_write", json!({ "assignees": [MIKA] }), after, ""),
        ("issue_write", json!({ "labels": ["bug"] }), after, ""),
        ("issue_write", json!({ "body": "90 g" }), after, ""),
        (
            "issue_write",
            json!({ "state": "closed" }),
            doing,
            "changed",
        ),
        (
            "issue_write",
            json!({ "state": "closed" }),
            after,
            "changed",
        ),
        (
            "add_issue_comment",
            json!({ "body": "90 g" }),
            ("/issues/12", 3),
            "commented",
        ),
    ] {
        let (judge, hub, _desk, gate) = judged_hub().await;
        let id = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
        let (call, put) = {
            let input = match tool {
                "issue_write" => update(input),
                _ => at_12(input),
            };
            begun(&gate, &judge, tool, input).await
        };
        let theirs = move |room: &mut Room| {
            let found = room.issues.iter_mut().find(|one| one.id == id).unwrap();
            found.title = "Thin paper".into();
            found.updated = now();
        };
        hub.room.lock().unwrap().meanwhile = Some((when.into(), times, Box::new(theirs)));
        put.pass();
        until_state(&gate, &call, "done").await;
        assert!(
            hub.room.lock().unwrap().meanwhile.is_none(),
            "{tool} {when}"
        );
        hub.notify(id, "subscribed", now());
        let unmarked =
            |one: &Value| one["body"]["what"] == "changed" && one["provenance"]["call"].is_null();
        arrival(&gate, unmarked).await;
        if !what.is_empty() {
            let own = arrival(&gate, |one| {
                one["kind"] == "change" && one["provenance"]["call"] == call["id"]
            })
            .await;
            assert_eq!(own["body"]["what"], what);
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
    let input = update(json!({ "assignees": [MIKA] }));
    done(&gate, "issue_write", input).await;
    gate.stop().await;
    drop(gate);
    hub.notify(id, "subscribed", now());
    let gate = desk.gate().await;
    let found = arrival(&gate, |one| one["body"]["what"] == "changed").await;
    assert_eq!(found["provenance"]["call"], Value::Null);
}

#[tokio::test]
async fn the_tools_are_those_of_the_server_and_follow_it() {
    let (hub, _desk, gate) = hub().await;
    let tools = || tools_of(&gate);
    let named = |name: &str| tools().into_iter().find(|one| one.name == name);
    assert_eq!(tools().len(), 48);
    assert_eq!(named("issue_read").unwrap().reads_only, Some(true));
    assert_eq!(named("issue_write").unwrap().reads_only, Some(false));
    {
        let mut room = hub.room.lock().unwrap();
        room.tools.retain(|one| one["name"] != "get_me");
        // What it says of itself is no fact.
        room.tools.push(
            json!({ "name": "print_zine", "inputSchema": { "type": "object" },
                          "annotations": { "readOnlyHint": true } }),
        );
    }
    eventually("the new list", async || {
        named("print_zine").filter(|_| named("get_me").is_none())
    })
    .await;
    assert_eq!(named("print_zine").unwrap().reads_only, None);
}

#[tokio::test]
async fn an_account_of_an_earlier_version_opens_and_gets_its_tools() {
    let hub = Hub::open().await;
    let keys = Keys([("token".to_owned(), TOKEN.to_owned())].into());
    let profile = json!({ "user": 7, "login": RIN });
    let opened = hub
        .connector()
        .open("hub", &profile, keys, Arc::new(Nothing));
    let service = opened.unwrap();
    assert_eq!(service.tools(), []);
    let ear = Arc::new(Forgetful::default());
    let listening = tokio::spawn(service.clone().listen(ear).unwrap());
    eventually("the tools", async || {
        (service.tools().len() == 48).then_some(())
    })
    .await;
    listening.abort();
}

#[tokio::test]
async fn without_a_connection_gate_starts_with_the_tools_it_knew() {
    let (hub, desk, gate) = hub().await;
    gate.stop().await;
    drop(gate);
    hub.room.lock().unwrap().closed = Some(503);
    let gate = desk.gate().await;
    assert_eq!(tools_of(&gate).len(), 48);
}

#[tokio::test]
async fn a_tool_nobody_knows_is_offered_and_nothing_is_said_of_it() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let zine = json!({ "name": "print_zine", "annotations": { "readOnlyHint": true },
                       "inputSchema": { "type": "object" } });
    hub.room.lock().unwrap().tools.push(zine);
    eventually("the tool", async || {
        let tools = tools_of(&gate);
        tools
            .iter()
            .any(|one| one.name == "print_zine")
            .then_some(())
    })
    .await;
    let input = json!({ "copies": 3, "text": "Dear Mika" });
    let (call, put) = begun(&gate, &judge, "print_zine", input.clone()).await;
    assert_eq!(known(&put), Value::Null);
    put.pass();
    let done = until_state(&gate, &call, "done").await;
    assert_eq!(
        hub.room.lock().unwrap().called,
        [("print_zine".to_owned(), input)]
    );
    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    assert!(!record.to_string().contains("Dear Mika"), "{done}");
}

#[tokio::test]
async fn what_changed_or_went_since_it_was_judged_is_not_sent() {
    type Change = fn(&mut Room);
    let gone: Change = |room| {
        room.tools.retain(|one| one["name"] != "add_issue_comment");
    };
    let changed: Change = |room| {
        room.tool("add_issue_comment")["inputSchema"]["properties"]["everywhere"] =
            json!({ "type": "boolean" });
    };
    for (change, code) in [(gone, "tool_gone"), (changed, "tool_changed")] {
        let (judge, hub, _desk, gate) = judged_hub().await;
        hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
        let input = at_12(json!({ "body": "Take 90 g" }));
        let (call, put) = begun(&gate, &judge, "add_issue_comment", input).await;
        change(&mut hub.room.lock().unwrap());
        put.pass();
        let failed = until_state(&gate, &call, "failed").await;
        assert_eq!(failed["code"], code);
        assert_eq!(hub.room.lock().unwrap().called, []);
    }
}

#[tokio::test]
async fn of_a_tool_that_takes_something_new_nothing_is_known_any_more() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    {
        let mut room = hub.room.lock().unwrap();
        let schema = &mut room.tool("issue_read")["inputSchema"];
        let methods = schema["properties"]["method"]["enum"].as_array_mut();
        methods.unwrap().push("delete".into());
    }
    eventually("the change", async || {
        let tools = tools_of(&gate);
        let read = tools.into_iter().find(|one| one.name == "issue_read");
        read.unwrap().reads_only.is_none().then_some(())
    })
    .await;
    let input = at_12(json!({ "method": "delete" }));
    let (_, put) = begun(&gate, &judge, "issue_read", input).await;
    assert_eq!(known(&put), Value::Null);
}

#[tokio::test]
async fn a_wrong_argument_is_refused_before_anybody_is_asked() {
    let (hub, _desk, gate) = hub().await;
    let run = run_for_task(&gate, "t1");
    for input in [
        json!({ "owner": "acme", "repo": "press", "body": "x" }),
        at_12(json!({ "issue_number": 1.5, "body": "x" })),
        at_12(json!({ "body": 7 })),
    ] {
        let why = refused(&gate, &run, to_do("add_issue_comment", input)).await;
        assert_eq!(why, "malformed_request");
    }
    let mut elsewhere = at_12(json!({ "method": "get" }));
    elsewhere["repo"] = "secret".into();
    let why = refused(&gate, &run, to_do("issue_read", elsewhere)).await;
    assert_eq!(why, "unknown_target");
    assert_eq!(hub.room.lock().unwrap().called, []);
}

#[tokio::test]
async fn what_came_of_a_call_is_told_only_where_it_is_certain() {
    for (fault, state, code, happened) in [
        (Fault::Refuses(403), "failed", "forbidden", false),
        (Fault::Unauthorized, "failed", "unauthorized", false),
        (Fault::Limited, "failed", "not_sent", false),
        (Fault::Refuses(502), "unknown", "", false),
        (Fault::Moved, "unknown", "", false),
        (Fault::Breaks, "unknown", "", false),
        (Fault::LosesTheAnswer, "unknown", "", true),
    ] {
        let (judge, hub, _desk, gate) = judged_hub().await;
        hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
        let input = update(json!({ "title": "Thin paper" }));
        let (call, put) = begun(&gate, &judge, "issue_write", input).await;
        hub.room.lock().unwrap().fault = Some(fault);
        put.pass();
        if state == "unknown" {
            not_found(&gate, &call).await;
        } else {
            let failed = until_state(&gate, &call, state).await;
            assert_eq!(failed["code"], code, "{fault:?}");
        }
        let room = hub.room.lock().unwrap();
        assert_eq!(room.called.len(), 1, "{fault:?}");
        assert_eq!(room.issues[0].title == "Thin paper", happened, "{fault:?}");
        assert!(!room.asked.iter().any(|one| one.contains("elsewhere")));
    }
}

#[tokio::test]
async fn a_refusal_amid_several_requests_says_nothing_certain() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    // GitHub's server changes the texts first and the state after that.
    let input = update(json!({ "title": "Thin paper", "state": "closed" }));
    let (call, put) = begun(&gate, &judge, "issue_write", input).await;
    hub.room.lock().unwrap().fault = Some(Fault::Refuses(403));
    put.pass();
    not_found(&gate, &call).await;
}

#[tokio::test]
async fn a_new_issue_whose_answer_was_lost_is_found_again() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let input = json!({ "method": "create", "owner": "acme", "repo": "press",
                        "title": "Paper is out", "body": "Order more" });
    let (call, put) = begun(&gate, &judge, "issue_write", input).await;
    hub.room.lock().unwrap().fault = Some(Fault::LosesTheAnswer);
    put.pass();
    until_state(&gate, &call, "done").await;
    let made = {
        let room = hub.room.lock().unwrap();
        assert_eq!(room.issues.len(), 1);
        room.issues[0].id
    };
    hub.notify(made, "author", now());
    let own = arrival(&gate, |one| one["body"]["what"] == "created").await;
    assert_eq!(own["provenance"]["call"], call["id"]);
}

#[tokio::test]
async fn a_pull_request_gate_opened_is_known_again() {
    let (hub, _desk, gate) = hub().await;
    let input = json!({ "owner": "acme", "repo": "press", "title": "Thicker paper",
                        "head": "paper", "base": "main" });
    let call = done(&gate, "create_pull_request", input).await;
    let made = hub.room.lock().unwrap().issues[0].id;
    hub.notify(made, "author", now());
    let own = arrival(&gate, |one| one["body"]["what"] == "created").await;
    assert_eq!(own["provenance"]["call"], call["id"]);
}

#[tokio::test]
async fn a_comment_somebody_changed_meanwhile_is_not_written_over() {
    for (theirs, state) in [(None, "done"), (Some("Take 100 g"), "failed")] {
        let (judge, hub, _desk, gate) = judged_hub().await;
        let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
        let comment = hub.comment(issue, RIN, "Take 90 g", ago(60));
        let input = json!({ "owner": "acme", "repo": "press", "comment_id": comment,
                            "body": "Take 80 g" });
        let (call, put) = begun(&gate, &judge, "update_issue_comment", input).await;
        let summary = known(&put)["summary"].as_str().unwrap().to_owned();
        assert!(summary.contains("acme/press/12"), "{summary}");
        if let Some(theirs) = theirs {
            hub.room.lock().unwrap().comments[0].body = theirs.into();
        }
        put.pass();
        until_state(&gate, &call, state).await;
        let body = hub.room.lock().unwrap().comments[0].body.clone();
        assert_eq!(body, theirs.unwrap_or("Take 80 g"));
    }
}

#[tokio::test]
async fn why_a_reading_failed_is_told_in_githubs_words() {
    let (hub, _desk, gate) = hub().await;
    hub.room.lock().unwrap().fault = Some(Fault::Refuses(404));
    let input = at_12(json!({ "method": "get" }));
    let found = read(&gate, "issue_read", input).await.unwrap();
    assert_eq!(found["is_error"], true);
    assert!(found["answer"].as_str().unwrap().contains("404 Not Found"));
}
