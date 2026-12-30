//! Putting a question to a hook.

use super::Gate;
use crate::config::Line;
use crate::hook::{About, Answer, Ended, Hook, Question, Waiting};
use crate::program::Program;
use akasha_gate_connector::error::{GateError, Result};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::AbortHandle;

/// How long a hook has to take back what it began, once its question ended.
const PARTING: Duration = Duration::from_secs(1);

/// A hook in its place among the others.
pub(super) struct Placed {
    pub name: String,
    pub about: Vec<About>,
    by: By,
}

#[derive(Clone)]
enum By {
    Program(Arc<Program>),
    Given(Arc<dyn Hook>),
}

impl Placed {
    /// What makes it another hook when it changes.
    pub fn describe(&self) -> Value {
        let about: Vec<_> = self.about.iter().map(|one| format!("{one:?}")).collect();
        let run = match &self.by {
            By::Program(program) => json!([program.program, program.arguments]),
            By::Given(_) => Value::Null,
        };
        json!([self.name, about, run])
    }
}

/// Puts the programs of the person before the hooks of whoever starts Gate.
pub(super) fn placed(lines: Vec<Line>, given: Vec<Arc<dyn Hook>>) -> Result<Vec<Placed>> {
    let mut placed = Vec::new();
    for line in lines {
        let program = Program::try_from(line)?;
        placed.push(Placed {
            name: program.name.clone(),
            about: program.about.clone(),
            by: By::Program(Arc::new(program)),
        });
    }
    placed.extend(given.into_iter().map(|hook| Placed {
        name: hook.name().into(),
        about: hook.about().to_vec(),
        by: By::Given(hook),
    }));
    let mut names = BTreeSet::new();
    for hook in &placed {
        let plain = (1..=64).contains(&hook.name.len()) && !hook.name.chars().any(char::is_control);
        if !plain || !names.insert(&hook.name) {
            return Err(GateError::Configuration(
                "every hook needs a short name of its own",
            ));
        }
    }
    Ok(placed)
}

/// What came of a question.
pub(super) enum Heard {
    Said(Answer),
    /// The hook broke down or said nothing that can be understood. It has not
    /// agreed.
    Failed,
    /// It ended without the hook.
    Over,
}

struct Asking(AbortHandle);

impl Drop for Asking {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Gate {
    /// Asks one hook, for as long as `over` says that nothing else ended the
    /// question. `put_off` is called once the hook said that it takes long.
    pub(super) async fn put(
        &self,
        hook: &Placed,
        question: Question,
        over: impl Fn() -> Option<Ended>,
        put_off: impl Fn(),
    ) -> Heard {
        // The hook has to hear of a stop, which waits for this.
        let _finishing = self.not_to_be_cut_off();
        let wait = Arc::new(Waiting::default());
        let (mut told, mut moved) = (wait.told(), self.0.moved.subscribe());
        let mut stopping = self.0.stopping.subscribe();
        if *stopping.borrow_and_update() {
            return Heard::Over;
        }
        // A task of its own, so that a hook that panics or blocks takes
        // nothing of Gate's with it.
        let mut asking = {
            let (gate, by, wait) = (self.clone(), hook.by.clone(), Arc::clone(&wait));
            self.0.runtime.spawn(async move {
                match by {
                    By::Program(program) => {
                        let _place = gate.0.programs.acquire().await.ok()?;
                        program.ask(&question).await
                    }
                    By::Given(hook) => Some(hook.ask(&question, &wait).await),
                }
            })
        };
        let _asking = Asking(asking.abort_handle());
        loop {
            tokio::select! {
                biased;
                answer = &mut asking => {
                    if wait.is_later() {
                        put_off();
                    }
                    return match answer {
                        Ok(Some(answer)) => Heard::Said(answer),
                        _ => Heard::Failed,
                    };
                }
                Ok(()) = told.changed() => put_off(),
                _ = moved.changed() => {}
                _ = stopping.changed() => {}
                () = tokio::time::sleep(self.0.pace) => {}
            }
            let ended = match *stopping.borrow_and_update() {
                true => Some(Ended::Stopping),
                false => over(),
            };
            if let Some(ended) = ended {
                wait.end(ended);
                if tokio::time::timeout(PARTING, &mut asking).await.is_err() {
                    // A program is to be gone before Gate is.
                    asking.abort();
                    let _ = tokio::time::timeout(PARTING, &mut asking).await;
                }
                return Heard::Over;
            }
        }
    }

    /// Lets a stop wait, for a while, for whoever holds what this returns.
    pub(super) fn not_to_be_cut_off(&self) -> Finishing {
        self.0.sending.send_modify(|count| *count += 1);
        Finishing(self.clone())
    }
}

pub(super) struct Finishing(Gate);

impl Drop for Finishing {
    fn drop(&mut self) {
        self.0.0.sending.send_modify(|count| *count -= 1);
    }
}
