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

    /// Whether the person can get such keys there that last.
    fn has_lasting_keys(&self) -> bool {
        true
    }

    /// Whether these keys leave open who the person is, who then has to say so.
    fn needs_person(&self) -> bool {
        false
    }

    /// The definition of the app the person makes at the service before they
    /// have its keys, in the form the service takes.
    fn app_definition(&self) -> Option<&'static str> {
        None
    }

    /// Whether the person gives a description with each account of this kind,
    /// which says what the code for a service otherwise does.
    fn takes_description(&self) -> bool {
        false
    }

    /// The connector this description makes of one that takes it.
    fn described(&self, _description: &Value) -> Result<Arc<dyn Connector>> {
        Err(GateError::malformed(
            "this kind of service takes no description",
        ))
    }

    /// What every account of it has for its identity, where that is known
    /// before one signs in.
    fn identity(&self) -> Option<&str> {
        None
    }

    /// Whether more than one account of this kind can be connected.
    fn many(&self) -> bool {
        true
    }

    /// The action that reads what is said where things arrive from, where there
    /// is one.
    fn reading(&self) -> Option<&str> {
        Some("messages.list")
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

/// What a service has to know again after Gate was stopped, by the item it is
/// about, and its keys where it renews them. An item and what is remembered of
/// it never hold a text.
pub trait Memory: Send + Sync {
    fn recall(&self, item: &str) -> Result<Option<String>>;

    fn remember(&self, item: &str, what: &str) -> Result<()>;

    /// Forgets this, unless something else was remembered since.
    fn forget(&self, item: &str, what: &str) -> Result<()>;

    /// Puts what a key of the account was renewed to in its place in the vault,
    /// and fails where another came there since.
    fn renew(&self, key: &str, from: &str, to: &str) -> Result<()>;

    /// Does what must not be left half done. It goes on when nobody waits for
    /// it any more, and a stop waits for it, too.
    fn see_through(&self, work: Task<'static, ()>) -> Result<()>;
}

/// Connects an account by the leave the person gives in their browser.
pub trait Guide: Send + Sync {
    /// The names of the keys it takes to begin. Of them only what the keys of
    /// the account are renewed with is kept, as a part of these.
    fn keys(&self) -> &'static [&'static str];

    /// Whether one can sign in again to an account there is. Otherwise each
    /// sign-in makes another one.
    fn is_for_the_same(&self) -> bool {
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

pub enum Begun {
    /// The person has to allow it at `link`.
    Allow { link: String, setup: Arc<dyn Setup> },
    /// The service asks for no leave. Holds the keys, and who the person is.
    Ready(Keys, String),
}

/// What the browser brought back from the service.
#[derive(Clone)]
pub struct Returned {
    pub code: String,
    /// Who says that they gave it, where they do.
    pub issuer: Option<String>,
}

/// What was made for an account that is not connected yet.
pub trait Setup: Send + Sync {
    /// Trades the code the browser came back with for the account's keys, and
    /// for who the person is there.
    fn finish<'a>(&'a self, returned: &'a Returned) -> Task<'a, Result<(Keys, String)>>;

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
    /// What the person checks: whom and what Gate signed in as. It is read as
    /// a [`SignedInAs`].
    pub shows: Value,
    /// Where taking the direct conversation begins, where there is one.
    pub position: Option<String>,
}

/// Whom and what Gate signed in as, as far as the service tells.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SignedInAs {
    pub workspace: Option<String>,
    pub app: Option<String>,
    pub person: Option<Who>,
}

/// Something that can be done in an account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    /// Unset where that depends on the arguments or is not known.
    pub reads_only: Option<bool>,
    /// What the arguments have to be, as a JSON schema.
    pub schema: Value,
    /// What the service says about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Claimed::is_empty")]
    pub claimed: Claimed,
    /// The argument that names the target of a call, where a description of the
    /// service says so. Without it a call can have a target all the same: for a
    /// service Gate has code for, only the call itself tells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// What a service says of its own tool. Nobody checked it, and it is no fact.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Claimed {
    /// What it calls the tool for people.
    pub title: Option<String>,
    /// Whether it only reads. Unset where the service does not say.
    pub reads_only: Option<bool>,
}

impl Claimed {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl Tool {
    /// One the connector has code of its own for.
    pub fn new(name: impl Into<String>, reads: bool, schema: Value) -> Self {
        Self {
            name: name.into(),
            reads_only: Some(reads),
            schema,
            description: None,
            claimed: Claimed::default(),
            target: None,
        }
    }
}

/// One connected account.
pub trait Service: Send + Sync {
    /// The tools there are now. It asks nobody, and another list can be there
    /// the next time.
    fn tools(&self) -> Vec<Tool>;

    /// Whether the service tells which tools there are, so that nobody looked
    /// at the list before.
    fn tells_tools(&self) -> bool {
        false
    }

    /// A bare code for what keeps the account from working, until its keys are
    /// replaced.
    fn trouble(&self) -> Option<&'static str> {
        None
    }

    /// The permission for want of which there is no such tool. The person can give
    /// it by signing in again.
    fn lacks_for(&self, _tool: &str) -> Option<&'static str> {
        None
    }

    /// In whose name what Gate does appears there. Unset where it is not known.
    fn acts_as(&self) -> Option<ActsAs>;

    /// Takes another description from now on, of the same account.
    fn describe(&self, _description: &Value) -> Result<()> {
        Err(GateError::malformed(
            "this kind of service takes no description",
        ))
    }

    /// Looks up what a name stands for. The id of a target it gave stands for
    /// that one, whatever it is called by now: rules name it so.
    fn target<'a>(&'a self, name: &'a str) -> Task<'a, Result<Target>>;

    /// Resolves and renders an action and establishes the facts about it.
    fn plan<'a>(
        &'a self,
        action: &'a str,
        input: &'a Value,
        caller: &'a Caller,
    ) -> Task<'a, Result<Plan>>;

    /// Carries out a plan that surely only reads.
    fn read<'a>(&'a self, plan: &'a Plan) -> Task<'a, Result<Value>>;

    /// Carries out exactly what was planned, leaving `mark` in it where the
    /// service allows one. `target` is empty where the plan had none.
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

    /// The channel of the direct conversation with the person, where the
    /// service has one.
    fn direct(&self) -> Option<&str> {
        None
    }

    /// Whether things arrive from the service as it is connected now.
    fn tells_news(&self) -> bool {
        true
    }

    /// Holds the connection that things arrive over, for as long as the
    /// future is kept.
    fn listen(self: Arc<Self>, _ear: Arc<dyn Ear>) -> Option<Task<'static, ()>> {
        None
    }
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
    /// Whether it may lie in more than that, or be a place that has another id
    /// as well.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
    /// The thread of it that is replied in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

