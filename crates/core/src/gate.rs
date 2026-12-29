//! The centre of Gate. It knows no service: it decides, records and keeps.

mod accounts;
mod acting;
mod arriving;
mod asking;
mod erasing;
mod limits;
mod setting_up;
mod showing;
mod telling;
mod waiting;

use crate::entrance::{Doors, Entrance, Role};
use crate::operation::{self, Asked};
use crate::request::State;
use crate::store::{Run, SEEN_KEPT, Store, Watch};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Connector, Place};
use akasha_gate_vault::Vault;
use akasha_gate_vault::keys::{KeyStore, master_key};
use akasha_gate_vault::root::{self, make_private};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tokio::task::JoinSet;

pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// What a Gate is made of. Tests exchange parts; the command does not.
pub struct Settings {
    pub dir: PathBuf,
    pub keys: Box<dyn KeyStore>,
    pub connectors: Vec<Arc<dyn Connector>>,
    pub clock: Clock,
    /// How long Gate waits before it looks again for work that did not
    /// succeed, and for what only time changes.
    pub pace: Duration,
    /// How long `act` waits to learn what became of a request.
    pub patience: Duration,
    pub watch: Option<Watch>,
}

impl Settings {
    pub fn new(dir: PathBuf, keys: Box<dyn KeyStore>, connectors: Vec<Arc<dyn Connector>>) -> Self {
        Self {
            dir,
            keys,
            connectors,
            clock: Arc::new(Timestamp::now),
            pace: Duration::from_secs(5),
            patience: Duration::from_secs(60),
            watch: None,
        }
    }
}

/// What the person can set in `config.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Preferences {
    /// How long a request waits for the person.
    question_hours: u16,
    /// How many requests can wait to be decided on at once.
    questions: u16,
    /// How long the text of what was sent or refused is kept.
    content_days: u16,
    /// How many arrivals wait for Akasha before the oldest are dropped.
    arrivals: u32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            question_hours: 24,
            questions: 10,
            content_days: 90,
            arrivals: 10_000,
        }
    }
}

#[derive(Clone)]
pub struct Gate(Arc<Centre>);

struct Centre {
    dir: PathBuf,
    store: Store,
    vault: Vault,
    connectors: Vec<Arc<dyn Connector>>,
    clock: Clock,
    pace: Duration,
    patience: Duration,
    preferences: Preferences,
    live: RwLock<BTreeMap<String, accounts::Live>>,
    rules: limits::Known,
    doors: Doors,
    /// Something may have to be carried out.
    acts: Notify,
    /// Gate may have something to say.
    posts: Notify,
    /// What is to be shown changed.
    shows: Notify,
    /// What is shown for each conversation that is worked on.
    showing: Mutex<BTreeMap<String, showing::Showing>>,
    /// Something arrived.
    arrived: watch::Sender<()>,
    /// A request changed its state.
    moved: watch::Sender<()>,
    /// Counts the changes to what waits to be decided on.
    pending: watch::Sender<u64>,
    /// When each piece of work acted or read in the last hour.
    spent: Mutex<HashMap<(String, &'static str), Vec<Timestamp>>>,
    /// One connecting, replacing or removing at a time. Holds the setups that
    /// wait for the person.
    changing: tokio::sync::Mutex<setting_up::Setups>,
    /// One setup beginning at a time. It is not `changing`, because a service
    /// can take long to begin one. Whoever needs both takes this one first.
    beginning: tokio::sync::Mutex<()>,
    workers: Mutex<JoinSet<()>>,
    /// Keeps a second Gate off this directory while this one lives.
    _lock: std::fs::File,
}

impl Gate {
    /// Opens the directory, settles what an earlier stop left behind and
    /// starts to work. The entrances stay closed until [`Gate::listen`].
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
        let preferences = preferences(&settings.dir)?;
        let vault = root::vault(&settings.dir);
        let key = master_key(settings.keys.as_ref(), &vault)?;
        let gate = Self(Arc::new(Centre {
            store: Store::open(&data, settings.watch)?,
            vault: Vault::open(&vault, &key)?,
            doors: Doors::new(&settings.dir),
            dir: settings.dir,
            connectors: settings.connectors,
            clock: settings.clock,
            pace: settings.pace,
            patience: settings.patience,
            preferences,
            live: RwLock::default(),
            rules: limits::Known::default(),
            acts: Notify::new(),
            posts: Notify::new(),
            shows: Notify::new(),
            showing: Mutex::default(),
            arrived: watch::Sender::new(()),
            moved: watch::Sender::new(()),
            // Begins at the time, so that a reader that outlived a stop does
            // not take a new count for the one it knows.
            pending: watch::Sender::new(Timestamp::now().as_millisecond().unsigned_abs()),
            spent: Mutex::default(),
            changing: tokio::sync::Mutex::default(),
            beginning: tokio::sync::Mutex::default(),
            workers: Mutex::default(),
            _lock: lock,
        }));
        gate.settle_interrupted()?;
        gate.open_accounts()?;
        let mut workers = gate
            .0
            .workers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        workers.spawn(gate.clone().act_forever());
        workers.spawn(gate.clone().post_forever());
        workers.spawn(gate.clone().show_forever());
        workers.spawn(gate.clone().look_forever());
        drop(workers);
        Ok(gate)
    }

