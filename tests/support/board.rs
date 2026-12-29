//! A made-up service: a notice board in a studio, and a drawer only the
//! person opens.

use akasha_gate::service::{
    ActsAs, Caller, Connector, Facts, Keys, May, Memory, Note, Person, Plan, Reach, Reference,
    Reworded, Sent, Service, SignedIn, Target, Task,
};
use akasha_gate::{GateError, Result};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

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
    /// Takes an hour to pin a note.
    Slow,
}

#[derive(Default)]
pub struct State {
    pub pinned: Vec<(String, String, String)>,
    pub readers: Vec<String>,
    pub mood: Mood,
    /// Names of places, which the person can change.
    pub names: Vec<(String, String)>,
    /// Happens while the next action is being planned or worded anew.
    pub meanwhile: Option<Box<dyn FnOnce() + Send>>,
    /// Whether the board has a corner where Gate talks with the person.
    pub talks: bool,
    /// What Gate said there.
    pub said: Vec<String>,
}

#[derive(Clone, Default)]
pub struct Board(pub Arc<Mutex<State>>);

impl Board {
    pub fn new() -> Self {
        let board = Self::default();
        {
            let mut state = board.0.lock().unwrap();
            state.readers = vec!["mika".into(), "jun".into()];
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
                    shows: json!({ "owner": owner }),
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

impl Service for Board {
    fn actions(&self) -> &'static [(&'static str, bool)] {
        &[("note.pin", false), ("messages.list", true)]
    }

    fn acts_as(&self) -> ActsAs {
        ActsAs::App
    }

    fn person(&self) -> Option<&dyn Person> {
        self.0.lock().unwrap().talks.then_some(self as &dyn Person)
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
            let target = self.find(input["to"].as_str().unwrap_or("drawer"))?;
            let reads = action == "messages.list";
            let text = input["text"].as_str().unwrap_or_default().to_owned();
            let drawer = target.id == "D1";
            Ok(Plan {
                action: action.into(),
                thread: None,
                reach: self.reach(&target).await?,
                facts: Facts {
                    only_reads: reads,
                    reaches_others: Some(!drawer),
                    can_be_undone: Some(drawer),
                },
                summary: "Pin a note".into(),
                notifies: Vec::new(),
                shows: text.clone(),
                payload: json!({ "text": text }),
                // What is written in ink stays as it is.
                editable: input["ink"].is_null(),
                target,
            })
        })
    }

    fn reach<'a>(&'a self, target: &'a Target) -> Task<'a, Result<Option<Reach>>> {
        Box::pin(async move {
            let state = self.0.lock().unwrap();
            if state.mood == Mood::Away {
                return Err(GateError::ServiceUnreachable);
            }
            Ok((target.id != "D1").then(|| Reach {
                kind: "board".into(),
                people: state.readers.len(),
                members: state.readers.clone(),
                ..Reach::default()
            }))
        })
    }

    fn read<'a>(&'a self, plan: &'a Plan, _may: &'a May<'a>) -> Task<'a, Result<Value>> {
        Box::pin(async move {
            let state = self.0.lock().unwrap();
            let notes: Vec<_> = state
                .pinned
                .iter()
                .filter(|(at, ..)| *at == plan.target.id)
                .map(|(_, text, _)| text.clone())
                .collect();
            Ok(json!({ "notes": notes }))
        })
    }

    fn reword<'a>(
        &'a self,
        _target: &'a Target,
        _payload: &'a Value,
        text: &'a str,
    ) -> Task<'a, Result<Reworded>> {
        Box::pin(async move {
            let meanwhile = self.0.lock().unwrap().meanwhile.take();
            if let Some(meanwhile) = meanwhile {
                meanwhile();
            }
            Ok(Reworded {
                notifies: vec!["jun".into()],
                shows: text.into(),
                payload: json!({ "text": text }),
            })
        })
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
    ) -> Task<'a, Sent> {
        Box::pin(async move {
            if self.0.lock().unwrap().mood == Mood::Slow {
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
            let mut state = self.0.lock().unwrap();
            match state.mood {
                Mood::Refuses => return Sent::Failed("board_full".into()),
                Mood::Breaks => return Sent::Unknown,
                Mood::Away => return Sent::Failed("not_sent".into()),
                Mood::Fine | Mood::PinsAndBreaks | Mood::Slow => {}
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

impl Person for Board {
    fn channel(&self) -> &str {
        "corner"
    }

    fn tell_in<'a>(
        &'a self,
        _channel: &'a str,
        note: &'a Note,
        _thread: Option<&'a str>,
        _mark: &'a str,
    ) -> Task<'a, Result<String>> {
        Box::pin(async move {
            let mut state = self.0.lock().unwrap();
            state.said.push(note.text.clone());
            Ok(state.said.len().to_string())
        })
    }

    fn restate_in<'a>(
        &'a self,
        _channel: &'a str,
        _at: &'a str,
        _note: &'a Note,
        _mark: &'a str,
    ) -> Task<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn take_back<'a>(&'a self, _at: &'a str) -> Task<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn told_in<'a>(
        &'a self,
        _channel: &'a str,
        _thread: Option<&'a str>,
        _mark: &'a str,
    ) -> Task<'a, Result<Option<String>>> {
        Box::pin(async { Ok(None) })
    }
}
