//! Questions to the person, their answers, and Gate's own messages.

use super::acting::describe;
use super::{Gate, number, place_of, plain_task, random};
use crate::error::{GateError, Result};
use crate::operation::Asked;
use crate::request::{Decision, Posted, Request, State};
use crate::service::{Person, Place, Press, Question};
use crate::store::Notice;
use jiff::Timestamp;
use serde_json::{Value, json};
use std::sync::PoisonError;

/// Everything Reflex can have Gate say. The words are fixed: nothing an
/// agent wrote reaches the person as if Gate had said it.
const NOTICES: &[(&str, &str)] = &[
    (
        "delayed",
        "I have your message but cannot start on it yet. It is kept, and I will.",
    ),
    (
        "stopped",
        "I was interrupted before I was done. It is kept, and I will go on.",
    ),
    (
        "stuck",
        "I tried several times and did not get on, so I stopped trying. Please have a look.",
    ),
    (
        "paused",
        "I reached the limit you set for today and go on when it ends.",
    ),
];

impl Gate {
    /// Keeps what the person sees in step with what is kept.
    pub(super) async fn post_forever(self) {
        loop {
            // A service that does not answer is asked again at the next turn.
            let _ = self.post().await;
            let _ = tokio::time::timeout(self.0.pace, self.0.posts.notified()).await;
        }
    }

    async fn post(&self) -> Result<()> {
        let open = self.0.store.read(|session| session.open_requests())?;
        let Some((account, service)) = self.person() else {
            for request in open {
                self.forget_question(&request)?;
            }
            return Ok(());
        };
        let person = service.person().ok_or(GateError::UnknownAccount)?;
        // What cannot be shown now must not keep back what comes after it. It
        // is tried again at the next turn.
        for request in open {
            if request
                .question
                .as_ref()
                .is_some_and(|posted| posted.account != account)
            {
                self.forget_question(&request)?;
            } else {
                let _ = self.show(&account, person, request).await;
            }
        }
        self.settle_leftovers(person).await;
        let mut after = 0;
        while let Some(notice) = self.0.store.read(|session| session.next_notice(after))? {
            after = notice.n;
            let _ = self.post_notice(person, &notice).await;
        }
        Ok(())
    }

    async fn post_notice(&self, person: &dyn Person, notice: &Notice) -> Result<()> {
        let thread = notice.thread.as_deref();
        let found = match notice.tried {
            true => told(person, thread, &notice.mark).await?,
            false => None,
        };
        let at = match found {
            Some(at) => at,
            None => {
                self.0
                    .store
                    .write(|session| session.tried_notice(notice.n))?;
                match person.tell(&notice.text, thread, &notice.mark).await {
                    Ok(at) => at,
                    Err(GateError::ServiceRefused(why)) => format!("refused:{why}"),
                    Err(error) => return Err(error),
                }
            }
        };
        self.0
            .store
            .write(|session| session.sent_notice(notice.n, &at))
    }

    /// The account of the question is gone, so nobody sees it any more.
    fn forget_question(&self, request: &Request) -> Result<()> {
        let posted_elsewhere = request.question.is_some();
        if !posted_elsewhere || request.shown.as_deref() == Some(&request.showing()) {
            return Ok(());
        }
        self.0.store.write(|session| {
            let mut request = session.request(request.id)?;
            // While it waits, a newly connected account takes the question over.
            if request.state == State::Waiting {
                request.question = None;
                request.shown = None;
            } else {
                request.shown = Some(request.showing());
            }
            session.save_request(&request)
        })
    }

    async fn show(&self, account: &str, person: &dyn Person, request: Request) -> Result<()> {
        let showing = request.showing();
        if request.shown.as_deref() == Some(&showing) {
            return Ok(());
        }
        let waits = request.state == State::Waiting;
        let Some(posted) = &request.question else {
            return match waits {
                true => self.pose(account, person, request).await,
                false => Ok(()),
            };
        };
        let at = match &posted.at {
            Some(at) => Some(at.clone()),
            // Gate stopped, or the connection broke, while posting it.
            None => {
                let mark = question_mark(&request, posted.round);
                told(person, posted.thread.as_deref(), &mark).await?
            }
        };
        let current = posted.round == request.round;
        match at {
            None if waits => self.pose(account, person, request).await,
            None => self.save_shown(request.id, None, &showing),
            Some(at) if waits && current => self.save_shown(request.id, Some(&at), &showing),
            Some(at) => {
                let question = self.question(&request, posted.round)?;
                let result = match waits {
                    true => "Who can see it has changed since. I ask again below.".into(),
                    false => result(&request),
                };
                match person.settle(&question, &at, &result).await {
                    // Such as a question the person deleted.
                    Ok(()) | Err(GateError::ServiceRefused(_)) => {}
                    Err(error) => return Err(error),
                }
                match waits {
                    true => self.pose(account, person, request).await,
                    false => self.save_shown(request.id, Some(&at), &showing),
                }
            }
        }
    }

