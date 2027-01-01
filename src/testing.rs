//! What a program that runs Gate within itself needs for its own tests. It is
//! there with the feature `testing`, which belongs among the
//! `dev-dependencies`: a Gate built with it never opens the keychain of the
//! system, and starts with [`KeySource::Given`](crate::KeySource::Given) alone.
//!
//! [`Board`] stands in for a service, and [`Hub`] leads the connector of
//! GitHub to a stand-in on this machine, as [`Described`] does that of a service
//! whose description comes with Gate. There is no way to bring a connector of
//! one's own, not even for a test: it would be handed the keys of accounts.

use crate::{
    AccountId, ActsAs, Connector, Ended, Gate, GateError, Reach, Reference, Result, Target, Task,
    Waiting,
};
use akasha_gate_connector::input::{self, Fields};
use akasha_gate_connector::service::{
    self, Arrival, Begun, Caller, Ear, Facts, Guide, Keys, Memory, Place, Plan, Returned, Sent,
    Service, Setup, SignedIn, Tool, What, Whose,
};
use akasha_gate_connector::twins::same_text;
use akasha_gate_connector_github::GitHub;
use jiff::Timestamp;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::watch;

/// Ends a question as Gate does when it waits no longer for the answer.
pub fn end(wait: &Waiting, why: Ended) {
    akasha_gate_core::testing::end(wait, why);
}

/// What the program's own tests let stand in for GitHub. It listens at a port of
/// this machine and has to answer as GitHub does, with the MCP server at `/mcp/`.
#[derive(Debug, Clone, Copy)]
pub struct Hub {
    port: u16,
}

impl Hub {
    pub fn at(port: u16) -> Self {
        Self { port }
    }

    /// The connector of GitHub, which finds everything there.
    pub fn connector(&self) -> Connector {
        let api = format!("http://127.0.0.1:{}", self.port);
        Connector::new(Arc::new(GitHub::at(api, Duration::from_millis(30))))
    }

    /// Connects an account with this token, as [`Board::connect`] does.
    pub async fn connect(
        &self,
        gate: &Gate,
        name: impl AsRef<str>,
        token: impl AsRef<str>,
    ) -> Result<AccountId> {
        let keys = json!({ "token": token.as_ref() });
        connect(
            gate,
            name.as_ref(),
            json!({ "kind": "github", "keys": keys }),
        )
        .await
    }
}

/// What the program's own tests let stand in for a service whose description
/// comes with Gate. It listens at a port of this machine and has to answer as an
/// MCP server does, at `/mcp`. What the description says else holds there too.
///
/// The kind `mcp` needs none of this: it takes an address on this machine.
#[derive(Clone)]
pub struct Described(akasha_gate_connector_described::Described);

impl Described {
    /// # Panics
    ///
    /// Where no description of this service comes with Gate.
    pub fn at(service: impl AsRef<str>, port: u16) -> Self {
        let address = format!("http://127.0.0.1:{port}/mcp");
        let address = address.parse().expect("an address of this machine is one");
        let found = akasha_gate_connector_described::Described::at(service.as_ref(), address);
        let found = found.expect("no description of this service comes with Gate");
        Self(found.looking_every(Duration::from_millis(30)))
    }

    /// The connector of the service, which finds its server there.
    pub fn connector(&self) -> Connector {
        Connector::new(Arc::new(self.0.clone()))
    }

    /// Connects an account with this token, as [`Board::connect`] does.
    pub async fn connect(
        &self,
        gate: &Gate,
        name: impl AsRef<str>,
        token: impl AsRef<str>,
    ) -> Result<AccountId> {
        let keys = json!({ "token": token.as_ref() });
        let kind = service::Connector::kind(&self.0);
        connect(gate, name.as_ref(), json!({ "kind": kind, "keys": keys })).await
    }
}

async fn connect(gate: &Gate, name: &str, mut asked: Value) -> Result<AccountId> {
    asked["op"] = "connect".into();
    asked["account"] = name.into();
    gate.centre().command(&asked).await?;
    let mut accounts = gate.accounts().into_iter();
    let connected = accounts.find(|one| one.name == name);
    connected.map(|one| one.id).ok_or(GateError::UnknownAccount)
}

