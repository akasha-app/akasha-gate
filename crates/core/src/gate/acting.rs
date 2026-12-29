//! Requests to act: deciding on them, and acting once.

use super::accounts::Live;
use super::limits::{Matched, hash};
use super::waiting::is_told;
use super::{Gate, is_settled, place_of, random, request_words, run_words};
use crate::entrance::Entrance;
use crate::operation::Asked;
use crate::request::{Class, Content, Decision, Request, State};
use crate::rules::Verdict;
use crate::store::{By, Queued, Run, Session, Words};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Caller, Sent, Target};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::sync::PoisonError;
use std::time::Duration;

const LONGEST_REASON: usize = 500;
/// Far more than work needs, and little enough that a run in a loop neither
/// buries the person nor fills the disk.
const ACTIONS_AN_HOUR: usize = 60;
const READS_AN_HOUR: usize = 600;
/// How long a run waits at most for what needs no verdict to be sent.
const SENDING: Duration = Duration::from_secs(60);

impl Gate {
    /// Moves a request to another state and leaves its trace.
    pub(super) fn change(
        &self,
        session: &Session,
        request: &mut Request,
        state: State,
        why: Option<&str>,
        now: Timestamp,
    ) -> Result<()> {
        if is_undecided(request.state) || is_undecided(state) {
            self.0.pending.send_modify(|count| *count += 1);
        }
        request.state = state;
        request.why = why.map(Into::into);
        request.updated = now;
        // What the person decides on takes longer than any run waits.
        request.unattended |= state == State::Waiting;
        let was_unknown = request.looked;
        session.save_request(request)?;
        let mut entry = json!({ "state": state.name() });
        if let Some(why) = why {
            entry["why"] = why.into();
        }
        if let Some(outcome) = &request.outcome {
            entry["reference"] = json!(outcome);
        }
        session.record(now, "state", Some(request.id), &entry)?;
        if state == State::Done {
            self.end_showing(&request.subject);
        }
        self.0.moved.send_replace(());
        // A message Gate sent may have come back before this was known.
        self.0.arrived.send_replace(());
        // What a run withdrew itself is no news.
        let news = match state {
            State::Unknown => request.looked,
            State::Withdrawn => false,
            state => is_settled(state) && (request.unattended || was_unknown),
        };
        if news {
            self.queue_outcome(session, request, now)?;
        }
        // What Gate said about it in the conversation may have to change.
        self.0.posts.notify_one();
        Ok(())
    }

    /// Notes for requests nobody has an answer to yet that nobody waits for it.
    pub(super) fn leave_unattended(
        &self,
        session: &Session,
        of: impl Fn(&Request) -> bool,
    ) -> Result<()> {
        for mut request in session.open_requests()? {
            if is_under_way(request.state) && !request.unattended && of(&request) {
                request.unattended = true;
                session.save_request(&request)?;
            }
        }
        Ok(())
    }

    fn queue_outcome(&self, session: &Session, request: &Request, now: Timestamp) -> Result<()> {
        let mut body = json!({
            "kind": "outcome",
            "at": now,
            "request": request.id,
            "subject": request.subject,
            "account": request.account,
            "action": request.action,
            "target": request.target,
            "state": request.state,
            "why": request.why,
            "decided": request.decided,
            "reference": request.outcome,
            "changed": false,
            "goes_on": request.goes_on,
            "told": is_told(session, request.id)?,
        });
        if let Some(content) = session.content(request.id)?
            && let Some(before) = content.before
        {
            body["changed"] = true.into();
            body["text_before"] = before.into();
            body["text_sent"] = content.shows.into();
        }
        let arrival = Queued {
            id: format!("request:{}:{}", request.id, request.state.name()),
            at: now,
            account: None,
            target: None,
            body,
        };
        session.queue(&arrival, false)?;
        self.0.arrived.send_replace(());
        Ok(())
    }

