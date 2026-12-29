//! What the assistant does at the moment, shown at the thread it does it for.
//! It is kept in memory alone: the service takes it away by itself when Gate
//! is gone.

use super::limits::Matched;
use super::{Gate, place_of};
use crate::operation::Asked;
use crate::rules::Verdict;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Place, Target};
use jiff::{SignedDuration, Timestamp};
use std::collections::BTreeMap;
use std::sync::{MutexGuard, PoisonError};
use std::time::Duration;

/// What is shown without a line of the assistant's own: the name, then the
/// words in English and in Japanese.
const PHRASES: &[(&str, &str, &str)] = &[
    ("thinking", "is thinking…", "考えています…"),
    (
        "memory",
        "is looking into its memory…",
        "記憶を調べています…",
    ),
    (
        "archive",
        "is searching the archive…",
        "アーカイブを探しています…",
    ),
    ("tasks", "is looking at the tasks…", "タスクを見ています…"),
    (
        "web",
        "is reading a web page…",
        "ウェブページを読んでいます…",
    ),
    (
        "decision",
        "is waiting for Gate to decide…",
        "Gate の判断を待っています…",
    ),
    ("answer", "is writing the answer…", "返事を書いています…"),
];

/// Slack takes it away after two minutes, and it is shown anew before that.
const AGAIN: SignedDuration = SignedDuration::from_secs(90);
const LAPSES: SignedDuration = SignedDuration::from_secs(120);
/// How long something is shown that Akasha says nothing more about, such as
/// after it stopped.
const LONGEST: SignedDuration = SignedDuration::from_hours(1);
const PATIENCE: Duration = Duration::from_secs(5);
/// How many characters of the assistant's own words are shown. Slack takes no
/// more for a loading message.
const MOST: usize = 50;

#[derive(Debug)]
pub(super) struct Showing {
    wanted: Option<String>,
    asked: Timestamp,
    /// What may stand there, and since when. Empty when that is not known.
    shown: Option<(String, Timestamp)>,
    refused: bool,
}

/// What is to be done about one conversation.
enum Step {
    Show(String),
    TakeAway,
}

impl Gate {
    fn showing(&self) -> MutexGuard<'_, BTreeMap<String, Showing>> {
        self.0
            .showing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows what is wanted and keeps it there. Apart from what Gate says, so
    /// that neither waits for the other.
    pub(super) async fn show_forever(self) {
        loop {
            let conversations: Vec<String> = self.showing().keys().cloned().collect();
            for conversation in conversations {
                self.show(&conversation).await;
            }
            let _ = tokio::time::timeout(self.0.pace, self.0.shows.notified()).await;
        }
    }

    async fn show(&self, conversation: &str) {
        let service = Place::parse(conversation)
            .and_then(|place| Some((self.live(&place.account).ok()?.service, place)));
        let Some((service, place)) = service else {
            self.showing().remove(conversation);
            return;
        };
        let Some(step) = self.next_step(conversation) else {
            return;
        };
        if matches!(step, Step::Show(_))
            && !self.is_with_person(&place)
            && self.may_post(&place).await.is_err()
        {
            self.end_showing(&format!("conversation:{conversation}"));
            return;
        }
        let text = match &step {
            Step::Show(text) => Some(text.as_str()),
            Step::TakeAway => None,
        };
        let status = service.status(&place, text);
        let done = tokio::time::timeout(PATIENCE, status).await;
        let refused = matches!(done, Ok(Err(GateError::ServiceRefused(_))));
        let mut showing = self.showing();
        let Some(one) = showing.get_mut(conversation) else {
            return;
        };
        match step {
            Step::Show(_) if refused => one.refused = true,
            Step::Show(_) if matches!(done, Ok(Ok(()))) => {}
            // It may have got there all the same, so it has to be taken away.
            Step::Show(_) => {
                if let Some((text, _)) = &mut one.shown {
                    text.clear();
                }
            }
            // What could not be taken away is tried again at the next turn.
            Step::TakeAway if refused || matches!(done, Ok(Ok(()))) => {
                one.shown = None;
                if one.wanted.is_none() {
                    showing.remove(conversation);
                }
            }
            Step::TakeAway => {}
        }
    }

