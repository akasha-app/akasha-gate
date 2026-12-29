//! Slite, with an API key of the person's own and their leave to edit: what Gate
//! does there is done in their name.
//!
//! Not tried against Slite. Its documentation leaves open whether a channel
//! can be looked up as a note, how soon the search knows a note that was
//! edited, and whether the time of the last edition in the answer to an update is the one
//! that is listed later. Where a note lies is only taken for certain when the
//! search shows it, and nothing tells how soon it shows that a note further up
//! was moved. Nor does it tell whether something but the times moves in a note
//! that nobody edits, the ids of its blocks included. If so, some of what Gate
//! did arrives without its mark. It never says who edited a note or who can read
//! it.
//!
//! Of the server that takes edits, only what goes in is documented. Whether it
//! speaks a version of the protocol that Gate does, whether the sign-in tells the
//! address of the person, and whether an edit is there once it was answered is
//! open. Where one of them is not so, Gate edits nothing, or says that it does not
//! know.

mod blocks;
mod doing;
mod editing;
mod news;
mod reading;
mod setup;

use crate::error::{GateError, Result};
use crate::polling::{self, Opened, state_without};
use crate::rest::{Answer, Rest, Trouble};
use crate::service::{
    ActsAs, Caller, Connector, Ear, Guide, Item, Keys, May, Memory, Plan, Reach, Reference, Sent,
    Service, SignedIn, Target, Task,
};
use crate::twins::Twins;
use editing::{Addresses, Editor, Leaves};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// How many notes above another Gate climbs past.
const HIGHEST: usize = 30;

pub struct Slite {
    api: String,
    addresses: Addresses,
    leaves: Leaves,
    pace: Duration,
}

impl Default for Slite {
    fn default() -> Self {
        Self {
            api: "https://api.slite.com/v1".into(),
            addresses: Addresses::default(),
            leaves: Leaves::default(),
            pace: Duration::from_secs(60),
        }
    }
}

impl Slite {
    /// A stand-in for Slite. Nothing in the command leads here: whoever could
    /// change the address would be given the key.
    #[doc(hidden)]
    pub fn at(site: &str, pace: Duration) -> Self {
        Self {
            api: format!("{site}/v1"),
            addresses: Addresses::below(site, &format!("{site}/mcp")),
            leaves: Leaves::default(),
            pace,
        }
    }

    fn rest(&self, keys: &Keys) -> Result<Rest> {
        Rest::new(&self.api, &[("x-slite-api-key", keys.get("token"))])
    }
}

impl Connector for Slite {
    fn kind(&self) -> &'static str {
        "slite"
    }

    fn keys(&self) -> &'static [&'static str] {
        &["token"]
    }

    fn given_keys(&self) -> &'static [&'static str] {
        &[editing::KEY]
    }

    fn reading(&self) -> &'static str {
        "note.get"
    }

    fn guide(&self) -> Option<&dyn Guide> {
        Some(self)
    }

    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>> {
        Box::pin(async move {
            if !person.is_empty() {
                return Err(GateError::malformed(
                    "leave person out: the key says who you are",
                ));
            }
            let me = self.rest(keys)?.get(&["me"], &[]).await?.body;
            let (Some(email), Some(domain)) =
                (me["email"].as_str(), me["organizationDomain"].as_str())
            else {
                return Err(GateError::refused("incomplete_answer"));
            };
            Ok(SignedIn {
                identity: format!("{domain}/{email}"),
                shows: json!({ "user": me["displayName"], "workspace": me["organizationName"] }),
                profile: json!({}),
            })
        })
    }

    fn open(
        &self,
        account: &str,
        _profile: &Value,
        keys: Keys,
        memory: Arc<dyn Memory>,
    ) -> Result<Arc<dyn Service>> {
        let editor = match keys.get(editing::KEY) {
            "" => None,
            key => Some(Editor::new(
                self.addresses.clone(),
                &self.leaves,
                key,
                Arc::clone(&memory),
            )?),
        };
        Ok(Arc::new(Hub {
            editor,
            account: account.into(),
            rest: self.rest(&keys)?,
            pace: self.pace,
            opened: Opened::with(memory),
            twins: Twins::default(),
        }))
    }
}