    /// What a run may see of the direct conversation.
    fn caller(&self, run: Option<&Run>, account: &str) -> Result<Caller> {
        let Some(run) = run else {
            return Ok(Caller::Akasha);
        };
        let home = place_of(&run.subject).filter(|place| place.account == account);
        let mut threads: Vec<String> = home
            .iter()
            .filter(|place| self.is_with_person(place))
            .map(|place| place.thread.clone())
            .collect();
        let (requests, _) = self
            .0
            .store
            .read(|session| session.list_requests(Some(&run.subject), None, 500))?;
        for request in requests {
            let posted_at = request
                .outcome
                .filter(|_| request.account == account)
                .and_then(|outcome| Some(outcome.id.rsplit_once('/')?.1.to_owned()));
            threads.extend(posted_at);
        }
        Ok(Caller::Run { home, threads })
    }

    /// Counts what is done for one piece of work, however many runs it has.
    fn spend(&self, run: &Run, what: &'static str, most: usize) -> Result<()> {
        let now = self.now();
        let hour_ago = now - SignedDuration::from_hours(1);
        let mut spent = self.0.spent.lock().unwrap_or_else(PoisonError::into_inner);
        spent.retain(|_, times| {
            times.retain(|at| *at > hour_ago);
            !times.is_empty()
        });
        let times = spent.entry((run.subject.clone(), what)).or_default();
        if times.len() >= most {
            return Err(GateError::TooOften);
        }
        times.push(now);
        Ok(())
    }

    pub(super) async fn read(
        &self,
        entrance: &Entrance,
        run: Option<&Run>,
        asked: &Asked,
    ) -> Result<Value> {
        let account = asked.need("account")?;
        let action = asked.need("action")?;
        let live = self.live(account)?;
        match live
            .service
            .actions()
            .iter()
            .find(|(name, _)| *name == action)
        {
            Some((_, true)) => {}
            Some((_, false)) => {
                return Err(GateError::malformed(
                    "this action does not only read; use act",
                ));
            }
            None => return Err(GateError::UnknownAction),
        }
        if let Some(run) = run {
            self.spend(run, "read", READS_AN_HOUR)?;
        }
        let input = asked.object("input");
        let caller = self.caller(run, account)?;
        let plan = live.service.plan(action, &input, &caller).await?;
        // After what takes long, so that a rule written meanwhile holds.
        let rules = self.rules().await?;
        if Class::of(plan.facts) != Class::Read {
            return Err(GateError::NotAllowed);
        }
        let now = self.now();
        let mut entry = json!({
            "entrance": entrance.name(), "account": account, "action": action,
            "target": plan.target, "input": plan.payload,
        });
        if let Some(run) = run {
            entry["subject"] = run.subject.as_str().into();
        }
        let matched = Matched {
            connection: &live.connection,
            account,
            action,
            target: &plan.target,
        };
        // Reading cannot wait for an answer, so `ask` keeps it back as well.
        let forbidden = self.0.store.write(|session| {
            let rule = self
                .judge(session, &rules, &matched, now)?
                .filter(|rule| rule.decision != Verdict::Allow);
            if let Some(rule) = &rule {
                entry["rule"] = rule.describe().into();
            }
            let event = if rule.is_some() {
                "read_refused"
            } else {
                "read"
            };
            session.record(now, event, None, &entry)?;
            Ok(rule.is_some())
        })?;
        if forbidden {
            return Err(GateError::Forbidden);
        }
        let may = |target: &Target| {
            let matched = Matched { target, ..matched };
            let rule = self
                .0
                .store
                .read(|session| self.judge(session, &rules, &matched, self.now()))?;
            Ok(rule.is_none_or(|rule| rule.decision == Verdict::Allow))
        };
        let answer = live.service.read(&plan, &may).await?;
        let size = answer.to_string().len();
        self.0.store.write(|session| {
            session.record(
                self.now(),
                "read_done",
                None,
                &json!({ "entrance": entrance.name(), "account": account, "action": action,
                         "target": plan.target, "bytes": size }),
            )
        })?;
        Ok(json!({ "account": account, "action": action, "result": answer }))
    }

