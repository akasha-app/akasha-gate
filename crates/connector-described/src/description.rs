//! What is written of a service in the place of code.

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Item, Target};
use akasha_gate_connector::wording::fingerprint;
use akasha_gate_connector_mcp::is_private;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::num::NonZeroU16;
use std::time::Duration;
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
    /// The permissions Gate asks for, in the place of those the service names.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// What else this service wants to be told where the person gives the leave.
    #[serde(default)]
    pub authorize: BTreeMap<String, String>,
    /// By the name of the tool.
    #[serde(default)]
    tools: BTreeMap<String, Meaning>,
    /// How Gate finds out what is new there.
    pub watch: Option<Watch>,
}

/// What Gate itself says where the person gives the leave.
const SAID_BY_GATE: [&str; 11] = [
    "response_type",
    "response_mode",
    "client_id",
    "redirect_uri",
    "state",
    "code_challenge",
    "code_challenge_method",
    "resource",
    "scope",
    "request",
    "request_uri",
];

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

/// A tool that reads, to be called again and again.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    pub tool: String,
    #[serde(default)]
    pub arguments: Map<String, Value>,
    /// How many minutes lie between two calls.
    minutes: NonZeroU16,
    /// Where the list is in what the tool gives back.
    items: Pointer,
    /// What an item is, such as `issue`.
    kind: String,
    id: Pointer,
    /// Tells when the item was last changed. Without it everything in the item
    /// counts.
    changed: Option<Pointer>,
    title: Option<Pointer>,
    state: Option<Pointer>,
    link: Option<Pointer>,
    text: Option<Pointer>,
    /// Whether that is only the beginning of what was written.
    #[serde(default)]
    cut: bool,
    /// Who did it.
    pub by: Option<Pointer>,
}

/// Where something is in what a tool gives back, as a JSON pointer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Pointer(String);

impl TryFrom<String> for Pointer {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        match text.is_empty() || text.starts_with('/') {
            true => Ok(Self(text)),
            false => Err("no JSON pointer"),
        }
    }
}

impl Pointer {
    /// What is there, where that is a text or a number.
    pub fn text_in(&self, item: &Value) -> Option<String> {
        match item.pointer(&self.0)? {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        }
    }
}

impl Watch {
    pub fn pace(&self) -> Duration {
        Duration::from_secs(60 * u64::from(self.minutes.get()))
    }

    pub fn has_list(&self, answer: &Value) -> bool {
        answer.pointer(&self.items.0).is_some_and(Value::is_array)
    }

    /// Whether everything the watch names is in the item.
    pub fn is_whole(&self, item: &Value) -> bool {
        let others = [&self.title, &self.state, &self.link, &self.text, &self.by];
        let mut others = others.into_iter().flatten();
        self.id_of(item).is_some()
            && others.all(|one| one.text_in(item).is_some())
            && (self.changed.is_none() || self.state_of(item).1.is_some())
    }