struct Hub {
    account: String,
    rest: Rest,
    pace: Duration,
    opened: Opened,
    twins: Twins,
    /// Nothing where the person did not give their leave to edit.
    editor: Option<Editor>,
}

/// What Slite does not show is no target.
fn or_unknown(trouble: Trouble) -> GateError {
    match trouble {
        Trouble::Refused("not_found" | "gone" | "forbidden" | "invalid") => {
            GateError::UnknownTarget
        }
        trouble => trouble.into(),
    }
}

fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().into()
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn time(value: &Value) -> Option<Timestamp> {
    value.as_str()?.parse().ok()
}

fn id_of(note: &Value) -> String {
    format!("note:{}", string(&note["id"]))
}

/// Names the state a note was brought to.
fn version_of(note: &Value) -> String {
    version_at(&id_of(note), time(&note["lastEditedAt"]))
}

fn version_at(item: &str, edited: Option<Timestamp>) -> String {
    format!("{item}@{}", edited.unwrap_or_default())
}

/// What a note holds. Everything counts but what Slite moves by itself, so that
/// a field nobody thought of is news rather than passed over.
fn state_of(note: &Value) -> String {
    state_without(note, VOLATILE)
}

const VOLATILE: &[&str] = &["lastEditedAt", "updatedAt"];

fn check_note(id: &str) -> Result<&str> {
    let id = id.strip_prefix("note:").unwrap_or(id);
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
    match !id.is_empty() && id.bytes().all(plain) {
        true => Ok(id),
        false => Err(GateError::malformed(
            "a note must be named by its ID, such as note:Xb2_kPq9",
        )),
    }
}

/// The target of a note below these, the channel first. The name is that of
/// the channel: the record is never erased, and titles are texts.
fn target_below(note: &Value, above: &[Value], unsure: bool) -> Target {
    let channel = above.first().unwrap_or(note);
    Target {
        id: id_of(note),
        name: match unsure {
            true => "Slite".into(),
            false => string(&channel["title"]),
        },
        within: above.iter().rev().map(id_of).collect(),
        unsure,
    }
}

impl Hub {
    async fn note(&self, id: &str) -> Result<Value, Trouble> {
        Ok(self.look_at(id).await?.body)
    }

    async fn look_at(&self, id: &str) -> Result<Answer, Trouble> {
        let query = [("format", "sliteml"), ("compact", "true")];
        self.rest.get(&["notes", id], &query).await
    }

    /// Where a note lies, as `notes` shows it.
    async fn target_of(&self, note: &Value) -> Result<Target, Trouble> {
        if let Some(above) = self.shown_above(note).await? {
            return Ok(target_below(note, &above, false));
        }
        // What is above can still be named, if not for certain all of it.
        let mut above = Vec::new();
        let mut next = note["parentNoteId"].as_str().map(str::to_owned);
        while let Some(id) = next.take()
            && above.len() < HIGHEST
        {
            let parent = match self.note(&id).await {
                Ok(parent) => parent,
                Err(Trouble::Refused(_)) => json!({ "id": id }),
                Err(trouble) => return Err(trouble),
            };
            next = parent["parentNoteId"].as_str().map(str::to_owned);
            above.insert(0, parent);
        }
        Ok(target_below(note, &above, true))
    }

    /// What the search shows above a note, if it knows the note as it is now.
    async fn shown_above(&self, note: &Value) -> Result<Option<Vec<Value>>, Trouble> {
        let title = string(&note["title"]);
        let edited = time(&note["lastEditedAt"]);
        let after = edited.map(|at| (at - SignedDuration::from_secs(1)).to_string());
        let mut query = vec![
            ("query", title.as_str()),
            ("hitsPerPage", "100"),
            ("includeArchived", "true"),
        ];
        query.extend(after.as_deref().map(|after| ("lastEditedAfter", after)));
        let found = self.rest.get(&["search-notes"], &query).await?.body;
        let hit = items(&found["hits"]).find(|hit| hit["id"] == note["id"]);
        Ok(hit.and_then(|hit| fits(note, hit)))
    }

