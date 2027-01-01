//! Accounts, their keys and the connections they hold.

use super::Gate;
use super::arriving::Hearing;
use crate::account::{self, Tool};
use crate::connecting::{Confirmed, NewAccount};
use crate::names::{AccountId, Code};
use crate::offer::{self, Offered};
use crate::request::Stage;
use crate::store::{Account, Session};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{
    Connector, Keys, Memory, Place, Service, SignedInAs, Target, Task,
};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError, Weak};
use tokio::sync::watch;

/// An account that is signed in.
#[derive(Clone)]
pub(super) struct Live {
    pub connection: String,
    pub kind: String,
    pub service: Arc<dyn Service>,
    pub hearing: Arc<Hearing>,
    /// Says that another connection took its place, or none.
    left: Arc<watch::Sender<bool>>,
}

impl Live {
    /// The tools there are now of the account of this name.
    pub fn offered(&self, account: &str) -> Vec<Offered> {
        offer::of(account, &self.connection, &self.kind, self.service.as_ref())
    }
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

    fn renew(&self, key: &str, from: &str, to: &str) -> Result<()> {
        let gate = self.gate()?;
        // Once Gate has let go of its folder, the next one can be at work there.
        let ours = super::lock(&gate.0.lock);
        if ours.is_none() {
            return Err(GateError::NotRunning);
        }
        let account = gate.kept(|account| account.connection == self.connection)?;
        let vault = &gate.0.vault;
        match vault.exchange(&key_name(&account, key), from, to, gate.now())? {
            true => Ok(()),
            false => Err(GateError::UnknownAccount),
        }
    }

    fn see_through(&self, work: Task<'static, ()>) -> Result<()> {
        let gate = self.gate()?;
        let finishing = gate.not_to_be_cut_off();
        // Whoever stops Gate says so before it looks whom to wait for.
        gate.running()?;
        gate.0.runtime.spawn(async move {
            work.await;
            drop(finishing);
        });
        Ok(())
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

    /// The account of this id, unless it rests or waits for its keys.
    fn live_by(&self, id: &AccountId) -> Result<(String, Live)> {
        self.0
            .live
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(_, live)| live.connection == id.as_str())
            .map(|(name, live)| (name.clone(), live.clone()))
            .ok_or(GateError::UnknownAccount)
    }

    pub(super) fn is_with_person(&self, place: &Place) -> bool {
        self.live(&place.account)
            .is_ok_and(|live| live.service.direct() == Some(place.channel.as_str()))
    }

    pub(super) fn connector(&self, kind: &str) -> Result<&Arc<dyn Connector>> {
        self.0
            .connectors
            .iter()
            .find(|connector| connector.kind() == kind)
            .ok_or_else(|| GateError::malformed("Gate has no code for this kind of service"))
    }

    /// The code for an account of this kind, as its description has it.
    pub(super) fn connector_with(
        &self,
        kind: &str,
        description: Option<&Value>,
    ) -> Result<Arc<dyn Connector>> {
        let connector = self.connector(kind)?;
        match description {
            Some(description) => connector.described(description),
            None if connector.takes_description() => Err(GateError::malformed(
                "this kind of service needs a description",
            )),
            None => Ok(Arc::clone(connector)),
        }
    }

    pub(super) fn connector_of(&self, account: &Account) -> Result<Arc<dyn Connector>> {
        self.connector_with(&account.kind, account.description.as_ref())
    }

    fn memory(&self, connection: &str) -> Arc<dyn Memory> {
        Arc::new(Remembered {
            gate: Arc::downgrade(&self.0),
            connection: connection.into(),
        })
    }

    /// The accounts whose service this Gate has no code for. They rest until
    /// one that has it runs again, or the person removes them.
    pub(super) fn resting_in(&self, session: &Session) -> Result<Vec<Account>> {
        let mut accounts = session.accounts()?;
        accounts.retain(|account| self.connector_of(account).is_err());
        Ok(accounts)
    }

