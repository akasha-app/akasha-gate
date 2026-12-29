//! The one message Gate posts about a request that waits for the person, in
//! the conversation it was asked for, and changes in its place once the
//! request has ended.

use super::telling::is_link;
use super::{Gate, is_settled, place_of, random};
use crate::request::{Request, State};
use crate::store::Session;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Note, Person, Place};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

/// Where the messages are kept that may still change.
const SAID: &str = "said";

/// Gate's message about one request, as it stands.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Said {
    connection: String,
    channel: String,
    thread: String,
    mark: String,
    /// Unset while it is not known to have arrived. Empty when it is known
    /// not to stand there, or could not be found again: it is never posted
    /// again.
    at: Option<String>,
    shows: Shown,
    /// Gate does not change it any more, such as after somebody removed it or
    /// a rule forbade posting there. It was posted all the same.
    #[serde(default)]
    left: bool,
}

/// What a message says, to tell whether it has to change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Shown {
    heading: String,
    text: String,
    link: Option<String>,
}

impl From<&Note> for Shown {
    fn from(note: &Note) -> Self {
        Self {
            heading: note.heading.unwrap_or_default().into(),
            text: note.text.clone(),
            link: note.link.clone(),
        }
    }
}

/// How a request stands, as the person is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stands {
    Waits,
    Sent,
    SentAsWritten,
    NotSent,
    Expired,
    NotNeeded,
    Failed,
    Unconfirmed,
}

impl Stands {
    /// `written` says whether the person's own text took the place of the
    /// first, as the outcome tells it: a decision asked for again can have
    /// kept their text without their writing it anew.
    fn of(request: &Request, written: bool) -> Self {
        match request.state {
            State::Done if written => Self::SentAsWritten,
            State::Done => Self::Sent,
            State::Refused => Self::NotSent,
            State::Expired => Self::Expired,
            State::Withdrawn => Self::NotNeeded,
            State::Failed => Self::Failed,
            State::Unknown if request.looked => Self::Unconfirmed,
            // Agreed to, under way or still looked for: it may yet go, or be
            // asked about again.
            _ => Self::Waits,
        }
    }

    /// The heading, what is said in the direct conversation, where `{what}`
    /// stands for what waits, and what is said where others read along.
    fn words(self, japanese: bool) -> (&'static str, &'static str, &'static str) {
        match (self, japanese) {
            (Self::Waits, false) => (
                "Waiting for you",
                "{what} waits for your decision on the Desk.",
                "This answer waits for confirmation.",
            ),
            (Self::Sent, false) => ("Sent", "{what} was sent.", "The answer was sent."),
            (Self::SentAsWritten, false) => (
                "Sent",
                "{what} was sent with your text.",
                "The answer was sent with your text.",
            ),
            (Self::NotSent, false) => (
                "Not sent",
                "{what} was not sent.",
                "The answer was not sent.",
            ),
            (Self::Expired, false) => (
                "Expired",
                "Nobody decided in time, so {what} was not sent.",
                "Nobody decided in time, so the answer was not sent.",
            ),
            (Self::NotNeeded, false) => (
                "No longer needed",
                "{what} is no longer needed and was not sent.",
                "The answer is no longer needed.",
            ),
            (Self::Failed, false) => (
                "Failed",
                "{what} could not be sent.",
                "The answer could not be sent.",
            ),
            (Self::Unconfirmed, false) => (
                "Unconfirmed",
                "I could not confirm whether {what} was sent. I will not send it again.",
                "Whether the answer was sent could not be confirmed.",
            ),
            (Self::Waits, true) => (
                "確認待ち",
                "{what}が、デスクであなたの判断を待っています。",
                "この返事は確認を待っています。",
            ),
            (Self::Sent, true) => ("送信済み", "{what}を送信しました。", "返事を送信しました。"),
            (Self::SentAsWritten, true) => (
                "送信済み",
                "{what}を、あなたの文面で送信しました。",
                "返事を、あなたの文面で送信しました。",
            ),
            (Self::NotSent, true) => (
                "送信せず",
                "{what}は送信しませんでした。",
                "返事は送信しませんでした。",
            ),
            (Self::Expired, true) => (
                "期限切れ",
                "時間内に判断がなかったため、{what}は送信しませんでした。",
                "時間内に判断がなかったため、返事は送信しませんでした。",
            ),
            (Self::NotNeeded, true) => (
                "不要",
                "{what}は不要になったため、送信しませんでした。",
                "返事は不要になりました。",
            ),
            (Self::Failed, true) => (
                "送信失敗",
                "{what}を送信できませんでした。",
                "返事を送信できませんでした。",
            ),
            (Self::Unconfirmed, true) => (
                "未確認",
                "{what}が送信されたか確認できませんでした。もう一度送ることはしません。",
                "返事が送信されたか確認できませんでした。",
            ),
        }
    }
}

