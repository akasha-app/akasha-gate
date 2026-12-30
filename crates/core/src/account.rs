//! What is connected, and how Gate itself stands.

use crate::names::{AccountId, Code, ReceiverName};
use akasha_gate_connector::service::SignedInAs;
pub use akasha_gate_connector::service::Tool;
use jiff::Timestamp;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Account {
    pub id: AccountId,
    pub name: String,
    pub service: String,
    /// To show. Whoever has to tell accounts apart does so by `id`.
    pub signed_in: SignedInAs,
    /// Whether what happens there arrives now.
    pub listening: bool,
    /// `keys_missing` where the person has to give the keys again,
    /// `sign_in_ended` where they have to sign in again, and
    /// `service_unsupported` where Gate has no code for the service.
    pub trouble: Option<Code>,
    /// The permissions it goes on without. What needs one of them fails, and
    /// all else works. The person gives them by signing in again.
    pub lacks: Vec<String>,
    /// The tool that reads what is said where things arrive from.
    pub reading: Option<String>,
    /// When it was disconnected, or another took its place. Only `id`, `name`
    /// and `service` say something then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<Timestamp>,
}

/// How Gate stands now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub running: bool,
    pub accounts: Vec<Account>,
    /// In the order in which they are asked.
    pub hooks: Vec<String>,
    pub receivers: Vec<ReceiverName>,
    /// How many calls are not at their end.
    pub waiting: usize,
    /// Which of Gate's own work ended by a defect. A start brings it back.
    pub broken: Vec<String>,
}