    pub(super) fn open_accounts(&self) -> Result<()> {
        let accounts = self.0.store.read(|session| session.accounts())?;
        // Some are left when Gate stopped while connecting.
        self.drop_stray_keys()?;
        let mut opened = Vec::new();
        for account in accounts {
            let Ok(connector) = self.connector_of(&account) else {
                continue;
            };
            // The vault stays behind when `data` moves to another computer.
            // The person can only hand the keys over again to a Gate that runs.
            let Some(keys) = self.kept_keys(&account, connector.as_ref())? else {
                continue;
            };
            let service = {
                let memory = self.memory(&account.connection);
                connector.open(&account.name, &account.profile, keys, memory)?
            };
            offer::check(&account.name, service.as_ref())?;
            opened.push((account, service));
        }
        // Only now, since what fails before leaves nothing at work.
        for (account, service) in opened {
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
        Ok(Some(keys))
    }

    fn go_live(&self, account: &Account, service: Arc<dyn Service>) {
        let hearing = Arc::new(Hearing::new(self, account));
        let left = Arc::new(watch::Sender::new(false));
        let listening = Arc::clone(&service)
            .listen(Arc::clone(&hearing) as Arc<dyn akasha_gate_connector::service::Ear>);
        if let Some(listening) = listening {
            let mut left = left.subscribe();
            self.work("listening", async move {
                tokio::select! {
                    () = listening => {}
                    _ = left.wait_for(|left| *left) => {}
                }
            });
        }
        let live = Live {
            connection: account.connection.clone(),
            kind: account.kind.clone(),
            service,
            hearing,
            left,
        };
        let before = self
            .0
            .live
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account.name.clone(), live);
        if let Some(before) = before {
            before.left.send_replace(true);
        }
    }

    fn leave(&self, account: &str) {
        let before = self
            .0
            .live
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(account);
        if let Some(before) = before {
            before.left.send_replace(true);
        }
    }

    pub(super) fn close_accounts(&self) {
        let live =
            std::mem::take(&mut *self.0.live.write().unwrap_or_else(PoisonError::into_inner));
        for live in live.into_values() {
            live.left.send_replace(true);
        }
    }

    /// Everything that is connected, and behind it what was and is not any more.
    pub fn accounts(&self) -> Vec<account::Account> {
        // Read at once, so that one that ends meanwhile is in one of the two.
        let kept = self
            .0
            .store
            .read(|session| Ok((session.accounts()?, session.ended_accounts()?)));
        let (connected, ended) = kept.unwrap_or_default();
        let ended = ended.into_iter().map(|one| account::Account {
            id: one.connection.into(),
            name: one.name,
            service: one.kind,
            signed_in: SignedInAs::default(),
            listening: false,
            tells_news: false,
            trouble: None,
            reading: None,
            description: None,
            ended: Some(one.ended),
        });
        self.shown(connected).chain(ended).collect()
    }

    /// Everything that is connected, and what keeps one of them from working.
    pub(crate) fn connected(&self) -> Vec<account::Account> {
        let kept = self.0.store.read(|session| session.accounts());
        self.shown(kept.unwrap_or_default()).collect()
    }

    fn shown(&self, accounts: Vec<Account>) -> impl Iterator<Item = account::Account> {
        accounts.into_iter().map(|account| {
            let live = self.live(&account.name).ok();
            let connector = self.connector_of(&account).ok();
            let trouble = match (&connector, &live) {
                (None, _) => Some("service_unsupported"),
                (Some(_), None) => Some("keys_missing"),
                (Some(_), Some(live)) => live.service.trouble(),
            };
            account::Account {
                id: account.connection.into(),
                name: account.name,
                service: account.kind,
                signed_in: serde_json::from_value(account.shows).unwrap_or_default(),
                tells_news: live.as_ref().is_some_and(|live| live.service.tells_news()),
                listening: live.is_some_and(|live| live.hearing.is_on()),
                trouble: trouble.map(Code::bare),
                description: account.description,
                reading: connector.and_then(|connector| Some(connector.reading()?.into())),
                ended: None,
            }
        })
    }

