//! What a program that runs Gate within itself needs for its own tests. It is
//! there with the feature `testing`, which belongs among the
//! `dev-dependencies`: a Gate built with it never opens the keychain of the
//! system, and starts with [`KeySource::Given`](crate::KeySource::Given) alone.
//!
//! [`Board`] stands in for a service. There is no way to bring a connector of
//! one's own, not even for a test: it would be handed the keys of accounts.

use crate::{
    AccountId, ActsAs, Connector, Ended, Gate, GateError, Reach, Reference, Result, Target, Task,
    Waiting,
};
use akasha_gate_connector::input::{self, Fields};
use akasha_gate_connector::service::{
    self, Arrival, Begun, Caller, Ear, Facts, Guide, Keys, Memory, Place, Plan, Sent, Service,
    Setup, SignedIn, What, Whose,
};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::watch;

/// Ends a question as Gate does when it waits no longer for the answer.
pub fn end(wait: &Waiting, why: Ended) {
    akasha_gate_core::testing::end(wait, why);
}

/// A made-up service, held in memory: a place where people write to each
/// other. Its tools are `message.post`, with `to`, `text` and `thread`, and
/// `messages.list`, with `in` and `thread`. A post without `to` goes to the
/// person, or to the thread of a channel the run is for. A run has of the direct
/// conversation only what belongs to its work.
///
/// | Place | Id | Who is there |
/// | --- | --- | --- |
/// | `person` | `D1` | the person, in the direct conversation |
/// | `#proofs` | `P1` | mika and jun |
/// | `#payroll` | `P2` | mika and jun |
///
/// An account of it is connected with any `pin` but `wrong`, or by signing in
/// with any `setup` but `wrong`. The link for that is not to be opened: its
/// `state` and `back` are what the service would send the browser back with.
#[derive(Clone, Default)]
pub struct Board(Within);

/// Who says something on a [`Board`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    /// The person Gate works for, who is called rin there.
    Person,
    /// Somebody else, who is called mika.
    Other,
}

/// What becomes of the next post, where it is not simply done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// The service refuses it.
    Refused,
    /// It never arrives, and nobody can tell: it ends as `unknown`.
    Lost,
    /// It arrives and its answer is lost, so that Gate has to look for it.
    AnswerLost,
}

/// Something Gate posted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posted {
    /// The name of the place, such as `#proofs`.
    pub place: String,
    pub thread: Option<String>,
    pub text: String,
}

impl Board {
    pub fn new() -> Self {
        Self::default()
    }

    /// The code for this one, to start a Gate with.
    pub fn connector(&self) -> Connector {
        Connector::new(Arc::new(self.0.clone()))
    }

    /// Connects an account without a page to do so from. `gate` has to have been
    /// started with [`Board::connector`].
    pub async fn connect(&self, gate: &Gate, name: impl AsRef<str>) -> Result<AccountId> {
        let asked = json!({
            "op": "connect", "account": name.as_ref(), "kind": KIND, "person": PERSON_THERE,
            "keys": { "pin": "4711" },
        });
        gate.centre().command(&asked).await?;
        let mut accounts = gate.accounts().into_iter();
        let connected = accounts.find(|one| one.name == name.as_ref());
        connected.map(|one| one.id).ok_or(GateError::UnknownAccount)
    }

    /// What Gate posted, oldest first.
    pub fn posted(&self) -> Vec<Posted> {
        let state = self.0.state();
        let own = state.messages.iter().filter(|one| one.mark.is_some());
        own.map(|one| Posted {
            place: one.place.0.into(),
            thread: one.thread.clone(),
            text: one.text.clone(),
        })
        .collect()
    }

    /// Lets the next post go wrong. More than one of these go one after the
    /// other.
    pub fn next(&self, next: Next) {
        self.0.state().next.push_back(next);
    }

    /// Says something in a place, which arrives in every account of this
    /// board, or once Gate runs again. Returns the time of the message, which
    /// stands for its thread.
    ///
    /// # Panics
    ///
    /// Where there is no such place.
    pub fn say(
        &self,
        by: Speaker,
        place: impl AsRef<str>,
        thread: Option<&str>,
        text: impl Into<String>,
    ) -> String {
        let place = place_of(place.as_ref()).expect("the board has a place of this name");
        self.0
            .add(place, thread.map(Into::into), text.into(), Some(by), None)
    }
}

const KIND: &str = "made-up";
const PERSON_THERE: &str = "rin";
const DIRECT: (&str, &str) = ("person", "D1");
const PLACES: &[(&str, &str)] = &[DIRECT, ("#proofs", "P1"), ("#payroll", "P2")];
const MEMBERS: [&str; 2] = ["mika", "jun"];

