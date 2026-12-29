//! What is done on Slite, in the person's name.

use super::blocks::{Edits, check_text, normal};
use super::editing::TITLE;
use super::{Hub, VOLATILE, check_note, id_of, or_unknown, state_of, string, time, version_at};
use crate::error::{GateError, Result};
use crate::input::Fields;
use crate::polling::{is_unchanged, state_without};
use crate::rest::{Trouble, before_sending, check_unmoved};
use crate::service::{Facts, Plan, Reference, Target};
use crate::twins::{Twin, Twins, same_text};
use crate::wording::fingerprint;
use jiff::Timestamp;
use reqwest::Method;
use serde_json::{Value, json};

/// How many pages of the notes below another are looked through for one.
const PAGES: usize = 5;

fn plan(action: &str, target: Target, summary: String, shows: String, payload: Value) -> Plan {
    Plan {
        action: action.into(),
        target,
        thread: None,
        // Slite does not tell who can read a note.
        reach: None,
        facts: Facts {
            only_reads: false,
            reaches_others: Some(true),
            can_be_undone: Some(false),
        },
        summary,
        notifies: Vec::new(),
        shows,
        payload,
        editable: false,
    }
}

impl Hub {
    pub(super) async fn plan_making(&self, input: &Value) -> Result<Plan> {
        let fields = Fields::of(input, &["in", "title", "text"])?;
        let target = self.find_target(fields.need("in")?).await?;
        let title = fields.need("title")?;
        let text = fields.get("text").unwrap_or_default();
        check_text(text)?;
        let send = json!({ "title": title, "sliteml": text,
                           "parentNoteId": check_note(&target.id)? });
        Ok(plan(
            "note.create",
            target,
            "Write a note in your name".into(),
            format!("{title}\n\n{text}").trim_end().into(),
            json!({ "action": "note.create", "send": send }),
        ))
    }

    pub(super) async fn plan_editing(&self, input: &Value) -> Result<Plan> {
        let mut input = input.clone();
        let edits = input.as_object_mut().and_then(|all| all.remove("edits"));
        let fields = Fields::of(&input, &["note", "edits"])?;
        let edits = edits.ok_or_else(|| GateError::malformed("input needs `edits`"))?;
        let edits = match edits.as_str() {
            Some(text) => serde_json::from_str(text).unwrap_or_default(),
            None => edits,
        };
        let id = check_note(fields.need("note")?)?;
        let asked = Edits::parse(&edits)?;
        if self.editor.is_none() {
            return Err(GateError::refused("editing_not_set_up"));
        }
        let note = self.note(id).await.map_err(or_unknown)?;
        let target = self.target_of(&note).await?;
        let content = string(&note["content"]);
        let edited = asked.on(&content)?;
        let title = string(&note["title"]).replace('\n', " ");
        let shows = format!(
            "In: {title}\n\n{}\nIn the history of the note, for everybody who can read it: {TITLE}",
            edited.shows
        );
        let summary = format!("Edit {} in your name", string(&note["url"]));
        let payload = json!({ "action": "note.edit", "edits": edits, "before": edited.touched,
                              "proofs": edited.proofs });
        Ok(plan("note.edit", target, summary, shows, payload))
    }

    pub(super) async fn plan_changing(&self, input: &Value) -> Result<Plan> {
        let fields = Fields::of(input, &["note", "title"])?;
        let title = fields.need("title")?;
        let id = check_note(fields.need("note")?)?;
        let note = self.note(id).await.map_err(or_unknown)?;
        let target = self.target_of(&note).await?;
        let shows = format!("Now: {}\n\nNew title: {title}", string(&note["title"]));
        let summary = format!("Change {} in your name", string(&note["url"]));
        let payload = json!({ "action": "note.update", "send": { "title": title },
                              "before": texts_of(&note) });
        Ok(plan("note.update", target, summary, shows, payload))
    }

