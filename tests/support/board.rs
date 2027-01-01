//! A made-up service: a notice board in a studio, and a drawer only the
//! person opens.

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::input;
use akasha_gate_connector::service::{
    ActsAs, Caller, Connector, Facts, Keys, Memory, Plan, Reach, Reference, Sent, Service,
    SignedIn, Target, Task, Tool, Who,
};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mood {
    #[default]
    Fine,
    Refuses,
    /// Pins the note, and the answer is lost.
    PinsAndBreaks,
    /// The connection breaks before the note is pinned.
    Breaks,
    Away,
    /// Takes an hour to pin a note or to read them.
    Slow,
    /// Takes an hour to say what a call would do.
    Pondering,
}

/// Something that waits in the middle.
#[derive(Default)]
pub struct Hold {
    pub reached: Notify,
    pub go_on: Notify,
}

pub const TOOLS: &[(&str, bool)] = &[("note.pin", false), ("messages.list", true)];

#[derive(Default)]
pub struct State {
    pub pinned: Vec<(String, String, String)>,
    pub readers: Vec<String>,
    pub mood: Mood,
    /// Names of places, which the person can change.
    pub names: Vec<(String, String)>,
    /// What can be done here, and whether it only reads.
    pub tools: &'static [(&'static str, bool)],
    /// What the service itself says can be done here, in place of that.
    pub told: Option<Vec<Tool>>,
    /// Whether the connector knows no longer what pinning and reading do.
    pub is_strange: bool,
    /// Whether it no longer knows if pinning only reads, and still knows the rest.
    pub is_unsure: bool,
    /// Pinning waits until it is told to go on.
    pub hold: Option<Arc<Hold>>,
    /// Happens while the next action is being planned.
    pub meanwhile: Option<Box<dyn FnOnce() + Send>>,
}

#[derive(Clone, Default)]
pub struct Board(pub Arc<Mutex<State>>);

impl Board {
    pub fn new() -> Self {
        let board = Self::default();
        {
            let mut state = board.0.lock().unwrap();
            state.readers = vec!["mika".into(), "jun".into()];
            state.tools = TOOLS;
            state.names = [("#proofs", "P1"), ("#payroll", "P2"), ("drawer", "D1")]
                .map(|(name, id)| (name.into(), id.into()))
                .into();
        }
        board
    }

    pub fn pinned(&self) -> Vec<String> {
        let state = self.0.lock().unwrap();
        state
            .pinned
            .iter()
            .map(|(_, text, _)| text.clone())
            .collect()
    }

    pub fn set(&self, mood: Mood) {
        self.0.lock().unwrap().mood = mood;
    }

    pub fn hold(&self) -> Arc<Hold> {
        let hold = Arc::new(Hold::default());
        self.0.lock().unwrap().hold = Some(hold.clone());
        hold
    }

    fn find(&self, name: &str) -> Result<Target> {
        let state = self.0.lock().unwrap();
        if state.mood == Mood::Away {
            return Err(GateError::ServiceUnreachable);
        }
        state
            .names
            .iter()
            .find(|(one, _)| one == name)
            .map(|(name, id)| Target {
                id: id.clone(),
                name: name.clone(),
                ..Target::default()
            })
            .ok_or(GateError::UnknownTarget)
    }

    fn reach(&self, target: &Target) -> Option<Reach> {
        let state = self.0.lock().unwrap();
        (target.id != "D1").then(|| Reach {
            kind: "board".into(),
            people: state.readers.len(),
            members: state.readers.clone(),
            ..Reach::default()
        })
    }
}

/// `@jun` in a note notifies jun.
fn mentioned(text: &str) -> Vec<Who> {
    text.split_whitespace()
        .filter_map(|word| word.strip_prefix('@'))
        .map(|name| Who {
            id: name.into(),
            name: Some(name.into()),
        })
        .collect()
}