    /// The places calls went to, without asking the service. The latest comes
    /// first, and each has the name it had then.
    pub fn places(&self, account: &AccountId) -> Result<Vec<Target>> {
        self.running()?;
        self.0.store.read(|session| {
            let mut accounts = session.accounts()?.into_iter();
            if !accounts.any(|one| one.connection == account.as_str()) {
                return Err(GateError::UnknownAccount);
            }
            let places = session.places(account.as_str())?.into_iter();
            Ok(places
                .map(|one| Target {
                    thread: None,
                    ..one
                })
                .collect())
        })
    }

    /// What a name stands for at the service, as a call would find it.
    pub async fn target(&self, account: &AccountId, name: &str) -> Result<Option<Target>> {
        let (_, live) = self.live_by(account)?;
        let name = name.to_owned();
        self.over(async move {
            match live.service.target(&name).await {
                Err(GateError::UnknownTarget) => Ok(None),
                target => target.map(Some),
            }
        })
        .await
    }

    /// The tools an account has now.
    pub fn tools(&self, account: &AccountId) -> Result<Vec<Tool>> {
        self.running()?;
        let (name, live) = self.live_by(account)?;
        let offered = live.offered(&name).into_iter();
        Ok(offered.map(|one| one.tool).collect())
    }

    /// Every tool there is, account by account.
    pub(super) fn all_offered(&self) -> Result<Vec<Offered>> {
        self.running()?;
        let live = self.0.live.read().unwrap_or_else(PoisonError::into_inner);
        Ok(live
            .iter()
            .flat_map(|(name, live)| live.offered(name))
            .collect())
    }

