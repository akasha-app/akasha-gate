//! What arrives: kept first, then offered until its reader has it.

use super::limits::Matched;
use super::{Gate, random, run_words};
use crate::operation::Asked;
use crate::request::State;
use crate::rules::{Pinned, Verdict};
use crate::store::{Account, By, Queued, Session, Words};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Arrival, Change, Ear, Target, What, Whose};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
use std::sync::{Mutex, PoisonError, Weak};
use std::time::Duration;

const DOUBT: &str = "I cannot tell whether you wrote this yourself or a program did it in your \
    name, so I do not treat it as your words. Nothing was started.";

/// The same for a message in a channel. Others read along there, so this is
/// said in the direct conversation.
const DOUBT_ELSEWHERE: &str = "A message in a channel names me and looks like yours. I cannot tell \
    whether a program wrote it in your name, so I do not treat it as your words.";

const MISSED: &str = "I was away and could not read what you wrote to me in that time. \
    If I do not answer something, please write it again.";

/// The ear one connection of an account speaks to.
pub(super) struct Hearing {
    gate: Weak<super::Centre>,
    account: String,
    connection: String,
    /// When the service was last heard from, while the connection stands.
    heard: Mutex<Option<Timestamp>>,
}

impl Hearing {
    pub fn new(gate: &Gate, account: &Account) -> Self {
        Self {
            gate: std::sync::Arc::downgrade(&gate.0),
            account: account.name.clone(),
            connection: account.connection.clone(),
            heard: Mutex::default(),
        }
    }

    pub fn is_on(&self) -> bool {
        self.last_heard().is_some()
    }

