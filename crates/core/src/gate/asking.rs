//! Requests that wait for a decision: what the model says, what the person
//! answers, and what happens when neither does.

use super::acting::{describe_whole, is_undecided, said_for, with_said};
use super::limits::hash;
use super::{Gate, number, request_words};
use crate::entrance::Entrance;
use crate::operation::Asked;
use crate::request::{Decision, Judged, Request, State};
use crate::store::Session;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::Reworded;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::time::Duration;

/// How long a request waits for the model before the person is asked.
const JUDGING: SignedDuration = SignedDuration::from_mins(2);

const LONGEST_WHY: usize = 1_000;

impl Gate {
    /// Shows what waits to be decided on, once it is not what the caller has
    /// seen.
    pub(super) async fn show_pending(&self, asked: &Asked) -> Result<Value> {
        let seen = asked.number("seen");
        let wait = Duration::from_secs(asked.number("wait").unwrap_or(0).min(300));
        let until = tokio::time::Instant::now() + wait;
        let mut news = self.0.pending.subscribe();
        loop {
            // Read before the requests: a change in between is then shown
            // twice, and never missed.
            let revision = *news.borrow_and_update();
            if seen != Some(revision) || tokio::time::Instant::now() >= until {
                // A rule written after something was said holds for it too.
                let rules = self.usable_rules().await?;
                let now = self.now();
                return self.0.store.write(|session| {
                    if let Some(rules) = &rules {
                        self.forget_forbidden(session, rules, now)?;
                    }
                    let mut pending = json!({ "revision": revision, "judge": [], "waiting": [] });
                    for request in session.open_requests()? {
                        let list = match request.state {
                            State::Judging => "judge",
                            State::Waiting => "waiting",
                            _ => continue,
                        };
                        let mut shown = describe_whole(&request);
                        let content = session.content(request.id)?;
                        shown["shows"] = json!(content.map(|content| content.shows));
                        with_said(&mut shown, said_for(session, &request, rules.is_some())?);
                        if let Some(list) = pending[list].as_array_mut() {
                            list.push(shown);
                        }
                    }
                    Ok(pending)
                });
            }
            let _ = tokio::time::timeout_at(until, news.changed()).await;
        }
    }

    /// The model's verdict. It can let a request pass that nothing forbids, or
    /// leave it to the person.
    pub(super) fn take_verdict(&self, asked: &Asked) -> Result<Value> {
        let (id, round) = named(asked)?;
        let verdict = asked.need("verdict")?;
        let (state, reason) = match verdict {
            "pass" => (State::Approved, None),
            "ask" => (State::Waiting, Some("model")),
            // Not put before the person: one consent given in haste could do harm
            // that cannot be undone.
            "refuse" => (State::Refused, Some("model")),
            _ => return Err(GateError::malformed("verdict must be pass, ask or refuse")),
        };
        let why: String = asked.need("why")?.chars().take(LONGEST_WHY).collect();
        let now = self.now();
        let request = self.0.store.write(|session| {
            let mut request = session.request(id)?;
            if request.state != State::Judging {
                return Err(GateError::NotWaiting);
            }
            if request.round != round {
                return Err(GateError::StaleVersion);
            }
            if now >= request.expires {
                self.change(session, &mut request, State::Expired, None, now)?;
                return Ok(request);
            }
            request.judged = Some(Judged {
                verdict: verdict.into(),
                why: Some(why.clone()),
            });
            // The record cannot be erased, and the reason can repeat a text.
            session.record(now, "judged", Some(id), &json!({ "verdict": verdict }))?;
            if state != State::Waiting {
                request.decided = Some(Decision::Model { why: Some(why) });
                request.decided_at = Some(now);
            }
            self.change(session, &mut request, state, reason, now)?;
            Ok(request)
        })?;
        self.decided(request)
    }

    /// The person's answer. It names the version they read, so that a request
    /// which changed meanwhile is not approved unseen.
    pub(super) async fn take_answer(
        &self,
        entrance: &Entrance,
        asked: &Asked,
        yes: bool,
    ) -> Result<Value> {
        let (id, round) = match yes {
            true => named(asked).map(|(id, round)| (id, Some(round)))?,
            false => asked.request()?,
        };
        let open = |session: &Session| {
            let request = session.request(id)?;
            if round.is_some_and(|round| round != request.round) {
                return Err(GateError::StaleVersion);
            }
            match is_undecided(request.state) {
                true => Ok(request),
                false => Err(GateError::NotWaiting),
            }
        };
        let reworded = match asked.text("text") {
            Some(text) => {
                let request = self.0.store.read(open)?;
                Some(self.reword(&request, text).await?)
            }
            None => None,
        };
        let via = match entrance {
            Entrance::Akasha => "desk",
            _ => "command",
        };
        let now = self.now();
        let request = self.0.store.write(|session| {
            // Once more, since rendering the new text took a while.
            let mut request = open(session)?;
            if now >= request.expires {
                self.change(session, &mut request, State::Expired, None, now)?;
                return Ok(request);
            }
            let changed = match reworded {
                Some(reworded) => self.put_text(session, &mut request, reworded)?,
                None => false,
            };
            let answer = if yes { "yes" } else { "no" };
            request.decided = Some(Decision::Person {
                answer: answer.into(),
                via: via.into(),
                changed,
            });
            request.decided_at = Some(now);
            let entry = json!({ "answer": answer, "via": via, "changed": changed });
            session.record(now, "answered", Some(id), &entry)?;
            let (state, why) = match yes {
                true => (State::Approved, None),
                false => (State::Refused, Some("person")),
            };
            self.change(session, &mut request, state, why, now)?;
            Ok(request)
        })?;
        self.decided(request)
    }