/// What waits, in plain words: the kind of action and where it goes, never
/// what it says.
fn what(request: &Request, japanese: bool) -> String {
    let target = &request.target.name;
    match (request.action.as_str(), japanese) {
        ("message.post", false) => format!("a message to {target}"),
        ("message.post", true) => format!("{target} へのメッセージ"),
        (_, false) => format!("an action in {target}"),
        (_, true) => format!("{target} での操作"),
    }
}

/// What the message says now. Fixed words alone, with the kind of action, a
/// name and a link that was checked.
fn note(
    request: &Request,
    written: bool,
    direct: bool,
    japanese: bool,
    desk: Option<&str>,
) -> Note {
    let stands = Stands::of(request, written);
    let (heading, in_direct, elsewhere) = stands.words(japanese);
    if !direct {
        return Note {
            text: elsewhere.into(),
            link: None,
            heading: Some(heading),
        };
    }
    let text = in_direct.replace("{what}", &what(request, japanese));
    let mut letters = text.chars();
    let text = match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => text,
    };
    let link = match stands {
        Stands::Waits => desk.map(Into::into),
        Stands::Sent | Stands::SentAsWritten => {
            request.outcome.as_ref().and_then(|one| one.link.clone())
        }
        _ => None,
    };
    Note {
        text,
        link: link.filter(|link| is_link(link)),
        heading: Some(heading),
    }
}

/// Whether nothing can change any more about the request.
fn is_over(request: &Request) -> bool {
    is_settled(request.state) || request.state == State::Unknown && request.looked
}

fn all_said(session: &Session) -> Result<BTreeMap<i64, Said>> {
    let text = session.settled(SAID)?;
    Ok(text
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default())
}

/// Whether Gate's own message in the conversation tells how the request
/// stands.
pub(super) fn is_told(session: &Session, request: i64) -> Result<bool> {
    let said = all_said(session)?;
    Ok(said
        .get(&request)
        .is_some_and(|one| one.at.as_deref().is_some_and(|at| !at.is_empty())))
}

/// The person's language and the Desk, as Akasha last named them.
struct Settled {
    japanese: bool,
    desk: Option<String>,
}

impl Gate {
    /// Says what waits where the person asked for it, and how it ended.
    pub(super) async fn post_said(&self) -> Result<()> {
        let (settled, said, open) = self.0.store.read(|session| {
            let language = session.settled("language")?;
            let settled = Settled {
                japanese: language
                    .is_some_and(|tag| tag.split('-').next().is_some_and(|one| one == "ja")),
                desk: session.settled("desk")?,
            };
            Ok((settled, all_said(session)?, session.open_requests()?))
        })?;
        for request in open {
            if request.state == State::Waiting && !said.contains_key(&request.id) {
                // What fails is tried again at the next turn.
                let _ = self.say_waiting(request.id, &settled).await;
            }
        }
        for id in said.keys() {
            let _ = self.say_again(*id, &settled).await;
        }
        Ok(())
    }

    /// Posts that the request waits, where the person spoke to the assistant
    /// in the conversation it was asked for.
    async fn say_waiting(&self, id: i64, settled: &Settled) -> Result<()> {
        let (request, spoke) = self.0.store.read(|session| {
            let request = session.request(id)?;
            let spoke = session.words(&request.subject)?.iter().any(|one| one.named);
            Ok((request, spoke))
        })?;
        let Some(place) = place_of(&request.subject).filter(|_| spoke) else {
            return Ok(());
        };
        let live = self.live(&place.account)?;
        let person = live.service.person().ok_or(GateError::UnknownAccount)?;
        let direct = person.channel() == place.channel;
        if !direct {
            self.may_post(&place).await?;
        }
        let note = note(
            &request,
            false,
            direct,
            settled.japanese,
            settled.desk.as_deref(),
        );
        let one = Said {
            connection: live.connection.clone(),
            channel: place.channel.clone(),
            thread: place.thread.clone(),
            mark: random(),
            at: None,
            shows: (&note).into(),
            left: false,
        };
        // Kept before it is posted, and only while it still waits, so that an
        // outcome knows whether it is told.
        let begun = self.0.store.write(|session| {
            let mut said = all_said(session)?;
            if session.request(id)?.state != State::Waiting || said.contains_key(&id) {
                return Ok(false);
            }
            said.insert(id, one.clone());
            save(session, &said)?;
            Ok(true)
        })?;
        if !begun {
            return Ok(());
        }
        self.post_note(person, id, one, &note, &place).await
    }