    pub(super) async fn act(&self, run: &Run, asked: &Asked) -> Result<Value> {
        let patient_until = tokio::time::Instant::now() + self.0.patience;
        let account = asked.need("account")?;
        let action = asked.need("action")?;
        let key = asked.need("key")?;
        if key.len() > 200 {
            return Err(GateError::malformed("key must be at most 200 bytes"));
        }
        let reason = asked.text("reason");
        if reason.is_some_and(|reason| reason.chars().count() > LONGEST_REASON) {
            return Err(GateError::malformed(
                "reason must be at most 500 characters",
            ));
        }
        let input = asked.object("input");
        let until = asked.text("until");
        let goes_on = asked.flag("goes_on");
        // Without it a request is named as before it could be given, so that
        // a key used then still names the same request.
        let as_asked = match goes_on {
            true => hash(&json!([account, action, input, until, true]).to_string()),
            false => hash(&json!([account, action, input, until]).to_string()),
        };
        if let Some(answer) = self
            .0
            .store
            .read(|session| repeated(session, run, key, &as_asked))?
        {
            return self.attend(answer.id, true, patient_until).await;
        }

        let live = self.live(account)?;
        match live
            .service
            .actions()
            .iter()
            .find(|(name, _)| *name == action)
        {
            Some((_, false)) => {}
            Some((_, true)) => {
                return Err(GateError::malformed("this action only reads; use read"));
            }
            None => return Err(GateError::UnknownAction),
        }
        self.spend(run, "act", ACTIONS_AN_HOUR)?;
        let now = self.now();
        let longest = SignedDuration::from_hours(i64::from(self.0.preferences.question_hours));
        let expires = match until {
            Some(until) => parse_until(until, now)?.min(now + longest),
            None => now + longest,
        };
        let caller = self.caller(Some(run), account)?;
        let plan = live.service.plan(action, &input, &caller).await?;
        // After what takes long, so that a rule written meanwhile holds.
        let rules = self.rules().await?;
        let now = self.now();
        if now >= expires {
            return Err(GateError::malformed("until has passed already"));
        }
        let class = Class::of(plan.facts);
        let mut request = Request {
            id: 0,
            subject: run.subject.clone(),
            entrance: Entrance::Run(run.id.clone()).name(),
            account: account.into(),
            connection: live.connection.clone(),
            action: action.into(),
            acts_as: Some(live.service.acts_as()),
            summary: plan.summary,
            digest: hash(
                &json!([live.connection, action, plan.target.id, plan.payload]).to_string(),
            ),
            target: plan.target,
            thread: plan.thread,
            reach: plan.reach,
            class,
            notifies: plan.notifies,
            reason: reason.map(Into::into),
            editable: plan.editable,
            judged: None,
            state: State::Judging,
            why: None,
            decided: None,
            decided_at: None,
            outcome: None,
            mark: random(),
            created: now,
            updated: now,
            expires,
            sent_at: None,
            round: 1,
            unattended: false,
            looked: false,
            lifted: false,
            earlier: None,
            goes_on,
        };
        let content = Content {
            shows: plan.shows,
            before: None,
            payload: plan.payload,
        };
        let (request, repeat) = self.0.store.write(|session| {
            if session.run(&run.id)?.closed.is_some() {
                return Err(GateError::RunEnded);
            }
            // Another caller may have sent the same in the meantime.
            if let Some(request) = repeated(session, run, key, &as_asked)? {
                return Ok((request, true));
            }
            self.forget_forbidden(session, &rules, now)?;
            let mut before = session.same_request(&run.subject, &request.digest)?;
            // Whoever asks for it again may go on with it; nobody takes that
            // back by asking without.
            if let Some(before) = &mut before
                && goes_on
                && !before.goes_on
                && matches!(
                    before.state,
                    State::Judging
                        | State::Waiting
                        | State::Approved
                        | State::Sending
                        | State::Unknown
                )
            {
                before.goes_on = true;
                session.save_request(before)?;
            }
            if let Some(before) = &before
                && matches!(
                    before.state,
                    State::Judging | State::Waiting | State::Approved
                )
            {
                session.set_key(&run.subject, key, &as_asked, before.id)?;
                return Ok((before.clone(), true));
            }
            let mut earlier = None;
            if let Some(before) = before
                && matches!(before.state, State::Sending | State::Unknown)
            {
                // It may have arrived. Under a new key it is still the same,
                // so nobody but the person can have it sent again.
                if before.state == State::Sending || !class.asks() {
                    session.set_key(&run.subject, key, &as_asked, before.id)?;
                    return Ok((before, true));
                }
                earlier = Some(before.id);
            }
            let refused = session
                .refusal(&run.subject, &request.digest)?
                .map(|one| one.id);
            let matched = Matched {
                connection: &request.connection,
                account,
                action,
                target: &request.target,
            };
            let rule = self.judge(session, &rules, &matched, now)?;
            let (state, why, decided) = match (rule, refused) {
                (Some(rule), _) if rule.decision == Verdict::Never => (
                    State::Refused,
                    Some("rule"),
                    Some(Decision::Rule {
                        rule: rule.describe(),
                    }),
                ),
                (_, Some(id)) => (
                    State::Refused,
                    Some("refused_before"),
                    Some(Decision::EarlierAnswer { request: id }),
                ),
                (Some(rule), None) if rule.decision == Verdict::Allow && earlier.is_none() => (
                    State::Sending,
                    None,
                    Some(Decision::Rule {
                        rule: rule.describe(),
                    }),
                ),
                (None, None) if !class.asks() => (State::Sending, None, Some(Decision::Class)),
                (Some(rule), None) if rule.decision == Verdict::Ask => {
                    (State::Waiting, Some("rule"), None)
                }
                // Only the person can say whether it is there already.
                _ if earlier.is_some() => (State::Waiting, Some("earlier"), None),
                _ => (State::Judging, None, None),
            };
            if is_undecided(state) {
                let most = usize::from(self.0.preferences.questions);
                // One piece of work leaves room for the requests of others.
                if session.undecided(None)? >= most
                    || session.undecided(Some(&run.subject))? >= most.div_ceil(2)
                {
                    return Err(GateError::TooManyWaiting);
                }
                request.earlier = earlier;
            }
            if state == State::Sending {
                request.sent_at = Some(now);
            }
            request.decided_at = decided.as_ref().map(|_| now);
            request.decided = decided;
            session.add_request(&mut request, Some(&content))?;
            session.set_key(&run.subject, key, &as_asked, request.id)?;
            session.copy_said(&run_words(&run.id), &request_words(request.id), now)?;
            session.record(
                now,
                "requested",
                Some(request.id),
                &json!({
                    "entrance": request.entrance, "subject": request.subject,
                    "account": account, "action": action, "as": request.acts_as,
                    "target": request.target, "reach": request.reach.as_ref().map(reach_in_short),
                    "class": class, "decided": request.decided,
                }),
            )?;
            self.change(session, &mut request, state, why, now)?;
            Ok((request, false))
        })?;
        if !repeat && request.state == State::Sending {
            let id = request.id;
            let gate = self.clone();
            // Apart from the caller, who may go away while it is under way.
            let sending = tokio::spawn(async move { gate.perform(id).await });
            let _ = tokio::time::timeout(SENDING, sending).await;
        }
        self.attend(request.id, repeat, patient_until).await
    }