    pub(super) async fn carry_out(
        &self,
        target: &Target,
        payload: &Value,
        mark: &str,
    ) -> Result<Reference, Trouble> {
        let send = &payload["send"];
        let id = check_note(&target.id).map_err(|_| Trouble::NeverLeft)?;
        if payload["action"] == "note.create" {
            check_unmoved(target, &before_sending(self.look_up(id).await)?)?;
            let twins = self.twins_of(payload, Twins::since()).await;
            self.twins.note(mark, twins)?;
            let made = self.rest.send(Method::POST, &["notes"], send).await?.body;
            if !made["id"].is_string() {
                return Err(Trouble::Unclear);
            }
            let created = time(&made["createdAt"]);
            self.opened.has_added(&id_of(&made), created);
            let is_all = |there: &Value| is_unchanged(&made, there, "lastEditedAt", VOLATILE);
            self.look_back(&made, created, is_all).await;
            return Ok(reference(id_of(&made), &made));
        }
        let left = self.opened.left(&format!("note:{id}"));
        let answer = before_sending(self.look_at(id).await)?;
        let (now, before) = (answer.now(), answer.body);
        check_unmoved(target, &before_sending(self.target_of(&before).await)?)?;
        let content = string(&before["content"]);
        let edited = match payload["action"] == "note.edit" {
            true => {
                let edited = Edits::parse(&payload["edits"])
                    .and_then(|edits| edits.on(&content).map(|edited| (edits, edited)));
                // The rest of the note may have changed.
                let same = edited
                    .ok()
                    .filter(|(_, one)| payload["before"] == one.touched);
                Some(same.ok_or(Trouble::Refused("changed_meanwhile"))?)
            }
            false if payload["before"] == texts_of(&before) => None,
            false => return Err(Trouble::Refused("changed_meanwhile")),
        };
        let updated = time(&before["lastEditedAt"]);
        let updated = match left {
            Some(left) => before_sending(self.opened.last_changed(
                &id_of(&before),
                &left,
                &state_of(&before),
                updated,
            ))?,
            None => updated,
        };
        if let Some((edits, edited)) = edited {
            let editor = self.editor.as_ref().ok_or(Trouble::NeverLeft)?;
            let desk = editor.open().await?;
            // What others did since the first look stays out of it, so that it
            // is not taken for Gate's.
            let rest = state_with(&before, &edited.wanted);
            let last = before_sending(self.note(id).await)?;
            let edited = edits
                .on(&string(&last["content"]))
                .ok()
                .filter(|one| payload["before"] == one.touched)
                .filter(|_| last["parentNoteId"] == before["parentNoteId"])
                .ok_or(Trouble::Refused("changed_meanwhile"))?;
            let _acting = self
                .opened
                .is_about_to_act(&id_of(&before), updated, now, &rest)?;
            let said = desk.edit(id, &edited.send).await;
            let there = self.note(id).await;
            let is_all = |there: &Value| state_with(there, &string(&there["content"])) == rest;
            let is_made = |there: &Value| {
                is_all(there) || edits.were_made(&string(&there["content"]), &edited.proofs)
            };
            let sent = match (said, &there) {
                // What the server says is not documented, so the note has to
                // show it as well.
                (Ok(true), Ok(there)) if is_made(there) => Ok(()),
                (Ok(false), Ok(there)) if state_of(there) == state_of(&last) => {
                    Err(Trouble::Refused("edit_refused"))
                }
                (Ok(_), _) => Err(Trouble::Unclear),
                (Err(trouble), _) => Err(trouble),
            };
            self.opened.came_to(&id_of(&before), sent)?;
            let there = there.unwrap_or_default();
            let updated = time(&there["lastEditedAt"]);
            let is_all = self.settle(&before, None, &there, is_all);
            if is_all {
                self.opened.has_changed(&id_of(&before), updated);
            }
            let moved = there["lastEditedAt"] != before["lastEditedAt"];
            return Ok(brought_to(
                &there,
                updated.filter(|_| is_all && moved),
                mark,
            ));
        }
        let rest = apart_from_title(&before);
        let _acting = self
            .opened
            .is_about_to_act(&id_of(&before), updated, now, &rest)?;
        let sent = self.rest.send(Method::PUT, &["notes", id], send).await;
        let after = self.opened.came_to(&id_of(&before), sent)?.body;
        let updated = time(&after["lastEditedAt"]);
        self.opened.has_changed(&id_of(&before), updated);
        let is_all = |there: &Value| {
            same_text(&send["title"], &there["title"]) && apart_from_title(there) == rest
        };
        let is_all = self.look_back(&before, updated, is_all).await;
        let moved = after["lastEditedAt"] != before["lastEditedAt"];
        Ok(brought_to(
            &after,
            updated.filter(|_| is_all && moved),
            mark,
        ))
    }