/// A made-up service, held in memory: a place where people write to each
/// other. Its tools mean what those of the same name do in Slack:
///
/// | Tool | Arguments |
/// | --- | --- |
/// | `message.post` | `text`; `to`, `thread` |
/// | `message.update` | `message`, `text`; `in` |
/// | `message.remove` | `message`; `in` |
/// | `status.show` | `text`; `in`, `thread` |
/// | `messages.list` | `in`; `thread` |
///
/// Without `to`, or `in` for all but the list, it is about the person, or about
/// the thread of a channel the run is for. A run has of the direct conversation
/// only what belongs to its work.
///
/// | Place | Id | Who is there |
/// | --- | --- | --- |
/// | `person` | `D1` | the person, in the direct conversation |
/// | `#proofs` | `P1` | mika and jun |
/// | `#payroll` | `P2` | mika and jun |
///
/// An account of it is connected with any `pin` but `wrong`, or by signing in
/// with any `setup` but `wrong`. The link for that is not to be opened: its
/// `state` and `back` are what the service would send the browser back with.
/// [`Board::end_sign_in`] ends what the account was connected with.
#[derive(Clone, Default)]
pub struct Board(Within);

/// Who says something on a [`Board`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    /// The person Gate works for, who is called rin there.
    Person,
    /// Somebody else, who is called mika.
    Other,
}

/// What becomes of the next call that changes something, where it is not simply
/// done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// The service refuses it.
    Refused,
    /// It never arrives, and nobody can tell: it ends as `unknown`.
    Lost,
    /// It arrives and its answer is lost, so that Gate has to look for it.
    AnswerLost,
}

/// What Gate shows as under way in a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The name of the place, such as `#proofs`.
    pub place: String,
    pub thread: String,
    pub text: String,
}

/// Something Gate posted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posted {
    /// The name of the place, such as `#proofs`.
    pub place: String,
    pub thread: Option<String>,
    pub text: String,
}

impl Board {
    pub fn new() -> Self {
        Self::default()
    }

    /// The code for this one, to start a Gate with.
    pub fn connector(&self) -> Connector {
        Connector::new(Arc::new(self.0.clone()))
    }

    /// Connects an account without a page to do so from. `gate` has to have been
    /// started with [`Board::connector`].
    pub async fn connect(&self, gate: &Gate, name: impl AsRef<str>) -> Result<AccountId> {
        let asked = json!({
            "kind": KIND, "person": PERSON_THERE, "keys": { "pin": self.0.state().new_pin() },
        });
        connect(gate, name.as_ref(), asked).await
    }

    /// What Gate posted and did not take away, as it reads now, oldest first.
    pub fn posted(&self) -> Vec<Posted> {
        let state = self.0.state();
        let own = state
            .messages
            .iter()
            .filter(|one| one.mark.is_some() && !one.is_gone);
        own.map(|one| Posted {
            place: one.place.0.into(),
            thread: one.thread.clone(),
            text: one.text.clone(),
        })
        .collect()
    }

    /// Every status that stands now, the latest last.
    pub fn shown(&self) -> Vec<Shown> {
        self.0.state().shown.clone()
    }

    /// Lets the next call that changes something go wrong. More than one of these go one after the
    /// other.
    pub fn next(&self, next: Next) {
        self.0.state().next.push_back(next);
    }

    /// Ends the sign-in of the account of this name, as a service does that takes
    /// its token no more: the account has the trouble `sign_in_ended`, also once
    /// Gate runs again, and what is asked of it fails. So does every other that
    /// uses the same `pin`, which connects nothing any more. It is over when the
    /// person signed in again, or when the account was given another `pin`. What
    /// was said meanwhile arrives then.
    ///
    /// # Panics
    ///
    /// Where no account of this name was connected.
    pub fn end_sign_in(&self, account: impl AsRef<str>) {
        let name = account.as_ref();
        {
            let mut state = self.0.state();
            let pin = state.pins.get(name).cloned();
            let pin = pin.expect("an account of this name uses the board");
            state.ended.insert(pin);
        }
        // Whoever listens is to notice.
        self.0.news.send_modify(|_| {});
    }

    /// Says something in a place, which arrives in every account of this
    /// board, or once Gate runs again. Returns the time of the message, which
    /// stands for its thread.
    ///
    /// # Panics
    ///
    /// Where there is no such place.
    pub fn say(
        &self,
        by: Speaker,
        place: impl AsRef<str>,
        thread: Option<&str>,
        text: impl Into<String>,
    ) -> String {
        self.hear(by, place.as_ref(), thread, text.into(), false)
    }

