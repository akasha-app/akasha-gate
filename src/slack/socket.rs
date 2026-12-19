//! The socket Slack delivers on.
//!
//! The loop is derived from `crates/gateway/src/gateway/receive/opened.rs` of
//! Famulen (<https://github.com/lambdalisue/famulen>, revision 3c8abbb),
//! Copyright (c) 2026 Alisue, under the MIT license reproduced in
//! `notices/famulen-MIT.txt`. Unlike there, an event is confirmed only after
//! it was kept, because Slack does not send a confirmed one again.

use super::{Workspace, words};
use crate::error::GateError;
use crate::service::{Ear, Press};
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
    // wait unconfirmed, while a pressed button is answered at once.
    let catching = async {
        match since {
            Some(since) => workspace.catch_up(&since, ear.as_ref()).await,
            None => Ok(()),
        }
    };
    tokio::pin!(catching);
    let mut caught_up = false;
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
                    take(workspace, ear.as_ref(), &event)?;
                    confirm(&mut socket, &event).await?;
                }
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
        take(workspace, ear.as_ref(), &event)?;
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
fn take(workspace: &Workspace, ear: &dyn Ear, event: &Value) -> Result<(), GateError> {
    let payload = &event["payload"];
    let profile = &workspace.profile;
    if event["type"] == "events_api" {
        let message = &payload["event"];
        if payload["team_id"] == profile.team.as_str()
            && message["type"] == "message"
            && let Some(arrival) = words::arrival(&workspace.account, profile, message)
        {
            ear.arrived(vec![arrival])?;
        }
    } else if event["type"] == "interactive"
        && let Some(press) = press(workspace, payload)
    {
        ear.pressed(&press)?;
    }
    Ok(())
}

/// A button of a question, pressed by the person in the direct conversation.
fn press(workspace: &Workspace, payload: &Value) -> Option<Press> {
    let profile = &workspace.profile;
    let from_person = payload["type"] == "block_actions"
        && payload["team"]["id"] == profile.team.as_str()
        && payload["user"]["id"] == profile.person.as_str()
        && payload["channel"]["id"] == profile.channel.as_str();
    if !from_person {
        return None;
    }
    let action = payload["actions"].as_array()?.first()?;
    let yes = match action["action_id"].as_str()? {
        super::show::YES => true,
        super::show::NO => false,
        _ => return None,
    };
    let (request, round) = action["value"].as_str()?.split_once('@')?;
    Some(Press {
        request: request.parse().ok()?,
        round: round.parse().ok()?,
        at: payload["container"]["message_ts"].as_str()?.into(),
        yes,
    })
}
