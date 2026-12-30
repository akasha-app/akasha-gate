//! Calls as whoever makes them sees them.

use super::{Gate, LISTED, lock, place_of};
use crate::call::{AccountRef, CallView, Caller, Filter, Known, Request, State};
use crate::hash;
use crate::hook::About;
use crate::names::CallId;
use crate::request::{Content, Kept, Stage};
use crate::run::{Asker, Who};
use crate::store::{Run, Session};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::Instant;

const LONGEST_KEY: usize = 200;
const LONGEST_REASON: usize = 500;
/// Far more than work needs, and little enough that an AI in a loop neither
/// buries the person nor fills the disk.
const ACTIONS_AN_HOUR: usize = 60;
const READS_AN_HOUR: usize = 600;

impl Asker {
    /// The work a call of theirs belongs to, and who they are for it.
    fn caller(&self, session: &Session, now: Timestamp) -> Result<(String, Caller)> {
        Ok(match &self.0 {
            Who::Akasha => ("akasha".into(), Caller::Akasha),
            Who::Person => ("person".into(), Caller::Person),
            Who::Ai { id, name } => (
                format!("ai:{id}"),
                Caller::Ai {
                    id: id.clone(),
                    name: name.clone(),
                },
            ),
            Who::Run(id) => {
                let run = session.run(id.as_str())?;
                if !run.is_open(now) {
                    return Err(GateError::RunEnded);
                }
                let subject = run.subject;
                (
                    subject.clone(),
                    Caller::Run {
                        id: id.clone(),
                        subject,
                    },
                )
            }
        })
    }

    /// Whose calls they see: nothing stands for everybody's.
    fn sees(&self, session: &Session, now: Timestamp) -> Result<Option<String>> {
        match self.0 {
            Who::Akasha | Who::Person => Ok(None),
            _ => Ok(Some(self.caller(session, now)?.0)),
        }
    }

    /// The call, where they may see it. Somebody else's is as good as none.
    fn find(&self, session: &Session, id: &CallId, now: Timestamp) -> Result<Kept> {
        let seen = self.sees(session, now)?;
        let call = session.call(id.number().ok_or(GateError::UnknownRequest)?)?;
        match seen.is_none_or(|subject| subject == call.subject) {
            true => Ok(call),
            false => Err(GateError::UnknownRequest),
        }
    }
}

impl Gate {
    /// Who the program is that runs Gate within itself.
    pub fn akasha(&self) -> Asker {
        Asker(Who::Akasha)
    }

    /// The person at a surface of Gate's own.
    pub fn person(&self) -> Asker {
        Asker(Who::Person)
    }

    /// An AI the person let in.
    pub fn ai(&self, id: impl Into<crate::AiId>, name: impl Into<String>) -> Asker {
        Asker(Who::Ai {
            id: id.into(),
            name: name.into(),
        })
    }

    /// Asks for something to be done or read, and waits at most `patience` for
    /// what comes of it. Whoever stops waiting before learns of the end by an
    /// event. The same asked again with the same key, or while the first is
    /// still open, is the first.
    pub async fn call(&self, asker: &Asker, request: Request, patience: Duration) -> Result<State> {
        let until = super::after(patience);
        let (gate, asker) = (self.clone(), asker.clone());
        self.over(async move {
            let id = gate.take(&asker, request).await?;
            gate.attend(id, until).await
        })
        .await
    }

    pub fn call_state(&self, asker: &Asker, id: CallId) -> Result<CallView> {
        self.running()?;
        let now = self.now();
        self.0.store.read(|session| {
            let call = asker.find(session, &id, now)?;
            self.view(session, &call)
        })
    }

    /// The calls whoever asks may see, latest first.
    pub fn calls(&self, asker: &Asker, filter: Filter) -> Result<Vec<CallView>> {
        Ok(self.some_calls(asker, filter)?.0)
    }