    /// The same, said to the secretary by its name. The text is given on as it
    /// is, without that name in it.
    ///
    /// # Panics
    ///
    /// Where there is no such place.
    pub fn mention(
        &self,
        by: Speaker,
        place: impl AsRef<str>,
        thread: Option<&str>,
        text: impl Into<String>,
    ) -> String {
        self.hear(by, place.as_ref(), thread, text.into(), true)
    }

    fn hear(
        &self,
        by: Speaker,
        place: &str,
        thread: Option<&str>,
        text: String,
        mentions: bool,
    ) -> String {
        let place = place_of(place).expect("the board has a place of this name");
        self.0.add(Message {
            by: Some(by),
            mentions,
            ..Message::new(place, thread.map(Into::into), text)
        })
    }
}

const KIND: &str = "made-up";
const PERSON_THERE: &str = "rin";
const DIRECT: (&str, &str) = ("person", "D1");
const PLACES: &[(&str, &str)] = &[DIRECT, ("#proofs", "P1"), ("#payroll", "P2")];
const MEMBERS: [&str; 2] = ["mika", "jun"];
const UPDATE: &[&str] = &["in", "message", "text"];
const REMOVE: &[&str] = &["in", "message"];
const STATUS: &[&str] = &["in", "thread", "text"];
const ENDED: &str = "sign_in_ended";
const UPDATED: &str = ":update";
const REMOVED: &str = ":remove";

#[derive(Clone)]
struct Message {
    ts: String,
    at: Timestamp,
    place: (&'static str, &'static str),
    thread: Option<String>,
    text: String,
    by: Option<Speaker>,
    mentions: bool,
    /// What Gate left in its own.
    mark: Option<String>,
    /// It keeps its place, so that whoever listens knows how far it is.
    is_gone: bool,
}

impl Message {
    fn new(place: (&'static str, &'static str), thread: Option<String>, text: String) -> Self {
        Self {
            ts: String::new(),
            at: Timestamp::now(),
            place,
            thread,
            text,
            by: None,
            mentions: false,
            mark: None,
            is_gone: false,
        }
    }
}

#[derive(Default)]
struct State {
    messages: Vec<Message>,
    shown: Vec<Shown>,
    next: VecDeque<Next>,
    /// How many pins the board gave out itself.
    given: usize,
    /// The pin each account uses, by its name.
    pins: BTreeMap<String, String>,
    /// The pins that are taken no more.
    ended: BTreeSet<String>,
}

impl State {
    /// One no account uses or lost.
    fn new_pin(&mut self) -> String {
        loop {
            self.given += 1;
            let pin = format!("4711-{}", self.given);
            let is_used = self.pins.values().any(|one| *one == pin);
            if !is_used && !self.ended.contains(&pin) {
                return pin;
            }
        }
    }

    fn message(&mut self, place: &str, ts: &str) -> Option<&mut Message> {
        let mut messages = self.messages.iter_mut();
        messages.find(|one| one.place.1 == place && one.ts == ts && !one.is_gone)
    }

    /// Puts a status in the place of the one that stands there.
    fn show(&mut self, place: &str, thread: &str, text: &str) {
        self.shown
            .retain(|one| (&*one.place, &*one.thread) != (place, thread));
        if !text.is_empty() {
            self.shown.push(Shown {
                place: place.into(),
                thread: thread.into(),
                text: text.into(),
            });
        }
    }
}

/// Kept apart from [`Board`], so that nobody finds the code for a service in
/// what they are given.
#[derive(Clone, Default)]
struct Within {
    state: Arc<Mutex<State>>,
    /// How many messages there are.
    news: Arc<watch::Sender<usize>>,
}

fn place_of(name: &str) -> Option<(&'static str, &'static str)> {
    let mut places = PLACES.iter();
    places
        .find(|(one, id)| *one == name || *id == name)
        .copied()
}

fn target_of(name: &str) -> Result<Target> {
    let (name, id) = place_of(name).ok_or(GateError::UnknownTarget)?;
    Ok(Target {
        id: id.into(),
        name: name.into(),
        ..Target::default()
    })
}

fn reference(id: String) -> Reference {
    Reference { id, link: None }
}

/// What was done to a message is not the message, so it goes by another id.
fn changed(place: &str, ts: &str, updates: bool) -> Reference {
    let done = if updates { UPDATED } else { REMOVED };
    reference(format!("{place}/{ts}{done}"))
}

fn status_of(place: &str, thread: &str) -> Reference {
    reference(format!("{place}/{thread}:status"))
}

/// A message's own time, which is also its name.
fn is_time(text: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    text.len() <= 32
        && text
            .split_once('.')
            .is_some_and(|(seconds, rest)| digits(seconds) && digits(rest))
}

