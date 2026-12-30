use akasha_gate_core as core;
use akasha_gate_vault::keys::{Given, KeyStore, keychain};
use core::{
    Account, AccountId, Asker, CallId, CallView, CaughtUp, Entry, Event, EventId, EventMark,
    Filter, Hook, LedgerFilter, ReceiverName, Request, RunId, RunToken, State, Status, Subject,
    Tool,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::{MasterKey, Result, Target, services};

/// What a Gate is started with.
pub struct Settings {
    /// Gate's own folder. Its `config.toml` is read once, at the start.
    pub dir: PathBuf,
    pub key: KeySource,
    /// [`connectors`] gives all there are.
    pub connectors: Vec<Connector>,
    /// Asked in this order, after the programs `config.toml` names.
    pub hooks: Vec<Arc<dyn Hook>>,
    /// Whoever gets what arrives. A new name gets what arrives from then on,
    /// and one that was given once goes on being kept for.
    pub receivers: Vec<ReceiverName>,
}

/// Where the key comes from that opens the vault.
#[derive(Debug)]
pub enum KeySource {
    /// The keychain of the system, which may ask the person first.
    Keychain,
    Given(MasterKey),
}

/// The code for one kind of service.
#[derive(Clone)]
pub struct Connector(Arc<dyn akasha_gate_connector::service::Connector>);

impl Connector {
    pub fn service(&self) -> &str {
        self.0.kind()
    }
}

impl std::fmt::Debug for Connector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Connector").field(&self.service()).finish()
    }
}

/// Everything Gate has code for.
pub fn connectors() -> Vec<Connector> {
    services::connectors().into_iter().map(Connector).collect()
}

/// A running Gate. Every method can be used from any runtime or thread.
#[derive(Clone)]
pub struct Gate(core::Gate);

impl Gate {
    /// Carries over what an earlier version kept, opens the vault, connects the
    /// accounts and goes on with what is open. It can wait for the person, whom
    /// the system may ask for the key. A service that is out of reach does not
    /// make it fail.
    ///
    /// It opens no entrance: the command `akasha-gate` does not reach it.
    ///
    /// All its work is done in the runtime this is called in, which has to be
    /// a multi-threaded one. It goes on until [`Gate::stop`] or the end of that
    /// runtime, whether or not anybody holds the `Gate`.
    pub async fn start(settings: Settings) -> Result<Self> {
        let keys: Box<dyn KeyStore> = match settings.key {
            KeySource::Keychain => keychain(&settings.dir)?,
            KeySource::Given(key) => Box::new(Given(key)),
        };
        let connectors = settings.connectors.into_iter().map(|one| one.0).collect();
        let gate = core::Gate::start(core::Settings {
            hooks: settings.hooks,
            receivers: settings.receivers,
            ..core::Settings::new(settings.dir, keys, connectors)
        })
        .await?;
        Ok(Self(gate))
    }

    /// Takes nothing new, lets what is being sent finish for at most ten
    /// seconds, and leaves everything else as it is kept.
    pub async fn stop(&self) {
        self.0.stop().await;
    }

    /// How Gate stands. It can be asked after a stop as well.
    pub fn status(&self) -> Status {
        self.0.status()
    }

    /// Who the program is that runs Gate within itself.
    pub fn akasha(&self) -> Asker {
        self.0.akasha()
    }

    /// Asks for something to be done or read, and waits at most `patience` for
    /// what comes of it. Whoever stops waiting before learns of the end by an
    /// event of the kind `outcome`.
    ///
    /// The same asked again under the same key, or while the first is still
    /// open, is the first. Another call under a key that was used is refused.
    pub async fn call(&self, asker: &Asker, request: Request, patience: Duration) -> Result<State> {
        self.0.call(asker, request, patience).await
    }

    pub fn call_state(&self, asker: &Asker, id: CallId) -> Result<CallView> {
        self.0.call_state(asker, id)
    }

    /// The calls whoever asks may see, latest first.
    pub fn calls(&self, asker: &Asker, filter: Filter) -> Result<Vec<CallView>> {
        self.0.calls(asker, filter)
    }

    /// Takes a call back that is still before the hooks. False where it is too
    /// late for that.
    pub async fn withdraw(&self, asker: &Asker, id: CallId) -> Result<bool> {
        self.0.withdraw(asker, id).await
    }

    /// The oldest events `who` has not confirmed, once there are some or `wait`
    /// is over. One can come twice, and has the same id then.
    pub async fn events(
        &self,
        who: &ReceiverName,
        limit: usize,
        wait: Duration,
    ) -> Result<Vec<Event>> {
        self.0.events(who, limit, wait).await
    }

    /// Notes that `who` has these for good. Returns those it was never offered
    /// or had confirmed before.
    pub fn confirm(&self, who: &ReceiverName, ids: &[EventId]) -> Result<Vec<EventId>> {
        self.0.confirm(who, ids)
    }

    /// Waits until `who` has confirmed every event up to `mark` that it could,
    /// and names those that were not let through yet.
    pub async fn caught_up(&self, who: &ReceiverName, mark: EventMark) -> Result<CaughtUp> {
        self.0.caught_up(who, mark).await
    }

    /// Lets a run in, for one piece of work and at most a day.
    pub fn open_run(&self, subject: Subject) -> Result<(RunId, RunToken)> {
        self.0.open_run(subject)
    }

    /// Ends what the run's token is good for. Its calls go on. False where it
    /// had ended before.
    pub fn close_run(&self, id: &RunId) -> Result<bool> {
        self.0.close_run(id)
    }

    pub fn accounts(&self) -> Vec<Account> {
        self.0.accounts()
    }

    /// What a name stands for at the service, as a call would find it.
    pub async fn target(&self, account: &AccountId, name: &str) -> Result<Option<Target>> {
        self.0.target(account, name).await
    }

    pub fn tools(&self, account: &AccountId) -> Result<Vec<Tool>> {
        self.0.tools(account)
    }

    /// What happened, the latest of it and oldest first, and whether there is
    /// more before.
    pub fn ledger(&self, filter: LedgerFilter) -> Result<(Vec<Entry>, bool)> {
        self.0.ledger(filter)
    }
}

#[cfg(test)]
mod tests;