    /// Looks at a note Gate just did something to, at `did`, and returns whether
    /// all in it is as Gate left it.
    async fn look_back(
        &self,
        note: &Value,
        did: Option<Timestamp>,
        is_all: impl Fn(&Value) -> bool,
    ) -> bool {
        let there = self.note(&string(&note["id"])).await.unwrap_or_default();
        self.settle(note, did, &there, is_all)
    }

    fn settle(
        &self,
        note: &Value,
        did: Option<Timestamp>,
        there: &Value,
        is_all: impl Fn(&Value) -> bool,
    ) -> bool {
        let item = id_of(note);
        let updated = time(&there["lastEditedAt"]);
        match did.or(updated) {
            Some(did) if is_all(there) => {
                self.opened.has_left(&item, did, &state_of(there));
                true
            }
            did => {
                self.opened
                    .is_by_others(&item, updated.or(did).unwrap_or_else(Timestamp::now));
                if let Some(updated) = updated {
                    self.opened.has_left(&item, updated, &state_of(there));
                }
                false
            }
        }
    }

    /// The notes in the same place. Slite does not say who
    /// wrote them. Nothing where there are more than Gate looks through.
    async fn twins_of(
        &self,
        payload: &Value,
        since: Timestamp,
    ) -> Result<Option<Vec<Twin>>, Trouble> {
        let send = &payload["send"];
        let (notes, more) = self
            .notes(send["parentNoteId"].as_str(), since, PAGES)
            .await?;
        if more {
            return Ok(None);
        }
        let twin = |one: &Value| {
            Some(Twin {
                reference: reference(id_of(one), one),
                same: same_text(&one["title"], &send["title"]),
                at: time(&one["createdAt"])?,
            })
        };
        Ok(Some(notes.iter().filter_map(twin).collect()))
    }

    /// Looks whether something whose answer was lost was done after all.
    pub(super) async fn find_done(
        &self,
        target: &Target,
        payload: &Value,
        mark: &str,
        taken: &[String],
        since: Timestamp,
    ) -> Result<Option<Reference>> {
        if payload["action"] == "note.create" {
            let since = self.rest.get(&["me"], &[]).await?.at_the_service(since);
            let twins = self.twins_of(payload, since).await?;
            return Ok(self.twins.sent(mark, twins, taken, since));
        }
        // When it was asked for, the note stood another way. Now it stands as
        // wanted, and it hardly matters who saw to that.
        let note = self.note(check_note(&target.id)?).await?;
        let content = string(&note["content"]);
        let is_edit = payload["action"] == "note.edit";
        let item = id_of(&note);
        // Somebody else can have edited it since.
        let is_all = self.opened.is_all_gate_did(
            &item,
            &match is_edit {
                true => state_with(&note, &content),
                false => apart_from_title(&note),
            },
        );
        let is_done = match is_edit {
            // That all is as Gate left it can be the work of another edit.
            true => Edits::parse(&payload["edits"])?.were_made(&content, &payload["proofs"]),
            false => same_text(&payload["send"]["title"], &note["title"]),
        };
        if !is_done {
            return Ok(None);
        }
        let updated = time(&note["lastEditedAt"]);
        let updated = updated.filter(|_| is_all);
        if let Some(updated) = updated {
            self.opened.has_changed(&item, Some(updated));
            self.opened.has_left(&item, updated, &state_of(&note));
        }
        Ok(Some(brought_to(&note, updated, mark)))
    }
}

/// The state a note was brought to at that time. Without one the change that is
/// seen there is not only Gate's, and is not claimed.
fn brought_to(note: &Value, updated: Option<Timestamp>, mark: &str) -> Reference {
    let id = match updated {
        Some(_) => version_at(&id_of(note), updated),
        None => format!("{}:{mark}", id_of(note)),
    };
    reference(id, note)
}

/// The state of a note that holds this, however Slite sets it.
fn state_with(note: &Value, content: &str) -> String {
    let mut note = note.clone();
    note["content"] = normal(content).into();
    state_of(&note)
}

/// The state of all in a note that a new title does not change. Its address can
/// be made of the title.
fn apart_from_title(note: &Value) -> String {
    state_without(note, &[VOLATILE, &["title", "url"]].concat())
}

fn reference(id: String, note: &Value) -> Reference {
    Reference {
        id,
        link: note["url"].as_str().map(Into::into),
    }
}

/// Tells whether the texts of a note are still those the person saw.
fn texts_of(note: &Value) -> String {
    fingerprint(&[&note["title"], &note["content"]])
}
