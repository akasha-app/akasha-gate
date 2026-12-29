//! Bringing what arrived to the receivers: through the hooks, and then until
//! each of them has it.

use super::asking::{Heard, Placed};
use super::{Gate, lock};
use crate::call::Author;
use crate::event::{CaughtUp, Event, EventMark, HeldEvent};
use crate::hook::{About, Answer, Asked, Ended, Question};
use crate::names::{EventId, ReceiverName};
use crate::request::{KeptEvent, QUESTION_LASTS};
use crate::store::Session;
use akasha_gate_connector::error::{GateError, Result};
use serde_json::json;
use std::collections::HashMap;
use std::time::Duration;
use tokio::time::Instant;

/// How many times its pace Gate waits at most before it asks again about an
/// event whose hook broke down.
const LONGEST_PAUSE: u32 = 120;

impl Gate {
    /// Keeps something that arrived. Where nobody has to be asked about it, it
    /// can be offered at once.
    pub(super) fn keep(
        &self,
        session: &Session,
        mut event: KeptEvent,
        droppable: bool,
    ) -> Result<()> {
        event.ready = !self.has_hooks(About::Event)
            && !session.is_held_up(event.place.as_deref())?
            && trace(session, &mut event)?;
        session.queue(&event, droppable, None)
    }

    /// Works on what was not let through yet, one thing after the other in
    /// each place.
    pub(super) async fn bring_forever(self) {
        let mut news = self.0.arrived.subscribe();
        loop {
            news.mark_unchanged();
            let unready = self.0.store.read(|session| session.unready());
            for n in unready.unwrap_or_default() {
                if lock(&self.0.brought).insert(n) {
                    let gate = self.clone();
                    self.work("events", async move {
                        let _brought = Brought(gate.clone(), n);
                        gate.bring(n).await;
                    });
                }
            }
            tokio::select! {
                _ = news.changed() => {}
                () = tokio::time::sleep(self.0.pace) => {}
            }
        }
    }

    /// Brings one event to where it can be offered, or to its end.
    async fn bring(&self, n: i64) {
        let mut failed: u32 = 0;
        let mut stopping = self.0.stopping.subscribe();
        let mut moved = self.0.moved.subscribe();
        while !*stopping.borrow_and_update() {
            moved.mark_unchanged();
            let pause = match self.bring_on(n).await {
                Ok(Brings::On) => {
                    failed = 0;
                    continue;
                }
                Ok(Brings::Nothing) => return,
                Ok(Brings::Untraced) | Err(_) => self.0.pace,
                Ok(Brings::Failed) => {
                    failed += 1;
                    let times = 1_u32.checked_shl(failed - 1).unwrap_or(LONGEST_PAUSE);
                    let pause = self.0.pace * times.min(LONGEST_PAUSE);
                    tokio::select! {
                        _ = stopping.changed() => {}
                        () = tokio::time::sleep(pause) => {}
                    }
                    continue;
                }
            };
            tokio::select! {
                _ = moved.changed() => {}
                _ = stopping.changed() => {}
                () = tokio::time::sleep(pause) => {}
            }
        }
    }

    async fn bring_on(&self, n: i64) -> Result<Brings> {
        let now = self.now();
        // Whose doing it is belongs into the question.
        let (event, traced, mark) = self.0.store.write(|session| {
            let Some(mut event) = session.event(n)?.filter(|event| !event.ready) else {
                return Ok((None, false, 0));
            };
            let traced = trace(session, &mut event)?;
            if traced {
                let next = self.next_hook(About::Event, &event.answered);
                let lapsed = event
                    .asked
                    .is_none_or(|asked| now >= asked + QUESTION_LASTS);
                if lapsed {
                    event.asked = Some(now);
                }
                event.ready = next.is_none();
                session.save_event(&event)?;
            }
            Ok((Some(event), traced, session.mark()?))
        })?;
        let Some(event) = event else {
            return Ok(Brings::Nothing);
        };
        if !traced {
            return Ok(Brings::Untraced);
        }
        let Some(hook) = self.next_hook(About::Event, &event.answered) else {
            self.0.arrived.send_replace(());
            return Ok(Brings::Nothing);
        };
        self.ask_about(hook, event, mark).await
    }