    fn last_heard(&self) -> Option<Timestamp> {
        *self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn gate(&self) -> Result<Gate> {
        self.gate.upgrade().map(Gate).ok_or(GateError::NotRunning)
    }

    /// The account, as long as it is still the one this connection is for.
    fn current(&self, session: &Session) -> Result<Account> {
        let account = session.account(&self.account)?;
        match account.connection == self.connection {
            true => Ok(account),
            false => Err(GateError::UnknownAccount),
        }
    }

    fn save_heard(&self, gate: &Gate, heard: Timestamp) -> Result<()> {
        gate.0.store.write(|session| {
            let mut account = self.current(session)?;
            account.heard = Some(heard);
            session.save_account(&account)
        })
    }

    /// Notes that the connection stands. `misses` tells whether something can
    /// be missing from the time in which it did not.
    fn stand(&self, misses: bool) -> Result<Account> {
        let gate = self.gate()?;
        let now = gate.now();
        let account = gate.0.store.write(|session| {
            let mut account = self.current(session)?;
            if let Some(from) = account.heard.filter(|_| misses) {
                let gap = gap(&self.account, "away", from, now, now);
                session.queue(&gap, false)?;
            }
            account.heard = Some(now);
            session.save_account(&account)?;
            session.record(now, "listening", None, &json!({ "account": self.account }))?;
            Ok(account)
        })?;
        *self.heard.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
        gate.0.arrived.send_replace(());
        gate.0.posts.notify_one();
        gate.0.acts.notify_one();
        Ok(account)
    }
}

impl Hearing {
    /// Keeps what is said in a conversation for its runs, and follows what
    /// became of it. Only what the person typed is their word; what others
    /// said is kept beside it, to be shown as quoted material.
    fn keep_words(
        &self,
        gate: &Gate,
        session: &Session,
        arrival: &Arrival,
        target: Option<&str>,
        never: bool,
        now: Timestamp,
    ) -> Result<()> {
        let conversation = arrival.conversation.to_string();
        let source = format!("{}:{}", self.account, arrival.message);
        let person = arrival.whose == Whose::Person;
        let text = arrival.body["text"]
            .as_str()
            .filter(|text| !text.is_empty() && !never && arrival.what != What::Delete)
            // In the direct conversation nobody else speaks.
            .filter(|_| person || !arrival.direct);
        let mut known = Vec::new();
        if arrival.what != What::New {
            known = match text {
                Some(text) => session.change_words(&source, text, arrival.named, person)?,
                None => session.drop_words(&source)?,
            };
            gate.reconsider(session, &known)?;
        }
        let subject = format!("conversation:{conversation}");
        if let Some(text) = text
            && !known.contains(&subject)
        {
            let at = arrival.body["at"].as_str().and_then(|at| at.parse().ok());
            let field = |name: &str| arrival.body[name].as_str().map(String::from);
            let by = match () {
                _ if person => By::Person,
                _ if !arrival.body["own"].is_null() => By::Secretary,
                _ if arrival.body["by"].is_null() => By::Program,
                _ => By::Other,
            };
            let words = Words {
                source,
                target: target.map(Into::into),
                at: at.unwrap_or(now),
                text: text.into(),
                named: arrival.named,
                by,
                user: field("user").filter(|_| !person),
                name: field("user_name").filter(|_| !person),
            };
            session.add_words(&subject, &words, now)?;
            // A run at work may be about to do what they just took back.
            for run in session.open_runs()? {
                if run.subject == subject {
                    session.add_words(&run_words(&run.id), &words, now)?;
                }
            }
        }
        Ok(())
    }
}

impl Ear for Hearing {
    fn arrived(&self, arrivals: Vec<Arrival>) -> Result<()> {
        let gate = self.gate()?;
        let now = gate.now();
        // Where the rules are not at hand they are applied when Akasha asks.
        let rules = gate.rules_at_hand();
        let most = gate.0.preferences.arrivals as usize;
        gate.0.store.write(|session| {
            let account = self.current(session)?;
            let mut new = HashSet::new();
            for arrival in arrivals {
                let id = format!("{}:{}", self.account, arrival.id);
                if !session.see(&id, now, &self.account, arrival.position.as_deref())? {
                    continue;
                }
                // The message came in this very batch, with its latest words.
                if arrival.what == What::Edit && new.contains(&arrival.message) {
                    continue;
                }
                new.insert(arrival.id.clone());
                // What the person says to the secretary is kept from it by no
                // rule.
                let free = arrival.direct && arrival.whose == Whose::Person;
                let never = match &rules {
                    Some(rules) if !free => {
                        gate.is_kept_from_akasha(session, rules, &account, &arrival.target, now)?
                    }
                    _ => false,
                };
                let target = (!free).then(|| to_kept(&arrival.target));
                self.keep_words(&gate, session, &arrival, target.as_deref(), never, now)?;
                if never {
                    continue;
                }
                if arrival.whose == Whose::Doubtful {
                    let (text, thread) = match arrival.direct {
                        true => (DOUBT, Some(arrival.conversation.thread.as_str())),
                        false => (DOUBT_ELSEWHERE, None),
                    };
                    session.notify(None, text, thread, &random())?;
                    session.record(now, "words_doubted", None, &json!({ "arrival": id }))?;
                }
                let mut body = arrival.body;
                body["conversation"] = arrival.conversation.to_string().into();
                body["direct"] = arrival.direct.into();
                body["person"] = (arrival.whose == Whose::Person).into();
                if arrival.whose == Whose::Doubtful {
                    body["doubtful"] = true.into();
                }
                if let Some(below) = arrival.below {
                    body["below"] = below.into();
                }
                let queued = Queued {
                    id,
                    at: now,
                    account: Some(self.account.clone()),
                    target,
                    body,
                };
                session.queue(&queued, arrival.whose != Whose::Person)?;
            }
            gate.drop_oldest(session, most, now)
        })?;
        gate.0.arrived.send_replace(());
        gate.0.posts.notify_one();
        Ok(())
    }

    fn connected(&self) -> Result<Option<String>> {
        Ok(self.stand(true)?.caught_up)
    }

    fn resumed(&self) -> Result<()> {
        self.stand(false).map(|_| ())
    }

    fn position(&self) -> Result<Option<String>> {
        let gate = self.gate()?;
        let account = gate.0.store.read(|session| self.current(session))?;
        Ok(account.caught_up)
    }

    fn changed(&self, changes: Vec<Change>) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let gate = self.gate()?;
        let now = gate.now();
        // Where the rules are not at hand they are applied when Akasha asks.
        let rules = gate.rules_at_hand();
        let most = gate.0.preferences.arrivals as usize;
        gate.0.store.write(|session| {
            let account = self.current(session)?;
            for change in changes {
                let id = format!("{}:{}", self.account, change.id);
                if !session.see(&id, now, &self.account, None)? {
                    continue;
                }
                if let Some(rules) = &rules
                    && gate.is_kept_from_akasha(session, rules, &account, &change.target, now)?
                {
                    continue;
                }
                let queued = Queued {
                    id,
                    at: now,
                    account: Some(self.account.clone()),
                    target: Some(to_kept(&change.target)),
                    body: body_of(change, &account.kind),
                };
                session.queue(&queued, true)?;
            }
            gate.drop_oldest(session, most, now)
        })?;
        gate.0.arrived.send_replace(());
        Ok(())
    }

