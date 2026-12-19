//! The centre of Gate. It knows no service: it decides, records and keeps.

mod accounts;
mod acting;
mod arriving;
mod asking;
mod limits;

use crate::entrance::{Doors, Entrance};
use crate::error::{GateError, Result};
use crate::keys::{KeyStore, master_key};
use crate::operation::{self, Asked};
use crate::request::State;
use crate::root::make_private;
use crate::service::{Connector, Place};
use crate::store::{Run, SEEN_KEPT, Store, Watch};
use crate::vault::Vault;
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
            watch: None,
        }
    }
}

/// What the person can set in `settings.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Preferences {
    /// How long a question waits for an answer.
    question_hours: u16,
    /// How many questions can wait at once.
    questions: u16,
    /// How long the text of what was sent or refused is kept.
    content_days: u16,
    /// How many arrivals wait for Senses before the oldest are dropped.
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
    preferences: Preferences,
    live: RwLock<BTreeMap<String, accounts::Live>>,
    rules: limits::Known,
    doors: Doors,
    /// Something may have to be carried out.
    acts: Notify,
    /// Something may have to be shown to the person.
    posts: Notify,
    /// Something arrived for a reader.
    arrived: watch::Sender<()>,
    /// When each piece of work acted or read in the last hour.
    spent: Mutex<HashMap<(String, &'static str), Vec<Timestamp>>>,
    /// Questions that a newer one replaced, still with buttons.
    leftovers: Mutex<Vec<(i64, String)>>,
    /// One connecting, replacing or removing at a time.
    changing: tokio::sync::Mutex<()>,
    workers: Mutex<JoinSet<()>>,
    /// Keeps a second Gate off this directory while this one lives.
    _lock: std::fs::File,
}

impl Gate {
    /// Opens the directory, settles what an earlier stop left behind and
    /// starts to work. The entrances stay closed until [`Gate::listen`].
    pub async fn start(settings: Settings) -> Result<Self> {
        make_private(&settings.dir)?;
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(settings.dir.join("lock"))?;
        lock.try_lock().map_err(|_| GateError::AlreadyRunning)?;
        let preferences = preferences(&settings.dir)?;
        let vault = settings.dir.join("vault");
        let key = master_key(settings.keys.as_ref(), &vault)?;
        let gate = Self(Arc::new(Centre {
            store: Store::open(&settings.dir, settings.watch)?,
            vault: Vault::open(&vault, &key)?,
            doors: Doors::new(&settings.dir),
            dir: settings.dir,
            connectors: settings.connectors,
            clock: settings.clock,
            pace: settings.pace,
            preferences,
            live: RwLock::default(),
            rules: limits::Known::default(),
            acts: Notify::new(),
            posts: Notify::new(),
            arrived: watch::Sender::new(()),
            spent: Mutex::default(),
            leftovers: Mutex::default(),
            changing: tokio::sync::Mutex::default(),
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
            session.forget_seen(now - SEEN_KEPT)
        })?;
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
            ("rekey", _) => self.rekey(&asked).await,
            ("disconnect", _) => self.disconnect(&asked).await,
            ("rules", _) => self.show_rules().await,
            ("allow", _) => self.add_rule("allow", &asked).await,
            ("ask", _) => self.add_rule("ask", &asked).await,
            ("never", _) => self.add_rule("never", &asked).await,
            ("drop-rule", _) => self.drop_rule(&asked).await,
            ("requests", run) => self.list_requests(run.as_ref(), &asked),
            ("request", run) => self.show_request(run.as_ref(), &asked),
            ("approve", _) => self.answer_by_command(&asked, true),
            ("refuse", _) => self.answer_by_command(&asked, false),
            ("lift", _) => self.lift(&asked),
            ("record", _) => self.show_record(&asked),
            ("runs", _) => self.list_runs(),
            ("open-run", _) => self.open_run(&asked),
            ("close-run", _) => self.close_run(&asked),
            ("notify", _) => self.notify_person(&asked),
            ("arrivals", _) => self.hand_over(entrance, &asked).await,
            ("confirm", _) => self.confirm(entrance, &asked),
            ("read", run) => self.read(entrance, run.as_ref(), &asked).await,
            ("self", Some(run)) => self.about_run(run),
            ("act", Some(run)) => self.act(run, &asked).await,
            ("withdraw", Some(run)) => self.withdraw(run, &asked),
            _ => Err(GateError::NotAllowed),
        }
    }

    async fn status(&self, entrance: &Entrance) -> Result<Value> {
        let mut status = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "accounts": self.list_accounts(entrance)?["accounts"],
        });
        if *entrance == Entrance::Person {
            let waiting = self.0.store.read(|session| session.waiting(None))?;
            status["waiting"] = waiting.into();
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
                let place = Place::parse(conversation)
                    .filter(|place| self.is_with_person(place))
                    .ok_or_else(|| {
                        GateError::malformed("conversation must be one that an arrival named")
                    })?;
                format!("conversation:{place}")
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
            session.run(id)?;
            let closed = session.close_run(id, now)?;
            if closed {
                session.record(now, "run_closed", None, &json!({ "run": id }))?;
            }
            Ok(closed)
        })?;
        self.0.doors.close_run(id);
        Ok(json!({ "closed": id, "repeat": !closed }))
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
    let wrong = GateError::Configuration("settings.toml is not understood");
    let found: Preferences = match std::fs::read_to_string(dir.join("settings.toml")) {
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
            "a number in settings.toml must be above zero",
        ));
    }
    Ok(found)
}

/// The conversation a subject names, if it names one.
fn place_of(subject: &str) -> Option<Place> {
    Place::parse(subject.strip_prefix("conversation:")?)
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
