//! Connecting an account with the person's leave given at the service, so
//! that they handle no key but a short-lived one.
//!
//! What a setup needs is held in memory alone, and goes with it.

use super::accounts::check_name;
use super::{Gate, random};
use crate::error::{GateError, Result};
use crate::operation::Asked;
use crate::service::{Connector, Keys, Setup};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// Longer than the person needs, and too short to be found later.
const LASTS: SignedDuration = SignedDuration::from_mins(15);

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
    /// Whether the account may take the place of one of its name.
    replace: bool,
    /// The connection it adds to, where it does not make one.
    adds_to: Option<String>,
}

fn digest(state: &str) -> [u8; 32] {
    Sha256::digest(state.as_bytes()).into()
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
    pub(super) async fn set_up(&self, asked: &Asked) -> Result<Value> {
        let name = asked.need("account")?;
        check_name(name)?;
        let connector = Arc::clone(match asked.text("kind") {
            Some(kind) => self.connector(kind)?,
            None => self
                .0
                .connectors
                .iter()
                .find(|connector| connector.guide().is_some())
                .ok_or_else(no_guide)?,
        });
        let guide = connector.guide().ok_or_else(no_guide)?;
        let mut keys = self.keys_for(guide.keys(), asked)?;
        guide.check(&keys)?;
        let back = check_back(asked.need("back")?)?;
        let replace = asked.flag("replace");

        if replace && guide.adds() {
            return Err(GateError::malformed(
                "this adds to the account and does not replace it",
            ));
        }

        let _beginning = self.0.beginning.lock().await;
        let mut adds_to = None;
        {
            // Whoever is just connecting may be about to take the place.
            let _changing = self.0.changing.lock().await;
            if guide.adds() {
                let account = self.0.store.read(|session| session.account(name))?;
                if account.kind != connector.kind() {
                    return Err(GateError::malformed("the account is of another kind"));
                }
                let kept = self.kept_keys(&account, connector.as_ref())?;
                keys = kept.ok_or(GateError::UnknownAccount)?;
                adds_to = Some(account.connection);
            } else {
                self.check_vacant(name, connector.as_ref(), replace)?;
            }
        }
        self.note("setup_begun", name, connector.as_ref(), &json!({}))?;
        let state = random() + &random();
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
            connector,
            setup: begun.setup,
            replace,
            adds_to,
        };
        if let Some(before) = setups.insert(name.into(), open) {
            self.end_setup(name, before, "replaced").await;
        }
        Ok(json!({ "link": begun.link, "until": until }))
    }

    pub(super) async fn finish_setup(&self, asked: &Asked) -> Result<Value> {
        let state = digest(asked.need("state")?);
        let code = match (asked.text("code"), asked.text("refused")) {
            (Some(code), None) => Some(code),
            (None, Some(_)) => None,
            _ => return Err(GateError::malformed("give either code or refused")),
        };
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
            return Ok(json!({}));
        };
        let connected = async {
            if let Some(connection) = &open.adds_to {
                let (keys, _) = open.setup.finish(code).await?;
                return self.add_keys(&name, connection, open.connector.as_ref(), &keys);
            }
            self.check_vacant(&name, open.connector.as_ref(), open.replace)?;
            let (keys, person) = open.setup.finish(code).await?;
            self.join(&name, open.connector.as_ref(), keys, &person)
                .await
        }
        .await;
        if let Err(error) = &connected {
            self.end_setup(&name, open, error.code()).await;
        }
        connected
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