    /// Waits a while for what becomes of a request, and tells it. Whoever
    /// stops waiting before the end is told by an arrival.
    async fn attend(&self, id: i64, repeat: bool, until: tokio::time::Instant) -> Result<Value> {
        let mut moved = self.0.moved.subscribe();
        loop {
            moved.mark_unchanged();
            let request = self.0.store.read(|session| session.request(id))?;
            if !is_under_way(request.state) {
                return Ok(answer(&request, repeat));
            }
            if tokio::time::Instant::now() >= until {
                break;
            }
            let _ = tokio::time::timeout_at(until, moved.changed()).await;
        }
        let request = self.0.store.write(|session| {
            let mut request = session.request(id)?;
            if is_under_way(request.state) {
                request.unattended = true;
                session.save_request(&request)?;
            }
            Ok(request)
        })?;
        Ok(answer(&request, repeat))
    }

    /// Sends what was recorded as `sending`, and records how it went.
    async fn perform(&self, id: i64) -> Result<()> {
        let (request, content) = self
            .0
            .store
            .read(|session| Ok((session.request(id)?, session.content(id)?)))?;
        let sent = match (self.live(&request.account), content) {
            (Ok(live), Some(content)) if live.connection == request.connection => {
                live.service
                    .perform(&request.target, &content.payload, &request.mark)
                    .await
            }
            _ => Sent::Failed("account_removed".into()),
        };
        let now = self.now();
        self.0.store.write(|session| {
            let mut request = session.request(id)?;
            if request.state != State::Sending {
                return Ok(());
            }
            match sent {
                Sent::Done(reference) => {
                    request.outcome = Some(reference);
                    self.change(session, &mut request, State::Done, None, now)
                }
                Sent::Failed(why) => {
                    self.change(session, &mut request, State::Failed, Some(&why), now)
                }
                Sent::Unknown => self.change(
                    session,
                    &mut request,
                    State::Unknown,
                    Some("connection_broke"),
                    now,
                ),
            }
        })?;
        self.0.acts.notify_one();
        self.0.posts.notify_one();
        Ok(())
    }

