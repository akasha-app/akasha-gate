//! What arrives: kept first, then offered until its reader has it.

use super::Gate;
use super::limits::Matched;
use super::random;
use crate::entrance::Entrance;
use crate::error::{GateError, Result};
use crate::operation::Asked;
use crate::rules::Verdict;
use crate::service::{Arrival, Ear, Press, Whose};
use crate::store::{Account, Queue, Queued};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Mutex, PoisonError, Weak};
use std::time::Duration;

const DOUBT: &str = "I cannot tell whether you wrote this yourself or a program did it in your \
    name, so I do not treat it as your words. Nothing was started.";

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
    fn current(&self, session: &crate::store::Session) -> Result<Account> {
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
}

impl Ear for Hearing {
    fn arrived(&self, arrivals: Vec<Arrival>) -> Result<()> {
        let gate = self.gate()?;
        let now = gate.now();
        // Where the rules are not at hand they are applied when Senses asks.
        let rules = gate.rules_at_hand();
        let most = gate.0.preferences.arrivals as usize;
        gate.0.store.write(|session| {
            self.current(session)?;
            let mut new = HashSet::new();
            for arrival in arrivals {
                let id = format!("{}:{}", self.account, arrival.id);
                if !session.see(&id, now, &self.account, arrival.position.as_deref())? {
                    continue;
                }
                // The message came in this very batch, with its latest words.
                if arrival.edits.is_some_and(|message| new.contains(&message)) {
                    continue;
                }
                new.insert(arrival.id);
                let target = arrival.target.as_ref().map(|target| target.id.clone());
                let mut body = arrival.body;
                let mut queue = Queue::Senses;
                match arrival.whose {
                    Whose::Person => {
                        queue = Queue::Reflex;
                        if let Some(thread) = body["thread"].as_str()
                            && let Some(request) = session.asked_in(&self.account, thread)?
                        {
                            body["about"] = json!({
                                "request": request.id, "subject": request.subject,
                            });
                        }
                    }
                    Whose::Doubtful => {
                        let thread = body["thread"].as_str();
                        session.notify(None, DOUBT, thread, &random())?;
                        session.record(now, "words_doubted", None, &json!({ "arrival": id }))?;
                    }
                    Whose::Other => {
                        if let (Some(rules), Some(target)) = (&rules, &target) {
                            let matched = Matched {
                                connection: &self.connection,
                                account: &self.account,
                                action: READING,
                                target,
                            };
                            let rule = gate.judge(session, rules, &matched, now)?;
                            if rule.is_some_and(|rule| rule.decision == Verdict::Never) {
                                continue;
                            }
                        }
                    }
                }
                let queued = Queued {
                    id,
                    at: now,
                    account: Some(self.account.clone()),
                    target,
                    body,
                };
                session.queue(queue, &queued, queue == Queue::Senses)?;
            }
            for (account, mut from, to) in session.drop_arrivals(most)? {
                // One gap that grows, or the gaps would pile up instead. It
                // gets a new id, so that confirming it as it was before does
                // not confirm what was added.
                let before = session.take_gap(&account)?;
                let begins = before.is_none();
                if let Some(before) = before {
                    from = from.min(before);
                }
                session.queue(
                    Queue::Senses,
                    &gap(&account, "dropped", from, to, now),
                    false,
                )?;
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
        })?;
        gate.0.arrived.send_replace(());
        gate.0.posts.notify_one();
        Ok(())
    }

    fn pressed(&self, press: &Press) -> Result<()> {
        let gate = self.gate()?;
        gate.0
            .store
            .read(|session| self.current(session).map(|_| ()))?;
        gate.press(&self.account, press)
    }

    fn connected(&self) -> Result<Option<String>> {
        let gate = self.gate()?;
        let now = gate.now();
        let account = gate.0.store.write(|session| {
            let mut account = self.current(session)?;
            if let Some(from) = account.heard {
                let gap = gap(&self.account, "away", from, now, now);
                session.queue(Queue::Senses, &gap, false)?;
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
        Ok(account.caught_up)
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

/// What an arrival from a channel counts as for the rules.
const READING: &str = "messages.list";

fn gap(account: &str, why: &str, from: Timestamp, to: Timestamp, now: Timestamp) -> Queued {
    Queued {
        id: format!("{account}:gap:{}:{}", to.as_millisecond(), random()),
        at: now,
        account: Some(account.into()),
        target: None,
        body: json!({ "kind": "gap", "why": why, "from": from, "to": to }),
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

    /// Offers a reader what it has not confirmed, oldest first.
    pub(super) async fn hand_over(&self, entrance: &Entrance, asked: &Asked) -> Result<Value> {
        let queue = queue_of(entrance)?;
        let limit = usize::try_from(asked.number("limit").unwrap_or(50)).unwrap_or(usize::MAX);
        let wait = Duration::from_secs(asked.number("wait").unwrap_or(0).min(300));
        let until = tokio::time::Instant::now() + wait;
        let mut news = self.0.arrived.subscribe();
        loop {
            news.mark_unchanged();
            let rules = match queue {
                // A rule written after something arrived holds for it too.
                Queue::Senses => Some(self.rules().await?),
                Queue::Reflex => None,
            };
            let now = self.now();
            let (arrivals, more) = self.0.store.write(|session| {
                loop {
                    let (arrivals, more) = session.arrivals(queue, limit)?;
                    let mut dropped = false;
                    for arrival in &arrivals {
                        let (Some(rules), Some(account), Some(target)) =
                            (&rules, &arrival.account, &arrival.target)
                        else {
                            continue;
                        };
                        let Ok(connection) = session.account(account) else {
                            continue;
                        };
                        let matched = Matched {
                            connection: &connection.connection,
                            account,
                            action: READING,
                            target,
                        };
                        let rule = self.judge(session, rules, &matched, now)?;
                        if rule.is_some_and(|rule| rule.decision == Verdict::Never) {
                            session.confirm(queue, &arrival.id)?;
                            dropped = true;
                        }
                    }
                    if !dropped {
                        let offered = arrivals
                            .into_iter()
                            .map(|arrival| offer(session, arrival))
                            .collect::<Result<Vec<_>>>()?;
                        return Ok((offered, more));
                    }
                }
            })?;
            let waited = tokio::time::Instant::now() >= until;
            if !arrivals.is_empty() || waited {
                return Ok(json!({ "arrivals": arrivals, "more": more }));
            }
            let _ = tokio::time::timeout_at(until, news.changed()).await;
        }
    }

    pub(super) fn confirm(&self, entrance: &Entrance, asked: &Asked) -> Result<Value> {
        let queue = queue_of(entrance)?;
        let ids = asked.texts("ids");
        self.0.store.write(|session| {
            let mut confirmed = Vec::new();
            let mut unknown = Vec::new();
            for id in ids {
                match session.confirm(queue, &id)? {
                    true => confirmed.push(id),
                    false => unknown.push(id),
                }
            }
            Ok(json!({ "confirmed": confirmed, "unknown": unknown }))
        })
    }
}

fn queue_of(entrance: &Entrance) -> Result<Queue> {
    match entrance {
        Entrance::Reflex => Ok(Queue::Reflex),
        Entrance::Senses => Ok(Queue::Senses),
        _ => Err(GateError::NotAllowed),
    }
}

fn offer(session: &crate::store::Session, arrival: Queued) -> Result<Value> {
    let mut body = arrival.body;
    // Which request an own message belongs to is known only once the service
    // confirmed it, which may be after the message came back as an event.
    if let (Some(reference), Some(account)) = (body["own"].as_str(), &arrival.account)
        && let Ok(account) = session.account(account)
    {
        let request = session.request_of(&account.connection, reference)?;
        body["own"] = json!({ "request": request });
    }
    body["id"] = arrival.id.into();
    body["arrived"] = arrival.at.to_string().into();
    if let Some(account) = arrival.account {
        body["account"] = account.into();
    }
    Ok(body)
}
