//! Holds the accounts of a person, applies the limits they set and is the
//! only way from their assistant to outside services.

mod entrance;
mod error;
mod gate;
mod harden;
pub mod keys;
mod operation;
pub mod polling;
mod request;
mod root;
mod rules;
pub mod service;
pub mod slack;
mod store;
pub mod text;
mod vault;

pub use entrance::{Entrance, Role, SOCKET_VARIABLE, ask, socket};
pub use error::*;
pub use gate::{Clock, Gate, Settings};
pub use harden::harden;
pub use operation::parse;
pub use root::directory;
pub use store::Watch;
pub use vault::MasterKey;
