//! The texts that are sent to a service.

use crate::error::{GateError, Result};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// The services name no limit in their documentation. One that is met is
/// refused by them.
const LONGEST_TEXT: usize = 60_000;

pub fn check_length(text: &str) -> Result<()> {
    match text.chars().count() > LONGEST_TEXT {
        true => Err(GateError::malformed(
            "text must be at most 60000 characters",
        )),
        false => Ok(()),
    }
}

/// Tells later whether texts are still those the person saw.
pub fn fingerprint(texts: &[&Value]) -> String {
    let hash = Sha256::digest(json!(texts).to_string().as_bytes());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The whole of what is sent, for the person to read.
pub fn shown(given: &Map<String, Value>) -> String {
    let long = |value: &Value| value.as_str().is_some_and(|text| text.contains('\n'));
    let (long, short): (Vec<_>, Vec<_>) = given.iter().partition(|(_, value)| long(value));
    let short = short.into_iter().map(|(name, value)| match value {
        Value::String(text) => format!("{name}: {text}"),
        Value::Array(_) | Value::Object(_) => format!("{name}:\n{value:#}"),
        value => format!("{name}: {value}"),
    });
    let long = long
        .into_iter()
        .map(|(name, value)| format!("{name}:\n{}", value.as_str().unwrap_or_default()));
    short.chain(long).collect::<Vec<_>>().join("\n")
}
