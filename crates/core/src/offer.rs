//! What tools are called for an AI, whose client takes only letters, digits,
//! `_` and `-` in a name.

use crate::names::AccountId;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Service, Tool};
use std::collections::BTreeMap;

/// Gate's own tools.
pub const OF_GATE: [&str; 4] = [
    "gate__accounts",
    "gate__call",
    "gate__calls",
    "gate__withdraw",
];

/// The longest name the protocol lets a tool have.
const LONGEST_NAME: usize = 128;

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

fn name_of(account: &str, tool: &str) -> String {
    format!("{account}__{}", tool.replace('.', "_"))
}

fn can_be_called(name: &str, tool: &Tool) -> bool {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_-".contains(&byte);
    let properties = tool.schema.get("properties");
    !tool.name.is_empty()
        && name.len() <= LONGEST_NAME
        && name.bytes().all(plain)
        && tool.schema.is_object()
        && properties.is_none_or(|properties| {
            // Gate takes a field of this name for itself.
            properties.is_object() && properties.get("gate").is_none()
        })
}

/// Names the tools an account has now. No name of an account has a `_`, so those
/// of two accounts are never alike. One that cannot be called by a name of its
/// own is left out, and so is every other that would share the name.
pub(crate) fn of(
    account: &str,
    connection: &str,
    kind: &str,
    service: &dyn Service,
) -> Vec<Offered> {
    let tools = service.tools();
    let mut taken: BTreeMap<String, usize> = OF_GATE.map(|name| (name.into(), 1)).into();
    for tool in &tools {
        *taken.entry(name_of(account, &tool.name)).or_default() += 1;
    }
    let offered = tools.into_iter().map(|tool| Offered {
        name: name_of(account, &tool.name),
        account_id: connection.into(),
        account: account.into(),
        service: kind.into(),
        tool,
    });
    offered
        .filter(|one| taken[&one.name] == 1 && can_be_called(&one.name, &one.tool))
        .collect()
}

/// Fails where a connector with tools of its own has some that cannot all be
/// offered. What a service tells keeps no account from opening.
pub(crate) fn check(account: &str, service: &dyn Service) -> Result<()> {
    if service.tells_tools() || of(account, "", "", service).len() == service.tools().len() {
        return Ok(());
    }
    Err(GateError::Configuration(
        "two tools of an account would go by one name for an AI, or one by none",
    ))
}