    /// What was being sent when Gate stopped may have arrived or not.
    pub(super) fn settle_interrupted(&self) -> Result<()> {
        let now = self.now();
        self.0.store.write(|session| {
            for mut request in session.open_requests()? {
                if request.state == State::Sending {
                    self.change(
                        session,
                        &mut request,
                        State::Unknown,
                        Some("gate_stopped"),
                        now,
                    )?;
                }
            }
            self.leave_unattended(session, |_| true)
        })
    }

    /// Carries out what was approved, and looks for what is unknown.
    pub(super) async fn act_forever(self) {
        loop {
            let pending = self
                .0
                .store
                .read(|session| session.open_requests())
                .unwrap_or_default();
            for request in pending {
                // What fails here keeps its state, and the next turn tries again.
                let _ = match request.state {
                    State::Approved => self.check_again(request).await,
                    State::Unknown if !request.looked => self.look_for(request).await,
                    _ => Ok(()),
                };
            }
            let _ = tokio::time::timeout(self.0.pace, self.0.acts.notified()).await;
        }
    }

    /// The service a request was made for, or nothing when its account was
    /// removed. One that waits for its keys is out of reach for now. One that
    /// rests fails as `UnknownAction`, since waiting would be of no use.
    fn live_for(&self, request: &Request) -> Result<Option<Live>> {
        let same = |connection: &str| connection == request.connection;
        if let Some(live) = self
            .live(&request.account)
            .ok()
            .filter(|live| same(&live.connection))
        {
            return Ok(Some(live));
        }
        let accounts = self.0.store.read(|session| session.accounts())?;
        match accounts.iter().find(|one| same(&one.connection)) {
            Some(account) if self.connector(&account.kind).is_err() => {
                Err(GateError::UnknownAction)
            }
            Some(_) => Err(GateError::ServiceUnreachable),
            None => Ok(None),
        }
    }

