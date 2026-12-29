//! What each entrance may ask, and how a request is written.

use crate::entrance::{Entrance, Role};
use akasha_gate_connector::error::{GateError, Result};
use serde_json::{Map, Value};

use Role::{Akasha, Person, Run};

struct Operation {
    name: &'static str,
    entrances: &'static [Role],
    arguments: &'static [&'static str],
    options: &'static [&'static str],
}

const fn operation(
    name: &'static str,
    entrances: &'static [Role],
    arguments: &'static [&'static str],
    options: &'static [&'static str],
) -> Operation {
    Operation {
        name,
        entrances,
        arguments,
        options,
    }
}

const RULE: &[&str] = &["to", "until"];

const OPERATIONS: &[Operation] = &[
    operation("status", &[Person, Akasha, Run], &[], &[]),
    operation("accounts", &[Person, Akasha, Run], &[], &[]),
    operation(
        "connect",
        &[Person],
        &["account"],
        &["kind", "person", "keys"],
    ),
    operation(
        "set-up",
        &[Person, Akasha],
        &["account", "back"],
        &["kind", "keys", "replace"],
    ),
    operation(
        "set-up-done",
        &[Person, Akasha],
        &["state"],
        &["code", "refused"],
    ),
    operation("rekey", &[Person], &["account"], &["keys"]),
    operation("disconnect", &[Person, Akasha], &["account"], &[]),
    operation("policy", &[Person, Akasha], &[], &[]),
    operation("rules", &[Person, Akasha], &[], &[]),
    operation(
        "allow",
        &[Person, Akasha],
        &["account", "action"],
        &["to", "until", "per_day"],
    ),
    operation("ask", &[Person, Akasha], &["account", "action"], RULE),
    operation("never", &[Person, Akasha], &["account", "action"], RULE),
    operation("drop-rule", &[Person, Akasha], &["rule"], &[]),
    operation("requests", &[Person, Akasha, Run], &[], &["state", "limit"]),
    operation("request", &[Person, Akasha, Run], &["request"], &[]),
    operation("pending", &[Person, Akasha], &[], &["seen", "wait"]),
    operation("judge", &[Akasha], &["request", "verdict", "why"], &[]),
    operation("approve", &[Person, Akasha], &["request"], &["text"]),
    operation("refuse", &[Person, Akasha], &["request"], &[]),
    operation("lift", &[Person, Akasha], &["request"], &[]),
    operation(
        "record",
        &[Person, Akasha],
        &[],
        &["request", "before", "limit"],
    ),
    operation("erase", &[Person, Akasha], &[], &["find", "ids"]),
    operation("runs", &[Person, Akasha], &[], &[]),
    operation("close-run", &[Person, Akasha], &["run"], &[]),
    operation("open-run", &[Akasha], &[], &["task", "conversation"]),
    operation(
        "notify",
        &[Akasha],
        &["notice"],
        &[
            "key",
            "task",
            "conversation",
            "count",
            "link",
            "doing",
            "words",
            "language",
        ],
    ),
    operation("arrivals", &[Akasha], &[], &["limit", "wait"]),
    operation("confirm", &[Akasha], &["ids"], &[]),
    operation("read", &[Akasha, Run], &["account", "action"], &["input"]),
    operation("self", &[Run], &[], &[]),
    operation(
        "act",
        &[Run],
        &["account", "action"],
        &["input", "key", "reason", "until", "goes_on"],
    ),
    operation("withdraw", &[Run], &["request"], &[]),
    operation("pass-on", &[Run], &["task"], &[]),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    /// A number for which zero has a meaning too.
    Count,
    /// One or more texts.
    Texts,
    /// Named values; on a command line `--input name=value`.
    Object,
    /// `12` or `12@1`.
    Request,
    /// True or false.
    Flag,
}

fn kind(field: &str) -> Kind {
    match field {
        "limit" | "before" | "per_day" | "rule" => Kind::Number,
        "seen" | "wait" | "count" => Kind::Count,
        "to" | "ids" => Kind::Texts,
        "input" | "keys" => Kind::Object,
        "request" => Kind::Request,
        "goes_on" | "replace" => Kind::Flag,
        _ => Kind::Text,
    }
}

impl Operation {
    fn find(name: &str) -> Result<&'static Self> {
        OPERATIONS
            .iter()
            .find(|operation| operation.name == name)
            .ok_or_else(|| GateError::malformed("unknown operation; see --help"))
    }

    fn field(&self, name: &str) -> Option<&'static str> {
        self.arguments
            .iter()
            .chain(self.options)
            .find(|field| **field == name)
            .copied()
    }
}