    async fn ask_about(&self, hook: &Placed, event: KeptEvent, mark: u64) -> Result<Brings> {
        let asked = event.asked.unwrap_or_else(|| self.now());
        let until = asked + QUESTION_LASTS;
        let question = Question {
            call: None,
            round: event.round,
            about: Asked::Event(event.clone().shown()),
            asked,
            until,
            heard: EventMark(mark),
        };
        let over = || {
            if self.now() >= until {
                return Some(Ended::Expired);
            }
            // Where it cannot be read, the answer finds out.
            let now = self.0.store.read(|session| session.event(event.n)).ok()?;
            let same = now.is_some_and(|now| now.round == event.round);
            (!same).then_some(Ended::Gone)
        };
        let heard = self.put(hook, question, over, || {}).await;
        let now = self.now();
        let name = &hook.name;
        let brings = self.0.store.write(|session| {
            let same = |kept: &KeptEvent| {
                kept.round == event.round && kept.answered == event.answered && !kept.ready
            };
            let Some(mut kept) = session.event(event.n)?.filter(same) else {
                return Ok(Brings::On);
            };
            let mut entry = json!({ "id": kept.id, "hook": name });
            match &heard {
                Heard::Over => return Ok(Brings::On),
                Heard::Failed => return Ok(Brings::Failed),
                Heard::Said(Answer::Stop { code, .. }) => {
                    entry["code"] = code.as_str().into();
                    session.record(now, "event_stopped", None, &entry)?;
                    session.remove_event(kept.n)?;
                    return Ok(Brings::On);
                }
                Heard::Said(Answer::Rewrite { value, .. }) => {
                    let body = &value["body"];
                    if !body.is_object() {
                        return Ok(Brings::Failed);
                    }
                    if *body != kept.body {
                        kept.body = body.clone();
                        kept.rewritten_by.push(name.clone());
                        session.record(now, "event_rewritten", None, &entry)?;
                    }
                }
                Heard::Said(Answer::Pass) => {}
            }
            kept.answered.push(name.clone());
            session.save_event(&kept)?;
            Ok(Brings::On)
        })?;
        // One less may be in the way of those who wait to be caught up.
        self.0.arrived.send_replace(());
        Ok(brings)
    }

    fn check_receiver(&self, session: &Session, who: &ReceiverName) -> Result<()> {
        match session.receivers()?.iter().any(|name| name == who.as_str()) {
            true => Ok(()),
            false => Err(GateError::UnknownReceiver),
        }
    }

    /// The oldest events `who` has not confirmed, once there are some or `wait`
    /// is over. One can come twice, and has the same id then.
    pub async fn events(
        &self,
        who: &ReceiverName,
        limit: usize,
        wait: Duration,
    ) -> Result<Vec<Event>> {
        let until = super::after(wait);
        let (gate, who) = (self.clone(), who.clone());
        self.over(async move {
            let mut news = gate.0.arrived.subscribe();
            let mut stopping = gate.0.stopping.subscribe();
            loop {
                news.mark_unchanged();
                gate.running()?;
                let events = gate.0.store.read(|session| {
                    gate.check_receiver(session, &who)?;
                    session.offered(who.as_str(), limit)
                })?;
                if !events.is_empty() || Instant::now() >= until {
                    return Ok(events.into_iter().map(KeptEvent::shown).collect());
                }
                tokio::select! {
                    _ = news.changed() => {}
                    _ = stopping.changed() => {}
                    () = tokio::time::sleep_until(until) => {}
                }
            }
        })
        .await
    }