    /// Opens the entrances, those of runs that outlived a stop included.
    pub fn listen(&self) -> Result<()> {
        let runs = self.0.store.read(|session| session.open_runs())?;
        self.0.doors.open(self, runs.iter().map(|run| &run.id))
    }

    /// Ends every activity and closes the entrances.
    pub async fn stop(&self) {
        self.0.doors.close_all();
        self.end_every_setup().await;
        self.close_accounts();
        let mut workers = std::mem::take(
            &mut *self
                .0
                .workers
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        workers.shutdown().await;
    }

    fn now(&self) -> Timestamp {
        (self.0.clock)()
    }

    /// Does what only time brings about: expiry, removal, changed rules.
    async fn look_forever(self) {
        loop {
            // A failure here was recorded where it can be, and the next look
            // repeats the work.
            let _ = self.look().await;
            self.end_lapsed_setups().await;
            tokio::time::sleep(self.0.pace).await;
        }
    }

    async fn look(&self) -> Result<()> {
        let now = self.now();
        self.expire(now)?;
        self.note_heard()?;
        let kept = SignedDuration::from_hours(i64::from(self.0.preferences.content_days) * 24);
        self.0.store.write(|session| {
            let removed = session.remove_contents(now - kept)?;
            if removed > 0 {
                session.record(
                    now,
                    "content_removed",
                    None,
                    &json!({ "requests": removed }),
                )?;
            }
            session.forget_words(now - kept)?;
            session.forget_left(now - SEEN_KEPT)?;
            session.forget_seen(now - SEEN_KEPT)
        })?;
        let _ = self.policy();
        let _ = self.rules().await;
        Ok(())
    }

    /// Answers one request from an entrance, which alone decides what it may.
    pub async fn call(&self, entrance: &Entrance, request: &Value) -> Result<Value> {
        let asked = operation::check(entrance, request)?;
        let run = match entrance {
            Entrance::Run(id) => {
                let run = self.0.store.read(|session| session.run(id))?;
                if run.closed.is_some() {
                    return Err(GateError::RunEnded);
                }
                Some(run)
            }
            _ => None,
        };
        match (asked.name, &run) {
            ("status", _) => self.status(entrance).await,
            ("accounts", _) => self.list_accounts(entrance),
            ("connect", _) => self.connect(&asked).await,
            ("set-up", _) => self.set_up(&asked).await,
            ("set-up-done", _) => self.finish_setup(&asked).await,
            ("rekey", _) => self.rekey(&asked).await,
            ("disconnect", _) => self.disconnect(&asked).await,
            ("policy", _) => self.show_policy(),
            ("rules", _) => self.show_rules().await,
            ("allow", _) => self.add_rule("allow", &asked).await,
            ("ask", _) => self.add_rule("ask", &asked).await,
            ("never", _) => self.add_rule("never", &asked).await,
            ("drop-rule", _) => self.drop_rule(&asked).await,
            ("requests", run) => self.list_requests(run.as_ref(), &asked),
            ("request", run) => self.show_request(run.as_ref(), &asked).await,
            ("pending", _) => self.show_pending(&asked).await,
            ("judge", _) => self.take_verdict(&asked),
            ("approve", _) => self.take_answer(entrance, &asked, true).await,
            ("refuse", _) => self.take_answer(entrance, &asked, false).await,
            ("lift", _) => self.lift(&asked),
            ("record", _) => self.show_record(&asked),
            ("erase", _) => self.erase(&asked),
            ("runs", _) => self.list_runs(),
            ("open-run", _) => self.open_run(&asked),
            ("close-run", _) => self.close_run(&asked),
            ("notify", _) => self.notify(&asked).await,
            ("arrivals", _) => self.hand_over(&asked).await,
            ("confirm", _) => self.confirm(&asked),
            ("read", run) => self.read(entrance, run.as_ref(), &asked).await,
            ("self", Some(run)) => self.about_run(run),
            ("act", Some(run)) => self.act(run, &asked).await,
            ("withdraw", Some(run)) => self.withdraw(run, &asked),
            ("pass-on", Some(run)) => self.pass_on(run, &asked),
            _ => Err(GateError::NotAllowed),
        }
    }

    async fn status(&self, entrance: &Entrance) -> Result<Value> {
        let mut status = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "accounts": self.list_accounts(entrance)?["accounts"],
        });
        if entrance.role() != Role::Run {
            let open = self.0.store.read(|session| session.open_requests())?;
            for state in [State::Judging, State::Waiting] {
                let count = open.iter().filter(|one| one.state == state).count();
                status[state.name()] = count.into();
            }
            status["directory"] = self.0.dir.to_string_lossy().into();
            status["rules"] = match self.rules().await {
                Ok(rules) => json!({ "usable": true, "count": rules.len() }),
                Err(error) => json!({ "usable": false, "why": error.to_string() }),
            };
        }
        Ok(status)
    }

    fn show_record(&self, asked: &Asked) -> Result<Value> {
        let limit = asked.number("limit").unwrap_or(50);
        let (entries, more) = self.0.store.read(|session| {
            session.entries(
                asked.number("request").map(number),
                asked.number("before").map(number),
                usize::try_from(limit).unwrap_or(usize::MAX),
            )
        })?;
        Ok(json!({ "record": entries, "more": more }))
    }

    fn list_runs(&self) -> Result<Value> {
        let runs = self.0.store.read(|session| session.open_runs())?;
        Ok(json!({
            "runs": runs.iter().map(|run| self.describe_run(run)).collect::<Vec<_>>(),
        }))
    }

    fn describe_run(&self, run: &Run) -> Value {
        let socket = self.0.doors.run_socket(&run.id);
        json!({
            "id": run.id,
            "subject": run.subject,
            "opened": run.opened,
            "socket": socket.to_string_lossy(),
            "directory": socket.parent().map(Path::to_string_lossy),
        })
    }

    fn open_run(&self, asked: &Asked) -> Result<Value> {
        let subject = match (asked.text("task"), asked.text("conversation")) {
            (Some(task), None) => format!("task:{}", plain_task(task)?),
            (None, Some(conversation)) => {
                format!("conversation:{}", self.place(conversation)?)
            }
            _ => {
                return Err(GateError::malformed(
                    "a run is for one task or one conversation",
                ));
            }
        };
        let now = self.now();
        let run = Run {
            id: random(),
            subject,
            opened: now,
            closed: None,
        };
        self.0.store.write(|session| {
            session.open_run(&run)?;
            session.copy_said(&run.subject, &run_words(&run.id), now)?;
            session.record(
                now,
                "run_opened",
                None,
                &json!({ "run": run.id, "subject": run.subject }),
            )
        })?;
        self.0.doors.open_run(self, &run.id)?;
        Ok(json!({ "run": self.describe_run(&run) }))
    }

    fn close_run(&self, asked: &Asked) -> Result<Value> {
        let id = asked.need("run")?;
        let now = self.now();
        let closed = self.0.store.write(|session| {
            let run = session.run(id)?;
            let closed = session.close_run(id, now)?;
            if closed {
                session.remove_words(&run_words(id))?;
                self.end_showing(&run.subject);
                self.leave_unattended(session, |request| {
                    request.entrance == Entrance::Run(id.into()).name()
                })?;
                session.record(now, "run_closed", None, &json!({ "run": id }))?;
            }
            Ok(closed)
        })?;
        self.0.doors.close_run(id);
        Ok(json!({ "closed": id, "repeat": !closed }))
    }

    /// Lets a task rest on the words of the person this run rests on. Gate
    /// cannot see who made the task, and need not: the words stay the same.
    fn pass_on(&self, run: &Run, asked: &Asked) -> Result<Value> {
        let task = asked.need("task")?;
        if task.len() > 18 || !task.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(GateError::malformed("task must be its bare number"));
        }
        let now = self.now();
        self.0.store.write(|session| {
            if session.run(&run.id)?.closed.is_some() {
                return Err(GateError::RunEnded);
            }
            let passed = session.copy_words(&run_words(&run.id), &format!("task:{task}"), now)?;
            if passed == 0 {
                return Err(GateError::NoWords);
            }
            session.record(
                now,
                "words_passed_on",
                None,
                &json!({ "run": run.id, "subject": run.subject, "task": task }),
            )?;
            Ok(json!({ "task": task, "words": passed }))
        })
    }

    /// The conversation of an account that is connected.
    fn place(&self, conversation: &str) -> Result<Place> {
        Place::parse(conversation)
            .filter(|place| self.live(&place.account).is_ok())
            .ok_or_else(|| GateError::malformed("conversation must be one that an arrival named"))
    }

    fn about_run(&self, run: &Run) -> Result<Value> {
        let mut about = json!({ "id": run.id, "subject": run.subject, "opened": run.opened });
        if let Some(place) = place_of(&run.subject) {
            about["conversation"] = json!({
                "account": place.account, "channel": place.channel, "thread": place.thread,
            });
        }
        Ok(json!({ "run": about }))
    }
}

