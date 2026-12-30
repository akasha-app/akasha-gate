//! What is new on the boards the person owns. GitHub tells of it in no
//! notification, and calls nobody for the boards of a person, so that what a
//! board holds is compared with what it held before.

use super::{Board, CHANGES, LOOKS, OF_BOARD, OWN, PLACES, value_of, whole};
use crate::{Hub, string, time};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{Assignee, Change, Item, Memory, Reference};
use akasha_gate_connector::wording::fingerprint;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// How many boards are followed, those changed last.
const BOARDS: usize = 20;
/// How many pages of boards, closed ones among them, are read to find those.
const LISTS: usize = 5;
/// After how many pages of items a look begins no other board. The looks of an
/// hour then stay within half of what GitHub lets one person ask.
const PAGES: usize = 10;
/// How many items can be asked for by their ids at once.
const BY_ID: usize = 100;
/// How much later than it was made an item can show up.
const LATE: SignedDuration = SignedDuration::from_mins(5);
/// How old what is known of a board may get before it is kept anew. What nobody
/// touched for long is forgotten.
const KEPT: SignedDuration = SignedDuration::from_hours(30 * 24);

/// What an item holds, as fingerprints by the id of the field. A draft has some
/// of its own, by their names.
type Holds = BTreeMap<String, String>;

pub struct Followed {
    /// Held while Gate changes a board and while one is read, so that nothing is
    /// read of a change that is not noted yet.
    pub changing: tokio::sync::Mutex<()>,
    memory: Arc<dyn Memory>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// What the last look came to, which counts once its changes are kept.
    found: Vec<Found>,
    /// The items as they were shown last, by their boards. It is never written
    /// down, since it holds texts.
    shown: BTreeMap<String, BTreeMap<String, Item>>,
    /// The boards that were read, the last one at the end.
    read: Vec<String>,
    is_failing: bool,
}

struct Found {
    board: String,
    /// Unset where it is what is known already.
    record: Option<Record>,
    /// The calls whose doing the look has seen.
    seen: BTreeSet<String>,
    shown: BTreeMap<String, Item>,
}

/// What a board held.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    /// Tells one state of a board from every other.
    first: Timestamp,
    number: u64,
    at: Timestamp,
    /// Whether these are all items there were.
    is_whole: bool,
    items: BTreeMap<String, Kept>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Kept {
    node: String,
    holds: Holds,
}

/// What Gate did to an item itself.
#[derive(Clone, Serialize, Deserialize)]
struct Own {
    item: String,
    mark: String,
    did: Did,
    /// Whether GitHub said so. Otherwise Gate was only about to.
    is_done: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Did {
    /// As it comes there, it holds nothing of the board.
    Added,
    Removed,
    Set {
        field: String,
        from: Option<String>,
        to: Option<String>,
    },
}

/// What is different in an item.
#[derive(Default)]
struct Difference {
    fields: Vec<String>,
    /// The call it was all done for.
    mark: Option<String>,
}

impl Difference {
    /// Follows what Gate did from how the item was to how it is. What that does
    /// not lead to, others had a hand in.
    fn between(before: &Holds, now: &Holds, own: &[&Own], board: &Board) -> Self {
        let sets = own.iter().filter_map(|one| match &one.did {
            Did::Set { field, from, to } => Some((*one, field, from.as_ref(), to.as_ref())),
            _ => None,
        });
        let sets: Vec<_> = sets.collect();
        // Others put back what Gate did last, so that nothing seems to be different.
        let is_undone = |key: &String| {
            let last = sets
                .iter()
                .rfind(|(one, field, ..)| one.is_done && *field == key);
            last.is_some_and(|(_, _, from, to)| from != to && *to != now.get(key))
        };
        let mut fields: Vec<&String> = before.keys().chain(now.keys()).collect();
        fields.extend(sets.iter().map(|(_, field, ..)| *field));
        fields.sort();
        fields.dedup();
        // With a field that is taken away, every item loses what it held there.
        fields
            .retain(|key| board.has(key) && (before.get(*key) != now.get(*key) || is_undone(key)));
        let is_own = fields.iter().all(|key| {
            let mut there = before.get(*key);
            for (_, _, from, to) in sets.iter().filter(|(_, field, ..)| field == key) {
                // Otherwise somebody set it in between.
                if *from != there {
                    return false;
                }
                there = *to;
            }
            there == now.get(*key)
        });
        let of_these = sets.iter().filter(|(_, field, ..)| fields.contains(field));
        let calls: Vec<&Own> = of_these.map(|(one, ..)| *one).collect();
        // What an earlier call may not have done can be the work of others.
        let last = calls
            .last()
            .filter(|last| is_own && calls.iter().all(|one| one.is_done || one.mark == last.mark));
        Self {
            mark: last.map(|last| last.mark.clone()),
            fields: fields.into_iter().cloned().collect(),
        }
    }
}

/// What changes a look has found on one board.
struct News<'a> {
    board: &'a Board,
    /// Tells what is found from what was found before.
    name: String,
    changes: Vec<Change>,
}

