//! The socket the person's command reaches a running Gate by.

use crate::gate::Gate;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_vault::root::{local, make_private};
use serde_json::Value;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tokio::task::AbortHandle;

const LONGEST_REQUEST: u64 = 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(30);
/// How many callers are served at once.
const CALLERS: usize = 16;

/// The socket below Gate's directory.
pub fn socket(dir: &Path) -> PathBuf {
    local(dir).join("entrances").join("person.sock")
}

/// Sends one request to a running Gate and returns its answer, an error of
/// Gate's included.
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

/// The length of the path the socket of Gate in `dir` will have.
pub fn longest_socket(dir: &Path) -> usize {
    socket(dir).as_os_str().len()
}

#[derive(Default)]
pub(crate) struct Door(Mutex<Option<AbortHandle>>);

impl Door {
    pub fn open(&self, gate: &Gate, dir: &Path) -> Result<()> {
        let door = serve(gate, &socket(dir))?;
        let before = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(door);
        if let Some(before) = before {
            before.abort();
        }
        Ok(())
    }

    pub fn close(&self) {
        let mut door = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(door) = door.take() {
            door.abort();
        }
    }
}

fn serve(gate: &Gate, path: &Path) -> Result<AbortHandle> {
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
            // Callers beyond these wait, so that no program can use up the
            // files Gate needs.
            let Ok(place) = Arc::clone(&places).acquire_owned().await else {
                return;
            };
            match listener.accept().await {
                Ok((stream, _)) => {
                    let here = gate.clone();
                    // A task of its own: a caller that goes away leaves no
                    // request half done.
                    gate.work("commands", async move {
                        attend(here, stream).await;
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

async fn attend(gate: Gate, stream: UnixStream) {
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
            Ok(request) => gate.command(&request).await,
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