    fn skipped(&self, from: Timestamp, to: Timestamp) -> Result<()> {
        let gate = self.gate()?;
        let now = gate.now();
        gate.0.store.write(|session| {
            self.current(session)?;
            session.queue(&gap(&self.account, "away", from, to, now), false)
        })?;
        gate.0.arrived.send_replace(());
        Ok(())
    }

    fn heard(&self) {
        if let Ok(gate) = self.gate() {
            let mut heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
            if heard.is_some() {
                *heard = Some(gate.now());
            }
        }
    }

    fn caught_up(&self, until: &str) -> Result<()> {
        self.gate()?.0.store.write(|session| {
            let mut account = self.current(session)?;
            account.caught_up = Some(until.into());
            session.save_account(&account)
        })
    }

    fn missed(&self, why: &str) -> Result<()> {
        let gate = self.gate()?;
        let now = gate.now();
        gate.0.store.write(|session| {
            let since = self.current(session)?.caught_up.unwrap_or_default();
            // Once for what is missing, not for every new connection.
            let key = format!("gate:missed:{}:{since}", self.connection);
            if session.notify(Some(&key), MISSED, None, &random())? {
                session.record(
                    now,
                    "not_caught_up",
                    None,
                    &json!({ "account": self.account, "since": since, "why": why }),
                )?;
            }
            Ok(())
        })?;
        gate.0.posts.notify_one();
        Ok(())
    }

    fn disconnected(&self) {
        let heard = self
            .heard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let (Some(heard), Ok(gate)) = (heard, self.gate()) {
            // When this cannot be written, the time noted last is earlier,
            // and the gap only reported longer.
            let _ = self.save_heard(&gate, heard);
        }
    }
}

/// Where something came from, as it is kept beside it: the identity of the
/// place, those of what it lies in, and a mark where that may not be all. No
/// identity holds a space.
fn to_kept(target: &Target) -> String {
    let mut kept = target.id.clone();
    for id in &target.within {
        kept += " ";
        kept += id;
    }
    if target.unsure {
        kept += UNSURE;
    }
    kept
}

fn from_kept(kept: &str) -> Target {
    let (ids, unsure) = match kept.strip_suffix(UNSURE) {
        Some(ids) => (ids, true),
        None => (kept, false),
    };
    let mut ids = ids.split(' ').map(String::from);
    Target {
        id: ids.next().unwrap_or_default(),
        name: String::new(),
        within: ids.collect(),
        unsure,
    }
}

const UNSURE: &str = " ?";

/// How much of a text comes with a change. The whole can be read.
const LONGEST_TEXT: usize = 10_000;

/// A change as it is kept until it is handed over.
fn body_of(change: Change, service: &str) -> Value {
    let cut = change.text.char_indices().nth(LONGEST_TEXT);
    let text = match cut {
        Some((end, _)) => &change.text[..end],
        None => change.text.as_str(),
    };
    let mut body = json!({
        "kind": "change",
        "at": change.at,
        "service": service,
        "what": change.what,
        "item": change.item,
        "place": { "id": change.target.id, "name": change.target.name },
        "user": change.user,
        "user_name": change.user_name,
        "by": change.by,
        "text": text,
        "link": change.link,
        "for_person": change.for_person,
        "reason": change.reason,
        "person": false,
        "direct": false,
        "below": change.item.id,
    });
    if cut.is_some() {
        body["cut"] = true.into();
    }
    if let Some(own) = change.own {
        body[MAYBE_OWN] = own.into();
    }
    body
}

/// Holds, until a change is handed over, the reference it has if Gate made it.
const MAYBE_OWN: &str = "maybe_own";

fn gap(account: &str, why: &str, from: Timestamp, to: Timestamp, now: Timestamp) -> Queued {
    Queued {
        id: format!("{account}:gap:{}:{}", to.as_millisecond(), random()),
        at: now,
        account: Some(account.into()),
        target: None,
        body: json!({ "kind": "gap", "at": to, "why": why, "from": from, "to": to }),
    }
}

