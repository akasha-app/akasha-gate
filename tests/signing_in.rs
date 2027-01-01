//! Connecting GitHub with an app the person registered, against the stand-in
//! for it.

mod support;

use akasha_gate_connector::service::{Begun, Connector, Keys, Returned};
use akasha_gate_core::Gate;
use jiff::SignedDuration;
use serde_json::{Value, json};
use std::time::Duration;
use support::github::{CLIENT_ID, CLIENT_SECRET, Fault, Hub, MIKA, RIN, Room, TOKEN, ago};
use support::*;

const BACK: &str = "http://localhost:4174/github";

async fn empty_hub() -> (Hub, Desk, Gate) {
    let hub = Hub::open().await;
    let desk = Desk::new(vec![hub.connector()]);
    let gate = desk.gate().await;
    (hub, desk, gate)
}

fn asked() -> Value {
    json!({ "op": "set-up", "account": "hub", "kind": "github", "back": BACK,
            "keys": { "client_id": CLIENT_ID, "client_secret": CLIENT_SECRET } })
}

async fn begin_setup(gate: &Gate) -> String {
    let begun = person(gate, asked()).await.unwrap();
    begun["link"].as_str().unwrap().into()
}

/// The same for the account there is.
fn asked_again() -> Value {
    json!({ "op": "set-up", "account": "hub", "back": BACK, "again": true,
            "keys": { "client_id": CLIENT_ID, "client_secret": CLIENT_SECRET } })
}

fn finish(state: &str, code: &str) -> Value {
    json!({ "op": "set-up-done", "state": state, "code": code })
}

fn tokens(hub: &Hub) -> Vec<String> {
    let mut tokens = hub.room.lock().unwrap().tokens.clone();
    tokens.retain(|one| one != TOKEN);
    tokens
}

async fn ended(gate: &Gate) -> Value {
    let record = person(gate, json!({ "op": "record" })).await.unwrap();
    record["record"].as_array().unwrap().last().unwrap().clone()
}

#[tokio::test]
async fn one_click_connects_the_account_and_nothing_else_is_kept() {
    log::keep();
    let (hub, desk, gate) = empty_hub().await;
    let link = begin_setup(&gate).await;
    // The link goes through the person's browser, and into its history.
    assert!(!link.contains(CLIENT_SECRET));
    assert_eq!(hub.asked(""), 0);
    let (state, code) = hub.allow(&link);
    person(&gate, finish(&state, &code)).await.unwrap();
    let account = gate.accounts().remove(0);
    assert_eq!(account.signed_in.person.unwrap().name.unwrap(), RIN);
    assert_eq!(gate.tools(&account.id).unwrap().len(), 51);
    listens(&gate).await;

    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    let [token] = tokens(&hub).try_into().unwrap();
    gate.stop().await;
    drop(gate);
    assert_eq!(tokens(&hub), std::slice::from_ref(&token));
    let gate = desk.gate().await;
    assert_eq!(gate.accounts()[0].trouble, None);
    for secret in [CLIENT_SECRET, &state, &code, &token] {
        assert!(!record.to_string().contains(secret));
        assert_eq!(log::lines_with(secret), Vec::<String>::new());
        for (path, bytes) in files(desk.dir.path()) {
            let mut parts = bytes.windows(secret.len());
            let is_there = parts.any(|part| part == secret.as_bytes());
            assert!(!is_there, "{secret} is in {}", path.display());
        }
    }
}

#[tokio::test]
async fn keys_of_another_kind_are_refused_before_anybody_is_asked() {
    let (_hub, _desk, gate) = empty_hub().await;
    for (field, value) in [
        ("client_id", ""),
        ("client_id", "Iv23liOfAGitHubApp"),
        ("client_id", "Iv1.0123456789abcdef"),
        ("client_id", "rin@press.example"),
        ("client_secret", ""),
        ("client_secret", "two words"),
    ] {
        let mut request = asked();
        request["keys"][field] = value.into();
        let refused = person(&gate, request).await.unwrap_err();
        assert_eq!(refused.code(), "malformed_request", "{field}: {value}");
        assert!(value.is_empty() || !refused.to_string().contains(value));
    }
}

