//! What the centre of Gate asks of the code for a service, and what that code
//! tells it. The centre decides, records and keeps; the service names facts
//! and carries out.

use crate::error::{GateError, Result};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;

pub type Task<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The keys of one account by name. They are never printed.
#[derive(Clone, Default)]
pub struct Keys(pub BTreeMap<String, String>);

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys(…)")
    }
}

impl Keys {
    pub fn get(&self, name: &str) -> &str {
        self.0.get(name).map_or("", String::as_str)
    }
}

/// A kind of service Gate has code for.
pub trait Connector: Send + Sync {
    fn kind(&self) -> &'static str;

    /// The names of the keys an account of this kind needs.
    fn keys(&self) -> &'static [&'static str];

    /// The names of keys an account can have besides, which only a guide that
    /// adds to it gives.
    fn given_keys(&self) -> &'static [&'static str] {
        &[]
    }

    /// Whether more than one account of this kind can be connected.
    fn many(&self) -> bool {
        true
    }

    /// The reading that shows what arrives as well. A rule that forbids it for
    /// a place keeps back what arrives from there.
    fn reading(&self) -> &'static str {
        "messages.list"
    }

    /// Signs in and returns what Gate keeps about the account. `person` says
    /// which member of the service the person is.
    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>>;

    fn open(
        &self,
        account: &str,
        profile: &Value,
        keys: Keys,
        memory: Arc<dyn Memory>,
    ) -> Result<Arc<dyn Service>>;

    /// The way to connect without keys made by hand, where there is one.
    fn guide(&self) -> Option<&dyn Guide> {
        None
    }
}

/// What a service has to know again after Gate was stopped. What is remembered
/// goes by the item it is about, and neither ever holds a text.
pub trait Memory: Send + Sync {
    fn recall(&self, item: &str) -> Result<Option<String>>;

    fn remember(&self, item: &str, what: &str) -> Result<()>;

    /// Forgets this, unless something else was remembered since.
    fn forget(&self, item: &str, what: &str) -> Result<()>;

    /// Keeps a key the service gave in the place of the one of this name.
    fn keep_key(&self, name: &str, key: &str) -> Result<()>;
}

/// Connects an account by the leave the person gives in their browser.
pub trait Guide: Send + Sync {
    /// The names of the keys it takes to begin. They are never kept.
    fn keys(&self) -> &'static [&'static str];

    /// Whether it adds to an account that is connected already. It begins with
    /// the keys of that one then, and gives more of them.
    fn adds(&self) -> bool {
        false
    }

    /// Refuses keys that cannot be right, before anything is made with them.
    fn check(&self, keys: &Keys) -> Result<()>;

    /// Makes at the service what the person has to allow. The service sends
    /// their browser to `back`, with `state`. An error leaves nothing behind
    /// that is known of.
    fn begin<'a>(
        &'a self,
        keys: &'a Keys,
        back: &'a str,
        state: &'a str,
    ) -> Task<'a, Result<Begun>>;
}

pub struct Begun {
    /// Where the person allows it.
    pub link: String,
    pub setup: Arc<dyn Setup>,
}

/// What was made for an account that is not connected yet.
pub trait Setup: Send + Sync {
    /// Trades the code the browser came back with for the account's keys, and
    /// for who the person is there. Where it adds, only the new keys count.
    fn finish<'a>(&'a self, code: &'a str) -> Task<'a, Result<(Keys, String)>>;

    /// Removes what was made, and says whether it did. What one of the
    /// `connected` accounts uses stays, and so it does with an error when that
    /// cannot be told.
    fn undo<'a>(&'a self, connected: &'a [Keys]) -> Task<'a, Result<bool>>;
}

pub struct SignedIn {
    /// What identifies the account at the service, whatever its keys.
    pub identity: String,
    /// What the service needs to know again later. It holds no key.
    pub profile: Value,
    /// What the person checks: whom and what Gate signed in as.
    pub shows: Value,
}

