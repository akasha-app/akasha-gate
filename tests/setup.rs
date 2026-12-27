//! Connecting Slack with one short-lived token and one click, against the
//! stand-in for it.

mod support;

use akasha_gate::{Gate, Result};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::sync::Arc;
use support::board::Board;
use support::slack::{APP, BOT, CONFIGURATION, DIRECT, Fault, PERSON, Workspace};
use support::*;

const BACK: &str = "http://localhost:4174/slack";

async fn empty_office() -> (Workspace, Desk, Gate) {
    let workspace = Workspace::open().await;
    let desk = Desk::new(vec![workspace.connector()]);
    let gate = desk.gate().await;
    (workspace, desk, gate)
}

fn request() -> Value {
    json!({ "op": "set-up", "account": "studio", "back": BACK,
            "keys": { "setup": CONFIGURATION } })
}

async fn set_up(gate: &Gate) -> String {
    let begun = akasha(gate, request()).await.unwrap();
    begun["link"].as_str().unwrap().into()
}

async fn done(gate: &Gate, state: &str, code: &str) -> Result<Value> {
    akasha(
        gate,
        json!({ "op": "set-up-done", "state": state, "code": code }),
    )
    .await
}

async fn refuse(gate: &Gate, state: &str) -> Result<Value> {
    akasha(
        gate,
        json!({ "op": "set-up-done", "state": state, "refused": "access_denied" }),
    )
    .await
}

async fn connect_by_hand(gate: &Gate) -> Value {
    person(
        gate,
        json!({ "op": "connect", "account": "by-hand", "kind": "slack", "person": PERSON,
                "keys": { "bot": BOT, "app": APP } }),
    )
    .await
    .unwrap()
}

async fn events(gate: &Gate) -> Vec<Value> {
    let record = person(gate, json!({ "op": "record" })).await.unwrap();
    record["record"].as_array().unwrap().clone()
}

fn made(workspace: &Workspace) -> bool {
    let room = workspace.room.lock().unwrap();
    room.calls.iter().any(|call| call == "apps.manifest.create")
}

#[tokio::test]
async fn one_token_and_one_click_connect_the_account_like_keys_made_by_hand() {
    let (workspace, desk, gate) = empty_office().await;
    let before = desk.watch.now();
    let begun = akasha(&gate, request()).await.unwrap();
    let until: Timestamp = begun["until"].as_str().unwrap().parse().unwrap();
    let lasts = until.duration_since(before).as_secs();
    assert!((14 * 60..=15 * 60 + 5).contains(&lasts), "{lasts}");

    let (state, code) = workspace.allow(begun["link"].as_str().unwrap());
    let connected = done(&gate, &state, &code).await.unwrap();

    let by_hand = {
        let (_, _desk, gate) = empty_office().await;
        connect_slack(&gate).await
    };
    assert_eq!(connected, by_hand);
    assert_eq!(workspace.apps(), ["A1"]);
    assert!(workspace.texts(DIRECT)[0].contains("connected"));
    eventually("Gate listens", async || {
        workspace.is_listened_to().then_some(())
    })
    .await;

    // The keys were kept, and nothing the setup alone needed was.
    gate.stop().await;
    drop(gate);
    assert_eq!(workspace.apps(), ["A1"]);
    let gate = desk.gate().await;
    let accounts = akasha(&gate, json!({ "op": "accounts" })).await.unwrap();
    assert_eq!(accounts["accounts"][0]["name"], "studio");
    assert_ne!(accounts["accounts"][0]["actions"], json!([]));
    for (path, bytes) in files(desk.dir.path()) {
        for secret in [
            CONFIGURATION,
            BOT,
            APP,
            &state,
            &code,
            "fictional-secret-A1",
        ] {
            let found = bytes
                .windows(secret.len())
                .any(|part| part == secret.as_bytes());
            assert!(!found, "{secret} is in {}", path.display());
        }
    }
}

#[tokio::test]
async fn what_could_not_be_connected_makes_no_app() {
    let (workspace, _desk, gate) = empty_office().await;
    for (field, value) in [
        ("account", json!("Studio!")),
        ("kind", json!("pigeon")),
        ("keys", json!({})),
        ("keys", json!({ "setup": "xoxb-of-another-kind" })),
        ("keys", json!({ "setup": CONFIGURATION, "bot": BOT })),
        ("back", json!("http://example.org/slack")),
        ("back", json!("http://localhost.example.org/slack")),
        ("back", json!("http://localhost@example.org/slack")),
        ("back", json!("http://127.0.0.1:4174/slack")),
        ("back", json!("https://rin:pass@example.org/slack")),
        ("back", json!("https://example.org/slack#part")),
        ("back", json!("ftp://localhost/slack")),
        ("back", json!("slack")),
    ] {
        let mut request = request();
        request[field] = value.clone();
        let refused = akasha(&gate, request).await;
        assert_eq!(code(refused), "malformed_request", "{field}: {value}");
    }
    connect_by_hand(&gate).await;
    assert_eq!(code(akasha(&gate, request()).await), "one_account_only");
    let mut same = request();
    same["account"] = "by-hand".into();
    assert_eq!(code(akasha(&gate, same).await), "account_exists");
    assert!(!made(&workspace));
}

