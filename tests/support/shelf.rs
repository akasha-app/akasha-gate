//! A made-up service that is no chat: a shelf of proofs, in rooms of a house.
//! Nothing calls Gate from there; it has to look.

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::input;
use akasha_gate_connector::polling::{self, Look, Source, Window};
use akasha_gate_connector::service::{
    ActsAs, Caller, Change, Connector, Ear, Facts, Item, Keys, Memory, Plan, Reference, Sent,
    Service, Side, SignedIn, Target, Task, Tool,
};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Something that happened to a proof.
#[derive(Clone)]
pub struct Event {
    pub id: String,
    pub at: Timestamp,
    pub room: &'static str,
    pub proof: &'static str,
    pub by: Option<Side>,
    pub text: String,
}

#[derive(Default)]
pub struct State {
    pub events: Vec<Event>,
    pub away: bool,
    /// The most events one look takes.
    pub most: Option<usize>,
    /// What came of the next note: its answer is lost.
    pub breaks: bool,
    pub looks: usize,
    /// The service is slow to find something.
    pub finds_nothing_yet: bool,
}

#[derive(Clone, Default)]
pub struct Shelf(pub Arc<Mutex<State>>);

impl Shelf {
    pub fn put(&self, id: &str, room: &'static str, text: &str) {
        self.put_at(Timestamp::now(), id, room, text);
    }

    pub fn put_at(&self, at: Timestamp, id: &str, room: &'static str, text: &str) {
        self.put_on("px17", at, id, room, text);
    }

    pub fn put_on(
        &self,
        proof: &'static str,
        at: Timestamp,
        id: &str,
        room: &'static str,
        text: &str,
    ) {
        self.0.lock().unwrap().events.push(Event {
            id: id.into(),
            at,
            room,
            proof,
            by: Some(Side::Person),
            text: text.into(),
        });
    }

    pub fn looks(&self) -> usize {
        self.0.lock().unwrap().looks
    }

    fn room(name: &str) -> Result<Target> {
        let (id, within, unsure) = match name {
            "house" => ("H", vec![], false),
            "press" => ("R1", vec!["H".to_owned()], false),
            "office" => ("R2", vec!["H".into()], false),
            "yard" => ("R3", vec![], false),
            // Nobody can say where that is.
            "attic" => ("R4", vec![], true),
            _ => return Err(GateError::UnknownTarget),
        };
        Ok(Target {
            id: id.into(),
            name: name.into(),
            within,
            unsure,
            thread: None,
        })
    }
}

impl Connector for Shelf {
    fn kind(&self) -> &'static str {
        "shelf"
    }
    fn keys(&self) -> &'static [&'static str] {
        &["key"]
    }
    fn reading(&self) -> Option<&str> {
        Some("proof.get")
    }
    fn sign_in<'a>(&'a self, _keys: &'a Keys, _person: &'a str) -> Task<'a, Result<SignedIn>> {
        Box::pin(async {
            Ok(SignedIn {
                identity: "rin".into(),
                profile: json!({}),
                shows: json!({}),
                position: None,
            })
        })
    }
    fn open(
        &self,
        _account: &str,
        _profile: &Value,
        _keys: Keys,
        _memory: Arc<dyn Memory>,
    ) -> Result<Arc<dyn Service>> {
        Ok(Arc::new(self.clone()))
    }
}

