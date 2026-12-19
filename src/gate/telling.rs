//! What Gate says and shows itself in the person's services.

use super::limits::Matched;
use super::{Gate, place_of, plain_task, random};
use crate::error::{GateError, Result};
use crate::operation::Asked;
use crate::rules::Verdict;
use crate::service::{Note, Person, Place};
use crate::store::{Notice, Shown, Sign};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Everything Akasha can have Gate say. The words are fixed: nothing an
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

const LONGEST_LINK: usize = 1_000;

/// What the message that says how much waits should say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Tally {
    count: u64,
    link: Option<String>,
}

/// The message that says how much waits, as it stands.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Posted {
    connection: String,
    mark: String,
    /// Unset while it is not known to have arrived. Empty when the service
    /// refused it.
    at: Option<String>,
    shows: Tally,
}

impl Tally {
    fn note(&self) -> Note {
        let text = match self.count {
            0 => "Nothing waits for you any more.".into(),
            1 => "One thing waits for you.".into(),
            many => format!("{many} things wait for you."),
        };
        Note {
            text,
            link: self.link.clone().filter(|_| self.count > 0),
        }
    }
}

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
        for sign in self.0.store.read(|session| session.open_signs())? {
            // What cannot be shown now must not keep back what comes after it.
            // It is tried again at the next turn.
            let _ = self.show_sign(&sign).await;
        }
        let Some((account, service)) = self.person() else {
            return Ok(());
        };
        let person = service.person().ok_or(GateError::UnknownAccount)?;
        let mut after = 0;
        while let Some(notice) = self.0.store.read(|session| session.next_notice(after))? {
            after = notice.n;
            let _ = self.post_notice(person, &notice).await;
        }
        self.post_tally(&self.live(&account)?.connection, person)
            .await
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
                let note = notice.text.as_str().into();
                match person.tell(&note, thread, &notice.mark).await {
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

    /// Says how much waits for the person, in one message. It is changed in its
    /// place while something waits. When something waits after nothing did, a
    /// new message takes its place, since a change alone alerts nobody.
    async fn post_tally(&self, connection: &str, person: &dyn Person) -> Result<()> {
        let (wanted, posted) = self
            .0
            .store
            .read(|session| Ok((session.settled("tally")?, session.settled("tally_posted")?)))?;
        let Some(wanted) = wanted.and_then(|text| serde_json::from_str::<Tally>(&text).ok()) else {
            return Ok(());
        };
        let mut posted = posted
            .and_then(|text| serde_json::from_str::<Posted>(&text).ok())
            .filter(|posted| posted.connection == connection);
        if let Some(one) = &mut posted
            && one.at.is_none()
        {
            // Gate stopped, or the connection broke, while posting it.
            one.at = told(person, None, &one.mark).await?;
        }
        let standing = posted.and_then(|one| {
            let at = one.at.clone().filter(|at| !at.is_empty())?;
            Some((at, one))
        });
        if let Some((at, mut one)) = standing {
            if one.shows == wanted || one.shows.count == 0 && wanted.count == 0 {
                return self.save_tally(&one);
            }
            let gone = if one.shows.count == 0 {
                match person.take_back(&at).await {
                    // Refused, such as for a message somebody removed already.
                    Ok(()) | Err(GateError::ServiceRefused(_)) => true,
                    Err(error) => return Err(error),
                }
            } else {
                match person.restate(&at, &wanted.note(), &one.mark).await {
                    Ok(()) => false,
                    Err(GateError::ServiceRefused(_)) => true,
                    Err(error) => return Err(error),
                }
            };
            if !gone {
                one.shows = wanted;
                return self.save_tally(&one);
            }
        }
        if wanted.count == 0 {
            return Ok(());
        }
        let mut one = Posted {
            connection: connection.into(),
            mark: random(),
            at: None,
            shows: wanted,
        };
        self.save_tally(&one)?;
        one.at = match person.tell(&one.shows.note(), None, &one.mark).await {
            Ok(at) => Some(at),
            Err(GateError::ServiceRefused(_)) => Some(String::new()),
            Err(error) => return Err(error),
        };
        self.save_tally(&one)
    }

    fn save_tally(&self, posted: &Posted) -> Result<()> {
        let text = json!(posted).to_string();
        self.0.store.write(|session| {
            match session.settled("tally_posted")?.as_ref() == Some(&text) {
                true => Ok(()),
                false => session.settle("tally_posted", &text),
            }
        })
    }

    async fn show_sign(&self, sign: &Sign) -> Result<()> {
        let live =
            Place::parse(&sign.conversation).and_then(|place| self.live(&place.account).ok());
        let Some(live) = live else {
            return self.0.store.write(|session| session.forget_sign(sign));
        };
        if sign.wanted {
            // Noted first: what may stand there has to be taken away later.
            self.0
                .store
                .write(|session| session.show_sign(sign, Shown::Perhaps))?;
        }
        let there = match sign.wanted || sign.shown != Shown::No {
            true => live.service.sign(&sign.message, sign.wanted).await,
            false => Ok(()),
        };
        match there {
            Ok(()) if sign.wanted => self
                .0
                .store
                .write(|session| session.show_sign(sign, Shown::Yes)),
            // Refused, it is not worth another try: a sign says nothing that
            // the answer will not say.
            Ok(()) | Err(GateError::ServiceRefused(_)) => {
                self.0.store.write(|session| session.forget_sign(sign))
            }
            Err(error) => Err(error),
        }
    }

    /// Akasha has Gate say one of a few fixed things.
    pub(super) async fn notify(&self, asked: &Asked) -> Result<Value> {
        let name = asked.need("notice")?;
        let news = match name {
            "waiting" => self.tell_waiting(asked)?,
            "thinking" => self.show_thinking(asked).await?,
            _ => self.say_notice(name, asked)?,
        };
        self.0.posts.notify_one();
        Ok(json!({ "notice": name, "repeat": !news }))
    }

    fn tell_waiting(&self, asked: &Asked) -> Result<bool> {
        let count = asked
            .number("count")
            .ok_or_else(|| GateError::malformed("count is missing"))?;
        let link = asked.text("link");
        if link.is_some_and(|link| !is_link(link)) {
            return Err(GateError::malformed("link must be the address of a page"));
        }
        let tally = Tally {
            count,
            link: link.map(Into::into),
        };
        let text = json!(tally).to_string();
        self.0.store.write(|session| {
            if session.settled("tally")?.as_ref() == Some(&text) {
                return Ok(false);
            }
            session.settle("tally", &text)?;
            Ok(true)
        })
    }

    /// Shows at the last message of a conversation that it was heard. The sign
    /// goes when a run for the conversation has answered or ended.
    async fn show_thinking(&self, asked: &Asked) -> Result<bool> {
        let place = self.place(asked.need("conversation")?)?;
        let conversation = place.to_string();
        if !self.is_with_person(&place) {
            let live = self.live(&place.account)?;
            let rules = self.rules().await?;
            let matched = Matched {
                connection: &live.connection,
                account: &place.account,
                action: "message.post",
                target: &place.channel,
            };
            let rule = self
                .0
                .store
                .read(|session| self.judge(session, &rules, &matched, self.now()))?;
            if rule.is_some_and(|rule| rule.decision == Verdict::Never) {
                return Err(GateError::Forbidden);
            }
        }
        let now = self.now();
        self.0.store.write(|session| {
            let message = session.latest(&conversation)?.ok_or_else(|| {
                GateError::malformed("conversation must be one that an arrival named")
            })?;
            session.want_sign(&conversation, &message, now)
        })
    }

    fn say_notice(&self, name: &str, asked: &Asked) -> Result<bool> {
        let key = asked.need("key")?;
        let (_, text) = NOTICES
            .iter()
            .find(|(one, _)| *one == name)
            .ok_or_else(|| {
                GateError::malformed(
                    "notice must be delayed, stopped, stuck, paused, waiting or thinking",
                )
            })?;
        let text = match asked.text("task") {
            Some(task) => format!("Task {}: {text}", plain_task(task)?),
            None => (*text).into(),
        };
        let thread = match asked.text("conversation") {
            Some(conversation) => Some(
                place_of(&format!("conversation:{conversation}"))
                    .filter(|place| self.is_with_person(place))
                    .ok_or_else(|| {
                        GateError::malformed(
                            "conversation must be a thread of the direct conversation",
                        )
                    })?
                    .thread,
            ),
            None => None,
        };
        let now = self.now();
        self.0.store.write(|session| {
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
                &json!({ "notice": name, "task": asked.text("task"), "thread": thread }),
            )?;
            Ok(true)
        })
    }
}

/// An address that cannot pass for anything else where it is shown.
fn is_link(text: &str) -> bool {
    text.len() <= LONGEST_LINK
        && ["https://", "http://"].iter().any(|scheme| {
            text.strip_prefix(scheme)
                .is_some_and(|rest| !rest.is_empty())
        })
        && text
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"<>|\"\\`".contains(&byte))
}

/// Finds a message of Gate's own. Where the service refuses to look, such as
/// in a thread that is gone, it counts as not found.
async fn told(person: &dyn Person, thread: Option<&str>, mark: &str) -> Result<Option<String>> {
    match person.told(thread, mark).await {
        Err(GateError::ServiceRefused(_)) => Ok(None),
        found => found,
    }
}
