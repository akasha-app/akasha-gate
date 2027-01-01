//! What arrives: kept first, so that the service may be told so.

use super::{Gate, lock};
use crate::call::{AccountRef, Author};
use crate::event::EventKind;
use crate::request::{KeptEvent, whose};
use crate::store::{Account, Session};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Arrival, Change, Ear, Side, What, Whose};
use akasha_gate_connector::wording::fingerprint;
use jiff::Timestamp;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Mutex, PoisonError, Weak};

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
        *lock(&self.heard)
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
                session.queue(&gap_of(&account, "away", from, now, now), false, None)?;
            }
            account.heard = Some(now);
            session.save_account(&account)?;
            session.record(now, "listening", None, &json!({ "account": self.account }))?;
            Ok(account)
        })?;
        *lock(&self.heard) = Some(now);
        gate.0.arrived.send_replace(());
        Ok(account)
    }
}

impl Ear for Hearing {
    fn arrived(&self, arrivals: Vec<Arrival>) -> Result<()> {
        let gate = self.gate()?;
        let now = gate.now();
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
                let droppable = arrival.whose != Whose::Person;
                let event = said(arrival, id, &account, now);
                gate.keep(session, event, droppable)?;
            }
            gate.drop_oldest(session, now)
        })?;
        gate.0.arrived.send_replace(());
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
        gate.0.store.write(|session| {
            let account = self.current(session)?;
            for change in changes {
                let id = format!("{}:{}", self.account, change.id);
                if session.see(&id, now, &self.account, None)? {
                    gate.keep(session, happened(change, id, &account, now), true)?;
                }
            }
            gate.drop_oldest(session, now)
        })?;
        gate.0.arrived.send_replace(());
        Ok(())
    }

    fn skipped(&self, from: Timestamp, to: Timestamp) -> Result<()> {
        let gate = self.gate()?;
        let now = gate.now();
        gate.0.store.write(|session| {
            let account = self.current(session)?;
            session.queue(&gap_of(&account, "away", from, to, now), false, None)
        })?;
        gate.0.arrived.send_replace(());
        Ok(())
    }

    fn heard(&self) {
        if let Ok(gate) = self.gate() {
            let mut heard = lock(&self.heard);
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
            let account = self.current(session)?;
            let since = account.caught_up.clone().unwrap_or_default();
            // Once for what is missing, not for every new connection.
            let told = format!("missed:{}", self.connection);
            if session.settled(&told)?.as_ref() == Some(&since) {
                return Ok(());
            }
            session.settle(&told, &since)?;
            let from = account.heard.unwrap_or(account.connected);
            session.queue(&gap_of(&account, "unreadable", from, now, now), false, None)?;
            let entry = json!({ "account": self.account, "since": since, "why": why });
            session.record(now, "not_caught_up", None, &entry)
        })?;
        gate.0.arrived.send_replace(());
        Ok(())
    }

    fn disconnected(&self) {
        let heard = lock(&self.heard).take();
        if let (Some(heard), Ok(gate)) = (heard, self.gate()) {
            // When this cannot be written, the time noted last is earlier,
            // and the gap only reported longer.
            let _ = self.save_heard(&gate, heard);
        }
    }
}

fn take(body: &mut Value, field: &str) -> Value {
    body.as_object_mut()
        .and_then(|fields| fields.remove(field))
        .unwrap_or_default()
}

/// Something said, or no longer said, in a conversation.
fn said(arrival: Arrival, id: String, account: &Account, now: Timestamp) -> KeptEvent {
    let mut body = arrival.body;
    let kind = match arrival.what {
        What::New => EventKind::Message,
        What::Edit => EventKind::Edit,
        What::Delete => EventKind::Delete,
    };
    take(&mut body, "kind");
    let mut word = |field: &str| take(&mut body, field).as_str().map(String::from);
    let at = word("at").and_then(|at| at.parse().ok()).unwrap_or(now);
    let (user, name, own) = (word("user"), word("user_name"), word("own"));
    let by = take(&mut body, "by");
    let who = whose(
        kind,
        arrival.whose == Whose::Person,
        arrival.whose == Whose::Doubtful,
        own.is_some(),
        &by,
    );
    let conversation = arrival.conversation.to_string();
    body["conversation"] = conversation.as_str().into();
    body["direct"] = arrival.direct.into();
    KeptEvent {
        ready: false,
        arrived: now,
        place: Some(conversation),
        service: account.kind.clone(),
        who,
        user,
        name,
        own,
        below: arrival.below,
        ..KeptEvent::of_gate(id, account.named(), kind, at, body)
    }
}

