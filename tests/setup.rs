//! Connecting Slack with one short-lived token and one click, against the
//! stand-in for it.

mod support;

use akasha_gate::{Gate, Result};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use support::board::Board;
use support::slack::{APP, BOT, CONFIGURATION, DIRECT, Fault, PERSON, Site, Workspace};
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

/// Makes Slack wait before it does this. Says when it was asked to, and goes on
/// when it is told to.
fn hold(
    workspace: &Workspace,
    what: &'static str,
) -> (
    tokio::sync::mpsc::UnboundedReceiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (reached, is_reached) = tokio::sync::mpsc::unbounded_channel();
    let (go_on, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    workspace.room.lock().unwrap().hook = Some(Arc::new(move |method, after| {
        if method == what && !after {
            reached.send(()).unwrap();
            wait.lock().unwrap().recv().unwrap();
        }
    }));
    (is_reached, go_on)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_record_says_that_an_app_is_about_to_be_made_before_it_is() {
    let (workspace, _desk, gate) = empty_office().await;
    let (mut is_reached, go_on) = hold(&workspace, "apps.manifest.create");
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
    let (mut is_reached, go_on) = hold(&workspace, "apps.manifest.create");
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

/// Another workspace, where the person is another member.
const ELSEWHERE: Site = Site {
    team: "T2",
    person: "UMIKA",
    direct: "D9",
};

fn again() -> Value {
    let mut request = request();
    request["replace"] = true.into();
    request
}

/// Begins to connect the account again, elsewhere.
async fn set_up_again(workspace: &Workspace, gate: &Gate) -> (String, String) {
    workspace.room.lock().unwrap().lands = Some(ELSEWHERE);
    let begun = akasha(gate, again()).await.unwrap();
    workspace.allow(begun["link"].as_str().unwrap())
}

/// An account that was set up and listens.
async fn connected_office() -> (Workspace, Desk, Gate) {
    let (workspace, desk, gate) = empty_office().await;
    let (state, one) = workspace.allow(&set_up(&gate).await);
    done(&gate, &state, &one).await.unwrap();
    until_heard(&workspace, "").await;
    (workspace, desk, gate)
}

/// Until the app, and no other, has a socket.
async fn until_heard(workspace: &Workspace, app: &str) {
    eventually("only this app listens", async || {
        (workspace.listened_to() == [app]).then_some(())
    })
    .await;
}

async fn until_arrived(gate: &Gate, text: &str) -> Value {
    eventually(&format!("{text} arrives"), async || {
        let all = arrivals(gate).await;
        all.into_iter().find(|one| one["text"] == text)
    })
    .await
}

async fn person_of(gate: &Gate) -> Value {
    let accounts = akasha(gate, json!({ "op": "accounts" })).await.unwrap();
    assert_eq!(accounts["accounts"].as_array().unwrap().len(), 1);
    accounts["accounts"][0]["signed_in"]["person"]["id"].clone()
}

#[tokio::test]
async fn a_new_connection_takes_the_place_of_the_old_one_wherever_it_is() {
    let (workspace, desk, gate) = connected_office().await;
    let run = run_for_task(&gate, "12").await;
    let request = asked(&gate, &run, say_in("a", "#proofs", "hello")).await;
    workspace.says(DIRECT, PERSON, "before");
    let before = until_arrived(&gate, "before").await;

    let (state, code) = set_up_again(&workspace, &gate).await;
    // Until it is done the old one goes on.
    assert_eq!(person_of(&gate).await, PERSON);
    workspace.says(DIRECT, PERSON, "meanwhile");
    until_arrived(&gate, "meanwhile").await;

    let connected = done(&gate, &state, &code).await.unwrap();
    assert_eq!(connected["account"]["name"], "studio");
    assert_eq!(connected["account"]["signed_in"]["person"]["id"], "UMIKA");
    assert_eq!(person_of(&gate).await, "UMIKA");
    assert_eq!(workspace.apps(), ["A1", "A2"]);
    assert!(
        workspace
            .texts(DIRECT)
            .last()
            .unwrap()
            .contains("was replaced")
    );
    assert!(workspace.texts(ELSEWHERE.direct)[0].contains("connected"));

    let ended = until_state(&gate, &request["id"], "failed").await;
    assert_eq!(ended["request"]["why"], "account_removed");

    until_heard(&workspace, "A2").await;
    workspace.says(DIRECT, PERSON, "too late");
    workspace.says(ELSEWHERE.direct, ELSEWHERE.person, "after");
    until_arrived(&gate, "after").await;
    a_while().await;
    let words: Vec<Value> = arrivals(&gate)
        .await
        .into_iter()
        .filter(|one| one["kind"] != "outcome")
        .map(|one| one["text"].clone())
        .collect();
    assert_eq!(words, ["after"]);
    let confirmed = akasha(&gate, json!({ "op": "confirm", "ids": [before["id"]] })).await;
    assert_eq!(confirmed.unwrap()["unknown"], json!([before["id"]]));

    // The index and the two keys of the new one.
    assert_eq!(files(&desk.dir.path().join("local/vault")).len(), 3);
    gate.stop().await;
    drop(gate);
    let gate = desk.gate().await;
    until_heard(&workspace, "A2").await;
    assert_eq!(person_of(&gate).await, "UMIKA");
}

#[tokio::test]
async fn a_replacement_that_comes_to_nothing_leaves_the_connected_account_alone() {
    let (workspace, desk, gate) = connected_office().await;
    let run = run_for_task(&gate, "12").await;
    let request = asked(&gate, &run, say_in("a", "#proofs", "hello")).await;
    let calls = |workspace: &Workspace| workspace.texts(DIRECT).len();
    let told = calls(&workspace);

    let (state, _) = set_up_again(&workspace, &gate).await;
    refuse(&gate, &state).await.unwrap();
    assert_eq!(workspace.apps(), ["A1"]);

    for (method, fault) in [
        ("oauth.v2.access", Fault::Error("invalid_code")),
        ("apps.connections.open", Fault::Error("missing_scope")),
        ("chat.postMessage", Fault::Error("restricted_action")),
    ] {
        let (state, code) = set_up_again(&workspace, &gate).await;
        workspace.fault(method, fault);
        assert!(done(&gate, &state, &code).await.is_err(), "{method}");
        assert_eq!(workspace.apps(), ["A1"], "{method}");
    }

    set_up_again(&workspace, &gate).await;
    desk.watch.turn(SignedDuration::from_mins(15));
    eventually("the lapsed app is gone", async || {
        (workspace.apps() == ["A1"]).then_some(())
    })
    .await;

    assert_eq!(person_of(&gate).await, PERSON);
    until_heard(&workspace, "").await;
    workspace.says(DIRECT, PERSON, "still here");
    until_arrived(&gate, "still here").await;
    let shown = person(&gate, json!({ "op": "request", "request": request["id"] }))
        .await
        .unwrap();
    assert_eq!(shown["request"]["state"], "waiting");
    let texts = workspace.texts(DIRECT);
    assert!(
        !texts[told..].iter().any(|text| text.contains("replaced")),
        "{texts:?}"
    );
}

#[tokio::test]
async fn the_new_app_is_removed_although_the_key_of_the_old_one_is_dead() {
    let (workspace, _desk, gate) = connected_office().await;
    let (state, _) = set_up_again(&workspace, &gate).await;
    workspace.fault("auth.test", Fault::Error("account_inactive"));
    refuse(&gate, &state).await.unwrap();
    assert_eq!(workspace.apps(), ["A1"]);
}

#[tokio::test]
async fn only_the_account_of_that_name_is_replaced() {
    let (workspace, _desk, gate) = empty_office().await;
    connect_by_hand(&gate).await;
    assert_eq!(code(akasha(&gate, again()).await), "one_account_only");
    let mut same = again();
    same["account"] = "by-hand".into();
    same["replace"] = false.into();
    assert_eq!(code(akasha(&gate, same).await), "account_exists");
    assert!(!made(&workspace));
    assert_eq!(person_of(&gate).await, PERSON);
}

#[tokio::test]
async fn a_replacement_of_nothing_is_a_plain_setup() {
    let (workspace, _desk, gate) = empty_office().await;
    let (state, code) = set_up_again(&workspace, &gate).await;
    let connected = done(&gate, &state, &code).await.unwrap();
    assert_eq!(connected["account"]["name"], "studio");
}

#[tokio::test]
async fn akasha_removes_an_account_with_its_keys_and_leaves_its_app() {
    let (workspace, desk, gate) = connected_office().await;
    let removed = akasha(&gate, json!({ "op": "disconnect", "account": "studio" })).await;
    assert_eq!(removed.unwrap(), json!({ "removed": "studio" }));
    let accounts = akasha(&gate, json!({ "op": "accounts" })).await.unwrap();
    assert_eq!(accounts["accounts"], json!([]));
    assert_eq!(workspace.apps(), ["A1"]);
    assert_eq!(files(&desk.dir.path().join("local/vault")).len(), 1);
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.path().is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// What lies on disk after each commit, taken as Gate goes on.
fn film(desk: &Desk) -> (akasha_gate::Settings, tempfile::TempDir, Arc<AtomicUsize>) {
    let films = tempfile::tempdir().unwrap();
    let shots = Arc::new(AtomicUsize::new(0));
    let settings = akasha_gate::Settings {
        watch: Some(Arc::new({
            let (from, to) = (desk.dir.path().to_owned(), films.path().to_owned());
            let shots = Arc::clone(&shots);
            move || {
                let to = to.join(shots.load(Ordering::SeqCst).to_string());
                copy(&from.join("data"), &to.join("data"));
                copy(&from.join("local/vault"), &to.join("vault"));
                shots.fetch_add(1, Ordering::SeqCst);
            }
        })),
        ..desk.settings()
    };
    (settings, films, shots)
}

#[tokio::test(flavor = "multi_thread")]
async fn gate_stopped_anywhere_in_a_replacement_has_one_of_the_two_and_its_keys() {
    let workspace = Workspace::open().await;
    let desk = Desk::new(vec![workspace.connector()]);
    let (settings, films, shots) = film(&desk);
    let gate = Gate::start(settings).await.unwrap();
    let (state, one) = workspace.allow(&set_up(&gate).await);
    done(&gate, &state, &one).await.unwrap();
    let (state, two) = set_up_again(&workspace, &gate).await;
    let first = shots.load(Ordering::SeqCst);
    done(&gate, &state, &two).await.unwrap();
    let last = shots.load(Ordering::SeqCst);
    gate.stop().await;
    drop(gate);

    let mut met = Vec::new();
    for shot in first..last {
        // The keys are kept before the commit, so what a stop between the two
        // leaves is the vault of one shot with the data of the one before.
        for data in [shot - 1, shot] {
            let desk = Desk {
                key: desk.key.clone(),
                ..Desk::new(vec![workspace.connector()])
            };
            let of = |shot: usize| films.path().join(shot.to_string());
            copy(&of(data).join("data"), &desk.dir.path().join("data"));
            copy(
                &of(shot).join("vault"),
                &desk.dir.path().join("local/vault"),
            );
            let gate = desk.gate().await;
            let who = person_of(&gate).await;
            until_heard(&workspace, if who == PERSON { "" } else { "A2" }).await;
            // The keys of the other are gone.
            let left: Vec<_> = files(&desk.dir.path().join("local/vault"))
                .into_iter()
                .map(|(path, _)| path)
                .filter(|path| path.extension().is_some_and(|end| end == "age"))
                .collect();
            assert_eq!(left.len(), 2, "{left:?}");
            met.push(who);
            gate.stop().await;
        }
    }
    assert!(met.contains(&json!(PERSON)) && met.contains(&json!("UMIKA")));
}

#[tokio::test]
async fn keys_an_earlier_version_kept_still_work_and_can_be_replaced() {
    let (workspace, desk, gate) = connected_office().await;
    gate.stop().await;
    drop(gate);
    // It named them after the account alone.
    let vault = desk.dir.path().join("local/vault");
    let index = std::fs::read_to_string(vault.join("index.toml")).unwrap();
    let mut before: toml_edit::DocumentMut = index.parse().unwrap();
    let keys = before["keys"].as_table_mut().unwrap();
    let names: Vec<String> = keys.iter().map(|(name, _)| name.to_owned()).collect();
    for name in names {
        let mut kept = keys.remove(&name).unwrap();
        let key = name.rsplit(':').next().unwrap();
        let file = format!("studio={key}.age");
        std::fs::rename(
            vault.join(kept["file"].as_str().unwrap()),
            vault.join(&file),
        )
        .unwrap();
        kept["file"] = toml_edit::value(file);
        keys.insert(&format!("studio:{key}"), kept);
    }
    std::fs::write(vault.join("index.toml"), before.to_string()).unwrap();

    let gate = desk.gate().await;
    until_heard(&workspace, "").await;
    person(
        &gate,
        json!({ "op": "rekey", "account": "studio", "keys": { "bot": BOT, "app": APP } }),
    )
    .await
    .unwrap();
    assert_eq!(files(&vault).len(), 3);
    gate.stop().await;
    drop(gate);
    desk.gate().await;
    until_heard(&workspace, "").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_begun_over_the_old_connection_neither_reads_nor_asks_after_it() {
    for op in ["read", "act"] {
        let (workspace, _desk, gate) = connected_office().await;
        let run = run_for_task(&gate, "12").await;
        let (state, code) = set_up_again(&workspace, &gate).await;
        let (mut is_reached, go_on) = hold(&workspace, "conversations.list");
        let begun = tokio::spawn({
            let gate = gate.clone();
            let request = match op {
                "act" => say_in("a", "#proofs", "hello"),
                _ => json!({ "op": "read", "account": "studio", "action": "messages.list",
                             "input": { "in": "#proofs" } }),
            };
            async move { gate.call(&run, &request).await }
        });
        is_reached.recv().await.unwrap();
        done(&gate, &state, &code).await.unwrap();
        // The rules are looked up over the new connection by now.
        workspace.room.lock().unwrap().hook = None;
        go_on.send(()).unwrap();
        assert_eq!(support::code(begun.await.unwrap()), "unknown_account");
        let events = events(&gate).await;
        assert!(!events.iter().any(|one| one["event"] == "read"));
        let requests = person(&gate, json!({ "op": "requests" })).await.unwrap();
        assert_eq!(requests["requests"], json!([]));
    }
}
