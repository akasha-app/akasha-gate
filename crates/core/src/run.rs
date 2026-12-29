//! Whoever calls, and how Gate knows it.

use crate::names::{AiId, RunId};

/// What a run is for.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Subject {
    /// A task by its short name.
    Task(String),
    /// A conversation as an event names it.
    Conversation(String),
}

/// Lets a run call until it is closed, or for a day. Gate keeps only a hash of
/// it.
#[derive(Clone, PartialEq, Eq)]
pub struct RunToken(String);

impl RunToken {
    pub(crate) fn new() -> Self {
        Self(crate::random::<32>())
    }

    /// The token itself, to hand it to the run and to nobody else.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for RunToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RunToken(…)")
    }
}

/// Who asks something of Gate. Only Gate makes one, so that nobody can speak
/// for somebody else.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Asker(pub(crate) Who);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Who {
    Akasha,
    Run(RunId),
    Ai { id: AiId, name: String },
    Person,
}
