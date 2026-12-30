//! What tools are called for an AI, whose client takes only letters, digits,
//! `_` and `-` in a name.

use crate::account::Tool;
use crate::names::AccountId;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::Service;
use std::collections::BTreeSet;

/// Gate's own tools.
pub const OF_GATE: [&str; 4] = [
    "gate__accounts",
    "gate__call",
    "gate__calls",
    "gate__withdraw",
];

/// A tool as an AI is offered it.
#[derive(Debug, Clone, PartialEq)]
pub struct Offered {
    /// Never taken apart again: which tool it stands for is kept beside it.
    pub name: String,
    pub account_id: AccountId,
    pub account: String,
    pub service: String,
    pub tool: Tool,
}

/// Names the tools of an account. No name of an account has a `_`, so those of
/// two accounts are never alike.
pub(crate) fn of(account: &crate::store::Account, service: &dyn Service) -> Result<Vec<Offered>> {
    let mut taken: BTreeSet<String> = OF_GATE.map(Into::into).into();
    let mut offered = Vec::new();
    for (tool, reads) in service.actions() {
        let name = format!("{}__{}", account.name, tool.replace('.', "_"));
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_-".contains(&byte);
        if !name.bytes().all(plain) || !taken.insert(name.clone()) {
            return Err(GateError::Configuration(
                "two tools of an account would go by one name for an AI, or one by none",
            ));
        }
        offered.push(Offered {
            name,
            account_id: account.connection.as_str().into(),
            account: account.name.clone(),
            service: account.kind.clone(),
            tool: Tool {
                name: (*tool).into(),
                reads_only: Some(*reads),
                schema: service.schema(tool),
            },
        });
    }
    Ok(offered)
}