fn reach_of(target: &Target) -> Option<Reach> {
    (target.id != DIRECT.1).then(|| Reach {
        kind: "channel".into(),
        people: MEMBERS.len(),
        members: MEMBERS.map(Into::into).into(),
        ..Reach::default()
    })
}

/// The place that is named, or the one a run is for, with its thread.
fn place(name: Option<&str>, caller: &Caller) -> Result<(Target, Option<String>)> {
    let home = match caller {
        Caller::Run { home, .. } if name.is_none() => home.as_ref(),
        _ => None,
    };
    let home = home.filter(|home| home.channel != DIRECT.1);
    let or = home.map_or(DIRECT.0, |home| home.channel.as_str());
    let target = target_of(name.unwrap_or(or))?;
    Ok((target, home.map(|home| home.thread.clone())))
}

/// The thread of the direct conversation somebody may have. The rest of it is
/// for other runs.
fn own_thread(asked: Option<String>, caller: &Caller) -> Result<Option<String>> {
    let Caller::Run { home, threads } = caller else {
        return Ok(asked);
    };
    match asked {
        Some(one) if threads.contains(&one) => Ok(Some(one)),
        Some(_) => Err(GateError::NotAllowed),
        None => {
            let own = home.as_ref().filter(|home| home.channel == DIRECT.1);
            Ok(own.map(|home| home.thread.clone()))
        }
    }
}

fn not_wrong(key: &str) -> Result<()> {
    match key {
        "wrong" => Err(GateError::refused("wrong_key")),
        _ => Ok(()),
    }
}

impl Within {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, message: Message) -> String {
        let mut state = self.state();
        let ts = format!("1797671857.{:06}", state.messages.len() + 1);
        state.messages.push(Message {
            ts: ts.clone(),
            ..message
        });
        self.news.send_replace(state.messages.len());
        ts
    }
}

impl service::Connector for Within {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn keys(&self) -> &'static [&'static str] {
        &["pin"]
    }

    fn needs_person(&self) -> bool {
        true
    }

    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>> {
        Box::pin(async move {
            let pin = keys.get("pin");
            not_wrong(pin)?;
            if self.state().ended.contains(pin) {
                return Err(GateError::refused("unauthorized"));
            }
            Ok(SignedIn {
                identity: format!("board/{person}"),
                // Asked for again when the keys are replaced.
                profile: json!({ "person": person }),
                shows: json!({
                    "workspace": "The Studio", "app": "secretary",
                    "person": { "id": person, "name": person },
                }),
                position: None,
            })
        })
    }

    fn open(
        &self,
        account: &str,
        _profile: &Value,
        keys: Keys,
        _memory: Arc<dyn Memory>,
    ) -> Result<Arc<dyn Service>> {
        Ok(Arc::new(Opened {
            account: account.into(),
            pin: keys.get("pin").to_owned(),
            board: self.clone(),
        }))
    }

    fn guide(&self) -> Option<&dyn Guide> {
        Some(self)
    }
}

impl Guide for Within {
    fn keys(&self) -> &'static [&'static str] {
        &["setup"]
    }

    fn is_for_the_same(&self) -> bool {
        true
    }

    fn check(&self, _keys: &Keys) -> Result<()> {
        Ok(())
    }

    fn begin<'a>(
        &'a self,
        keys: &'a Keys,
        back: &'a str,
        state: &'a str,
    ) -> Task<'a, Result<Begun>> {
        Box::pin(async move {
            not_wrong(keys.get("setup"))?;
            let mut link = reqwest::Url::parse("https://made-up.example/allow")
                .map_err(|_| GateError::refused("no_link"))?;
            link.query_pairs_mut()
                .extend_pairs([("state", state), ("back", back)]);
            Ok(Begun::Allow {
                link: link.into(),
                setup: Arc::new(Allowed(self.clone())),
            })
        })
    }
}

struct Allowed(Within);

impl Setup for Allowed {
    fn finish<'a>(&'a self, returned: &'a Returned) -> Task<'a, Result<(Keys, String)>> {
        Box::pin(async move {
            not_wrong(&returned.code)?;
            let keys = [("pin".to_owned(), self.0.state().new_pin())];
            Ok((Keys(keys.into()), PERSON_THERE.into()))
        })
    }

    fn undo<'a>(&'a self, _connected: &'a [Keys]) -> Task<'a, Result<bool>> {
        Box::pin(async { Ok(true) })
    }
}

