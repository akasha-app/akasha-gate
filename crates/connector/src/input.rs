//! What a caller hands to an action.

use crate::error::{GateError, Result};
use serde_json::{Map, Value, json};

/// The schema of an input that holds texts of these names.
pub fn schema(fields: &[&str], needed: &[&str]) -> Value {
    let text = |name: &&str| ((*name).into(), json!({ "type": "string", "minLength": 1 }));
    json!({
        "type": "object",
        "properties": fields.iter().map(text).collect::<Map<_, _>>(),
        "required": needed,
        "additionalProperties": false,
    })
}

/// The named texts of an input, and nothing Gate would have to overlook.
pub struct Fields<'a>(&'a Value);

impl<'a> Fields<'a> {
    pub fn of(input: &'a Value, known: &[&str]) -> Result<Self> {
        for (name, value) in input.as_object().into_iter().flatten() {
            if !known.contains(&name.as_str()) {
                return Err(GateError::malformed(format!(
                    "input knows only these fields: {}",
                    known.join(", ")
                )));
            }
            if value.as_str().is_none_or(|text| text.trim().is_empty()) {
                return Err(GateError::malformed(
                    "every field of input must be a string that is not empty",
                ));
            }
        }
        Ok(Self(input))
    }

    pub fn get(&self, name: &str) -> Option<&'a str> {
        self.0.get(name).and_then(Value::as_str)
    }

    pub fn need(&self, name: &str) -> Result<&'a str> {
        self.get(name)
            .ok_or_else(|| GateError::malformed(format!("input needs `{name}`")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_field_nobody_knows_is_refused_without_quoting_it() {
        let input = json!({ "secret": "x" });
        let error = Fields::of(&input, &["labels"]).err().unwrap().to_string();
        assert!(!error.contains("secret"), "{error}");
    }
}
