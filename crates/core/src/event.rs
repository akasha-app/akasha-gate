//! What arrives, as a receiver or a hook gets it.

use crate::call::{AccountRef, Provenance};
use crate::names::EventId;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    pub id: EventId,
    /// Grows with every event. Events are confirmed by `id`, not up to here.
    pub n: u64,
    pub arrived: Timestamp,
    /// When it happened at the service.
    pub at: Timestamp,
    pub service: String,
    pub account: AccountRef,
    pub kind: EventKind,
    pub provenance: Provenance,
    pub body: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum EventKind {
    Message,
    Edit,
    Delete,
    /// Something changed in a service that is no chat.
    Change,
    /// Something can be missing from this time.
    Gap,
    /// A call ended.
    Outcome,
}

/// Up to which event something is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct EventMark(pub u64);

/// What could not be offered yet, although everything else before the mark was
/// confirmed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaughtUp {
    pub held: Vec<HeldEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldEvent {
    pub id: EventId,
    pub conversation: Option<String>,
    /// The hook that has not let it pass, or the event before it. Unset while
    /// it is open whether Gate itself brought it about.
    pub hook: Option<String>,
    pub since: Timestamp,
}
