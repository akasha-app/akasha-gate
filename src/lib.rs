//! Holds the accounts of a person, applies the limits they set and is the
//! only way from their assistant to outside services.

mod entrance;
mod harden;
mod root;

pub use akasha_gate_connector::error::*;
pub use akasha_gate_connector::{polling, service, text};
pub use akasha_gate_connector_github as github;
pub use akasha_gate_connector_slack as slack;
pub use akasha_gate_core::{Clock, Entrance, Gate, Role, Settings, Watch, parse, socket};
pub use akasha_gate_vault::MasterKey;
pub use akasha_gate_vault::keys;
pub use entrance::{SOCKET_VARIABLE, ask};
pub use harden::harden;
pub use root::directory;