    /// Between the decision and the act the world can move.
    async fn check_again(&self, request: Request) -> Result<()> {
        let live = match self.live_for(&request) {
            Ok(Some(live)) => live,
            Ok(None) => return self.give_up(request.id, "account_removed"),
            Err(GateError::UnknownAction) => {
                return self.give_up(request.id, "service_unsupported");
            }
            Err(error) => return Err(error),
        };
        let reach = match live.service.reach(&request.target).await {
            Ok(reach) => reach,
            Err(GateError::ServiceUnreachable) => return Err(GateError::ServiceUnreachable),
            Err(GateError::ServiceRefused(why)) => return self.give_up(request.id, &why),
            Err(_) => return self.give_up(request.id, "target_gone"),
        };
        let rules = self.rules().await?;
        let now = self.now();
        let goes = self.0.store.write(|session| {
            let mut request = session.request(request.id)?;
            if request.state != State::Approved {
                return Ok(false);
            }
            if now >= request.expires {
                self.change(session, &mut request, State::Expired, None, now)?;
                return Ok(false);
            }
            let matched = Matched {
                connection: &request.connection,
                account: &request.account,
                action: &request.action,
                target: &request.target,
            };
            let rule = self.judge(session, &rules, &matched, now)?;
            match rule {
                Some(rule) if rule.decision == Verdict::Never => {
                    request.decided = Some(Decision::Rule {
                        rule: rule.describe(),
                    });
                    request.decided_at = Some(now);
                    self.change(session, &mut request, State::Refused, Some("rule"), now)?;
                    return Ok(false);
                }
                // The rule wants the person, and only the model has agreed.
                Some(rule)
                    if rule.decision == Verdict::Ask
                        && !matches!(request.decided, Some(Decision::Person { .. })) =>
                {
                    self.ask_person(session, &mut request, "rule", now)?;
                    return Ok(false);
                }
                _ => {}
            }
            let grew = match (&request.reach, &reach) {
                (Some(before), Some(after)) => after.grew_since(before),
                (Some(_), None) => true,
                (None, _) => false,
            };
            if grew {
                request.reach = reach;
                request.round += 1;
                self.ask_person(session, &mut request, "reach_grew", now)?;
                return Ok(false);
            }
            request.sent_at = Some(now);
            self.change(session, &mut request, State::Sending, None, now)?;
            Ok(true)
        })?;
        match goes {
            true => self.perform(request.id).await,
            false => Ok(()),
        }
    }

    /// Takes a decision back and puts the request before the person.
    fn ask_person(
        &self,
        session: &Session,
        request: &mut Request,
        why: &str,
        now: Timestamp,
    ) -> Result<()> {
        request.decided = None;
        request.decided_at = None;
        self.change(session, request, State::Waiting, Some(why), now)
    }

    fn give_up(&self, id: i64, why: &str) -> Result<()> {
        let now = self.now();
        self.0.store.write(|session| {
            let mut request = session.request(id)?;
            match request.state {
                State::Approved => {
                    self.change(session, &mut request, State::Failed, Some(why), now)
                }
                _ => Ok(()),
            }
        })
    }

    /// Asks the service whether an action of unknown outcome arrived. Gate
    /// never repeats it: what reaches somebody twice cannot be taken back.
    async fn look_for(&self, request: Request) -> Result<()> {
        let (content, taken) = self
            .0
            .store
            .read(|session| Ok((session.content(request.id)?, session.taken(request.id)?)))?;
        let live = match self.live_for(&request) {
            // Nobody will be able to look there.
            Err(GateError::UnknownAction) => None,
            live => live?,
        };
        let found = match (live, content) {
            (Some(live), Some(content)) => {
                let begun = request.sent_at.unwrap_or(request.created);
                let finding = live.service.find(
                    &request.target,
                    &content.payload,
                    &request.mark,
                    &taken,
                    begun,
                );
                match finding.await {
                    Err(GateError::ServiceUnreachable) => {
                        return Err(GateError::ServiceUnreachable);
                    }
                    found => found.unwrap_or_default(),
                }
            }
            _ => None,
        };
        let thread = place_of(&request.subject)
            .filter(|place| self.is_with_person(place))
            .map(|place| place.thread);
        let now = self.now();
        self.0.store.write(|session| {
            let mut request = session.request(request.id)?;
            if request.state != State::Unknown || request.looked {
                return Ok(());
            }
            request.looked = true;
            if let Some(reference) = found {
                request.outcome = Some(reference);
                return self.change(session, &mut request, State::Done, Some("found"), now);
            }
            // Where Gate said in the conversation that it waited, that message
            // says it now.
            if !is_told(session, request.id)? {
                let text = format!(
                    "I could not find out whether request {} was carried out ({} to {}). \
                     Please look there. I will not repeat it.",
                    request.id, request.summary, request.target.name
                );
                session.notify(None, &text, thread.as_deref(), &random())?;
            }
            self.change(
                session,
                &mut request,
                State::Unknown,
                Some("not_found"),
                now,
            )
        })?;
        self.0.posts.notify_one();
        Ok(())
    }

