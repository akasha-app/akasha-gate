use akasha_gate_core as core;
use akasha_gate_vault::keys::{Given, KeyStore, keychain};
use akasha_gate_web::{Entrance, KeyForm, Origin, Redirect};
use axum::Router;
use core::{
    Account, AccountId, Ai, AiId, Asker, CallId, CallView, CaughtUp, Confirmed, Entry, Event,
    EventId, EventMark, Filter, Grant, GrantAnswer, Hook, LedgerFilter, NewAccount, ReceiverName,
    Request, RunId, RunToken, SignInAnswer, State, Status, Subject, Tool, ToolRef,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::{GateError, MasterKey, Result, Target, services};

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
    pub web: Web,
}

/// The site that [`Gate::router`] becomes a part of.
#[derive(Debug, Clone)]
pub struct Web {
    /// Where a browser finds it: an `https` origin, or an `http` one on
    /// `localhost`, such as `http://localhost:4173`.
    pub origin: String,
    /// The page of the site where the person lets an AI in, whole or from its
    /// `/` on. The browser comes there with an `id`, for [`Gate::grant_asked`].
    pub grant_page: String,
}

/// Where the key comes from that opens the vault.
#[derive(Debug)]
pub enum KeySource {
    /// The keychain of the system, which may ask the person first.
    Keychain,
    Given(MasterKey),
}

/// A way to connect an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    pub by: By,
    /// What the person types into the [`KeyForm`](crate::KeyForm).
    pub fields: Vec<String>,
    /// Whether [`NewAccount::person`] has to be said.
    pub needs_person: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// [`Gate::begin_sign_in`], with the person's leave at the service.
    SignIn,
    /// [`Gate::begin_keys`], with keys the person has.
    Keys,
}

/// The code for one kind of service.
#[derive(Clone)]
pub struct Connector(Arc<dyn akasha_gate_connector::service::Connector>);

impl Connector {
    #[cfg(feature = "testing")]
    pub(crate) fn new(connector: Arc<dyn akasha_gate_connector::service::Connector>) -> Self {
        Self(connector)
    }

    pub fn service(&self) -> &str {
        self.0.kind()
    }

    /// The ways to connect an account, the easiest for the person first. Keys are
    /// not among them where the service gives out none that last.
    pub fn ways(&self) -> Vec<Way> {
        let named = |fields: &[&str]| fields.iter().map(|one| (*one).to_owned()).collect();
        let sign_in = self.0.guide().map(|guide| Way {
            by: By::SignIn,
            fields: named(guide.keys()),
            needs_person: false,
        });
        let keys = self.0.has_lasting_keys().then(|| Way {
            by: By::Keys,
            fields: named(self.0.keys()),
            needs_person: self.0.needs_person(),
        });
        sign_in.into_iter().chain(keys).collect()
    }

    /// Whether the person gives [`NewAccount::description`] with each account:
    /// where the MCP server of a service is that Gate has no code for. It can change
    /// which fields signing in takes, so that the form has them.
    pub fn takes_description(&self) -> bool {
        self.0.takes_description()
    }

    /// Whether the person can sign in again to an account there is, by
    /// [`Gate::begin_sign_in_again`]. Otherwise each sign-in makes another one.
    pub fn is_for_the_same(&self) -> bool {
        self.0.guide().is_some_and(|guide| guide.is_for_the_same())
    }