impl Connector for Board {
    fn kind(&self) -> &'static str {
        "board"
    }
    fn keys(&self) -> &'static [&'static str] {
        &["pin"]
    }
    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>> {
        Box::pin(async move {
            match keys.get("pin").split_once('-') {
                Some((owner, _)) => Ok(SignedIn {
                    identity: owner.into(),
                    profile: json!({ "person": person }),
                    shows: json!({ "person": { "id": owner, "name": owner } }),
                    position: None,
                }),
                None => Err(GateError::refused("wrong_pin")),
            }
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

pub fn schema_of(tool: &str) -> Value {
    match tool {
        "note.pin" => input::schema(&["to", "text", "ink"], &["text"]),
        _ => input::schema(&["to"], &[]),
    }
}

impl Service for Board {
    fn tools(&self) -> Vec<Tool> {
        let state = self.0.lock().unwrap();
        let own = || {
            let shown = |(name, reads): &(&str, bool)| Tool::new(*name, *reads, schema_of(name));
            state.tools.iter().map(shown).collect()
        };
        state.told.clone().unwrap_or_else(own)
    }

    fn tells_tools(&self) -> bool {
        self.0.lock().unwrap().told.is_some()
    }

    fn acts_as(&self) -> Option<ActsAs> {
        Some(ActsAs::App)
    }

    fn target<'a>(&'a self, name: &'a str) -> Task<'a, Result<Target>> {
        Box::pin(async move { self.find(name) })
    }

    fn plan<'a>(
        &'a self,
        action: &'a str,
        input: &'a Value,
        _caller: &'a Caller,
    ) -> Task<'a, Result<Plan>> {
        Box::pin(async move {
            let meanwhile = self.0.lock().unwrap().meanwhile.take();
            if let Some(meanwhile) = meanwhile {
                meanwhile();
            }
            if self.0.lock().unwrap().mood == Mood::Pondering {
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
            if !TOOLS.iter().any(|(name, _)| *name == action) {
                let shows = input.to_string();
                return Ok(Plan::unknown(action, shows, json!({ "stamp": input })));
            }
            let target = self.find(input["to"].as_str().unwrap_or("drawer"))?;
            let reads = action == "messages.list";
            let text = input["text"].as_str().unwrap_or_default().to_owned();
            if self.0.lock().unwrap().is_strange {
                return Ok(Plan {
                    knows_tool: true,
                    summary: "Something with a note".into(),
                    ..Plan::unknown(action, text.clone(), json!({ "text": text }))
                });
            }
            let drawer = target.id == "D1";
            Ok(Plan {
                knows_tool: true,
                action: action.into(),
                reach: self.reach(&target),
                facts: Facts {
                    only_reads: (!self.0.lock().unwrap().is_unsure).then_some(reads),
                    reaches_others: Some(!drawer),
                    can_be_undone: Some(drawer),
                },
                summary: "Pin a note".into(),
                notifies: Some(mentioned(&text)),
                shows: text.clone(),
                payload: json!({ "text": text }),
                // What is written in ink stays as it is.
                text_at: input["ink"].is_null().then(|| "/text".into()),
                target: Some(target),
                claimed: Default::default(),
            })
        })
    }

    fn read<'a>(&'a self, plan: &'a Plan) -> Task<'a, Result<Value>> {
        Box::pin(async move {
            if self.0.lock().unwrap().mood == Mood::Slow {
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
            let state = self.0.lock().unwrap();
            let notes: Vec<_> = state
                .pinned
                .iter()
                .filter(|(at, ..)| *at == plan.target.as_ref().unwrap().id)
                .map(|(_, text, _)| text.clone())
                .collect();
            Ok(json!({ "notes": notes }))
        })
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
    ) -> Task<'a, Sent> {
        Box::pin(async move {
            let hold = self.0.lock().unwrap().hold.take();
            if let Some(hold) = hold {
                hold.reached.notify_one();
                hold.go_on.notified().await;
            }
            if self.0.lock().unwrap().mood == Mood::Slow {
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
            let mut state = self.0.lock().unwrap();
            match state.mood {
                Mood::Refuses => return Sent::Failed("board_full".into()),
                Mood::Breaks => return Sent::Unknown,
                Mood::Away => return Sent::Failed("not_sent".into()),
                Mood::Fine | Mood::PinsAndBreaks | Mood::Slow | Mood::Pondering => {}
            }
            if !payload["stamp"].is_null() {
                let text = payload["stamp"].to_string();
                state.pinned.push(("stamps".into(), text, mark.into()));
                return Sent::Answered {
                    reference: None,
                    answer: json!({ "stamped": state.pinned.len() }),
                };
            }
            let text = payload["text"].as_str().unwrap().to_owned();
            state.pinned.push((target.id.clone(), text, mark.into()));
            match state.mood {
                Mood::PinsAndBreaks => Sent::Unknown,
                _ => Sent::Done(Reference {
                    id: format!("{}/{}", target.id, state.pinned.len()),
                    link: None,
                }),
            }
        })
    }

    fn find<'a>(
        &'a self,
        target: &'a Target,
        _payload: &'a Value,
        mark: &'a str,
        _taken: &'a [String],
        _since: Timestamp,
    ) -> Task<'a, Result<Option<Reference>>> {
        Box::pin(async move {
            let state = self.0.lock().unwrap();
            Ok(state
                .pinned
                .iter()
                .position(|(_, _, one)| one == mark)
                .map(|at| Reference {
                    id: format!("{}/{}", target.id, at + 1),
                    link: None,
                }))
        })
    }
}
