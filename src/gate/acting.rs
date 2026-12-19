//! Requests to act: deciding on them, and acting once.

use super::limits::{Matched, hash};
use super::{Gate, is_settled, place_of, random};
use crate::entrance::Entrance;
use crate::error::{GateError, Result};
use crate::operation::Asked;
use crate::request::{Class, Content, Decision, Request, State};
use crate::rules::Verdict;
use crate::service::{Caller, Sent};
use crate::store::{Queue, Queued, Run, Session};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::sync::PoisonError;

const LONGEST_REASON: usize = 500;
/// Far more than work needs, and little enough that a run in a loop neither
/// buries the person nor fills the disk.
const ACTIONS_AN_HOUR: usize = 60;
const READS_AN_HOUR: usize = 600;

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
        request.state = state;
        request.why = why.map(Into::into);
        request.updated = now;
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
        // A run that waited has long ended, so Senses reports how it went.
        // What a run withdrew itself is no news.
        let news = match state {
            State::Unknown => request.looked,
            State::Withdrawn => false,
            state => is_settled(state) && (request.asked || was_unknown),
        };
        if news {
            self.queue_outcome(session, request, now)?;
        }
        Ok(())
    }

    fn queue_outcome(&self, session: &Session, request: &Request, now: Timestamp) -> Result<()> {
        let arrival = Queued {
            id: format!("request:{}:{}", request.id, request.state.name()),
            at: now,
            account: None,
            target: None,
            body: json!({
                "kind": "outcome",
                "request": request.id,
                "subject": request.subject,
                "account": request.account,
                "action": request.action,
                "target": request.target,
                "state": request.state,
                "why": request.why,
                "decided": request.decided,
                "reference": request.outcome,
            }),
        };
        session.queue(Queue::Senses, &arrival, false)?;
        self.0.arrived.send_replace(());
        Ok(())
    }

    /// What a run may see of the direct conversation.
    fn caller(&self, run: Option<&Run>, account: &str) -> Result<Caller> {
        let Some(run) = run else {
            return Ok(Caller::Senses);
        };
        let home = place_of(&run.subject).filter(|place| place.account == account);
        let mut threads: Vec<String> = home.iter().map(|place| place.thread.clone()).collect();
        let (requests, _) = self
            .0
            .store
            .read(|session| session.list_requests(Some(&run.subject), None, 500))?;
        for request in requests {
            let asked_at = request
                .question
                .filter(|posted| posted.account == account && posted.thread.is_none())
                .and_then(|posted| posted.at);
            let posted_at = request
                .outcome
                .filter(|_| request.account == account)
                .and_then(|outcome| Some(outcome.id.rsplit_once('/')?.1.to_owned()));
            threads.extend(asked_at.into_iter().chain(posted_at));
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
            target: &plan.target.id,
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
        let answer = live.service.read(&plan).await?;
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
        let as_asked = hash(&json!([account, action, input, until]).to_string());
        if let Some(answer) = self
            .0
            .store
            .read(|session| repeated(session, run, key, &as_asked))?
        {
            return self.answer(answer, true);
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
            summary: plan.summary,
            digest: hash(
                &json!([live.connection, action, plan.target.id, plan.payload]).to_string(),
            ),
            target: plan.target,
            reach: plan.reach,
            class,
            notifies: plan.notifies,
            reason: reason.map(Into::into),
            state: State::Waiting,
            why: None,
            decided: None,
            decided_at: None,
            outcome: None,
            mark: random(),
            created: now,
            updated: now,
            expires,
            sent_at: None,
            round: 0,
            asked: false,
            question: None,
            shown: None,
            looked: false,
            lifted: false,
            earlier: None,
        };
        let content = Content {
            shows: plan.shows,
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
            let before = session.same_request(&run.subject, &request.digest)?;
            if let Some(before) = &before
                && matches!(before.state, State::Waiting | State::Approved)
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
                target: &request.target.id,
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
                _ => (State::Waiting, None, None),
            };
            if state == State::Waiting {
                let most = usize::from(self.0.preferences.questions);
                // One piece of work leaves room for the questions of others.
                if session.waiting(None)? >= most
                    || session.waiting(Some(&run.subject))? >= most.div_ceil(2)
                {
                    return Err(GateError::TooManyWaiting);
                }
                request.earlier = earlier;
                request.round = 1;
                request.asked = true;
            }
            if state == State::Sending {
                request.sent_at = Some(now);
            }
            request.decided_at = decided.as_ref().map(|_| now);
            request.decided = decided;
            session.add_request(&mut request, Some(&content))?;
            session.set_key(&run.subject, key, &as_asked, request.id)?;
            session.record(
                now,
                "requested",
                Some(request.id),
                &json!({
                    "entrance": request.entrance, "subject": request.subject,
                    "account": account, "action": action, "target": request.target,
                    "reach": request.reach.as_ref().map(reach_in_short),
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
            let _ = sending.await;
            let request = self.0.store.read(|session| session.request(id))?;
            return self.answer(request, false);
        }
        self.0.posts.notify_one();
        self.answer(request, repeat)
    }

    fn answer(&self, request: Request, repeat: bool) -> Result<Value> {
        Ok(json!({ "request": describe(&request), "repeat": repeat }))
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
            Ok(())
        })
    }

    /// Carries out what the person approved, and looks for what is unknown.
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

    /// Between question and answer the world can move.
    async fn check_again(&self, request: Request) -> Result<()> {
        let live = self
            .live(&request.account)
            .ok()
            .filter(|live| live.connection == request.connection);
        let Some(live) = live else {
            return self.give_up(request.id, "account_removed");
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
                target: &request.target.id,
            };
            if let Some(rule) = self.judge(session, &rules, &matched, now)?
                && rule.decision == Verdict::Never
            {
                request.decided = Some(Decision::Rule {
                    rule: rule.describe(),
                });
                request.decided_at = Some(now);
                self.change(session, &mut request, State::Refused, Some("rule"), now)?;
                return Ok(false);
            }
            let grew = match (&request.reach, &reach) {
                (Some(before), Some(after)) => after.grew_since(before),
                (Some(_), None) => true,
                (None, _) => false,
            };
            if grew {
                request.reach = reach;
                request.decided = None;
                request.decided_at = None;
                request.round += 1;
                self.change(
                    session,
                    &mut request,
                    State::Waiting,
                    Some("reach_grew"),
                    now,
                )?;
                return Ok(false);
            }
            request.sent_at = Some(now);
            self.change(session, &mut request, State::Sending, None, now)?;
            Ok(true)
        })?;
        self.0.posts.notify_one();
        match goes {
            true => self.perform(request.id).await,
            false => Ok(()),
        }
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
        })?;
        self.0.posts.notify_one();
        Ok(())
    }

    /// Asks the service whether an action of unknown outcome arrived. Gate
    /// never repeats it: what reaches somebody twice cannot be taken back.
    async fn look_for(&self, request: Request) -> Result<()> {
        let (content, taken) = self
            .0
            .store
            .read(|session| Ok((session.content(request.id)?, session.taken(request.id)?)))?;
        let live = self
            .live(&request.account)
            .ok()
            .filter(|live| live.connection == request.connection);
        let found = match (live, content) {
            (Some(live), Some(content)) => {
                let finding =
                    live.service
                        .find(&request.target, &content.payload, &request.mark, &taken);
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
            let text = format!(
                "I could not find out whether request {} was carried out ({} to {}). \
                 Please look there. I will not repeat it.",
                request.id, request.summary, request.target.name
            );
            session.notify(None, &text, request.question_thread(), &random())?;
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
                State::Waiting | State::Approved => {
                    self.change(session, &mut request, State::Withdrawn, None, now)?;
                    Ok((request, false))
                }
                _ => Err(GateError::NotWaiting),
            }
        })?;
        self.0.posts.notify_one();
        self.answer(request, repeat)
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
        Ok(json!({
            "requests": requests.iter().map(describe).collect::<Vec<_>>(), "more": more,
        }))
    }

    pub(super) fn show_request(&self, run: Option<&Run>, asked: &Asked) -> Result<Value> {
        let (id, _) = asked.request()?;
        self.0.store.read(|session| {
            let request = session.request(id)?;
            // Another run's request is as good as none.
            if run.is_some_and(|run| run.subject != request.subject) {
                return Err(GateError::UnknownRequest);
            }
            let content = session.content(id)?.map(|content| content.shows);
            let (entries, _) = session.entries(Some(id), None, 500)?;
            Ok(json!({ "request": describe(&request), "content": content, "record": entries }))
        })
    }
}

impl Request {
    /// The thread of the direct conversation it belongs to.
    pub(super) fn question_thread(&self) -> Option<&str> {
        self.question.as_ref()?.thread.as_deref()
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

fn reach_in_short(reach: &crate::service::Reach) -> Value {
    json!({ "kind": reach.kind, "people": reach.people, "outside": reach.outside,
            "apps": reach.apps })
}

/// A request as callers see it, without its content.
pub(super) fn describe(request: &Request) -> Value {
    json!({
        "id": request.id,
        "ref": format!("{}@{}", request.id, request.round),
        "state": request.state,
        "why": request.why,
        "subject": request.subject,
        "account": request.account,
        "action": request.action,
        "summary": request.summary,
        "target": request.target,
        "reach": request.reach.as_ref().map(reach_in_short),
        "class": request.class,
        "notifies": request.notifies,
        "reason": request.reason,
        "earlier": request.earlier,
        "decided": request.decided,
        "decided_at": request.decided_at,
        "reference": request.outcome,
        "created": request.created,
        "updated": request.updated,
        "expires": request.expires,
    })
}
