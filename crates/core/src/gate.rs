//! The centre of Gate. It knows no service and judges nothing: it asks the
//! hooks, records and keeps.

mod accounts;
mod ais;
mod arriving;
mod asking;
mod calling;
mod doing;
mod offering;
mod runs;
mod setting_up;
mod tickets;

use crate::account::Status;
use crate::config::Config;
use crate::entrance::Door;
use crate::hash;
use crate::hook::{About, Hook};
use crate::ledger::{Entry, LedgerFilter};
use crate::names::ReceiverName;
use crate::request::Stage;
use crate::store::{SEEN_KEPT, Session, Store, Watch};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Connector, Place};
use akasha_gate_vault::Vault;
use akasha_gate_vault::keys::{KeyStore, master_key};
use akasha_gate_vault::root::{self, make_private};
use asking::Placed;
use jiff::{SignedDuration, Timestamp};
use serde_json::json;
pub(crate) use setting_up::Allowing;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;

pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// What a Gate is made of. Tests exchange parts; the command does not.
pub struct Settings {
    pub dir: PathBuf,
    pub keys: Box<dyn KeyStore>,
    pub connectors: Vec<Arc<dyn Connector>>,
    /// Asked after those of `config.toml`.
    pub hooks: Vec<Arc<dyn Hook>>,
    pub receivers: Vec<ReceiverName>,
    pub clock: Clock,
    /// How long Gate waits before it looks again for work that did not
    /// succeed, and for what only time changes.
    pub pace: Duration,
    pub watch: Option<Watch>,
}

impl Settings {
    pub fn new(dir: PathBuf, keys: Box<dyn KeyStore>, connectors: Vec<Arc<dyn Connector>>) -> Self {
        Self {
            dir,
            keys,
            connectors,
            hooks: Vec::new(),
            receivers: Vec::new(),
            clock: Arc::new(Timestamp::now),
            pace: Duration::from_secs(5),
            watch: None,
        }
    }
}

/// How long something that is being sent may take when Gate stops.
const FINISHING: Duration = Duration::from_secs(10);

/// How long what was read is kept.
const READ_KEPT: SignedDuration = SignedDuration::from_hours(24);

/// How many programs answer for hooks at once.
const PROGRAMS: usize = 8;

#[derive(Clone)]
pub struct Gate(Arc<Centre>);

struct Centre {
    dir: PathBuf,
    /// Where all the work is done, whoever asks for it.
    runtime: Handle,
    store: Store,
    vault: Vault,
    connectors: Vec<Arc<dyn Connector>>,
    hooks: Vec<Placed>,
    programs: Semaphore,
    clock: Clock,
    pace: Duration,
    config: Config,
    live: RwLock<BTreeMap<String, accounts::Live>>,
    door: Door,
    /// Something arrived, or can be offered now.
    arrived: watch::Sender<()>,
    /// A receiver confirmed something.
    confirmed: watch::Sender<()>,
    /// A call changed.
    moved: watch::Sender<()>,
    stopping: watch::Sender<bool>,
    /// What must not be cut off when Gate stops: actions on their way, and
    /// hooks that are being told of it.
    sending: watch::Sender<usize>,
    /// The events that are being brought to the receivers.
    brought: Mutex<BTreeSet<i64>>,
    /// When each piece of work acted or read in the last hour.
    spent: Mutex<HashMap<(String, bool), Vec<Timestamp>>>,
    /// One connecting, replacing or removing at a time. Holds the setups that
    /// wait for the person.
    changing: tokio::sync::Mutex<setting_up::Setups>,
    /// One setup beginning at a time. It is not `changing`, because a service
    /// can take long to begin one. Whoever needs both takes this one first.
    beginning: tokio::sync::Mutex<()>,
    tickets: Mutex<Vec<tickets::Issued>>,
    /// Who may ask to be let in, where nobody let them in.
    clients: Mutex<ais::Held<crate::ai::Client>>,
    /// What waits for the person's answer.
    wishes: Mutex<ais::Held<ais::Asked>>,
    /// How many wait for what comes of a call right now.
    attended: Mutex<HashMap<i64, usize>>,
    workers: Mutex<JoinSet<()>>,
    broken: Mutex<BTreeSet<&'static str>>,
    /// Keeps a second Gate off this directory while this one runs.
    lock: Mutex<Option<Held>>,
}

/// The lock on Gate's folder.
struct Held(std::fs::File);

impl Drop for Held {
    fn drop(&mut self) {
        // Closing it is not enough while a program is being started: until that
        // runs, it holds the file as well.
        let _ = self.0.unlock();
    }
}

