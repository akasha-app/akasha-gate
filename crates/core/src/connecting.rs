//! What it takes to connect an account from a page of the program that runs
//! Gate.

use crate::names::AccountId;
use akasha_gate_connector::error::Result;
use akasha_gate_connector::service::Returned;
use jiff::Timestamp;
use serde_json::Value;

/// An account that is to be connected.
#[derive(Debug, Clone)]
pub struct NewAccount {
    /// What it is called from now on: up to 32 lower-case letters, digits and
    /// `-`.
    pub name: String,
    /// The kind of service, such as `slack`.
    pub service: String,
    /// Who the person is there, where the keys do not say so. A sign-in at the
    /// service does.
    pub person: Option<String>,
    /// What the service is like, for a kind that
    /// [takes it](akasha_gate_connector::service::Connector::takes_description).
    pub description: Option<Value>,
    /// Whether it may take the place of an account of this name.
    pub replace: bool,
}

/// Says that the person themselves was just asked and agreed. Gate cannot check
/// that. It is there so that whoever writes the program has to say it, once for
/// each thing that is done.
#[derive(Debug)]
pub struct Confirmed(());

impl Confirmed {
    /// To be called at one place: right after the person proved who they are.
    pub fn by_the_person() -> Self {
        Self(())
    }
}

/// What the browser brought back from the service.
pub enum SignInAnswer {
    Code {
        /// Of no use without the secret that Gate alone holds.
        code: String,
        /// What came as `iss` beside it. Without it a service that names itself
        /// there is not believed.
        issuer: Option<String>,
    },
    Refused,
}

impl SignInAnswer {
    pub(crate) fn returned(self) -> Option<Returned> {
        match self {
            Self::Code { code, issuer } => Some(Returned { code, issuer }),
            Self::Refused => None,
        }
    }
}

impl std::fmt::Debug for SignInAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Code { .. } => "Code(…)",
            Self::Refused => "Refused",
        })
    }
}

/// What a ticket is good for.
#[derive(Debug, Clone)]
pub enum Wanted {
    /// Connecting it by the leave the person gives at the service.
    SignIn(NewAccount),
    /// Signing in again to an account there is, which stays the same.
    SignInAgain(AccountId),
    /// Connecting it with keys the person has.
    Keys(NewAccount),
    /// Giving an account new keys.
    Rekey(AccountId),
}

/// Lets somebody hand keys in once. Gate keeps only a digest of it.
pub struct Ticket {
    pub secret: String,
    /// The names of the keys it takes.
    pub fields: Vec<String>,
    pub until: Timestamp,
}

/// What came of a ticket.
pub struct Redeemed {
    /// Where whoever asked for the ticket wants to hear of it.
    pub back: String,
    pub came: Result<Came>,
}

pub enum Came {
    Connected(AccountId),
    /// The person has to allow it there.
    AllowAt(String),
}