impl News<'_> {
    fn tell(&mut self, what: &str, item: &Item, at: Timestamp) -> &mut Change {
        self.changes.push(Change {
            id: format!("{}:{what}@{}", item.id, self.name),
            at,
            what: what.into(),
            item: item.clone(),
            target: self.board.target.clone(),
            user: None,
            user_name: None,
            by: None,
            text: String::new(),
            link: item.link.clone(),
            for_person: false,
            reason: None,
            own: None,
            changed: Vec::new(),
            fields: Vec::new(),
        });
        let last = self.changes.len() - 1;
        &mut self.changes[last]
    }

    fn tell_changed(&mut self, item: &Item, holds: &Holds, found: Difference, at: Timestamp) {
        let (changed, fields) = self.board.words_for(&found.fields);
        let own = found.mark.map(|mark| self.board.done_for(&mark));
        let change = self.tell("changed", item, at);
        change.id = format!("{}:{}", change.id, short(&json!(holds)));
        change.own = own;
        change.changed = changed;
        change.fields = fields;
    }
}

impl Board {
    fn has(&self, key: &str) -> bool {
        let is_a_field = key.bytes().all(|byte| byte.is_ascii_digit());
        !is_a_field || self.fields.iter().any(|one| one.id.to_string() == key)
    }

    /// Names what Gate did here for a call.
    fn done_for(&self, mark: &str) -> String {
        format!("{}@{mark}", self.target.id)
    }

    /// The field that tells where an item stands.
    fn status(&self) -> Option<u64> {
        self.one_field(|name, kind| kind == "SINGLE_SELECT" && name == "status")
    }

    /// The field that tells when an item is due, where only one can be meant.
    fn due(&self) -> Option<u64> {
        self.one_field(|_, kind| kind == "DATE")
            .or_else(|| self.one_field(|name, kind| kind == "DATE" && name.contains("due")))
    }

    fn one_field(&self, is_it: impl Fn(&str, &str) -> bool) -> Option<u64> {
        let of_board = self.fields.iter().filter(|one| one.is_the_boards());
        let mut found = of_board.filter(|one| is_it(&one.name.to_lowercase(), &one.kind));
        let first = found.next()?;
        found.next().is_none().then_some(first.id)
    }

    /// What these fields are to anybody, and what the board calls them.
    fn words_for(&self, keys: &[String]) -> (Vec<String>, Vec<String>) {
        let (status, due) = (self.status(), self.due());
        let word = |key: &String| match key.parse::<u64>().ok() {
            None if key == "title" => "title",
            None if key == "assignees" => "assignees",
            None => "other",
            id if id == status => "state",
            id if id == due => "due",
            _ => "other",
        };
        let mut words: Vec<String> = keys.iter().map(|key| word(key).into()).collect();
        words.sort();
        words.dedup();
        let name = |key: &String| {
            let mut fields = self.fields.iter();
            let found = fields.find(|one| one.id.to_string() == *key);
            found.map_or_else(|| key.clone(), |one| one.name.clone())
        };
        (words, keys.iter().map(name).collect())
    }