    pub(super) fn withdraw(&self, run: &Run, asked: &Asked) -> Result<Value> {
        let (id, _) = asked.request()?;
        let now = self.now();
        let (request, repeat) = self.0.store.write(|session| {
            let mut request = session.request(id)?;
            if request.subject != run.subject {
                return Err(GateError::UnknownRequest);
            }
            match request.state {
                State::Withdrawn => Ok((request, true)),
                State::Judging | State::Waiting | State::Approved => {
                    self.change(session, &mut request, State::Withdrawn, None, now)?;
                    Ok((request, false))
                }
                _ => Err(GateError::NotWaiting),
            }
        })?;
        Ok(answer(&request, repeat))
    }

    pub(super) fn list_requests(&self, run: Option<&Run>, asked: &Asked) -> Result<Value> {
        let state = match asked.text("state") {
            Some(name) => Some(
                State::parse(name)
                    .ok_or_else(|| GateError::malformed("state is not one a request can have"))?,
            ),
            None => None,
        };
        let limit = usize::try_from(asked.number("limit").unwrap_or(50)).unwrap_or(usize::MAX);
        let (requests, more) = self.0.store.read(|session| {
            session.list_requests(run.map(|run| run.subject.as_str()), state, limit)
        })?;
        let describe = match run {
            Some(_) => describe,
            None => describe_whole,
        };
        Ok(json!({
            "requests": requests.iter().map(describe).collect::<Vec<_>>(), "more": more,
        }))
    }

    pub(super) async fn show_request(&self, run: Option<&Run>, asked: &Asked) -> Result<Value> {
        let (id, _) = asked.request()?;
        let rules = self.usable_rules().await?;
        let now = self.now();
        self.0.store.write(|session| {
            if let Some(rules) = &rules {
                self.forget_forbidden(session, rules, now)?;
            }
            let request = session.request(id)?;
            // Another run's request is as good as none.
            if run.is_some_and(|run| run.subject != request.subject) {
                return Err(GateError::UnknownRequest);
            }
            let content = session.content(id)?.map(|content| content.shows);
            let (entries, _) = session.entries(Some(id), None, 500)?;
            if run.is_some() {
                return Ok(json!({
                    "request": describe(&request), "content": content, "record": entries,
                }));
            }
            let mut shown = json!({
                "request": describe_whole(&request), "content": content, "record": entries,
            });
            with_said(&mut shown, said_for(session, &request, rules.is_some())?);
            Ok(shown)
        })
    }
}

/// Whether nobody has decided on it yet.
pub(super) fn is_undecided(state: State) -> bool {
    matches!(state, State::Judging | State::Waiting)
}

/// Whether it can end without the person.
pub(super) fn is_under_way(state: State) -> bool {
    matches!(state, State::Judging | State::Approved | State::Sending)
}

fn answer(request: &Request, repeat: bool) -> Value {
    json!({ "request": describe(request), "repeat": repeat })
}