#[tokio::test]
async fn what_the_person_refused_leaves_nothing_to_take_back() {
    let (hub, _desk, gate) = empty_hub().await;
    let (state, _) = hub.allow(&begin_setup(&gate).await);
    let refused = json!({ "op": "set-up-done", "state": state, "refused": "access_denied" });
    person(&gate, refused).await.unwrap();
    assert_eq!(ended(&gate).await["removed"], false);
    assert_eq!(hub.asked(""), 0);
}

#[tokio::test]
async fn a_trade_github_refuses_is_told_in_its_word() {
    let (hub, _desk, gate) = empty_hub().await;
    let (state, _) = hub.allow(&begin_setup(&gate).await);
    let refused = person(&gate, finish(&state, "guessed-code")).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.code(), "service_refused");
    let message = refused.to_string();
    assert!(message.contains("bad_verification_code"), "{message}");
    assert!(!message.contains("guessed"), "{message}");

    let (state, one) = hub.allow(&begin_setup(&gate).await);
    hub.room.lock().unwrap().fault = Some(Fault::Breaks);
    let lost = person(&gate, finish(&state, &one)).await;
    assert_eq!(code(lost), "service_unreachable");
    assert!(gate.accounts().is_empty());
}

#[tokio::test]
async fn a_token_that_came_to_no_account_is_taken_back() {
    let (hub, _desk, gate) = empty_hub().await;
    for (scopes, closed, why) in [
        ("read:org", None, "repo"),
        ("repo", Some(401), "mcp_unauthorized"),
        ("repo", Some(403), "mcp_forbidden"),
    ] {
        {
            let mut room = hub.room.lock().unwrap();
            room.scopes = Some(scopes);
            room.closed = closed;
        }
        let (state, one) = hub.allow(&begin_setup(&gate).await);
        let refused = person(&gate, finish(&state, &one)).await.unwrap_err();
        assert!(refused.to_string().contains(why), "{refused}");
        assert!(tokens(&hub).is_empty(), "{why}");
        assert_eq!(ended(&gate).await["removed"], true);
    }
    assert!(gate.accounts().is_empty());
}

/// Signs in with an app whose tokens end, the first of them after `lasts`
/// seconds.
async fn sign_in(hub: &Hub, gate: &Gate, lasts: i64) {
    hub.room.lock().unwrap().lasts = Some(lasts);
    let (state, code) = hub.allow(&begin_setup(gate).await);
    person(gate, finish(&state, &code)).await.unwrap();
}

/// GitHub ends the token now, which nobody foresaw.
fn end_token(hub: &Hub) {
    hub.room.lock().unwrap().tokens = vec![TOKEN.into()];
}

fn renewed(hub: &Hub) -> usize {
    hub.room.lock().unwrap().renewed
}

async fn read(gate: &Gate, key: &str) -> Value {
    let me = request("hub", "get_me", key, json!({}));
    act(gate, &run_for_task(gate, key), me).await
}

fn trouble(gate: &Gate) -> Option<String> {
    let trouble = gate.accounts().remove(0).trouble;
    trouble.map(|code| code.to_string())
}

async fn sign_in_ends(gate: &Gate) {
    eventually("the sign-in ended", async || trouble(gate)).await;
}