/// A request whose fields are of the right kind and belong to the operation.
#[derive(Debug)]
pub(crate) struct Asked {
    pub name: &'static str,
    fields: Map<String, Value>,
}

impl Asked {
    pub fn text(&self, field: &str) -> Option<&str> {
        self.fields.get(field).and_then(Value::as_str)
    }

    pub fn need(&self, field: &str) -> Result<&str> {
        self.text(field)
            .ok_or_else(|| GateError::malformed(format!("{field} is missing")))
    }

    pub fn number(&self, field: &str) -> Option<u64> {
        match self.fields.get(field)? {
            Value::String(text) => text.split('@').next()?.parse().ok(),
            number => number.as_u64(),
        }
    }

    /// False when it is not given.
    pub fn flag(&self, field: &str) -> bool {
        self.fields
            .get(field)
            .and_then(Value::as_bool)
            .unwrap_or_default()
    }

    pub fn texts(&self, field: &str) -> Vec<String> {
        let texts = self.fields.get(field).and_then(Value::as_array);
        texts
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(Into::into)
            .collect()
    }

    pub fn object(&self, field: &str) -> Value {
        self.fields
            .get(field)
            .cloned()
            .unwrap_or_else(|| Map::new().into())
    }

    /// The request named, and its version when given.
    pub fn request(&self) -> Result<(i64, Option<u32>)> {
        let wrong = || GateError::malformed("request must be a number such as 12, or 12@1");
        let text = match self.fields.get("request") {
            Some(Value::String(text)) => text.clone(),
            Some(number) => number.to_string(),
            None => return Err(GateError::malformed("request is missing")),
        };
        let (id, round) = match text.split_once('@') {
            Some((id, round)) => (id, Some(round.parse().map_err(|_| wrong())?)),
            None => (text.as_str(), None),
        };
        Ok((id.parse().map_err(|_| wrong())?, round))
    }
}

/// Refuses what the entrance does not allow, and then what does not belong to
/// the operation.
pub(crate) fn check(entrance: &Entrance, request: &Value) -> Result<Asked> {
    let wrong = || GateError::malformed("a request is an object that names its operation as `op`");
    let mut fields = request.as_object().ok_or_else(wrong)?.clone();
    let name = match fields.remove("op") {
        Some(Value::String(name)) => name,
        _ => return Err(wrong()),
    };
    let operation = Operation::find(&name)?;
    if !operation.entrances.contains(&entrance.role()) {
        return Err(GateError::NotAllowed);
    }
    for (name, value) in &fields {
        let field = operation.field(name).ok_or_else(|| {
            GateError::malformed("a field is not one this operation knows; see --help")
        })?;
        let of_texts = |values: &Vec<Value>| {
            !values.is_empty()
                && values
                    .iter()
                    .all(|value| value.as_str().is_some_and(|text| !text.is_empty()))
        };
        let (fits, expected) = match kind(field) {
            Kind::Text => (
                value.as_str().is_some_and(|text| !text.trim().is_empty()),
                "a string that is not empty",
            ),
            Kind::Number => (
                value.as_u64().is_some_and(|number| number > 0),
                "a number above zero",
            ),
            Kind::Count => (value.is_u64(), "a whole number"),
            Kind::Texts => (value.as_array().is_some_and(of_texts), "a list of strings"),
            Kind::Object => (value.is_object(), "an object"),
            Kind::Request => (value.is_u64() || value.is_string(), "a number or its ref"),
            Kind::Flag => (value.is_boolean(), "true or false"),
        };
        if !fits {
            return Err(GateError::malformed(format!("{field} must be {expected}")));
        }
    }
    for field in operation.arguments {
        if !fields.contains_key(*field) {
            return Err(GateError::malformed(format!("{field} is missing")));
        }
    }
    Ok(Asked {
        name: operation.name,
        fields,
    })
}

