//! Connecting an account with the person's leave given at the service, so
//! that they handle no key but a short-lived one.
//!
//! What a setup needs is held in memory alone, and goes with it.

use super::Gate;
use super::accounts::{check_name, exactly};
use crate::connecting::NewAccount;
use crate::store::Account;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Connector, Guide, Keys, Setup};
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
    New { replace: bool },
    /// The account of this connection, which goes on with the new keys.
    Same(String),
}

pub(super) fn digest(state: &str) -> [u8; 32] {
    Sha256::digest(state.as_bytes()).into()
}

pub(crate) struct Allowing {
    /// Where the person allows it.
    pub link: String,
    pub until: Timestamp,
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
        let connector = Arc::clone(self.connector(&new.service)?);
        let place = Place::New {
            replace: new.replace,
        };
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
        let connector = Arc::clone(self.connector(&account.kind)?);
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
        let until = self.now() + LASTS;
        let open = Open {
            state: digest(&state),
            until,
            connector: Arc::clone(&connector),
            setup: begun.setup,
            place,
        };
        if let Some(before) = setups.insert(name.into(), open) {
            self.end_setup(name, before, "replaced").await;
        }
        Ok(Allowing {
            link: begun.link,
            until,
        })
    }

    /// Connects the account with the code the browser came back with. Nothing
    /// where it came back without one, because the person refused.
    pub(crate) async fn finish_setup(
        &self,
        state: &str,
        code: Option<&str>,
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
        let Some(code) = code else {
            self.end_setup(&name, open, "refused").await;
            return Ok(None);
        };
        let connected = async {
            let connector = open.connector.as_ref();
            let same = self.check_place(&name, connector, &open.place)?;
            let (keys, person) = open.setup.finish(code).await?;
            match same {
                Some(account) => self.go_on_with(&account, connector, keys, &person).await,
                None => self.join(&name, connector, keys, &person).await,
            }
        }
        .await;
        if let Err(error) = &connected {
            self.end_setup(&name, open, error.code()).await;
        }
        connected.map(Some)
    }

    /// The account that goes on, where the setup is for one there is.
    fn check_place(
        &self,
        name: &str,
        connector: &dyn Connector,
        place: &Place,
    ) -> Result<Option<Account>> {
        match place {
            Place::New { replace } => {
                self.check_vacant(name, connector, *replace)?;
                Ok(None)
            }
            Place::Same(connection) => self.kept(|one| one.connection == *connection).map(Some),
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
