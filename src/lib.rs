//! Holds the accounts of a person, applies the limits they set and is the
//! only way from their assistant to outside services.

pub mod clickup;
mod entrance;
mod error;
mod gate;
pub mod github;
mod harden;
mod input;
pub mod keys;
mod operation;
pub mod polling;
mod request;
mod rest;
mod root;
mod rules;
pub mod service;
pub mod slack;
pub mod slite;
mod store;
pub mod text;
mod twins;
mod vault;
mod wording;

pub use entrance::{Entrance, Role, SOCKET_VARIABLE, ask, socket};
pub use error::*;
pub use gate::{Clock, Gate, Settings};
pub use harden::harden;
pub use operation::parse;
pub use root::directory;
pub use store::Watch;
pub use vault::MasterKey;