fn preferences(dir: &Path) -> Result<Preferences> {
    let wrong = GateError::Configuration("config.toml is not understood");
    let found: Preferences = match std::fs::read_to_string(dir.join("config.toml")) {
        Ok(text) => toml::from_str(&text).map_err(|_| wrong)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Preferences::default(),
        Err(error) => return Err(error.into()),
    };
    if [
        found.question_hours,
        found.questions,
        found.content_days,
        u16::try_from(found.arrivals).unwrap_or(1),
    ]
    .contains(&0)
    {
        return Err(GateError::Configuration(
            "a number in config.toml must be above zero",
        ));
    }
    Ok(found)
}

/// The conversation a subject names, if it names one.
fn place_of(subject: &str) -> Option<Place> {
    Place::parse(subject.strip_prefix("conversation:")?)
}

/// What the words a run rests on are kept for.
fn run_words(id: &str) -> String {
    format!("run:{id}")
}

/// What the words a request rests on are kept for.
fn request_words(id: i64) -> String {
    format!("request:{id}")
}

/// A task is named as short as its list names it, so that no text reaches
/// the person through it.
fn plain_task(task: &str) -> Result<&str> {
    let plain = !task.is_empty()
        && task.len() <= 32
        && task
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
    plain
        .then_some(task)
        .ok_or_else(|| GateError::malformed("task must be a short name of letters and digits"))
}

/// Whether nothing more can happen to a request in this state.
fn is_settled(state: State) -> bool {
    matches!(
        state,
        State::Refused | State::Expired | State::Withdrawn | State::Done | State::Failed
    )
}

fn number(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// A name nobody can guess or meet twice.
pub(crate) fn random() -> String {
    let mut bytes = [0_u8; 10];
    // Without randomness marks and runs could collide, so Gate cannot go on.
    getrandom::fill(&mut bytes).expect("the system provides randomness");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
