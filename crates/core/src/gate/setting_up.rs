//! Connecting an account with the person's leave given at the service, so
//! that they handle no key but a short-lived one.
//!
//! What a setup needs is held in memory alone, and goes with it.

use super::Gate;
use super::accounts::{check_name, exactly};
use crate::connecting::NewAccount;
use crate::store::Account;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Begun, Connector, Guide, Keys, Returned, Setup};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// Longer than the person needs, and too short to be found later.
pub(super) const LASTS: SignedDuration = SignedDuration::from_mins(15);

/// How long Gate tries to take back what a setup made.
const UNDOING: Duration = Duration::from_secs(10);

/// The setups under way, by the account they are for.
pub(super) type Setups = BTreeMap<String, Open>;

pub(super) struct Open {
    /// Only the digest is compared, so that how long it takes tells nothing
    /// about the state itself.
    state: [u8; 32],
    until: Timestamp,
    connector: Arc<dyn Connector>,
    setup: Arc<dyn Setup>,
    place: Place,
}

/// What is there of the name the setup is for.
#[derive(Clone)]
enum Place {
    /// Nothing, or an account that is replaced where this says so.
    New(NewAccount),
    /// The account of this connection, which goes on with the new keys.
    Same(String),
}

pub(super) fn digest(state: &str) -> [u8; 32] {
    Sha256::digest(state.as_bytes()).into()
}

pub(crate) enum Allowing {
    /// Where the person allows it.
    At { link: String, until: Timestamp },
    /// The service asked for no leave, and the account is connected.
    NotNeeded(Box<Account>),
}

/// Where the service sends the browser with the code. Anybody on the way could
/// read it, so it stays on this computer or is encrypted.
fn check_back(back: &str) -> Result<String> {
    reqwest::Url::parse(back)
        .ok()
        .filter(|url| match url.scheme() {
            "https" => true,
            "http" => url.host_str() == Some("localhost"),
            _ => false,
        })
        .filter(|url| {
            url.username().is_empty() && url.password().is_none() && url.fragment().is_none()
        })
        .map(Into::into)
        .ok_or_else(|| {
            GateError::malformed("back must be an https address, or an http one on localhost")
        })
}

impl Gate {
    /// The kind of service that is set up where none is named.
    pub(crate) fn guided(&self) -> Result<&str> {
        let mut connectors = self.0.connectors.iter();
        let guided = connectors.find(|connector| connector.guide().is_some());
        guided.map(|one| one.kind()).ok_or_else(no_guide)
    }

