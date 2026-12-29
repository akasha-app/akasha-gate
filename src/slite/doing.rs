//! What is done on Slite, in the person's name.

use super::{Hub, check_note, id_of, or_unknown, string, time, version_of};
use crate::error::{GateError, Result};
use crate::input::Fields;
use crate::rest::{Trouble, before_sending, check_unmoved};
use crate::service::{Facts, Plan, Reference, Target};
use crate::twins::{Twin, Twins, same_text};
use crate::wording::{check_length, fingerprint};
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
        check_length(text)?;
        let send = json!({ "title": title, "markdown": text,
                           "parentNoteId": check_note(&target.id)? });
        Ok(plan(
            "note.create",
            target,
            "Write a note in your name".into(),
            format!("{title}\n\n{text}").trim_end().into(),
            json!({ "action": "note.create", "send": send }),
        ))
    }

    pub(super) async fn plan_changing(&self, input: &Value) -> Result<Plan> {
        let fields = Fields::of(input, &["note", "title", "text"])?;
        let id = check_note(fields.need("note")?)?;
        let note = self.note(id).await.map_err(or_unknown)?;
        let target = self.target_of(&note).await?;
        let mut send = json!({});
        let mut shows = vec![format!("Now: {}", string(&note["title"]))];
        if let Some(title) = fields.get("title") {
            send["title"] = title.into();
            shows.push(format!("New title: {title}"));
        }
        if let Some(text) = fields.get("text") {
            check_length(text)?;
            send["markdown"] = text.into();
            shows.push(format!(
                "In place of the whole text, with all in it that Markdown cannot hold:\n{text}"
            ));
        }
        if send == json!({}) {
            return Err(GateError::malformed("input needs `title` or `text`"));
        }
        let summary = format!("Change {} in your name", string(&note["url"]));
        let payload = json!({ "action": "note.update", "send": send,
                              "before": texts_of(&note) });
        Ok(plan(
            "note.update",
            target,
            summary,
            shows.join("\n\n"),
            payload,
        ))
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
            self.opened
                .has_added(&id_of(&made), time(&made["createdAt"]));
            return match made["id"].is_string() {
                true => Ok(reference(id_of(&made), &made)),
                false => Err(Trouble::Unclear),
            };
        }
        let answer = before_sending(self.look_at(id).await)?;
        let (now, before) = (answer.now(), answer.body);
        check_unmoved(target, &before_sending(self.target_of(&before).await)?)?;
        if payload["before"] != texts_of(&before) {
            return Err(Trouble::Refused("changed_meanwhile"));
        }
        let updated = time(&before["lastEditedAt"]);
        self.opened.is_about_to_act(&id_of(&before), updated, now);
        let sent = self.rest.send(Method::PUT, &["notes", id], send).await;
        let after = self.opened.came_to(&id_of(&before), sent)?.body;
        let updated = time(&after["lastEditedAt"]);
        self.opened.has_changed(&id_of(&before), updated);
        Ok(brought_to(&before, &after, mark))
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
        let send = &payload["send"];
        let same =
            |field: &str, there: &Value| send[field].is_null() || same_text(&send[field], there);
        let stands = same("title", &note["title"]) && same("markdown", &note["content"]);
        let updated = time(&note["lastEditedAt"]);
        let before = match self.opened.is_by_gate(&id_of(&note), updated) {
            true => &Value::Null,
            // Somebody else can have edited it since.
            false => &note,
        };
        Ok(stands.then(|| brought_to(before, &note, mark)))
    }
}

/// The state a note was brought to. Where it looks as before, naming that
/// state would claim the change that brought it there.
fn brought_to(before: &Value, after: &Value, mark: &str) -> Reference {
    let id = match before["lastEditedAt"] == after["lastEditedAt"] {
        true => format!("{}:{mark}", id_of(after)),
        false => version_of(after),
    };
    reference(id, after)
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
