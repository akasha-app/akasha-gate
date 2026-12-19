#![allow(dead_code)]

pub mod board;
pub mod slack;

use akasha_gate::keys::KeyStore;
use akasha_gate::{Entrance, Gate, GateError, MasterKey, Result, Settings};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The same key in every run of a test, and never the person's keychain.
pub struct Pocket(pub String);

impl KeyStore for Pocket {
    fn load(&self) -> Result<Option<String>> {
        Ok(Some(self.0.clone()))
    }
    fn save(&self, _key: &str) -> Result<()> {
        unreachable!("the pocket has a key already")
    }
}

/// A clock the test turns.
#[derive(Clone)]
pub struct Watch(Arc<Mutex<SignedDuration>>);

impl Watch {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(SignedDuration::ZERO)))
    }
    pub fn now(&self) -> Timestamp {
        Timestamp::now() + *self.0.lock().unwrap()
    }
    pub fn turn(&self, by: SignedDuration) {
        *self.0.lock().unwrap() += by;
    }
}

pub struct Desk {
    pub dir: tempfile::TempDir,
    pub key: String,
    pub watch: Watch,
    pub connectors: Vec<Arc<dyn akasha_gate::service::Connector>>,
}

impl Desk {
    pub fn new(connectors: Vec<Arc<dyn akasha_gate::service::Connector>>) -> Self {
        Self {
            dir: tempfile::Builder::new().prefix("g").tempdir().unwrap(),
            key: MasterKey::generate(),
            watch: Watch::new(),
            connectors,
        }
    }

    pub fn settings(&self) -> Settings {
        let watch = self.watch.clone();
        Settings {
            clock: Arc::new(move || watch.now()),
            pace: Duration::from_millis(50),
            ..Settings::new(
                self.dir.path().into(),
                Box::new(Pocket(self.key.clone())),
                self.connectors.clone(),
            )
        }
    }

    pub async fn gate(&self) -> Gate {
        Gate::start(self.settings()).await.unwrap()
    }

    pub fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }
}

pub async fn person(gate: &Gate, request: Value) -> Result<Value> {
    gate.call(&Entrance::Person, &request).await
}

pub async fn reflex(gate: &Gate, request: Value) -> Result<Value> {
    gate.call(&Entrance::Reflex, &request).await
}

pub async fn senses(gate: &Gate, request: Value) -> Result<Value> {
    gate.call(&Entrance::Senses, &request).await
}

pub async fn open_run(gate: &Gate, what: Value) -> Entrance {
    let mut request = what;
    request["op"] = "open-run".into();
    let opened = reflex(gate, request).await.unwrap();
    Entrance::Run(opened["run"]["id"].as_str().unwrap().into())
}

pub async fn run_for_task(gate: &Gate, task: &str) -> Entrance {
    open_run(gate, json!({ "task": task })).await
}

/// Reads the request again until it stands as expected.
pub async fn until_state(gate: &Gate, id: &Value, state: &str) -> Value {
    eventually(&format!("request {id} is {state}"), async || {
        let shown = person(gate, json!({ "op": "request", "request": id }))
            .await
            .unwrap();
        (shown["request"]["state"] == state).then_some(shown)
    })
    .await
}

pub async fn eventually<T>(what: &str, mut look: impl AsyncFnMut() -> Option<T>) -> T {
    for _ in 0..500 {
        if let Some(found) = look().await {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never: {what}");
}

#[track_caller]
pub fn code(result: Result<Value>) -> &'static str {
    match result {
        Ok(answer) => panic!("it was answered: {answer}"),
        Err(error) => GateError::code(&error),
    }
}

/// Every file below the directory, as bytes.
pub fn files(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            found.push((path, bytes));
        }
    }
    found
}

/// A Gate connected to the stand-in for Slack, and listening to it.
pub async fn office() -> (slack::Workspace, Desk, Gate) {
    let workspace = slack::Workspace::open().await;
    let desk = Desk::new(vec![workspace.connector()]);
    let gate = desk.gate().await;
    connect_slack(&gate).await;
    eventually("Gate listens", async || {
        workspace.is_listened_to().then_some(())
    })
    .await;
    (workspace, desk, gate)
}

pub async fn connect_slack(gate: &Gate) -> Value {
    person(
        gate,
        json!({ "op": "connect", "account": "studio", "kind": "slack", "person": slack::PERSON,
                "keys": { "bot": slack::BOT, "app": slack::APP } }),
    )
    .await
    .unwrap()
}

/// What the reader has not confirmed yet.
pub async fn arrivals(gate: &Gate, reader: &Entrance) -> Vec<Value> {
    let found = gate
        .call(reader, &json!({ "op": "arrivals" }))
        .await
        .unwrap();
    found["arrivals"].as_array().unwrap().clone()
}

/// Waits for an arrival that fits and leaves it unconfirmed.
pub async fn arrival(gate: &Gate, reader: &Entrance, fits: impl Fn(&Value) -> bool) -> Value {
    eventually("it arrives", async || {
        arrivals(gate, reader).await.into_iter().find(&fits)
    })
    .await
}

/// Opens a run for the conversation the words came in.
pub async fn run_for(gate: &Gate, words: &Value) -> Entrance {
    open_run(gate, json!({ "conversation": words["conversation"] })).await
}

pub fn say(key: &str, text: &str) -> Value {
    json!({ "op": "act", "account": "studio", "action": "message.post", "key": key,
            "input": { "text": text } })
}

pub fn say_in(key: &str, to: &str, text: &str) -> Value {
    let mut request = say(key, text);
    request["input"]["to"] = to.into();
    request
}

/// Gives what is under way time to happen, to see that it does not.
pub async fn a_while() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}
