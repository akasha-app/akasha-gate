//! News of a service that says nothing by itself: one of its tools that reads is
//! called again and again, and what differs from the last time is handed over.

use super::Account;
use super::description::Watch;
use super::yaml;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::polling::{Look, Source, Window};
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{Change, Memory, Target, Task, Tool};
use akasha_gate_connector::wording::fingerprint;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// What is remembered is kept under this name.
const REMEMBERED: &str = "watch";

/// How many items that are not listed any more Gate still knows. One can come
/// back into the list without being new.
const MOST: usize = 1000;

/// How much older than the last look an item that comes into the list can be and
/// still be new. Mail can take hours, and what only moved into the list, such as
/// the appointments of another day, is mostly older.
const LATE: SignedDuration = SignedDuration::from_hours(24);

/// How the items were at the last look, without any of their text.
#[derive(Serialize, Deserialize)]
pub struct Seen {
    /// A fingerprint of the watch. Another one begins anew.
    of: String,
    /// When it was looked at first. It tells this watch from one that was the same
    /// and ended before.
    since: Timestamp,
    /// Counts the looks that found something, to tell apart what comes back to
    /// how it was.
    turn: u64,
    /// A fingerprint of the id of each item, which can be its title, and one of how
    /// it was. Those seen last come first.
    items: Vec<(String, String)>,
}

/// What this watch saw last. What another one saw is forgotten, so that this one
/// begins anew, and so does the other if it ever comes back.
pub fn seen_by(memory: &dyn Memory, watch: Option<&Watch>) -> Result<Option<Seen>> {
    let Some(kept) = memory.recall(REMEMBERED)? else {
        return Ok(None);
    };
    let seen: Option<Seen> = serde_json::from_str(&kept).ok();
    let seen = seen.filter(|seen| watch.is_some_and(|watch| seen.of == name_of(watch)));
    if seen.is_none() {
        memory.forget(REMEMBERED, &kept)?;
    }
    Ok(seen)
}

fn name_of(watch: &Watch) -> String {
    fingerprint(&[&json!(watch)])
}

/// One account, watched in one way.
pub struct Watching {
    account: Arc<Account>,
    watch: Watch,
    pace: Duration,
    /// What is to be remembered once all that was found is kept.
    found: Mutex<Option<Seen>>,
}

impl Watching {
    pub fn new(account: Arc<Account>, watch: Watch, pace: Duration) -> Self {
        Self {
            account,
            watch,
            pace,
            found: Mutex::default(),
        }
    }

    async fn ask(&self) -> Result<Value> {
        // Nobody is asked before these calls.
        let only_reads = |tool: &Tool| match tool.claimed.reads_only {
            Some(false) => Err(Trouble::Refused("watch_would_change")),
            _ => Ok(()),
        };
        let Watch {
            tool, arguments, ..
        } = &self.watch;
        let answer = self.account.call(tool, arguments, &only_reads).await?;
        match (answer.is_error, answer.structured, answer.content) {
            (true, ..) => Err(GateError::refused("watch_failed")),
            (false, Some(structured), _) => Ok(structured),
            (false, None, Value::String(text)) => read(&self.watch, &text),
            (false, None, content) => Ok(content),
        }
    }
}

/// An answer in YAML. More than in JSON is asked of it, since a sentence can read
/// like it, and what somebody wrote like a part of it.
fn read(watch: &Watch, text: &str) -> Result<Value> {
    let answer = yaml::read(text).filter(|answer| watch.has_list(answer));
    let answer = answer.ok_or_else(|| GateError::refused("watch_unreadable"))?;
    let mut items = watch.listed(&answer).into_iter().flatten();
    match items.all(|item| watch.is_whole(item)) {
        true => Ok(answer),
        false => Err(GateError::refused("watch_incomplete")),
    }
}

