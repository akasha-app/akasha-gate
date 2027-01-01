#![allow(dead_code)]

pub mod ai;
pub mod board;
pub mod github;
pub mod github_boards;
pub mod hub;
pub mod log;
pub mod shelf;
pub mod slack;
pub mod wall;
pub mod web;

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Connector, Task};
use akasha_gate_core::{
    About, Answer, Asked, Asker, CallId, Ended, Filter, Gate, Hook, Question, ReceiverName,
    Request, RunId, Said, Settings, Subject, Waiting,
};
use akasha_gate_vault::MasterKey;
use akasha_gate_vault::keys::KeyStore;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

/// The same key in every run of a test, and never the person's keychain.
pub struct Pocket(pub String);

impl KeyStore for Pocket {
    fn load(&self) -> Result<Option<MasterKey>> {
        MasterKey::parse(&self.0).map(Some)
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

/// Whoever gets what arrives, where a test names nobody else.
pub fn akasha() -> ReceiverName {
    "akasha".into()
}

pub struct Desk {
    pub dir: tempfile::TempDir,
    pub key: String,
    pub watch: Watch,
    pub connectors: Vec<Arc<dyn Connector>>,
    pub hooks: Vec<Arc<dyn Hook>>,
    pub receivers: Vec<ReceiverName>,
}

impl Desk {
    pub fn new(connectors: Vec<Arc<dyn Connector>>) -> Self {
        Self {
            dir: short_dir(),
            key: MasterKey::generate(),
            watch: Watch::new(),
            connectors,
            hooks: Vec::new(),
            receivers: vec![akasha()],
        }
    }

    pub fn with(mut self, hook: &Arc<Judge>) -> Self {
        self.hooks.push(hook.clone());
        self
    }

    pub fn settings(&self) -> Settings {
        let watch = self.watch.clone();
        Settings {
            clock: Arc::new(move || watch.now()),
            pace: Duration::from_millis(50),
            hooks: self.hooks.clone(),
            receivers: self.receivers.clone(),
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

    pub async fn again(&self, gate: Gate) -> Gate {
        gate.stop().await;
        drop(gate);
        self.gate().await
    }

    pub fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }
}

/// A question a [`Judge`] left to the test.
pub struct Put {
    pub question: Question,
    answer: oneshot::Sender<Answer>,
}

impl Put {
    /// False where nobody waits for it any more.
    pub fn answer(self, answer: Answer) -> bool {
        self.answer.send(answer).is_ok()
    }

    pub fn pass(self) -> bool {
        self.answer(Answer::Pass)
    }
}

type Decide = Box<dyn Fn(&Question) -> Option<Answer> + Send + Sync>;

/// A hook that notes what it is asked, and answers by a function or leaves the
/// answer to the test.
pub struct Judge {
    name: String,
    about: Vec<About>,
    later: bool,
    decide: Decide,
    asked: Mutex<Vec<Question>>,
    open: Mutex<Vec<Put>>,
    ended: Mutex<Vec<Ended>>,
}

impl Judge {
    pub fn deciding(
        name: &str,
        about: &[About],
        decide: impl Fn(&Question) -> Option<Answer> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self::made(name, about, false, Box::new(decide)))
    }

    /// Leaves every answer to the test.
    pub fn open(name: &str, about: &[About]) -> Arc<Self> {
        Self::deciding(name, about, |_| None)
    }

    /// The same, and says that it takes long.
    pub fn slow(name: &str, about: &[About]) -> Arc<Self> {
        Arc::new(Self::made(name, about, true, Box::new(|_| None)))
    }

    fn made(name: &str, about: &[About], later: bool, decide: Decide) -> Self {
        Self {
            name: name.into(),
            about: about.to_vec(),
            later,
            decide,
            asked: Mutex::default(),
            open: Mutex::default(),
            ended: Mutex::default(),
        }
    }

    pub fn asked(&self) -> Vec<Question> {
        self.asked.lock().unwrap().clone()
    }

    pub fn ended(&self) -> Vec<Ended> {
        self.ended.lock().unwrap().clone()
    }

    /// The oldest question that waits for the test.
    pub async fn next(&self) -> Put {
        eventually(&format!("{} is asked", self.name), async || {
            let mut open = self.open.lock().unwrap();
            open.retain(|put| !put.answer.is_closed());
            (!open.is_empty()).then(|| open.remove(0))
        })
        .await
    }
}

impl Hook for Judge {
    fn name(&self) -> &str {
        &self.name
    }

    fn about(&self) -> &[About] {
        &self.about
    }

    fn ask<'a>(&'a self, question: &'a Question, wait: &'a Waiting) -> Task<'a, Answer> {
        Box::pin(async move {
            self.asked.lock().unwrap().push(question.clone());
            if let Some(answer) = (self.decide)(question) {
                return answer;
            }
            if self.later {
                wait.later();
            }
            let (answer, mut answered) = oneshot::channel();
            self.open.lock().unwrap().push(Put {
                question: question.clone(),
                answer,
            });
            let said = async {
                match (&mut answered).await {
                    Ok(answer) => answer,
                    // The test only looked at the question.
                    Err(_) => std::future::pending().await,
                }
            };
            let ended = tokio::select! {
                answer = said => return answer,
                ended = wait.ended() => ended,
            };
            self.ended.lock().unwrap().push(ended);
            drop(answered);
            std::future::pending().await
        })
    }
}