#[tokio::test]
async fn a_token_that_ends_is_renewed_before_and_nothing_of_it_is_told() {
    log::keep();
    let (hub, desk, gate) = empty_hub().await;
    sign_in(&hub, &gate, 60).await;
    listens(&gate).await;
    assert_eq!(read(&gate, "a").await["state"], "done");
    assert_eq!(renewed(&hub), 1);

    // What came last is what the vault has.
    gate.stop().await;
    drop(gate);
    let gate = desk.gate().await;
    listens(&gate).await;
    assert_eq!(read(&gate, "b").await["state"], "done");
    assert_eq!((renewed(&hub), trouble(&gate)), (1, None));

    let record = person(&gate, json!({ "op": "record" })).await.unwrap();
    for secret in [CLIENT_ID, CLIENT_SECRET, "gho_", "ghr_"] {
        assert!(!record.to_string().contains(secret));
        assert_eq!(log::lines_with(secret), Vec::<String>::new());
        for (path, bytes) in files(desk.dir.path()) {
            let mut parts = bytes.windows(secret.len());
            let is_there = parts.any(|part| part == secret.as_bytes());
            assert!(!is_there, "{secret} is in {}", path.display());
        }
    }
}

#[tokio::test]
async fn many_calls_at_once_renew_a_token_once() {
    let (hub, _desk, gate) = empty_hub().await;
    sign_in(&hub, &gate, 28800).await;
    listens(&gate).await;
    end_token(&hub);
    let keys = ["a", "b", "c", "d", "e", "f"];
    let calls = keys.map(|key| {
        let gate = gate.clone();
        tokio::spawn(async move { read(&gate, key).await })
    });
    for call in calls {
        assert_eq!(call.await.unwrap()["state"], "done");
    }
    assert_eq!((renewed(&hub), trouble(&gate)), (1, None));
}

#[tokio::test]
async fn a_call_whose_token_ends_under_way_is_done_once() {
    let (hub, _desk, gate) = empty_hub().await;
    sign_in(&hub, &gate, 28800).await;
    listens(&gate).await;
    hub.issue("acme/press", 12, RIN, "Paper", ago(60));
    // The last look before the comment, on a line that is open already.
    let ends = Box::new(|room: &mut Room| room.tokens.clear());
    hub.room.lock().unwrap().meanwhile = Some(("/issues/12".into(), 2, ends));
    let comment = json!({ "owner": "acme", "repo": "press", "issue_number": 12, "body": "Dry" });
    let comment = request("hub", "add_issue_comment", "a", comment);
    let done = act(&gate, &run_for_task(&gate, "12"), comment).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(hub.room.lock().unwrap().comments.len(), 1);
    assert_eq!(renewed(&hub), 1);
}

#[tokio::test]
async fn a_sign_in_that_cannot_be_renewed_waits_for_the_person_and_nothing_is_lost() {
    let (hub, desk, gate) = empty_hub().await;
    sign_in(&hub, &gate, 28800).await;
    listens(&gate).await;
    let id = gate.accounts().remove(0).id;
    let known = gate
        .calls(&gate.person(), Default::default())
        .unwrap()
        .len();
    hub.room.lock().unwrap().renewals.clear();
    end_token(&hub);
    sign_in_ends(&gate).await;
    assert_eq!(trouble(&gate).unwrap(), "sign_in_ended");
    let refused = read(&gate, "a").await;
    assert!(refused.to_string().contains("sign_in_ended"), "{refused}");

    // It is found again after a stop, and GitHub is left alone from then on.
    let gate = desk.again(gate).await;
    sign_in_ends(&gate).await;
    let asked = hub.asked("");
    assert!(read(&gate, "b").await.to_string().contains("sign_in_ended"));
    assert_eq!(hub.asked(""), asked);

    let begun = person(&gate, asked_again()).await.unwrap();
    let (state, code) = hub.allow(begun["link"].as_str().unwrap());
    person(&gate, finish(&state, &code)).await.unwrap();
    assert_eq!((gate.accounts().remove(0).id, trouble(&gate)), (id, None));
    assert_eq!(read(&gate, "c").await["state"], "done");
    assert!(
        gate.calls(&gate.person(), Default::default())
            .unwrap()
            .len()
            > known
    );
}

