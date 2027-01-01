//! Services that are said by data and not by code: where their MCP server is,
//! as whom Gate signs in there, which argument of a tool names its target, and
//! which tool lists what is new.
//!
//! Some descriptions come with Gate, and the person writes any other. What only
//! code can find out stays unknown: what a tool does, who sees it, what became
//! of a call whose answer was lost, and who signed in.
//!
//! Linear was signed in to on 2027-01-01, its list of tools was read and its inbox
//! was listed. Nothing else here was tried against a service: no target and no
//! watch.
//! What follows was read on that day in their documentation and in what their servers
//! say to anybody.
//!
//! - Linear, ClickUp and Slite let a client register by itself. Their tools are
//!   shown only to who signed in. ClickUp documents the arguments its targets are
//!   named by, and the list of Linear names them. What a list looks like none of
//!   them says, so that there is no watch of ClickUp and Slite, and no target in Slite.
//! - The inbox of Linear came as a text like YAML, the newest first, with what people
//!   wrote in it and no quotes around that. So the watch asks for none of it. What an
//!   inbox gives when it is asked like that was not seen. Another tool gave more than
//!   it was asked for. Lines of a longer text came indented further than the fields.
//!   Whether a new comment gives another `id` is not known.
//! - Linear takes most things as an object with an `id`, a team also with its `key`.
//!   In most tools that make something the team can be left out. What becomes of it
//!   then is not said. Tools for one issue, comment or document have no target.
//! - Google lets no client register by itself. Its servers show their tools to
//!   anybody, with what they take and give back. Whether its sign-in takes the name
//!   of the server as the `resource` is not documented. Of its two addresses the one
//!   is used that does without asking the person back, which Gate cannot answer; it
//!   sends no mail.

mod access;
mod description;
mod sign_in;
mod watching;
mod web;
mod yaml;

use access::{Held, KEY, Way};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::polling;
use akasha_gate_connector::renewing::{ENDED, Renewing};
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{
    ActsAs, Caller, Connector, Ear, Guide, Keys, Memory, Plan, Reference, Sent, Service, SignedIn,
    Target, Task, Tool,
};
use akasha_gate_connector::wording::{fingerprint, shown};
use akasha_gate_connector_mcp::{Answer, Line};
use description::Description;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::watch;
use url::Url;
use watching::Watching;

const SHIPPED: [(&str, &str); 5] = [
    ("linear", include_str!("../descriptions/linear.json")),
    ("gmail", include_str!("../descriptions/gmail.json")),
    (
        "google_calendar",
        include_str!("../descriptions/google_calendar.json"),
    ),
    ("clickup", include_str!("../descriptions/clickup.json")),
    ("slite", include_str!("../descriptions/slite.json")),
];

/// Google gives a person only keys that end within about an hour.
const WITHOUT_LASTING_KEYS: [&str; 2] = ["gmail", "google_calendar"];

/// How often Gate asks which tools there are, and how soon again where there
/// was no answer.
const PACE: Duration = Duration::from_secs(60 * 60);
const SOON: Duration = Duration::from_secs(60);

/// A kind of service that is described.
#[derive(Clone)]
pub struct Described {
    kind: &'static str,
    /// Whether the person gives the description with each account.
    by_the_person: bool,
    /// Unset until they did.
    description: Option<Description>,
    /// How long Gate waits between two looks, in the place of what the
    /// description says.
    pace: Option<Duration>,
}

/// Every kind there is: those that come with Gate, and the one for all others.
pub fn all() -> Vec<Described> {
    let shipped = SHIPPED.map(|(kind, text)| {
        let text = serde_json::from_str(text).expect("a description that comes with Gate is JSON");
        let description = Description::read(&text);
        Described {
            kind,
            by_the_person: false,
            description: Some(description.expect("a description that comes with Gate fits")),
            pace: None,
        }
    });
    let any = Described {
        kind: "mcp",
        by_the_person: true,
        description: None,
        pace: None,
    };
    shipped.into_iter().chain([any]).collect()
}

impl Described {
    /// A kind that comes with Gate, with its server at another address. There is
    /// none where no such kind comes with Gate.
    pub fn at(kind: &str, address: Url) -> Option<Self> {
        let mut found = all().into_iter().find(|one| one.kind == kind)?;
        found.description.as_mut()?.address = address;
        Some(found)
    }

    /// Has every service looked at again after so long.
    pub fn looking_every(self, pace: Duration) -> Self {
        Self {
            pace: Some(pace),
            ..self
        }
    }

    fn description(&self) -> Result<&Description> {
        self.description
            .as_ref()
            .ok_or_else(|| GateError::malformed("this kind of service needs a description"))
    }
}

/// What Gate knows about the account from signing in.
#[derive(Default, Serialize, Deserialize)]
struct Profile {
    /// The tools there were then.
    tools: Vec<Tool>,
}