    /// What an item holds that is the board's own. What an issue holds is told
    /// of where the issue is.
    fn holds(&self, item: &Value) -> Holds {
        let own = self.fields.iter().filter(|one| one.is_the_boards());
        let own: BTreeSet<u64> = own.map(|one| one.id).collect();
        let values = item["fieldValues"]["nodes"].as_array();
        let mut holds: Holds = values
            .into_iter()
            .flatten()
            .filter_map(|one| {
                let id = whole(&one["field"]["databaseId"]).filter(|id| own.contains(id))?;
                Some((id.to_string(), short(&value_of(one))))
            })
            .collect();
        if item["type"] == "DRAFT_ISSUE" {
            for name in ["title", "body", "assignees"] {
                holds.insert(name.into(), short(&item["content"][name]));
            }
        }
        holds
    }

    /// What a field holds once it is set to that.
    fn wanted(&self, pinned: &Value) -> Option<String> {
        let value = Some(&pinned["value"]).filter(|value| !value.is_null())?;
        let mut fields = self.fields.iter();
        let field = fields.find(|one| Some(one.id) == whole(&pinned["id"]))?;
        let kind = match field.kind.as_str() {
            "SINGLE_SELECT" => "optionId",
            "ITERATION" => "iterationId",
            "DATE" => "date",
            "NUMBER" => "number",
            "MULTI_SELECT" => {
                let ids = value.as_array()?.iter();
                let options: Value = ids.map(|id| json!({ "id": id })).collect();
                return Some(short(&value_of(&json!({ "options": options }))));
            }
            _ => "text",
        };
        Some(short(&value_of(&json!({ kind: value }))))
    }

    fn value<'a>(&self, item: &'a Value, field: Option<u64>) -> &'a Value {
        let values = item["fieldValues"]["nodes"].as_array();
        let mut values = values.into_iter().flatten();
        let is_it = |one: &&Value| whole(&one["field"]["databaseId"]) == field;
        field
            .and_then(|_| values.find(is_it))
            .unwrap_or(&Value::Null)
    }
}

fn short(value: &Value) -> String {
    fingerprint(&[value])[..16].into()
}

fn id_of(item: &Value) -> Option<String> {
    Some(format!("project_item:{}", whole(&item["fullDatabaseId"])?))
}

/// Under what name it is kept what Gate did on a board.
fn own_of(board: &str) -> String {
    format!("own:{board}")
}