/// What was said that a request rests on or answers, for whoever judges it:
/// the person's `words`, what `others` said, to be shown as quoted material,
/// and the `asker` whose message an answer replies to. Without `all`, only
/// what no rule can keep from Akasha.
pub(super) fn said_for(session: &Session, request: &Request, all: bool) -> Result<Value> {
    let subject = request_words(request.id);
    let shown = |one: &Words| all || one.target.is_none();
    let mut words = session.words(&subject)?;
    words.retain(shown);
    let mut others = session.others(&subject)?;
    others.retain(shown);
    // Everything a run for a conversation was given was said in it.
    let here = place_of(&request.subject).is_some_and(|place| {
        place.account == request.account
            && place.channel == request.target.id
            && request.thread.as_ref() == Some(&place.thread)
    });
    // Who typed last there is whom an answer replies to, as far as Gate knows.
    let asker = here.then(|| {
        let latest = words
            .iter()
            .chain(&others)
            .filter(|one| one.by != By::Secretary)
            .max_by_key(|one| one.at);
        json!({
            "by": latest.map(|one| one.by.name()),
            "user": latest.and_then(|one| one.user.as_deref()),
            "user_name": latest.and_then(|one| one.name.as_deref()),
        })
    });
    let words: Vec<Value> = words
        .iter()
        .map(|one| json!({ "at": one.at, "text": one.text, "named": one.named, "here": here }))
        .collect();
    let others: Vec<Value> = others
        .iter()
        .map(|one| {
            json!({ "at": one.at, "text": one.text, "by": one.by.name(), "user": one.user,
                    "user_name": one.name, "here": here })
        })
        .collect();
    Ok(json!({ "words": words, "others": others, "asker": asker }))
}

/// Puts what was said beside a request as whoever judges it sees it.
pub(super) fn with_said(shown: &mut Value, said: Value) {
    if let (Some(shown), Value::Object(said)) = (shown.as_object_mut(), said) {
        shown.extend(said);
    }
}

/// The request the key was used for, if it was.
fn repeated(session: &Session, run: &Run, key: &str, digest: &str) -> Result<Option<Request>> {
    match session.key(&run.subject, key)? {
        Some((used, id)) if used == digest => session.request(id).map(Some),
        Some(_) => Err(GateError::KeyReused),
        None => Ok(None),
    }
}

fn parse_until(text: &str, now: Timestamp) -> Result<Timestamp> {
    let wrong = || {
        GateError::malformed(
            "until must be a time with its offset, such as 2026-12-21T09:00+09:00, or +2h",
        )
    };
    let until = match text.strip_prefix('+') {
        Some(span) => {
            let unit = span.chars().next_back().ok_or_else(wrong)?;
            let number: i64 = span[..span.len() - unit.len_utf8()]
                .parse()
                .map_err(|_| wrong())?;
            let minutes = match unit {
                'm' => 1,
                'h' => 60,
                'd' => 24 * 60,
                _ => return Err(wrong()),
            };
            let span = number
                .checked_mul(minutes)
                .filter(|minutes| (0..=60 * 24 * 366).contains(minutes))
                .ok_or_else(wrong)?;
            now + SignedDuration::from_mins(span)
        }
        None => text.parse().map_err(|_| wrong())?,
    };
    match until > now {
        true => Ok(until),
        false => Err(GateError::malformed("until has passed already")),
    }
}

fn reach_in_short(reach: &akasha_gate_connector::service::Reach) -> Value {
    json!({ "kind": reach.kind, "public": reach.public, "people": reach.people, "outside": reach.outside,
            "apps": reach.apps })
}

/// A request as those see it who decide on it. A run is not shown what the
/// model said: it could learn from it how to word the next try.
pub(super) fn describe_whole(request: &Request) -> Value {
    let mut whole = describe(request);
    whole["judged"] = json!(request.judged);
    whole["editable"] = request.editable.into();
    whole["decided"] = json!(request.decided);
    whole
}

/// A request as a run sees it, without its content.
pub(super) fn describe(request: &Request) -> Value {
    let mut decided = json!(request.decided);
    if let (Some(Decision::Model { .. }), Some(fields)) =
        (&request.decided, decided.as_object_mut())
    {
        fields.remove("why");
    }
    json!({
        "id": request.id,
        "ref": format!("{}@{}", request.id, request.round),
        "state": request.state,
        "why": request.why,
        "subject": request.subject,
        "account": request.account,
        "action": request.action,
        "as": request.acts_as,
        "summary": request.summary,
        "target": request.target,
        "reach": request.reach.as_ref().map(reach_in_short),
        "class": request.class,
        "notifies": request.notifies,
        "reason": request.reason,
        "earlier": request.earlier,
        "decided": decided,
        "decided_at": request.decided_at,
        "reference": request.outcome,
        "created": request.created,
        "updated": request.updated,
        "expires": request.expires,
    })
}
