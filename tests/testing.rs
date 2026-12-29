//! What another program can test itself with, by nothing but what it is given.

#![cfg(feature = "testing")]

use akasha_gate::testing::{Board, Next, Speaker, end};
use akasha_gate::{
    Answer, Asked, Author, Confirmed, Ended, Event, EventKind, Gate, GateError, Hook, KeySource,
    MasterKey, NewAccount, Question, Request, Said, Settings, SignInAnswer, State, Task, Waiting,
    Web, erase,
};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(20);

/// Stops what goes to the payroll, and leaves the rest alone.
struct Desk;

impl Hook for Desk {
    fn name(&self) -> &str {
        "desk"
    }

    fn ask<'a>(&'a self, question: &'a Question, _wait: &'a Waiting) -> Task<'a, Answer> {
        Box::pin(async move {
            let targets = match &question.about {
                Asked::Out(call) => call.known.as_ref().and_then(|known| known.targets.clone()),
                _ => None,
            };
            match targets.is_some_and(|all| all.iter().any(|one| one.name == "#payroll")) {
                true => Answer::Stop {
                    code: "forbidden".parse().unwrap(),
                    say: None,
                },
                false => Answer::Pass,
            }
        })
    }
}

fn settings(dir: &Path, key: KeySource, board: &Board) -> Settings {
    Settings {
        dir: dir.into(),
        key,
        connectors: vec![board.connector()],
        hooks: vec![Arc::new(Desk)],
        receivers: vec!["program".into()],
        web: Web {
            origin: "http://localhost:4173".into(),
            grant_page: "/allow".into(),
        },
    }
}

fn given() -> KeySource {
    KeySource::Given(MasterKey::parse(&MasterKey::generate()).unwrap())
}

async fn post(gate: &Gate, to: &str, text: &str) -> State {
    let request = Request {
        account: "studio".into(),
        tool: "message.post".into(),
        arguments: json!({ "to": to, "text": text }),
        said: Said::default(),
    };
    gate.call(&gate.akasha(), request, PATIENCE).await.unwrap()
}