/// One connected account.
pub trait Service: Send + Sync {
    /// Every action Gate has code for, and whether it only reads.
    fn actions(&self) -> &'static [(&'static str, bool)];

    /// In whose name what Gate does appears there.
    fn acts_as(&self) -> ActsAs;

    /// Looks up what a name in a rule stands for.
    fn target<'a>(&'a self, name: &'a str) -> Task<'a, Result<Target>>;

    /// Resolves and renders an action and establishes the facts about it.
    fn plan<'a>(
        &'a self,
        action: &'a str,
        input: &'a Value,
        caller: &'a Caller,
    ) -> Task<'a, Result<Plan>>;

    /// Looks up again who a target reaches.
    fn reach<'a>(&'a self, target: &'a Target) -> Task<'a, Result<Option<Reach>>>;

    /// Carries out a planned reading. Where it spans more than the target of
    /// the plan, only what `may` be read is in the answer.
    fn read<'a>(&'a self, plan: &'a Plan, may: &'a May<'a>) -> Task<'a, Result<Value>>;

    /// Renders a planned action anew with a text the person wrote. Only plans
    /// that are `editable` get here.
    fn reword<'a>(
        &'a self,
        _target: &'a Target,
        _payload: &'a Value,
        _text: &'a str,
    ) -> Task<'a, Result<Reworded>> {
        Box::pin(async { Err(GateError::malformed("the text of this action is fixed")) })
    }

    /// Carries out exactly what was planned, leaving `mark` in it where the
    /// service allows one.
    fn perform<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
    ) -> Task<'a, Sent>;

    /// Looks for an action that may have arrived. `taken` are references that
    /// belong to other requests, and `since` is when it was begun, by Gate's clock.
    fn find<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
        taken: &'a [String],
        since: Timestamp,
    ) -> Task<'a, Result<Option<Reference>>>;

    /// Shows at a thread what the assistant does, or nothing any more. Where
    /// the service cannot show such a thing, nothing happens.
    fn status<'a>(&'a self, _at: &'a Place, _text: Option<&'a str>) -> Task<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    /// The direct conversation with the person, where the service has one.
    fn person(&self) -> Option<&dyn Person> {
        None
    }

    /// Holds the connection that things arrive over, for as long as the
    /// future is kept.
    fn listen(self: Arc<Self>, _ear: Arc<dyn Ear>) -> Option<Task<'static, ()>> {
        None
    }
}

/// Whether the rules let Gate read this.
pub type May<'a> = dyn Fn(&Target) -> Result<bool> + Send + Sync + 'a;

/// The direct conversation with the person.
pub trait Person: Send + Sync {
    /// The channel of the conversation.
    fn channel(&self) -> &str;

    /// Says something in Gate's name and returns where it stands.
    fn tell<'a>(
        &'a self,
        note: &'a Note,
        thread: Option<&'a str>,
        mark: &'a str,
    ) -> Task<'a, Result<String>> {
        self.tell_in(self.channel(), note, thread, mark)
    }

    /// The same in another conversation the app takes part in.
    fn tell_in<'a>(
        &'a self,
        channel: &'a str,
        note: &'a Note,
        thread: Option<&'a str>,
        mark: &'a str,
    ) -> Task<'a, Result<String>>;

    /// Writes something Gate said anew, in its place.
    fn restate<'a>(&'a self, at: &'a str, note: &'a Note, mark: &'a str) -> Task<'a, Result<()>> {
        self.restate_in(self.channel(), at, note, mark)
    }

    fn restate_in<'a>(
        &'a self,
        channel: &'a str,
        at: &'a str,
        note: &'a Note,
        mark: &'a str,
    ) -> Task<'a, Result<()>>;

    /// Takes away something Gate said.
    fn take_back<'a>(&'a self, at: &'a str) -> Task<'a, Result<()>>;

    /// Finds a message of Gate's own by its mark.
    fn told<'a>(
        &'a self,
        thread: Option<&'a str>,
        mark: &'a str,
    ) -> Task<'a, Result<Option<String>>> {
        self.told_in(self.channel(), thread, mark)
    }

    fn told_in<'a>(
        &'a self,
        channel: &'a str,
        thread: Option<&'a str>,
        mark: &'a str,
    ) -> Task<'a, Result<Option<String>>>;
}

/// What arrives is given to this. When a call returns without an error, it
/// was kept, and the service may be told so.
pub trait Ear: Send + Sync {
    fn arrived(&self, arrivals: Vec<Arrival>) -> Result<()>;

    /// The connection stands. Returns where catching up starts: nothing on
    /// the first connection.
    fn connected(&self) -> Result<Option<String>>;

    /// The same for a service that is asked what is new: nothing is missing.
    fn resumed(&self) -> Result<()>;

    /// Up to where everything was taken: nothing before the first time.
    fn position(&self) -> Result<Option<String>>;

    fn changed(&self, changes: Vec<Change>) -> Result<()>;

    /// More happened in this time than was taken.
    fn skipped(&self, from: Timestamp, to: Timestamp) -> Result<()>;

    /// The service was just heard from.
    fn heard(&self);

    /// Everything up to this point was taken: of the direct conversation, or
    /// of what is asked for.
    fn caught_up(&self, until: &str) -> Result<()>;

    /// The service refused to show what was missed.
    fn missed(&self, why: &str) -> Result<()>;

    fn disconnected(&self);
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// The service's own identity, which a new name does not change.
    pub id: String,
    pub name: String,
    /// The identities of what it lies in, such as a space or an owner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub within: Vec<String>,
    /// Whether it may lie in more than that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActsAs {
    /// It appears as done by the person themselves.
    Person,
    /// It appears as done by the assistant's own app.
    App,
}

/// Who sees what is sent to a target.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    /// Such as “public channel”.
    pub kind: String,
    /// Whether anybody at all can see it, also without an account. Nobody is
    /// counted then.
    #[serde(default)]
    pub public: bool,
    pub people: usize,
    /// How many of them are guests or belong to another organization.
    pub outside: usize,
    /// Programs, Gate's own left out.
    pub apps: usize,
    /// Everyone who may see it besides the person, programs included.
    pub members: Vec<String>,
}