/// What is new since the look before, and what this one saw.
fn compare(
    watch: &Watch,
    before: Option<Seen>,
    answer: &Value,
    window: Option<&Window>,
    now: Timestamp,
) -> Result<(Look, Seen)> {
    // What was there when it was first looked at is no news.
    let is_first = before.is_none();
    let before = before.unwrap_or_else(|| Seen {
        of: name_of(watch),
        since: now,
        turn: 0,
        items: Vec::new(),
    });
    // Gate can have been stopped before it noted the time of the first look.
    let since = window.map_or(before.since, Window::since);
    let known: BTreeMap<&str, &str> = before
        .items
        .iter()
        .map(|(id, state)| (id.as_str(), state.as_str()))
        .collect();

    let turn = before.turn + 1;
    let mut look = Look::at(now);
    let mut items: Vec<(String, String)> = Vec::new();
    let mut ids = BTreeSet::new();
    let listed = watch.listed(answer);
    for item in listed.ok_or_else(|| GateError::refused("watch_failed"))? {
        let Some(id) = watch.id_of(item) else {
            continue;
        };
        let name = fingerprint(&[&json!(id)]);
        if !ids.insert(name.clone()) {
            continue;
        }
        let (state, at) = watch.state_of(item);
        let was = known.get(name.as_str());
        let is_news = match was {
            Some(was) => *was != state,
            None => at.is_none_or(|at| at >= since - LATE),
        };
        if is_news && !is_first {
            let what = if was.is_some() { "changed" } else { "created" };
            // With the state, since it can change once more before the turn is
            // remembered.
            let key = fingerprint(&[&json!([before.since, id, turn, state])]);
            let (text, cut) = watch.text_of(item);
            look.changes.push(Change {
                id: format!("watch:{key}"),
                at: at.unwrap_or(now),
                what: what.into(),
                // Nothing is known of where it is.
                target: Target {
                    unsure: true,
                    ..Target::default()
                },
                user: None,
                user_name: watch.by.as_ref().and_then(|by| by.text_in(item)),
                by: None,
                text,
                cut,
                link: watch.link_of(item),
                for_person: false,
                reason: None,
                own: None,
                unfamiliar: true,
                item: watch.shown(item, &id),
            });
        }
        items.push((name, state));
    }
    let gone = before.items.iter().filter(|(id, _)| !ids.contains(id));
    let gone: Vec<_> = gone.take(MOST).cloned().collect();
    items.extend(gone);
    let seen = Seen {
        of: before.of,
        since: before.since,
        turn: if look.changes.is_empty() {
            before.turn
        } else {
            turn
        },
        items,
    };
    Ok((look, seen))
}

impl Source for Watching {
    fn account(&self) -> &str {
        &self.account.name
    }

    fn pace(&self) -> Duration {
        self.pace
    }

    fn look<'a>(&'a self, window: Option<&'a Window>) -> Task<'a, Result<Look>> {
        Box::pin(async move {
            let now = Timestamp::now();
            let answer = self.ask().await?;
            let before = seen_by(self.account.memory.as_ref(), Some(&self.watch))?;
            let (look, seen) = compare(&self.watch, before, &answer, window, now)?;
            *self.found.lock().unwrap_or_else(PoisonError::into_inner) = Some(seen);
            Ok(look)
        })
    }

