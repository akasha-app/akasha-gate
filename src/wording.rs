//! The texts that are sent to a service.

use crate::error::{GateError, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The services name no limit in their documentation. One that is met is
/// refused by them.
const LONGEST_TEXT: usize = 60_000;

pub(crate) fn check_length(text: &str) -> Result<()> {
    match text.chars().count() > LONGEST_TEXT {
        true => Err(GateError::malformed(
            "text must be at most 60000 characters",
        )),
        false => Ok(()),
    }
}

/// Tells later whether texts are still those the person saw.
pub(crate) fn fingerprint(texts: &[&Value]) -> String {
    let hash = Sha256::digest(json!(texts).to_string().as_bytes());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}