    pub(crate) fn some_calls(
        &self,
        asker: &Asker,
        filter: Filter,
    ) -> Result<(Vec<CallView>, bool)> {
        use Stage::*;
        self.running()?;
        let stages: &[Stage] = match filter.state.as_deref() {
            None => &[],
            Some("waiting") => &[Asking, Sending, Unknown],
            Some("done") => &[Done, Checking],
            Some("stopped") => &[Stopped],
            Some("failed") => &[Failed, Expired, Withdrawn],
            Some("unknown") => &[Unknown],
            Some(_) => {
                return Err(GateError::malformed("state is not one a call can have"));
            }
        };
        let now = self.now();
        self.0.store.read(|session| {
            let subject = asker.sees(session, now)?;
            let (calls, more) = session.list_calls(
                subject.as_deref(),
                stages,
                filter.key.as_deref(),
                filter.limit.unwrap_or(LISTED),
            )?;
            let mut views = Vec::new();
            for call in calls {
                let view = self.view(session, &call)?;
                // What Gate still looks for counts as waiting.
                if filter
                    .state
                    .as_ref()
                    .is_none_or(|state| view.state.name() == state)
                {
                    views.push(view);
                }
            }
            Ok((views, more))
        })
    }

    fn view(&self, session: &Session, call: &Kept) -> Result<CallView> {
        let about = match call.stage {
            Stage::Asking => Some(About::Out),
            Stage::Checking => Some(About::Result),
            _ => None,
        };
        let waits_for = about
            .and_then(|about| self.next_hook(about, &call.answered))
            .map(|hook| hook.name.clone());
        Ok(call.view(session.content(call.id)?.as_ref(), waits_for))
    }

    /// Takes a call back that is still before the hooks. False where it is too
    /// late for that.
    pub async fn withdraw(&self, asker: &Asker, id: CallId) -> Result<bool> {
        let (gate, asker) = (self.clone(), asker.clone());
        self.over(async move {
            let now = gate.now();
            gate.0.store.write(|session| {
                let mut call = asker.find(session, &id, now)?;
                if call.stage != Stage::Asking {
                    return Ok(false);
                }
                gate.change(session, &mut call, Stage::Withdrawn, now)?;
                Ok(true)
            })
        })
        .await
    }

    /// Notes for calls nobody has an answer to yet that nobody waits for it.
    pub(super) fn leave_unattended(
        &self,
        session: &Session,
        of: impl Fn(&Kept) -> bool,
    ) -> Result<()> {
        for mut call in session.open_calls()? {
            if !call.unattended && of(&call) {
                call.unattended = true;
                session.save_call(&call)?;
            }
        }
        Ok(())
    }