impl Gate {
    /// Keeps on disk when each connection was last known to stand, so that a
    /// stop by force shortens no gap.
    pub(super) fn note_heard(&self) -> Result<()> {
        let live: Vec<_> = self
            .0
            .live
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|live| std::sync::Arc::clone(&live.hearing))
            .collect();
        for hearing in live {
            if let Some(heard) = hearing.last_heard() {
                hearing.save_heard(self, heard)?;
            }
        }
        Ok(())
    }

    /// Drops what is too much to keep, and says so in a gap.
    fn drop_oldest(&self, session: &Session, most: usize, now: Timestamp) -> Result<()> {
        // Nothing new comes from an account that rests, so what is kept of it does
        // not grow.
        let resting = self.resting_in(session)?;
        let resting: Vec<_> = resting.iter().map(|one| one.name.as_str()).collect();
        for (account, mut from, to) in session.drop_arrivals(most, &resting)? {
            // One gap that grows, or the gaps would pile up instead. It
            // gets a new id, so that confirming it as it was before does
            // not confirm what was added.
            let before = session.take_gap(&account)?;
            let begins = before.is_none();
            if let Some(before) = before {
                from = from.min(before);
            }
            session.queue(&gap(&account, "dropped", from, to, now), false)?;
            if !begins {
                continue;
            }
            session.record(
                now,
                "arrivals_dropped",
                None,
                &json!({ "account": account, "from": from, "to": to }),
            )?;
        }
        Ok(())
    }

    /// Offers what nobody has confirmed, oldest first.
    pub(super) async fn hand_over(&self, asked: &Asked) -> Result<Value> {
        let limit = usize::try_from(asked.number("limit").unwrap_or(50)).unwrap_or(usize::MAX);
        let wait = Duration::from_secs(asked.number("wait").unwrap_or(0).min(300));
        let until = tokio::time::Instant::now() + wait;
        let mut news = self.0.arrived.subscribe();
        loop {
            news.mark_unchanged();
            // A rule written after something arrived holds for it too. While
            // the rules cannot be used, what they decide about stays here and
            // the rest, the person's own words above all, is handed over.
            let rules = self.usable_rules().await?;
            let now = self.now();
            let (arrivals, more) = self.0.store.write(|session| {
                if let Some(rules) = &rules {
                    self.forget_forbidden(session, rules, now)?;
                }
                let open = Open::of(session)?;
                let (arrivals, more) = self.next_arrivals(session, rules.as_deref(), limit, now)?;
                let mut offered = Vec::new();
                for arrival in arrivals {
                    offered.extend(offer(session, arrival, &open)?);
                }
                Ok((offered, more))
            })?;
            let waited = tokio::time::Instant::now() >= until;
            if !arrivals.is_empty() || waited {
                return Ok(json!({ "arrivals": arrivals, "more": more }));
            }
            let _ = tokio::time::timeout_at(until, news.changed()).await;
        }
    }

    /// The oldest arrivals that may be handed over, and whether there are more.
    /// Takes out what a rule forbids to hand over.
    fn next_arrivals(
        &self,
        session: &Session,
        rules: Option<&Vec<Pinned>>,
        limit: usize,
        now: Timestamp,
    ) -> Result<(Vec<Queued>, bool)> {
        let Some(rules) = rules else {
            return session.arrivals(false, limit);
        };
        // One beyond the limit tells whether there are more.
        let enough = limit.saturating_add(1);
        let mut most = enough;
        loop {
            let (arrivals, more) = session.arrivals(true, most)?;
            let mut next = Vec::new();
            let mut withheld = 0;
            let mut dropped = false;
            for arrival in arrivals {
                if self.is_dropped(session, rules, &arrival, now)? {
                    session.confirm(&arrival.id)?;
                    dropped = true;
                } else if self.is_withheld(session, rules, &arrival, now)? {
                    withheld += 1;
                } else {
                    next.push(arrival);
                }
            }
            if !dropped && (!more || next.len() >= enough) {
                let more = next.len() > limit;
                next.truncate(limit);
                return Ok((next, more));
            }
            // Those held back are not to stand in the way of what came later,
            // and looking past them one by one would take too long.
            most = enough.saturating_add(withheld).max(most.saturating_mul(2));
        }
    }

    fn is_dropped(
        &self,
        session: &Session,
        rules: &[Pinned],
        arrival: &Queued,
        now: Timestamp,
    ) -> Result<bool> {
        let (Some(account), Some(target)) = (&arrival.account, &arrival.target) else {
            return Ok(false);
        };
        let Ok(account) = session.account(account) else {
            return Ok(false);
        };
        self.is_kept_from_akasha(session, rules, &account, &from_kept(target), now)
    }

    /// Whether something from an account that rests stays here for now. Which
    /// reading a rule has to forbid for that is not known without the code for
    /// the service, so any rule may be the one.
    fn is_withheld(
        &self,
        session: &Session,
        rules: &[Pinned],
        arrival: &Queued,
        now: Timestamp,
    ) -> Result<bool> {
        let (Some(account), Some(target)) = (&arrival.account, &arrival.target) else {
            return Ok(false);
        };
        let Ok(account) = session.account(account) else {
            return Ok(false);
        };
        if self.connector(&account.kind).is_ok() {
            return Ok(false);
        }
        let target = from_kept(target);
        for one in rules {
            if self.is_forbidden(session, rules, &account, &one.rule.action, &target, now)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Forgets what the person said where a rule now forbids to read. It was
    /// kept before the rule, or while the rules were not at hand.
    pub(super) fn forget_forbidden(
        &self,
        session: &Session,
        rules: &[Pinned],
        now: Timestamp,
    ) -> Result<()> {
        for words in session.all_words()? {
            let (Some((account, _)), Some(target)) = (words.source.split_once(':'), &words.target)
            else {
                continue;
            };
            let Ok(account) = session.account(account) else {
                continue;
            };
            if self.is_kept_from_akasha(session, rules, &account, &from_kept(target), now)? {
                let subjects = session.drop_words(&words.source)?;
                self.reconsider(session, &subjects)?;
            }
        }
        Ok(())
    }

    fn is_kept_from_akasha(
        &self,
        session: &Session,
        rules: &[Pinned],
        account: &Account,
        target: &Target,
        now: Timestamp,
    ) -> Result<bool> {
        // What is kept from an account that rests is held back, not dropped.
        let Ok(connector) = self.connector(&account.kind) else {
            return Ok(false);
        };
        self.is_forbidden(session, rules, account, connector.reading(), target, now)
    }

    fn is_forbidden(
        &self,
        session: &Session,
        rules: &[Pinned],
        account: &Account,
        action: &str,
        target: &Target,
        now: Timestamp,
    ) -> Result<bool> {
        let matched = Matched {
            connection: &account.connection,
            account: &account.name,
            action,
            target,
        };
        let rule = self.judge(session, rules, &matched, now)?;
        Ok(rule.is_some_and(|rule| rule.decision == Verdict::Never))
    }

    pub(super) fn confirm(&self, asked: &Asked) -> Result<Value> {
        let ids = asked.texts("ids");
        self.0.store.write(|session| {
            let mut confirmed = Vec::new();
            let mut unknown = Vec::new();
            for id in ids {
                match session.confirm(&id)? {
                    true => confirmed.push(id),
                    false => unknown.push(id),
                }
            }
            Ok(json!({ "confirmed": confirmed, "unknown": unknown }))
        })
    }
}

/// What of Gate's own doing may still come to light.
struct Open {
    sending: bool,
    /// The connections over which something may have been done.
    unsettled: BTreeSet<String>,
}

impl Open {
    fn of(session: &Session) -> Result<Self> {
        let requests = session.open_requests()?;
        Ok(Self {
            sending: requests.iter().any(|one| one.state == State::Sending),
            unsettled: requests
                .into_iter()
                .filter(|one| matches!(one.state, State::Sending | State::Unknown))
                .map(|one| one.connection)
                .collect(),
        })
    }
}

/// An arrival as its reader gets it. Nothing for now, when Gate may itself be
/// sending it at this moment: without the request it came from, it would look
/// like somebody else's.
fn offer(session: &Session, arrival: Queued, open: &Open) -> Result<Option<Value>> {
    let mut body = arrival.body;
    let account = arrival.account;
    let connection = match &account {
        Some(account) => session.account(account).ok().map(|one| one.connection),
        None => None,
    };
    let request_of = |reference: &Value| match (&connection, reference.as_str()) {
        (Some(connection), Some(reference)) => session.request_of(connection, reference),
        _ => Ok(None),
    };
    // Which request an own message belongs to is known only once the service
    // confirmed it, which may be after the message came back as an event.
    if let Some(reference) = body.get("own").cloned() {
        let request = request_of(&reference)?;
        if request.is_none() && open.sending {
            return Ok(None);
        }
        body["own"] = json!(request);
    }
    let made = body.as_object_mut().and_then(|body| body.remove(MAYBE_OWN));
    if let Some(reference) = made {
        match request_of(&reference)? {
            Some(request) => body["own"] = request.into(),
            None if connection
                .as_ref()
                .is_some_and(|one| open.unsettled.contains(one)) =>
            {
                return Ok(None);
            }
            None => {}
        }
    }
    let below = body.as_object_mut().and_then(|body| body.remove("below"));
    if let Some(request) = request_of(&below.unwrap_or_default())? {
        let request = session.request(request)?;
        body["about"] = json!({ "request": request.id, "subject": request.subject });
    }
    body["id"] = arrival.id.into();
    body["arrived"] = arrival.at.to_string().into();
    if let Some(account) = account {
        body["account"] = account.into();
    }
    Ok(Some(body))
}