    fn item(&self, note: &Value) -> Item {
        let archived = !note["archivedAt"].is_null();
        Item {
            id: id_of(note),
            kind: "note".into(),
            title: string(&note["title"]),
            state: archived.then(|| "archived".into()),
            closed: archived.then_some(true),
            link: note["url"].as_str().map(Into::into),
            ..Item::default()
        }
    }
}

/// What a hit of the search shows above a note, unless the note was moved
/// since or the hit leaves out what it lies in.
fn fits(note: &Value, hit: &Value) -> Option<Vec<Value>> {
    let above: Vec<Value> = items(&hit["parentNotes"]).cloned().collect();
    let parent = above.last().map(|last| &last["id"]);
    let fits = match (note["parentNoteId"].as_str(), parent) {
        (Some(known), Some(shown)) => shown == known,
        (Some(_), None) => false,
        // It may be a channel, or a note right below one.
        (None, _) => above.len() <= 1,
    };
    fits.then_some(above)
}

const ACTIONS: &[(&str, bool)] = &[
    ("note.create", false),
    ("note.edit", false),
    ("note.update", false),
    ("notes.list", true),
    ("notes.search", true),
    ("note.get", true),
];

impl Service for Hub {
    fn actions(&self) -> &'static [(&'static str, bool)] {
        ACTIONS
    }

    fn acts_as(&self) -> ActsAs {
        ActsAs::Person
    }

    fn target<'a>(&'a self, name: &'a str) -> Task<'a, Result<Target>> {
        Box::pin(async move {
            let found = self.find_target(name).await?;
            // The record keeps the names in rules for good, and a title is a
            // text of the person's.
            match name.starts_with("note:") || found.within.is_empty() {
                true => Ok(found),
                false => Err(GateError::UnknownTarget),
            }
        })
    }

    fn plan<'a>(
        &'a self,
        action: &'a str,
        input: &'a Value,
        _caller: &'a Caller,
    ) -> Task<'a, Result<Plan>> {
        Box::pin(async move {
            match action {
                "note.create" => self.plan_making(input).await,
                "note.edit" => self.plan_editing(input).await,
                "note.update" => self.plan_changing(input).await,
                _ => self.plan_reading(action, input).await,
            }
        })
    }

    fn reach<'a>(&'a self, _target: &'a Target) -> Task<'a, Result<Option<Reach>>> {
        Box::pin(async { Ok(None) })
    }

    fn read<'a>(&'a self, plan: &'a Plan, may: &'a May<'a>) -> Task<'a, Result<Value>> {
        Box::pin(self.carry_out_reading(plan, may))
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
    ) -> Task<'a, Sent> {
        Box::pin(async move {
            match self.carry_out(target, payload, mark).await {
                Ok(reference) => {
                    self.twins.forget(mark);
                    Sent::Done(reference)
                }
                Err(trouble) => trouble.into(),
            }
        })
    }

    fn find<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
        taken: &'a [String],
        since: Timestamp,
    ) -> Task<'a, Result<Option<Reference>>> {
        Box::pin(self.find_done(target, payload, mark, taken, since))
    }

    fn listen(self: Arc<Self>, ear: Arc<dyn Ear>) -> Option<Task<'static, ()>> {
        Some(Box::pin(polling::listen(self, ear)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hit_counts_only_where_it_shows_what_the_note_lies_in() {
        let lies = |parent: Value, above: &[&str]| {
            let above: Value = above.iter().map(|id| json!({ "id": id })).collect();
            let hit = json!({ "parentNotes": above });
            fits(&json!({ "parentNoteId": parent }), &hit).map(|above| above.len())
        };
        assert_eq!(lies("b".into(), &["a", "b"]), Some(2));
        assert_eq!(lies("c".into(), &["a", "b"]), None);
        assert_eq!(lies("c".into(), &[]), None);
        assert_eq!(lies(Value::Null, &[]), Some(0));
        assert_eq!(lies(Value::Null, &["a"]), Some(1));
        assert_eq!(lies(Value::Null, &["a", "b"]), None);
    }
}
