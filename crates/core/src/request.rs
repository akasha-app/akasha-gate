//! A call and an event as Gate keeps them.

use crate::call::{
    AccountRef, Author, Call, CallView, Caller, Known, Note, Provenance, Said, State,
};
use crate::event::{Event, EventKind};
use crate::names::{CallId, Code};
use akasha_gate_connector::service::{Claimed, Reference, Target};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// How long a hook has for its answer.
pub(crate) const QUESTION_LASTS: SignedDuration = SignedDuration::from_hours(7 * 24);

/// How a call stands for Gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    /// Before the hooks.
    Asking,
    /// Recorded before the first byte leaves, of a reading as well.
    Sending,
    /// It was carried out, and its result is before the hooks.
    Checking,
    Done,
    Stopped,
    Expired,
    Withdrawn,
    /// The service refused, or it certainly never left.
    Failed,
    /// The connection broke or Gate stopped while sending.
    Unknown,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Self::Asking => "asking",
            Self::Sending => "sending",
            Self::Checking => "checking",
            Self::Done => "done",
            Self::Stopped => "stopped",
            Self::Expired => "expired",
            Self::Withdrawn => "withdrawn",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}

/// One call, in its present state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Kept {
    #[serde(skip)]
    pub id: i64,
    /// The work it belongs to: a task, a conversation or an AI.
    pub subject: String,
    pub caller: Caller,
    pub service: String,
    pub account: AccountRef,
    pub tool: String,
    /// Unset where the connector does not know the tool.
    pub known: Option<Known>,
    /// Empty in what an earlier version kept.
    #[serde(default)]
    pub claimed: Claimed,
    pub said: Said,
    pub stage: Stage,
    /// The hook that stopped it or kept its result back.
    pub hook: Option<String>,
    /// Why it stands where it stands.
    pub code: Option<String>,
    pub round: u32,
    /// The hooks that let it pass in this round.
    pub answered: Vec<String>,
    /// When the open question was asked.
    pub asked: Timestamp,
    /// When Gate last looked what it would do.
    pub planned: Timestamp,
    /// Who wrote the arguments anew, until Gate has looked what they would do.
    pub replan: Option<Rewritten>,
    pub rewritten_by: Vec<String>,
    pub withheld: bool,
    /// A hook put something else in the place of the result. The reference
    /// tells then what the hook did not hand out.
    #[serde(default)]
    pub result_replaced: bool,
    /// What tells this action from every other one at the service.
    pub mark: String,
    /// Names the resolved action, to notice the same one asked again.
    pub digest: String,
    /// The same as it was asked, where a hook wrote it anew.
    pub asked_as: Option<String>,
    pub reference: Option<Reference>,
    pub created: Timestamp,
    pub updated: Timestamp,
    pub sent_at: Option<Timestamp>,
    /// Nobody waits for how it ends, so its end is an event.
    pub unattended: bool,
    /// The hook that is asked now said that it takes long.
    pub put_off: bool,
    /// Whether Gate looked for an action of unknown outcome.
    pub looked: bool,
    pub earlier: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Rewritten {
    pub hook: String,
    /// In a later round it is no answer any more.
    pub round: u32,
}

impl Kept {
    /// Whether Gate still has something to do for it.
    pub fn is_open(&self) -> bool {
        match self.stage {
            Stage::Asking | Stage::Sending | Stage::Checking => true,
            Stage::Unknown => !self.looked,
            _ => false,
        }
    }

    pub fn target(&self) -> Option<&Target> {
        self.known.as_ref()?.targets.as_ref()?.first()
    }

    /// Whether it surely only reads. Everything else changes the world.
    pub fn only_reads(&self) -> bool {
        let known = self.known.as_ref();
        known.is_some_and(|known| known.reads_only == Some(true))
    }

    /// Until when the open question can be answered.
    pub fn until(&self) -> Timestamp {
        let longest = self.asked + QUESTION_LASTS;
        match (self.stage, self.said.until) {
            // The result of what was done is wanted however late it is.
            (Stage::Checking, _) | (_, None) => longest,
            (_, Some(until)) => until.min(longest),
        }
    }

    pub fn call(&self, content: Option<&Content>) -> Call {
        let (who, name) = match &self.caller {
            Caller::Run { .. } => (Author::Ai, Some("akasha".into())),
            Caller::Ai { name, .. } => (Author::Ai, Some(name.clone())),
            Caller::Akasha => (Author::Program, Some("akasha".into())),
            Caller::Person => (Author::Person, None),
        };
        Call {
            id: self.id.into(),
            caller: self.caller.clone(),
            provenance: Provenance {
                who,
                user: None,
                name,
                call: None,
                rewritten_by: self.rewritten_by.clone(),
            },
            service: self.service.clone(),
            account: self.account.clone(),
            tool: self.tool.clone(),
            arguments: content.map_or(Value::Null, |content| content.arguments.clone()),
            said: self.said.clone(),
            known: self.known.clone().map(|known| Known {
                shows: content.map(|content| content.shows.clone()),
                ..known
            }),
            claimed: self.claimed.clone(),
            earlier: self.earlier.map(CallId::from),
        }
    }

    pub fn state(&self, content: Option<&Content>) -> State {
        let code = || Code::bare(self.code.as_deref().unwrap_or(self.stage.name()));
        match self.stage {
            Stage::Asking | Stage::Sending => State::Waiting,
            Stage::Unknown if !self.looked => State::Waiting,
            Stage::Unknown => State::Unknown,
            Stage::Checking => State::Done {
                result: Value::Null,
                withheld: true,
            },
            Stage::Done => State::Done {
                result: match self.withheld {
                    true => Value::Null,
                    false => self.result(content),
                },
                withheld: self.withheld,
            },
            Stage::Stopped => {
                let hook = self.hook.clone().unwrap_or_default();
                State::Stopped {
                    say: content.and_then(|content| {
                        let said = content.notes.iter().rev().find(|note| note.hook == hook);
                        said.map(|note| note.say.clone())
                    }),
                    code: code(),
                    hook,
                }
            }
            Stage::Expired | Stage::Withdrawn | Stage::Failed => State::Failed { code: code() },
        }
    }