impl Followed {
    pub fn with(memory: Arc<dyn Memory>) -> Self {
        Self {
            changing: tokio::sync::Mutex::default(),
            memory,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_reading(&self, board: &str) {
        let read = &mut self.state().read;
        read.retain(|one| one != board);
        read.push(board.into());
    }

    fn own(&self, board: &str) -> Result<Vec<Own>> {
        let kept = self.memory.recall(&own_of(board))?;
        Ok(kept
            .and_then(|kept| serde_json::from_str(&kept).ok())
            .unwrap_or_default())
    }

    fn note(&self, board: &str, did: Vec<Own>) -> Result<()> {
        let _state = self.state();
        let mut own = self.own(board)?;
        own.extend(did);
        self.memory
            .remember(&own_of(board), &json!(own).to_string())
    }

    /// Notes that Gate put an item on a board. Where that cannot be kept, a look
    /// takes what others did to it since for a part of that.
    pub fn has_added(&self, board: &str, item: &str, mark: &str) {
        let own = Own {
            item: item.into(),
            mark: mark.into(),
            did: Did::Added,
            is_done: true,
        };
        let _ = self.note(board, vec![own]);
    }

    /// Notes that a call did what it was about to do.
    pub fn did_it(&self, board: &str, mark: &str) {
        let _state = self.state();
        let Ok(mut own) = self.own(board) else {
            return;
        };
        let mut is_new = false;
        for one in own.iter_mut().filter(|one| one.mark == mark) {
            is_new |= !std::mem::replace(&mut one.is_done, true);
        }
        if is_new {
            let own = json!(own).to_string();
            let _ = self.memory.remember(&own_of(board), &own);
        }
    }

    /// Takes back what a call was about to do and surely did not.
    pub fn did_nothing(&self, board: &str, mark: &str) {
        let _state = self.state();
        self.forget(board, |one| one.mark == mark);
    }

    fn forget(&self, board: &str, is_it: impl Fn(&Own) -> bool) {
        let Ok(mut own) = self.own(board) else {
            return;
        };
        let before = own.len();
        own.retain(|one| !is_it(one));
        if own.len() < before {
            let left = json!(own).to_string();
            let _ = self.memory.remember(&own_of(board), &left);
        }
    }

    fn record(&self, board: &str) -> Result<Option<Record>> {
        let kept = self.memory.recall(board)?;
        Ok(kept.and_then(|kept| serde_json::from_str(&kept).ok()))
    }

    /// The changes the last look found are kept.
    pub fn is_kept(&self) {
        let mut state = self.state();
        for found in std::mem::take(&mut state.found) {
            if let Some(record) = &found.record {
                let record = json!(record).to_string();
                // It is found again then, under the same names.
                if self.memory.remember(&found.board, &record).is_err() {
                    continue;
                }
            }
            self.forget(&found.board, |one| found.seen.contains(&one.mark));
            state.shown.insert(found.board, found.shown);
        }
    }
}

impl Hub {
    /// Looks at the boards after the notifications. Whatever comes of it, those
    /// are handed over.
    pub(crate) async fn look_at_boards(&self, now: Timestamp) -> Vec<Change> {
        let mut changes = Vec::new();
        self.followed.state().found.clear();
        if self.access.may(&[CHANGES, LOOKS]) == Some(false) {
            return changes;
        }
        let came = self.read_boards(now, &mut changes).await;
        let mut state = self.followed.state();
        if let Err(why) = &came
            && !state.is_failing
        {
            eprintln!(
                "akasha-gate: {}: the boards cannot be read: {why}; trying again",
                self.account
            );
        }
        state.is_failing = came.is_err();
        changes
    }

    async fn read_boards(&self, now: Timestamp, changes: &mut Vec<Change>) -> Result<()> {
        let mut boards = self.own_boards().await?;
        let read = self.followed.state().read.clone();
        // Those whose turn is longest ago first, or never was.
        boards.sort_by_key(|board| read.iter().position(|one| *one == board.target.id));
        let mut pages = 0;
        for board in boards {
            if pages >= PAGES {
                break;
            }
            // A call can take long. What it did is read the next time.
            let Ok(_nothing_changes) = self.followed.changing.try_lock() else {
                break;
            };
            self.followed.is_reading(&board.target.id);
            let (items, is_whole) = self.items_of(&board, &["NOT_ARCHIVED"]).await?;
            pages += items.len() / 100 + 1;
            changes.extend(self.compare(&board, items, is_whole, now).await?);
        }
        Ok(())
    }

    /// Finds what is different on a board, and what that comes to.
    async fn compare(
        &self,
        board: &Board,
        items: Vec<Value>,
        is_whole: bool,
        now: Timestamp,
    ) -> Result<Vec<Change>> {
        let id = &board.target.id;
        let known = self.followed.record(id)?;
        let own = self.followed.own(id)?;
        let mut there = BTreeMap::new();
        let mut shown = BTreeMap::new();
        for item in &items {
            let Some(id) = id_of(item) else {
                return Err(GateError::refused("incomplete_answer"));
            };
            let kept = Kept {
                node: string(&item["id"]),
                holds: board.holds(item),
            };
            shown.insert(id.clone(), self.shown(board, &id, item));
            there.insert(id, kept);
        }
        let mut news = News {
            board,
            name: String::new(),
            changes: Vec::new(),
        };
        if let Some(known) = &known {
            news.name = format!("{}.{}", known.first.as_second(), known.number);
            for item in &items {
                let id = id_of(item).unwrap_or_default();
                self.compare_item(&mut news, known, item, &shown[&id], &own, now);
            }
            if is_whole {
                let mut gone = known.items.clone();
                gone.retain(|id, _| !there.contains_key(id));
                let stays = self.tell_gone(&mut news, gone, &own, now).await?;
                there.extend(stays);
            }
        }
        let is_as_it_was = known.as_ref().is_some_and(|known| {
            known.items == there && known.is_whole == is_whole && known.at + KEPT > now
        });
        // What was put back can be put back again, which takes another name.
        let is_known = is_as_it_was && news.changes.is_empty();
        let record = (!is_known).then(|| Record {
            first: known.as_ref().map_or(now, |known| known.first),
            number: known.as_ref().map_or(0, |known| known.number + 1),
            at: now,
            is_whole,
            items: there,
        });
        self.followed.state().found.push(Found {
            board: id.clone(),
            record,
            seen: own.into_iter().map(|one| one.mark).collect(),
            shown,
        });
        Ok(news.changes)
    }

    fn compare_item(
        &self,
        news: &mut News<'_>,
        known: &Record,
        item: &Value,
        shown: &Item,
        own: &[Own],
        now: Timestamp,
    ) {
        let holds = news.board.holds(item);
        let own: Vec<&Own> = own.iter().filter(|one| one.item == shown.id).collect();
        let updated = time(&item["updatedAt"]);
        let updated = updated.filter(|at| (known.at..=now).contains(at));
        let updated = updated.unwrap_or(now);
        if let Some(before) = known.items.get(&shown.id) {
            let found = Difference::between(&before.holds, &holds, &own, news.board);
            if !found.fields.is_empty() {
                news.tell_changed(shown, &holds, found, updated);
            }
            return;
        }
        let made = time(&item["createdAt"]).unwrap_or(now);
        if made >= known.at - LATE {
            let creator = json!({
                "id": item["creator"]["databaseId"], "type": item["creator"]["__typename"],
            });
            let change = news.tell("added", shown, made);
            // Gate can be stopped before it kept what the board holds now, and
            // then the item may have changed when it is found again.
            change.id = format!("{}:{}", change.id, short(&json!(holds)));
            change.own = Some(shown.id.clone());
            change.by = self.who(&creator, &Value::Null);
            change.user = whole(&creator["id"]).map(|id| id.to_string());
            change.user_name = item["creator"]["login"].as_str().map(Into::into);
            change.text = string(&item["content"]["body"]);
            // That it was Gate who added it must not hide what others did then.
            if own.iter().any(|one| matches!(one.did, Did::Added)) {
                let found = Difference::between(&Holds::new(), &holds, &own, news.board);
                if !found.fields.is_empty() && found.mark.is_none() {
                    news.tell_changed(shown, &holds, found, updated);
                }
            }
        } else if known.is_whole {
            // It was on the board before, and is again.
            let change = news.tell("changed", shown, updated);
            change.changed = vec!["other".into()];
        }
    }

    /// Finds out what became of items that are not shown any more. Returns
    /// those that are still there.
    async fn tell_gone(
        &self,
        news: &mut News<'_>,
        gone: BTreeMap<String, Kept>,
        own: &[Own],
        now: Timestamp,
    ) -> Result<BTreeMap<String, Kept>> {
        let mut stays = BTreeMap::new();
        let nodes: Vec<&String> = gone.values().map(|one| &one.node).collect();
        let mut found = Vec::new();
        for some in nodes.chunks(BY_ID) {
            found.extend(self.items_by_id(&json!(some)).await?);
        }
        let last = self
            .followed
            .state()
            .shown
            .get(&news.board.target.id)
            .cloned();
        let last = last.unwrap_or_default();
        for (id, kept) in gone {
            let item = found.iter().find(|item| item["id"] == kept.node.as_str());
            let (what, shown) = match item {
                Some(item) if item["isArchived"] == true => {
                    ("archived", self.shown(news.board, &id, item))
                }
                Some(_) => {
                    stays.insert(id, kept);
                    continue;
                }
                None => {
                    let unseen = || Item {
                        id: id.clone(),
                        kind: "project_item".into(),
                        ..Item::default()
                    };
                    ("removed", last.get(&id).cloned().unwrap_or_else(unseen))
                }
            };
            let mark = own.iter().rfind(|one| one.item == id);
            let mark = mark.filter(|one| what == "removed" && matches!(one.did, Did::Removed));
            let own = mark.map(|one| news.board.done_for(&one.mark));
            news.tell(what, &shown, now).own = own;
        }
        Ok(stays)
    }

    fn shown(&self, board: &Board, id: &str, item: &Value) -> Item {
        let content = &item["content"];
        let repo = content["repository"]["nameWithOwner"].as_str();
        let due = board.value(item, board.due())["date"].as_str();
        // Noon there is this day nearly everywhere.
        let due = due.and_then(|day| format!("{day}T12:00:00Z").parse().ok());
        let people = content["assignees"]["nodes"].as_array();
        let state = &board.value(item, board.status())["name"];
        Item {
            id: id.into(),
            kind: "project_item".into(),
            name: repo.map(|repo| format!("{repo}#{}", content["number"])),
            title: string(&content["title"]),
            state: state.as_str().map(Into::into),
            closed: content["closed"].as_bool(),
            assignees: people
                .into_iter()
                .flatten()
                .map(|user| Assignee {
                    id: user["databaseId"].to_string(),
                    name: string(&user["login"]),
                    is_the_person: self.is_person(&json!({ "id": user["databaseId"] })),
                })
                .collect(),
            due,
            link: Some(content["url"].as_str().unwrap_or(&board.url).into()),
        }
    }

    /// Notes what a call is about to do to items of a board, and names that.
    /// `before` is how they are. It is kept before anything is sent, so that an
    /// earlier call does not account for what others do after this one.
    pub(crate) async fn is_about_to_change(
        &self,
        payload: &Value,
        before: &[Value],
        mark: &str,
    ) -> Result<Option<Reference>, Trouble> {
        let given = &payload["arguments"];
        let removes = given["method"] == "delete_project_item";
        // What is named by its name is one of the issue.
        if before.is_empty() || given["updated_field"]["name"].is_string() {
            return Ok(None);
        }
        let board = self.board_of(given).await?;
        let field = whole(&payload["field"]).unwrap_or_default().to_string();
        let to = board.wanted(&given["updated_field"]);
        let own = before.iter().filter_map(|was| {
            let did = match removes {
                true => Did::Removed,
                false => Did::Set {
                    field: field.clone(),
                    from: board.holds(was).remove(&field),
                    to: to.clone(),
                },
            };
            Some(Own {
                item: id_of(was)?,
                mark: mark.into(),
                did,
                is_done: false,
            })
        });
        let kept = self.followed.note(&board.target.id, own.collect());
        kept.map_err(|_| Trouble::NeverLeft)?;
        Ok(Some(Reference {
            id: board.done_for(mark),
            link: Some(board.url.clone()),
        }))
    }

    /// The board a call is about, asked for before the call has left.
    pub(super) async fn board_of(&self, given: &Value) -> Result<Board, Trouble> {
        let number = whole(&given["project_number"]).unwrap_or_default();
        let owner = given["owner"].as_str().unwrap_or_default();
        let found = self.board(owner, &number.to_string()).await;
        found.map_err(|error| match error {
            GateError::UnknownTarget => Trouble::Refused("target_gone"),
            _ => Trouble::NeverLeft,
        })
    }

    /// Whether an issue is on a board already. Adding it again adds nothing.
    pub(crate) async fn is_on(&self, board: &str, payload: &Value) -> Result<bool, Trouble> {
        let given = json!({ "content": payload["node"] });
        let found = match self.access.query(PLACES, given).await {
            Ok(found) => found,
            Err(Trouble::Refused("not_found")) => return Err(Trouble::Refused("target_gone")),
            Err(Trouble::Refused(why)) => return Err(Trouble::Refused(why)),
            Err(_) => return Err(Trouble::NeverLeft),
        };
        let places = found["node"]["projectItems"]["nodes"].as_array();
        let mut places = places.into_iter().flatten();
        Ok(places.any(|one| {
            let id = whole(&one["project"]["fullDatabaseId"]);
            id.is_some_and(|id| format!("project:{id}") == board)
        }))
    }

    /// The open boards of the person that were changed last.
    async fn own_boards(&self) -> Result<Vec<Board>, Trouble> {
        let query = format!("{OWN}{OF_BOARD}");
        let mut boards = Vec::new();
        let mut after = Value::Null;
        for _ in 0..LISTS {
            let given = json!({ "after": after });
            let mut found = self.access.query(&query, given).await?;
            let person = found["viewer"]["databaseId"].take();
            let mut page = found["viewer"]["projectsV2"].take();
            let all = page["nodes"].as_array().into_iter().flatten();
            let open = all.filter(|board| board["closed"] == false);
            let board = |board: &Value| {
                Board::of(&json!({ "databaseId": person, "projectV2": board })).ok()
            };
            boards.extend(open.filter_map(board));
            if boards.len() >= BOARDS || page["pageInfo"]["hasNextPage"] != true {
                break;
            }
            after = page["pageInfo"]["endCursor"].take();
        }
        boards.truncate(BOARDS);
        Ok(boards)
    }
}