    /// What the person makes the app from that a service wants to see before it
    /// gives out keys, as that service takes it: JSON for Slack. Signing in makes
    /// the app by itself.
    pub fn app_definition(&self) -> Option<&'static str> {
        self.0.app_definition()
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
pub struct Gate {
    centre: core::Gate,
    entrance: Entrance,
}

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
        let origin = Origin::parse(&settings.web.origin, &settings.web.grant_page)?;
        let keys: Box<dyn KeyStore> = match settings.key {
            // A test that forgot to give a key would leave an item in the
            // keychain of whoever runs it.
            KeySource::Keychain if cfg!(any(test, feature = "testing")) => {
                return Err(GateError::MasterKey(
                    "a build for tests has to be given a key",
                ));
            }
            KeySource::Keychain => keychain(&settings.dir)?,
            KeySource::Given(key) => Box::new(Given(key)),
        };
        let connectors = settings.connectors.into_iter().map(|one| one.0).collect();
        let centre = core::Gate::start(core::Settings {
            hooks: settings.hooks,
            receivers: settings.receivers,
            ..core::Settings::new(settings.dir, keys, connectors)
        })
        .await?;
        let entrance = Entrance::new(centre.clone(), origin);
        Ok(Self { centre, entrance })
    }

    #[cfg(feature = "testing")]
    pub(crate) fn centre(&self) -> &core::Gate {
        &self.centre
    }

    /// Takes nothing new, lets what is being sent finish for at most ten
    /// seconds, and leaves everything else as it is kept.
    pub async fn stop(&self) {
        self.centre.stop().await;
    }

    /// How Gate stands. It can be asked after a stop as well.
    pub fn status(&self) -> Status {
        self.centre.status()
    }

    /// Who the program is that runs Gate within itself.
    pub fn akasha(&self) -> Asker {
        self.centre.akasha()
    }

    /// Asks for something to be done or read, and waits at most `patience` for
    /// what comes of it. Whoever stops waiting before learns of the end by an
    /// event of the kind `outcome`.
    ///
    /// The same asked again under the same key, or while the first is still
    /// open, is the first. Another call under a key that was used is refused.
    pub async fn call(&self, asker: &Asker, request: Request, patience: Duration) -> Result<State> {
        self.centre.call(asker, request, patience).await
    }

    pub fn call_state(&self, asker: &Asker, id: CallId) -> Result<CallView> {
        self.centre.call_state(asker, id)
    }

    /// The calls whoever asks may see, latest first.
    pub fn calls(&self, asker: &Asker, filter: Filter) -> Result<Vec<CallView>> {
        self.centre.calls(asker, filter)
    }

    /// Takes a call back that is still before the hooks. False where it is too
    /// late for that.
    pub async fn withdraw(&self, asker: &Asker, id: CallId) -> Result<bool> {
        self.centre.withdraw(asker, id).await
    }

    /// The oldest events `who` has not confirmed, once there are some or `wait`
    /// is over. One can come twice, and has the same id then.
    pub async fn events(
        &self,
        who: &ReceiverName,
        limit: usize,
        wait: Duration,
    ) -> Result<Vec<Event>> {
        self.centre.events(who, limit, wait).await
    }

    /// Notes that `who` has these for good. Returns those it was never offered
    /// or had confirmed before.
    pub fn confirm(&self, who: &ReceiverName, ids: &[EventId]) -> Result<Vec<EventId>> {
        self.centre.confirm(who, ids)
    }

    /// Waits until `who` has confirmed every event up to `mark` that it could,
    /// and names those that were not let through yet.
    pub async fn caught_up(&self, who: &ReceiverName, mark: EventMark) -> Result<CaughtUp> {
        self.centre.caught_up(who, mark).await
    }

    /// Lets a run in, for one piece of work and at most a day.
    pub fn open_run(&self, subject: Subject) -> Result<(RunId, RunToken)> {
        self.centre.open_run(subject)
    }

    /// Ends what the run's token is good for. Its calls go on. False where it
    /// had ended before.
    pub fn close_run(&self, id: &RunId) -> Result<bool> {
        self.centre.close_run(id)
    }

    /// Everything that is connected, by name, and behind it the accounts that
    /// ended, in the order in which they did. An ended one says so, and stays
    /// known by its id and name. [`Status::accounts`] holds only what is connected.
    pub fn accounts(&self) -> Vec<Account> {
        self.centre.accounts()
    }

    /// The paths of Gate for the site of [`Web::origin`], to merge with its own.
    /// They need nothing of it, and hold a call for up to 50 seconds.
    ///
    /// - `/mcp`: the tools, for whoever has the token of an open run or of an AI
    ///   the person let in. It lets in whoever names the site itself or, with
    ///   any port, `localhost`, `127.0.0.1` or `[::1]` as the `Host`. A proxy
    ///   that leads a run there sets one of these and drops the `Origin`; any
    ///   but that of the site is refused.
    /// - `/oauth/…` and `/.well-known/oauth-…`: how an AI asks to be let in, as
    ///   the protocol has it. They let in whoever `/mcp` does, without a token;
    ///   and `/oauth/authorize`, where the AI sends the person's browser,
    ///   whatever page it comes from.
    /// - `/gate/keys/…`: where a [`KeyForm`] is posted. It lets in only a page of
    ///   the site, by the `Host` and the `Origin` of the browser. A page with the
    ///   referrer policy `no-referrer` names no origin and is refused.
    ///
    /// Stop Gate before the server this is a part of. A call whose connection
    /// breaks while Gate runs counts as taken back by whoever made it.
    ///
    /// The library for the protocol, `rmcp`, writes what is called into the log
    /// at the level `trace`. Leave that out of a log somebody else reads.
    pub fn router(&self) -> Router {
        self.entrance.router()
    }

    /// Begins to connect an account by the leave the person gives at the
    /// service. The answer to the form sends the browser there, and the service
    /// sends it to `back` with a `state` and either a `code` or an `error`, for
    /// [`Gate::finish_sign_in`]. Where the service asks for no leave, the account is
    /// connected at once, and the browser is sent to `back` as by
    /// [`Gate::begin_keys`].
    ///
    /// `back` is an address of the site, whole or from its `/` on. Where it did
    /// not come so far, the browser is sent there with `failed`, a code of
    /// [`GateError::code`](crate::GateError::code), and with `why` where the
    /// service gave a word for it.
    pub fn begin_sign_in(&self, new: NewAccount, back: &str, by: Confirmed) -> Result<KeyForm> {
        self.entrance.begin_sign_in(new, back, by)
    }

    /// The same for an account there is, which stays the same: what one waits
    /// for whose [`Account::trouble`] is `sign_in_ended`. Slack does not have it,
    /// since each sign-in there makes another app.
    pub fn begin_sign_in_again(
        &self,
        account: &AccountId,
        back: &str,
        by: Confirmed,
    ) -> Result<KeyForm> {
        self.entrance.begin_sign_in_again(account, back, by)
    }

    /// Connects the account with the code the browser came back with. Nothing
    /// where the person refused.
    pub async fn finish_sign_in(
        &self,
        state: &str,
        answer: SignInAnswer,
    ) -> Result<Option<AccountId>> {
        self.centre.finish_sign_in(state, answer).await
    }

    /// Begins to connect an account with keys the person has. The browser is
    /// sent to `back` with `connected`, the id of the account, or with `failed`
    /// as by [`Gate::begin_sign_in`].
    pub fn begin_keys(&self, new: NewAccount, back: &str, by: Confirmed) -> Result<KeyForm> {
        self.entrance.begin_keys(new, back, by)
    }

    /// The same to give an account new keys.
    pub fn begin_rekey(&self, account: &AccountId, back: &str, by: Confirmed) -> Result<KeyForm> {
        self.entrance.begin_rekey(account, back, by)
    }

    /// Gives an account another description, where its kind
    /// [takes one](Connector::takes_description). Everything else of the account
    /// stays, and so does the address of the server: another one is
    /// `account_differs`.
    pub async fn describe(
        &self,
        account: &AccountId,
        description: serde_json::Value,
        by: Confirmed,
    ) -> Result<()> {
        self.centre.describe(account, description, by).await
    }

    /// What the AI says of itself that the browser came to [`Web::grant_page`]
    /// for. `grant_over` where it was answered or waited for 15 minutes.
    pub fn grant_asked(&self, id: &str) -> Result<Grant> {
        self.entrance.grant_asked(id)
    }

    /// Lets it in or refuses it, once, and says where the browser goes with
    /// that. It goes on waiting where a tool is not there that is to be shown.
    pub fn grant(&self, id: &str, by: Confirmed, say: GrantAnswer) -> Result<Redirect> {
        self.entrance.grant(id, by, say)
    }

    /// The AIs the person ever let in, in the order in which that was. One that
    /// ended says so.
    pub fn ais(&self) -> Vec<Ai> {
        self.entrance.ais()
    }

    /// Shows an AI these tools from now on, and no other. A tool of an account
    /// connected later has to be named here first. What it called for a tool it
    /// is no longer shown is withdrawn while it is before the hooks.
    pub fn change_ai(&self, id: &AiId, by: Confirmed, tools: Vec<ToolRef>) -> Result<()> {
        self.entrance.change_ai(id, by, tools)
    }

    /// Ends an AI at once. What it still has before the hooks is withdrawn. False
    /// where it had ended before.
    pub fn end_ai(&self, id: &AiId) -> Result<bool> {
        self.entrance.end_ai(id)
    }

    /// Removes an account with its keys, and ends its calls that were not sent
    /// yet. False where there is none any more.
    pub async fn disconnect(&self, account: &AccountId, by: Confirmed) -> Result<bool> {
        self.centre.disconnect(account, by).await
    }

    /// The places calls for this account went to, whatever became of them, the
    /// latest first. It asks no service, so that it works while one is out of
    /// reach, and a place has the name it had at the last call. One that things
    /// only arrived from is not among them.
    pub fn places(&self, account: &AccountId) -> Result<Vec<Target>> {
        self.centre.places(account)
    }

    /// What a name stands for at the service, as a call would find it.
    pub async fn target(&self, account: &AccountId, name: &str) -> Result<Option<Target>> {
        self.centre.target(account, name).await
    }

    /// The tools an account has now. A service can come to have others at any
    /// time.
    pub fn tools(&self, account: &AccountId) -> Result<Vec<Tool>> {
        self.centre.tools(account)
    }

    /// What happened, the latest of it and oldest first, and whether there is
    /// more before.
    pub fn ledger(&self, filter: LedgerFilter) -> Result<(Vec<Entry>, bool)> {
        self.centre.ledger(filter)
    }
}

#[cfg(test)]
mod tests;