    pub(super) fn guide<'a>(&self, connector: &'a dyn Connector) -> Result<&'a dyn Guide> {
        connector.guide().ok_or_else(no_guide)
    }

    /// The way to sign in again to an account of this kind.
    pub(super) fn guide_again<'a>(&self, connector: &'a dyn Connector) -> Result<&'a dyn Guide> {
        let guide = self.guide(connector)?;
        match guide.is_for_the_same() {
            true => Ok(guide),
            false => Err(GateError::malformed(
                "signing in to this kind of service makes another account; replace this one",
            )),
        }
    }

    pub(crate) async fn set_up(
        &self,
        new: &NewAccount,
        given: &BTreeMap<String, String>,
        back: &str,
    ) -> Result<Allowing> {
        check_name(&new.name)?;
        let connector = self.connector_with(&new.service, new.description.as_ref())?;
        let place = Place::New(new.clone());
        self.begin_setup(&new.name, connector, place, given, back)
            .await
    }

    /// Signs in to an account there is again.
    pub(crate) async fn set_up_again(
        &self,
        of: impl Fn(&Account) -> bool,
        given: &BTreeMap<String, String>,
        back: &str,
    ) -> Result<Allowing> {
        let account = self.kept(of)?;
        let connector = self.connector_of(&account)?;
        self.guide_again(connector.as_ref())?;
        let place = Place::Same(account.connection);
        self.begin_setup(&account.name, connector, place, given, back)
            .await
    }

    async fn begin_setup(
        &self,
        name: &str,
        connector: Arc<dyn Connector>,
        place: Place,
        given: &BTreeMap<String, String>,
        back: &str,
    ) -> Result<Allowing> {
        let guide = self.guide(connector.as_ref())?;
        let keys = exactly(guide.keys(), given)?;
        guide.check(&keys)?;
        let back = check_back(back)?;

        let _beginning = self.0.beginning.lock().await;
        {
            // Whoever is just connecting may be about to take the place.
            let _changing = self.0.changing.lock().await;
            self.check_place(name, connector.as_ref(), &place)?;
        }
        self.note("setup_begun", name, connector.as_ref(), &json!({}))?;
        let state = crate::random::<20>();
        let begun = match guide.begin(&keys, &back, &state).await {
            Ok(begun) => begun,
            Err(error) => {
                let why = json!({ "why": error.code() });
                self.note("setup_ended", name, connector.as_ref(), &why)?;
                return Err(error);
            }
        };
        let mut setups = self.0.changing.lock().await;
        let (link, setup) = match begun {
            Begun::Allow { link, setup } => (link, setup),
            Begun::Ready(keys, person) => {
                let connector = connector.as_ref();
                let connected = self.settle_in(name, connector, &place, keys, &person).await;
                match &connected {
                    Ok(_) => {
                        // It would take the place of what is connected now.
                        if let Some(before) = setups.remove(name) {
                            self.end_setup(name, before, "replaced").await;
                        }
                    }
                    Err(error) => {
                        let why = json!({ "why": error.code() });
                        self.note("setup_ended", name, connector, &why)?;
                    }
                }
                return connected.map(|account| Allowing::NotNeeded(Box::new(account)));
            }
        };
        let until = self.now() + LASTS;
        let open = Open {
            state: digest(&state),
            until,
            connector: Arc::clone(&connector),
            setup,
            place,
        };
        if let Some(before) = setups.insert(name.into(), open) {
            self.end_setup(name, before, "replaced").await;
        }
        Ok(Allowing::At { link, until })
    }

    /// Connects an account with these keys where the setup was for it. The
    /// caller holds `changing`.
    async fn settle_in(
        &self,
        name: &str,
        connector: &dyn Connector,
        place: &Place,
        keys: Keys,
        person: &str,
    ) -> Result<Account> {
        self.check_place(name, connector, place)?;
        match place {
            Place::New(new) => self.join(new, connector, keys, person).await,
            Place::Same(connection) => {
                let account = self.kept(|one| one.connection == *connection)?;
                // It can have been described anew since this began.
                let connector = self.connector_of(&account)?;
                self.go_on_with(&account, connector.as_ref(), keys, person)
                    .await
            }
        }
    }

    /// Connects the account with the code the browser came back with. Nothing
    /// where it came back without one, because the person refused.
    pub(crate) async fn finish_setup(
        &self,
        state: &str,
        returned: Option<Returned>,
    ) -> Result<Option<Account>> {
        let state = digest(state);
        let mut setups = self.0.changing.lock().await;
        let now = self.now();
        let name = setups
            .iter()
            .find(|(_, open)| open.state == state && now < open.until)
            .map(|(name, _)| name.clone())
            .ok_or(GateError::UnknownSetup)?;
        let open = setups.remove(&name).ok_or(GateError::UnknownSetup)?;
        let Some(returned) = returned else {
            self.end_setup(&name, open, "refused").await;
            return Ok(None);
        };
        let connected = async {
            let connector = open.connector.as_ref();
            self.check_place(&name, connector, &open.place)?;
            let (keys, person) = open.setup.finish(&returned).await?;
            self.settle_in(&name, connector, &open.place, keys, &person)
                .await
        }
        .await;
        if let Err(error) = &connected {
            self.end_setup(&name, open, error.code()).await;
        }
        connected.map(Some)
    }

    fn check_place(&self, name: &str, connector: &dyn Connector, place: &Place) -> Result<()> {
        match place {
            Place::New(new) => self.check_vacant(name, connector, new.replace),
            Place::Same(connection) => self.kept(|one| one.connection == *connection).map(|_| ()),
        }
    }

    pub(super) async fn end_lapsed_setups(&self) {
        // Whoever holds it is at work on the accounts, and the next look comes
        // soon.
        let Ok(mut setups) = self.0.changing.try_lock() else {
            return;
        };
        let now = self.now();
        let lapsed: Vec<String> = setups
            .iter()
            .filter(|(_, open)| open.until <= now)
            .map(|(name, _)| name.clone())
            .collect();
        for name in lapsed {
            if let Some(open) = setups.remove(&name) {
                self.end_setup(&name, open, "lapsed").await;
            }
        }
    }

    pub(super) async fn end_every_setup(&self) {
        // Whoever stops Gate does not wait for a service that does not answer.
        let end_open = || {
            tokio::time::timeout(UNDOING, async {
                let mut setups = self.0.changing.lock().await;
                for (name, open) in std::mem::take(&mut *setups) {
                    self.end_setup(&name, open, "stopped").await;
                }
            })
        };
        let _ = end_open().await;
        // One that was just beginning is open only once it has begun.
        let _ = tokio::time::timeout(UNDOING, self.0.beginning.lock()).await;
        let _ = end_open().await;
    }

    /// Takes back what the setup made at the service, unless an account came
    /// to use it or that cannot be ruled out.
    async fn end_setup(&self, name: &str, open: Open, why: &str) {
        let connector = open.connector.as_ref();
        let removed = match self.connected_keys(connector) {
            Ok(connected) => matches!(
                tokio::time::timeout(UNDOING, open.setup.undo(&connected)).await,
                Ok(Ok(true))
            ),
            Err(_) => false,
        };
        // The setup is over whether or not this can be written down.
        let _ = self.note(
            "setup_ended",
            name,
            connector,
            &json!({ "why": why, "removed": removed }),
        );
    }

    /// The keys of every account of this kind.
    fn connected_keys(&self, connector: &dyn Connector) -> Result<Vec<Keys>> {
        let accounts = self.0.store.read(|session| session.accounts())?;
        accounts
            .iter()
            .filter(|account| account.kind == connector.kind())
            .map(|account| {
                self.kept_keys(account, connector)?
                    .ok_or(GateError::UnknownAccount)
            })
            .collect()
    }

    fn note(
        &self,
        event: &str,
        account: &str,
        connector: &dyn Connector,
        more: &Value,
    ) -> Result<()> {
        let mut entry = json!({ "account": account, "kind": connector.kind() });
        for (name, value) in more.as_object().into_iter().flatten() {
            entry[name] = value.clone();
        }
        let now = self.now();
        self.0
            .store
            .write(|session| session.record(now, event, None, &entry))
    }
}

fn no_guide() -> GateError {
    GateError::malformed("Gate has no guided way for this kind of service; use connect")
}
