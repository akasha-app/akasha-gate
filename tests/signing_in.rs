//! Connecting GitHub with an app the person registered, against the stand-in
//! for it.

mod support;

use akasha_gate_connector::service::{Connector, Keys};
use akasha_gate_core::Gate;
use serde_json::{Value, json};
use support::github::{CLIENT_ID, CLIENT_SECRET, Fault, Hub, RIN, TOKEN};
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
    assert_eq!(gate.tools(&account.id).unwrap().len(), 48);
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

#[tokio::test]
async fn a_token_that_ends_after_hours_connects_nothing_and_says_what_to_change() {
    let (hub, _desk, gate) = empty_hub().await;
    hub.room.lock().unwrap().tokens_end = true;
    let (state, code) = hub.allow(&begin_setup(&gate).await);
    let refused = person(&gate, finish(&state, &code)).await.unwrap_err();
    let message = refused.to_string();
    assert!(message.contains("Expire user access tokens"), "{message}");
    assert!(gate.accounts().is_empty());
    assert!(tokens(&hub).is_empty());
}

#[tokio::test]
async fn a_token_an_account_uses_is_never_taken_back() {
    let hub = Hub::open().await;
    let connector = hub.connector();
    let names = [("client_id", CLIENT_ID), ("client_secret", CLIENT_SECRET)];
    let keys = Keys(names.map(|(name, key)| (name.into(), key.into())).into());
    let guide = connector.guide().unwrap();
    let begun = guide.begin(&keys, BACK, "s1").await.unwrap();
    let (_, code) = hub.allow(&begun.link);
    let (keys, who) = begun.setup.finish(&code).await.unwrap();
    assert_eq!(who, "");
    assert!(!begun.setup.undo(&[Keys::default(), keys]).await.unwrap());
    assert_eq!(tokens(&hub).len(), 1);
    assert!(begun.setup.undo(&[Keys::default()]).await.unwrap());
    assert!(tokens(&hub).is_empty());
}

#[tokio::test]
async fn a_token_made_by_hand_connects_as_before() {
    let (_hub, _desk, gate) = empty_hub().await;
    connect(&gate, "hub", "github", TOKEN).await.unwrap();
    let account = gate.accounts().remove(0);
    assert_eq!(gate.tools(&account.id).unwrap().len(), 48);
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