/// The board as one account has it.
struct Opened {
    account: String,
    pin: String,
    board: Within,
}

impl Opened {
    fn has_ended(&self) -> bool {
        self.board.state().ended.contains(&self.pin)
    }

    fn is_signed_in(&self) -> Result<()> {
        match self.has_ended() {
            true => Err(GateError::refused(ENDED)),
            false => Ok(()),
        }
    }

    /// The thread something is to go to, which has to be there.
    fn thread(
        &self,
        target: &Target,
        asked: Option<String>,
        caller: &Caller,
    ) -> Result<Option<String>> {
        if asked.as_deref().is_some_and(|thread| !is_time(thread)) {
            return Err(GateError::malformed(
                "thread must be the time of a message, such as 1797671857.000001",
            ));
        }
        if target.id == DIRECT.1 {
            return own_thread(asked, caller);
        }
        let mut state = self.board.state();
        match &asked {
            Some(thread) if state.message(&target.id, thread).is_none() => {
                Err(GateError::UnknownTarget)
            }
            _ => Ok(asked),
        }
    }

    fn plan(&self, action: &str, input: &Value, caller: &Caller) -> Result<Plan> {
        let reads = action == "messages.list";
        let fields = match reads {
            true => Fields::of(input, &["in", "thread"])?,
            false => Fields::of(input, &["to", "text", "thread"])?,
        };
        let name = match reads {
            true => Some(fields.need("in")?),
            false => fields.get("to"),
        };
        let (mut target, home) = place(name, caller)?;
        let mut thread = fields.get("thread").map(str::to_owned).or(home);
        let direct = target.id == DIRECT.1;
        if !reads {
            thread = self.thread(&target, thread, caller)?;
        } else if direct {
            thread = own_thread(thread, caller)?;
            if thread.is_none() && matches!(caller, Caller::Run { .. }) {
                return Err(GateError::NotAllowed);
            }
        }
        target.thread = thread;
        let text = match reads {
            true => "",
            false => fields.need("text")?,
        };
        Ok(Plan {
            knows_tool: true,
            action: action.into(),
            reach: reach_of(&target),
            facts: Facts {
                only_reads: Some(reads),
                reaches_others: Some(!reads && !direct),
                can_be_undone: Some(direct),
            },
            summary: match reads {
                true => "Read the messages".into(),
                false => "Post a message".into(),
            },
            notifies: Some(Vec::new()),
            shows: text.into(),
            // Gate tells calls apart by this and by the id of the target.
            payload: match reads {
                true => json!({ "thread": target.thread }),
                false => json!({ "thread": target.thread, "text": text }),
            },
            text_at: (!reads).then(|| "/text".into()),
            target: Some(target),
            claimed: Default::default(),
        })
    }

    fn plan_change(&self, action: &str, input: &Value, caller: &Caller) -> Result<Plan> {
        let updates = action == "message.update";
        let fields = Fields::of(input, if updates { UPDATE } else { REMOVE })?;
        let text = match updates {
            true => Some(fields.need("text")?),
            false => None,
        };
        if text.is_some_and(|text| text.chars().count() > 4000) {
            return Err(GateError::malformed(
                "text must be at most 4000 characters in place of another",
            ));
        }
        let message = fields.need("message")?;
        let (target, _) = place(fields.get("in"), caller)?;
        let time = match message.split_once('/') {
            Some((place, time)) if place == target.id => time.strip_suffix(UPDATED).unwrap_or(time),
            Some(_) => {
                return Err(GateError::malformed(
                    "message must be in the conversation that `in` names",
                ));
            }
            None => message,
        };
        if !is_time(time) {
            return Err(GateError::malformed(
                "message must be the time of a message, such as 1797671857.000001",
            ));
        }
        let there = self.board.state().message(&target.id, time).cloned();
        let there = there.ok_or(GateError::UnknownTarget)?;
        if there.mark.is_none() {
            return Err(GateError::NotAllowed);
        }
        let direct = target.id == DIRECT.1;
        if direct {
            let begun = there.thread.as_ref().unwrap_or(&there.ts);
            own_thread(Some(begun.clone()), caller)?;
        }
        let mut payload = json!({ "action": action, "message": time });
        if let Some(text) = text {
            payload["text"] = text.into();
        }
        Ok(Plan {
            knows_tool: true,
            action: action.into(),
            reach: reach_of(&target),
            facts: Facts {
                only_reads: Some(false),
                reaches_others: Some(!direct),
                can_be_undone: Some(updates && direct),
            },
            summary: match updates {
                true => "Word a message anew".into(),
                false => "Take a message away".into(),
            },
            notifies: Some(Vec::new()),
            shows: text.map_or(there.text, Into::into),
            payload,
            text_at: text.map(|_| "/text".into()),
            target: Some(Target {
                thread: there.thread,
                ..target
            }),
            claimed: Default::default(),
        })
    }