    /// What came of it, as far as the hooks let it pass until now.
    pub fn result(&self, content: Option<&Content>) -> Value {
        content
            .and_then(|content| content.result.clone())
            .unwrap_or_else(|| json!(self.shown_reference()))
    }

    /// The reference, where the hooks left it as it was.
    fn shown_reference(&self) -> Option<&Reference> {
        let shown = !self.withheld && !self.result_replaced;
        self.reference.as_ref().filter(|_| shown)
    }

    /// The event that tells how it ended.
    pub fn outcome(&self, content: Option<&Content>, now: Timestamp) -> KeptEvent {
        let state = self.state(content);
        let mut body = json!({
            "call": self.id.to_string(),
            "subject": self.subject,
            "caller": self.caller,
            "tool": self.tool,
            "target": self.target(),
            "state": state.name(),
            "withheld": self.withheld,
            "hook": self.hook,
            "code": match &state {
                State::Failed { code } => Some(code.to_string()),
                _ => self.code.clone(),
            },
            "reference": self.shown_reference(),
            "changed": false,
            "goes_on": self.said.goes_on,
            "key": self.said.key,
        });
        if let Some(content) = content
            && let Some(before) = &content.before
        {
            body["changed"] = true.into();
            body["text_before"] = before.as_str().into();
            body["text_sent"] = content.shows.as_str().into();
        }
        KeptEvent {
            service: self.service.clone(),
            call: Some(self.id),
            ..KeptEvent::of_gate(
                format!("call:{}:{}", self.id, state.name()),
                self.account.clone(),
                EventKind::Outcome,
                now,
                body,
            )
        }
    }

    pub fn view(&self, content: Option<&Content>, waits_for: Option<String>) -> CallView {
        CallView {
            call: self.call(content),
            state: self.state(content),
            round: self.round,
            waits_for,
            notes: content.map_or_else(Vec::new, |content| content.notes.clone()),
            created: self.created,
            updated: self.updated,
        }
    }
}

/// What a call carries, kept apart because it is removed sooner.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Content {
    /// Null in what an earlier version kept.
    #[serde(default)]
    pub arguments: Value,
    /// The arguments as the connector carries them out.
    pub payload: Value,
    pub shows: String,
    /// What it showed before a hook wrote it anew.
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub notes: Vec<Note>,
}

/// Something that arrived.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct KeptEvent {
    #[serde(skip)]
    pub n: i64,
    #[serde(skip)]
    pub id: String,
    #[serde(skip)]
    pub arrived: Timestamp,
    /// Whether the hooks let it pass.
    #[serde(skip)]
    pub ready: bool,
    /// What it belongs to. Within it nothing overtakes something earlier.
    #[serde(skip)]
    pub place: Option<String>,
    pub at: Timestamp,
    pub service: String,
    pub account: AccountRef,
    pub kind: EventKind,
    pub who: Author,
    pub user: Option<String>,
    pub name: Option<String>,
    pub call: Option<i64>,
    /// The reference it has at the service, where Gate surely made it.
    pub own: Option<String>,
    /// The same where that holds only if a call has it.
    pub maybe_own: Option<String>,
    /// The reference of what it answers.
    pub below: Option<String>,
    /// Whether its ids can hold what somebody wrote as well.
    #[serde(default)]
    pub unfamiliar: bool,
    pub rewritten_by: Vec<String>,
    pub round: u32,
    pub answered: Vec<String>,
    pub asked: Option<Timestamp>,
    pub body: Value,
}

impl KeptEvent {
    /// Something Gate itself has to say. No hook is asked about it.
    pub fn of_gate(
        id: String,
        account: AccountRef,
        kind: EventKind,
        at: Timestamp,
        body: Value,
    ) -> Self {
        Self {
            n: 0,
            id,
            arrived: at,
            ready: true,
            place: None,
            at,
            service: String::new(),
            account,
            kind,
            who: Author::Gate,
            user: None,
            name: None,
            call: None,
            own: None,
            maybe_own: None,
            below: None,
            unfamiliar: false,
            rewritten_by: Vec::new(),
            round: 1,
            answered: Vec::new(),
            asked: None,
            body,
        }
    }

    pub fn shown(self) -> Event {
        Event {
            id: self.id.into(),
            n: self.n.unsigned_abs(),
            arrived: self.arrived,
            at: self.at,
            service: self.service,
            account: self.account,
            kind: self.kind,
            provenance: Provenance {
                who: self.who,
                user: self.user,
                name: self.name,
                call: self.call.map(CallId::from),
                rewritten_by: self.rewritten_by,
            },
            body: self.body,
        }
    }
}

/// Whose doing a message is. `by` is whose account typed it, where somebody
/// did.
pub(crate) fn whose(
    kind: EventKind,
    person: bool,
    doubtful: bool,
    own: bool,
    by: &Value,
) -> Author {
    match by.as_str() {
        _ if person => Author::Person,
        // Who removed it is told by no service.
        _ if doubtful || kind == EventKind::Delete => Author::Unknown,
        _ if own => Author::Gate,
        Some("other") => Author::Other,
        // Their account, and still not certainly their words.
        Some(_) => Author::Unknown,
        None => Author::Program,
    }
}
