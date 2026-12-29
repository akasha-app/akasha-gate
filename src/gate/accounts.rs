//! Accounts, their keys and the connections they hold.

use super::arriving::Hearing;
use super::{Gate, random};
use crate::entrance::{Entrance, Role};
use crate::error::{GateError, Result};
use crate::operation::Asked;
use crate::request::State;
use crate::service::{Connector, Keys, Memory, Place, Service};
use crate::store::{Account, Session};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::sync::{Arc, PoisonError, Weak};
use std::time::Duration;
use tokio::task::AbortHandle;

/// An account that is signed in.
#[derive(Clone)]
pub(super) struct Live {
    pub connection: String,
    pub service: Arc<dyn Service>,
    pub hearing: Arc<Hearing>,
    listener: Option<AbortHandle>,
}

/// What the service of one connection remembers.
struct Remembered {
    gate: Weak<super::Centre>,
    connection: String,
}

impl Remembered {
    fn gate(&self) -> Result<Gate> {
        self.gate.upgrade().map(Gate).ok_or(GateError::NotRunning)
    }
}

impl Memory for Remembered {
    fn recall(&self, item: &str) -> Result<Option<String>> {
        let gate = self.gate()?;
        gate.0
            .store
            .read(|session| session.left(&self.connection, item))
    }

    fn remember(&self, item: &str, what: &str) -> Result<()> {
        let gate = self.gate()?;
        let now = gate.now();
        gate.0
            .store
            .write(|session| session.leave(&self.connection, item, what, now))
    }

    fn forget(&self, item: &str, what: &str) -> Result<()> {
        let gate = self.gate()?;
        gate.0
            .store
            .write(|session| session.drop_left(&self.connection, item, what))
    }

    fn keep_key(&self, name: &str, key: &str) -> Result<()> {
        let gate = self.gate()?;
        let accounts = gate.0.store.read(|session| session.accounts())?;
        let account = accounts
            .iter()
            .find(|account| account.connection == self.connection)
            .ok_or(GateError::UnknownAccount)?;
        let name = key_name(account, name);
        gate.0.vault.put(&name, key, gate.now())
    }
}

/// A key belongs to one connection, so that those of a new one can be kept
/// before they count and never mix with those it replaces.
fn key_name(account: &Account, key: &str) -> String {
    format!("{}:{}:{key}", account.name, account.connection)
}

/// How a key was named before.
fn old_key_name(account: &Account, key: &str) -> String {
    format!("{}:{key}", account.name)
}

impl Gate {
    pub(super) fn live(&self, account: &str) -> Result<Live> {
        self.0
            .live
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(account)
            .cloned()
            .ok_or(GateError::UnknownAccount)
    }

