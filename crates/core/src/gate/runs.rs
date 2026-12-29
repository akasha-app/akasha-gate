//! The runs of an assistant, and what lets them in.

use super::Gate;
use crate::hash;
use crate::names::RunId;
use crate::run::{Asker, RunToken, Subject, Who};
use crate::store::Run;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::Place;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

/// Longer than any turn of an assistant, and short enough that a token
/// somebody finds later is of no use.
pub(super) const RUN_LASTS: SignedDuration = SignedDuration::from_hours(24);

impl Gate {
    /// Lets a run in, for one piece of work.
    pub fn open_run(&self, subject: Subject) -> Result<(RunId, RunToken)> {
        self.running()?;
        let subject = match subject {
            Subject::Task(task) => format!("task:{}", plain_task(&task)?),
            Subject::Conversation(conversation) => {
                let place = Place::parse(&conversation)
                    .filter(|place| self.live(&place.account).is_ok())
                    .ok_or_else(|| {
                        GateError::malformed("conversation must be one that an event named")
                    })?;
                format!("conversation:{place}")
            }
        };
        let now = self.now();
        let run = Run {
            id: crate::random::<10>(),
            subject,
            opened: now,
            closed: None,
        };
        let token = RunToken::new();
        self.0.store.write(|session| {
            session.open_run(&run, &hash(token.expose()))?;
            let entry = json!({ "run": run.id, "subject": run.subject });
            session.record(now, "run_opened", None, &entry)
        })?;
        Ok((run.id.into(), token))
    }

    /// Ends what the run's token is good for. Its calls go on, and what
    /// becomes of them is told by events. False where it had ended before.
    pub fn close_run(&self, id: &RunId) -> Result<bool> {
        self.running()?;
        self.end_run(id, None, self.now())
    }

    fn end_run(&self, id: &RunId, why: Option<&str>, now: Timestamp) -> Result<bool> {
        self.0.store.write(|session| {
            session.run(id.as_str())?;
            let closed = session.close_run(id.as_str(), now)?;
            if closed {
                self.leave_unattended(
                    session,
                    |call| matches!(&call.caller, crate::Caller::Run { id: of, .. } if of == id),
                )?;
                let entry = json!({ "run": id, "why": why });
                session.record(now, "run_closed", None, &entry)?;
            }
            Ok(closed)
        })
    }

    pub(super) fn end_lapsed_runs(&self, now: Timestamp) -> Result<()> {
        for run in self.0.store.read(|session| session.open_runs())? {
            if !run.is_open(now) {
                self.end_run(&run.id.into(), Some("lapsed"), now)?;
            }
        }
        Ok(())
    }

    /// The run or the AI a token was made for.
    pub fn asker_of(&self, token: &str) -> Result<Asker> {
        self.running()?;
        let now = self.now();
        let run = match self.0.store.read(|session| session.run_by(&hash(token))) {
            Err(GateError::UnknownRun) => return self.ai_of(token),
            run => run?,
        };
        match run.is_open(now) {
            true => Ok(Asker(Who::Run(run.id.into()))),
            false => Err(GateError::RunEnded),
        }
    }

    pub(crate) fn list_runs(&self) -> Result<Value> {
        let runs = self.0.store.read(|session| session.open_runs())?;
        let runs = runs
            .iter()
            .map(|run| json!({ "id": run.id, "subject": run.subject, "opened": run.opened }));
        Ok(json!({ "runs": runs.collect::<Vec<_>>() }))
    }
}

/// A task is named as short as its list names it, so that no text gets into the
/// record through it.
fn plain_task(task: &str) -> Result<&str> {
    let plain = !task.is_empty()
        && task.len() <= 32
        && task
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
    plain
        .then_some(task)
        .ok_or_else(|| GateError::malformed("task must be a short name of letters and digits"))
}
