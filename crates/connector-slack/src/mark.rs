//! The mark Gate leaves in a message, to find it again when the answer to
//! posting it was lost.
//!
//! Not tried against Slack: its documentation contradicts itself on whether
//! message metadata is accepted with an app's ordinary token. Everything that
//! depends on it is in this file. When it is refused the message is posted
//! without, and an unknown outcome is then settled by the text alone.
//!
//! Its documentation says that a message keeps its metadata when `chat.update`
//! sends none, and that only an app-level token may send some there. So an
//! update sends none, and relies on the mark staying. That was not tried
//! either.

use serde_json::{Value, json};

const EVENT: &str = "akasha_gate_message";

pub(super) fn metadata(mark: &str) -> String {
    json!({ "event_type": EVENT, "event_payload": { "mark": mark } }).to_string()
}

/// Whether Slack refused a message because of its metadata.
pub(super) fn is_refused(why: &str) -> bool {
    why.contains("metadata")
}

pub(super) fn is_marked(message: &Value) -> bool {
    message["metadata"]["event_type"] == EVENT
}

pub(super) fn is_in(message: &Value, mark: &str) -> bool {
    is_marked(message) && message["metadata"]["event_payload"]["mark"] == mark
}