    fn plan_status(&self, input: &Value, caller: &Caller) -> Result<Plan> {
        let fields = Fields::of(input, STATUS)?;
        let text = fields.get("text").map(|text| text.replace(['<', '>'], ""));
        let fits = |text: &String| !text.trim().is_empty() && text.chars().count() <= 50;
        if !text.as_ref().is_none_or(fits) {
            return Err(GateError::malformed(
                "text must be 1 to 50 characters, without < and >",
            ));
        }
        let (target, home) = place(fields.get("in"), caller)?;
        let direct = target.id == DIRECT.1;
        let thread = fields.get("thread").map(str::to_owned).or(home);
        let thread = self.thread(&target, thread, caller)?;
        let thread = thread.ok_or_else(|| GateError::malformed("input needs `thread`"))?;
        Ok(Plan {
            knows_tool: true,
            action: "status.show".into(),
            reach: reach_of(&target),
            facts: Facts {
                only_reads: Some(false),
                reaches_others: Some(!direct),
                can_be_undone: Some(true),
            },
            summary: match text {
                Some(_) => "Show that something is under way".into(),
                None => "Take away what is shown as under way".into(),
            },
            notifies: Some(Vec::new()),
            shows: text.clone().unwrap_or_default(),
            // Gate tells calls apart by this and by the id of the target.
            payload: json!({ "action": "status.show", "thread": thread, "text": text }),
            text_at: text.map(|_| "/text".into()),
            target: Some(Target {
                thread: Some(thread),
                ..target
            }),
            claimed: Default::default(),
        })
    }

    fn arrival(&self, message: &Message, by: Speaker) -> Arrival {
        let (name, id) = message.place;
        let (user, by_person) = match by {
            Speaker::Person => (PERSON_THERE, true),
            Speaker::Other => (MEMBERS[0], false),
        };
        let direct = id == DIRECT.1;
        let thread = message.thread.as_ref().unwrap_or(&message.ts);
        Arrival {
            id: format!("{id}:{}", message.ts),
            what: What::New,
            message: format!("{id}:{}", message.ts),
            whose: match by {
                Speaker::Person => Whose::Person,
                Speaker::Other => Whose::Other,
            },
            direct,
            conversation: Place {
                account: self.account.clone(),
                channel: id.into(),
                thread: thread.clone(),
            },
            below: message.thread.as_ref().map(|_| format!("{id}/{thread}")),
            position: None,
            body: json!({
                "kind": "message", "at": message.at, "ts": message.ts, "channel": id,
                "channel_name": name, "thread": thread, "user": user, "user_name": user,
                "by": if by_person { "person" } else { "other" },
                "mentions": message.mentions, "named": direct || message.mentions, "text": message.text, "material": [],
            }),
        }
    }
}

impl Service for Opened {
    fn tools(&self) -> Vec<Tool> {
        let post = input::schema(&["to", "text", "thread"], &["text"]);
        let update = input::schema(UPDATE, &["message", "text"]);
        let remove = input::schema(REMOVE, &["message"]);
        let status = input::schema(STATUS, &[]);
        let list = input::schema(&["in", "thread"], &["in"]);
        vec![
            Tool::new("message.post", false, post),
            Tool::new("message.update", false, update),
            Tool::new("message.remove", false, remove),
            Tool::new("status.show", false, status),
            Tool::new("messages.list", true, list),
        ]
    }