    /// Posts the message, which happens once at most.
    async fn post_note(
        &self,
        person: &dyn Person,
        id: i64,
        mut one: Said,
        note: &Note,
        place: &Place,
    ) -> Result<()> {
        let posted = person
            .tell_in(&one.channel, note, Some(&one.thread), &one.mark)
            .await;
        one.at = Some(match posted {
            Ok(at) => {
                self.posted_at(place);
                at
            }
            Err(GateError::ServiceRefused(_)) => String::new(),
            Err(error) => return Err(error),
        });
        self.keep_said(id, Some(&one))
    }

    /// Changes the message to say how the request stands now.
    async fn say_again(&self, id: i64, settled: &Settled) -> Result<()> {
        let (request, one, written) = self.0.store.read(|session| {
            let said = all_said(session)?;
            // As the outcome tells it.
            let written = session
                .content(id)?
                .is_some_and(|content| content.before.is_some());
            Ok((session.request(id).ok(), said.get(&id).cloned(), written))
        })?;
        let Some(mut one) = one else {
            return Ok(());
        };
        let Some((request, place)) = request.and_then(|request| {
            let place = place_of(&request.subject)?;
            Some((request, place))
        }) else {
            return self.keep_said(id, None);
        };
        let live = match self.live(&place.account) {
            Ok(live) => live,
            Err(GateError::UnknownAccount) => {
                // An account that waits for its keys comes back with its
                // messages; only one that is gone takes them along.
                let stored = self.0.store.read(|session| session.accounts())?;
                let waits = stored.iter().any(|account| {
                    account.name == place.account && account.connection == one.connection
                });
                return match waits {
                    true => Ok(()),
                    false => self.keep_said(id, None),
                };
            }
            Err(error) => return Err(error),
        };
        // Under a new connection the old message is out of reach.
        if live.connection != one.connection {
            return self.keep_said(id, None);
        }
        let person = live.service.person().ok_or(GateError::UnknownAccount)?;
        let direct = person.channel() == one.channel;
        let wanted = note(
            &request,
            written,
            direct,
            settled.japanese,
            settled.desk.as_deref(),
        );
        if one.at.is_none() {
            // Gate stopped, or the connection broke, while posting it. What
            // is not found could still stand there, or have been removed by
            // somebody, so it is given up rather than posted a second time.
            one.at = Some(
                match person
                    .told_in(&one.channel, Some(&one.thread), &one.mark)
                    .await
                {
                    Ok(Some(at)) => {
                        // It was posted, so the service may have taken the
                        // status away all the same.
                        self.posted_at(&place);
                        at
                    }
                    Ok(None) | Err(GateError::ServiceRefused(_)) => String::new(),
                    Err(error) => return Err(error),
                },
            );
            self.keep_said(id, Some(&one))?;
        }
        // A rule written since holds for every change too.
        let standing = one.at.as_deref().is_some_and(|at| !at.is_empty()) && !one.left;
        if !direct && standing {
            match self.may_post(&place).await {
                Ok(()) => {}
                Err(GateError::Forbidden) => one.left = true,
                Err(error) => return Err(error),
            }
        }
        let at = one.at.clone().unwrap_or_default();
        if !at.is_empty() && !one.left && one.shows != Shown::from(&wanted) {
            match person
                .restate_in(&one.channel, &at, &wanted, &one.mark)
                .await
            {
                Ok(()) => one.shows = (&wanted).into(),
                Err(GateError::ServiceRefused(_)) => one.left = true,
                Err(error) => return Err(error),
            }
        }
        match is_over(&request) {
            true => self.keep_said(id, None),
            false => self.keep_said(id, Some(&one)),
        }
    }

    /// Keeps the message as it stands, or lets go of one that will not change
    /// any more.
    fn keep_said(&self, id: i64, one: Option<&Said>) -> Result<()> {
        self.0.store.write(|session| {
            let mut said = all_said(session)?;
            let before = said.get(&id).map(|one| json!(one));
            match one {
                Some(one) if before.as_ref() == Some(&json!(one)) => return Ok(()),
                Some(one) => said.insert(id, one.clone()),
                None if before.is_none() => return Ok(()),
                None => said.remove(&id),
            };
            save(session, &said)
        })
    }
}

