//! Another program with a Gate within itself. Only the connectors are made up,
//! which no other program can bring.

use super::Connector;
use crate::support::board::Board;
use crate::support::shelf::Shelf;
use crate::support::{code, nowhere_on_disk, short_dir};
use crate::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(20);

/// Corrects what goes out, and notes what it is asked about.
#[derive(Default)]
struct Desk(Mutex<Vec<String>>);

impl Hook for Desk {
    fn name(&self) -> &str {
        "desk"
    }

    fn ask<'a>(&'a self, question: &'a Question, wait: &'a Waiting) -> Task<'a, Answer> {
        Box::pin(async move {
            // As if somebody had to look at it first.
            wait.later();
            let mut asked = self.0.lock().unwrap();
            match &question.about {
                Asked::Out(call) => {
                    asked.push(format!("out {}", call.tool));
                    let mut value = call.arguments.clone();
                    value["text"] = "The proofs are dry.".into();
                    let say = Some("one word was wrong".into());
                    Answer::Rewrite { value, say }
                }
                Asked::Result(call, _) => {
                    asked.push(format!("result {}", call.tool));
                    Answer::Pass
                }
                Asked::Event(event) if event.body["text"] == "an insult" => {
                    asked.push("an insult".into());
                    let code = "insult".parse().unwrap();
                    Answer::Stop { code, say: None }
                }
                Asked::Event(_) => Answer::Pass,
                _ => unreachable!(),
            }
        })
    }
}

fn settings(dir: &std::path::Path, key: &str, connectors: Vec<Connector>) -> Settings {
    Settings {
        dir: dir.into(),
        key: KeySource::Given(MasterKey::parse(key).unwrap()),
        connectors,
        hooks: Vec::new(),
        receivers: vec!["program".into()],
        web: Web {
            origin: "http://localhost:4173".into(),
            grant_page: "/allow".into(),
        },
    }
}

async fn connect(gate: &Gate, account: &str, kind: &str, keys: Value) {
    let asked = json!({ "op": "connect", "account": account, "kind": kind, "person": "rin",
                        "keys": keys });
    gate.centre.command(&asked).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_starts_it_judges_calls_and_confirms_what_arrives_and_stops_it() {
    let (dir, key) = (short_dir(), MasterKey::generate());
    let (board, shelf, desk) = (Board::new(), Shelf::default(), Arc::new(Desk::default()));
    let connectors = vec![
        Connector(Arc::new(board.clone())),
        Connector(Arc::new(shelf.clone())),
    ];
    let gate = Gate::start(Settings {
        hooks: vec![desk.clone()],
        ..settings(dir.path(), &key, connectors)
    })
    .await
    .unwrap();
    connect(&gate, "studio", "board", json!({ "pin": "rin-4711" })).await;
    connect(&gate, "shelf", "shelf", json!({ "key": "k" })).await;

    let studio = gate.accounts().into_iter().find(|one| one.name == "studio");
    let studio = studio.unwrap();
    let proofs = gate.target(&studio.id, "#proofs").await.unwrap().unwrap();
    assert_eq!(proofs.id, "P1");
    assert_eq!(gate.target(&studio.id, "#attic").await.unwrap(), None);
    let tools = gate.tools(&studio.id).unwrap();
    let pin = tools.iter().find(|one| one.name == "note.pin").unwrap();
    assert_eq!(pin.reads_only, Some(false));
    assert!(pin.schema["properties"]["text"].is_object());

    let (run, _token) = gate.open_run(Subject::Task("12".into())).unwrap();
    let (asker, key_of_call) = (gate.akasha(), Some("a".to_owned()));
    let request = Request {
        account: "studio".into(),
        tool: "note.pin".into(),
        arguments: json!({ "to": "#proofs", "text": "The proofs are wet." }),
        said: Said {
            key: key_of_call.clone(),
            ..Said::default()
        },
    };
    gate.call(&asker, request, PATIENCE).await.unwrap();
    let outcome = {
        let events = gate.events(&"program".into(), 10, PATIENCE).await.unwrap();
        events
            .into_iter()
            .find(|one| one.kind == EventKind::Outcome)
    };
    let outcome = outcome.unwrap();
    assert_eq!(outcome.provenance.who, Author::Gate);
    let call = gate.call_state(&asker, outcome.provenance.call.unwrap());
    let call = call.unwrap();
    assert!(matches!(
        call.state,
        State::Done {
            withheld: false,
            ..
        }
    ));
    assert_eq!(call.notes[0].say, "one word was wrong");
    assert_eq!(board.pinned(), ["The proofs are dry."]);
    let filter = Filter {
        key: key_of_call,
        ..Filter::default()
    };
    assert_eq!(gate.calls(&asker, filter).unwrap(), [call]);
    assert_eq!(*desk.0.lock().unwrap(), ["out note.pin", "result note.pin"]);
    let who = "program".into();
    let ids = [outcome.id.clone()];
    assert!(gate.confirm(&who, &ids).unwrap().is_empty());

    shelf.put("1", "press", "an insult");
    let now = jiff::Timestamp::now();
    shelf.put_on("px18", now, "2", "press", "print it");
    let arrived = gate.events(&who, 10, PATIENCE).await.unwrap();
    assert_eq!(arrived.len(), 1);
    assert_eq!(arrived[0].body["text"], "print it");
    // Beside the Gate that runs, and without its key.
    let found = erase::find(dir.path(), "print it").unwrap();
    assert_eq!(found[0].id, format!("event:{}", arrived[0].id));
    let removed = erase::remove(dir.path(), &[found[0].id.clone()]).unwrap();
    assert_eq!(removed.erased, [found[0].id.clone()]);
    nowhere_on_disk(dir.path(), "print it");
    let arrived = gate.events(&who, 10, PATIENCE).await.unwrap();
    assert_eq!(arrived[0].body["text"], "");
    let ids = [arrived[0].id.clone()];
    assert!(gate.confirm(&who, &ids).unwrap().is_empty());
    let mark = EventMark(arrived[0].n);
    assert!(gate.caught_up(&who, mark).await.unwrap().held.is_empty());

    assert!(gate.close_run(&run).unwrap());
    let (ledger, _) = gate.ledger(LedgerFilter::default()).unwrap();
    assert!(ledger.iter().any(|one| one.event == "event_stopped"));
    assert_eq!(gate.status().hooks, ["desk"]);
    gate.stop().await;
    assert!(!gate.status().running);
    assert_eq!(code(gate.tools(&studio.id)), "not_running");
}
