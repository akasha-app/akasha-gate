//! What is done to messages this app posted, and the status of a thread.
//!
//! Not tried against Slack: its documentation says that a thread keeps a
//! placeholder where the message it began with was deleted, and not what that
//! looks like. Any message there that this app did not post is taken for it.
//! Nor does it say which texts it gives back otherwise than they were sent. One
//! that Gate does not know again leaves an update `unknown`.
//! The documentation of `chat.update` asks for `as_user` with the token of a
//! bot, and that of the scope `chat:write` for nothing. Gate leaves it out.

use super::client::Trouble;
use super::{Workspace, is_time};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::input::Fields;
use akasha_gate_connector::service::{Caller, Facts, Plan, Reference, Sent, Target};
use akasha_gate_connector::twins::same_text;
use serde_json::{Value, json};

pub(super) const UPDATE: &[&str] = &["in", "message", "text"];
pub(super) const REMOVE: &[&str] = &["in", "message"];
pub(super) const STATUS: &[&str] = &["in", "thread", "text"];

/// Slack takes less in `chat.update` than in `chat.postMessage`.
const LONGEST_UPDATE: usize = 4_000;
const LONGEST_STATUS: usize = 50;

/// What was done to a message is not the message: the call that posted it goes
/// by the message itself, and is looked for and answered by that.
pub(super) const UPDATED: &str = ":update";
pub(super) const REMOVED: &str = ":remove";

impl Workspace {
    pub(super) async fn plan_change(
        &self,
        action: &str,
        input: &Value,
        caller: &Caller,
    ) -> Result<Plan> {
        let updates = action == "message.update";
        let fields = Fields::of(input, if updates { UPDATE } else { REMOVE })?;
        let text = match updates {
            true => Some(fields.need("text")?),
            false => None,
        };
        if text.is_some_and(|text| text.chars().count() > LONGEST_UPDATE) {
            return Err(GateError::malformed(
                "text must be at most 4000 characters in place of another",
            ));
        }
        let message = fields.need("message")?;
        let (target, _) = self.place(fields.get("in"), caller).await?;
        let time = match message.split_once('/') {
            Some((channel, time)) if channel == target.id => {
                time.strip_suffix(UPDATED).unwrap_or(time)
            }
            Some(_) => {
                return Err(GateError::malformed(
                    "message must be in the conversation that `in` names",
                ));
            }
            None => message,
        };
        if !is_time(time) {
            return Err(GateError::malformed(
                "message must be the time of a message, such as 1797671857.904840",
            ));
        }
        let there = self
            .message(&target.id, time)
            .await?
            .ok_or(GateError::UnknownTarget)?;
        if !self.has_posted(&there) {
            return Err(GateError::NotAllowed);
        }
        let begun = there["thread_ts"].as_str().unwrap_or(time);
        let private = target.id == self.profile.channel;
        if private {
            self.own_thread(Some(begun.into()), caller)?;
        }
        let what = match updates {
            true => "Word a message anew",
            false => "Take a message away",
        };
        let summary = match private {
            true => what.into(),
            false => format!("{what}: {}", self.link(&target.id, time).await?),
        };
        let (reach, notifies) = match (private, text) {
            (true, _) => (None, Vec::new()),
            (false, None) => (self.reach_or_doubt(&target.id).await?, Vec::new()),
            (false, Some(text)) => (
                self.reach_or_doubt(&target.id).await?,
                self.notified(text).await?,
            ),
        };
        let mut payload = json!({
            "action": action, "channel": target.id, "message": time,
        });
        if let Some(text) = text {
            payload["text"] = text.into();
        }
        Ok(Plan {
            knows_tool: true,
            action: action.into(),
            reach,
            facts: Facts {
                only_reads: Some(false),
                reaches_others: Some(!private),
                can_be_undone: Some(updates && private),
            },
            summary,
            notifies: Some(notifies),
            shows: text
                .or(there["text"].as_str())
                .unwrap_or_default()
                .to_owned(),
            payload,
            text_at: text.map(|_| "/text".into()),
            target: Some(Target {
                thread: Some(begun.to_owned()).filter(|begun| begun != time),
                ..target
            }),
            claimed: Default::default(),
        })
    }

    pub(super) async fn plan_status(&self, input: &Value, caller: &Caller) -> Result<Plan> {
        let fields = Fields::of(input, STATUS)?;
        // Between these Slack writes links and mentions.
        let text = fields.get("text").map(|text| text.replace(['<', '>'], ""));
        if let Some(text) = &text {
            // Sent empty it would take the status away.
            if text.trim().is_empty() || text.chars().count() > LONGEST_STATUS {
                return Err(GateError::malformed(
                    "text must be 1 to 50 characters, without < and >",
                ));
            }
        }
        let (target, home) = self.place(fields.get("in"), caller).await?;
        let private = target.id == self.profile.channel;
        let mut thread = fields.get("thread").map(str::to_owned).or(home);
        if thread.as_deref().is_some_and(|thread| !is_time(thread)) {
            return Err(GateError::malformed(
                "thread must be the time of a message, such as 1797671857.904840",
            ));
        }
        if private {
            thread = self.own_thread(thread, caller)?;
        }
        let Some(thread) = thread else {
            return Err(GateError::malformed("input needs `thread`"));
        };
        let mut summary = match text {
            Some(_) => "Show that something is under way".to_owned(),
            None => "Take away what is shown as under way".to_owned(),
        };
        let mut reach = None;
        if !private {
            let link = self.link(&target.id, &thread).await?;
            summary = format!("{summary} in the thread {link}");
            reach = self.reach_or_doubt(&target.id).await?;
        }
        Ok(Plan {
            knows_tool: true,
            action: "status.show".into(),
            reach,
            facts: Facts {
                only_reads: Some(false),
                reaches_others: Some(!private),
                can_be_undone: Some(true),
            },
            summary,
            notifies: Some(Vec::new()),
            shows: text.clone().unwrap_or_default(),
            payload: json!({
                "action": "status.show", "channel": target.id, "thread": thread, "text": text,
            }),
            text_at: text.map(|_| "/text".into()),
            target: Some(Target {
                thread: Some(thread),
                ..target
            }),
            claimed: Default::default(),
        })
    }