impl Gate {
    /// Opens the directory, settles what an earlier stop left behind, connects
    /// the accounts and goes on with what is open. It can wait for the person,
    /// whom the system may ask for the key.
    ///
    /// All its work is done in the runtime this is called in, which has to be
    /// a multi-threaded one. It goes on until [`Gate::stop`] or the end of that
    /// runtime, whether or not anybody holds the `Gate`.
    pub async fn start(settings: Settings) -> Result<Self> {
        let (data, local) = (root::data(&settings.dir), root::local(&settings.dir));
        for dir in [&settings.dir, &data, &local] {
            make_private(dir)?;
        }
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(local.join("lock"))?;
        lock.try_lock().map_err(|_| GateError::AlreadyRunning)?;
        let held = Held(lock);
        let mut config = Config::read(&settings.dir)?;
        let hooks = asking::placed(std::mem::take(&mut config.hooks), settings.hooks)?;
        let vault = root::vault(&settings.dir);
        let key = master_key(settings.keys.as_ref(), &vault)?;
        let now = (settings.clock)();
        let gate = Self(Arc::new(Centre {
            runtime: Handle::current(),
            store: Store::open(&data, &settings.dir, now, settings.watch)?,
            vault: Vault::open(&vault, &key)?,
            door: Door::default(),
            dir: settings.dir,
            connectors: settings.connectors,
            hooks,
            programs: Semaphore::new(PROGRAMS),
            clock: settings.clock,
            pace: settings.pace,
            config,
            live: RwLock::default(),
            arrived: watch::Sender::new(()),
            confirmed: watch::Sender::new(()),
            moved: watch::Sender::new(()),
            stopping: watch::Sender::new(false),
            sending: watch::Sender::new(0),
            brought: Mutex::default(),
            spent: Mutex::default(),
            changing: tokio::sync::Mutex::default(),
            beginning: tokio::sync::Mutex::default(),
            tickets: Mutex::default(),
            clients: Mutex::default(),
            wishes: Mutex::default(),
            attended: Mutex::default(),
            workers: Mutex::default(),
            broken: Mutex::default(),
            lock: Mutex::new(Some(held)),
        }));
        gate.0
            .store
            .write(|session| session.register(&settings.receivers))?;
        // A reading that was cut off is before the hooks again by this, and
        // before those that are set now.
        gate.settle_interrupted()?;
        // What an AI left behind whose time ran out meanwhile must not go on.
        gate.end_lapsed_ais()?;
        gate.0.store.write(|session| gate.ask_anew(session))?;
        gate.open_accounts()?;
        for call in gate.0.store.read(|session| session.open_calls())? {
            gate.carry_on(call.id);
        }
        gate.work("offering", gate.clone().bring_forever());
        gate.work("looking", gate.clone().look_forever());
        Ok(gate)
    }

    /// Begins a new round for everything that is open, where other hooks are
    /// set than before.
    fn ask_anew(&self, session: &Session) -> Result<()> {
        const HOOKS: &str = "hooks";
        let set: Vec<_> = self.0.hooks.iter().map(Placed::describe).collect();
        let set = hash(&json!(set).to_string());
        if session.settled(HOOKS)?.as_ref() == Some(&set) {
            return Ok(());
        }
        session.settle(HOOKS, &set)?;
        let now = self.now();
        for mut call in session.open_calls()? {
            if matches!(call.stage, Stage::Asking | Stage::Checking) {
                self.begin_round(session, &mut call, "other_hooks", now)?;
            }
        }
        for mut event in session.all_events()? {
            if !event.ready {
                event.round += 1;
                event.answered.clear();
                event.asked = None;
                session.save_event(&event)?;
            }
        }
        Ok(())
    }

    /// Opens the entrance of the person's command.
    pub fn listen(&self) -> Result<()> {
        self.0.door.open(self, &self.0.dir)
    }

    /// Takes nothing new, lets what is being sent finish for a moment, and
    /// leaves everything else as it is kept. Another Gate can start on the
    /// directory afterwards.
    pub async fn stop(&self) {
        if self.0.stopping.send_replace(true) {
            return;
        }
        self.0.door.close();
        let gate = self.clone();
        // From another runtime, too, it ends in the one the work is done in.
        let stopping = self.0.runtime.spawn(async move { gate.wind_up().await });
        let _ = stopping.await;
    }

    async fn wind_up(&self) {
        let mut sending = self.0.sending.subscribe();
        let _ = tokio::time::timeout(FINISHING, sending.wait_for(|count| *count == 0)).await;
        self.end_every_setup().await;
        self.close_accounts();
        let mut workers = std::mem::take(&mut *lock(&self.0.workers));
        workers.shutdown().await;
        drop(lock(&self.0.lock).take());
    }

    pub(crate) fn running(&self) -> Result<()> {
        match *self.0.stopping.borrow() {
            true => Err(GateError::NotRunning),
            false => Ok(()),
        }
    }

