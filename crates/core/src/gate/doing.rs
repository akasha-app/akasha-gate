//! Bringing a call to its end: through the hooks, once to the service, and
//! back through the hooks.

use super::accounts::Live;
use super::asking::{Heard, Placed};
use super::calling::digest;
use super::{Gate, Session};
use crate::call::{Known, Note};
use crate::event::EventMark;
use crate::hook::{About, Answer, Asked, Ended, Outcome, Question};
use crate::request::{Content, Kept, Rewritten, Stage};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Facts, Plan, Sent};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

/// How long what a hook let pass is certainly still what it was asked about.
const HOLDS: SignedDuration = SignedDuration::from_mins(1);

const HOOK_FAILED: &str = "hook_failed";

impl Gate {
    /// Moves a call to another stage and leaves its trace.
    pub(super) fn change(
        &self,
        session: &Session,
        call: &mut Kept,
        stage: Stage,
        now: Timestamp,
    ) -> Result<()> {
        call.stage = stage;
        call.updated = now;
        call.put_off = false;
        session.save_call(call)?;
        let mut entry = json!({ "state": stage.name() });
        for (name, value) in [("code", &call.code), ("hook", &call.hook)] {
            if let Some(value) = value {
                entry[name] = value.as_str().into();
            }
        }
        if let Some(reference) = &call.reference {
            entry["reference"] = json!(reference);
        }
        if call.withheld {
            entry["withheld"] = true.into();
        }
        session.record(now, "state", Some(call.id), &entry)?;
        if !call.is_open() && (call.unattended || stage == Stage::Unknown) {
            let content = session.content(call.id)?;
            session.queue(&call.outcome(content.as_ref(), now), false, None)?;
        }
        self.0.moved.send_replace(());
        // Something Gate did may have come back before this was known.
        self.0.arrived.send_replace(());
        Ok(())
    }

    /// Asks every hook again, about what there is now.
    pub(super) fn begin_round(
        &self,
        session: &Session,
        call: &mut Kept,
        why: &str,
        now: Timestamp,
    ) -> Result<()> {
        call.round += 1;
        call.answered.clear();
        call.asked = now;
        call.put_off = false;
        session.save_call(call)?;
        let entry = json!({ "round": call.round, "why": why });
        session.record(now, "asked_anew", Some(call.id), &entry)
    }

    /// What was being sent when Gate stopped may have arrived or not. What was
    /// being read can be read again.
    pub(super) fn settle_interrupted(&self) -> Result<()> {
        let now = self.now();
        self.0.store.write(|session| {
            for mut call in session.open_calls()? {
                if call.stage != Stage::Sending {
                    continue;
                }
                if call.only_reads() {
                    call.stage = Stage::Asking;
                    session.save_call(&call)?;
                } else {
                    call.code = Some("gate_stopped".into());
                    self.change(session, &mut call, Stage::Unknown, now)?;
                }
            }
            self.leave_unattended(session, |_| true)
        })
    }

    /// Works on a call until there is nothing left to do for it.
    pub(super) fn carry_on(&self, id: i64) {
        let gate = self.clone();
        self.work("calls", async move {
            let mut stopping = gate.0.stopping.subscribe();
            while !*stopping.borrow_and_update() {
                match gate.step(id).await {
                    Ok(true) => {}
                    Ok(false) | Err(GateError::UnknownRequest) => return,
                    // It keeps its state, and the next turn tries again.
                    Err(_) => {
                        tokio::select! {
                            _ = stopping.changed() => {}
                            () = tokio::time::sleep(gate.0.pace) => {}
                        }
                    }
                }
            }
        });
    }

