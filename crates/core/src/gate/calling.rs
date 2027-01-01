//! Calls as whoever makes them sees them.

use super::{Gate, LISTED, lock, place_of};
use crate::account::Tool;
use crate::call::{AccountRef, CallView, Caller, Filter, Known, Request, State, Told};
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
            Who::Ai(id) => {
                let ai = session.ai(id, now)?;
                (
                    format!("ai:{id}"),
                    Caller::Ai {
                        id: id.clone(),
                        name: ai.client.name.unwrap_or_default(),
                    },
                )
            }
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

    /// Asks for something to be done or read, and waits at most `patience` for
    /// what comes of it. Whoever stops waiting before learns of the end by an
    /// event. The same asked again with the same key, or while the first is
    /// still open, is the first.
    pub async fn call(&self, asker: &Asker, request: Request, patience: Duration) -> Result<State> {
        let until = super::after(patience);
        let (gate, asker) = (self.clone(), asker.clone());
        self.over(async move {
            let (_, leaving) = gate.take(&asker, request, Leaving::goes_on).await?;
            gate.attend(leaving, until).await
        })
        .await
    }

    /// The same for somebody at the end of a line. Hanging up before an answer
    /// takes the call back, while it is before the hooks and nobody else waits
    /// for it or was told that it does.
    pub async fn call_on_a_line(
        &self,
        asker: &Asker,
        request: Request,
        patience: Duration,
    ) -> Result<Told> {
        let until = super::after(patience);
        let (gate, asker) = (self.clone(), asker.clone());
        self.over(async move {
            // The service may take long to say what the call would do. Nothing
            // is kept before that, so there is no call yet to wait for.
            let taking = gate.take(&asker, request, Leaving::takes_back);
            let (id, leaving) = tokio::time::timeout_at(until, taking)
                .await
                .map_err(|_| GateError::ServiceUnreachable)??;
            let state = gate.attend(leaving, until).await?;
            let content = gate.0.store.read(|session| session.content(id))?;
            Ok(Told {
                call: id.into(),
                state,
                notes: content.map_or_else(Vec::new, |content| content.notes),
            })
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
                filter.but_readings,
                &filter.but_tools,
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

    /// Keeps the call and starts on it, unless it was made before. Whoever asks
    /// waits for it from the moment it is found or kept.
    async fn take(&self, asker: &Asker, request: Request, left: Left) -> Result<(i64, Leaving)> {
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
        let mut leaving = Leaving::new(self, left);
        let now = self.now();
        let (subject, caller, before) = self.0.store.read(|session| {
            let (subject, caller) = asker.caller(session, now)?;
            asker.check_shown(session, &account, &tool, now)?;
            let before = repeated(session, &subject, key, &as_asked)?;
            Ok((subject, caller, before.map(|id| leaving.join(id))))
        })?;
        if let Some(before) = before {
            return Ok((before, leaving));
        }

        let live = self.live(&account)?;
        let offered = live.offered(&account).into_iter();
        let Tool { reads_only, .. } = offered
            .map(|one| one.tool)
            .find(|one| one.name == tool)
            .ok_or_else(|| match live.service.lacks_for(&tool) {
                Some(permission) => GateError::MissingPermission(permission.into()),
                None => GateError::UnknownAction,
            })?;
        let seems_to_read = reads_only == Some(true);
        let is_limited = matches!(caller, Caller::Run { .. } | Caller::Ai { .. });
        if is_limited {
            self.spend(&subject, seems_to_read)?;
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
            claimed: plan.claimed,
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
            digest: String::new(),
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
        call.digest = digest(&call, &content);
        let reads = call.only_reads();
        if is_limited && seems_to_read && !reads {
            self.spend(&call.subject, false)?;
        }
        let kept = self.0.store.write(|session| {
            self.running()?;
            // The run or the AI may have ended meanwhile, or the AI be shown
            // something else.
            asker.caller(session, now)?;
            asker.check_shown(session, &call.account.name, &call.tool, now)?;
            // Another connection may have taken the place of the one asked.
            let account = session.account(&call.account.name)?;
            if account.connection != call.account.id.as_str() {
                return Err(GateError::UnknownAccount);
            }
            let key = call.said.key.clone();
            // Somebody else may have asked for the same meanwhile.
            if let Some(before) = repeated(session, &call.subject, key.as_deref(), &as_asked)? {
                return Ok(leaving.join(before));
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
                    return Ok(leaving.join(before.id));
                }
                Some(before) if before.stage == Stage::Unknown => {
                    call.earlier = Some(before.id);
                }
                _ => {}
            }
            session.add_call(&mut call, &content)?;
            if let Some(key) = &key {
                session.set_key(&call.subject, key, &as_asked, call.id)?;
            }
            let known = call.known.as_ref();
            let mut entry = json!({
                "caller": call.caller, "account": call.account.name, "tool": call.tool,
                "as": known.and_then(|known| known.acts_as), "target": call.target(),
                "reach": known.and_then(|known| known.reach.as_ref()).map(reach_in_short),
                "reads_only": known.and_then(|known| known.reads_only), "earlier": call.earlier.map(|id| id.to_string()),
            });
            if reads {
                // What was read is not kept, so this says what it was.
                entry["arguments"] = content.payload.clone();
            }
            session.record(now, "called", Some(call.id), &entry)?;
            Ok(leaving.join(call.id))
        });
        let id = match kept {
            Ok(id) => id,
            Err(error) => {
                // The error is an answer, and nothing was joined after all.
                leaving.answered = true;
                return Err(error);
            }
        };
        if id == call.id {
            self.carry_on(id);
        }
        Ok((id, leaving))
    }

    /// Waits a while for what becomes of a call, and tells it.
    async fn attend(&self, mut leaving: Leaving, until: Instant) -> Result<State> {
        let id = leaving.id.ok_or(GateError::UnknownRequest)?;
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
            .read(|session| {
                session.list_calls(Some(subject), &[Stage::Done], None, false, &[], 500)
            })?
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

/// What becomes of a call when somebody goes away. It is told whether anybody
/// else waits.
type Left = fn(&Leaving, bool, &Session, Kept) -> Result<()>;

/// Somebody who waits for a call, and may just go away.
struct Leaving {
    gate: Gate,
    /// Nothing until there is a call to wait for.
    id: Option<i64>,
    answered: bool,
    left: Left,
}

impl Leaving {
    fn new(gate: &Gate, left: Left) -> Self {
        Self {
            gate: gate.clone(),
            id: None,
            answered: false,
            left,
        }
    }

    /// Counts them among those who wait for the call. Only the transaction that
    /// finds or keeps the call may do so: whoever leaves counts in one as well,
    /// so nobody joins a call that is just being taken back.
    fn join(&mut self, id: i64) -> i64 {
        *lock(&self.gate.0.attended).entry(id).or_default() += 1;
        self.id = Some(id);
        id
    }

    /// Whether anybody else still waits.
    fn part(&self, id: i64) -> bool {
        let mut attended = lock(&self.gate.0.attended);
        let left = attended.get(&id).map_or(0, |count| count - 1);
        match left {
            0 => attended.remove(&id),
            _ => attended.insert(id, left),
        };
        left > 0
    }

    fn goes_on(&self, _others: bool, session: &Session, mut call: Kept) -> Result<()> {
        if call.is_open() && !call.unattended {
            call.unattended = true;
            session.save_call(&call)?;
        }
        Ok(())
    }

    fn takes_back(&self, others: bool, session: &Session, mut call: Kept) -> Result<()> {
        if others {
            return Ok(());
        }
        // Where Gate stops, it was not the caller who hung up.
        let stops = self.gate.running().is_err();
        if call.stage != Stage::Asking || call.unattended || stops {
            return self.goes_on(others, session, call);
        }
        let now = self.gate.now();
        self.gate.change(session, &mut call, Stage::Withdrawn, now)
    }
}

impl Drop for Leaving {
    fn drop(&mut self) {
        let Some(id) = self.id else { return };
        let mut counted = true;
        if !self.answered {
            // Where this cannot be written, the next start notes it.
            let _ = self.gate.0.store.write(|session| {
                let others = self.part(id);
                counted = false;
                let call = session.call(id)?;
                (self.left)(self, others, session, call)
            });
        }
        if counted {
            self.part(id);
        }
    }
}

impl Run {
    pub(super) fn is_open(&self, now: Timestamp) -> bool {
        self.closed.is_none() && now < self.opened + super::runs::RUN_LASTS
    }
}

/// Names a call as it is carried out.
pub(super) fn digest(call: &Kept, content: &Content) -> String {
    let (connection, tool) = (call.account.id.as_str(), call.tool.as_str());
    let target = call.target().map_or("", |target| &target.id);
    let name = match call.only_reads() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::call::Said;
    use crate::gate::Settings;
    use akasha_gate_vault::MasterKey;
    use akasha_gate_vault::keys::KeyStore;

    struct Pocket(String);

    impl KeyStore for Pocket {
        fn load(&self) -> Result<Option<MasterKey>> {
            MasterKey::parse(&self.0).map(Some)
        }
        fn save(&self, _key: &str) -> Result<()> {
            unreachable!("the pocket has a key already")
        }
    }

    fn asked(gate: &Gate) -> i64 {
        let now = gate.now();
        let known = json!({ "reads_only": false, "targets": [{ "id": "P1", "name": "#proofs" }] });
        let mut call: Kept = serde_json::from_value(json!({
            "id": 0, "subject": "akasha", "caller": { "kind": "akasha" }, "service": "board",
            "account": { "id": "b1", "name": "studio" }, "tool": "note.pin", "known": known,
            "said": Said::default(), "stage": Stage::Asking, "round": 1, "answered": [],
            "asked": now, "planned": now, "rewritten_by": [], "withheld": false, "mark": "m",
            "digest": "d", "created": now, "updated": now, "unattended": false,
            "put_off": false, "looked": false,
        }))
        .unwrap();
        let content = Content {
            arguments: json!({}),
            payload: json!({}),
            shows: String::new(),
            before: None,
            result: None,
            notes: Vec::new(),
        };
        let kept = gate.0.store.write(|session| {
            session.add_call(&mut call, &content)?;
            Ok(call.id)
        });
        kept.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn whoever_joins_while_another_leaves_keeps_the_call() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Box::new(Pocket(MasterKey::generate()));
        let gate = Gate::start(Settings::new(dir.path().into(), keys, Vec::new()));
        let gate = gate.await.unwrap();
        let id = asked(&gate);
        let [mut first, mut second] = [(); 2].map(|()| Leaving::new(&gate, Leaving::takes_back));
        let joined = gate.0.store.write(|_| Ok(first.join(id)));
        assert_eq!(joined.unwrap(), id);
        let leaving = gate
            .0
            .store
            .write(|_| {
                let leaving = std::thread::spawn(move || drop(first));
                // Time enough to get as far as it can without the store.
                std::thread::sleep(Duration::from_millis(400));
                second.join(id);
                Ok(leaving)
            })
            .unwrap();
        leaving.join().unwrap();
        let stage = |gate: &Gate| gate.0.store.read(|session| Ok(session.call(id)?.stage));
        assert_eq!(stage(&gate).unwrap(), Stage::Asking);
        drop(second);
        assert_eq!(stage(&gate).unwrap(), Stage::Withdrawn);
        gate.stop().await;
    }
}