impl Connector for Described {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn keys(&self) -> &'static [&'static str] {
        &[KEY]
    }

    fn has_lasting_keys(&self) -> bool {
        !WITHOUT_LASTING_KEYS.contains(&self.kind)
    }

    fn takes_description(&self) -> bool {
        self.by_the_person
    }

    fn described(&self, description: &Value) -> Result<Arc<dyn Connector>> {
        if !self.by_the_person {
            return Err(GateError::malformed(
                "the description of this kind of service comes with Gate",
            ));
        }
        Ok(Arc::new(Self {
            description: Some(Description::read(description)?),
            ..self.clone()
        }))
    }

    fn identity(&self) -> Option<&str> {
        Some(self.description.as_ref()?.address.as_str())
    }

    fn reading(&self) -> Option<&str> {
        Some(&self.description.as_ref()?.watch.as_ref()?.tool)
    }

    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>> {
        Box::pin(async move {
            if !person.is_empty() {
                return Err(GateError::malformed(
                    "leave person out: nobody can tell who signs in there",
                ));
            }
            let address = &self.description()?.address;
            let (_, tools) = Way::open(address, Held::of(keys)?)?.line().await?;
            let host = address.host_str().unwrap_or_default();
            let host = match address.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.into(),
            };
            Ok(SignedIn {
                // The protocol has no way to ask who it is that signed in.
                identity: address.as_str().into(),
                profile: json!(Profile { tools }),
                shows: json!({ "workspace": host }),
                position: None,
            })
        })
    }

    fn open(
        &self,
        account: &str,
        profile: &Value,
        keys: Keys,
        memory: Arc<dyn Memory>,
    ) -> Result<Arc<dyn Service>> {
        let description = self.description()?.clone();
        let profile = Profile::deserialize(profile)
            .map_err(|_| GateError::Storage("unreadable profile".into()))?;
        let way = Way::open(&description.address, Held::of(&keys)?)?;
        Ok(Arc::new(Account {
            name: account.into(),
            way: Renewing::new(KEY, way, keys.get(KEY), Arc::clone(&memory)),
            memory,
            pace: self.pace,
            tools: Mutex::new(profile.tools),
            structured: Mutex::default(),
            description: watch::Sender::new(description),
        }))
    }

    fn guide(&self) -> Option<&dyn Guide> {
        Some(self)
    }
}

struct Account {
    name: String,
    memory: Arc<dyn Memory>,
    pace: Option<Duration>,
    way: Renewing<Way>,
    /// Those the server listed last.
    tools: Mutex<Vec<Tool>>,
    description: watch::Sender<Description>,
    /// The tools that gave their answer for a program as well.
    structured: Mutex<BTreeSet<String>>,
}

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Tells whether a tool still is what it was, by what it takes and what the
/// server claims of it: a hook may have gone by either.
fn shape(tool: &Tool) -> String {
    fingerprint(&[&tool.schema, &json!(tool.claimed)])
}

/// Says whether a tool may be called, by what it is now.
type Fit<'a> = &'a (dyn Fn(&Tool) -> Result<(), Trouble> + Sync);

impl Account {
    /// Opens a line to the server, and takes the tools it has now for those
    /// there are.
    async fn open_line(&self) -> Result<(Arc<Way>, Line, Vec<Tool>), Trouble> {
        let mut way = self.way.door().await?;
        let mut came = way.line().await;
        if let Some(renewed) = self.way.instead_of(&way, came.as_ref().err()).await? {
            way = renewed;
            came = way.line().await;
        }
        self.way.note(&came);
        let (line, tools) = came?;
        lock(&self.tools).clone_from(&tools);
        Ok((way, line, tools))
    }

