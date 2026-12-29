#![allow(dead_code)]

pub mod board;
pub mod clickup;
pub mod github;
pub mod shelf;
pub mod slack;
pub mod slite;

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

/// The temporary directory macOS gives each account is too long a path for the
/// sockets of Gate.
pub fn short_dir() -> tempfile::TempDir {
    let named = || {
        let mut dir = tempfile::Builder::new();
        dir.prefix("g");
        dir
    };
    named()
        .tempdir_in("/tmp")
        .or_else(|_| named().tempdir())
        .unwrap()
}

pub struct Desk {
    pub dir: tempfile::TempDir,
    pub key: String,
    pub watch: Watch,
    pub connectors: Vec<Arc<dyn akasha_gate::service::Connector>>,
    /// How long `act` waits. None by default, so that a test sees every state.
    pub patience: Duration,
}

impl Desk {
    pub fn new(connectors: Vec<Arc<dyn akasha_gate::service::Connector>>) -> Self {
        Self {
            dir: short_dir(),
            key: MasterKey::generate(),
            watch: Watch::new(),
            connectors,
            patience: Duration::ZERO,
        }
    }

    pub fn settings(&self) -> Settings {
        let watch = self.watch.clone();
        Settings {
            clock: Arc::new(move || watch.now()),
            pace: Duration::from_millis(50),
            patience: self.patience,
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

pub async fn akasha(gate: &Gate, request: Value) -> Result<Value> {
    gate.call(&Entrance::Akasha, &request).await
}

pub async fn judge(gate: &Gate, request: &Value, verdict: &str) -> Result<Value> {
    let why = "because it follows";
    akasha(
        gate,
        json!({ "op": "judge", "request": request["ref"], "verdict": verdict, "why": why }),
    )
    .await
}

pub async fn act(gate: &Gate, run: &Entrance, request: Value) -> Value {
    gate.call(run, &request).await.unwrap()["request"].clone()
}

/// Asks to act, with a model that leaves everything to the person.
pub async fn asked(gate: &Gate, run: &Entrance, request: Value) -> Value {
    let request = act(gate, run, request).await;
    match request["state"] == "judging" {
        true => judge(gate, &request, "ask").await.unwrap()["request"].clone(),
        false => request,
    }
}

pub async fn approve(gate: &Gate, request: &Value) {
    person(gate, json!({ "op": "approve", "request": request["ref"] }))
        .await
        .unwrap();
}

/// What waits to be decided on now.
pub async fn pending(gate: &Gate) -> Value {
    akasha(gate, json!({ "op": "pending" })).await.unwrap()
}

pub async fn open_run(gate: &Gate, what: Value) -> Entrance {
    let mut request = what;
    request["op"] = "open-run".into();
    let opened = akasha(gate, request).await.unwrap();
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

pub async fn connect(gate: &Gate, account: &str, kind: &str, token: &str) -> Result<Value> {
    let asked = json!({ "op": "connect", "account": account, "kind": kind,
                        "keys": { "token": token } });
    person(gate, asked).await
}

pub async fn listens(gate: &Gate) {
    eventually("Gate listens", async || {
        let accounts = person(gate, json!({ "op": "accounts" })).await.unwrap();
        (accounts["accounts"][0]["listening"] == true).then_some(())
    })
    .await;
}

pub async fn read_from(gate: &Gate, account: &str, action: &str, input: Value) -> Result<Value> {
    let asked = json!({ "op": "read", "account": account, "action": action, "input": input });
    Ok(akasha(gate, asked).await?["result"].clone())
}

pub fn act_in(account: &str, action: &str, input: Value) -> Value {
    json!({ "op": "act", "account": account, "action": action, "key": action, "input": input })
}

pub async fn shown(gate: &Gate, request: &Value) -> Value {
    let asked = json!({ "op": "request", "request": request["id"] });
    person(gate, asked).await.unwrap()["request"].clone()
}

/// What nobody has confirmed yet.
pub async fn arrivals(gate: &Gate) -> Vec<Value> {
    let found = akasha(gate, json!({ "op": "arrivals" })).await.unwrap();
    found["arrivals"].as_array().unwrap().clone()
}

/// Waits for an arrival that fits and leaves it unconfirmed.
pub async fn arrival(gate: &Gate, fits: impl Fn(&Value) -> bool) -> Value {
    eventually("it arrives", async || {
        arrivals(gate).await.into_iter().find(&fits)
    })
    .await
}

/// Checks that what is kept of a change after its texts are erased tells
/// nothing.
pub fn ids_tell_nothing(change: &Value, words: &[&str]) {
    for id in [&change["id"], &change["item"]["id"]] {
        let id = id.as_str().unwrap();
        assert!(!words.iter().any(|word| id.contains(word)), "{id}");
    }
}

/// What the person said and nobody has confirmed yet.
pub async fn said(gate: &Gate) -> Vec<Value> {
    let mut arrivals = arrivals(gate).await;
    arrivals.retain(|one| one["person"] == true);
    arrivals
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