#[tokio::test]
async fn what_was_being_read_when_the_sign_in_ended_arrives_whole_after_the_next() {
    let (hub, desk, gate) = empty_hub().await;
    hub.room.lock().unwrap().behind = SignedDuration::from_hours(3);
    sign_in(&hub, &gate, 28800).await;
    listens(&gate).await;
    gate.stop().await;
    drop(gate);
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(600));
    hub.comment(issue, MIKA, "It is here", ago(60));
    hub.notify(issue, "mention", ago(60));
    {
        let mut room = hub.room.lock().unwrap();
        room.behind = SignedDuration::ZERO;
        let ends = Box::new(|room: &mut Room| {
            room.tokens.clear();
            room.renewals.clear();
        });
        room.meanwhile = Some(("/issues/12".into(), 1, ends));
    }
    let gate = desk.gate().await;
    sign_in_ends(&gate).await;
    assert_eq!(arrivals(&gate).await, Vec::<Value>::new());
    let begun = person(&gate, asked_again()).await.unwrap();
    let (state, code) = hub.allow(begun["link"].as_str().unwrap());
    person(&gate, finish(&state, &code)).await.unwrap();
    let words = arrival(&gate, |one| one["body"]["text"].is_string()).await;
    assert_eq!(words["body"]["text"], "It is here");
}

#[tokio::test]
async fn a_token_without_an_end_that_github_takes_no_more_shows_for_as_long() {
    let (hub, _desk, gate) = empty_hub().await;
    let (state, code) = hub.allow(&begin_setup(&gate).await);
    person(&gate, finish(&state, &code)).await.unwrap();
    listens(&gate).await;
    assert_eq!(trouble(&gate), None);
    let tokens = std::mem::take(&mut hub.room.lock().unwrap().tokens);
    sign_in_ends(&gate).await;
    assert_eq!(trouble(&gate).unwrap(), "sign_in_ended");
    hub.room.lock().unwrap().tokens = tokens;
    let is_over = async || trouble(&gate).is_none().then_some(());
    eventually("the trouble is over", is_over).await;
    assert_eq!(read(&gate, "a").await["state"], "done");
    assert_eq!(renewed(&hub), 0);
}

#[tokio::test]
async fn a_token_is_renewed_later_where_github_cannot_be_reached() {
    let (hub, _desk, gate) = empty_hub().await;
    sign_in(&hub, &gate, 28800).await;
    listens(&gate).await;
    {
        // Every trade breaks before anything is done.
        let mut room = hub.room.lock().unwrap();
        room.trades_break = true;
        room.tokens.clear();
    }
    let refused = read(&gate, "a").await;
    assert_ne!(refused["state"], "done", "{refused}");
    assert_eq!(trouble(&gate), None);
    hub.room.lock().unwrap().trades_break = false;
    assert_eq!(read(&gate, "b").await["state"], "done");
    assert_eq!((renewed(&hub), trouble(&gate)), (1, None));
}

#[tokio::test]
async fn a_token_given_by_hand_ends_what_the_other_was_renewed_with() {
    let (hub, desk, gate) = empty_hub().await;
    sign_in(&hub, &gate, 60).await;
    let rekey = json!({ "op": "rekey", "account": "hub", "keys": { "token": TOKEN } });
    person(&gate, rekey).await.unwrap();
    let before = renewed(&hub);
    let gate = desk.again(gate).await;
    listens(&gate).await;
    assert_eq!(read(&gate, "a").await["state"], "done");
    assert_eq!((renewed(&hub), trouble(&gate)), (before, None));
}

#[tokio::test]
async fn a_token_the_vault_does_not_take_is_kept_later() {
    let (hub, desk, gate) = empty_hub().await;
    sign_in(&hub, &gate, 28800).await;
    listens(&gate).await;
    let vault = desk.dir.path().join("local/vault");
    let allow = |mode| {
        let mode = std::os::unix::fs::PermissionsExt::from_mode(mode);
        std::fs::set_permissions(&vault, mode).unwrap();
    };
    allow(0o500);
    end_token(&hub);
    assert_eq!(read(&gate, "a").await["state"], "done");
    allow(0o700);
    let gate = desk.again(gate).await;
    listens(&gate).await;
    assert_eq!((renewed(&hub), trouble(&gate)), (1, None));
}