/// Reads a command line into a request. `-` in place of the arguments stands
/// for an object on stdin, which `stdin` reads.
pub fn parse(args: &[String], stdin: impl FnOnce() -> Result<Value>) -> Result<Value> {
    let Some((name, mut rest)) = args.split_first() else {
        return Err(GateError::malformed("name an operation; see --help"));
    };
    let operation = Operation::find(name)?;
    let mut request = Map::new();
    if rest == ["-"] {
        match stdin()? {
            Value::Object(sent) if !sent.contains_key("op") => request = sent,
            _ => return Err(GateError::malformed("stdin must hold one JSON object")),
        }
        rest = &[];
    }
    let mut arguments = operation.arguments.iter().peekable();
    let mut only_arguments = false;
    while let Some((arg, after)) = rest.split_first() {
        rest = after;
        let (field, value) = if only_arguments || !arg.starts_with('-') {
            let field = match arguments.peek() {
                Some(field) if kind(field) == Kind::Texts => *field,
                Some(_) => arguments.next().expect("it was just seen"),
                None => {
                    return Err(GateError::malformed(
                        "too many arguments; quote text that has spaces",
                    ));
                }
            };
            (*field, arg.as_str())
        } else if arg == "--" {
            only_arguments = true;
            continue;
        } else {
            let (option, attached) = match arg.split_once('=') {
                Some((option, value)) => (option, Some(value)),
                None => (arg.as_str(), None),
            };
            let field = option
                .strip_prefix("--")
                .filter(|option| !option.contains('_'))
                .and_then(|option| operation.field(&option.replace('-', "_")))
                .filter(|field| !operation.arguments.contains(field) && *field != "keys")
                .ok_or_else(|| GateError::malformed("unknown option; see --help"))?;
            let value = match attached {
                Some(value) => value,
                None => {
                    let (value, after) = rest
                        .split_first()
                        .ok_or_else(|| GateError::malformed(format!("{field} needs a value")))?;
                    rest = after;
                    value
                }
            };
            (field, value)
        };
        put(&mut request, field, value)?;
    }
    request.insert("op".into(), operation.name.into());
    Ok(request.into())
}

fn put(request: &mut Map<String, Value>, field: &str, value: &str) -> Result<()> {
    let twice = || GateError::malformed(format!("{field} is given twice"));
    let value = match kind(field) {
        Kind::Texts => {
            let list = request
                .entry(field)
                .or_insert_with(|| Value::Array(Vec::new()));
            list.as_array_mut().ok_or_else(twice)?.push(value.into());
            return Ok(());
        }
        Kind::Object => {
            let (name, value) = value
                .split_once('=')
                .ok_or_else(|| GateError::malformed(format!("{field} is written as name=value")))?;
            let object = request.entry(field).or_insert_with(|| Map::new().into());
            let before = object
                .as_object_mut()
                .ok_or_else(twice)?
                .insert(name.into(), value.into());
            return before.map_or(Ok(()), |_| Err(twice()));
        }
        Kind::Number | Kind::Count => value
            .parse::<u64>()
            .map_err(|_| GateError::malformed(format!("{field} must be a number")))?
            .into(),
        Kind::Flag => match value {
            "true" => true.into(),
            "false" => false.into(),
            _ => {
                return Err(GateError::malformed(format!(
                    "{field} must be true or false"
                )));
            }
        },
        Kind::Text | Kind::Request => value.into(),
    };
    match request.insert(field.into(), value) {
        Some(_) => Err(twice()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parsed(args: &[&str]) -> Result<Value> {
        let args: Vec<String> = args.iter().map(|arg| (*arg).into()).collect();
        parse(&args, || Ok(json!({ "from": "stdin" })))
    }

    #[test]
    fn a_command_line_and_an_object_make_the_same_request() {
        assert_eq!(
            parsed(&[
                "act",
                "studio",
                "message.post",
                "--key=k1",
                "--input",
                "to=#proofs",
                "--input",
                "text=a=b"
            ])
            .unwrap(),
            json!({ "op": "act", "account": "studio", "action": "message.post", "key": "k1",
                    "input": { "to": "#proofs", "text": "a=b" } })
        );
        assert_eq!(
            parsed(&["act", "studio", "message.post", "--goes-on", "true"]).unwrap(),
            json!({ "op": "act", "account": "studio", "action": "message.post",
                    "goes_on": true })
        );
        assert_eq!(
            parsed(&["confirm", "a", "b"]).unwrap(),
            json!({ "op": "confirm", "ids": ["a", "b"] })
        );
        assert_eq!(
            parsed(&["act", "-"]).unwrap(),
            json!({ "op": "act", "from": "stdin" })
        );
    }

    #[test]
    fn what_a_command_line_cannot_mean_is_refused() {
        for wrong in [
            &["fly"][..],
            &[],
            &["status", "now"],
            &["record", "--limit", "many"],
            &["record", "--limit"],
            &["record", "--limit", "1", "--limit", "2"],
            &["act", "studio", "message.post", "--goes-on", "yes"],
            &["act", "studio", "message.post", "--input", "text"],
            // A key on a command line is open to every program.
            &["connect", "studio", "--keys", "bot=xoxb"],
            &["set-up", "studio", "--keys", "setup=xoxe"],
        ] {
            assert!(
                matches!(parsed(wrong), Err(GateError::Malformed(_))),
                "{wrong:?}"
            );
        }
    }
}