    fn next_step(&self, conversation: &str) -> Option<Step> {
        let now = self.now();
        let runs = self.has_run(conversation);
        let mut showing = self.showing();
        let one = showing.get_mut(conversation)?;
        let since = |at: Timestamp| now.duration_since(at);
        let lost = one.shown.as_ref().is_some_and(|(text, _)| text.is_empty());
        if since(one.asked) >= LONGEST || (lost && !runs && since(one.asked) >= AGAIN) {
            one.wanted = None;
        }
        let text = match (&one.wanted, &one.shown) {
            (Some(_), _) if one.refused => return None,
            (Some(text), Some((shown, at))) if text == shown => {
                if since(*at) < AGAIN {
                    return None;
                }
                if !runs {
                    // Nobody works on it, such as beyond the limit of the day.
                    // It is kept while it may stand there, to be taken away.
                    if since(*at) >= LAPSES {
                        showing.remove(conversation);
                    }
                    return None;
                }
                text.clone()
            }
            (Some(text), _) => text.clone(),
            (None, Some((_, at))) if since(*at) < LAPSES => return Some(Step::TakeAway),
            (None, _) => {
                showing.remove(conversation);
                return None;
            }
        };
        // Noted first: what may stand there has to be taken away later.
        one.shown = Some((text.clone(), now));
        Some(Step::Show(text))
    }

    fn has_run(&self, conversation: &str) -> bool {
        let runs = self.0.store.read(|session| session.open_runs());
        runs.is_ok_and(|runs| {
            runs.iter()
                .any(|run| run.subject.strip_prefix("conversation:") == Some(conversation))
        })
    }

    /// Nothing is shown for the subject any more, if it is a conversation.
    pub(super) fn end_showing(&self, subject: &str) {
        let Some(place) = place_of(subject) else {
            return;
        };
        let mut showing = self.showing();
        let Some(one) = showing.get_mut(&place.to_string()) else {
            return;
        };
        one.wanted = None;
        if let Some((text, _)) = &mut one.shown {
            // An answer takes it away, unless the two crossed.
            text.clear();
        }
        if one.refused {
            showing.remove(&place.to_string());
        }
        self.0.shows.notify_one();
    }

    /// Akasha says what the assistant does for a conversation. Everybody who
    /// reads it sees the line. Whether they may know what it says cannot be
    /// judged here: the assistant is told to write nothing else.
    pub(super) async fn show_doing(&self, asked: &Asked) -> Result<bool> {
        let place = self.place(asked.need("conversation")?)?;
        let japanese = asked
            .text("language")
            .is_some_and(|tag| tag.split('-').next().is_some_and(|one| one == "ja"));
        let name = asked.text("doing").unwrap_or("thinking");
        let (_, english, own) = PHRASES
            .iter()
            .find(|(one, ..)| *one == name)
            .ok_or_else(|| {
                let names: Vec<&str> = PHRASES.iter().map(|(name, ..)| *name).collect();
                GateError::malformed(format!("doing must be one of: {}", names.join(", ")))
            })?;
        let phrase = if japanese { own } else { english };
        let text = asked.text("words").and_then(line);
        let text = text.unwrap_or_else(|| (*phrase).into());
        if !self.is_with_person(&place) {
            self.may_post(&place).await?;
        }
        let language = asked.text("language");
        self.0
            .store
            .write(|session| super::telling::keep(session, "language", language))?;
        let now = self.now();
        let mut showing = self.showing();
        let one = showing.entry(place.to_string()).or_insert(Showing {
            wanted: None,
            asked: now,
            shown: None,
            refused: false,
        });
        one.asked = now;
        let news = one.wanted.as_ref() != Some(&text);
        one.wanted = Some(text);
        self.0.shows.notify_one();
        Ok(news)
    }

    /// A service can take the status away when the app posts in the thread,
    /// so it is shown anew.
    pub(super) fn posted_at(&self, place: &Place) {
        if let Some(one) = self.showing().get_mut(&place.to_string())
            && let Some((text, _)) = &mut one.shown
        {
            text.clear();
            self.0.shows.notify_one();
        }
    }

    /// What may not be written to shows nothing either.
    pub(super) async fn may_post(&self, place: &Place) -> Result<()> {
        let live = self.live(&place.account)?;
        let rules = self.rules().await?;
        let matched = Matched {
            connection: &live.connection,
            account: &place.account,
            action: "message.post",
            target: &Target {
                id: place.channel.clone(),
                ..Target::default()
            },
        };
        let rule = self
            .0
            .store
            .read(|session| self.judge(session, &rules, &matched, self.now()))?;
        match rule.is_some_and(|rule| rule.decision == Verdict::Never) {
            true => Err(GateError::Forbidden),
            false => Ok(()),
        }
    }
}

/// The first line of a text as plain text, cut short. None when nothing is
/// left, or when it could notify somebody or lead somewhere.
fn line(text: &str) -> Option<String> {
    let first = text.trim().split(char::is_control).next()?;
    let plain = first.replace(['*', '`'], "");
    let plain = plain.trim();
    let leads = ["<", ">", "@", "://", "www."]
        .iter()
        .any(|sign| plain.contains(sign));
    if plain.is_empty() || leads {
        return None;
    }
    Some(match plain.chars().count() > MOST {
        true => {
            let begun: String = plain.chars().take(MOST - 1).collect();
            format!("{}…", begun.trim_end())
        }
        false => plain.into(),
    })
}