pub fn stop(code: &str) -> Answer {
    Answer::Stop {
        code: code.parse().unwrap(),
        say: None,
    }
}

pub fn rewrite(value: Value) -> Answer {
    Answer::Rewrite { value, say: None }
}

/// The arguments, the result or the event a question is about.
pub fn asked_about(question: &Question) -> Value {
    match &question.about {
        Asked::Out(call) => call.arguments.clone(),
        Asked::Result(_, outcome) => outcome.result.clone(),
        Asked::Event(event) => json!(event),
        _ => unreachable!(),
    }
}

pub async fn person(gate: &Gate, request: Value) -> Result<Value> {
    gate.command(&request).await
}

pub fn request(account: &str, tool: &str, key: &str, arguments: Value) -> Request {
    Request {
        account: account.into(),
        tool: tool.into(),
        arguments,
        said: Said {
            key: Some(key.into()),
            ..Said::default()
        },
    }
}

pub async fn call_for(
    gate: &Gate,
    asker: &Asker,
    request: Request,
    patience: Duration,
) -> Result<Value> {
    let key = request.said.key.clone().unwrap();
    let state = gate.call(asker, request, patience).await?;
    let (state, mut view) = (json!(state), keyed(gate, asker, &key));
    // It may have gone on since. What was answered is what counts.
    for name in ["state", "result", "withheld", "hook", "code", "say"] {
        view[name] = state[name].clone();
    }
    Ok(view)
}

/// The latest call this key stands for.
fn keyed(gate: &Gate, asker: &Asker, key: &str) -> Value {
    let filter = Filter {
        key: Some(key.into()),
        ..Filter::default()
    };
    json!(gate.calls(asker, filter).unwrap()[0])
}

/// Calls, waits for the end or for a hook that takes long, and shows the call.
pub async fn act(gate: &Gate, asker: &Asker, request: Request) -> Value {
    call_for(gate, asker, request, Duration::from_secs(10))
        .await
        .unwrap()
}

/// Calls without waiting for anything.
pub async fn begin(gate: &Gate, asker: &Asker, request: Request) -> Value {
    call_for(gate, asker, request, Duration::ZERO)
        .await
        .unwrap()
}

pub async fn refused(gate: &Gate, asker: &Asker, request: Request) -> &'static str {
    let answer = gate.call(asker, request, Duration::from_secs(10)).await;
    answer.unwrap_err().code()
}

pub fn id_of(call: &Value) -> CallId {
    call["id"].as_str().unwrap().into()
}

pub fn shown(gate: &Gate, call: &Value) -> Value {
    json!(gate.call_state(&gate.person(), id_of(call)).unwrap())
}

pub fn open_run(gate: &Gate, subject: Subject) -> (RunId, Asker) {
    let (id, token) = gate.open_run(subject).unwrap();
    (id, gate.asker_of(token.expose()).unwrap())
}

pub fn run_for_task(gate: &Gate, task: &str) -> Asker {
    open_run(gate, Subject::Task(task.into())).1
}

/// Opens a run for the conversation the words came in.
pub fn run_for(gate: &Gate, words: &Value) -> Asker {
    let conversation = words["body"]["conversation"].as_str().unwrap();
    open_run(gate, Subject::Conversation(conversation.into())).1
}

