//! Finding and removing what was kept of a text. The record needs no
//! removing: no text is ever written into it.

use super::{Gate, request_words};
use crate::operation::Asked;
use crate::request::{Decision, Request, State};
use crate::store::{Queued, Session};
use akasha_gate_connector::error::{GateError, Result};
use serde_json::{Value, json};

/// What an arrival holds that somebody wrote.
const WRITTEN: &[&str] = &[
    "/text",
    "/material",
    "/user_name",
    "/channel_name",
    "/text_before",
    "/text_sent",
    "/item/name",
    "/item/title",
    "/item/assignees",
    "/place/name",
];

impl Gate {
    pub(super) fn erase(&self, asked: &Asked) -> Result<Value> {
        match (asked.text("find"), asked.texts("ids")) {
            (Some(text), ids) if ids.is_empty() => self.find_text(text),
            (None, ids) if !ids.is_empty() => self.erase_texts(&ids),
            _ => Err(GateError::malformed("erase takes either find or ids")),
        }
    }

    /// Names everything kept that holds the text, and does not repeat it.
    fn find_text(&self, text: &str) -> Result<Value> {
        let sought = Sought::new(text);
        let items = self.0.store.read(|session| {
            let mut items = Vec::new();
            for request in session.list_requests(None, None, usize::MAX)?.0 {
                let content = session.content(request.id)?;
                if sought.is_in(&json!([
                    content,
                    request.reason,
                    request.judged,
                    request.decided
                ])) {
                    let mut item = json!({ "id": format!("request:{}", request.id) });
                    if is_open(&request) {
                        item["under_way"] = true.into();
                    }
                    items.push(item);
                }
            }
            for arrival in session.arrivals(true, usize::MAX)?.0 {
                if WRITTEN
                    .iter()
                    .filter_map(|field| arrival.body.pointer(field))
                    .any(|value| sought.is_in(value))
                    || sought.is_in(&arrival.body["decided"]["why"])
                {
                    items.push(json!({ "id": format!("arrival:{}", arrival.id) }));
                }
            }
            for words in session.all_words()? {
                if sought.is_in(&json!([words.text, words.name])) {
                    items.push(json!({ "id": format!("words:{}", words.source) }));
                }
            }
            Ok(items)
        })?;
        Ok(json!({ "items": items }))
    }

    fn erase_texts(&self, ids: &[String]) -> Result<Value> {
        let now = self.now();
        let (erased, unknown) = self.0.store.write(|session| {
            let arrivals = session.arrivals(true, usize::MAX)?.0;
            let mut erased = Vec::new();
            let mut unknown = Vec::new();
            for id in ids {
                let found = match id.split_once(':') {
                    Some(("request", number)) => erase_request(session, &arrivals, number)?,
                    Some(("arrival", name)) => {
                        let found = arrivals.iter().find(|arrival| arrival.id == name);
                        found.map(|one| erase_arrival(session, one)).transpose()?
                    }
                    Some(("words", source)) => {
                        let subjects = session.drop_words(source)?;
                        self.reconsider(session, &subjects)?;
                        (!subjects.is_empty()).then_some(())
                    }
                    _ => None,
                };
                match found {
                    Some(()) => erased.push(id.clone()),
                    None => unknown.push(id.clone()),
                }
            }
            if !erased.is_empty() {
                session.record(now, "erased", None, &json!({ "items": erased }))?;
            }
            Ok((erased, unknown))
        })?;
        self.0.store.flush()?;
        Ok(json!({ "erased": erased, "unknown": unknown }))
    }
}

/// Whether Gate still needs the text.
fn is_open(request: &Request) -> bool {
    match request.state {
        State::Judging | State::Waiting | State::Approved | State::Sending => true,
        State::Unknown => !request.looked,
        _ => false,
    }
}

fn erase_request(session: &Session, arrivals: &[Queued], number: &str) -> Result<Option<()>> {
    let Some(mut request) = number.parse().ok().and_then(|id| session.request(id).ok()) else {
        return Ok(None);
    };
    if is_open(&request) {
        return Err(GateError::UnderWay);
    }
    request.reason = None;
    if let Some(judged) = &mut request.judged {
        judged.why = None;
    }
    if let Some(Decision::Model { why }) = &mut request.decided {
        *why = None;
    }
    session.save_request(&request)?;
    session.remove_content(request.id)?;
    session.remove_words(&request_words(request.id))?;
    for arrival in arrivals {
        if arrival.body["kind"] == "outcome" && arrival.body["request"] == request.id {
            erase_arrival(session, arrival)?;
        }
    }
    Ok(Some(()))
}

fn erase_arrival(session: &Session, arrival: &Queued) -> Result<()> {
    let mut body = arrival.body.clone();
    for field in WRITTEN {
        match body.pointer_mut(field) {
            Some(Value::Array(list)) => list.clear(),
            Some(one) => *one = "".into(),
            None => {}
        }
    }
    if let Some(why) = body.pointer_mut("/decided/why") {
        *why = Value::Null;
    }
    body["erased"] = true.into();
    session.set_arrival(&arrival.id, &body)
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
