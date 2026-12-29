//! What the person asks of a running Gate by its command, and how a request is
//! written.

use crate::gate::Gate;
use crate::{CallId, Filter, LedgerFilter};
use akasha_gate_connector::error::{GateError, Result};
use serde_json::{Map, Value, json};

struct Operation {
    name: &'static str,
    arguments: &'static [&'static str],
    options: &'static [&'static str],
}

const fn operation(
    name: &'static str,
    arguments: &'static [&'static str],
    options: &'static [&'static str],
) -> Operation {
    Operation {
        name,
        arguments,
        options,
    }
}

const OPERATIONS: &[Operation] = &[
    operation("status", &[], &[]),
    operation("accounts", &[], &[]),
    operation("connect", &["account"], &["kind", "person", "keys"]),
    operation("set-up", &["account", "back"], &["kind", "keys", "replace"]),
    operation("set-up-done", &["state"], &["code", "refused"]),
    operation("rekey", &["account"], &["keys"]),
    operation("disconnect", &["account"], &[]),
    operation("requests", &[], &["state", "limit"]),
    operation("request", &["request"], &[]),
    operation("record", &[], &["request", "before", "limit"]),
    operation("erase", &[], &["find", "ids"]),
    operation("runs", &[], &[]),
    operation("close-run", &["run"], &[]),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    /// One or more texts.
    Texts,
    /// Named values. They are keys, so no command line takes them.
    Object,
    /// `12`, or `12@1` as a hook names it.
    Request,
    /// True or false.
    Flag,
}

fn kind(field: &str) -> Kind {
    match field {
        "limit" | "before" => Kind::Number,
        "ids" => Kind::Texts,
        "keys" => Kind::Object,
        "request" => Kind::Request,
        "replace" => Kind::Flag,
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
        self.fields.get(field)?.as_u64()
    }

    fn limit(&self) -> Option<usize> {
        let limit = self.number("limit")?;
        Some(usize::try_from(limit).unwrap_or(usize::MAX))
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

    /// The call named.
    fn call(&self) -> Option<Result<CallId>> {
        let named = match self.fields.get("request")? {
            Value::String(text) => text.split('@').next().unwrap_or_default().to_owned(),
            number => number.to_string(),
        };
        let number = named.parse::<i64>().map(CallId::from);
        Some(number.map_err(|_| GateError::malformed("request must be a number such as 12")))
    }
}

impl Gate {
    /// Answers the person's command.
    pub async fn command(&self, request: &Value) -> Result<Value> {
        let asked = check(request)?;
        self.running()?;
        match asked.name {
            "status" => {
                let mut status = json!(self.status());
                status["version"] = env!("CARGO_PKG_VERSION").into();
                Ok(status)
            }
            "accounts" => Ok(json!({ "accounts": self.accounts() })),
            "connect" => self.connect(&asked).await,
            "set-up" => self.set_up(&asked).await,
            "set-up-done" => self.finish_setup(&asked).await,
            "rekey" => self.rekey(&asked).await,
            "disconnect" => self.disconnect(&asked).await,
            "requests" => {
                let filter = Filter {
                    state: asked.text("state").map(Into::into),
                    key: None,
                    limit: asked.limit(),
                };
                let (calls, more) = self.some_calls(&self.person(), filter)?;
                Ok(json!({ "calls": calls, "more": more }))
            }
            "request" => {
                let id = asked.call().ok_or(GateError::UnknownRequest)??;
                let call = self.call_state(&self.person(), id.clone())?;
                let (record, _) = self.ledger(LedgerFilter {
                    call: Some(id),
                    before: None,
                    limit: Some(500),
                })?;
                Ok(json!({ "call": call, "record": record }))
            }
            "record" => {
                let (record, more) = self.ledger(LedgerFilter {
                    call: asked.call().transpose()?,
                    before: asked.number("before"),
                    limit: asked.limit(),
                })?;
                Ok(json!({ "record": record, "more": more }))
            }
            "erase" => self.erase(asked.text("find"), &asked.texts("ids")),
            "runs" => self.list_runs(),
            "close-run" => {
                let run = asked.need("run")?;
                let closed = self.close_run(&run.into())?;
                Ok(json!({ "closed": run, "repeat": !closed }))
            }
            _ => Err(GateError::malformed("unknown operation; see --help")),
        }
    }
}

/// Refuses what does not belong to the operation.
fn check(request: &Value) -> Result<Asked> {
    let wrong = || GateError::malformed("a request is an object that names its operation as `op`");
    let mut fields = request.as_object().ok_or_else(wrong)?.clone();
    let name = match fields.remove("op") {
        Some(Value::String(name)) => name,
        _ => return Err(wrong()),
    };
    let operation = Operation::find(&name)?;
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
            Kind::Texts => (value.as_array().is_some_and(of_texts), "a list of strings"),
            Kind::Object => (value.is_object(), "an object"),
            Kind::Request => (value.is_u64() || value.is_string(), "a number"),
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
        // Whoever reads the options refuses it before.
        Kind::Object => return Err(GateError::malformed("unknown option; see --help")),
        Kind::Number => value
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

    fn parsed(args: &[&str]) -> Result<Value> {
        let args: Vec<String> = args.iter().map(|arg| (*arg).into()).collect();
        parse(&args, || Ok(json!({ "from": "stdin" })))
    }

    #[test]
    fn a_command_line_and_an_object_make_the_same_request() {
        assert_eq!(
            parsed(&[
                "set-up",
                "studio",
                "http://localhost/back",
                "--replace=true"
            ])
            .unwrap(),
            json!({ "op": "set-up", "account": "studio", "back": "http://localhost/back",
                    "replace": true })
        );
        assert_eq!(
            parsed(&["requests", "--state", "waiting", "--limit", "5"]).unwrap(),
            json!({ "op": "requests", "state": "waiting", "limit": 5 })
        );
        assert_eq!(
            parsed(&["erase", "--ids", "call:1", "--ids", "event:a"]).unwrap(),
            json!({ "op": "erase", "ids": ["call:1", "event:a"] })
        );
        assert_eq!(
            parsed(&["request", "-"]).unwrap(),
            json!({ "op": "request", "from": "stdin" })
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
            &["set-up", "studio", "https://localhost", "--replace", "yes"],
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
