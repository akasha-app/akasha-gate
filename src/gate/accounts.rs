//! Accounts, their keys and the connections they hold.

use super::arriving::Hearing;
use super::{Gate, random};
use crate::entrance::{Entrance, Role};
use crate::error::{GateError, Result};
use crate::operation::Asked;
use crate::request::State;
use crate::service::{Connector, Keys, Place, Service};
use crate::store::Account;
use serde_json::{Value, json};
use std::sync::{Arc, PoisonError};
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

fn key_name(account: &str, key: &str) -> String {
    format!("{account}:{key}")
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

    pub(super) fn open_accounts(&self) -> Result<()> {
        let accounts = self.0.store.read(|session| session.accounts())?;
        // A key without an account is left when Gate stopped while connecting.
        for name in self.0.vault.list()?.into_keys() {
            let of = name.split_once(':').map_or("", |(account, _)| account);
            if !accounts.iter().any(|account| account.name == of) {
                self.0.vault.delete(&name)?;
            }
        }
        for account in accounts {
            let connector = self.connector(&account.kind)?;
            // The vault stays behind when `data` moves to another computer.
            // The person can only hand the keys over again to a Gate that runs.
            let Some(keys) = self.kept_keys(&account.name, connector.as_ref())? else {
                continue;
            };
            let service = connector.open(&account.name, &account.profile, keys)?;
            self.go_live(&account, service);
        }
        Ok(())
    }

    /// The keys of an account, when the vault has all of them.
    pub(super) fn kept_keys(
        &self,
        account: &str,
        connector: &dyn Connector,
    ) -> Result<Option<Keys>> {
        let mut keys = Keys::default();
        for key in connector.keys() {
            let Some(value) = self.0.vault.reveal(&key_name(account, key))? else {
                return Ok(None);
            };
            keys.0.insert((*key).into(), value);
        }
        Ok(Some(keys))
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
        self.check_vacant(name, connector.as_ref())?;
        let person = asked.text("person").unwrap_or_default();
        self.join(name, connector.as_ref(), keys, person).await
    }

    /// Whether an account of this name and kind can be added.
    pub(super) fn check_vacant(&self, name: &str, connector: &dyn Connector) -> Result<()> {
        let accounts = self.0.store.read(|session| session.accounts())?;
        if accounts.iter().any(|account| account.name == name) {
            return Err(GateError::AccountExists);
        }
        if !connector.many() && accounts.iter().any(|one| one.kind == connector.kind()) {
            return Err(GateError::OneAccountOnly);
        }
        Ok(())
    }

    /// Adds the account. The caller holds `changing` and knows that the name
    /// is vacant.
    pub(super) async fn join(
        &self,
        name: &str,
        connector: &dyn Connector,
        keys: Keys,
        person: &str,
    ) -> Result<Value> {
        let signed_in = connector.sign_in(&keys, person).await?;
        let service = connector.open(name, &signed_in.profile, keys.clone())?;
        let caught_up = match service.person() {
            // What the person says from here on is for the secretary.
            Some(person) => Some(person.tell(&GREETING.into(), None, &random()).await?),
            None => None,
        };
        let now = self.now();
        let account = Account {
            name: name.into(),
            kind: connector.kind().into(),
            connection: random(),
            identity: signed_in.identity,
            profile: signed_in.profile,
            shows: signed_in.shows,
            connected: now,
            caught_up,
            heard: None,
        };
        for (key, value) in &keys.0 {
            self.0.vault.put(&key_name(name, key), value, now)?;
        }
        self.0.store.write(|session| {
            session.save_account(&account)?;
            session.record(
                now,
                "account_connected",
                None,
                &json!({ "account": name, "kind": account.kind, "signed_in": account.shows }),
            )
        })?;
        self.go_live(&account, service);
        Ok(json!({ "account": { "name": name, "signed_in": account.shows } }))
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
        let service = connector.open(name, &account.profile, keys.clone())?;
        let now = self.now();
        for (key, value) in &keys.0 {
            self.0.vault.put(&key_name(name, key), value, now)?;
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
        self.0.posts.notify_one();
        Ok(json!({ "account": { "name": name, "signed_in": account.shows } }))
    }

    pub(super) async fn disconnect(&self, asked: &Asked) -> Result<Value> {
        let name = asked.need("account")?;
        let _changing = self.0.changing.lock().await;
        let account = self.0.store.read(|session| session.account(name))?;
        let text = format!("The account {name} was removed from Gate.");
        let mut told = false;
        if let Ok(live) = self.live(name)
            && let Some(person) = live.service.person()
        {
            // The last chance to say so; a service that does not answer must
            // not keep the person from removing it.
            let note = text.as_str().into();
            let telling = person.tell(&note, None, &account.connection);
            told = matches!(
                tokio::time::timeout(Duration::from_secs(10), telling).await,
                Ok(Ok(_))
            );
        }
        let now = self.now();
        self.0.store.write(|session| {
            session.remove_account(&account)?;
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
        for key in self.0.vault.list()?.into_keys() {
            if key.split_once(':').is_some_and(|(of, _)| of == name) {
                self.0.vault.delete(&key)?;
            }
        }
        self.0.posts.notify_one();
        Ok(json!({ "removed": name }))
    }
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
