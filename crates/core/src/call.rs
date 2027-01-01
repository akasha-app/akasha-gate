//! A call as whoever makes it, judges it or asks about it sees it.

use crate::names::{AccountId, AiId, CallId, Code, RunId};
use akasha_gate_connector::service::{ActsAs, Claimed, Plan, Reach, Target, Who};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What somebody asks Gate to do.
#[derive(Debug, Clone, Default)]
pub struct Request {
    /// The name of the account.
    pub account: String,
    pub tool: String,
    /// An object, as the schema of the tool describes it.
    pub arguments: Value,
    pub said: Said,
}

/// What whoever calls says about the call. Nobody checked it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Said {
    pub reason: Option<String>,
    /// Stands for one call within the same work, however often it is made.
    pub key: Option<String>,
    /// The work goes on with what becomes of it.
    pub goes_on: bool,
    /// Until when it is wanted.
    pub until: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Call {
    pub id: CallId,
    pub caller: Caller,
    pub provenance: Provenance,
    pub service: String,
    pub account: AccountRef,
    pub tool: String,
    /// Null once its text was removed.
    pub arguments: Value,
    pub said: Said,
    /// Unset where the connector does not know the tool.
    pub known: Option<Known>,
    /// What the service says of the tool itself, which nobody checked.
    pub claimed: Claimed,
    /// The same was called before, and nobody can tell whether it was done.
    pub earlier: Option<CallId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Caller {
    Run {
        id: RunId,
        /// The task or the conversation it works on.
        subject: String,
    },
    /// The program that runs Gate within itself.
    Akasha,
    Ai {
        id: AiId,
        /// As it called itself.
        name: String,
    },
    Person,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRef {
    pub id: AccountId,
    pub name: String,
}

/// What the connector knows of a call. A field that is unset is not known, and
/// never harmless.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    pub reads_only: Option<bool>,
    pub reaches_others: Option<bool>,
    pub undo: Option<bool>,
    pub targets: Option<Vec<Target>>,
    pub reach: Option<Reach>,
    pub acts_as: Option<ActsAs>,
    /// Whom it notifies besides those who read the target.
    pub notifies: Option<Vec<Who>>,
    pub summary: Option<String>,
    /// The content as it is sent.
    pub shows: Option<String>,
    /// Points at the text in the arguments that a person may write anew.
    pub text_at: Option<String>,
}

impl Known {
    /// The content is left out: it is kept apart, since it is removed sooner.
    pub(crate) fn of(plan: &Plan, acts_as: Option<ActsAs>) -> Option<Self> {
        plan.knows_tool.then(|| Self {
            reads_only: plan.facts.only_reads,
            reaches_others: plan.facts.reaches_others,
            undo: plan.facts.can_be_undone,
            targets: plan.target.clone().map(|target| vec![target]),
            reach: plan.reach.clone(),
            acts_as,
            notifies: plan.notifies.clone(),
            summary: Some(plan.summary.clone()).filter(|summary| !summary.is_empty()),
            shows: None,
            text_at: plan.text_at.clone(),
        })
    }

    /// Whether it goes elsewhere than before, somebody learns of it now who
    /// would not have, or something else is known of it or nothing any more.
    pub(crate) fn differs_from(&self, before: &Self) -> bool {
        let reaches_more = match (&before.reach, &self.reach) {
            (Some(before), Some(now)) => now.grew_since(before),
            (before, now) => before.is_some() != now.is_some(),
        };
        let notified = before.notifies.as_deref().unwrap_or_default();
        self.targets != before.targets
            || self.reads_only != before.reads_only
            || (self.reaches_others, self.undo) != (before.reaches_others, before.undo)
            || before.notifies.is_some() != self.notifies.is_some()
            || reaches_more
            || self
                .notifies
                .iter()
                .flatten()
                .any(|who| !notified.contains(who))
    }
}

/// Where something came from. Only Gate says so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Provenance {
    pub who: Author,
    /// Who it was at the service, where that is known.
    pub user: Option<String>,
    pub name: Option<String>,
    /// The call that brought it about.
    pub call: Option<CallId>,
    /// The hooks that wrote it anew.
    pub rewritten_by: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Author {
    /// The person typed it.
    Person,
    /// Somebody else did.
    Other,
    Program,
    Ai,
    Gate,
    Unknown,
}

/// How a call stands for whoever made it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[non_exhaustive]
pub enum State {
    Waiting,
    /// It was carried out. `withheld` says that a hook kept the result back
    /// or has not let it pass yet.
    Done {
        result: Value,
        withheld: bool,
    },
    Stopped {
        hook: String,
        code: Code,
        say: Option<String>,
    },
    /// The service refused it, or it certainly never left.
    Failed {
        code: Code,
    },
    /// It may have been carried out or not. Gate never repeats it.
    Unknown,
}

impl State {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Done { .. } => "done",
            Self::Stopped { .. } => "stopped",
            Self::Failed { .. } => "failed",
            Self::Unknown => "unknown",
        }
    }
}

/// What whoever made a call is told of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Told {
    pub call: CallId,
    #[serde(flatten)]
    pub state: State,
    /// What hooks said to them.
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CallView {
    #[serde(flatten)]
    pub call: Call,
    #[serde(flatten)]
    pub state: State,
    pub round: u32,
    /// The hook that has not answered yet.
    pub waits_for: Option<String>,
    /// What hooks said to whoever made the call.
    pub notes: Vec<Note>,
    pub created: Timestamp,
    pub updated: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub hook: String,
    pub say: String,
}

/// Which calls to show. The latest come first.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// A state by its name, such as `waiting`.
    pub state: Option<String>,
    pub key: Option<String>,
    /// Leaves out what surely only reads.
    pub but_readings: bool,
    /// Leaves out the calls of these tools.
    pub but_tools: Vec<String>,
    /// 50 where it is unset.
    pub limit: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_differs_where_more_or_less_is_known_of_it() {
        let nothing = Known::default();
        assert!(!nothing.differs_from(&nothing));
        for known in [
            Known {
                reads_only: Some(false),
                ..Known::default()
            },
            Known {
                reaches_others: Some(false),
                ..Known::default()
            },
            Known {
                undo: Some(true),
                ..Known::default()
            },
            Known {
                targets: Some(Vec::new()),
                ..Known::default()
            },
            Known {
                reach: Some(Reach::default()),
                ..Known::default()
            },
            Known {
                notifies: Some(Vec::new()),
                ..Known::default()
            },
        ] {
            assert!(!known.differs_from(&known), "{known:?}");
            assert!(known.differs_from(&nothing), "{known:?}");
            assert!(nothing.differs_from(&known), "{known:?}");
        }
    }
}