    pub(crate) async fn connect(
        &self,
        new: &NewAccount,
        given: &BTreeMap<String, String>,
    ) -> Result<Account> {
        check_name(&new.name)?;
        let connector = self.connector_with(&new.service, new.description.as_ref())?;
        let keys = exactly(connector.keys(), given)?;
        let _changing = self.0.changing.lock().await;
        self.check_vacant(&new.name, connector.as_ref(), new.replace)?;
        let person = new.person.as_deref().unwrap_or_default();
        self.join(new, connector.as_ref(), keys, person).await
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
        new: &NewAccount,
        connector: &dyn Connector,
        keys: Keys,
        person: &str,
    ) -> Result<Account> {
        let name = new.name.as_str();
        let signed_in = connector.sign_in(&keys, person).await?;
        let connection = crate::random::<10>();
        let service = {
            let memory = self.memory(&connection);
            connector.open(name, &signed_in.profile, keys.clone(), memory)?
        };
        let now = self.now();
        let account = Account {
            name: name.into(),
            kind: connector.kind().into(),
            connection,
            identity: signed_in.identity,
            description: new.description.clone(),
            profile: signed_in.profile,
            shows: signed_in.shows,
            connected: now,
            caught_up: signed_in.position,
            heard: None,
        };
        offer::check(name, service.as_ref())?;
        let kept = keys
            .0
            .iter()
            .try_for_each(|(key, value)| self.0.vault.put(&key_name(&account, key), value, now))
            .and_then(|()| {
                self.0.store.write(|session| {
                    let accounts = session.accounts()?;
                    if let Some(old) = accounts.iter().find(|one| one.name == name) {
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
        Ok(account)
    }

    /// Takes the account out, and ends what was asked for over it.
    fn end_connection(&self, session: &Session, account: &Account, now: Timestamp) -> Result<()> {
        session.end_account(account, now)?;
        for mut ai in session.ais()? {
            if ai.is_shown_any_of(&account.connection) {
                let gone = account.connection.as_str();
                ai.shown.retain(|one| one.account.as_str() != gone);
                session.save_ai(&ai)?;
            }
        }
        for mut call in session.open_calls()? {
            if call.account.id.as_str() == account.connection && call.stage == Stage::Asking {
                call.code = Some("account_removed".into());
                self.change(session, &mut call, Stage::Failed, now)?;
            }
        }
        Ok(())
    }

    /// Gives the account new keys that `of` tells from the others.
    pub(crate) async fn rekey(
        &self,
        of: impl Fn(&Account) -> bool,
        given: &BTreeMap<String, String>,
    ) -> Result<Account> {
        let _changing = self.0.changing.lock().await;
        let account = self.kept(of)?;
        let connector = self.connector_of(&account)?;
        let keys = exactly(connector.keys(), given)?;
        let person = account.profile["person"].as_str().unwrap_or_default();
        self.go_on_with(&account, connector.as_ref(), keys, person)
            .await
    }

    /// Gives the account these keys, where they are for the same one at the
    /// service. The caller holds `changing`.
    pub(super) async fn go_on_with(
        &self,
        account: &Account,
        connector: &dyn Connector,
        keys: Keys,
        person: &str,
    ) -> Result<Account> {
        let name = account.name.as_str();
        let signed_in = connector.sign_in(&keys, person).await?;
        if signed_in.identity != account.identity {
            return Err(GateError::AccountDiffers);
        }
        let service = {
            let memory = self.memory(&account.connection);
            connector.open(name, &signed_in.profile, keys.clone(), memory)?
        };
        offer::check(name, service.as_ref())?;
        let now = self.now();
        for (key, value) in &keys.0 {
            self.0.vault.put(&key_name(account, key), value, now)?;
        }
        let names: Vec<&String> = keys.0.keys().collect();
        let account = self.0.store.write(|session| {
            session.record(
                now,
                "keys_replaced",
                None,
                &json!({ "account": name, "keys": names }),
            )?;
            let mut account = session.account(name)?;
            account.profile = signed_in.profile;
            account.shows = signed_in.shows;
            session.save_account(&account)?;
            Ok(account)
        })?;
        self.go_live(&account, service);
        // Those under an old name are when Gate starts again, if not now.
        let _ = self.drop_stray_keys();
        Ok(account)
    }

    /// Gives an account whose kind takes one another description. What the
    /// service is stays: one that is elsewhere is another account.
    pub async fn describe(
        &self,
        account: &AccountId,
        description: Value,
        _by: Confirmed,
    ) -> Result<()> {
        let (gate, id) = (self.clone(), account.clone());
        self.see_through(async move { gate.describe_anew(&id, &description).await })
            .await
    }

    async fn describe_anew(&self, account: &AccountId, description: &Value) -> Result<()> {
        let _changing = self.0.changing.lock().await;
        let account = self.kept(|one| one.connection == account.as_str())?;
        let connector = self.connector_with(&account.kind, Some(description))?;
        if connector.identity() != Some(account.identity.as_str()) {
            return Err(GateError::AccountDiffers);
        }
        let now = self.now();
        self.0.store.write(|session| {
            let mut account = session.account(&account.name)?;
            account.description = Some(description.clone());
            session.save_account(&account)?;
            let entry = json!({ "account": account.name });
            session.record(now, "account_described", None, &entry)
        })?;
        match self.live(&account.name) {
            Ok(live) => live.service.describe(description),
            // It is opened with this one.
            Err(_) => Ok(()),
        }
    }

    pub(crate) async fn remove(&self, of: impl Fn(&Account) -> bool) -> Result<()> {
        let _changing = self.0.changing.lock().await;
        let account = self.kept(of)?;
        let name = account.name.as_str();
        let now = self.now();
        self.0.store.write(|session| {
            self.end_connection(session, &account, now)?;
            session.record(now, "account_removed", None, &json!({ "account": name }))
        })?;
        self.leave(name);
        self.drop_stray_keys()
    }

    pub(super) fn kept(&self, of: impl Fn(&Account) -> bool) -> Result<Account> {
        let accounts = self.0.store.read(|session| session.accounts())?;
        accounts
            .into_iter()
            .find(of)
            .ok_or(GateError::UnknownAccount)
    }
}

/// The keys of these names, where they and nothing else were given.
pub(super) fn exactly(names: &[&str], given: &BTreeMap<String, String>) -> Result<Keys> {
    let mut keys = Keys::default();
    for name in names {
        let key = given
            .get(*name)
            .map(|key| key.trim())
            .filter(|key| !key.is_empty())
            .ok_or_else(|| GateError::malformed(format!("keys needs `{name}`")))?;
        keys.0.insert((*name).into(), key.into());
    }
    if given.len() != keys.0.len() {
        return Err(GateError::malformed("keys holds a name this kind has not"));
    }
    Ok(keys)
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
