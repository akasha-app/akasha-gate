use akasha_gate_connector::error::{GateError, Result};
use serde_json::Value;
use std::io::ErrorKind;
use std::path::Path;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

/// The environment variable that names a run's entrance. It is no secret.
pub const SOCKET_VARIABLE: &str = "AKASHA_GATE_SOCKET";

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