    /// The message of that time, also where it is a reply. Nothing where Slack
    /// says that there is none.
    async fn message(&self, channel: &str, time: &str) -> Result<Option<Value>> {
        let form = [
            ("channel", channel),
            ("ts", time),
            ("oldest", time),
            ("latest", time),
            ("inclusive", "true"),
            ("limit", "200"),
        ];
        let found = self
            .client
            .pages("conversations.replies", &form, "messages", 50)
            .await;
        match found {
            Ok(messages) => Ok(messages.into_iter().find(|one| one["ts"] == time)),
            Err(Trouble::Refused(why)) if why == "thread_not_found" => Ok(None),
            Err(trouble) => Err(trouble.into()),
        }
    }

    /// Slack also tells in the app's name that something happened, such as
    /// that it joined.
    fn has_posted(&self, message: &Value) -> bool {
        self.is_own(message)
            && matches!(
                message["subtype"].as_str(),
                None | Some("bot_message" | "thread_broadcast")
            )
    }

    pub(super) async fn update(&self, payload: &Value) -> Sent {
        let (channel, time) = place_in(payload);
        let form = [
            ("channel", channel),
            ("ts", time),
            ("text", payload["text"].as_str().unwrap_or_default()),
            // Left out, it is not the same here as for a new message.
            ("parse", "none"),
        ];
        match self.client.call("chat.update", &form).await {
            Ok(_) => Sent::Done(self.updated(channel, time).await),
            Err(trouble) => trouble.into(),
        }
    }

    pub(super) async fn remove(&self, payload: &Value) -> Sent {
        let (channel, time) = place_in(payload);
        let form = [("channel", channel), ("ts", time)];
        match self.client.call("chat.delete", &form).await {
            Ok(_) => Sent::Done(removed(channel, time)),
            Err(trouble) => trouble.into(),
        }
    }

    pub(super) async fn show_status(&self, payload: &Value) -> Sent {
        let channel = payload["channel"].as_str().unwrap_or_default();
        let thread = payload["thread"].as_str().unwrap_or_default();
        let text = payload["text"].as_str().unwrap_or_default();
        let loading = json!([text]).to_string();
        let mut form = vec![
            ("channel_id", channel),
            ("thread_ts", thread),
            ("status", text),
        ];
        // Slack puts a wording of its own in the place of the status, and
        // shows only a loading message as it stands.
        if !text.is_empty() {
            form.push(("loading_messages", &loading));
        }
        // The newer agents.sessions.setStatus takes no text of one's own and
        // needs the agent feature of Slack.
        match self.client.call("assistant.threads.setStatus", &form).await {
            Ok(_) => Sent::Done(Reference {
                // The message the thread began with is not what Gate made.
                id: format!("{channel}/{thread}:status"),
                link: None,
            }),
            Err(trouble) => trouble.into(),
        }
    }

    async fn updated(&self, channel: &str, time: &str) -> Reference {
        let message = self.reference_to(channel, time).await;
        Reference {
            id: message.id + UPDATED,
            ..message
        }
    }

    /// When it was asked for, the message was there and read otherwise. It
    /// hardly matters who saw to that it is as wanted now.
    pub(super) async fn find_change(&self, payload: &Value) -> Result<Option<Reference>> {
        let (channel, time) = place_in(payload);
        let there = self
            .message(channel, time)
            .await?
            .filter(|message| self.has_posted(message));
        Ok(match (payload["action"] == "message.update", there) {
            (true, Some(message)) if reads(&message["text"], &payload["text"]) => {
                Some(self.updated(channel, time).await)
            }
            (false, None) => Some(removed(channel, time)),
            _ => None,
        })
    }
}

fn place_in(payload: &Value) -> (&str, &str) {
    let field = |name: &str| payload[name].as_str().unwrap_or_default();
    (field("channel"), field("message"))
}

fn removed(channel: &str, time: &str) -> Reference {
    Reference {
        id: format!("{channel}/{time}{REMOVED}"),
        link: None,
    }
}

/// Whether this is the text that was sent. Slack wants `&`, `<` and `>` escaped
/// where they stand for themselves, so either form can come back.
fn reads(there: &Value, sent: &Value) -> bool {
    let plain = |text: &Value| {
        let text = text.as_str().unwrap_or_default();
        let text = text.replace("&lt;", "<").replace("&gt;", ">");
        Value::from(text.replace("&amp;", "&"))
    };
    same_text(&plain(there), &plain(sent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_known_again_however_slack_escapes_it() {
        for (there, sent, same) in [
            ("ink &amp; paper", "ink & paper", true),
            ("ink &amp; paper", "ink &amp; paper", true),
            ("5 &lt; 6", "5 < 6", true),
            ("ink", "paper", false),
            ("@UMIKA", "<@UMIKA>", false),
        ] {
            assert_eq!(reads(&json!(there), &json!(sent)), same, "{there}");
        }
    }
}
