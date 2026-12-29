//! What is read from Slite.

use super::{Hub, check_note, id_of, items, or_unknown, string, target_below, time};
use crate::error::{GateError, Result};
use crate::input::Fields;
use crate::rest::Trouble;
use crate::service::{Facts, May, Plan, Target};
use serde_json::{Value, json};

/// A note can be moved between planning and reading, to where a rule keeps it
/// back.
fn check_seen(planned: &Target, now: &Target, may: &May<'_>) -> Result<()> {
    match now.within == planned.within && may(now)? {
        true => Ok(()),
        false => Err(GateError::UnknownTarget),
    }
}

impl Hub {
    /// Finds what an ID names, or the one note or channel of this title.
    pub(super) async fn find_target(&self, name: &str) -> Result<Target> {
        if name.starts_with("note:") {
            let found = self.look_up(check_note(name)?).await;
            return found.map_err(or_unknown);
        }
        let query = [("query", name), ("hitsPerPage", "100")];
        let found = self.rest.get(&["search-notes"], &query).await?.body;
        let mut named: Vec<Target> = Vec::new();
        for hit in items(&found["hits"]) {
            let above: Vec<Value> = items(&hit["parentNotes"]).cloned().collect();
            let path = above
                .iter()
                .enumerate()
                .map(|(at, one)| (one, &above[..at]));
            for (one, above) in path.chain([(hit, &above[..])]) {
                if one["title"] == name && !named.iter().any(|known| known.id == id_of(one)) {
                    named.push(target_below(one, above, false));
                }
            }
        }
        match named.len() {
            1 => Ok(named.remove(0)),
            _ => Err(GateError::UnknownTarget),
        }
    }

    /// Where a note or channel lies now.
    pub(super) async fn look_up(&self, id: &str) -> Result<Target, Trouble> {
        match self.note(id).await {
            Ok(note) => self.target_of(&note).await,
            Err(Trouble::Refused(_)) => self.shown_by_what_lies_below(id).await,
            Err(trouble) => Err(trouble),
        }
    }

    /// Finds a channel that cannot be looked up like a note.
    async fn shown_by_what_lies_below(&self, id: &str) -> Result<Target, Trouble> {
        let query = [("parentNoteId", id), ("hitsPerPage", "1")];
        let found = self.rest.get(&["search-notes"], &query).await?.body;
        let above = &found["hits"][0]["parentNotes"];
        let above: Vec<Value> = items(above).cloned().collect();
        let at = above.iter().position(|one| one["id"] == id);
        let at = at.ok_or(Trouble::Refused("not_found"))?;
        Ok(target_below(&above[at], &above[..at], false))
    }

    pub(super) async fn plan_reading(&self, action: &str, input: &Value) -> Result<Plan> {
        let known: &[&str] = match action {
            "notes.list" => &["in", "next"],
            "notes.search" => &["query", "in", "page"],
            "note.get" => &["note"],
            _ => &[],
        };
        let fields = Fields::of(input, known)?;
        let mut target = Target {
            name: "Slite".into(),
            ..Target::default()
        };
        let mut payload = json!({});
        match action {
            "note.get" => {
                let id = check_note(fields.need("note")?)?;
                let note = self.note(id).await.map_err(or_unknown)?;
                target = self.target_of(&note).await?;
            }
            "notes.list" => {
                target = self.find_target(fields.need("in")?).await?;
                payload["next"] = fields.get("next").into();
            }
            _ => {
                if let Some(name) = fields.get("in") {
                    target = self.find_target(name).await?;
                }
                // Slite counts them from 0.
                payload["page"] = (fields.number("page", 1)? - 1).to_string().into();
            }
        }
        Ok(Plan {
            action: action.into(),
            target,
            thread: None,
            reach: None,
            facts: Facts {
                only_reads: true,
                reaches_others: Some(false),
                can_be_undone: Some(true),
            },
            summary: "Read".into(),
            notifies: Vec::new(),
            shows: fields.get("query").unwrap_or_default().into(),
            payload,
            editable: false,
        })
    }