#[tokio::test]
async fn a_kind_without_a_guided_way_says_so() {
    let desk = Desk::new(vec![Arc::new(Board::new())]);
    let gate = desk.gate().await;
    for kind in [None, Some("board")] {
        let mut request = request();
        if let Some(kind) = kind {
            request["kind"] = kind.into();
        }
        assert_eq!(code(akasha(&gate, request).await), "malformed_request");
    }
}

#[tokio::test]
async fn the_browser_can_be_sent_back_to_a_site_of_its_own() {
    let (workspace, _desk, gate) = empty_office().await;
    let mut request = request();
    request["back"] = "https://akasha.example/slack?from=gate".into();
    let begun = person(&gate, request).await.unwrap();
    let (state, code) = workspace.allow(begun["link"].as_str().unwrap());
    done(&gate, &state, &code).await.unwrap();
}

#[tokio::test]
async fn a_state_works_once_and_only_while_it_holds() {
    let (workspace, desk, gate) = empty_office().await;
    let (state, one) = workspace.allow(&set_up(&gate).await);
    assert_eq!(code(done(&gate, "guessed", &one).await), "unknown_setup");
    // What says nothing clear ends nothing.
    for wrong in [
        json!({ "op": "set-up-done", "state": state }),
        json!({ "op": "set-up-done", "state": state, "code": one, "refused": "access_denied" }),
    ] {
        assert_eq!(code(akasha(&gate, wrong).await), "malformed_request");
    }
    done(&gate, &state, &one).await.unwrap();
    assert_eq!(code(done(&gate, &state, &one).await), "unknown_setup");
    assert_eq!(code(refuse(&gate, &state).await), "unknown_setup");
    assert_eq!(workspace.apps(), ["A1"]);

    person(&gate, json!({ "op": "disconnect", "account": "studio" }))
        .await
        .unwrap();
    let (late, two) = workspace.allow(&set_up(&gate).await);
    desk.watch.turn(SignedDuration::from_mins(15));
    assert_eq!(code(done(&gate, &late, &two).await), "unknown_setup");
}