    /// Keeps the call and starts on it, unless it was made before.
    async fn take(&self, asker: &Asker, request: Request) -> Result<i64> {
        let Request {
            account,
            tool,
            arguments,
            said,
        } = request;
        let arguments = match arguments {
            Value::Null => Map::new().into(),
            Value::Object(_) => arguments,
            _ => return Err(GateError::malformed("arguments must be an object")),
        };
        let wrong_key = |key: &String| key.is_empty() || key.len() > LONGEST_KEY;
        if said.key.as_ref().is_some_and(wrong_key) {
            return Err(GateError::malformed("key must be 1 to 200 bytes"));
        }
        let long = |reason: &String| reason.chars().count() > LONGEST_REASON;
        if said.reason.as_ref().is_some_and(long) {
            return Err(GateError::malformed(
                "reason must be at most 500 characters",
            ));
        }
        let as_asked = hash(&json!([account, tool, arguments, null]).to_string());
        let key = said.key.as_deref();
        let now = self.now();
        let (subject, caller, before) = self.0.store.read(|session| {
            let (subject, caller) = asker.caller(session, now)?;
            let before = repeated(session, &subject, key, &as_asked)?;
            Ok((subject, caller, before))
        })?;
        if let Some(before) = before {
            return Ok(before);
        }

        let live = self.live(&account)?;
        let (_, reads) = *live
            .service
            .actions()
            .iter()
            .find(|(name, _)| *name == tool)
            .ok_or(GateError::UnknownAction)?;
        if matches!(caller, Caller::Run { .. } | Caller::Ai { .. }) {
            self.spend(&subject, reads)?;
        }
        let seen_as = self.seen_as(&caller, &subject, &account)?;
        let plan = live.service.plan(&tool, &arguments, &seen_as).await?;
        let now = self.now();
        if said.until.is_some_and(|until| until <= now) {
            return Err(GateError::malformed("until has passed already"));
        }
        let known = Known::of(&plan, live.service.acts_as());
        let content = Content {
            arguments,
            payload: plan.payload,
            shows: plan.shows,
            before: None,
            result: None,
            notes: Vec::new(),
        };
        let digest = digest(live.connection.as_str(), &tool, &known, &content);
        let mut call = Kept {
            id: 0,
            subject,
            caller,
            service: live.kind,
            account: AccountRef {
                id: live.connection.as_str().into(),
                name: account,
            },
            tool,
            known,
            said,
            stage: Stage::Asking,
            hook: None,
            code: None,
            round: 1,
            answered: Vec::new(),
            asked: now,
            planned: now,
            replan: None,
            rewritten_by: Vec::new(),
            withheld: false,
            result_replaced: false,
            mark: crate::random::<10>(),
            digest,
            asked_as: None,
            reference: None,
            created: now,
            updated: now,
            sent_at: None,
            unattended: false,
            put_off: false,
            looked: false,
            earlier: None,
        };
        let id = self.0.store.write(|session| {
            self.running()?;
            // The run may have ended meanwhile.
            asker.caller(session, now)?;
            // Another connection may have taken the place of the one asked.
            let account = session.account(&call.account.name)?;
            if account.connection != call.account.id.as_str() {
                return Err(GateError::UnknownAccount);
            }
            let key = call.said.key.clone();
            // Somebody else may have asked for the same meanwhile.
            if let Some(before) = repeated(session, &call.subject, key.as_deref(), &as_asked)? {
                return Ok(before);
            }
            let before = session.same_call(&call.subject, &call.digest)?;
            let set_key = |id| match &key {
                Some(key) => session.set_key(&call.subject, key, &as_asked, id),
                None => Ok(()),
            };
            match before {
                Some(mut before) if before.is_open() => {
                    set_key(before.id)?;
                    // Whoever asks for it again may go on with it; nobody
                    // takes that back by asking without.
                    if call.said.goes_on && !before.said.goes_on {
                        before.said.goes_on = true;
                        session.save_call(&before)?;
                    }
                    return Ok(before.id);
                }
                // It may have been carried out. Where no hook could stop it
                // from being done twice, it is not done again.
                Some(before) if before.stage == Stage::Unknown => {
                    if !self.has_hooks(About::Out) {
                        set_key(before.id)?;
                        return Ok(before.id);
                    }
                    call.earlier = Some(before.id);
                }
                _ => {}
            }
            session.add_call(&mut call, &content)?;
            if let Some(key) = &key {
                session.set_key(&call.subject, key, &as_asked, call.id)?;
            }
            let mut entry = json!({
                "caller": call.caller, "account": call.account.name, "tool": call.tool,
                "as": call.known.acts_as, "target": call.known.target(),
                "reach": call.known.reach.as_ref().map(reach_in_short),
                "reads_only": reads, "earlier": call.earlier.map(|id| id.to_string()),
            });
            if reads {
                // What was read is not kept, so this says what it was.
                entry["arguments"] = content.payload.clone();
            }
            session.record(now, "called", Some(call.id), &entry)?;
            Ok(call.id)
        })?;
        if id == call.id {
            self.carry_on(id);
        }
        Ok(id)
    }

    /// Waits a while for what becomes of a call, and tells it.
    async fn attend(&self, id: i64, until: Instant) -> Result<State> {
        let mut leaving = Leaving {
            gate: self.clone(),
            id,
            answered: false,
        };
        let mut moved = self.0.moved.subscribe();
        let mut stopping = self.0.stopping.subscribe();
        loop {
            moved.mark_unchanged();
            let over = *stopping.borrow_and_update() || Instant::now() >= until;
            let mut state = self.0.store.read(|session| {
                let call = session.call(id)?;
                let answered = !call.is_open() || call.put_off;
                match answered {
                    true => Ok(Some(call.state(session.content(id)?.as_ref()))),
                    false => Ok(None),
                }
            })?;
            if state.is_none() && over {
                state = Some(self.0.store.write(|session| {
                    let mut call = session.call(id)?;
                    if call.is_open() {
                        call.unattended = true;
                        session.save_call(&call)?;
                    }
                    Ok(call.state(session.content(id)?.as_ref()))
                })?);
            }
            if let Some(state) = state {
                leaving.answered = true;
                return Ok(state);
            }
            tokio::select! {
                _ = moved.changed() => {}
                _ = stopping.changed() => {}
                () = tokio::time::sleep_until(until) => {}
            }
        }
    }

