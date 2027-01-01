//! Gate for a program that runs it within itself: it holds the accounts of a
//! person, and asks the hooks of that program before anything goes out and
//! before anything comes in.
//!
//! No key can be read here. The master key goes in and never out, and the keys
//! of the accounts have no name in this crate:
//!
//! ```
//! let key = akasha_gate::MasterKey::parse(&akasha_gate::MasterKey::generate())?;
//! assert!(!format!("{key:?}").contains("AGE-SECRET-KEY"));
//! # Ok::<(), akasha_gate::GateError>(())
//! ```
//!
//! ```compile_fail,E0616
//! let key = akasha_gate::MasterKey::parse(&akasha_gate::MasterKey::generate()).unwrap();
//! let _ = key.0;
//! ```
//!
//! ```compile_fail,E0277
//! let key = akasha_gate::MasterKey::parse(&akasha_gate::MasterKey::generate()).unwrap();
//! let _ = format!("{key}");
//! ```
//!
//! ```compile_fail,E0277
//! fn stored(_: impl serde::Serialize) {}
//! stored(akasha_gate::MasterKey::parse(&akasha_gate::MasterKey::generate()).unwrap());
//! ```
//!
//! ```compile_fail,E0432
//! use akasha_gate::Keys;
//! ```
//!
//! Nobody but Gate says who asks for something:
//!
//! ```compile_fail,E0423
//! let _ = akasha_gate::Asker(());
//! ```
//!
//! Nor does anybody but the program itself say that the person agreed:
//!
//! ```compile_fail,E0423
//! let _ = akasha_gate::Confirmed(());
//! ```
//!
//! Nor does anybody bring the code for a service, which is handed the keys. What
//! a test needs in its place is in the module `testing`, with the feature of
//! that name:
//!
//! ```compile_fail,E0423
//! let _ = akasha_gate::Connector(todo!());
//! ```

mod gate;
mod harden;
mod services;
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;
#[cfg(feature = "testing")]
pub mod testing;

pub use akasha_gate_connector::error::{GateError, Result};
pub use akasha_gate_connector::service::{
    ActsAs, Claimed, Reach, Reference, SignedInAs, Target, Task, Who,
};
pub use akasha_gate_core::erase;
pub use akasha_gate_core::{
    About, Account, AccountId, AccountRef, Ai, AiId, Answer, Asked, Asker, Author, Call, CallId,
    CallView, Caller, CaughtUp, Code, Confirmed, Ended, Entry, Event, EventId, EventKind,
    EventMark, Filter, Grant, GrantAnswer, HeldEvent, Hook, Known, LedgerFilter, NewAccount, Note,
    Outcome, Provenance, Question, ReceiverName, Request, RunId, RunToken, Said, SignInAnswer,
    State, Status, Subject, Tool, ToolRef, Waiting,
};
pub use akasha_gate_vault::MasterKey;
pub use akasha_gate_web::{KeyForm, Redirect};
pub use gate::*;
pub use harden::harden;