    fn is_kept(&self) {
        let found = self
            .found
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(found) = found {
            // Also where nothing is new, since what nobody noted for long is
            // forgotten. Without it the next look finds the same again, under the
            // same ids.
            let found = json!(found).to_string();
            let _ = self.account.memory.remember(REMEMBERED, &found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(before: Option<&Seen>, state: &str) -> (Vec<String>, Seen) {
        let watch = json!({
            "tool": "list_pins", "minutes": 5, "items": "", "kind": "pin", "id": "/id",
        });
        let watch = serde_json::from_value(watch).unwrap();
        // As it comes back from where it is remembered.
        let before = before.map(|seen| serde_json::from_value(json!(seen)).unwrap());
        let answer = json!([{ "id": 1, "state": state }]);
        let (look, seen) = compare(&watch, before, &answer, None, Timestamp::now()).unwrap();
        (look.changes.into_iter().map(|one| one.id).collect(), seen)
    }

    /// Answers in the shape the services document, or as Google's servers say it
    /// of their tools to anybody.
    #[test]
    fn what_the_descriptions_that_come_with_gate_watch_is_read_from_what_is_documented() {
        let mail = json!({ "threads": [{
            "id": "t1", "messageCount": 2, "viewUrl": "https://mail.example/t1",
            "messages": [{ "id": "m2", "date": "2027-01-08T03:00:00Z", "sender": "mika@pottery.example",
                           "subject": "The kiln", "snippet": "It is dry.", "labelIds": ["INBOX"] }],
        }] });
        let calendar = json!({ "events": [{
            "id": "e1", "summary": "Firing", "status": "confirmed", "description": "Bring clay.",
            "updated": "2027-01-08T03:00:00Z", "htmlLink": "https://calendar.example/e1",
        }] });
        let now: Timestamp = "2027-01-08T03:01:00Z".parse().unwrap();
        for (kind, answer, seen) in [
            (
                "gmail",
                mail,
                json!([
                    "mail",
                    "t1",
                    "The kiln",
                    null,
                    "It is dry.",
                    true,
                    "mika@pottery.example",
                    "https://mail.example/t1"
                ]),
            ),
            (
                "google_calendar",
                calendar,
                json!([
                    "appointment",
                    "e1",
                    "Firing",
                    "confirmed",
                    "Bring clay.",
                    false,
                    null,
                    "https://calendar.example/e1"
                ]),
            ),
        ] {
            let all = crate::all();
            let description = all.iter().find(|one| one.kind == kind).unwrap();
            let description = description.description.as_ref().unwrap();
            let watch = description.watch.as_ref().unwrap();
            let look = |before, answer| compare(watch, before, answer, None, now).unwrap();
            // An empty list is left out.
            let nothing = json!({});
            let (_, empty) = look(None, &nothing);
            let change = look(Some(empty), &answer).0.changes.remove(0);
            let item = &change.item;
            let found = json!([
                item.kind,
                item.id,
                item.title,
                item.state,
                change.text,
                change.cut,
                change.user_name,
                change.link
            ]);
            assert_eq!(found, seen);
            assert_eq!(change.at.to_string(), "2027-01-08T03:00:00Z");
        }
    }

    /// In the shape the inbox of Linear had on 2027-01-01.
    #[test]
    fn a_notification_of_linear_is_news_once_whatever_else_comes_with_it() {
        let all = crate::all();
        let linear = all.iter().find(|one| one.kind == "linear").unwrap();
        let watch = linear.description.as_ref().unwrap().watch.as_ref().unwrap();
        let now: Timestamp = "2027-01-08T03:01:00Z".parse().unwrap();
        let look = |before, text: &str| {
            let answer = read(watch, text).unwrap();
            let (look, seen) = compare(watch, before, &answer, None, now).unwrap();
            (look.changes, seen)
        };
        let page = "page:\n offset: 0\n count: 0\n hasMore: false\n";
        let (_, empty) = look(None, &format!("{page}notifications: []\n"));
        let one = "notifications:\n -\n  id: 6f1c\n  createdAt: 2027-01-08T03:00:00.000Z\n  \
                   type: issueMention\n  inboxUrl: https://linear.example/inbox/6f1c\n";
        let (changes, seen) = look(Some(empty), &format!("{page}{one}"));
        let [change] = changes.as_slice() else {
            panic!("{} changes", changes.len());
        };
        let item = &change.item;
        assert_eq!(
            json!([item.kind, item.id, item.title, change.link, change.text]),
            json!([
                "notification",
                "6f1c",
                "issueMention",
                "https://linear.example/inbox/6f1c",
                ""
            ])
        );
        assert_eq!(change.at.to_string(), "2027-01-08T03:00:00Z");
        // Nobody asked for the rest, and what somebody wrote looks like one more.
        let more =
            "  isUnread: false\n  subject:\n   body: |\n    It is dry.\n    -\n     id: 7a2d\n";
        let again = look(Some(seen), &format!("{page}{one}{more}")).0;
        assert!(again.is_empty());
    }

    #[test]
    fn a_list_in_yaml_says_why_it_cannot_be_used_and_nothing_of_what_it_holds() {
        let watch = json!({
            "tool": "list_pins", "minutes": 5, "items": "/pins", "kind": "pin", "id": "/id",
            "changed": "/at", "title": "/title",
        });
        let watch = serde_json::from_value(watch).unwrap();
        let whole = "  id: 1\n  at: 2027-01-08T03:00:00Z\n  title: The kiln\n";
        let (incomplete, unreadable) = ("watch_incomplete", "watch_unreadable");
        for (text, why) in [
            (format!("pins:\n -\n{whole}"), None),
            ("pins: []".into(), None),
            (format!("pins:\n -\n{whole} -\n  id: 2"), Some(incomplete)),
            (
                whole.replace("  id: 1", "pins:\n -\n  id:"),
                Some(incomplete),
            ),
            (
                whole
                    .replace("  id: 1", "pins:\n -\n  id: 1")
                    .replace("2027-", ""),
                Some(incomplete),
            ),
            ("pins: none".into(), Some(unreadable)),
            ("Sorry: there is no kiln today.".into(), Some(unreadable)),
            ("pins:\n -\n  title: The kiln: dry".into(), Some(unreadable)),
        ] {
            let why = why.map(|why| GateError::refused(why).to_string());
            let read = read(&watch, &text).err().map(|error| error.to_string());
            assert_eq!(read, why, "{text}");
        }
    }

    #[test]
    fn what_left_a_long_list_is_not_new_when_it_comes_back() {
        let watch = json!({
            "tool": "list_pins", "minutes": 5, "items": "", "kind": "pin", "id": "/id",
        });
        let watch = serde_json::from_value(watch).unwrap();
        let list = |from: usize| {
            let ids = from..from + MOST;
            json!(ids.map(|id| json!({ "id": id })).collect::<Vec<_>>())
        };
        let look = |before, from| {
            let now = Timestamp::now();
            let (look, seen) = compare(&watch, before, &list(from), None, now).unwrap();
            (look.changes.len(), seen)
        };
        let (_, first) = look(None, 1);
        let (new, moved) = look(Some(first), 2);
        assert_eq!(new, 1);
        assert_eq!(look(Some(moved), 1).0, 0);
    }

    #[test]
    fn a_stop_before_everything_is_noted_loses_no_change() {
        let (found, first) = look(None, "open");
        assert!(found.is_empty());
        // The look itself was remembered, and not when it was.
        let (done, _) = look(Some(&first), "done");
        assert_eq!(done.len(), 1);
        // What was found was kept, and not that it was. The same is known again by
        // its id, and what came since is another.
        assert_eq!(look(Some(&first), "done").0, done);
        let (gone, _) = look(Some(&first), "gone");
        assert_eq!(gone.len(), 1);
        assert_ne!(gone, done);
    }
}
