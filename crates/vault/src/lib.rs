//! Keeps the keys of the accounts and finds the master key they are sealed
//! with.

pub mod keys;
pub mod root;
mod vault;

pub use vault::{MasterKey, Vault};
