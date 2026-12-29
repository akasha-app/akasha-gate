//! The centre of Gate, which knows no service, and the record it keeps.

mod account;
mod ai;
mod call;
mod command;
mod config;
mod connecting;
mod convert;
mod entrance;
pub mod erase;
mod event;
mod gate;
mod hook;
mod ledger;
mod names;
mod offer;
mod program;
mod request;
mod run;
mod store;
pub mod testing;

pub use account::*;
pub use ai::*;
pub use call::*;
pub use command::parse;
pub use connecting::*;
pub use entrance::{ask, longest_socket, socket};
pub use event::*;
pub use gate::*;
pub use hook::*;
pub use ledger::*;
pub use names::*;
pub use offer::*;
pub use run::*;
pub use store::Watch;

use sha2::{Digest, Sha256};

pub(crate) fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A name nobody can guess or meet twice.
pub(crate) fn random<const BYTES: usize>() -> String {
    let mut bytes = [0_u8; BYTES];
    // Without randomness marks and runs could collide, so Gate cannot go on.
    getrandom::fill(&mut bytes).expect("the system provides randomness");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
