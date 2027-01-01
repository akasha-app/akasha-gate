//! Keys the person hands to Gate itself, from a page of another program that is
//! not to see them.
//!
//! A ticket is held in memory alone, and only as a digest.

use super::setting_up::{Allowing, LASTS, digest};
use super::{Gate, lock};
use crate::connecting::{Came, Confirmed, NewAccount, Redeemed, SignInAnswer, Ticket, Wanted};
use crate::names::AccountId;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::Connector;
use jiff::Timestamp;
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) struct Issued {
    secret: [u8; 32],
    until: Timestamp,
    wanted: Wanted,
    back: String,
}

impl Gate {
    /// Lets somebody hand in, once and for a quarter of an hour, the keys this
    /// takes.
    pub fn issue(&self, wanted: Wanted, back: String, _by: Confirmed) -> Result<Ticket> {
        self.running()?;
        let fields = match &wanted {
            Wanted::SignIn(new) => {
                let connector = self.check_new(new)?;
                self.guide(connector.as_ref())?.keys()
            }
            Wanted::Keys(new) => self.check_new(new)?.keys(),
            Wanted::SignInAgain(id) => {
                let account = self.kept(|account| is(account, id))?;
                let connector = self.connector_of(&account)?;
                self.guide_again(connector.as_ref())?.keys()
            }
            Wanted::Rekey(id) => {
                let account = self.kept(|account| is(account, id))?;
                self.connector_of(&account)?.keys()
            }
        };
        let secret = crate::random::<32>();
        let now = self.now();
        let until = now + LASTS;
        let mut tickets = lock(&self.0.tickets);
        tickets.retain(|ticket| now < ticket.until);
        tickets.push(Issued {
            secret: digest(&secret),
            until,
            wanted,
            back,
        });
        Ok(Ticket {
            secret,
            fields: fields.iter().map(|field| (*field).into()).collect(),
            until,
        })
    }

    /// Whether a ticket is good for something, which it stays by this.
    pub fn is_issued(&self, secret: &str) -> bool {
        let (secret, now) = (digest(secret), self.now());
        lock(&self.0.tickets)
            .iter()
            .any(|ticket| ticket.secret == secret && now < ticket.until)
    }

    /// Uses a ticket up, whatever comes of it. Fails only where there is none.
    /// It is brought to its end also when nobody waits for that any more.
    pub async fn redeem(&self, secret: &str, fields: Vec<(String, String)>) -> Result<Redeemed> {
        self.running()?;
        let Issued { wanted, back, .. } = {
            let (secret, now) = (digest(secret), self.now());
            let mut tickets = lock(&self.0.tickets);
            tickets.retain(|ticket| now < ticket.until);
            let at = tickets.iter().position(|ticket| ticket.secret == secret);
            tickets.swap_remove(at.ok_or(GateError::UnknownSetup)?)
        };
        let (gate, to) = (self.clone(), back.clone());
        let came = self
            .see_through(async move {
                let mut given = BTreeMap::new();
                for (name, value) in fields {
                    if given.insert(name, value).is_some() {
                        return Err(GateError::malformed("a key is given twice"));
                    }
                }
                Ok(match wanted {
                    Wanted::SignIn(new) => came_of(gate.set_up(&new, &given, &to).await?),
                    Wanted::SignInAgain(id) => {
                        let of = |account: &_| is(account, &id);
                        came_of(gate.set_up_again(of, &given, &to).await?)
                    }
                    Wanted::Keys(new) => {
                        Came::Connected(gate.connect(&new, &given).await?.connection.into())
                    }
                    Wanted::Rekey(id) => {
                        let of = |account: &_| is(account, &id);
                        Came::Connected(gate.rekey(of, &given).await?.connection.into())
                    }
                })
            })
            .await;
        Ok(Redeemed { back, came })
    }

    /// Goes on with a sign-in once the browser is back from the service.
    /// Nothing where the person refused it there.
    pub async fn finish_sign_in(
        &self,
        state: &str,
        answer: SignInAnswer,
    ) -> Result<Option<AccountId>> {
        let (gate, state) = (self.clone(), state.to_owned());
        self.see_through(async move {
            let account = gate.finish_setup(&state, answer.returned()).await?;
            Ok(account.map(|account| account.connection.into()))
        })
        .await
    }

    /// Removes an account with its keys, and ends its calls that were not sent
    /// yet. False where there is none any more.
    pub async fn disconnect(&self, account: &AccountId, _by: Confirmed) -> Result<bool> {
        let (gate, id) = (self.clone(), account.clone());
        self.see_through(async move {
            match gate.remove(|account| is(account, &id)).await {
                Err(GateError::UnknownAccount) => Ok(false),
                removed => removed.map(|()| true),
            }
        })
        .await
    }

    /// Does something that must not be left half done when whoever asked for it
    /// goes away.
    pub(super) async fn see_through<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        let (done, is_done) = tokio::sync::oneshot::channel();
        self.work("connecting", async move {
            let _ = done.send(work.await);
        });
        is_done.await.unwrap_or(Err(GateError::NotRunning))
    }

    fn check_new(&self, new: &NewAccount) -> Result<Arc<dyn Connector>> {
        super::accounts::check_name(&new.name)?;
        let connector = self.connector_with(&new.service, new.description.as_ref())?;
        self.check_vacant(&new.name, connector.as_ref(), new.replace)?;
        Ok(connector)
    }
}

fn came_of(allowing: Allowing) -> Came {
    match allowing {
        Allowing::At { link, .. } => Came::AllowAt(link),
        Allowing::NotNeeded(account) => Came::Connected(account.connection.into()),
    }
}

fn is(account: &crate::store::Account, id: &AccountId) -> bool {
    account.connection == id.as_str()
}
