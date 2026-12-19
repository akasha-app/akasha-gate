use crate::service::{Facts, Reach, Reference, Target};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// How far an action goes, from the facts about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Read,
    /// Only the person sees it, and it can be undone.
    Private,
    /// Only the person sees it, and it cannot be undone.
    Final,
    /// Somebody else sees it or is told, which nothing takes back.
    Reaching,
}

impl Class {
    pub fn of(facts: Facts) -> Self {
        match facts {
            Facts {
                only_reads: true, ..
            } => Self::Read,
            Facts {
                reaches_others: Some(false),
                can_be_undone: Some(true),
                ..
            } => Self::Private,
            Facts {
                reaches_others: Some(false),
                ..
            } => Self::Final,
            _ => Self::Reaching,
        }
    }

    pub fn asks(self) -> bool {
        matches!(self, Self::Final | Self::Reaching)
    }

    /// Whether anybody but the person may see it.
    pub fn reaches(self) -> bool {
        self == Self::Reaching
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::Read => "only reads",
            Self::Private => "only you see it",
            Self::Final => "cannot be undone",
            Self::Reaching => "others see it, and it cannot be undone",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The person was asked.
    Waiting,
    /// The person agreed, and Gate looks once more before it acts.
    Approved,
    Refused,
    Expired,
    Withdrawn,
    /// Recorded before the first byte leaves.
    Sending,
    Done,
    /// The service refused, or it certainly never left.
    Failed,
    /// The connection broke or Gate stopped while sending.
    Unknown,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Approved => "approved",
            Self::Refused => "refused",
            Self::Expired => "expired",
            Self::Withdrawn => "withdrawn",
            Self::Sending => "sending",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        serde_json::from_value(name.into()).ok()
    }
}

/// What settled whether the action may happen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum Decision {
    Class,
    Rule {
        rule: String,
    },
    Person {
        answer: String,
        via: String,
    },
    /// The person refused the same action for the same work before.
    EarlierAnswer {
        request: i64,
    },
}

/// One request to act, in its present state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    #[serde(skip)]
    pub id: i64,
    /// The task or conversation it belongs to.
    pub subject: String,
    /// The run or role it came from.
    pub entrance: String,
    pub account: String,
    /// The connection of the account, which a new one under its name changes.
    pub connection: String,
    pub action: String,
    pub summary: String,
    pub target: Target,
    pub reach: Option<Reach>,
    pub class: Class,
    pub notifies: Vec<String>,
    pub reason: Option<String>,
    pub state: State,
    /// Why it stands where it stands, as a bare code.
    pub why: Option<String>,
    pub decided: Option<Decision>,
    pub decided_at: Option<Timestamp>,
    pub outcome: Option<Reference>,
    /// What tells this action from every other one at the service.
    pub mark: String,
    /// Names the resolved action, to notice the same one asked again.
    pub digest: String,
    pub created: Timestamp,
    pub updated: Timestamp,
    pub expires: Timestamp,
    pub sent_at: Option<Timestamp>,
    /// How often the person was asked; an answer names the round it answers.
    pub round: u32,
    /// Whether the person ever had to be asked.
    pub asked: bool,
    /// Where the question stands, once it was posted.
    pub question: Option<Posted>,
    /// What the question shows now.
    pub shown: Option<String>,
    /// Whether Gate looked for an action of unknown outcome.
    pub looked: bool,
    /// The person took the refusal back.
    pub lifted: bool,
    /// The same action, asked before, that may have arrived after all.
    pub earlier: Option<i64>,
}

/// A question on its way to the conversation, or in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Posted {
    pub round: u32,
    pub account: String,
    pub thread: Option<String>,
    /// Unset while it is not known to have arrived.
    pub at: Option<String>,
}

/// What a request carries, kept apart because it is removed sooner.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Content {
    pub shows: String,
    pub payload: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fact_nobody_could_establish_counts_as_the_stricter_one() {
        let facts = |reaches_others, can_be_undone| Facts {
            only_reads: false,
            reaches_others,
            can_be_undone,
        };
        assert_eq!(Class::of(facts(Some(false), Some(true))), Class::Private);
        assert_eq!(Class::of(facts(Some(false), None)), Class::Final);
        assert_eq!(Class::of(facts(Some(false), Some(false))), Class::Final);
        assert_eq!(Class::of(facts(None, Some(true))), Class::Reaching);
        assert_eq!(Class::of(facts(Some(true), Some(true))), Class::Reaching);
    }
}