#[tokio::test]
async fn a_setup_that_lapses_takes_its_app_along() {
    let (workspace, desk, gate) = empty_office().await;
    set_up(&gate).await;
    desk.watch.turn(SignedDuration::from_mins(14));
    a_while().await;
    assert_eq!(workspace.apps(), ["A1"]);
    desk.watch.turn(SignedDuration::from_mins(1));
    eventually("the app is gone", async || {
        workspace.apps().is_empty().then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_setup_the_person_refused_is_given_up_with_its_app() {
    let (workspace, _desk, gate) = empty_office().await;
    let (state, _) = workspace.allow(&set_up(&gate).await);
    assert_eq!(refuse(&gate, &state).await.unwrap(), json!({}));
    assert_eq!(workspace.apps(), Vec::<String>::new());
    assert_eq!(code(refuse(&gate, &state).await), "unknown_setup");
    let ended = events(&gate).await.pop().unwrap();
    assert_eq!(ended["event"], "setup_ended");
    assert_eq!(ended["removed"], true);
}

#[tokio::test]
async fn a_setup_that_fails_after_the_click_leaves_no_app_and_no_account() {
    let (workspace, desk, gate) = empty_office().await;
    for (method, fault, expected) in [
        (
            "oauth.v2.access",
            Fault::Error("invalid_code"),
            "service_refused",
        ),
        ("oauth.v2.access", Fault::LostAfter, "service_unreachable"),
        (
            "apps.connections.open",
            Fault::Error("missing_scope"),
            "service_refused",
        ),
        (
            "chat.postMessage",
            Fault::Error("restricted_action"),
            "service_refused",
        ),
    ] {
        let (state, one) = workspace.allow(&set_up(&gate).await);
        workspace.fault(method, fault);
        assert_eq!(code(done(&gate, &state, &one).await), expected, "{method}");
        assert_eq!(workspace.apps(), Vec::<String>::new(), "{method}");
        assert_eq!(code(done(&gate, &state, &one).await), "unknown_setup");
    }
    let accounts = akasha(&gate, json!({ "op": "accounts" })).await.unwrap();
    assert_eq!(accounts["accounts"], json!([]));
    assert_eq!(files(&desk.dir.path().join("local/vault")).len(), 1);
}

#[tokio::test]
async fn a_new_setup_replaces_the_one_before_and_a_failed_one_does_not() {
    let (workspace, _desk, gate) = empty_office().await;
    let (first, one) = workspace.allow(&set_up(&gate).await);
    workspace.fault("apps.manifest.create", Fault::Error("invalid_auth"));
    assert_eq!(code(akasha(&gate, request()).await), "service_refused");
    assert_eq!(workspace.apps(), ["A1"]);

    let link = set_up(&gate).await;
    assert_eq!(workspace.apps(), ["A2"]);
    assert_eq!(code(done(&gate, &first, &one).await), "unknown_setup");
    let (second, two) = workspace.allow(&link);
    done(&gate, &second, &two).await.unwrap();
    assert_eq!(workspace.apps(), ["A2"]);
}

#[tokio::test]
async fn gate_removes_the_app_of_an_open_setup_when_it_stops() {
    let (workspace, desk, gate) = empty_office().await;
    let (state, one) = workspace.allow(&set_up(&gate).await);
    gate.stop().await;
    drop(gate);
    assert_eq!(workspace.apps(), Vec::<String>::new());
    let gate = desk.gate().await;
    assert_eq!(code(done(&gate, &state, &one).await), "unknown_setup");
}

#[tokio::test]
async fn an_app_that_was_connected_by_hand_meanwhile_is_never_removed() {
    // Whose the connected bot is, whether Slack says so, and what stays.
    for (bot_app, says, left) in [
        ("A1", true, vec!["A1"]),
        ("AHAND", true, vec![]),
        ("AHAND", false, vec!["A1"]),
    ] {
        let (workspace, _desk, gate) = empty_office().await;
        let (state, one) = workspace.allow(&set_up(&gate).await);
        workspace.room.lock().unwrap().bot_app = bot_app.into();
        connect_by_hand(&gate).await;
        if !says {
            workspace.fault("bots.info", Fault::Error("missing_scope"));
        }
        assert_eq!(code(done(&gate, &state, &one).await), "one_account_only");
        assert_eq!(workspace.apps(), left, "{bot_app} {says}");
        let ended = events(&gate).await.pop().unwrap();
        assert_eq!(ended["removed"], left.is_empty());
    }
}

#[tokio::test]
async fn what_slack_refuses_is_told_in_its_word_and_without_the_token() {
    let (workspace, _desk, gate) = empty_office().await;
    let wrong = "xoxe.xoxp-somebody-elses";
    let mut request = request();
    request["keys"]["setup"] = wrong.into();
    let refused = akasha(&gate, request.clone()).await.unwrap_err();
    assert_eq!(refused.code(), "service_refused");
    let message = refused.to_string();
    assert!(message.contains("invalid_auth"), "{message}");
    assert!(!message.contains(wrong), "{message}");

    // Slack lets one app a minute be made.
    workspace.fault("apps.manifest.create", Fault::LimitedForLong);
    request["keys"]["setup"] = CONFIGURATION.into();
    let refused = akasha(&gate, request).await.unwrap_err();
    assert_eq!(refused.code(), "service_refused");
    assert!(refused.to_string().contains("ratelimited"), "{refused}");
    assert!(!json!(events(&gate).await).to_string().contains("xoxe"));
}

#[tokio::test]
async fn an_app_that_came_without_all_its_keys_is_removed_at_once() {
    let (workspace, _desk, gate) = empty_office().await;
    workspace.room.lock().unwrap().no_app_token = true;
    let refused = akasha(&gate, request()).await.unwrap_err();
    assert!(refused.to_string().contains("incomplete_answer"));
    assert!(made(&workspace));
    assert_eq!(workspace.apps(), Vec::<String>::new());
}

/// Makes Slack wait before it makes the next app. Says when it was asked to,
/// and goes on when it is told to.
fn hold_the_next_app(
    workspace: &Workspace,
) -> (
    tokio::sync::mpsc::UnboundedReceiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (reached, is_reached) = tokio::sync::mpsc::unbounded_channel();
    let (go_on, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    workspace.room.lock().unwrap().hook = Some(Arc::new(move |method, after| {
        if method == "apps.manifest.create" && !after {
            reached.send(()).unwrap();
            wait.lock().unwrap().recv().unwrap();
        }
    }));
    (is_reached, go_on)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_record_says_that_an_app_is_about_to_be_made_before_it_is() {
    let (workspace, _desk, gate) = empty_office().await;
    let (mut is_reached, go_on) = hold_the_next_app(&workspace);
    let setting_up = tokio::spawn({
        let gate = gate.clone();
        async move { akasha(&gate, request()).await }
    });
    is_reached.recv().await.unwrap();
    let begun = events(&gate).await.pop().unwrap();
    assert_eq!(begun["event"], "setup_begun");
    assert_eq!(begun["account"], "studio");
    assert_eq!(workspace.apps(), Vec::<String>::new());
    go_on.send(()).unwrap();
    setting_up.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_slack_is_slow_to_make_keeps_no_other_from_being_removed_at_a_stop() {
    let (workspace, _desk, gate) = empty_office().await;
    set_up(&gate).await;
    let (mut is_reached, go_on) = hold_the_next_app(&workspace);
    let setting_up = tokio::spawn({
        let gate = gate.clone();
        let mut request = request();
        request["account"] = "other".into();
        async move { akasha(&gate, request).await }
    });
    is_reached.recv().await.unwrap();
    let stopping = tokio::spawn({
        let gate = gate.clone();
        async move { gate.stop().await }
    });
    eventually("the first app is gone", async || {
        workspace.apps().is_empty().then_some(())
    })
    .await;
    go_on.send(()).unwrap();
    stopping.await.unwrap();
    setting_up.await.unwrap().unwrap();
    assert_eq!(workspace.apps(), Vec::<String>::new());
}