    /// Notes that `who` has these for good. Returns those it was never offered
    /// or had confirmed before.
    pub fn confirm(&self, who: &ReceiverName, ids: &[EventId]) -> Result<Vec<EventId>> {
        self.running()?;
        let unknown = self.0.store.write(|session| {
            self.check_receiver(session, who)?;
            let mut unknown = Vec::new();
            for id in ids {
                if !session.confirm(who.as_str(), id.as_str())? {
                    unknown.push(id.clone());
                }
            }
            Ok(unknown)
        })?;
        self.0.confirmed.send_replace(());
        Ok(unknown)
    }

    /// Waits until `who` has confirmed every event up to `mark` that it could,
    /// and names those a hook has not let through.
    pub async fn caught_up(&self, who: &ReceiverName, mark: EventMark) -> Result<CaughtUp> {
        let (gate, who) = (self.clone(), who.clone());
        self.over(async move {
            let mut confirmed = gate.0.confirmed.subscribe();
            let mut stopping = gate.0.stopping.subscribe();
            loop {
                confirmed.mark_unchanged();
                gate.running()?;
                let held = gate.0.store.read(|session| {
                    gate.check_receiver(session, &who)?;
                    match session.owes(who.as_str(), mark.0)? {
                        true => Ok(None),
                        false => session.held(who.as_str(), mark.0).map(Some),
                    }
                })?;
                if let Some(held) = held {
                    return Ok(CaughtUp {
                        held: gate.describe_held(held),
                    });
                }
                tokio::select! {
                    _ = confirmed.changed() => {}
                    _ = stopping.changed() => {}
                    // What nobody confirms can still be dropped.
                    () = tokio::time::sleep(gate.0.pace) => {}
                }
            }
        })
        .await
    }

    fn describe_held(&self, held: Vec<KeptEvent>) -> Vec<HeldEvent> {
        let hook_before = |event: &KeptEvent| {
            // Before that it was not put before any.
            event.asked?;
            self.next_hook(About::Event, &event.answered)
                .map(|hook| hook.name.as_str())
        };
        // The oldest of each place is the one that is asked about.
        let mut fronts = HashMap::new();
        for event in &held {
            if let Some(place) = &event.place {
                fronts.entry(place).or_insert_with(|| hook_before(event));
            }
        }
        let hook_of = |event: &KeptEvent| match &event.place {
            Some(place) => fronts[place].map(Into::into),
            None => hook_before(event).map(Into::into),
        };
        let describe = |event: &KeptEvent| HeldEvent {
            id: event.id.as_str().into(),
            conversation: event.body["conversation"].as_str().map(Into::into),
            hook: hook_of(event),
            since: event.arrived,
        };
        held.iter().map(describe).collect()
    }
}

/// What came of working on an event.
enum Brings {
    /// It changed, or somebody else changed it.
    On,
    /// There is nothing left to do.
    Nothing,
    /// Whether Gate brought it about is not known yet.
    Untraced,
    /// A hook broke down.
    Failed,
}

struct Brought(Gate, i64);

impl Drop for Brought {
    fn drop(&mut self) {
        lock(&self.0.0.brought).remove(&self.1);
        // The next one of the same place can have its turn.
        self.0.0.arrived.send_replace(());
    }
}

/// Finds the calls something belongs to. False for now, where Gate may be about
/// to learn that it did this itself: without that it would look like somebody
/// else's.
fn trace(session: &Session, event: &mut KeptEvent) -> Result<bool> {
    let connection = event.account.id.as_str().to_owned();
    // Which call an own message belongs to is known only once the service
    // confirmed it, which may be after the message came back.
    for (reference, looked_for) in [(&event.own, false), (&event.maybe_own, true)] {
        let Some(reference) = reference else { continue };
        match session.call_of(&connection, reference)? {
            Some(call) => {
                event.call = Some(call);
                event.who = Author::Gate;
            }
            None if session.is_unsettled(&connection, looked_for)? => return Ok(false),
            None => {}
        }
    }
    event.own = None;
    event.maybe_own = None;
    if let Some(below) = event.below.take()
        && let Some(call) = session.call_of(&connection, &below)?
    {
        let call = session.call(call)?;
        event.body["about"] = json!({ "call": call.id.to_string(), "subject": call.subject });
    }
    Ok(true)
}