impl Source for Shelf {
    fn account(&self) -> &str {
        "shelf"
    }
    fn pace(&self) -> Duration {
        Duration::from_millis(20)
    }
    fn look<'a>(&'a self, window: Option<&'a Window>) -> Task<'a, Result<Look>> {
        Box::pin(async move {
            let mut state = self.0.lock().unwrap();
            state.looks += 1;
            if state.away {
                return Err(GateError::ServiceUnreachable);
            }
            let mut look = Look::at(Timestamp::now());
            let Some(window) = window else {
                return Ok(look);
            };
            let mut found: Vec<_> = state
                .events
                .iter()
                .filter(|event| window.is_new(event.at))
                .collect();
            let beyond = found.len() - state.most.unwrap_or(found.len()).min(found.len());
            if beyond > 0 {
                look.skipped = Some((window.since(), found[beyond].at));
                found.drain(..beyond);
            }
            look.changes = found
                .into_iter()
                .map(|event| Change {
                    id: format!("note:{}", event.id),
                    at: event.at,
                    what: "commented".into(),
                    item: Item {
                        id: event.proof.into(),
                        kind: "proof".into(),
                        title: "The proof PX-17".into(),
                        ..Item::default()
                    },
                    target: Self::room(event.room).unwrap(),
                    user: Some("7".into()),
                    user_name: Some("rin".into()),
                    by: event.by,
                    text: event.text.clone(),
                    cut: false,
                    link: None,
                    for_person: false,
                    reason: None,
                    own: Some(format!("note:{}", event.id)),
                    unfamiliar: false,
                })
                .collect();
            Ok(look)
        })
    }
}

impl Service for Shelf {
    fn tools(&self) -> Vec<Tool> {
        let put = input::schema(&["in", "text"], &["in", "text"]);
        vec![
            Tool::new("note.put", false, put),
            Tool::new("proof.get", true, input::schema(&["in"], &["in"])),
        ]
    }

    fn acts_as(&self) -> Option<ActsAs> {
        Some(ActsAs::App)
    }

    fn target<'a>(&'a self, name: &'a str) -> Task<'a, Result<Target>> {
        Box::pin(async move { Self::room(name) })
    }

    fn plan<'a>(
        &'a self,
        action: &'a str,
        input: &'a Value,
        _caller: &'a Caller,
    ) -> Task<'a, Result<Plan>> {
        Box::pin(async move {
            let target = Self::room(input["in"].as_str().unwrap_or_default())?;
            let text = input["text"].as_str().unwrap_or_default();
            Ok(Plan {
                knows_tool: true,
                action: action.into(),
                target: Some(target),
                reach: None,
                facts: Facts {
                    only_reads: Some(action != "note.put"),
                    reaches_others: Some(false),
                    can_be_undone: Some(true),
                },
                summary: "Put a note".into(),
                notifies: Some(Vec::new()),
                shows: text.into(),
                payload: json!({ "text": text }),
                text_at: None,
                claimed: Default::default(),
            })
        })
    }

    fn read<'a>(&'a self, plan: &'a Plan) -> Task<'a, Result<Value>> {
        Box::pin(async move { Ok(json!({ "room": plan.target.as_ref().unwrap().name })) })
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
    ) -> Task<'a, Sent> {
        Box::pin(async move {
            let room = ["press", "office", "yard"]
                .into_iter()
                .find(|name| Self::room(name).unwrap().id == target.id)
                .unwrap();
            self.put(mark, room, payload["text"].as_str().unwrap());
            if std::mem::take(&mut self.0.lock().unwrap().breaks) {
                return Sent::Unknown;
            }
            Sent::Done(Reference {
                id: format!("note:{mark}"),
                link: None,
            })
        })
    }

    fn find<'a>(
        &'a self,
        _target: &'a Target,
        _payload: &'a Value,
        mark: &'a str,
        _taken: &'a [String],
        _since: Timestamp,
    ) -> Task<'a, Result<Option<Reference>>> {
        Box::pin(async move {
            if self.0.lock().unwrap().finds_nothing_yet {
                return Err(GateError::ServiceUnreachable);
            }
            Ok(Some(Reference {
                id: format!("note:{mark}"),
                link: None,
            }))
        })
    }

    fn listen(self: Arc<Self>, ear: Arc<dyn Ear>) -> Option<Task<'static, ()>> {
        Some(Box::pin(polling::listen(self, ear)))
    }
}