/// The next events, all of them confirmed.
async fn arrived(gate: &Gate) -> Vec<Event> {
    let who = "program".into();
    let events = gate.events(&who, 10, PATIENCE).await.unwrap();
    let ids: Vec<_> = events.iter().map(|one| one.id.clone()).collect();
    assert!(gate.confirm(&who, &ids).unwrap().is_empty());
    events
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_sees_its_hook_judge_calls_that_reach_no_service() {
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let gate = Gate::start(settings(dir.path(), given(), &board))
        .await
        .unwrap();
    let account = board.connect(&gate, "studio").await.unwrap();
    assert_eq!(gate.accounts()[0].id, account);

    let done = post(&gate, "#proofs", "The proofs are dry.").await;
    assert!(matches!(done, State::Done { .. }), "{done:?}");
    let stopped = post(&gate, "#payroll", "Pay me more.").await;
    assert!(
        matches!(&stopped, State::Stopped { hook, .. } if hook == "desk"),
        "{stopped:?}"
    );
    let posted = board.posted();
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].place, "#proofs");
    assert_eq!(posted[0].text, "The proofs are dry.");

    let read = Request {
        account: "studio".into(),
        tool: "messages.list".into(),
        arguments: json!({ "in": "#proofs" }),
        ..Request::default()
    };
    let State::Done { result, .. } = gate.call(&gate.akasha(), read, PATIENCE).await.unwrap()
    else {
        panic!("the messages were not read");
    };
    assert_eq!(result["messages"][0]["text"], "The proofs are dry.");
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_sees_what_becomes_of_a_call_that_goes_wrong() {
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let gate = Gate::start(settings(dir.path(), given(), &board))
        .await
        .unwrap();
    board.connect(&gate, "studio").await.unwrap();

    board.next(Next::Refused);
    let failed = post(&gate, "#proofs", "one").await;
    assert!(matches!(failed, State::Failed { .. }), "{failed:?}");
    // It arrived there, so Gate finds it.
    board.next(Next::AnswerLost);
    let found = post(&gate, "#proofs", "two").await;
    assert!(matches!(found, State::Done { .. }), "{found:?}");
    board.next(Next::Lost);
    let unknown = post(&gate, "#proofs", "three").await;
    assert!(matches!(unknown, State::Unknown), "{unknown:?}");
    // Only the next one went wrong.
    let done = post(&gate, "#proofs", "four").await;
    assert!(matches!(done, State::Done { .. }), "{done:?}");
    let posted: Vec<_> = board.posted().into_iter().map(|one| one.text).collect();
    assert_eq!(posted, ["two", "four"]);
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_words_in_another_thread_are_another_call() {
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    // Without a hook to tell of it, Gate gives the earlier call back.
    let settings = Settings {
        hooks: Vec::new(),
        ..settings(dir.path(), given(), &board)
    };
    let gate = Gate::start(settings).await.unwrap();
    board.connect(&gate, "studio").await.unwrap();
    let threads = ["one", "two"].map(|text| board.say(Speaker::Other, "#proofs", None, text));
    board.next(Next::Lost);
    for thread in &threads {
        let request = Request {
            account: "studio".into(),
            tool: "message.post".into(),
            arguments: json!({ "to": "#proofs", "text": "Dry.", "thread": thread }),
            said: Said::default(),
        };
        gate.call(&gate.akasha(), request, PATIENCE).await.unwrap();
    }
    let posted = board.posted();
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].thread.as_ref(), Some(&threads[1]));
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_gets_what_is_said_there_and_can_erase_it() {
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let (master, connected) = (MasterKey::generate(), "studio");
    let key = || KeySource::Given(MasterKey::parse(&master).unwrap());
    let gate = Gate::start(settings(dir.path(), key(), &board))
        .await
        .unwrap();
    board.connect(&gate, connected).await.unwrap();

    let thread = board.say(Speaker::Person, "person", None, "Are the proofs dry?");
    let events = arrived(&gate).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Message);
    assert_eq!(events[0].provenance.who, Author::Person);
    assert_eq!(events[0].body["direct"], true);
    assert_eq!(events[0].body["text"], "Are the proofs dry?");
    let conversation = events[0].body["conversation"].as_str().unwrap();
    assert_eq!(conversation, format!("studio/D1/{thread}"));

    // What is said while Gate is away arrives once it is back, and nothing twice.
    gate.stop().await;
    board.say(Speaker::Other, "#proofs", None, "They are wet.");
    let gate = Gate::start(settings(dir.path(), key(), &board))
        .await
        .unwrap();
    let events = arrived(&gate).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].provenance.who, Author::Other);
    assert_eq!(events[0].body["direct"], false);
    assert_eq!(events[0].body["channel_name"], "#proofs");
    gate.stop().await;

    let found = erase::find(dir.path(), "They are wet.").unwrap();
    let ids: Vec<_> = found.into_iter().map(|one| one.id).collect();
    assert_eq!(erase::remove(dir.path(), &ids).unwrap().erased, ids);
    assert_eq!(erase::find(dir.path(), "They are wet.").unwrap(), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_connects_an_account_from_its_page_to_the_end() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let origin = format!("http://localhost:{port}");
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let mut settings = settings(dir.path(), given(), &board);
    settings.web.origin = origin.clone();
    let gate = Gate::start(settings).await.unwrap();
    let site = gate.router();
    tokio::spawn(async move { axum::serve(listener, site).await });
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let fill_in = async |post_to: &str, field: &str, value: &str| {
        let form = http
            .post(format!("{origin}{post_to}"))
            .header("origin", &origin)
            .form(&[(field, value)]);
        let sent = form.send().await.unwrap();
        reqwest::Url::parse(sent.headers()["location"].to_str().unwrap()).unwrap()
    };
    let word = |url: &reqwest::Url, name: &str| {
        let mut words = url.query_pairs();
        words
            .find(|(one, _)| one == name)
            .map(|(_, word)| word.into_owned())
    };
    let new = |name: &str, person: Option<&str>| NewAccount {
        name: name.into(),
        service: board.connector().service().into(),
        person: person.map(Into::into),
        replace: false,
    };
    let by = Confirmed::by_the_person;

    let form = gate
        .begin_keys(new("studio", Some("rin")), "/accounts", by())
        .unwrap();
    assert_eq!(form.fields, ["pin"]);
    let refused = fill_in(&form.post_to, "pin", "wrong").await;
    assert_eq!(word(&refused, "failed").as_deref(), Some("service_refused"));
    let form = gate
        .begin_keys(new("studio", Some("rin")), "/accounts", by())
        .unwrap();
    let connected = fill_in(&form.post_to, "pin", "4711").await;
    let studio = &gate.accounts()[0];
    assert_eq!(
        word(&connected, "connected").as_deref(),
        Some(studio.id.as_str())
    );

    let form = gate
        .begin_sign_in(new("press", None), "/signed-in", by())
        .unwrap();
    assert_eq!(form.fields, ["setup"]);
    let there = fill_in(&form.post_to, "setup", "4712").await;
    // The person's browser is at the service now, and comes back from there.
    let back = word(&there, "back").unwrap();
    assert_eq!(back, format!("{origin}/signed-in"));
    let state = word(&there, "state").unwrap();
    let answer = SignInAnswer::Code("allowed".into());
    let press = gate.finish_sign_in(&state, answer).await.unwrap();
    assert!(
        gate.accounts()
            .iter()
            .any(|one| Some(&one.id) == press.as_ref())
    );
    gate.stop().await;
}

#[tokio::test]
async fn a_program_ends_a_question_to_its_hook_as_gate_would() {
    let wait = Waiting::default();
    assert_eq!(wait.has_ended(), None);
    end(&wait, Ended::Withdrawn);
    assert_eq!(wait.ended().await, Ended::Withdrawn);
    assert_eq!(wait.has_ended(), Some(Ended::Withdrawn));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_built_for_its_tests_never_reaches_the_keychain() {
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let start = Gate::start(settings(dir.path(), KeySource::Keychain, &board)).await;
    let Err(GateError::MasterKey(why)) = start else {
        panic!("it asked the keychain");
    };
    assert_eq!(why, "a build for tests has to be given a key");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