#[tokio::test]
async fn a_stop_waits_until_a_new_token_is_kept() {
    let (hub, desk, gate) = empty_hub().await;
    sign_in(&hub, &gate, 28800).await;
    listens(&gate).await;
    let (tell, told) = std::sync::mpsc::channel();
    {
        let mut room = hub.room.lock().unwrap();
        room.tokens.clear();
        room.trade_takes = Duration::from_millis(500);
        let renewed = Box::new(move |_: &mut Room| tell.send(()).unwrap());
        room.meanwhile = Some(("renewed".into(), 1, renewed));
    }
    tokio::task::spawn_blocking(move || told.recv().unwrap())
        .await
        .unwrap();
    let gate = desk.again(gate).await;
    listens(&gate).await;
    assert_eq!((renewed(&hub), trouble(&gate)), (1, None));
}

#[tokio::test]
async fn a_gate_that_has_stopped_writes_nothing_into_the_vault_of_the_next_one() {
    let (hub, desk, gate) = empty_hub().await;
    sign_in(&hub, &gate, 28800).await;
    listens(&gate).await;
    {
        let mut room = hub.room.lock().unwrap();
        room.tokens.clear();
        // Longer than a stop waits.
        room.trade_takes = Duration::from_secs(12);
    }
    eventually("it is renewed", async || (renewed(&hub) == 1).then_some(())).await;
    gate.stop().await;
    let vault = desk.dir.path().join("local/vault");
    let left = files(&vault);
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(left == files(&vault), "the vault changed after the stop");
}

#[tokio::test]
async fn a_token_an_account_uses_is_never_taken_back() {
    let hub = Hub::open().await;
    let connector = hub.connector();
    let names = [("client_id", CLIENT_ID), ("client_secret", CLIENT_SECRET)];
    let keys = Keys(names.map(|(name, key)| (name.into(), key.into())).into());
    let guide = connector.guide().unwrap();
    let begun = guide.begin(&keys, BACK, "s1").await.unwrap();
    let Begun::Allow { link, setup } = begun else {
        panic!("nobody is asked for leave");
    };
    let (_, code) = hub.allow(&link);
    let returned = Returned { code, issuer: None };
    let (keys, who) = setup.finish(&returned).await.unwrap();
    assert_eq!(who, "");
    assert!(!setup.undo(&[Keys::default(), keys]).await.unwrap());
    assert_eq!(tokens(&hub).len(), 1);
    assert!(setup.undo(&[Keys::default()]).await.unwrap());
    assert!(tokens(&hub).is_empty());
}

#[tokio::test]
async fn a_token_made_by_hand_connects_as_before() {
    let (_hub, _desk, gate) = empty_hub().await;
    connect(&gate, "hub", "github", TOKEN).await.unwrap();
    let account = gate.accounts().remove(0);
    assert_eq!(gate.tools(&account.id).unwrap().len(), 51);
}

#[tokio::test]
async fn new_keys_take_the_place_of_a_sign_in_and_the_account_stays_the_same() {
    let (hub, _desk, gate) = empty_hub().await;
    let (state, code) = hub.allow(&begin_setup(&gate).await);
    person(&gate, finish(&state, &code)).await.unwrap();
    let id = gate.accounts().remove(0).id;
    // From now on GitHub takes no other.
    hub.room.lock().unwrap().tokens = vec!["ghp_test2".into()];
    let rekey = json!({ "op": "rekey", "account": "hub", "keys": { "token": "ghp_test2" } });
    person(&gate, rekey).await.unwrap();
    let account = gate.accounts().remove(0);
    assert_eq!((account.id, account.trouble), (id, None));
    let me = request("hub", "get_me", "a", json!({}));
    let read = act(&gate, &run_for_task(&gate, "12"), me).await;
    assert_eq!(read["state"], "done", "{read}");
}