#[derive(Clone)]
struct Message {
    ts: String,
    at: Timestamp,
    place: (&'static str, &'static str),
    thread: Option<String>,
    text: String,
    by: Option<Speaker>,
    /// What Gate left in its own.
    mark: Option<String>,
}

#[derive(Default)]
struct State {
    messages: Vec<Message>,
    next: VecDeque<Next>,
}

/// Kept apart from [`Board`], so that nobody finds the code for a service in
/// what they are given.
#[derive(Clone, Default)]
struct Within {
    state: Arc<Mutex<State>>,
    /// How many messages there are.
    news: Arc<watch::Sender<usize>>,
}

fn place_of(name: &str) -> Option<(&'static str, &'static str)> {
    let mut places = PLACES.iter();
    places
        .find(|(one, id)| *one == name || *id == name)
        .copied()
}

fn target_of(name: &str) -> Result<Target> {
    let (name, id) = place_of(name).ok_or(GateError::UnknownTarget)?;
    Ok(Target {
        id: id.into(),
        name: name.into(),
        ..Target::default()
    })
}

fn not_wrong(key: &str) -> Result<()> {
    match key {
        "wrong" => Err(GateError::refused("wrong_key")),
        _ => Ok(()),
    }
}

impl Within {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(
        &self,
        place: (&'static str, &'static str),
        thread: Option<String>,
        text: String,
        by: Option<Speaker>,
        mark: Option<String>,
    ) -> String {
        let mut state = self.state();
        let ts = format!("1797671857.{:06}", state.messages.len() + 1);
        state.messages.push(Message {
            ts: ts.clone(),
            at: Timestamp::now(),
            place,
            thread,
            text,
            by,
            mark,
        });
        self.news.send_replace(state.messages.len());
        ts
    }
}

impl service::Connector for Within {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn keys(&self) -> &'static [&'static str] {
        &["pin"]
    }

    fn needs_person(&self) -> bool {
        true
    }

    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>> {
        Box::pin(async move {
            not_wrong(keys.get("pin"))?;
            Ok(SignedIn {
                identity: format!("board/{person}"),
                profile: json!({}),
                shows: json!({
                    "workspace": "The Studio", "app": "secretary",
                    "person": { "id": person, "name": person },
                }),
                position: None,
            })
        })
    }

    fn open(
        &self,
        account: &str,
        _profile: &Value,
        _keys: Keys,
        _memory: Arc<dyn Memory>,
    ) -> Result<Arc<dyn Service>> {
        Ok(Arc::new(Opened {
            account: account.into(),
            board: self.clone(),
        }))
    }

    fn guide(&self) -> Option<&dyn Guide> {
        Some(self)
    }
}

impl Guide for Within {
    fn keys(&self) -> &'static [&'static str] {
        &["setup"]
    }

    fn check(&self, _keys: &Keys) -> Result<()> {
        Ok(())
    }

    fn begin<'a>(
        &'a self,
        keys: &'a Keys,
        back: &'a str,
        state: &'a str,
    ) -> Task<'a, Result<Begun>> {
        Box::pin(async move {
            not_wrong(keys.get("setup"))?;
            let mut link = reqwest::Url::parse("https://made-up.example/allow")
                .map_err(|_| GateError::refused("no_link"))?;
            link.query_pairs_mut()
                .extend_pairs([("state", state), ("back", back)]);
            Ok(Begun {
                link: link.into(),
                setup: Arc::new(Allowed),
            })
        })
    }
}

struct Allowed;

impl Setup for Allowed {
    fn finish<'a>(&'a self, code: &'a str) -> Task<'a, Result<(Keys, String)>> {
        Box::pin(async move {
            not_wrong(code)?;
            let keys = [("pin".to_owned(), "4711".to_owned())];
            Ok((Keys(keys.into()), PERSON_THERE.into()))
        })
    }

    fn undo<'a>(&'a self, _connected: &'a [Keys]) -> Task<'a, Result<bool>> {
        Box::pin(async { Ok(true) })
    }
}

/// The board as one account has it.
struct Opened {
    account: String,
    board: Within,
}