fn save(session: &Session, said: &BTreeMap<i64, Said>) -> Result<()> {
    session.settle(SAID, &json!(said).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::Class;
    use akasha_gate_connector::service::{Reference, Target};
    use jiff::Timestamp;

    fn request(state: State) -> Request {
        let now = Timestamp::UNIX_EPOCH;
        Request {
            id: 12,
            subject: "conversation:studio/D1/1797671857.000100".into(),
            entrance: "run".into(),
            account: "studio".into(),
            connection: "c".into(),
            action: "message.post".into(),
            acts_as: None,
            summary: "Post a message".into(),
            target: Target {
                id: "C1".into(),
                name: "#proofs".into(),
                ..Target::default()
            },
            thread: None,
            reach: None,
            class: Class::Reaching,
            notifies: Vec::new(),
            reason: Some("You asked me to".into()),
            editable: true,
            judged: None,
            state,
            why: None,
            decided: None,
            decided_at: None,
            outcome: Some(Reference {
                id: "C1/1797671900.000100".into(),
                link: Some("https://studio.example/C1/1797671900.000100".into()),
            }),
            mark: "m".into(),
            digest: "d".into(),
            created: now,
            updated: now,
            expires: now,
            sent_at: None,
            round: 1,
            unattended: true,
            looked: false,
            lifted: false,
            earlier: None,
            goes_on: false,
        }
    }

    const DESK: Option<&str> = Some("https://desk.example/waiting");

    #[test]
    fn each_way_a_request_stands_has_a_word_of_its_own() {
        let mut looked = request(State::Unknown);
        looked.looked = true;
        let cases = [
            (request(State::Waiting), "Waiting for you", "確認待ち"),
            (request(State::Approved), "Waiting for you", "確認待ち"),
            (request(State::Sending), "Waiting for you", "確認待ち"),
            (request(State::Unknown), "Waiting for you", "確認待ち"),
            (request(State::Done), "Sent", "送信済み"),
            (request(State::Refused), "Not sent", "送信せず"),
            (request(State::Expired), "Expired", "期限切れ"),
            (request(State::Withdrawn), "No longer needed", "不要"),
            (request(State::Failed), "Failed", "送信失敗"),
            (looked, "Unconfirmed", "未確認"),
        ];
        for (request, english, japanese) in cases {
            for direct in [true, false] {
                let shown = |ja| note(&request, false, direct, ja, DESK).heading;
                assert_eq!(shown(false), Some(english), "{:?}", request.state);
                assert_eq!(shown(true), Some(japanese), "{:?}", request.state);
            }
        }
    }

    #[test]
    fn a_text_the_person_wrote_is_named_once_it_was_sent() {
        let done = request(State::Done);
        assert!(
            note(&done, true, true, false, DESK)
                .text
                .ends_with("with your text.")
        );
        assert!(
            !note(&done, false, true, false, DESK)
                .text
                .contains("your text")
        );
        assert!(
            note(&done, true, false, true, DESK)
                .text
                .contains("あなたの文面")
        );
    }

    #[test]
    fn the_direct_conversation_hears_what_and_where_and_a_channel_neither() {
        let waiting = request(State::Waiting);
        let direct = note(&waiting, false, true, false, DESK);
        assert_eq!(
            direct.text,
            "A message to #proofs waits for your decision on the Desk."
        );
        assert_eq!(direct.link.as_deref(), DESK);
        let elsewhere = note(&waiting, false, false, false, DESK);
        assert_eq!(elsewhere.text, "This answer waits for confirmation.");
        assert_eq!(elsewhere.link, None);

        let done = request(State::Done);
        let sent = note(&done, false, true, true, DESK);
        assert_eq!(sent.text, "#proofs へのメッセージを送信しました。");
        assert_eq!(
            sent.link.as_deref(),
            Some("https://studio.example/C1/1797671900.000100")
        );
        assert_eq!(note(&done, false, false, true, DESK).link, None);
        // No reason, no text and no number of the request in any of them.
        for japanese in [true, false] {
            for direct in [true, false] {
                let shown = note(&waiting, false, direct, japanese, DESK).text;
                for never in ["You asked", "12", "Gate", "Post a message"] {
                    assert!(!shown.contains(never), "{shown}");
                }
            }
        }
    }

    #[test]
    fn a_link_that_could_pass_for_something_else_is_left_out() {
        let mut done = request(State::Done);
        done.outcome = Some(Reference {
            id: "C1/1".into(),
            link: Some("javascript:alert(1)".into()),
        });
        assert_eq!(note(&done, false, true, false, DESK).link, None);
    }
}