    fn decided(&self, request: Request) -> Result<Value> {
        self.0.acts.notify_one();
        match request.state {
            State::Expired => Err(GateError::NotWaiting),
            _ => Ok(json!({ "request": describe_whole(&request) })),
        }
    }

    async fn reword(&self, request: &Request, text: &str) -> Result<Reworded> {
        if !request.editable {
            return Err(GateError::malformed("the text of this request is fixed"));
        }
        let live = self.live(&request.account)?;
        if live.connection != request.connection {
            return Err(GateError::NotWaiting);
        }
        let content = self.0.store.read(|session| session.content(request.id))?;
        let content = content.ok_or(GateError::NotWaiting)?;
        live.service
            .reword(&request.target, &content.payload, text)
            .await
    }

    /// Puts the person's text in the place of the one it was asked with.
    /// False when it is the same in the end.
    fn put_text(
        &self,
        session: &Session,
        request: &mut Request,
        reworded: Reworded,
    ) -> Result<bool> {
        let mut content = session.content(request.id)?.ok_or(GateError::NotWaiting)?;
        if content.shows == reworded.shows {
            return Ok(content.before.is_some());
        }
        // A request asked about twice can have been changed twice. What counts
        // is the text it was asked with.
        let shown = std::mem::replace(&mut content.shows, reworded.shows);
        content.before = Some(content.before.unwrap_or(shown)).filter(|one| *one != content.shows);
        content.payload = reworded.payload;
        session.set_content(request.id, &content)?;
        request.notifies = reworded.notifies;
        request.digest = request.digest_of(&content.payload);
        Ok(content.before.is_some())
    }

    /// The person takes a refusal back, so that the same can be asked again.
    pub(super) fn lift(&self, asked: &Asked) -> Result<Value> {
        let (id, _) = asked.request()?;
        let now = self.now();
        self.0.store.write(|session| {
            let request = session.request(id)?;
            let mut root = session
                .refusal(&request.subject, &request.digest)?
                .ok_or(GateError::NotWaiting)?;
            root.lifted = true;
            session.save_request(&root)?;
            session.record(now, "refusal_lifted", Some(root.id), &json!({}))?;
            Ok(json!({ "lifted": root.id }))
        })
    }

    pub(super) fn expire(&self, now: Timestamp) -> Result<()> {
        self.0.store.write(|session| {
            for mut request in session.open_requests()? {
                let undone = is_undecided(request.state) || request.state == State::Approved;
                if undone && now >= request.expires {
                    self.change(session, &mut request, State::Expired, None, now)?;
                } else if request.state == State::Judging && now >= request.updated + JUDGING {
                    let why = Some("not_judged");
                    self.change(session, &mut request, State::Waiting, why, now)?;
                }
            }
            Ok(())
        })
    }

    /// What the person said is no longer what it was. A verdict about a
    /// request that rested on it is then one about something else, while the
    /// person knows what they said.
    pub(super) fn reconsider(&self, session: &Session, subjects: &[String]) -> Result<()> {
        for mut request in session.open_requests()? {
            if is_undecided(request.state) && subjects.contains(&request_words(request.id)) {
                if request.state == State::Judging {
                    request.round += 1;
                    session.save_request(&request)?;
                }
                self.0.pending.send_modify(|count| *count += 1);
            }
        }
        Ok(())
    }
}

impl Request {
    /// Names an action with this payload, to notice the same one asked again.
    pub(super) fn digest_of(&self, payload: &Value) -> String {
        hash(&json!([self.connection, self.action, self.target.id, payload]).to_string())
    }
}

/// The request with the version that was read.
fn named(asked: &Asked) -> Result<(i64, u32)> {
    match asked.request()? {
        (id, Some(round)) => Ok((id, round)),
        (id, None) => Err(GateError::malformed(format!(
            "name the request with its version, as `request {}` shows it in `ref`",
            number(id.unsigned_abs())
        ))),
    }
}
