//! Requests that have no answer yet, so that a client can give one up.
//!
//! In the revision `2025-11-25` a client does so by another request, and may
//! keep the connection of the first. Without a session, only the work it is for
//! and the number the client gave it tell which one is meant.

use akasha_gate_core::Asker;
use rmcp::model::{ClientJsonRpcMessage, ClientNotification, RequestId};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::Notify;

/// The request that a client gives up by this.
pub fn given_up_by(body: &[u8]) -> Option<RequestId> {
    match serde_json::from_slice(body).ok()? {
        ClientJsonRpcMessage::Notification(said) => match said.notification {
            ClientNotification::CancelledNotification(cancelled) => cancelled.params.request_id,
            _ => None,
        },
        _ => None,
    }
}

struct One {
    asker: Asker,
    id: RequestId,
    given_up: Notify,
}

#[derive(Clone, Default)]
pub struct Underway(Arc<Mutex<Vec<Arc<One>>>>);

pub struct Entered {
    one: Arc<One>,
    underway: Underway,
}

impl Underway {
    pub fn enter(&self, asker: &Asker, id: RequestId) -> Entered {
        let one = Arc::new(One {
            asker: asker.clone(),
            id,
            given_up: Notify::new(),
        });
        self.all(|all| all.push(one.clone()));
        Entered {
            one,
            underway: self.clone(),
        }
    }

    /// Gives a request up. Two clients of one work can use the same number, and
    /// then nobody knows whose is meant.
    pub fn give_up(&self, asker: &Asker, id: &RequestId) {
        self.all(|all| {
            let mut meant = all
                .iter()
                .filter(|one| one.asker == *asker && one.id == *id);
            if let (Some(one), None) = (meant.next(), meant.next()) {
                one.given_up.notify_one();
            }
        });
    }

    fn all<T>(&self, act: impl FnOnce(&mut Vec<Arc<One>>) -> T) -> T {
        act(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Entered {
    pub async fn given_up(&self) {
        self.one.given_up.notified().await;
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        self.underway
            .all(|all| all.retain(|one| !Arc::ptr_eq(one, &self.one)));
    }
}