    /// Does the next thing there is to do, and says whether there is more.
    async fn step(&self, id: i64) -> Result<bool> {
        let (call, content) = self
            .0
            .store
            .read(|session| Ok((session.call(id)?, session.content(id)?)))?;
        let now = self.now();
        match call.stage {
            Stage::Asking | Stage::Checking if now >= call.until() => {
                self.settle(&call, |session, call| self.expire(session, call, now))?;
            }
            Stage::Asking => {
                let Some(content) = content else {
                    self.fail(&call, "content_removed")?;
                    return Ok(false);
                };
                if let Some(rewritten) = &call.replan {
                    self.look_anew(&call, &content, rewritten).await?;
                } else if let Some(hook) = self.next_hook(About::Out, &call.answered) {
                    self.ask_before(hook, &call, &content).await?;
                } else {
                    self.go(call, content).await?;
                }
            }
            Stage::Checking => match self.next_hook(About::Result, &call.answered) {
                Some(hook) => self.ask_after(hook, &call, content).await?,
                None => self.settle(&call, |session, call| {
                    self.change(session, call, Stage::Done, now)
                })?,
            },
            Stage::Unknown if !call.looked => self.look_for(call, content).await?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Changes a call that is still as it was when `before` was read. What came
    /// in between counts, not what was to be done about something gone.
    fn settle(
        &self,
        before: &Kept,
        work: impl FnOnce(&Session, &mut Kept) -> Result<()>,
    ) -> Result<()> {
        self.0.store.write(|session| {
            let mut call = session.call(before.id)?;
            let same = call.stage == before.stage
                && call.round == before.round
                && call.answered == before.answered
                && call.replan == before.replan;
            match same {
                true => work(session, &mut call),
                false => Ok(()),
            }
        })
    }

    fn fail(&self, call: &Kept, code: &str) -> Result<()> {
        let now = self.now();
        self.settle(call, |session, call| {
            call.code = Some(code.into());
            self.change(session, call, Stage::Failed, now)
        })
    }

    fn expire(&self, session: &Session, call: &mut Kept, now: Timestamp) -> Result<()> {
        if call.stage == Stage::Asking {
            return self.change(session, call, Stage::Expired, now);
        }
        let hook = self.next_hook(About::Result, &call.answered);
        let hook = hook.map(|hook| hook.name.clone()).unwrap_or_default();
        self.withhold(session, call, hook, "expired", now)
    }

    /// The question about a call as it stands, put to one hook.
    async fn put_call(&self, hook: &Placed, call: &Kept, about: Asked) -> Result<Heard> {
        let mark = self.0.store.read(|session| session.mark())?;
        let question = Question {
            call: Some(call.id.into()),
            round: call.round,
            about,
            asked: call.asked,
            until: call.until(),
            heard: EventMark(mark),
        };
        let over = || {
            if self.now() >= call.until() {
                return Some(Ended::Expired);
            }
            // Where it cannot be read, the answer finds out.
            let now = self.0.store.read(|session| session.call(call.id)).ok()?;
            match now.stage {
                Stage::Withdrawn => Some(Ended::Withdrawn),
                stage if stage == call.stage && now.round == call.round => None,
                _ => Some(Ended::Gone),
            }
        };
        let put_off = || {
            // Without it whoever calls waits longer, and loses nothing.
            let _ = self.settle(call, |session, call| {
                call.put_off = true;
                call.unattended = true;
                session.save_call(call)
            });
            self.0.moved.send_replace(());
        };
        Ok(self.put(hook, question, over, put_off).await)
    }

    async fn ask_before(&self, hook: &Placed, call: &Kept, content: &Content) -> Result<()> {
        let about = Asked::Out(call.call(Some(content)));
        let heard = self.put_call(hook, call, about).await?;
        let now = self.now();
        let name = &hook.name;
        self.settle_answer(call, &heard, name, |session, call, content| {
            let stop = |call: &mut Kept, code: &str| {
                call.hook = Some(name.clone());
                call.code = Some(code.into());
                self.change(session, call, Stage::Stopped, now)
            };
            match &heard {
                Heard::Over => Ok(()),
                Heard::Failed => stop(call, HOOK_FAILED),
                Heard::Said(Answer::Stop { code, .. }) => stop(call, code.as_str()),
                Heard::Said(Answer::Rewrite { value, .. }) if *value != content.arguments => {
                    if !value.is_object() {
                        return stop(call, "bad_rewrite");
                    }
                    content.arguments = value.clone();
                    session.set_content(call.id, content)?;
                    call.replan = Some(Rewritten {
                        hook: name.clone(),
                        round: call.round,
                    });
                    session.save_call(call)
                }
                Heard::Said(_) => {
                    call.answered.push(name.clone());
                    call.put_off = false;
                    session.save_call(call)
                }
            }
        })
    }

    async fn ask_after(&self, hook: &Placed, call: &Kept, content: Option<Content>) -> Result<()> {
        let result = call.result(content.as_ref());
        let about = Asked::Result(call.call(content.as_ref()), Outcome { result });
        let heard = self.put_call(hook, call, about).await?;
        let now = self.now();
        let name = &hook.name;
        self.settle_answer(call, &heard, name, |session, call, content| {
            match &heard {
                Heard::Over => return Ok(()),
                Heard::Failed => {
                    return self.withhold(session, call, name.clone(), HOOK_FAILED, now);
                }
                Heard::Said(Answer::Stop { code, .. }) => {
                    return self.withhold(session, call, name.clone(), code.as_str(), now);
                }
                Heard::Said(Answer::Rewrite { value, .. })
                    if content.result.as_ref() != Some(value) =>
                {
                    content.result = Some(value.clone());
                    session.set_content(call.id, content)?;
                    call.result_replaced = *value != json!(call.reference);
                    note_rewrite(call, name);
                }
                Heard::Said(_) => {}
            }
            call.answered.push(name.clone());
            call.put_off = false;
            session.save_call(call)
        })
    }

    /// Keeps an answer together with all that follows from it at once.
    fn settle_answer(
        &self,
        call: &Kept,
        heard: &Heard,
        hook: &str,
        work: impl FnOnce(&Session, &mut Kept, &mut Content) -> Result<()>,
    ) -> Result<()> {
        let (answer, code, say) = match heard {
            Heard::Over => return Ok(()),
            Heard::Failed => ("none", Some(HOOK_FAILED), None),
            Heard::Said(Answer::Pass) => ("pass", None, None),
            Heard::Said(Answer::Rewrite { say, .. }) => ("rewrite", None, say.as_ref()),
            Heard::Said(Answer::Stop { code, say }) => ("stop", Some(code.as_str()), say.as_ref()),
        };
        let now = self.now();
        self.settle(call, |session, call| {
            let about = match call.stage {
                Stage::Checking => "result",
                _ => "out",
            };
            let entry = json!({
                "hook": hook, "round": call.round, "about": about, "answer": answer, "code": code,
            });
            session.record(now, "answered", Some(call.id), &entry)?;
            let mut content = session.content(call.id)?.unwrap_or_default();
            if let Some(say) = say {
                content.notes.push(Note {
                    hook: hook.into(),
                    say: say.clone(),
                });
                session.set_content(call.id, &content)?;
            }
            work(session, call, &mut content)
        })?;
        self.0.moved.send_replace(());
        Ok(())
    }

    /// Ends a call that was carried out without its result.
    fn withhold(
        &self,
        session: &Session,
        call: &mut Kept,
        hook: String,
        code: &str,
        now: Timestamp,
    ) -> Result<()> {
        if let Some(mut content) = session.content(call.id)? {
            content.result = None;
            session.set_content(call.id, &content)?;
        }
        call.withheld = true;
        call.hook = Some(hook);
        call.code = Some(code.into());
        self.change(session, call, Stage::Done, now)
    }

    /// What the call would do now.
    async fn plan(
        &self,
        live: &Live,
        call: &Kept,
        content: &Content,
    ) -> Result<(Option<Known>, Plan)> {
        let seen_as = self.seen_as_before(call)?;
        let plan = live
            .service
            .plan(&call.tool, &content.arguments, &seen_as)
            .await?;
        let mut known = Known::of(&plan, live.service.acts_as());
        let reads = |known: &Option<Known>| {
            let known = known.as_ref();
            known.and_then(|known| known.reads_only)
        };
        if call.only_reads() && reads(&known) != Some(true) {
            // It was counted, kept and recorded as a reading.
            return Err(GateError::refused("no_longer_reads"));
        }
        // Nothing turns an action into a reading, which would not be looked for
        // after a stop.
        if let Some(known) = &mut known
            && known.reads_only == Some(true)
        {
            known.reads_only = reads(&call.known);
        }
        Ok((known, plan))
    }

    /// Establishes what arguments a hook wrote anew would do.
    async fn look_anew(&self, call: &Kept, content: &Content, by: &Rewritten) -> Result<()> {
        let hook = by.hook.as_str();
        let Some(live) = self.live_for(call)? else {
            return Ok(());
        };
        let planned = self.plan(&live, call, content).await;
        let now = self.now();
        let (known, plan) = match planned {
            Ok(planned) => planned,
            Err(GateError::ServiceUnreachable) => return Err(GateError::ServiceUnreachable),
            Err(_) => {
                return self.settle(call, |session, call| {
                    call.replan = None;
                    call.hook = Some(hook.into());
                    call.code = Some("bad_rewrite".into());
                    self.change(session, call, Stage::Stopped, now)
                });
            }
        };
        self.settle(call, |session, call| {
            let mut content = content.clone();
            if plan.shows != content.shows {
                let before = std::mem::replace(&mut content.shows, plan.shows);
                content.before.get_or_insert(before);
            }
            content.payload = plan.payload;
            session.set_content(call.id, &content)?;
            call.known = known;
            call.claimed = plan.claimed;
            name_anew(call, &content);
            call.planned = now;
            call.replan = None;
            if by.round == call.round {
                call.answered.push(hook.into());
            }
            note_rewrite(call, hook);
            session.save_call(call)?;
            let entry = json!({ "hook": hook, "target": call.target() });
            session.record(now, "rewritten", Some(call.id), &entry)
        })
    }

    /// Carries out what every hook let pass.
    async fn go(&self, call: Kept, content: Content) -> Result<()> {
        let Some(live) = self.live_for(&call)? else {
            return Ok(());
        };
        let now = self.now();
        // Between the question and the act the world can move.
        if now - call.planned > HOLDS {
            let (known, plan) = match self.plan(&live, &call, &content).await {
                Ok(planned) => planned,
                Err(GateError::ServiceUnreachable) => return Err(GateError::ServiceUnreachable),
                Err(GateError::ServiceRefused(why)) => return self.fail(&call, &why),
                Err(GateError::UnknownTarget) => return self.fail(&call, "target_gone"),
                Err(error) => return self.fail(&call, error.code()),
            };
            let now = self.now();
            let differs = match (&known, &call.known) {
                (Some(known), Some(before)) => known.differs_from(before),
                (known, before) => known.is_some() != before.is_some(),
            };
            let grown = differs || plan.claimed != call.claimed || plan.shows != content.shows;
            return self.settle(&call, |session, call| {
                call.planned = now;
                if !grown {
                    return session.save_call(call);
                }
                call.known = known;
                call.claimed = plan.claimed;
                let content = Content {
                    payload: plan.payload,
                    shows: plan.shows,
                    ..content
                };
                session.set_content(call.id, &content)?;
                name_anew(call, &content);
                self.begin_round(session, call, "changed", now)
            });
        }
        match call.only_reads() {
            true => self.read(&live, call, content).await,
            false => self.perform(&live, &call, content).await,
        }
    }

    async fn read(&self, live: &Live, mut call: Kept, content: Content) -> Result<()> {
        let now = self.now();
        let mut goes = false;
        self.settle(&call, |session, call| {
            call.stage = Stage::Sending;
            call.updated = now;
            goes = true;
            session.save_call(call)?;
            session.record(now, "reading", Some(call.id), &json!({}))
        })?;
        if !goes {
            return Ok(());
        }
        call.stage = Stage::Sending;
        let known = call.known.clone().unwrap_or_default();
        let plan = Plan {
            action: call.tool.clone(),
            knows_tool: true,
            target: call.target().cloned(),
            reach: known.reach,
            facts: Facts {
                only_reads: Some(true),
                reaches_others: known.reaches_others,
                can_be_undone: known.undo,
            },
            summary: known.summary.unwrap_or_default(),
            notifies: known.notifies,
            shows: content.shows,
            payload: content.payload,
            text_at: None,
            claimed: Default::default(),
        };
        let answer = live.service.read(&plan).await;
        let now = self.now();
        match answer {
            Ok(answer) => self.settle(&call, |session, call| {
                let entry = json!({ "bytes": answer.to_string().len() });
                session.record(now, "read", Some(call.id), &entry)?;
                self.finish(session, call, answer, now)
            }),
            Err(GateError::ServiceRefused(why)) => self.fail(&call, &why),
            Err(error) => self.fail(&call, error.code()),
        }
    }

    async fn perform(&self, live: &Live, call: &Kept, content: Content) -> Result<()> {
        // Before Gate is asked whether it stops, so that a stop waits for it.
        let _finishing = self.not_to_be_cut_off();
        self.running()?;
        let now = self.now();
        let mut goes = false;
        self.settle(call, |session, call| {
            call.sent_at = Some(now);
            goes = true;
            self.change(session, call, Stage::Sending, now)
        })?;
        if !goes {
            return Ok(());
        }
        let target = call.target().cloned().unwrap_or_default();
        let performing = live.service.perform(&target, &content.payload, &call.mark);
        let sent = performing.await;
        let now = self.now();
        self.0.store.write(|session| {
            let mut call = session.call(call.id)?;
            match sent {
                Sent::Done(reference) => {
                    call.reference = Some(reference.clone());
                    self.finish(session, &mut call, json!(reference), now)
                }
                Sent::Answered { reference, answer } => {
                    call.reference = reference;
                    self.finish(session, &mut call, answer, now)
                }
                Sent::Failed(why) => {
                    call.code = Some(why);
                    self.change(session, &mut call, Stage::Failed, now)
                }
                Sent::Unknown => {
                    call.code = Some("connection_broke".into());
                    self.change(session, &mut call, Stage::Unknown, now)
                }
            }
        })
    }

    /// Notes what came of a call, and puts it before the hooks first where
    /// some are asked about results.
    fn finish(
        &self,
        session: &Session,
        call: &mut Kept,
        result: Value,
        now: Timestamp,
    ) -> Result<()> {
        if let Some(mut content) = session.content(call.id)? {
            content.result = Some(result);
            session.set_content(call.id, &content)?;
        }
        call.code = None;
        call.asked = now;
        call.answered.clear();
        let stage = match self.has_hooks(About::Result) {
            true => Stage::Checking,
            false => Stage::Done,
        };
        self.change(session, call, stage, now)
    }

    /// The service a call was made for. Nothing where there is none any more,
    /// and the call has ended by that. One that waits for its keys is out of
    /// reach for now.
    fn live_for(&self, call: &Kept) -> Result<Option<Live>> {
        match self.service_of(call) {
            Ok(Some(live)) => Ok(Some(live)),
            Ok(None) => self.fail(call, "account_removed").map(|()| None),
            Err(GateError::UnknownAction) => self.fail(call, "service_unsupported").map(|()| None),
            Err(error) => Err(error),
        }
    }

    /// Fails as `UnknownAction` where the account rests, since waiting would
    /// be of no use.
    fn service_of(&self, call: &Kept) -> Result<Option<Live>> {
        let same = |connection: &str| connection == call.account.id.as_str();
        let live = self.live(&call.account.name).ok();
        if let Some(live) = live.filter(|live| same(&live.connection)) {
            return Ok(Some(live));
        }
        let accounts = self.0.store.read(|session| session.accounts())?;
        match accounts.iter().find(|one| same(&one.connection)) {
            Some(account) if self.connector_of(account).is_err() => Err(GateError::UnknownAction),
            Some(_) => Err(GateError::ServiceUnreachable),
            None => Ok(None),
        }
    }

    /// Asks the service whether an action of unknown outcome arrived. Gate
    /// never repeats it: what reaches somebody twice cannot be taken back.
    async fn look_for(&self, call: Kept, content: Option<Content>) -> Result<()> {
        let taken = self.0.store.read(|session| session.taken(call.id))?;
        let live = match self.service_of(&call) {
            // Nobody will be able to look there.
            Err(GateError::UnknownAction) => None,
            live => live?,
        };
        let found = match (live, content) {
            (Some(live), Some(content)) => {
                let begun = call.sent_at.unwrap_or(call.created);
                let target = call.target().cloned().unwrap_or_default();
                let finding =
                    live.service
                        .find(&target, &content.payload, &call.mark, &taken, begun);
                match finding.await {
                    Err(GateError::ServiceUnreachable) => {
                        return Err(GateError::ServiceUnreachable);
                    }
                    found => found.unwrap_or_default(),
                }
            }
            _ => None,
        };
        let now = self.now();
        self.settle(&call, |session, call| {
            call.looked = true;
            if let Some(reference) = found {
                call.reference = Some(reference.clone());
                return self.finish(session, call, json!(reference), now);
            }
            call.code = Some("not_found".into());
            self.change(session, call, Stage::Unknown, now)
        })
    }
}

/// Names a call by what it would do now. It is still found by what it was asked
/// as.
fn name_anew(call: &mut Kept, content: &Content) {
    let named = digest(call, content);
    let before = std::mem::replace(&mut call.digest, named);
    call.asked_as.get_or_insert(before);
}

fn note_rewrite(call: &mut Kept, hook: &str) {
    if !call.rewritten_by.iter().any(|one| one == hook) {
        call.rewritten_by.push(hook.into());
    }
}