impl Reach {
    /// Whether somebody can see it now who could not before.
    pub fn grew_since(&self, before: &Reach) -> bool {
        self.kind != before.kind
            || self.outside > before.outside
            || self
                .members
                .iter()
                .any(|member| !before.members.contains(member))
    }
}

/// An action with every name resolved and its content rendered.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub action: String,
    pub target: Target,
    /// The thread of the target it replies in.
    pub thread: Option<String>,
    pub reach: Option<Reach>,
    pub facts: Facts,
    /// What is done, such as “Post a message”.
    pub summary: String,
    /// Whom the content notifies besides those who read the target.
    pub notifies: Vec<String>,
    /// The content as it will be sent, for the person to read.
    pub shows: String,
    /// The same for the service. That of a reading is recorded for good, so
    /// that a text in it, such as what is searched for, belongs in `shows`.
    pub payload: Value,
    /// Whether `shows` is a text that can be exchanged for another.
    pub editable: bool,
}

/// What exchanging the text of an action changed about it.
#[derive(Debug, Clone)]
pub struct Reworded {
    pub notifies: Vec<String>,
    pub shows: String,
    pub payload: Value,
}

/// Something Gate says itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    /// An address to open, which the caller has checked.
    pub link: Option<String>,
    /// A word that takes the place of Gate's name above it. Only a fixed one,
    /// so that nobody can make a message pass for Gate's.
    pub heading: Option<&'static str>,
}

impl From<&str> for Note {
    fn from(text: &str) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

/// `None` is a fact that could not be established, and counts as the
/// stricter answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    pub only_reads: bool,
    pub reaches_others: Option<bool>,
    pub can_be_undone: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reference {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    Done(Reference),
    /// The service refused it, or it certainly never left. Holds a bare code.
    Failed(String),
    Unknown,
}

/// A thread of a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub account: String,
    pub channel: String,
    pub thread: String,
}

impl Place {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('/');
        let place = Self {
            account: parts.next()?.into(),
            channel: parts.next()?.into(),
            thread: parts.next()?.into(),
        };
        let plain = |part: &String| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte))
        };
        (parts.next().is_none()
            && [&place.account, &place.channel, &place.thread]
                .into_iter()
                .all(plain))
        .then_some(place)
    }
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}/{}", self.account, self.channel, self.thread)
    }
}

/// Who asks for a plan. A run sees of the direct conversation only what
/// belongs to its own work.
#[derive(Debug, Clone)]
pub enum Caller {
    Akasha,
    Run {
        /// The conversation the run was opened for.
        home: Option<Place>,
        /// Threads of the direct conversation that belong to the same work.
        threads: Vec<String>,
    },
}

/// Something a service reported about a message.
#[derive(Debug, Clone)]
pub struct Arrival {
    /// Names the thing, not its delivery, within the account.
    pub id: String,
    pub what: What,
    /// The message it is, changes or removes, by the id that one arrived under.
    pub message: String,
    pub whose: Whose,
    /// Whether it came in the direct conversation with the person.
    pub direct: bool,
    /// Whether it named the secretary, or was said where only it reads.
    pub named: bool,
    pub conversation: Place,
    /// The message its thread began with, as a [`Reference`] names it.
    pub below: Option<String>,
    /// The channel or similar it arrived in, for the rules.
    pub target: Target,
    /// Orders arrivals in the direct conversation, for catching up.
    pub position: Option<String>,
    /// What the reader is given. `text` holds the words and nothing else when
    /// they are the person's.
    pub body: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    New,
    Edit,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    /// The person typed it, to the secretary or not.
    Person,
    /// Looks like the person's words, but a program may have written it.
    Doubtful,
    Other,
}

/// Something that happened in a service that is no chat. Nothing in it is
/// ever the person's words.
#[derive(Debug, Clone)]
pub struct Change {
    /// Names what happened within the account, not its delivery.
    pub id: String,
    pub at: Timestamp,
    /// `created`, `commented`, `reviewed`, `approved`, `changes_requested` or
    /// `changed`.
    pub what: String,
    pub item: Item,
    /// What the item lies in, for the rules.
    pub target: Target,
    pub user: Option<String>,
    pub user_name: Option<String>,
    /// Whose account did it, where the service says so.
    pub by: Option<Who>,
    pub text: String,
    pub link: Option<String>,
    /// Whether the service says that it is meant for the person.
    pub for_person: bool,
    pub reason: Option<String>,
    /// The [`Reference`] a request of Gate's has if this is what it did.
    pub own: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    Person,
    Other,
}

/// An issue, a task, a note or the like, as it stands.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Item {
    /// Also the id of the [`Reference`] to a request that made it.
    pub id: String,
    pub kind: String,
    pub name: Option<String>,
    pub title: String,
    pub state: Option<String>,
    pub closed: Option<bool>,
    pub assignees: Vec<Assignee>,
    pub due: Option<Timestamp>,
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Assignee {
    pub id: String,
    pub name: String,
    pub is_the_person: bool,
}