impl Opened {
    fn plan(action: &str, input: &Value, caller: &Caller) -> Result<Plan> {
        let reads = action == "messages.list";
        let fields = match reads {
            true => Fields::of(input, &["in", "thread"])?,
            false => Fields::of(input, &["to", "text", "thread"])?,
        };
        let home = match caller {
            Caller::Run { home, .. } => home.as_ref(),
            Caller::Akasha => None,
        };
        let mut thread = fields.get("thread").map(str::to_owned);
        let place = match (reads, fields.get("to"), home) {
            (true, ..) => fields.need("in")?,
            (_, Some(to), _) => to,
            (_, None, Some(home)) => {
                thread = thread.or_else(|| Some(home.thread.clone()));
                &home.channel
            }
            (_, None, None) => DIRECT.0,
        };
        let mut target = target_of(place)?;
        let direct = target.id == DIRECT.1;
        if let (true, Caller::Run { threads, .. }) = (direct, caller) {
            // The rest of the conversation is for other runs.
            let own = home.filter(|home| home.channel == DIRECT.1);
            thread = match thread {
                Some(one) if threads.contains(&one) => Some(one),
                Some(_) => return Err(GateError::NotAllowed),
                None => own.map(|home| home.thread.clone()),
            };
            if reads && thread.is_none() {
                return Err(GateError::NotAllowed);
            }
        }
        target.thread = thread;
        let text = match reads {
            true => "",
            false => fields.need("text")?,
        };
        Ok(Plan {
            action: action.into(),
            reach: (!direct).then(|| Reach {
                kind: "channel".into(),
                people: MEMBERS.len(),
                members: MEMBERS.map(Into::into).into(),
                ..Reach::default()
            }),
            facts: Facts {
                only_reads: reads,
                reaches_others: Some(!reads && !direct),
                can_be_undone: Some(direct),
            },
            summary: match reads {
                true => "Read the messages".into(),
                false => "Post a message".into(),
            },
            notifies: Vec::new(),
            shows: text.into(),
            // Gate tells calls apart by this and by the id of the target.
            payload: match reads {
                true => json!({ "thread": target.thread }),
                false => json!({ "thread": target.thread, "text": text }),
            },
            text_at: (!reads).then(|| "/text".into()),
            target,
        })
    }

    fn arrival(&self, message: &Message, by: Speaker) -> Arrival {
        let (name, id) = message.place;
        let (user, by_person) = match by {
            Speaker::Person => (PERSON_THERE, true),
            Speaker::Other => (MEMBERS[0], false),
        };
        let direct = id == DIRECT.1;
        let thread = message.thread.as_ref().unwrap_or(&message.ts);
        Arrival {
            id: format!("{id}:{}", message.ts),
            what: What::New,
            message: format!("{id}:{}", message.ts),
            whose: match by {
                Speaker::Person => Whose::Person,
                Speaker::Other => Whose::Other,
            },
            direct,
            conversation: Place {
                account: self.account.clone(),
                channel: id.into(),
                thread: thread.clone(),
            },
            below: message.thread.as_ref().map(|_| format!("{id}/{thread}")),
            position: None,
            body: json!({
                "kind": "message", "at": message.at, "ts": message.ts, "channel": id,
                "channel_name": name, "thread": thread, "user": user, "user_name": user,
                "by": if by_person { "person" } else { "other" },
                "mentions": false, "named": direct, "text": message.text, "material": [],
            }),
        }
    }
}

