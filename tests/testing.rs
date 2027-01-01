//! What another program can test itself with, by nothing but what it is given.

#![cfg(feature = "testing")]

mod support;

use akasha_gate::testing::{self, Board, Next, Speaker, end};
use akasha_gate::{
    Answer, Asked, Author, Confirmed, Ended, Event, EventKind, Gate, GateError, Hook, KeySource,
    MasterKey, NewAccount, Question, Request, Said, Settings, SignInAnswer, State, Task, Waiting,
    Web, erase,
};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use support::github::{Hub, TOKEN};
use support::wall::Wall;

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

/// A Gate with nobody to judge, and its board.
async fn studio() -> (tempfile::TempDir, Board, Gate) {
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let settings = Settings {
        hooks: Vec::new(),
        ..settings(dir.path(), given(), &board)
    };
    let gate = Gate::start(settings).await.unwrap();
    board.connect(&gate, "studio").await.unwrap();
    (dir, board, gate)
}

async fn ask(gate: &Gate, tool: &str, arguments: serde_json::Value) -> Result<State, GateError> {
    let request = Request {
        account: "studio".into(),
        tool: tool.into(),
        arguments,
        said: Said::default(),
    };
    gate.call(&gate.akasha(), request, PATIENCE).await
}

/// The id of what came of a call.
async fn done(gate: &Gate, tool: &str, arguments: serde_json::Value) -> String {
    match ask(gate, tool, arguments).await.unwrap() {
        State::Done { result, .. } => result["id"].as_str().unwrap().into(),
        other => panic!("{tool}: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_posted_to_a_thread_that_is_not_there() {
    let (_dir, board, gate) = studio().await;
    let elsewhere = board.say(Speaker::Other, "#payroll", None, "Paid.");
    for (thread, code) in [
        ("one", "malformed_request"),
        ("1.2", "unknown_target"),
        (&*elsewhere, "unknown_target"),
    ] {
        let post = json!({ "to": "#proofs", "thread": thread, "text": "Dry." });
        let refused = ask(&gate, "message.post", post).await;
        assert_eq!(refused.unwrap_err().code(), code, "{thread}");
    }
    assert_eq!(board.posted().len(), 0);
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_status_stands_in_a_thread_until_it_is_taken_away_or_answered() {
    let (_dir, board, gate) = studio().await;
    let [one, two] = ["one", "two"].map(|text| board.say(Speaker::Other, "#proofs", None, text));
    let show = async |thread: &str, text: Option<&str>| {
        let mut arguments = json!({ "in": "#proofs", "thread": thread });
        if let Some(text) = text {
            arguments["text"] = text.into();
        }
        done(&gate, "status.show", arguments).await
    };
    let shown = || {
        let shown = board.shown().into_iter();
        let shown = shown.map(|one| (one.place, one.thread, one.text));
        shown.collect::<Vec<_>>()
    };
    let stands = |thread: &str, text: &str| ("#proofs".to_owned(), thread.to_owned(), text.into());
    assert_eq!(
        show(&one, Some("Reading")).await,
        format!("P1/{one}:status")
    );
    show(&two, Some("Asking <mika>")).await;
    assert_eq!(
        shown(),
        [stands(&one, "Reading"), stands(&two, "Asking mika")]
    );
    // One takes the place of the other.
    show(&one, Some("Writing")).await;
    assert_eq!(
        shown(),
        [stands(&two, "Asking mika"), stands(&one, "Writing")]
    );
    show(&two, None).await;
    assert_eq!(shown(), [stands(&one, "Writing")]);
    let answer = json!({ "to": "#proofs", "thread": one, "text": "Dry." });
    done(&gate, "message.post", answer).await;
    assert_eq!(shown(), []);
    // Nothing of it was posted.
    assert_eq!(board.posted().len(), 1);

    let long = "x".repeat(51);
    for (arguments, code) in [
        (
            json!({ "in": "#proofs", "text": "Reading" }),
            "malformed_request",
        ),
        (
            json!({ "in": "#proofs", "thread": "one", "text": "Reading" }),
            "malformed_request",
        ),
        (
            json!({ "in": "#proofs", "thread": one, "text": long }),
            "malformed_request",
        ),
        (
            json!({ "in": "#proofs", "thread": one, "text": "<>" }),
            "malformed_request",
        ),
        (
            json!({ "in": "#nowhere", "thread": one, "text": "Reading" }),
            "unknown_target",
        ),
    ] {
        let refused = ask(&gate, "status.show", arguments).await;
        assert_eq!(refused.unwrap_err().code(), code);
    }
    let nowhere = json!({ "in": "#proofs", "thread": "1.2", "text": "Reading" });
    let refused = ask(&gate, "status.show", nowhere).await;
    assert_eq!(refused.unwrap_err().code(), "unknown_target");
    // Nobody can look whether it was shown.
    board.next(Next::AnswerLost);
    let lost = json!({ "in": "#proofs", "thread": two, "text": "Reading" });
    let lost = ask(&gate, "status.show", lost).await.unwrap();
    assert!(matches!(lost, State::Unknown), "{lost:?}");
    assert_eq!(shown(), [stands(&two, "Reading")]);
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_gate_posted_can_be_worded_anew_and_taken_away() {
    let (_dir, board, gate) = studio().await;
    let thread = board.say(Speaker::Other, "#proofs", None, "Are they dry?");
    let post = json!({ "to": "#proofs", "thread": thread, "text": "Somebody has to decide." });
    let posted = done(&gate, "message.post", post).await;
    let time = posted.strip_prefix("P1/").unwrap();
    let texts = || {
        let posted = board.posted().into_iter();
        posted.map(|one| one.text).collect::<Vec<_>>()
    };

    // By its whole id, by its time alone, and by the id of an earlier update.
    let updated = format!("{posted}:update");
    for (message, text) in [
        (&*posted, "It was decided."),
        (time, "Yes."),
        (&updated, "No."),
    ] {
        let update = json!({ "in": "#proofs", "message": message, "text": text });
        assert_eq!(done(&gate, "message.update", update).await, updated);
        assert_eq!(texts(), [text]);
    }
    assert_eq!(board.posted()[0].thread.as_ref(), Some(&thread));

    let long = "x".repeat(4001);
    let theirs = format!("P1/{thread}");
    for (tool, arguments, code) in [
        (
            "message.update",
            json!({ "in": "#proofs", "message": theirs, "text": "Yes" }),
            "not_allowed",
        ),
        (
            "message.remove",
            json!({ "in": "#proofs", "message": theirs }),
            "not_allowed",
        ),
        (
            "message.remove",
            json!({ "in": "#proofs", "message": "1.2" }),
            "unknown_target",
        ),
        (
            "message.remove",
            json!({ "in": "#proofs", "message": "first" }),
            "malformed_request",
        ),
        // Without `in` it is the direct conversation.
        (
            "message.remove",
            json!({ "message": posted }),
            "malformed_request",
        ),
        (
            "message.remove",
            json!({ "message": time }),
            "unknown_target",
        ),
        (
            "message.update",
            json!({ "in": "#proofs", "message": time }),
            "malformed_request",
        ),
        (
            "message.update",
            json!({ "in": "#proofs", "message": time, "text": long }),
            "malformed_request",
        ),
    ] {
        let refused = ask(&gate, tool, arguments.clone()).await;
        assert_eq!(refused.unwrap_err().code(), code, "{tool} {arguments}");
    }
    assert_eq!(texts(), ["No."]);

    // Gate finds out what came of one whose answer was lost.
    board.next(Next::AnswerLost);
    let update = json!({ "in": "#proofs", "message": posted, "text": "Maybe." });
    assert_eq!(done(&gate, "message.update", update).await, updated);
    board.next(Next::Lost);
    let update = json!({ "in": "#proofs", "message": posted, "text": "Never." });
    let lost = ask(&gate, "message.update", update).await.unwrap();
    assert!(matches!(lost, State::Unknown), "{lost:?}");
    assert_eq!(texts(), ["Maybe."]);
    // A service gives back a text without the line end it was sent with.
    board.next(Next::Lost);
    let update = json!({ "in": "#proofs", "message": posted, "text": "Maybe.\n" });
    assert_eq!(done(&gate, "message.update", update).await, updated);
    board.next(Next::AnswerLost);
    let remove = json!({ "in": "#proofs", "message": posted });
    assert_eq!(
        done(&gate, "message.remove", remove.clone()).await,
        format!("{posted}:remove")
    );
    assert!(texts().is_empty());
    let State::Done { result, .. } = ask(&gate, "messages.list", json!({ "in": "#proofs" }))
        .await
        .unwrap()
    else {
        panic!("the messages were not read");
    };
    assert_eq!(result["messages"].as_array().unwrap().len(), 1);
    let again = ask(
        &gate,
        "message.update",
        json!({ "in": "#proofs", "message": time, "text": "x" }),
    )
    .await;
    assert_eq!(again.unwrap_err().code(), "unknown_target");
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn somebody_names_the_secretary_in_a_channel() {
    let (_dir, board, gate) = studio().await;
    let thread = board.say(Speaker::Other, "#proofs", None, "They are wet.");
    board.mention(Speaker::Person, "#proofs", Some(&thread), "Ask Jun.");
    let mut told = Vec::new();
    while told.len() < 2 {
        told.extend(arrived(&gate).await);
    }
    let words = |one: &Event| (one.body["mentions"].clone(), one.body["named"].clone());
    assert_eq!(words(&told[0]), (json!(false), json!(false)));
    assert_eq!(words(&told[1]), (json!(true), json!(true)));
    assert_eq!(told[1].body["text"], "Ask Jun.");
    assert_eq!(told[1].body["conversation"], format!("studio/P1/{thread}"));
    assert_eq!(told[1].provenance.who, Author::Person);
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

/// The program's site, with the paths of Gate in it.
struct Site {
    origin: String,
    listener: tokio::net::TcpListener,
}

impl Site {
    async fn open() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        Self {
            origin: format!("http://localhost:{port}"),
            listener,
        }
    }

    /// Starts a Gate there, and gives back how to send it a form. That tells
    /// where the browser goes from there.
    async fn start(
        self,
        mut settings: Settings,
    ) -> (Gate, impl AsyncFn(&str, &str, &str) -> reqwest::Url) {
        let Self { origin, listener } = self;
        settings.web.origin = origin.clone();
        let gate = Gate::start(settings).await.unwrap();
        let site = gate.router();
        tokio::spawn(async move { axum::serve(listener, site).await });
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let fill_in = async move |post_to: &str, field: &str, value: &str| {
            let form = http
                .post(format!("{origin}{post_to}"))
                .header("origin", &origin)
                .form(&[(field, value)]);
            let sent = form.send().await.unwrap();
            reqwest::Url::parse(sent.headers()["location"].to_str().unwrap()).unwrap()
        };
        (gate, fill_in)
    }
}

fn word(url: &reqwest::Url, name: &str) -> Option<String> {
    let mut words = url.query_pairs();
    words
        .find(|(one, _)| one == name)
        .map(|(_, word)| word.into_owned())
}

/// The trouble of the account of this name.
fn trouble(gate: &Gate, name: &str) -> Option<String> {
    let mut accounts = gate.accounts().into_iter();
    let account = accounts.find(|one| one.name == name).unwrap();
    account.trouble.map(|code| code.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_sees_a_sign_in_end_and_has_the_person_sign_in_again() {
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let master = MasterKey::generate();
    let key = || KeySource::Given(MasterKey::parse(&master).unwrap());
    let gate = Gate::start(settings(dir.path(), key(), &board))
        .await
        .unwrap();
    let studio = board.connect(&gate, "studio").await.unwrap();
    board.connect(&gate, "press").await.unwrap();
    board.say(Speaker::Other, "#proofs", None, "Are they dry?");
    let mut told = 0;
    while told < 2 {
        told += arrived(&gate).await.len();
    }
    assert_eq!(trouble(&gate, "studio"), None);

    board.end_sign_in("studio");
    assert_eq!(trouble(&gate, "studio").as_deref(), Some("sign_in_ended"));
    assert_eq!(trouble(&gate, "press"), None);
    let list = json!({ "in": "#proofs" });
    for (tool, arguments) in [
        ("message.post", json!({ "to": "#proofs", "text": "Dry." })),
        ("messages.list", list.clone()),
    ] {
        let refused = ask(&gate, tool, arguments).await.unwrap_err();
        assert!(refused.to_string().contains("sign_in_ended"), "{refused}");
    }

    let listens = || {
        let mut accounts = gate.accounts().into_iter();
        accounts.any(|one| one.id == studio && one.listening)
    };
    tokio::time::timeout(PATIENCE, async {
        while listens() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("it still listens");

    // It does not come back by itself, nor is anything heard of the service.
    gate.stop().await;
    let (gate, fill_in) = Site::open()
        .await
        .start(settings(dir.path(), key(), &board))
        .await;
    assert_eq!(trouble(&gate, "studio").as_deref(), Some("sign_in_ended"));
    board.say(Speaker::Other, "#proofs", None, "They are wet.");
    let accounts = |events: &[Event]| {
        let names = events.iter().map(|one| one.account.name.clone());
        names.collect::<Vec<_>>()
    };
    assert_eq!(accounts(&arrived(&gate).await), ["press"]);

    let by = Confirmed::by_the_person();
    let form = gate.begin_sign_in_again(&studio, "/signed-in", by).unwrap();
    let there = fill_in(&form.post_to, "setup", "4712").await;
    let state = word(&there, "state").unwrap();
    let answer = SignInAnswer::Code {
        code: "allowed".into(),
        issuer: None,
    };
    let again = gate.finish_sign_in(&state, answer).await.unwrap();
    assert_eq!(again, Some(studio));
    assert_eq!(trouble(&gate, "studio"), None);
    assert_eq!(accounts(&arrived(&gate).await), ["studio"]);
    let read = ask(&gate, "messages.list", list).await.unwrap();
    assert!(matches!(read, State::Done { .. }), "{read:?}");
    // It can end once more.
    board.end_sign_in("studio");
    assert_eq!(trouble(&gate, "studio").as_deref(), Some("sign_in_ended"));
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_that_ended_does_not_take_the_place_of_one_that_works() {
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let site = Site::open().await;
    let (gate, fill_in) = site.start(settings(dir.path(), given(), &board)).await;
    let studio = board.connect(&gate, "studio").await.unwrap();
    let rekey = async |pin: &str| {
        let form = gate.begin_rekey(&studio, "/accounts", Confirmed::by_the_person());
        let there = fill_in(&form.unwrap().post_to, "pin", pin).await;
        word(&there, "failed")
    };
    assert_eq!(rekey("first").await, None);
    board.end_sign_in("studio");
    assert_eq!(rekey("first").await.as_deref(), Some("service_refused"));
    assert_eq!(trouble(&gate, "studio").as_deref(), Some("sign_in_ended"));
    assert_eq!(rekey("second").await, None);
    assert_eq!(trouble(&gate, "studio"), None);
    assert_eq!(rekey("first").await.as_deref(), Some("service_refused"));
    assert_eq!(trouble(&gate, "studio"), None);

    // It ends for every account that uses it.
    let press = NewAccount {
        name: "press".into(),
        service: board.connector().service().into(),
        person: Some("jun".into()),
        description: None,
        replace: false,
    };
    let form = gate.begin_keys(press, "/accounts", Confirmed::by_the_person());
    let there = fill_in(&form.unwrap().post_to, "pin", "second").await;
    assert_eq!(word(&there, "failed"), None);
    board.end_sign_in("studio");
    assert_eq!(trouble(&gate, "press").as_deref(), Some("sign_in_ended"));
    gate.stop().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_ends_where_another_key_could_not_be_kept() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let site = Site::open().await;
    let (gate, fill_in) = site.start(settings(dir.path(), given(), &board)).await;
    let studio = board.connect(&gate, "studio").await.unwrap();
    let vault = dir.path().join("local/vault");
    let allow = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&vault, mode).unwrap();
    };
    allow(0o500);
    let form = gate.begin_rekey(&studio, "/accounts", Confirmed::by_the_person());
    let there = fill_in(&form.unwrap().post_to, "pin", "second").await;
    allow(0o700);
    assert!(word(&there, "failed").is_some(), "{there}");
    board.end_sign_in("studio");
    assert_eq!(trouble(&gate, "studio").as_deref(), Some("sign_in_ended"));
    gate.stop().await;
}

/// Lets everything pass, by when the sign-in ended.
struct Late(Board);

impl Hook for Late {
    fn name(&self) -> &str {
        "late"
    }

    fn ask<'a>(&'a self, _question: &'a Question, _wait: &'a Waiting) -> Task<'a, Answer> {
        self.0.end_sign_in("studio");
        Box::pin(async { Answer::Pass })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_waited_until_the_sign_in_ended_fails() {
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let settings = Settings {
        hooks: vec![Arc::new(Late(board.clone()))],
        ..settings(dir.path(), given(), &board)
    };
    let gate = Gate::start(settings).await.unwrap();
    board.connect(&gate, "studio").await.unwrap();
    let failed = post(&gate, "#proofs", "Dry.").await;
    let State::Failed { code } = &failed else {
        panic!("{failed:?}");
    };
    assert_eq!(code.to_string(), "sign_in_ended");
    assert_eq!(board.posted(), []);
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_connects_an_account_from_its_page_to_the_end() {
    let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
    let site = Site::open().await;
    let origin = site.origin.clone();
    let (gate, fill_in) = site.start(settings(dir.path(), given(), &board)).await;
    let new = |name: &str, person: Option<&str>| NewAccount {
        name: name.into(),
        service: board.connector().service().into(),
        person: person.map(Into::into),
        description: None,
        replace: false,
    };
    let by = Confirmed::by_the_person;

    let form = gate
        .begin_keys(new("studio", Some("jun")), "/accounts", by())
        .unwrap();
    assert_eq!(form.fields, ["pin"]);
    let refused = fill_in(&form.post_to, "pin", "wrong").await;
    assert_eq!(word(&refused, "failed").as_deref(), Some("service_refused"));
    let form = gate
        .begin_keys(new("studio", Some("jun")), "/accounts", by())
        .unwrap();
    let connected = fill_in(&form.post_to, "pin", "4711").await;
    let studio = &gate.accounts()[0];
    assert_eq!(
        word(&connected, "connected").as_deref(),
        Some(studio.id.as_str())
    );

    // It stays the same account with keys that took the place of others.
    let studio = studio.id.clone();
    let form = gate.begin_rekey(&studio, "/accounts", by()).unwrap();
    let anew = fill_in(&form.post_to, "pin", "4713").await;
    assert_eq!(word(&anew, "failed"), None);
    assert_eq!(word(&anew, "connected").as_deref(), Some(studio.as_str()));

    let form = gate
        .begin_sign_in(new("press", None), "/signed-in", by())
        .unwrap();
    assert_eq!(form.fields, ["setup"]);
    let there = fill_in(&form.post_to, "setup", "4712").await;
    // The person's browser is at the service now, and comes back from there.
    let back = word(&there, "back").unwrap();
    assert_eq!(back, format!("{origin}/signed-in"));
    let state = word(&there, "state").unwrap();
    let answer = SignInAnswer::Code {
        code: "allowed".into(),
        issuer: None,
    };
    let press = gate.finish_sign_in(&state, answer).await.unwrap();
    let press = press.unwrap();
    let ids = || gate.accounts().into_iter().map(|one| one.id);
    assert!(ids().any(|id| id == press));

    // Signing in again leaves it the same account, and takes nobody else's.
    for (account, came) in [(&press, Ok(())), (&studio, Err("account_differs"))] {
        let form = gate.begin_sign_in_again(account, "/signed-in", by());
        let there = fill_in(&form.unwrap().post_to, "setup", "4712").await;
        let state = word(&there, "state").unwrap();
        let answer = SignInAnswer::Code {
            code: "allowed".into(),
            issuer: None,
        };
        let again = gate.finish_sign_in(&state, answer).await;
        match came {
            Ok(()) => assert_eq!(again.unwrap().as_ref(), Some(account)),
            Err(code) => assert_eq!(again.unwrap_err().code(), code),
        }
        assert_eq!(ids().count(), 2);
    }
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_brings_a_stand_in_for_github() {
    let (dir, there) = (tempfile::tempdir().unwrap(), Hub::open().await);
    let port = there.api().rsplit(':').next().unwrap().parse().unwrap();
    let hub = testing::Hub::at(port);
    let gate = Gate::start(Settings {
        connectors: vec![hub.connector()],
        ..settings(dir.path(), given(), &Board::new())
    });
    let gate = gate.await.unwrap();
    let account = hub.connect(&gate, "hub", TOKEN).await.unwrap();
    let press = gate.target(&account, "acme/press").await.unwrap();
    assert_eq!(press.unwrap().id, "repo:3");
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_has_a_described_service_stand_on_its_own_machine() {
    let (dir, wall) = (tempfile::tempdir().unwrap(), Wall::open().await);
    let token = "fictional-token-of-rin";
    wall.room().tokens.push(token.into());
    let port = wall.at.rsplit(':').next().unwrap().parse().unwrap();
    let linear = testing::Described::at("linear", port);
    assert_eq!(linear.connector().service(), "linear");
    let gate = Gate::start(Settings {
        connectors: vec![linear.connector()],
        ..settings(dir.path(), given(), &Board::new())
    });
    let gate = gate.await.unwrap();
    let account = linear.connect(&gate, "plans", token).await.unwrap();
    let tools = gate.tools(&account).unwrap();
    assert!(tools.iter().any(|tool| tool.name == "pin"));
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