    /// Nothing where the answer cannot hold the list. Many services leave out one
    /// that is empty.
    pub fn listed<'a>(&self, answer: &'a Value) -> Option<&'a [Value]> {
        match answer.pointer(&self.items.0) {
            Some(Value::Array(list)) => Some(list),
            None | Some(Value::Null) if answer.is_object() => Some(&[]),
            _ => None,
        }
    }

    pub fn id_of(&self, item: &Value) -> Option<String> {
        self.id.text_in(item).filter(|id| is_name(id))
    }

    /// A fingerprint of how the item is, and when it came to be so where the
    /// service tells.
    pub fn state_of(&self, item: &Value) -> (String, Option<Timestamp>) {
        let changed = self.changed.as_ref();
        let changed = changed.and_then(|changed| item.pointer(&changed.0));
        let at = changed.and_then(Value::as_str);
        let at = at.and_then(|at| at.parse().ok());
        (fingerprint(&[changed.unwrap_or(item)]), at)
    }

    /// What was written, and whether that is only the beginning.
    pub fn text_of(&self, item: &Value) -> (String, bool) {
        let text = self.text.as_ref().and_then(|text| text.text_in(item));
        let text = text.unwrap_or_default();
        let cut = self.cut && !text.is_empty();
        (text, cut)
    }

    pub fn link_of(&self, item: &Value) -> Option<String> {
        let link = self.link.as_ref()?.text_in(item)?;
        link.starts_with("https://").then_some(link)
    }

    pub fn shown(&self, item: &Value, id: &str) -> Item {
        let text = |pointer: &Option<Pointer>| pointer.as_ref()?.text_in(item);
        Item {
            id: id.into(),
            kind: self.kind.clone(),
            title: text(&self.title).unwrap_or_default(),
            state: text(&self.state),
            link: self.link_of(item),
            ..Item::default()
        }
    }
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
        // They would take the place of what keeps the sign-in safe.
        let mut others = description.authorize.keys();
        if others.any(|name| SAID_BY_GATE.contains(&name.as_str())) {
            return Err(GateError::malformed(
                "authorize names something Gate says itself",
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

    /// The argument of this tool that names where a call goes.
    pub fn argument_for_target(&self, tool: &str) -> Option<&str> {
        Some(self.tools.get(tool)?.target.as_str())
    }

    /// Where this call goes, as far as the description tells.
    pub fn target(&self, tool: &str, given: &Map<String, Value>) -> Option<Target> {
        let argument = self.argument_for_target(tool)?;
        let place = match given.get(argument)? {
            Value::Object(place) => match (place.get("id"), place.get("key")) {
                (Some(name), None) | (None, Some(name)) => name,
                // Which of two the service goes by, nobody knows.
                _ => return None,
            },
            place => place,
        };
        match place {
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

fn is_name(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= LONGEST_NAME
        && !text.chars().any(char::is_control)
}

/// The name is as it was written, and nobody asked the service for it.
fn target(argument: &str, name: &str) -> Option<Target> {
    is_name(name).then(|| Target {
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
        // Some take it as an object. One that names two places names none.
        for (given, named) in [
            (json!({ "id": "w1" }), "wall:w1"),
            (json!({ "key": "NORTH" }), "wall:NORTH"),
            (json!({ "id": 7, "type": "Wall" }), "wall:7"),
        ] {
            assert_eq!(target_of(json!({ "wall": given })).unwrap(), named);
        }
        for nowhere in [
            json!({}),
            json!({ "wall": {} }),
            json!({ "wall": { "type": "Wall" } }),
            json!({ "wall": { "id": "w1", "key": "SOUTH" } }),
            json!({ "wall": { "id": { "id": "w1" } } }),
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
    fn what_linear_makes_has_a_target_where_the_call_says_the_team_or_the_project() {
        let all = crate::all();
        let linear = all.iter().find(|one| one.kind == "linear").unwrap();
        let linear = linear.description.as_ref().unwrap();
        let target = |tool, given: Value| Some(linear.target(tool, given.as_object()?)?.id);
        let in_team = json!({ "title": "The kiln", "team": { "key": "POT" } });
        assert_eq!(target("CreateIssue", in_team).unwrap(), "team:POT");
        let in_project = json!({ "name": "Fired", "project": { "id": "p1" } });
        let milestone = target("CreateProjectMilestone", in_project);
        assert_eq!(milestone.unwrap(), "project:p1");
        // The team can be left out, and a tool for one thing says no place.
        assert_eq!(target("CreateIssue", json!({ "title": "The kiln" })), None);
        let moved = json!({ "issue": { "id": "i1" }, "team": { "key": "POT" } });
        assert_eq!(target("UpdateIssue", moved), None);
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

    fn watching(field: &str, value: Value) -> Value {
        let mut watch = json!({
            "tool": "list_pins", "minutes": 5, "items": "/pins", "kind": "pin", "id": "/id",
        });
        watch[field] = value;
        json!({ "address": "https://mcp.example/mcp", "watch": watch })
    }

    #[test]
    fn a_list_is_empty_where_it_was_left_out_and_unknown_where_it_cannot_be() {
        let watch = |items: &str| {
            let description = watching("items", items.into());
            Description::read(&description).unwrap().watch.unwrap()
        };
        for (items, answer, listed) in [
            ("/pins", json!({ "pins": [1, 2] }), Some(2)),
            ("/pins", json!({ "pins": null }), Some(0)),
            ("/pins", json!({}), Some(0)),
            ("/pins", json!({ "pins": "none" }), None),
            ("/pins", json!("no pins today"), None),
            ("", json!([1]), Some(1)),
            ("", json!({}), None),
        ] {
            let found = watch(items).listed(&answer).map(<[Value]>::len);
            assert_eq!(found, listed, "{items} {answer}");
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
            json!({ "address": "https://mcp.example/mcp",
                    "authorize": { "redirect_uri": "https://secret.example" } }),
            watching("minutes", json!(0)),
            watching("id", json!("secret")),
            watching("kind", Value::Null),
            watching("secret-field", json!("/id")),
        ] {
            let refused = Description::read(&wrong).unwrap_err();
            assert!(!refused.to_string().contains("secret"), "{refused}");
        }
    }
}