/// Somebody or a group at a service.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Who {
    pub id: String,
    pub name: Option<String>,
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
    /// False where the connector does not know what the tool does. Nothing else
    /// it says of the call then counts, but for `shows` and `payload`.
    pub knows_tool: bool,
    /// Unset where it is not known.
    pub target: Option<Target>,
    pub reach: Option<Reach>,
    pub facts: Facts,
    /// What is done, such as “Post a message”. Empty where it is not known.
    pub summary: String,
    /// Whom the content notifies besides those who read the target. Unset where
    /// it is not known.
    pub notifies: Option<Vec<Who>>,
    /// The content as it will be sent, for the person to read.
    pub shows: String,
    /// The same for the service. That of a reading is recorded for good, so
    /// that a text in it, such as what is searched for, belongs in `shows`.
    pub payload: Value,
    /// Where in the input the text stands that a person may write anew, as a
    /// JSON pointer.
    pub text_at: Option<String>,
    /// What the service said of the tool as this was worked out.
    pub claimed: Claimed,
}

impl Plan {
    /// What a tool does that the connector does not know.
    pub fn unknown(action: impl Into<String>, shows: String, payload: Value) -> Self {
        Self {
            action: action.into(),
            knows_tool: false,
            target: None,
            reach: None,
            facts: Facts::default(),
            summary: String::new(),
            notifies: None,
            shows,
            payload,
            text_at: None,
            claimed: Claimed::default(),
        }
    }
}

/// `None` is a fact that could not be established. What is not known to read is
/// carried out as something that changes the world.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    pub only_reads: Option<bool>,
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
    /// It was carried out, and this is what the service gave back.
    Answered {
        reference: Option<Reference>,
        answer: Value,
    },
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
    pub conversation: Place,
    /// The message its thread began with, as a [`Reference`] names it.
    pub below: Option<String>,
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
    /// What the item lies in.
    pub target: Target,
    pub user: Option<String>,
    pub user_name: Option<String>,
    /// Whose account did it, where the service says so.
    pub by: Option<Side>,
    pub text: String,
    /// Whether the service gave only the beginning of the text.
    pub cut: bool,
    pub link: Option<String>,
    /// Whether the service says that it is meant for the person.
    pub for_person: bool,
    pub reason: Option<String>,
    /// The [`Reference`] a request of Gate's has if this is what it did.
    pub own: Option<String>,
    /// Whether Gate has no code for the service, so that any field can hold what
    /// somebody wrote, the ids as well.
    pub unfamiliar: bool,
}

/// Whose account something was done with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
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