    /// Posts the question, noting first that it is about to.
    async fn pose(&self, account: &str, person: &dyn Person, request: Request) -> Result<()> {
        let thread = place_of(&request.subject)
            .filter(|place| place.account == account && place.channel == person.channel())
            .map(|place| place.thread);
        let round = request.round;
        let posted = Posted {
            round,
            account: account.into(),
            thread,
            at: None,
        };
        self.0.store.write(|session| {
            let mut request = session.request(request.id)?;
            request.question = Some(posted.clone());
            request.shown = None;
            session.save_request(&request)
        })?;
        let mut question = self.question(&request, round)?;
        question.thread = posted.thread;
        let at = match person.ask(&question, &question_mark(&request, round)).await {
            Ok(at) => at,
            Err(GateError::ServiceRefused(why)) => {
                // It can still be answered with the command.
                self.0.store.write(|session| {
                    session.record(
                        self.now(),
                        "question_refused",
                        Some(request.id),
                        &json!({ "why": why }),
                    )
                })?;
                String::new()
            }
            Err(error) => return Err(error),
        };
        self.save_shown(request.id, Some(&at), &format!("waiting:{round}"))
    }

    fn save_shown(&self, id: i64, at: Option<&str>, shown: &str) -> Result<()> {
        self.0.store.write(|session| {
            let mut request = session.request(id)?;
            if let (Some(posted), Some(at)) = (&mut request.question, at) {
                posted.at = Some(at.into());
            }
            request.shown = Some(shown.into());
            session.save_request(&request)
        })
    }

    fn question(&self, request: &Request, round: u32) -> Result<Question> {
        let content = self.0.store.read(|session| session.content(request.id))?;
        Ok(Question {
            request: request.id,
            round,
            account: request.account.clone(),
            summary: request.summary.clone(),
            target: request.target.clone(),
            reach: request.reach.clone(),
            class: request.class,
            earlier: request.earlier,
            notifies: request.notifies.clone(),
            content: content.map(|content| content.shows).unwrap_or_default(),
            reason: request.reason.clone(),
            expires: request.expires,
            thread: request
                .question
                .as_ref()
                .and_then(|posted| posted.thread.clone()),
        })
    }

