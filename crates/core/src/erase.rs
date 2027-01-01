//! Finding and removing what was kept of a text, beside a Gate that runs or
//! without one. The ledger needs no removing: no text is ever written into it.

use crate::gate::Gate;
use crate::request::{Kept, KeptEvent};
use crate::store::{Session, Store};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_vault::root;
use jiff::Timestamp;
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

/// Something that holds the text. It is not repeated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    /// `call:` or `event:`, and the id.
    pub id: String,
    /// Gate still needs it, so it cannot be erased yet.
    pub under_way: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Removed {
    pub erased: Vec<String>,
    /// Gate still needs these, so that they were left as they are.
    pub under_way: Vec<String>,
    pub unknown: Vec<String>,
}

/// Names everything kept below Gate's folder that holds the text.
pub fn find(dir: impl AsRef<Path>, text: impl AsRef<str>) -> Result<Vec<Found>> {
    match Store::beside(&root::data(dir.as_ref()))? {
        Some(store) => find_in(&store, text.as_ref()),
        None => Ok(Vec::new()),
    }
}

/// Removes the texts of these, except of those that are still under way.
pub fn remove(dir: impl AsRef<Path>, ids: &[String]) -> Result<Removed> {
    match Store::beside(&root::data(dir.as_ref()))? {
        Some(store) => remove_from(&store, ids, Timestamp::now()),
        None => Ok(Removed {
            unknown: ids.to_vec(),
            ..Removed::default()
        }),
    }
}

impl Gate {
    /// The same for the person's command.
    pub(crate) fn erase(&self, find: Option<&str>, ids: &[String]) -> Result<Value> {
        match find {
            Some(text) if ids.is_empty() => Ok(json!({ "items": find_in(self.store(), text)? })),
            None if !ids.is_empty() => {
                let removed = remove_from(self.store(), ids, self.now())?;
                Ok(json!(removed))
            }
            _ => Err(GateError::malformed("erase takes either find or ids")),
        }
    }
}

/// What an event holds that names something and quotes nobody. A field that is
/// not listed counts as written by somebody.
const NAMES: &[&str] = &[
    "/at",
    "/by",
    "/call",
    "/caller/id",
    "/caller/kind",
    "/caller/subject",
    "/channel",
    "/code",
    "/conversation",
    "/from",
    "/hook",
    "/about",
    "/item/id",
    "/item/kind",
    "/item/state",
    "/item/due",
    "/item/link",
    "/key",
    "/link",
    "/place/id",
    "/place/within",
    "/reason",
    "/reference",
    "/state",
    "/subject",
    "/subtype",
    "/target/id",
    "/target/within",
    "/target/thread",
    "/thread",
    "/to",
    "/tool",
    "/ts",
    "/what",
    "/why",
];

/// The same for an event of a service Gate has no code for: what Gate says itself,
/// and the words of the description.
const OF_GATE: &[&str] = &["/what", "/by", "/item/kind"];

fn names_in(event: &KeptEvent) -> &'static [&'static str] {
    match event.unfamiliar {
        true => OF_GATE,
        false => NAMES,
    }
}

/// What somebody wrote in the body of an event, in place of everything else.
fn written(event: &KeptEvent) -> Value {
    let mut body = event.body.clone();
    for name in names_in(event) {
        if let Some(value) = body.pointer_mut(name) {
            *value = Value::Null;
        }
    }
    json!([body, event.name])
}

/// Takes out of a body what somebody wrote.
fn emptied(value: &mut Value, at: &str, names: &[&str]) {
    if names.contains(&at) {
        return;
    }
    match value {
        Value::String(text) => text.clear(),
        Value::Array(list) => list.clear(),
        Value::Object(fields) => {
            for (name, value) in fields {
                emptied(value, &format!("{at}/{name}"), names);
            }
        }
        _ => {}
    }
}

fn find_in(store: &Store, text: &str) -> Result<Vec<Found>> {
    let sought = Sought::new(text);
    store.read(|session| {
        let mut found = Vec::new();
        for call in session
            .list_calls(None, &[], None, false, &[], usize::MAX)?
            .0
        {
            let content = session.content(call.id)?;
            let kept = json!([content, call.said.reason]);
            if sought.is_in(&kept) {
                found.push(Found {
                    id: format!("call:{}", call.id),
                    under_way: call.is_open(),
                });
            }
        }
        for event in session.all_events()? {
            if sought.is_in(&written(&event)) {
                found.push(Found {
                    id: format!("event:{}", event.id),
                    under_way: false,
                });
            }
        }
        Ok(found)
    })
}

fn remove_from(store: &Store, ids: &[String], now: Timestamp) -> Result<Removed> {
    let removed = store.write(|session| {
        let mut removed = Removed::default();
        for id in ids {
            let into = match id.split_once(':') {
                Some(("call", number)) => match number.parse().map(|id| session.call(id)) {
                    Ok(Ok(call)) if call.is_open() => &mut removed.under_way,
                    Ok(Ok(call)) => {
                        erase_call(session, call)?;
                        &mut removed.erased
                    }
                    _ => &mut removed.unknown,
                },
                Some(("event", name)) if erase_events(session, |event| event.id == name)? => {
                    &mut removed.erased
                }
                _ => &mut removed.unknown,
            };
            into.push(id.clone());
        }
        if !removed.erased.is_empty() {
            let entry = json!({ "items": removed.erased });
            session.record(now, "erased", None, &entry)?;
        }
        Ok(removed)
    })?;
    store.flush()?;
    Ok(removed)
}

fn erase_call(session: &Session, mut call: Kept) -> Result<()> {
    call.said.reason = None;
    session.save_call(&call)?;
    session.remove_content(call.id)?;
    let of_it =
        |event: &KeptEvent| event.kind == crate::EventKind::Outcome && event.call == Some(call.id);
    erase_events(session, of_it)?;
    Ok(())
}

fn erase_events(session: &Session, which: impl Fn(&KeptEvent) -> bool) -> Result<bool> {
    let mut found = false;
    for mut event in session.all_events()?.into_iter().filter(|one| which(one)) {
        let names = names_in(&event);
        emptied(&mut event.body, "", names);
        event.body["erased"] = true.into();
        event.name = None;
        // A hook that was asked before would write the text back.
        event.round += 1;
        event.answered.clear();
        session.save_event(&event)?;
        found = true;
    }
    Ok(found)
}

/// A text, in the ways it may have been kept.
struct Sought(Vec<String>);

impl Sought {
    fn new(text: &str) -> Self {
        let plain = text.to_lowercase();
        // Slack delivers these characters written out.
        let escaped = plain
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        Self(vec![plain, escaped])
    }

    fn is_in(&self, value: &Value) -> bool {
        match value {
            Value::String(text) => {
                let text = text.to_lowercase();
                self.0.iter().any(|one| text.contains(one))
            }
            Value::Array(items) => items.iter().any(|item| self.is_in(item)),
            Value::Object(fields) => fields.values().any(|field| self.is_in(field)),
            _ => false,
        }
    }
}