/// How much of a text comes with a change. The whole can be read.
const LONGEST_TEXT: usize = 10_000;

/// Something that happened in a service that is no chat.
fn happened(change: Change, id: String, account: &Account, now: Timestamp) -> KeptEvent {
    let cut = change.text.char_indices().nth(LONGEST_TEXT);
    let text = match cut {
        Some((end, _)) => &change.text[..end],
        None => change.text.as_str(),
    };
    let mut body = json!({
        "what": change.what,
        "item": change.item,
        "place": change.target,
        "by": change.by,
        "text": text,
        "link": change.link,
        "for_person": change.for_person,
        "reason": change.reason,
    });
    if change.cut || cut.is_some() {
        body["cut"] = true.into();
    }
    // Kept beside the body, where nothing is erased.
    let (item, below) = match change.unfamiliar {
        true => (fingerprint(&[&json!(change.item.id)]), None),
        false => (change.item.id.clone(), Some(change.item.id)),
    };
    KeptEvent {
        ready: false,
        arrived: now,
        place: Some(format!("{}/{item}", account.name)),
        service: account.kind.clone(),
        who: match change.by {
            Some(Side::Other) => Author::Other,
            // A program may have used the person's account.
            _ => Author::Unknown,
        },
        user: change.user,
        name: change.user_name,
        maybe_own: change.own,
        below,
        unfamiliar: change.unfamiliar,
        ..KeptEvent::of_gate(id, account.named(), EventKind::Change, change.at, body)
    }
}

fn gap_of(
    account: &Account,
    why: &str,
    from: Timestamp,
    to: Timestamp,
    now: Timestamp,
) -> KeptEvent {
    gap(account.named(), &account.kind, why, from, to, now)
}

fn gap(
    account: AccountRef,
    service: &str,
    why: &str,
    from: Timestamp,
    to: Timestamp,
    now: Timestamp,
) -> KeptEvent {
    let id = format!(
        "{}:gap:{}:{}",
        account.name,
        to.as_millisecond(),
        crate::random::<10>()
    );
    let body = json!({ "why": why, "from": from, "to": to });
    KeptEvent {
        arrived: now,
        service: service.into(),
        ..KeptEvent::of_gate(id, account, EventKind::Gap, to, body)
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
    fn drop_oldest(&self, session: &Session, now: Timestamp) -> Result<()> {
        // Nothing new comes from an account that rests, so what is kept of it does
        // not grow.
        let resting = self.resting_in(session)?;
        let resting: Vec<_> = resting.iter().map(|one| one.connection.as_str()).collect();
        let most = self.0.config.arrivals as usize;
        for lost in session.drop_events(most, &resting)? {
            // One gap that grows, or the gaps would pile up instead. It
            // gets a new id, so that confirming it as it was before does
            // not confirm what was added.
            let before = session.take_gap(&lost.receiver, &lost.account.id)?;
            let begins = before.is_none();
            let from = before.map_or(lost.from, |before| before.min(lost.from));
            let account = lost.account.name.clone();
            let gap = gap(lost.account, &lost.service, "dropped", from, lost.to, now);
            session.queue(&gap, false, Some(&lost.receiver))?;
            if begins {
                let entry = json!({
                    "account": account, "receiver": lost.receiver, "from": from, "to": lost.to,
                });
                session.record(now, "events_dropped", None, &entry)?;
            }
        }
        Ok(())
    }
}
