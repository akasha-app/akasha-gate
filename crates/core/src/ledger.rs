//! Everything that happened, as it is shown. No text is ever written into it.

use crate::names::CallId;
use jiff::Timestamp;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub n: u64,
    pub at: Timestamp,
    pub event: String,
    pub call: Option<CallId>,
    #[serde(flatten)]
    pub detail: Value,
}

/// Which entries to show. The latest are chosen, and come oldest first.
#[derive(Debug, Clone, Default)]
pub struct LedgerFilter {
    pub call: Option<CallId>,
    /// Only entries with a smaller `n`.
    pub before: Option<u64>,
    /// 50 where it is unset.
    pub limit: Option<usize>,
}