    pub(super) fn connections(&self) -> Vec<(String, Arc<dyn Service>)> {
        self.0
            .live
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|live| (live.connection.clone(), Arc::clone(&live.service)))
            .collect()
    }

    /// The account whose direct conversation the person reads.
    pub(super) fn person(&self) -> Option<(String, Arc<dyn Service>)> {
        self.0
            .live
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(_, live)| live.service.person().is_some())
            .map(|(name, live)| (name.clone(), Arc::clone(&live.service)))
    }

    pub(super) fn is_with_person(&self, place: &Place) -> bool {
        self.live(&place.account).is_ok_and(|live| {
            live.service
                .person()
                .is_some_and(|person| person.channel() == place.channel)
        })
    }

    pub(super) fn connector(&self, kind: &str) -> Result<&Arc<dyn Connector>> {
        self.0
            .connectors
            .iter()
            .find(|connector| connector.kind() == kind)
            .ok_or_else(|| GateError::malformed("Gate has no code for this kind of service"))
    }

    fn memory(&self, connection: &str) -> Arc<dyn Memory> {
        Arc::new(Remembered {
            gate: Arc::downgrade(&self.0),
            connection: connection.into(),
        })
    }

    pub(super) fn open_accounts(&self) -> Result<()> {
        let accounts = self.0.store.read(|session| session.accounts())?;
        // Some are left when Gate stopped while connecting.
        self.drop_stray_keys()?;
        for account in accounts {
            let connector = self.connector(&account.kind)?;
            // The vault stays behind when `data` moves to another computer.
            // The person can only hand the keys over again to a Gate that runs.
            let Some(keys) = self.kept_keys(&account, connector.as_ref())? else {
                continue;
            };
            let service = {
                let memory = self.memory(&account.connection);
                connector.open(&account.name, &account.profile, keys, memory)?
            };
            self.go_live(&account, service);
        }
        Ok(())
    }

    /// Deletes every key that is not of a connection there is.
    fn drop_stray_keys(&self) -> Result<()> {
        let accounts = self.0.store.read(|session| session.accounts())?;
        let names = self.0.vault.list()?;
        for name in names.keys() {
            let belongs =
                accounts
                    .iter()
                    .any(|account| match name.split(':').collect::<Vec<_>>()[..] {
                        [of, connection, _] => {
                            of == account.name && connection == account.connection
                        }
                        [of, key] => {
                            of == account.name && !names.contains_key(&key_name(account, key))
                        }
                        _ => false,
                    });
            if !belongs {
                self.0.vault.delete(name)?;
            }
        }
        Ok(())
    }

    /// The keys of an account, when the vault has all of them.
    pub(super) fn kept_keys(
        &self,
        account: &Account,
        connector: &dyn Connector,
    ) -> Result<Option<Keys>> {
        let mut keys = Keys::default();
        for key in connector.keys() {
            let vault = &self.0.vault;
            let value = match vault.reveal(&key_name(account, key))? {
                Some(value) => value,
                None => match vault.reveal(&old_key_name(account, key))? {
                    Some(value) => value,
                    None => return Ok(None),
                },
            };
            keys.0.insert((*key).into(), value);
        }
        self.add_given_keys(account, connector, &mut keys)?;
        Ok(Some(keys))
    }

    fn add_given_keys(
        &self,
        account: &Account,
        connector: &dyn Connector,
        keys: &mut Keys,
    ) -> Result<()> {
        for key in connector.given_keys() {
            if let Some(value) = self.0.vault.reveal(&key_name(account, key))? {
                keys.0.insert((*key).into(), value);
            }
        }
        Ok(())
    }

    fn go_live(&self, account: &Account, service: Arc<dyn Service>) {
        let hearing = Arc::new(Hearing::new(self, account));
        let listener = Arc::clone(&service)
            .listen(Arc::clone(&hearing) as Arc<dyn crate::service::Ear>)
            .map(|listening| tokio::spawn(listening).abort_handle());
        let live = Live {
            connection: account.connection.clone(),
            service,
            hearing,
            listener,
        };
        let before = self
            .0
            .live
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account.name.clone(), live);
        if let Some(listener) = before.and_then(|before| before.listener) {
            listener.abort();
        }
    }

    fn leave(&self, account: &str) {
        let before = self
            .0
            .live
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(account);
        if let Some(listener) = before.and_then(|before| before.listener) {
            listener.abort();
        }
    }

    pub(super) fn close_accounts(&self) {
        let live =
            std::mem::take(&mut *self.0.live.write().unwrap_or_else(PoisonError::into_inner));
        for listener in live.into_values().filter_map(|live| live.listener) {
            listener.abort();
        }
    }

    pub(super) fn list_accounts(&self, entrance: &Entrance) -> Result<Value> {
        let accounts = self.0.store.read(|session| session.accounts())?;
        let shown = accounts.into_iter().map(|account| {
            let live = self.live(&account.name).ok();
            let mut shown = json!({
                "name": account.name,
                "kind": account.kind,
                "listening": live.as_ref().is_some_and(|live| live.hearing.is_on()),
                "actions": live
                    .map(|live| {
                        live.service
                            .actions()
                            .iter()
                            .map(|(name, reads)| json!({ "name": name, "only_reads": reads }))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
            });
            if *entrance == Entrance::Person {
                shown["connected"] = account.connected.to_string().into();
            }
            if entrance.role() != Role::Run {
                shown["signed_in"] = account.shows;
            }
            shown
        });
        Ok(json!({ "accounts": shown.collect::<Vec<_>>() }))
    }

    pub(super) fn keys_for(&self, names: &[&str], asked: &Asked) -> Result<Keys> {
        let given = asked.object("keys");
        let mut keys = Keys::default();
        for name in names {
            let key = given[name]
                .as_str()
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .ok_or_else(|| GateError::malformed(format!("keys needs `{name}`")))?;
            keys.0.insert((*name).into(), key.into());
        }
        if given.as_object().map_or(0, serde_json::Map::len) != keys.0.len() {
            return Err(GateError::malformed("keys holds a name this kind has not"));
        }
        Ok(keys)
    }

    pub(super) async fn connect(&self, asked: &Asked) -> Result<Value> {
        let name = asked.need("account")?;
        check_name(name)?;
        let connector = Arc::clone(self.connector(asked.need("kind")?)?);
        let keys = self.keys_for(connector.keys(), asked)?;
        let _changing = self.0.changing.lock().await;
        self.check_vacant(name, connector.as_ref(), false)?;
        let person = asked.text("person").unwrap_or_default();
        self.join(name, connector.as_ref(), keys, person).await
    }

    /// Whether an account of this name and kind can be added, or put in the
    /// place of the one of this name.
    pub(super) fn check_vacant(
        &self,
        name: &str,
        connector: &dyn Connector,
        replace: bool,
    ) -> Result<()> {
        let accounts = self.0.store.read(|session| session.accounts())?;
        let (same, others): (Vec<_>, Vec<_>) =
            accounts.iter().partition(|account| account.name == name);
        if !replace && !same.is_empty() {
            return Err(GateError::AccountExists);
        }
        if !connector.many() && others.iter().any(|one| one.kind == connector.kind()) {
            return Err(GateError::OneAccountOnly);
        }
        Ok(())
    }

    /// Adds the account, in the place of the one of this name when there is
    /// one. The caller holds `changing` and has checked that it may.
    pub(super) async fn join(
        &self,
        name: &str,
        connector: &dyn Connector,
        keys: Keys,
        person: &str,
    ) -> Result<Value> {
        let signed_in = connector.sign_in(&keys, person).await?;
        let connection = random();
        let service = {
            let memory = self.memory(&connection);
            connector.open(name, &signed_in.profile, keys.clone(), memory)?
        };
        let caught_up = match service.person() {
            // What the person says from here on is for the secretary.
            Some(person) => Some(person.tell(&GREETING.into(), None, &random()).await?),
            None => None,
        };
        let now = self.now();
        let account = Account {
            name: name.into(),
            kind: connector.kind().into(),
            connection,
            identity: signed_in.identity,
            profile: signed_in.profile,
            shows: signed_in.shows,
            connected: now,
            caught_up,
            heard: None,
        };
        let before = self.live(name).ok();
        let kept = keys
            .0
            .iter()
            .try_for_each(|(key, value)| self.0.vault.put(&key_name(&account, key), value, now))
            .and_then(|()| {
                self.0.store.write(|session| {
                    let accounts = session.accounts()?;
                    if let Some(old) = accounts.iter().find(|one| one.name == name) {
                        // They would be handed over as the new one's.
                        session.drop_arrivals_of(name)?;
                        self.end_connection(session, old, now)?;
                        let entry = json!({ "account": name, "replaced": true });
                        session.record(now, "account_removed", None, &entry)?;
                    }
                    session.save_account(&account)?;
                    let entry = json!({
                        "account": name, "kind": account.kind, "signed_in": account.shows,
                    });
                    session.record(now, "account_connected", None, &entry)
                })
            });
        if kept.is_ok() {
            self.go_live(&account, service);
        }
        // What cannot be deleted now is when Gate starts again. Whether the
        // account is connected does not depend on it.
        let _ = self.drop_stray_keys();
        kept?;
        if let Some(before) = before {
            let text = format!("The account {name} was replaced by a new connection.");
            part_with(&before, &text).await;
        }
        Ok(json!({ "account": { "name": name, "signed_in": account.shows } }))
    }

    /// Takes the account out, and ends what was asked for over it.
    fn end_connection(&self, session: &Session, account: &Account, now: Timestamp) -> Result<()> {
        session.remove_account(account)?;
        for mut request in session.open_requests()? {
            if request.connection == account.connection
                && matches!(
                    request.state,
                    State::Judging | State::Waiting | State::Approved
                )
            {
                self.change(
                    session,
                    &mut request,
                    State::Failed,
                    Some("account_removed"),
                    now,
                )?;
            }
        }
        Ok(())
    }

    pub(super) async fn rekey(&self, asked: &Asked) -> Result<Value> {
        let name = asked.need("account")?;
        let _changing = self.0.changing.lock().await;
        let account = self.0.store.read(|session| session.account(name))?;
        let connector = Arc::clone(self.connector(&account.kind)?);
        let keys = self.keys_for(connector.keys(), asked)?;
        let person = account.profile["person"].as_str().unwrap_or_default();
        let signed_in = connector.sign_in(&keys, person).await?;
        if signed_in.identity != account.identity {
            return Err(GateError::AccountDiffers);
        }
        let service = {
            let memory = self.memory(&account.connection);
            let mut keys = keys.clone();
            self.add_given_keys(&account, connector.as_ref(), &mut keys)?;
            connector.open(name, &account.profile, keys, memory)?
        };
        let now = self.now();
        for (key, value) in &keys.0 {
            self.0.vault.put(&key_name(&account, key), value, now)?;
        }
        let names: Vec<&String> = keys.0.keys().collect();
        let account = self.0.store.write(|session| {
            session.record(
                now,
                "keys_replaced",
                None,
                &json!({ "account": name, "keys": names }),
            )?;
            session.notify(
                None,
                &format!("The keys of the account {name} were replaced."),
                None,
                &random(),
            )?;
            session.account(name)
        })?;
        self.go_live(&account, service);
        // Those under an old name are when Gate starts again, if not now.
        let _ = self.drop_stray_keys();
        self.0.posts.notify_one();
        Ok(json!({ "account": { "name": name, "signed_in": account.shows } }))
    }

    /// Gives an account more keys, if it is still the one they were asked for.
    /// The caller holds `changing`.
    pub(super) fn add_keys(
        &self,
        name: &str,
        connection: &str,
        connector: &dyn Connector,
        more: &Keys,
    ) -> Result<Value> {
        let account = self.0.store.read(|session| session.account(name))?;
        if account.connection != connection {
            return Err(GateError::UnknownAccount);
        }
        let mut keys = self
            .kept_keys(&account, connector)?
            .ok_or(GateError::UnknownAccount)?;
        keys.0.extend(more.0.clone());
        let memory = self.memory(&account.connection);
        let service = connector.open(name, &account.profile, keys, memory)?;
        let now = self.now();
        for (key, value) in &more.0 {
            self.0.vault.put(&key_name(&account, key), value, now)?;
        }
        let names: Vec<&String> = more.0.keys().collect();
        self.0.store.write(|session| {
            let entry = json!({ "account": name, "keys": names });
            session.record(now, "keys_added", None, &entry)
        })?;
        self.go_live(&account, service);
        Ok(json!({ "account": { "name": name, "signed_in": account.shows } }))
    }

    pub(super) async fn disconnect(&self, asked: &Asked) -> Result<Value> {
        let name = asked.need("account")?;
        let _changing = self.0.changing.lock().await;
        let account = self.0.store.read(|session| session.account(name))?;
        let text = format!("The account {name} was removed from Gate.");
        let told = match self.live(name) {
            // The last chance to say so.
            Ok(live) => part_with(&live, &text).await,
            Err(_) => false,
        };
        let now = self.now();
        self.0.store.write(|session| {
            self.end_connection(session, &account, now)?;
            session.record(
                now,
                "account_removed",
                None,
                &json!({ "account": name, "person_told": told }),
            )?;
            if !told {
                session.notify(None, &text, None, &random())?;
            }
            Ok(())
        })?;
        self.leave(name);
        self.drop_stray_keys()?;
        self.0.posts.notify_one();
        Ok(json!({ "removed": name }))
    }
}

/// Says something in a conversation Gate leaves, and whether that was
/// possible. A service that does not answer keeps nobody from leaving it.
async fn part_with(live: &Live, text: &str) -> bool {
    let Some(person) = live.service.person() else {
        return false;
    };
    let note = text.into();
    let telling = person.tell(&note, None, &live.connection);
    matches!(
        tokio::time::timeout(Duration::from_secs(10), telling).await,
        Ok(Ok(_))
    )
}

pub(super) fn check_name(name: &str) -> Result<()> {
    let plain = name.len() <= 32
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    plain.then_some(()).ok_or_else(|| {
        GateError::malformed("an account's name is up to 32 lower-case letters, digits and -")
    })
}

const GREETING: &str = "Akasha Gate is connected to this workspace. \
    What you write to me here from now on is for your secretary.";
