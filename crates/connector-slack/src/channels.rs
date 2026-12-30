//! Telling of a public channel that somebody makes.
//!
//! The event tells of it at once, where the app is subscribed to it. An app the
//! person made before it was in the definition is not, and what happens while no
//! socket stands is sent to nobody. So the list is compared with what was known
//! whenever a socket was opened.

use super::client::Trouble;
use super::{Shown, Workspace, is_id};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Change, Ear, Item, Side, Target};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

/// Under what name it is kept up to when the channels are known.
const KNOWN: &str = "channels";
/// How much later than it was made a channel can show up in the list, the clocks
/// of Slack and of this computer included.
const LATE: i64 = 10 * 60;
const LONGEST_REST: Duration = Duration::from_secs(24 * 60 * 60);

/// In seconds, as Slack says when a channel was made.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Known {
    /// When Gate first wanted to look. What is older was there before.
    first: i64,
    until: i64,
}

impl Workspace {
    /// Looks for new channels until that worked once.
    pub async fn look_for_channels(&self, ear: &dyn Ear) {
        while let Err(why) = self.compare_channels(ear).await {
            eprintln!(
                "akasha-gate: {}: the channels cannot be looked at: {why}",
                self.account
            );
            // Such as a missing permission, which asking again would not mend.
            if matches!(why, GateError::ServiceRefused(_)) {
                return;
            }
        }
    }

    /// Hands over the channels made since the list was last looked at.
    async fn compare_channels(&self, ear: &dyn Ear) -> Result<()> {
        let next = || {
            self.look_next
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        let at = *next();
        if let Some(at) = at {
            tokio::time::sleep_until(at.into()).await;
        }
        // A socket that breaks again and again is no reason to ask as often.
        *next() = Some(Instant::now() + self.quiet * 4);
        let now = Timestamp::now().as_second();
        let kept = self.memory.recall(KNOWN)?;
        let known = match kept.and_then(|known| serde_json::from_str(&known).ok()) {
            Some(known) => known,
            None => {
                let known = Known {
                    first: now,
                    until: now,
                };
                self.memory.remember(KNOWN, &json!(known).to_string())?;
                known
            }
        };
        let form = [
            ("types", "public_channel"),
            ("exclude_archived", "true"),
            ("limit", "200"),
        ];
        let list = "conversations.list";
        let listed = self.client.pages(list, &form, "channels", 50).await;
        if let Err(Trouble::Limited(wait)) = &listed {
            *next() = Some(Instant::now() + (*wait).clamp(self.quiet, LONGEST_REST));
        }
        let channels = listed?;
        let since = known.first.max(known.until - LATE);
        let mut changes = Vec::new();
        for channel in &channels {
            if channel["created"].as_i64() >= Some(since) {
                changes.extend(self.made(channel).await);
            }
        }
        ear.changed(changes)?;
        let known = Known {
            until: known.until.max(now),
            ..known
        };
        self.memory.remember(KNOWN, &json!(known).to_string())?;
        *next() = Some(Instant::now() + self.quiet);
        Ok(())
    }

    /// Tells of a channel as Slack shows it.
    pub async fn made(&self, channel: &Value) -> Option<Change> {
        let id = channel["id"].as_str().filter(|id| is_id(id, "C"))?;
        let name = channel["name"].as_str()?;
        let creator = channel["creator"].as_str().filter(|id| is_id(id, "UW"));
        let who = async {
            match creator {
                Some(creator) => self.known(creator).await,
                None => Shown::default(),
            }
        };
        let team = &self.profile.team;
        let (who, place) = tokio::join!(who, self.known(team));
        Some(Change {
            id: format!("channel:{id}:created"),
            at: channel["created"]
                .as_i64()
                .and_then(|at| Timestamp::from_second(at).ok())
                .unwrap_or_else(Timestamp::now),
            what: "created".into(),
            item: Item {
                id: id.into(),
                kind: "channel".into(),
                name: Some(format!("#{name}")),
                title: name.into(),
                ..Item::default()
            },
            target: Target {
                id: team.clone(),
                name: place.name.unwrap_or_else(|| team.clone()),
                ..Target::default()
            },
            user: creator.map(Into::into),
            user_name: who.name,
            by: match who.is_program {
                Some(false) if creator == Some(&self.profile.person) => Some(Side::Person),
                Some(false) => Some(Side::Other),
                _ => None,
            },
            text: String::new(),
            link: None,
            for_person: false,
            reason: None,
            own: None,
        })
    }
}
