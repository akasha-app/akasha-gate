//! The centre of Gate, which knows no service, and the record it keeps.

mod entrance;
mod gate;
mod operation;
mod request;
mod rules;
mod store;

pub use entrance::{Entrance, Role, longest_socket, socket};
pub use gate::{Clock, Gate, Settings};
pub use operation::parse;
pub use store::Watch;
