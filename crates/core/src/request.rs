use akasha_gate_connector::service::{ActsAs, Facts, Reach, Reference, Target};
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Waits for the model to compare it with what the person said.
    Judging,
    /// Waits for the person.
    Waiting,
    /// It may happen, and Gate looks once more before it acts.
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
            Self::Judging => "judging",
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
    /// The model found that it follows from the person's words or policy.
    Model {
        why: Option<String>,
    },
    Person {
        answer: String,
        via: String,
        /// Whether they wrote the text anew.
        #[serde(default)]
        changed: bool,
    },
    /// The person refused the same action for the same work before.
    EarlierAnswer {
        request: i64,
    },
}

/// What the model said about a request. Why is gone once it was erased.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Judged {
    pub verdict: String,
    pub why: Option<String>,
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
    /// Not known of a request from before Gate kept it.
    #[serde(default, rename = "as")]
    pub acts_as: Option<ActsAs>,
    pub summary: String,
    pub target: Target,
    /// The thread of the target it replies in.
    #[serde(default)]
    pub thread: Option<String>,
    pub reach: Option<Reach>,
    pub class: Class,
    pub notifies: Vec<String>,
    pub reason: Option<String>,
    /// Whether the person can write its text anew.
    pub editable: bool,
    pub judged: Option<Judged>,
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
    /// Grows when what there is to decide on changes. A verdict and an answer
    /// name the round they were given for.
    pub round: u32,
    /// No run waits for how it ends, so its end is an arrival.
    pub unattended: bool,
    /// Whether Gate looked for an action of unknown outcome.
    pub looked: bool,
    /// The person took the refusal back.
    pub lifted: bool,
    /// The same action, asked before, that may have arrived after all.
    pub earlier: Option<i64>,
    /// The run said that its work goes on with what becomes of it.
    #[serde(default)]
    pub goes_on: bool,
}

/// What a request carries, kept apart because it is removed sooner.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Content {
    pub shows: String,
    /// What it showed before the person wrote it anew.
    #[serde(default)]
    pub before: Option<String>,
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

    #[test]
    fn a_request_an_earlier_version_kept_can_still_be_read() {
        let kept = r##"{
            "subject": "task:t1", "entrance": "run:r", "account": "studio",
            "connection": "c", "action": "message.post", "summary": "Post a message",
            "target": { "id": "C1", "name": "#proofs" },
            "reach": { "kind": "private channel", "people": 2, "outside": 0, "apps": 0,
                       "members": ["U1", "U2"] },
            "class": "reaching", "notifies": [], "reason": null, "editable": true,
            "judged": null, "state": "waiting", "why": null, "decided": null,
            "decided_at": null, "outcome": null, "mark": "m", "digest": "d",
            "created": "2026-12-21T09:00:00Z", "updated": "2026-12-21T09:00:00Z",
            "expires": "2026-12-22T09:00:00Z", "sent_at": null, "round": 1,
            "unattended": false, "looked": false, "lifted": false, "earlier": null
        }"##;
        let request: Request = serde_json::from_str(kept).unwrap();
        assert_eq!(request.acts_as, None);
        assert!(!request.reach.unwrap().public);
    }
}