    pub(crate) fn store(&self) -> &Store {
        &self.0.store
    }

    pub(crate) fn now(&self) -> Timestamp {
        (self.0.clock)()
    }

    /// Starts work that lasts until it is done or Gate stops. After a stop it
    /// starts nothing, since another Gate may be at work on the directory.
    pub(crate) fn work(&self, name: &'static str, work: impl Future<Output = ()> + Send + 'static) {
        let gate = self.clone();
        let mut workers = lock(&self.0.workers);
        // Whoever stops Gate says so before it takes the workers away.
        if self.running().is_err() {
            return;
        }
        while workers.try_join_next().is_some() {}
        workers.spawn_on(
            async move {
                let _watched = Watched { gate, name };
                work.await;
            },
            &self.0.runtime,
        );
    }

    /// Does something for whoever asks, in Gate's own runtime. It ends when
    /// nobody waits for it any more.
    async fn over<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        struct Left(tokio::task::AbortHandle);
        impl Drop for Left {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        self.running()?;
        let gate = self.clone();
        let working = self.0.runtime.spawn(async move {
            let _watched = Watched {
                gate,
                name: "answering",
            };
            work.await
        });
        let _left = Left(working.abort_handle());
        working.await.unwrap_or(Err(GateError::NotRunning))
    }

    /// Does what only time brings about: removal, and the end of a run or an
    /// AI.
    async fn look_forever(self) {
        loop {
            // A failure here was recorded where it can be, and the next look
            // repeats the work.
            let _ = self.look();
            self.end_lapsed_setups().await;
            tokio::time::sleep(self.0.pace).await;
        }
    }

    fn look(&self) -> Result<()> {
        let now = self.now();
        self.note_heard()?;
        self.end_lapsed_runs(now)?;
        self.end_lapsed_ais()?;
        let kept = SignedDuration::from_hours(i64::from(self.0.config.content_days) * 24);
        self.0.store.write(|session| {
            let removed = session.remove_contents(now - kept, now - READ_KEPT)?;
            if removed > 0 {
                let entry = json!({ "calls": removed });
                session.record(now, "content_removed", None, &entry)?;
            }
            session.forget_left(now - SEEN_KEPT)?;
            session.forget_seen(now - SEEN_KEPT)
        })
    }

    /// How Gate stands. It never fails, since it is asked when something else
    /// did.
    pub fn status(&self) -> Status {
        let kept = self
            .0
            .store
            .read(|session| Ok((session.open_calls()?.len(), session.receivers()?)));
        let (waiting, receivers) = kept.unwrap_or_default();
        Status {
            running: self.running().is_ok(),
            accounts: self.connected(),
            hooks: self.0.hooks.iter().map(|hook| hook.name.clone()).collect(),
            receivers: receivers.into_iter().map(Into::into).collect(),
            waiting,
            broken: lock(&self.0.broken)
                .iter()
                .map(|name| (*name).into())
                .collect(),
        }
    }

    /// What happened, and whether there is more before it.
    pub fn ledger(&self, filter: LedgerFilter) -> Result<(Vec<Entry>, bool)> {
        self.running()?;
        let call = match &filter.call {
            Some(call) => Some(call.number().ok_or(GateError::UnknownRequest)?),
            None => None,
        };
        let before = filter
            .before
            .map(|before| i64::try_from(before).unwrap_or(i64::MAX));
        self.0
            .store
            .read(|session| session.entries(call, before, filter.limit.unwrap_or(LISTED)))
    }

    fn has_hooks(&self, about: About) -> bool {
        self.0.hooks.iter().any(|hook| hook.about.contains(&about))
    }

    /// The next hook to ask about something, after those that let it pass.
    fn next_hook(&self, about: About, answered: &[String]) -> Option<&Placed> {
        let mut hooks = self.0.hooks.iter();
        hooks.find(|hook| hook.about.contains(&about) && !answered.contains(&hook.name))
    }
}

/// How many entries or calls are shown where nobody says how many.
const LISTED: usize = 50;

/// Notes work that ended by a panic, which must not reach whoever holds Gate.
struct Watched {
    gate: Gate,
    name: &'static str,
}

impl Drop for Watched {
    fn drop(&mut self) {
        if std::thread::panicking() {
            lock(&self.gate.0.broken).insert(self.name);
        }
    }
}

fn lock<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The conversation a subject names, if it names one.
fn place_of(subject: &str) -> Option<Place> {
    Place::parse(subject.strip_prefix("conversation:")?)
}

/// When this much time is over. Whoever would wait forever waits for years.
fn after(wait: Duration) -> tokio::time::Instant {
    const LONG: Duration = Duration::from_secs(10 * 365 * 24 * 60 * 60);
    tokio::time::Instant::now() + wait.min(LONG)
}
