//! The socket Slack delivers on.
//!
//! An event is confirmed only after it was kept, because Slack does not send a
//! confirmed one again.

use super::Workspace;
use akasha_gate_connector::error::GateError;
use akasha_gate_connector::service::Ear;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio_tungstenite::tungstenite::Message;

/// Why a socket ended. Nothing of what came over it is in here.
#[derive(Debug, thiserror::Error)]
enum Ended {
    #[error("{0}")]
    Gate(#[from] GateError),
    #[error("the socket broke")]
    Broke,
    #[error("the socket did not open in time")]
    Slow,
    #[error("the socket went dead")]
    Dead,
}

impl From<tokio_tungstenite::tungstenite::Error> for Ended {
    fn from(_: tokio_tungstenite::tungstenite::Error) -> Self {
        Self::Broke
    }
}

/// Tells the ear that the connection is gone, however it went.
struct Standing(Arc<dyn Ear>);

impl Drop for Standing {
    fn drop(&mut self) {
        self.0.disconnected();
    }
}

pub(super) async fn listen(workspace: Arc<Workspace>, ear: Arc<dyn Ear>) {
    loop {
        if let Err(why) = listen_once(&workspace, &ear).await {
            eprintln!(
                "akasha-gate: {}: {why}; opening it again",
                workspace.account
            );
        }
        tokio::time::sleep(workspace.retry).await;
    }
}

async fn listen_once(workspace: &Workspace, ear: &Arc<dyn Ear>) -> Result<(), Ended> {
    let quiet = workspace.quiet;
    let opening = async {
        let url = workspace
            .client
            .open_socket()
            .await
            .map_err(GateError::from)?;
        let (socket, _) = tokio_tungstenite::connect_async(url).await?;
        Ok::<_, Ended>(socket)
    };
    let mut socket = tokio::time::timeout(quiet, opening)
        .await
        .map_err(|_| Ended::Slow)??;
    let _standing = Standing(Arc::clone(ear));
    let since = ear.connected()?;
    // What was missed comes before what is new. Until it is in, new messages
    // wait unconfirmed.
    let catching = async {
        match since {
            Some(since) => workspace.catch_up(&since, ear.as_ref()).await,
            None => Ok(()),
        }
    };
    tokio::pin!(catching);
    let mut caught_up = false;
    // Nothing waits for this one.
    let looking = workspace.look_for_channels(ear.as_ref());
    tokio::pin!(looking);
    let mut looked = false;
    let mut waiting: Vec<Value> = Vec::new();
    // A network that changed under the socket closes nothing: reading alone
    // would wait on the dead connection forever.
    let mut asked = false;
    loop {
        let frame = tokio::select! {
            caught = &mut catching, if !caught_up => {
                match caught {
                    Ok(()) => {}
                    // Such as a missing permission, which opening the socket
                    // again would not mend.
                    Err(GateError::ServiceRefused(why)) => ear.missed(&why)?,
                    Err(error) => return Err(error.into()),
                }
                caught_up = true;
                for event in std::mem::take(&mut waiting) {
                    take(workspace, ear.as_ref(), &event).await?;
                    confirm(&mut socket, &event).await?;
                }
                continue;
            }
            () = &mut looking, if !looked => {
                looked = true;
                continue;
            }
            frame = tokio::time::timeout(quiet, socket.next()) => match frame {
                Ok(Some(frame)) => frame?,
                Ok(None) => return Ok(()),
                Err(_) if asked => return Err(Ended::Dead),
                Err(_) => {
                    socket.send(Message::Ping(Default::default())).await?;
                    asked = true;
                    continue;
                }
            },
        };
        asked = false;
        ear.heard();
        let text = match frame {
            Message::Text(text) => text,
            Message::Ping(payload) => {
                socket.send(Message::Pong(payload)).await?;
                continue;
            }
            Message::Close(_) => return Ok(()),
            _ => continue,
        };
        let Ok(event) = serde_json::from_str::<Value>(text.as_str()) else {
            continue;
        };
        if event["type"] == "disconnect" {
            return Ok(());
        }
        if !caught_up && event["type"] == "events_api" {
            waiting.push(event);
            continue;
        }
        take(workspace, ear.as_ref(), &event).await?;
        confirm(&mut socket, &event).await?;
    }
}

/// Tells Slack that an event was kept.
async fn confirm<S>(socket: &mut S, event: &Value) -> Result<(), Ended>
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    if let Some(envelope) = event["envelope_id"].as_str() {
        let confirmation = json!({ "envelope_id": envelope }).to_string();
        socket.send(Message::Text(confirmation.into())).await?;
    }
    Ok(())
}

/// Keeps what an event holds. When this fails the event stays unconfirmed.
async fn take(workspace: &Workspace, ear: &dyn Ear, event: &Value) -> Result<(), GateError> {
    let payload = &event["payload"];
    let profile = &workspace.profile;
    if event["type"] == "events_api" {
        let message = &payload["event"];
        if payload["team_id"] != profile.team.as_str() {
            return Ok(());
        }
        match message["type"].as_str() {
            Some("message") => {
                let messages = std::slice::from_ref(message);
                workspace.hand_on(ear, messages).await?;
            }
            Some("channel_created") => {
                let made = workspace.made(&message["channel"]).await;
                ear.changed(made.into_iter().collect())?;
            }
            _ => {}
        }
    }
    Ok(())
}