    /// What somebody may see of the direct conversation.
    fn seen_as(&self, caller: &Caller, subject: &str, account: &str) -> Result<service::Caller> {
        if matches!(caller, Caller::Akasha | Caller::Person) {
            return Ok(service::Caller::Akasha);
        }
        let home = place_of(subject).filter(|place| place.account == account);
        let mut threads: Vec<String> = home
            .iter()
            .filter(|place| self.is_with_person(place))
            .map(|place| place.thread.clone())
            .collect();
        let calls = self
            .0
            .store
            .read(|session| session.list_calls(Some(subject), &[Stage::Done], None, 500))?
            .0;
        for call in calls {
            let posted_at = call
                .reference
                .filter(|_| call.account.name == account)
                .and_then(|reference| Some(reference.id.rsplit_once('/')?.1.to_owned()));
            threads.extend(posted_at);
        }
        Ok(service::Caller::Run { home, threads })
    }

    /// The same for a call that was made before.
    pub(super) fn seen_as_before(&self, call: &Kept) -> Result<service::Caller> {
        self.seen_as(&call.caller, &call.subject, &call.account.name)
    }

    /// Counts what is done for one piece of work, however many runs it has.
    fn spend(&self, subject: &str, reads: bool) -> Result<()> {
        let now = self.now();
        let hour_ago = now - SignedDuration::from_hours(1);
        let mut spent = lock(&self.0.spent);
        spent.retain(|_, times| {
            times.retain(|at| *at > hour_ago);
            !times.is_empty()
        });
        let most = if reads {
            READS_AN_HOUR
        } else {
            ACTIONS_AN_HOUR
        };
        let times = spent.entry((subject.into(), reads)).or_default();
        if times.len() >= most {
            return Err(GateError::TooOften);
        }
        times.push(now);
        Ok(())
    }
}

/// Notes that nobody waits any more, also when whoever called just went away.
struct Leaving {
    gate: Gate,
    id: i64,
    answered: bool,
}

impl Drop for Leaving {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        let (gate, id) = (&self.gate, self.id);
        // Where this cannot be written, the next start notes it.
        let _ = gate.0.store.write(|session| {
            let mut call = session.call(id)?;
            if call.is_open() && !call.unattended {
                call.unattended = true;
                session.save_call(&call)?;
            }
            Ok(())
        });
    }
}

impl Run {
    pub(super) fn is_open(&self, now: Timestamp) -> bool {
        self.closed.is_none() && now < self.opened + super::runs::RUN_LASTS
    }
}

/// Names a call as it is carried out.
pub(super) fn digest(connection: &str, tool: &str, known: &Known, content: &Content) -> String {
    let target = known.target().id;
    let name = match known.only_reads() {
        // The words of a search are kept out of the payload, which goes into
        // the ledger, and are only in what is shown.
        true => json!([connection, tool, target, content.payload, content.shows]),
        // Data on disk names actions by just this, those of unknown outcome
        // among them.
        false => json!([connection, tool, target, content.payload]),
    };
    hash(&name.to_string())
}

/// The call the key was used for, if it was.
fn repeated(
    session: &Session,
    subject: &str,
    key: Option<&str>,
    digest: &str,
) -> Result<Option<i64>> {
    let Some(key) = key else { return Ok(None) };
    match session.key(subject, key)? {
        Some((used, id)) if used == digest => Ok(Some(id)),
        Some(_) => Err(GateError::KeyReused),
        None => Ok(None),
    }
}

fn reach_in_short(reach: &service::Reach) -> Value {
    json!({ "kind": reach.kind, "public": reach.public, "people": reach.people, "outside": reach.outside,
            "apps": reach.apps })
}