    async fn follow_tools(&self) {
        loop {
            let wait = match self.open_line().await {
                Ok(_) => PACE,
                Err(_) => SOON,
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// Watches the service as it is described now, if it is to be watched.
    async fn keep_watch(self: Arc<Self>, ear: Arc<dyn Ear>) {
        let mut described = self.description.subscribe();
        loop {
            let watch = described.borrow_and_update().watch.clone();
            // Now, since the first look of this one can fail.
            let _ = watching::seen_by(self.memory.as_ref(), watch.as_ref());
            let watching = async {
                match watch {
                    Some(watch) => {
                        let pace = self.pace.unwrap_or_else(|| watch.pace());
                        let watching = Watching::new(Arc::clone(&self), watch, pace);
                        polling::listen(Arc::new(watching), Arc::clone(&ear)).await;
                    }
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = watching => {}
                changed = described.changed() => if changed.is_err() {
                    return;
                },
            }
        }
    }

    /// Opens a line for a call of this tool, if the tool is fit for it.
    async fn line_for(&self, name: &str, is_fit: Fit<'_>) -> Result<(Arc<Way>, Line), Trouble> {
        let (way, line, tools) = self.open_line().await.map_err(|trouble| match trouble {
            // The call itself has not left.
            Trouble::Unclear => Trouble::NeverLeft,
            trouble => trouble,
        })?;
        let tool = tools.iter().find(|tool| tool.name == name);
        is_fit(tool.ok_or(Trouble::Refused("tool_gone"))?)?;
        Ok((way, line))
    }

    async fn call(
        &self,
        name: &str,
        given: &Map<String, Value>,
        is_fit: Fit<'_>,
    ) -> Result<Answer, Trouble> {
        let (way, line) = self.line_for(name, is_fit).await?;
        let mut came = line.call(name, given.clone()).await;
        // A server can show its tools to anybody and ask for the key only here. It
        // did nothing then.
        if self
            .way
            .instead_of(&way, came.as_ref().err())
            .await?
            .is_some()
        {
            let (_, line) = self.line_for(name, is_fit).await?;
            came = line.call(name, given.clone()).await;
        }
        self.way.note(&came);
        // No call hands that on, so that nobody could tell that it was there.
        if came
            .as_ref()
            .is_ok_and(|answer| answer.structured.is_some())
            && lock(&self.structured).insert(name.into())
        {
            eprintln!("akasha-gate: the tool {name:?} gives structured content too");
        }
        came
    }

    async fn carry_out(&self, payload: &Value) -> Result<Answer, Trouble> {
        let name = payload["tool"].as_str().unwrap_or_default();
        let given = payload["arguments"].as_object().cloned();
        // It is to be what it was when whoever judges the call was asked.
        let is_the_same = |tool: &Tool| match payload["shape"] == shape(tool) {
            true => Ok(()),
            false => Err(Trouble::Refused("tool_changed")),
        };
        self.call(name, &given.unwrap_or_default(), &is_the_same)
            .await
    }

    fn plan_call(&self, name: &str, input: &Value) -> Result<Plan> {
        let tools = lock(&self.tools);
        let tool = tools
            .iter()
            .find(|tool| tool.name == name)
            .ok_or(GateError::UnknownAction)?;
        let given: &Map<String, Value> = input
            .as_object()
            .ok_or_else(|| GateError::malformed("arguments must be an object"))?;
        let payload = json!({ "tool": name, "arguments": given, "shape": shape(tool) });
        let target = self.description.borrow().target(name, given);
        Ok(Plan {
            knows_tool: target.is_some(),
            target,
            claimed: tool.claimed.clone(),
            ..Plan::unknown(name, shown(given), payload)
        })
    }
}

impl Service for Account {
    fn tools(&self) -> Vec<Tool> {
        // Never one within the other: planning a call takes them the other way round.
        let mut tools = lock(&self.tools).clone();
        let description = self.description.borrow();
        for tool in &mut tools {
            tool.target = description.argument_for_target(&tool.name).map(Into::into);
        }
        tools
    }

    fn tells_tools(&self) -> bool {
        true
    }

    fn trouble(&self) -> Option<&'static str> {
        self.way.has_ended().then_some(ENDED)
    }

    fn acts_as(&self) -> Option<ActsAs> {
        None
    }

    fn describe(&self, description: &Value) -> Result<()> {
        let description = Description::read(description)?;
        self.description.send_replace(description);
        Ok(())
    }

    fn target<'a>(&'a self, name: &'a str) -> Task<'a, Result<Target>> {
        let target = self.description.borrow().target_by_id(name);
        Box::pin(async move { target.ok_or(GateError::UnknownTarget) })
    }

    fn plan<'a>(
        &'a self,
        action: &'a str,
        input: &'a Value,
        _caller: &'a Caller,
    ) -> Task<'a, Result<Plan>> {
        Box::pin(async move { self.plan_call(action, input) })
    }

    /// Nothing surely only reads here.
    fn read<'a>(&'a self, _plan: &'a Plan) -> Task<'a, Result<Value>> {
        Box::pin(async { Err(GateError::UnknownAction) })
    }

    fn perform<'a>(
        &'a self,
        _target: &'a Target,
        payload: &'a Value,
        _mark: &'a str,
    ) -> Task<'a, Sent> {
        Box::pin(async move {
            match self.carry_out(payload).await {
                // Whether something was done before it failed, only the words of
                // the service tell.
                Ok(answer) => Sent::Answered {
                    reference: None,
                    answer: match answer.is_error {
                        true => json!({ "is_error": true, "answer": answer.content }),
                        false => json!({ "answer": answer.content }),
                    },
                },
                Err(trouble) => trouble.into(),
            }
        })
    }

    fn find<'a>(
        &'a self,
        _target: &'a Target,
        _payload: &'a Value,
        _mark: &'a str,
        _taken: &'a [String],
        _since: Timestamp,
    ) -> Task<'a, Result<Option<Reference>>> {
        Box::pin(async { Ok(None) })
    }

    fn tells_news(&self) -> bool {
        self.description.borrow().watch.is_some()
    }

    fn listen(self: Arc<Self>, ear: Arc<dyn Ear>) -> Option<Task<'static, ()>> {
        Some(Box::pin(async move {
            tokio::join!(self.follow_tools(), Arc::clone(&self).keep_watch(ear));
        }))
    }
}
