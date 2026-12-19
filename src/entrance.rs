//! The sockets Gate listens on. The socket alone decides who is calling:
//! whatever a caller says about itself, it could have read somewhere.

use crate::error::{GateError, Result};
use crate::gate::Gate;
use crate::root::make_private;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tokio::task::AbortHandle;

/// The environment variable that names a run's entrance. It is no secret.
pub const SOCKET_VARIABLE: &str = "AKASHA_GATE_SOCKET";

const LONGEST_REQUEST: u64 = 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(30);
/// How many callers one entrance serves at once.
const CALLERS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Person,
    Reflex,
    Senses,
    Run,
}

/// Where a request came in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entrance {
    Person,
    Reflex,
    Senses,
    /// The run of this name.
    Run(String),
}

impl Entrance {
    pub fn role(&self) -> Role {
        match self {
            Self::Person => Role::Person,
            Self::Reflex => Role::Reflex,
            Self::Senses => Role::Senses,
            Self::Run(_) => Role::Run,
        }
    }

    /// How the record names it.
    pub fn name(&self) -> String {
        match self {
            Self::Person => "person".into(),
            Self::Reflex => "reflex".into(),
            Self::Senses => "senses".into(),
            Self::Run(id) => format!("run:{id}"),
        }
    }
}

/// The socket of a role below Gate's directory.
pub fn socket(dir: &Path, role: &str) -> Option<PathBuf> {
    ["person", "reflex", "senses"]
        .contains(&role)
        .then(|| dir.join("entrances").join(format!("{role}.sock")))
}

#[derive(Default)]
struct Open {
    listening: bool,
    roles: Vec<AbortHandle>,
    runs: BTreeMap<String, AbortHandle>,
}

pub(crate) struct Doors {
    dir: PathBuf,
    open: Mutex<Open>,
}

fn run_socket(entrances: &Path, id: &str) -> PathBuf {
    entrances.join("runs").join(id).join("gate.sock")
}

/// The length of the longest path a socket of Gate in `dir` will have.
pub(crate) fn longest_socket(dir: &Path) -> usize {
    let path = run_socket(&dir.join("entrances"), &crate::gate::random());
    path.as_os_str().len()
}

impl Doors {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.join("entrances"),
            open: Mutex::default(),
        }
    }

    /// A run's socket has a directory of its own. A confinement that opens
    /// the directory still finds the socket after Gate was started anew,
    /// which a single file bound into it would not allow.
    pub fn run_socket(&self, id: &str) -> PathBuf {
        run_socket(&self.dir, id)
    }

    pub fn open<'a>(&self, gate: &Gate, runs: impl Iterator<Item = &'a String>) -> Result<()> {
        make_private(&self.dir)?;
        let kept: Vec<&String> = runs.collect();
        let below = self.dir.join("runs");
        make_private(&below)?;
        for left in std::fs::read_dir(&below)? {
            let left = left?;
            if !kept.iter().any(|id| left.file_name() == id.as_str()) {
                // What cannot be removed leads nowhere all the same.
                let _ = std::fs::remove_dir_all(left.path());
            }
        }
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        for entrance in [Entrance::Person, Entrance::Reflex, Entrance::Senses] {
            let path = self.dir.join(format!("{}.sock", entrance.name()));
            open.roles.push(serve(gate, entrance, &path)?);
        }
        for id in kept {
            let path = self.run_socket(id);
            // A run may be able to write here, and must not keep Gate from
            // starting.
            match serve(gate, Entrance::Run(id.clone()), &path) {
                Ok(door) => {
                    open.runs.insert(id.clone(), door);
                }
                Err(error) => eprintln!("akasha-gate: run {id} stays closed: {error}"),
            }
        }
        open.listening = true;
        Ok(())
    }

    pub fn open_run(&self, gate: &Gate, id: &str) -> Result<()> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if open.listening {
            let door = serve(gate, Entrance::Run(id.into()), &self.run_socket(id))?;
            open.runs.insert(id.into(), door);
        }
        Ok(())
    }

    pub fn close_run(&self, id: &str) {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(door) = open.runs.remove(id) {
            door.abort();
            // A path that stays behind leads nowhere and goes at the next start.
            let _ = std::fs::remove_dir_all(self.dir.join("runs").join(id));
        }
    }

    pub fn close_all(&self) {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let Open { roles, runs, .. } = std::mem::take(&mut *open);
        for door in roles.into_iter().chain(runs.into_values()) {
            door.abort();
        }
    }
}

fn serve(gate: &Gate, entrance: Entrance, path: &Path) -> Result<AbortHandle> {
    if let Some(dir) = path.parent() {
        make_private(dir)?;
    }
    // Left behind by a Gate that was stopped by force. The lock on the
    // directory says that nobody listens there.
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let listener = UnixListener::bind(path).map_err(|error| match error.kind() {
        ErrorKind::InvalidInput => {
            GateError::Configuration("the path of Gate's directory is too long for a socket")
        }
        kind => GateError::Io(kind),
    })?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let gate = gate.clone();
    let places = Arc::new(Semaphore::new(CALLERS));
    Ok(tokio::spawn(async move {
        loop {
            // Callers beyond these wait at their own entrance, so that one
            // run cannot use up the files Gate needs for everybody.
            let Ok(place) = Arc::clone(&places).acquire_owned().await else {
                return;
            };
            match listener.accept().await {
                Ok((stream, _)) => {
                    let (gate, entrance) = (gate.clone(), entrance.clone());
                    // A task of its own: a caller that goes away, or a run
                    // whose entrance closes, leaves no request half done.
                    tokio::spawn(async move {
                        attend(gate, entrance, stream).await;
                        drop(place);
                    });
                }
                // Such as too many open files, which passes.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    })
    .abort_handle())
}

async fn attend(gate: Gate, entrance: Entrance, stream: UnixStream) {
    // SAFETY: geteuid takes nothing and cannot fail.
    let own = unsafe { libc::geteuid() };
    if stream.peer_cred().is_ok_and(|peer| peer.uid() != own) {
        return;
    }
    let (from, mut to) = stream.into_split();
    let mut line = Vec::new();
    let mut from = BufReader::new(from.take(LONGEST_REQUEST));
    let read = tokio::time::timeout(PATIENCE, from.read_until(b'\n', &mut line)).await;
    let answer = match read {
        Ok(Ok(_)) if line.ends_with(b"\n") => match serde_json::from_slice::<Value>(&line) {
            Ok(request) => gate.call(&entrance, &request).await,
            Err(_) => Err(GateError::malformed("a request is one line of JSON")),
        },
        Ok(Ok(_)) if line.len() as u64 == LONGEST_REQUEST => {
            Err(GateError::malformed("the request is too long"))
        }
        // The caller went away before it had asked anything.
        _ => return,
    };
    let mut text = answer
        .unwrap_or_else(|error| error.to_response())
        .to_string();
    text.push('\n');
    let _ = tokio::time::timeout(PATIENCE, to.write_all(text.as_bytes())).await;
}

/// Sends one request to an entrance and returns the answer, an error from
/// Gate included.
pub async fn ask(path: &Path, request: &Value) -> Result<Value> {
    let mut stream = UnixStream::connect(path)
        .await
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound | ErrorKind::ConnectionRefused | ErrorKind::PermissionDenied => {
                GateError::NotRunning
            }
            kind => GateError::Io(kind),
        })?;
    stream.write_all(format!("{request}\n").as_bytes()).await?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await?;
    // Nothing came back: Gate stopped in between.
    serde_json::from_slice(&answer).map_err(|_| GateError::NotRunning)
}
