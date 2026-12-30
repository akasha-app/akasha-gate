//! The paths of Gate that are part of somebody else's site: where an AI calls,
//! where one asks to be let in, and where the person hands in a key that the
//! program around Gate is not to see. Each checks for itself who comes.

mod answer;
mod form;
mod mcp;
mod oauth;
mod origin;
mod places;
mod underway;

pub use form::*;
pub use oauth::Redirect;
pub use origin::*;

use akasha_gate_core::Gate;
use axum::Router;
use axum::routing::{any, post};
use std::time::Duration;

/// How long an AI is held. Its client gives up after a minute.
const HELD: Duration = Duration::from_secs(50);

#[derive(Clone)]
pub struct Entrance {
    gate: Gate,
    origin: Origin,
    held: Duration,
}

impl Entrance {
    /// `origin` also knows where the person is asked about an AI.
    pub fn new(gate: Gate, origin: Origin) -> Self {
        Self {
            gate,
            origin,
            held: HELD,
        }
    }

    /// Lets go of an AI after another time.
    pub fn holding(self, held: Duration) -> Self {
        Self { held, ..self }
    }

    /// The paths, for a site to merge with its own.
    pub fn router(&self) -> Router {
        let mcp = any(mcp::answer).with_state(mcp::Line::new(&self.gate, &self.origin, self.held));
        let keys = post(form::take).with_state(self.clone());
        Router::new()
            .route("/mcp", mcp)
            .route(&format!("{}{{ticket}}", form::KEYS), keys)
            .merge(self.granting())
    }
}