    fn trouble(&self) -> Option<&'static str> {
        self.has_ended().then_some(ENDED)
    }

    fn acts_as(&self) -> Option<ActsAs> {
        Some(ActsAs::App)
    }

    fn target<'a>(&'a self, name: &'a str) -> Task<'a, Result<Target>> {
        Box::pin(async move {
            self.is_signed_in()?;
            target_of(name)
        })
    }

    fn plan<'a>(
        &'a self,
        action: &'a str,
        input: &'a Value,
        caller: &'a Caller,
    ) -> Task<'a, Result<Plan>> {
        Box::pin(async move {
            self.is_signed_in()?;
            match action {
                "message.update" | "message.remove" => self.plan_change(action, input, caller),
                "status.show" => self.plan_status(input, caller),
                _ => self.plan(action, input, caller),
            }
        })
    }

    fn read<'a>(&'a self, plan: &'a Plan) -> Task<'a, Result<Value>> {
        Box::pin(async move {
            self.is_signed_in()?;
            let state = self.board.state();
            let target = plan.target.clone().unwrap_or_default();
            let there = state.messages.iter().filter(|one| {
                let thread = target.thread.as_ref();
                one.place.1 == target.id
                    && !one.is_gone
                    && thread.is_none_or(|thread| {
                        *thread == one.ts || one.thread.as_ref() == Some(thread)
                    })
            });
            let messages: Vec<_> = there
                .map(|one| {
                    let user = match one.by {
                        Some(Speaker::Person) => PERSON_THERE,
                        Some(Speaker::Other) => MEMBERS[0],
                        None => "secretary",
                    };
                    json!({
                        "ts": one.ts, "user": user, "text": one.text, "thread": one.thread,
                        "own": one.mark.is_some(),
                    })
                })
                .collect();
            Ok(json!({ "messages": messages }))
        })
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
    ) -> Task<'a, Sent> {
        Box::pin(async move {
            if self.has_ended() {
                return Sent::Failed(ENDED.into());
            }
            let next = self.board.state().next.pop_front();
            match next {
                Some(Next::Refused) => return Sent::Failed("board_full".into()),
                Some(Next::Lost) => return Sent::Unknown,
                Some(Next::AnswerLost) | None => {}
            }
            let Some(place) = place_of(&target.id) else {
                return Sent::Failed("no_such_place".into());
            };
            let text = payload["text"].as_str().unwrap_or_default();
            let thread = target.thread.as_deref().unwrap_or_default();
            let about = payload["message"].as_str().unwrap_or_default();
            let done = match payload["action"].as_str() {
                Some("status.show") => {
                    self.board.state().show(place.0, thread, text);
                    status_of(place.1, thread)
                }
                Some(action) => {
                    let updates = action == "message.update";
                    let mut state = self.board.state();
                    let Some(message) = state.message(place.1, about) else {
                        return Sent::Failed("message_not_found".into());
                    };
                    match updates {
                        true => message.text = text.into(),
                        false => message.is_gone = true,
                    }
                    changed(place.1, about, updates)
                }
                None => {
                    let ts = self.board.add(Message {
                        mark: Some(mark.into()),
                        ..Message::new(place, target.thread.clone(), text.into())
                    });
                    // Whoever answers is not at it any more.
                    self.board.state().show(place.0, thread, "");
                    reference(format!("{}/{ts}", place.1))
                }
            };
            match next {
                None => Sent::Done(done),
                Some(_) => Sent::Unknown,
            }
        })
    }

    fn find<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
        _taken: &'a [String],
        _since: Timestamp,
    ) -> Task<'a, Result<Option<Reference>>> {
        Box::pin(async move {
            self.is_signed_in()?;
            let mut state = self.board.state();
            let about = payload["message"].as_str().unwrap_or_default();
            let there = state.message(&target.id, about);
            Ok(match payload["action"].as_str() {
                // As in Slack, nobody can look which one stands.
                Some("status.show") => None,
                Some("message.update") => there
                    .filter(|one| same_text(&payload["text"], &json!(one.text)))
                    .map(|_| changed(&target.id, about, true)),
                Some(_) => there.is_none().then(|| changed(&target.id, about, false)),
                None => {
                    let mut messages = state.messages.iter().filter(|one| !one.is_gone);
                    let found = messages.find(|one| one.mark.as_deref() == Some(mark));
                    found.map(|one| reference(format!("{}/{}", target.id, one.ts)))
                }
            })
        })
    }

    fn direct(&self) -> Option<&str> {
        Some(DIRECT.1)
    }

    fn listen(self: Arc<Self>, ear: Arc<dyn Ear>) -> Option<Task<'static, ()>> {
        // One that was only opened can still be given up for the one before.
        let (name, pin) = (self.account.clone(), self.pin.clone());
        self.board.state().pins.insert(name, pin);
        Some(Box::pin(async move {
            let mut news = self.board.news.subscribe();
            // Gate knows what it had before.
            let mut given = 0;
            loop {
                let there = *news.borrow_and_update();
                if self.has_ended() {
                    ear.disconnected();
                    let _ = news.changed().await;
                    continue;
                }
                let arrivals = {
                    let state = self.board.state();
                    let new = state.messages[given..there].iter();
                    new.filter_map(|one| Some(self.arrival(one, one.by?)))
                        .collect()
                };
                if ear.resumed().is_ok() && ear.arrived(arrivals).is_ok() {
                    given = there;
                    let _ = news.changed().await;
                } else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KeySource, MasterKey, Request, State, Subject};
    use crate::{Settings, Web};

    #[test]
    fn a_pin_the_board_gives_out_is_none_that_was_typed() {
        let mut state = super::State::default();
        state.pins.insert("studio".into(), "4711-1".into());
        state.ended.insert("4711-2".into());
        let pin = state.new_pin();
        assert!(!["4711-1", "4711-2"].contains(&pin.as_str()), "{pin}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_has_of_the_direct_conversation_only_what_belongs_to_its_work() {
        let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
        let gate = Gate::start(Settings {
            dir: dir.path().into(),
            key: KeySource::Given(MasterKey::parse(&MasterKey::generate()).unwrap()),
            connectors: vec![board.connector()],
            hooks: Vec::new(),
            receivers: Vec::new(),
            web: Web {
                origin: "http://localhost:4173".into(),
                grant_page: "/allow".into(),
            },
        })
        .await
        .unwrap();
        board.connect(&gate, "studio").await.unwrap();
        let mine = board.say(Speaker::Person, "person", None, "Are the proofs dry?");
        let other = board.say(Speaker::Person, "person", None, "Who is ill today?");
        let channel = board.say(Speaker::Other, "#proofs", None, "They are wet.");
        let run_in = |place: &str, thread: &str| {
            let subject = Subject::Conversation(format!("studio/{place}/{thread}"));
            let (_, token) = gate.open_run(subject).unwrap();
            gate.centre().asker_of(token.expose()).unwrap()
        };
        let call = async |asker, tool: &str, arguments: Value| {
            let request = Request {
                account: "studio".into(),
                tool: tool.into(),
                arguments,
                ..Request::default()
            };
            gate.call(asker, request, Duration::from_secs(20)).await
        };

        let run = run_in("D1", &mine);
        call(&run, "message.post", json!({ "text": "They are." }))
            .await
            .unwrap();
        assert_eq!(board.posted()[0].thread.as_ref(), Some(&mine));
        let read = call(&run, "messages.list", json!({ "in": "person" })).await;
        let State::Done { result, .. } = read.unwrap() else {
            panic!("the messages were not read");
        };
        let texts = result["messages"].as_array().unwrap().iter();
        let texts: Vec<_> = texts.map(|one| one["text"].as_str().unwrap()).collect();
        assert_eq!(texts, ["Are the proofs dry?", "They are."]);
        for (tool, arguments) in [
            ("messages.list", json!({ "in": "person", "thread": other })),
            ("message.post", json!({ "text": "Jun.", "thread": other })),
        ] {
            let refused = call(&run, tool, arguments).await;
            assert_eq!(refused.unwrap_err().code(), "not_allowed", "{tool}");
        }

        // One that works in a channel answers there.
        let run = run_in("P1", &channel);
        call(&run, "message.post", json!({ "text": "Turn them." }))
            .await
            .unwrap();
        let posted = &board.posted()[1];
        assert_eq!(
            (&*posted.place, posted.thread.as_ref()),
            ("#proofs", Some(&channel))
        );
        let refused = call(&run, "messages.list", json!({ "in": "person" })).await;
        assert_eq!(refused.unwrap_err().code(), "not_allowed");
        // So it shows there that it is at something, and in no thread of others.
        call(&run, "status.show", json!({ "text": "Reading" }))
            .await
            .unwrap();
        let shown = board.shown();
        assert_eq!(
            (&shown[0].place, &shown[0].thread),
            (&"#proofs".into(), &channel)
        );
        let theirs = {
            let own = board
                .0
                .state()
                .messages
                .iter()
                .find(|one| one.text == "They are.")
                .cloned();
            own.unwrap().ts
        };
        for (tool, arguments) in [
            (
                "status.show",
                json!({ "in": "person", "thread": other, "text": "Reading" }),
            ),
            (
                "message.remove",
                json!({ "in": "person", "message": theirs }),
            ),
        ] {
            let refused = call(&run, tool, arguments).await;
            assert_eq!(refused.unwrap_err().code(), "not_allowed", "{tool}");
        }
        let run = run_in("D1", &mine);
        call(&run, "message.remove", json!({ "message": theirs }))
            .await
            .unwrap();
        assert_eq!(board.posted().len(), 1);
        gate.stop().await;
    }
}
