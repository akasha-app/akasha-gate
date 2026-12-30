//! What judges. Gate itself judges nothing.

use crate::call::Call;
use crate::event::{Event, EventMark};
use crate::names::{CallId, Code};
use akasha_gate_connector::service::Task;
use jiff::Timestamp;
use serde_json::Value;
use tokio::sync::watch;

pub trait Hook: Send + Sync {
    /// Tells it from every other hook of the same Gate.
    fn name(&self) -> &str;

    /// What it is asked about.
    fn about(&self) -> &[About] {
        &[About::Out, About::Result, About::Event]
    }

    /// May take days, and may itself use the Gate that asks. When the question
    /// ends otherwise, `wait` says so and the future is dropped a moment later.
    /// After a restart the same question is asked again, and has to be answered
    /// the same.
    fn ask<'a>(&'a self, question: &'a Question, wait: &'a Waiting) -> Task<'a, Answer>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum About {
    /// A call before it is carried out.
    Out,
    /// What came of one that was carried out.
    Result,
    /// Something that arrived.
    Event,
}

#[derive(Debug, Clone)]
pub struct Question {
    /// Unset for an event.
    pub call: Option<CallId>,
    /// Names the question together with the call or the event and with what it
    /// is about.
    pub round: u32,
    pub about: Asked,
    pub asked: Timestamp,
    pub until: Timestamp,
    /// The last event Gate had when it asked.
    pub heard: EventMark,
}

#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Asked {
    Out(Call),
    Result(Call, Outcome),
    Event(Event),
}

/// What came of a call that was carried out.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub result: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Pass,
    /// Holds the whole arguments, result or event anew. Of an event only the
    /// `body` counts.
    Rewrite {
        value: Value,
        say: Option<String>,
    },
    Stop {
        code: Code,
        say: Option<String>,
    },
}

/// Lets a hook say that its answer will take long, and tells it when the
/// answer is no longer wanted.
#[derive(Debug)]
pub struct Waiting {
    later: watch::Sender<bool>,
    ended: watch::Sender<Option<Ended>>,
}

/// Why Gate waits no longer for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Ended {
    /// Whoever made the call took it back.
    Withdrawn,
    /// Nobody answered in time.
    Expired,
    /// There is nothing left to decide on, such as after the account was
    /// removed.
    Gone,
    /// Gate stops. It asks the same question again when it starts, so whatever
    /// waits for an answer elsewhere goes on waiting.
    Stopping,
}

impl Default for Waiting {
    fn default() -> Self {
        Self {
            later: watch::Sender::new(false),
            ended: watch::Sender::new(None),
        }
    }
}

impl Waiting {
    /// Lets go of whoever made the call. It is no answer.
    pub fn later(&self) {
        self.later.send_replace(true);
    }

    pub fn is_later(&self) -> bool {
        *self.later.borrow()
    }

    /// Returns once the question ended without this hook's answer. The hook is
    /// dropped a moment later.
    pub async fn ended(&self) -> Ended {
        let mut ended = self.ended.subscribe();
        loop {
            if let Some(why) = *ended.borrow_and_update() {
                return why;
            }
            // It cannot fail while `self` holds the sender.
            let _ = ended.changed().await;
        }
    }

    /// The same without waiting for it, such as while the hook is dropped.
    pub fn has_ended(&self) -> Option<Ended> {
        *self.ended.borrow()
    }

    pub(crate) fn end(&self, why: Ended) {
        self.ended.send_replace(Some(why));
    }

    pub(crate) fn told(&self) -> watch::Receiver<bool> {
        self.later.subscribe()
    }
}