/// Reads the call again until it stands as expected.
pub async fn until_state(gate: &Gate, call: &Value, state: &str) -> Value {
    eventually(&format!("call {} is {state}", call["id"]), async || {
        let shown = shown(gate, call);
        (shown["state"] == state).then_some(shown)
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
pub fn code<T: std::fmt::Debug>(result: Result<T>) -> &'static str {
    match result {
        Ok(answer) => panic!("it was answered: {answer:?}"),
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

#[track_caller]
pub fn nowhere_on_disk(dir: &Path, text: &str) {
    for (path, bytes) in files(dir) {
        let found = bytes
            .windows(text.len())
            .any(|part| part == text.as_bytes());
        assert!(!found, "{}", path.display());
    }
}

/// A Gate connected to the stand-in for Slack, and listening to it.
pub async fn office() -> (slack::Workspace, Desk, Gate) {
    office_with(|desk| desk).await
}

pub async fn office_with(made: impl FnOnce(Desk) -> Desk) -> (slack::Workspace, Desk, Gate) {
    let workspace = slack::Workspace::open().await;
    let desk = made(Desk::new(vec![workspace.connector()]));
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
        gate.accounts()[0].listening.then_some(())
    })
    .await;
}

/// Reads something as Akasha, and gives the code where it failed.
pub async fn read_from(
    gate: &Gate,
    account: &str,
    tool: &str,
    arguments: Value,
) -> Result<Value, String> {
    read_as(gate, &gate.akasha(), account, tool, arguments).await
}

pub async fn read_as(
    gate: &Gate,
    asker: &Asker,
    account: &str,
    tool: &str,
    arguments: Value,
) -> Result<Value, String> {
    let request = Request {
        account: account.into(),
        tool: tool.into(),
        arguments,
        said: Said::default(),
    };
    let state = gate.call(asker, request, Duration::from_secs(10)).await;
    let state = json!(state.map_err(|error| error.code().to_owned())?);
    match state["state"] == "done" {
        true => Ok(state["result"].clone()),
        false => Err(state["code"].as_str().unwrap_or_default().into()),
    }
}

/// What nobody has confirmed yet.
pub async fn arrivals(gate: &Gate) -> Vec<Value> {
    arrivals_for(gate, &akasha()).await
}

pub async fn arrivals_for(gate: &Gate, who: &ReceiverName) -> Vec<Value> {
    let events = gate.events(who, 1000, Duration::ZERO).await.unwrap();
    events.iter().map(|event| json!(event)).collect()
}

pub fn confirm(gate: &Gate, event: &Value) {
    let id = event["id"].as_str().unwrap().into();
    let unknown = gate.confirm(&akasha(), &[id]).unwrap();
    assert!(unknown.is_empty(), "{unknown:?}");
}

/// Waits for an arrival that fits and leaves it unconfirmed.
pub async fn arrival(gate: &Gate, fits: impl Fn(&Value) -> bool) -> Value {
    eventually("it arrives", async || {
        arrivals(gate).await.into_iter().find(&fits)
    })
    .await
}

pub async fn arrival_of(gate: &Gate, text: &str) -> Value {
    arrival(gate, |one| one["body"]["text"] == text).await
}

pub async fn outcome(gate: &Gate) -> Value {
    arrival(gate, |one| one["kind"] == "outcome").await
}

/// The texts of what arrived, in order.
pub fn texts(arrivals: &[Value]) -> Vec<&str> {
    arrivals
        .iter()
        .map(|one| one["body"]["text"].as_str().unwrap_or("(gap)"))
        .collect()
}

/// Checks that what is kept of a change after its texts are erased tells
/// nothing.
pub fn ids_tell_nothing(change: &Value, words: &[&str]) {
    for id in [&change["id"], &change["body"]["item"]["id"]] {
        let id = id.as_str().unwrap();
        assert!(!words.iter().any(|word| id.contains(word)), "{id}");
    }
}

/// What the person said and nobody has confirmed yet.
pub async fn said(gate: &Gate) -> Vec<Value> {
    let mut arrivals = arrivals(gate).await;
    arrivals.retain(|one| one["provenance"]["who"] == "person");
    arrivals
}

pub fn say(key: &str, text: &str) -> Request {
    request("studio", "message.post", key, json!({ "text": text }))
}

pub fn say_in(key: &str, to: &str, text: &str) -> Request {
    let mut request = say(key, text);
    request.arguments["to"] = to.into();
    request
}

/// Gives what is under way time to happen, to see that it does not.
pub async fn a_while() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

/// Ends this process by a signal nothing can catch, so that no destructor
/// tidies up. It can be a while until that takes effect.
pub fn kill_myself() -> ! {
    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    loop {
        std::thread::park();
    }
}