    async fn settle_leftovers(&self, person: &dyn Person) {
        let leftovers = std::mem::take(
            &mut *self
                .0
                .leftovers
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for (id, at) in leftovers {
            let Ok(request) = self.0.store.read(|session| session.request(id)) else {
                continue;
            };
            if let Ok(question) = self.question(&request, request.round) {
                let text = "This question is no longer open. Nothing was done with your answer.";
                // Only tidies up; an answer given here never counts.
                let _ = person.settle(&question, &at, text).await;
            }
        }
    }

    /// A pressed button counts on the message where Gate asked, and nowhere
    /// else.
    pub(super) fn press(&self, account: &str, press: &Press) -> Result<()> {
        let now = self.now();
        let leftover = self.0.store.write(|session| {
            let Ok(mut request) = session.request(press.request) else {
                return Ok(true);
            };
            let there = request.question.as_mut().is_some_and(|posted| {
                let same = posted.account == account && posted.round == press.round;
                // Pressed before Gate learned that the question had arrived.
                let first = same && posted.at.is_none();
                if first {
                    posted.at = Some(press.at.clone());
                }
                first || same && posted.at.as_deref() == Some(&press.at)
            });
            if !there || request.state != State::Waiting || request.round != press.round {
                session.record(
                    now,
                    "press_ignored",
                    Some(press.request),
                    &json!({ "state": request.state, "round": press.round }),
                )?;
                // A second press on the question itself: that message shows
                // what became of the request, and goes on doing so.
                let shown = request.question.and_then(|posted| posted.at);
                return Ok(shown.as_deref() != Some(&press.at));
            }
            self.settle_answer(session, &mut request, press.yes, "button", now)?;
            Ok(false)
        })?;
        if leftover {
            self.0
                .leftovers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((press.request, press.at.clone()));
        }
        self.0.acts.notify_one();
        self.0.posts.notify_one();
        Ok(())
    }

    fn settle_answer(
        &self,
        session: &crate::store::Session,
        request: &mut Request,
        yes: bool,
        via: &str,
        now: Timestamp,
    ) -> Result<()> {
        if now >= request.expires {
            return self.change(session, request, State::Expired, None, now);
        }
        request.decided = Some(Decision::Person {
            answer: if yes { "yes" } else { "no" }.into(),
            via: via.into(),
        });
        request.decided_at = Some(now);
        session.record(
            now,
            "answered",
            Some(request.id),
            &json!({ "answer": if yes { "yes" } else { "no" }, "via": via }),
        )?;
        let (state, why) = match yes {
            true => (State::Approved, None),
            false => (State::Refused, Some("person")),
        };
        self.change(session, request, state, why, now)
    }

    /// The person answers on the machine. They name the round they read, so
    /// that a question which changed meanwhile is not answered unseen.
    pub(super) fn answer_by_command(&self, asked: &Asked, yes: bool) -> Result<Value> {
        let (id, round) = asked.request()?;
        if yes && round.is_none() {
            return Err(GateError::malformed(
                "name the request with its version, such as 12@1, as `request 12` shows it",
            ));
        }
        let now = self.now();
        let request = self.0.store.write(|session| {
            let mut request = session.request(id)?;
            if round.is_some_and(|round| round != request.round) {
                return Err(GateError::StaleVersion);
            }
            if request.state != State::Waiting {
                return Err(GateError::NotWaiting);
            }
            self.settle_answer(session, &mut request, yes, "command", now)?;
            Ok(request)
        })?;
        self.0.acts.notify_one();
        self.0.posts.notify_one();
        match request.state {
            State::Expired => Err(GateError::NotWaiting),
            _ => Ok(json!({ "request": describe(&request) })),
        }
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
        let expired = self.0.store.write(|session| {
            let mut expired = false;
            for mut request in session.open_requests()? {
                if matches!(request.state, State::Waiting | State::Approved)
                    && now >= request.expires
                {
                    self.change(session, &mut request, State::Expired, None, now)?;
                    expired = true;
                }
            }
            Ok(expired)
        })?;
        if expired {
            self.0.posts.notify_one();
        }
        Ok(())
    }

    /// Reflex has Gate say one of a few fixed things.
    pub(super) fn notify_person(&self, asked: &Asked) -> Result<Value> {
        let name = asked.need("notice")?;
        let key = asked.need("key")?;
        let (_, text) = NOTICES
            .iter()
            .find(|(one, _)| *one == name)
            .ok_or_else(|| {
                GateError::malformed("notice must be delayed, stopped, stuck or paused")
            })?;
        let text = match asked.text("task") {
            Some(task) => format!("Task {}: {text}", plain_task(task)?),
            None => (*text).into(),
        };
        let thread = match asked.text("conversation") {
            Some(conversation) => Some(
                Place::parse(conversation)
                    .filter(|place| self.is_with_person(place))
                    .ok_or_else(|| {
                        GateError::malformed("conversation must be one that an arrival named")
                    })?
                    .thread,
            ),
            None => None,
        };
        let now = self.now();
        let news = self.0.store.write(|session| {
            if !session.notify(Some(key), &text, thread.as_deref(), &random())? {
                return match session.noticed(key)? {
                    Some(before) if before == text => Ok(false),
                    _ => Err(GateError::KeyReused),
                };
            }
            session.record(
                now,
                "notice",
                None,
                &json!({ "entrance": "reflex", "notice": name, "task": asked.text("task"),
                         "thread": thread }),
            )?;
            Ok(true)
        })?;
        self.0.posts.notify_one();
        Ok(json!({ "notice": name, "repeat": !news }))
    }
}

/// Finds a message of Gate's own. Where the service refuses to look, such as
/// in a thread that is gone, it counts as not found.
async fn told(person: &dyn Person, thread: Option<&str>, mark: &str) -> Result<Option<String>> {
    match person.told(thread, mark).await {
        Err(GateError::ServiceRefused(_)) => Ok(None),
        found => found,
    }
}

fn question_mark(request: &Request, round: u32) -> String {
    format!("{}-q{}", request.mark, number(round.into()))
}

/// What became of a request, in the words its question ends with.
fn result(request: &Request) -> String {
    let link = request
        .outcome
        .as_ref()
        .and_then(|outcome| outcome.link.as_ref())
        .map(|link| format!("\n{link}"))
        .unwrap_or_default();
    match (request.state, &request.decided) {
        (State::Approved | State::Sending, _) => "You agreed. I am on it.".into(),
        (State::Done, _) => format!("Done.{link}"),
        (State::Failed, _) => format!(
            "You agreed, but it was not done ({}).",
            request.why.as_deref().unwrap_or("unnamed")
        ),
        (State::Unknown, _) if !request.looked => "You agreed. I am on it.".into(),
        (State::Unknown, _) => {
            "You agreed, but I could not find out whether it was done. I will not repeat it.".into()
        }
        (State::Refused, Some(Decision::Rule { .. })) => {
            "Not done: one of your rules forbids it now.".into()
        }
        (State::Refused, _) => "You refused. Nothing was sent.".into(),
        (State::Expired, Some(Decision::Person { .. })) => {
            "You agreed, but it could not be done in time. Nothing was sent.".into()
        }
        (State::Expired, _) => "Nobody answered in time. Nothing was sent.".into(),
        (State::Withdrawn, _) => "Your secretary withdrew this. Nothing was sent.".into(),
        (State::Waiting, _) => "This waits for your answer.".into(),
    }
}