    pub(super) async fn carry_out_reading(&self, plan: &Plan, may: &May<'_>) -> Result<Value> {
        match plan.action.as_str() {
            "notes.list" => self.list(&plan.target, &plan.payload, may).await,
            "notes.search" => self.search(plan, may).await,
            "note.get" => {
                let id = check_note(&plan.target.id)?;
                let note = self.note(id).await?;
                check_seen(&plan.target, &self.target_of(&note).await?, may)?;
                let mut shown = self.brief(&note);
                shown["text"] = note["content"].clone();
                Ok(json!({ "note": shown }))
            }
            _ => Err(GateError::UnknownAction),
        }
    }

    async fn list(&self, target: &Target, payload: &Value, may: &May<'_>) -> Result<Value> {
        let mut query = vec![
            ("parentNoteId", check_note(&target.id)?),
            ("orderBy", "lastEditedAt_DESC"),
        ];
        query.extend(payload["next"].as_str().map(|next| ("cursor", next)));
        let page = self.rest.get(&["notes"], &query).await?.body;
        let above = self.look_up(check_note(&target.id)?).await;
        let above = above.map_err(or_unknown)?;
        check_seen(target, &above, may)?;
        let mut found = Vec::new();
        for note in items(&page["notes"]) {
            let within = [&above.id].into_iter().chain(&above.within);
            let there = Target {
                id: id_of(note),
                name: above.name.clone(),
                within: within.cloned().collect(),
                unsure: above.unsure,
            };
            if may(&there)? {
                found.push(self.brief(note));
            }
        }
        let next = page["nextCursor"].as_str();
        Ok(json!({ "notes": found, "next": next.filter(|_| page["hasNextPage"] == true) }))
    }

    async fn search(&self, plan: &Plan, may: &May<'_>) -> Result<Value> {
        let page = plan.payload["page"].as_str().unwrap_or("0");
        let mut query = vec![
            ("query", plan.shows.as_str()),
            ("hitsPerPage", "30"),
            ("page", page),
        ];
        if !plan.target.id.is_empty() {
            query.push(("parentNoteId", check_note(&plan.target.id)?));
        }
        let answer = self.rest.get(&["search-notes"], &query).await?.body;
        let mut found = Vec::new();
        for hit in items(&answer["hits"]) {
            let above: Vec<Value> = items(&hit["parentNotes"]).cloned().collect();
            if !may(&target_below(hit, &above, false))? {
                continue;
            }
            let mut shown = self.brief(hit);
            let place = |one: &Value| json!({ "id": id_of(one), "title": one["title"] });
            shown["within"] = above.iter().map(place).collect();
            shown["found"] = hit["highlight"].clone();
            found.push(shown);
        }
        let pages = answer["nbPages"].as_u64().unwrap_or_default();
        let more = page.parse().is_ok_and(|page: u64| page + 1 < pages);
        Ok(json!({ "notes": found, "more": more }))
    }

    fn brief(&self, note: &Value) -> Value {
        json!({
            "id": id_of(note), "title": string(&note["title"]), "link": note["url"],
            "edited": time(&note["lastEditedAt"]), "archived": !note["archivedAt"].is_null(),
        })
    }

    /// The notes right below another, the latest edited first, back to `until`,
    /// and whether there are more.
    pub(super) async fn notes(
        &self,
        parent: Option<&str>,
        until: jiff::Timestamp,
        pages: usize,
    ) -> Result<(Vec<Value>, bool), Trouble> {
        let mut found: Vec<Value> = Vec::new();
        let mut next: Option<String> = None;
        for _ in 0..pages {
            let mut query = vec![("orderBy", "lastEditedAt_DESC")];
            query.extend(parent.map(|parent| ("parentNoteId", parent)));
            query.extend(next.as_deref().map(|next| ("cursor", next)));
            let page = self.rest.get(&["notes"], &query).await?.body;
            found.extend(items(&page["notes"]).cloned());
            next = page["nextCursor"].as_str().map(Into::into);
            let last = found.last().and_then(|one| time(&one["lastEditedAt"]));
            if page["hasNextPage"] != true
                || next.is_none()
                || last.is_some_and(|last| last < until)
            {
                return Ok((found, false));
            }
        }
        Ok((found, true))
    }
}