impl Service for Opened {
    fn actions(&self) -> &'static [(&'static str, bool)] {
        &[("message.post", false), ("messages.list", true)]
    }

    fn schema(&self, action: &str) -> Value {
        match action {
            "message.post" => input::schema(&["to", "text", "thread"], &["text"]),
            _ => input::schema(&["in", "thread"], &["in"]),
        }
    }

    fn acts_as(&self) -> ActsAs {
        ActsAs::App
    }

    fn target<'a>(&'a self, name: &'a str) -> Task<'a, Result<Target>> {
        Box::pin(async move { target_of(name) })
    }

    fn plan<'a>(
        &'a self,
        action: &'a str,
        input: &'a Value,
        caller: &'a Caller,
    ) -> Task<'a, Result<Plan>> {
        Box::pin(async move { Self::plan(action, input, caller) })
    }

    fn read<'a>(&'a self, plan: &'a Plan) -> Task<'a, Result<Value>> {
        Box::pin(async move {
            let state = self.board.state();
            let there = state.messages.iter().filter(|one| {
                let thread = plan.target.thread.as_ref();
                one.place.1 == plan.target.id
                    && thread.is_none_or(|thread| {
                        *thread == one.ts || one.thread.as_ref() == Some(thread)
                    })
            });
            let messages: Vec<_> = there
                .map(|one| {
                    let user = match one.by {
                        Some(Speaker::Person) => PERSON_THERE,
                        Some(Speaker::Other) => MEMBERS[0],
                        None => "secretary",
                    };
                    json!({
                        "ts": one.ts, "user": user, "text": one.text, "thread": one.thread,
                        "own": one.mark.is_some(),
                    })
                })
                .collect();
            Ok(json!({ "messages": messages }))
        })
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
    ) -> Task<'a, Sent> {
        Box::pin(async move {
            let next = self.board.state().next.pop_front();
            match next {
                Some(Next::Refused) => return Sent::Failed("board_full".into()),
                Some(Next::Lost) => return Sent::Unknown,
                Some(Next::AnswerLost) | None => {}
            }
            let Some(place) = place_of(&target.id) else {
                return Sent::Failed("no_such_place".into());
            };
            let text = payload["text"].as_str().unwrap_or_default().to_owned();
            let thread = target.thread.clone();
            let ts = self.board.add(place, thread, text, None, Some(mark.into()));
            match next {
                None => Sent::Done(Reference {
                    id: format!("{}/{ts}", target.id),
                    link: None,
                }),
                Some(_) => Sent::Unknown,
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
            let state = self.board.state();
            let mut messages = state.messages.iter();
            let found = messages.find(|one| one.mark.as_deref() == Some(mark));
            Ok(found.map(|one| Reference {
                id: format!("{}/{}", target.id, one.ts),
                link: None,
            }))
        })
    }

    fn direct(&self) -> Option<&str> {
        Some(DIRECT.1)
    }

    fn listen(self: Arc<Self>, ear: Arc<dyn Ear>) -> Option<Task<'static, ()>> {
        Some(Box::pin(async move {
            let mut news = self.board.news.subscribe();
            // Gate knows what it had before.
            let mut given = 0;
            loop {
                let there = *news.borrow_and_update();
                let arrivals = {
                    let state = self.board.state();
                    let new = state.messages[given..there].iter();
                    new.filter_map(|one| Some(self.arrival(one, one.by?)))
                        .collect()
                };
                if ear.resumed().is_ok() && ear.arrived(arrivals).is_ok() {
                    given = there;
                    let _ = news.changed().await;
                } else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KeySource, MasterKey, Request, State, Subject};
    use crate::{Settings, Web};

    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_has_of_the_direct_conversation_only_what_belongs_to_its_work() {
        let (dir, board) = (tempfile::tempdir().unwrap(), Board::new());
        let gate = Gate::start(Settings {
            dir: dir.path().into(),
            key: KeySource::Given(MasterKey::parse(&MasterKey::generate()).unwrap()),
            connectors: vec![board.connector()],
            hooks: Vec::new(),
            receivers: Vec::new(),
            web: Web {
                origin: "http://localhost:4173".into(),
                grant_page: "/allow".into(),
            },
        })
        .await
        .unwrap();
        board.connect(&gate, "studio").await.unwrap();
        let mine = board.say(Speaker::Person, "person", None, "Are the proofs dry?");
        let other = board.say(Speaker::Person, "person", None, "Who is ill today?");
        let channel = board.say(Speaker::Other, "#proofs", None, "They are wet.");
        let run_in = |place: &str, thread: &str| {
            let subject = Subject::Conversation(format!("studio/{place}/{thread}"));
            let (_, token) = gate.open_run(subject).unwrap();
            gate.centre().asker_of(token.expose()).unwrap()
        };
        let call = async |asker, tool: &str, arguments: Value| {
            let request = Request {
                account: "studio".into(),
                tool: tool.into(),
                arguments,
                ..Request::default()
            };
            gate.call(asker, request, Duration::from_secs(20)).await
        };

        let run = run_in("D1", &mine);
        call(&run, "message.post", json!({ "text": "They are." }))
            .await
            .unwrap();
        assert_eq!(board.posted()[0].thread.as_ref(), Some(&mine));
        let read = call(&run, "messages.list", json!({ "in": "person" })).await;
        let State::Done { result, .. } = read.unwrap() else {
            panic!("the messages were not read");
        };
        let texts = result["messages"].as_array().unwrap().iter();
        let texts: Vec<_> = texts.map(|one| one["text"].as_str().unwrap()).collect();
        assert_eq!(texts, ["Are the proofs dry?", "They are."]);
        for (tool, arguments) in [
            ("messages.list", json!({ "in": "person", "thread": other })),
            ("message.post", json!({ "text": "Jun.", "thread": other })),
        ] {
            let refused = call(&run, tool, arguments).await;
            assert_eq!(refused.unwrap_err().code(), "not_allowed", "{tool}");
        }

        // One that works in a channel answers there.
        let run = run_in("P1", &channel);
        call(&run, "message.post", json!({ "text": "Turn them." }))
            .await
            .unwrap();
        let posted = &board.posted()[1];
        assert_eq!(
            (&*posted.place, posted.thread.as_ref()),
            ("#proofs", Some(&channel))
        );
        let refused = call(&run, "messages.list", json!({ "in": "person" })).await;
        assert_eq!(refused.unwrap_err().code(), "not_allowed");
        gate.stop().await;
    }
}
