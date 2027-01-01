//! What is written of a service in the place of code.

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::Target;
use akasha_gate_connector_mcp::is_private;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use url::Url;

/// More than any id or name takes. What is longer is a text, which belongs
/// neither in a target nor in the ledger.
const LONGEST_NAME: usize = 200;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Description {
    /// Where the MCP server of the service is.
    pub address: Url,
    #[serde(default)]
    pub client: Client,
    /// By the name of the tool.
    #[serde(default)]
    tools: BTreeMap<String, Meaning>,
}

/// As whom Gate asks the service for the leave of the person.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Client {
    /// As one Gate registers by itself.
    #[default]
    Registered,
    /// As one the person registered there.
    Own,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Meaning {
    /// The argument that says where the tool does what it does.
    target: String,
}

impl Description {
    pub fn read(description: &Value) -> Result<Self> {
        // What does not fit could be quoted in the reason.
        let description = Self::deserialize(description).map_err(|_| {
            GateError::malformed("the description has a field it cannot have, or no address")
        })?;
        // The id of a target could not be told from that of another.
        if description
            .tools
            .values()
            .any(|one| one.target.contains(':'))
        {
            return Err(GateError::malformed(
                "a target cannot be an argument with a colon in its name",
            ));
        }
        let address = &description.address;
        let is_plain = address.username().is_empty()
            && address.password().is_none()
            && address.fragment().is_none();
        match is_private(address) && is_plain {
            true => Ok(description),
            false => Err(GateError::malformed(
                "the address must be an https one, or an http one on this computer, without a \
                 name or a password in it",
            )),
        }
    }

    /// Where this call goes, as far as the description tells.
    pub fn target(&self, tool: &str, given: &Map<String, Value>) -> Option<Target> {
        let argument = &self.tools.get(tool)?.target;
        match given.get(argument)? {
            Value::String(name) => target(argument, name),
            Value::Number(number) => target(argument, &number.to_string()),
            _ => None,
        }
    }

    /// What the id of a target stands for.
    pub fn target_by_id(&self, id: &str) -> Option<Target> {
        let mut arguments = self.tools.values().map(|one| &one.target);
        arguments.find_map(|argument| {
            let name = id.strip_prefix(argument.as_str())?.strip_prefix(':')?;
            target(argument, name)
        })
    }
}

/// The name is as it was written, and nobody asked the service for it.
fn target(argument: &str, name: &str) -> Option<Target> {
    let is_name = !name.trim().is_empty()
        && name.chars().count() <= LONGEST_NAME
        && !name.chars().any(char::is_control);
    is_name.then(|| Target {
        id: format!("{argument}:{name}"),
        name: name.into(),
        // Another name can mean the same place.
        unsure: true,
        ..Target::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target_of(given: Value) -> Option<String> {
        let description = json!({
            "address": "https://mcp.example/mcp",
            "tools": { "pin": { "target": "wall" } },
        });
        let description = Description::read(&description).unwrap();
        let target = description.target("pin", given.as_object().unwrap())?;
        assert_eq!(description.target_by_id(&target.id), Some(target.clone()));
        Some(target.id)
    }

    #[test]
    fn a_target_is_what_the_named_argument_holds_where_that_is_a_name() {
        assert_eq!(target_of(json!({ "wall": "north" })).unwrap(), "wall:north");
        assert_eq!(target_of(json!({ "wall": 7 })).unwrap(), "wall:7");
        for nowhere in [
            json!({}),
            json!({ "wall": null }),
            json!({ "wall": " " }),
            json!({ "wall": ["north", "south"] }),
            json!({ "wall": "Dear Mika,\nit is dry." }),
            json!({ "wall": "a".repeat(201) }),
            json!({ "walls": "north" }),
        ] {
            assert_eq!(target_of(nowhere.clone()), None, "{nowhere}");
        }
    }

    #[test]
    fn only_an_address_nobody_can_listen_in_on_is_taken() {
        for (address, is_taken) in [
            ("https://mcp.example/mcp", true),
            ("http://localhost:4000/mcp", true),
            ("http://127.0.0.1:4000/mcp", true),
            ("http://mcp.example/mcp", false),
            ("https://rin:secret@mcp.example/mcp", false),
            ("file:///etc/passwd", false),
            ("mcp.example", false),
        ] {
            let read = Description::read(&json!({ "address": address }));
            assert_eq!(read.is_ok(), is_taken, "{address}");
        }
    }

    #[test]
    fn a_description_that_says_something_unknown_is_refused_without_quoting_it() {
        for wrong in [
            json!({}),
            json!("https://mcp.example/mcp"),
            json!({ "address": "https://mcp.example/mcp", "secret-field": 1 }),
            json!({ "address": "https://mcp.example/mcp", "client": "secret-kind" }),
            json!({ "address": "https://mcp.example/mcp",
                    "tools": { "pin": { "target": "wall", "secret-field": true } } }),
            json!({ "address": "https://mcp.example/mcp",
                    "tools": { "pin": { "target": "wall:secret" } } }),
        ] {
            let refused = Description::read(&wrong).unwrap_err();
            assert!(!refused.to_string().contains("secret"), "{refused}");
        }
    }
}
