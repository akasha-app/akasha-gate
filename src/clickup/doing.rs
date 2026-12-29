//! What is done on ClickUp, in the person's name.

use super::{
    Hub, VOLATILE, check_task, id_of, items, or_unknown, state_of, string, time, value_text,
    version_at,
};
use crate::error::{GateError, Result};
use crate::input::Fields;
use crate::polling::{is_unchanged, state_without};
use crate::rest::{Trouble, before_sending, check_unmoved};
use crate::service::{Facts, Plan, Reference, Reworded, Target};
use crate::twins::{Twin, Twins, same_text};
use crate::wording::{check_length, fingerprint};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use reqwest::Method;
use serde_json::{Value, json};

fn plan(action: &str, target: Target, shows: String, payload: Value) -> Plan {
    Plan {
        action: action.into(),
        target,
        thread: None,
        reach: None,
        facts: Facts {
            only_reads: false,
            // Watchers, automations and hooks learn of it.
            reaches_others: Some(true),
            can_be_undone: Some(false),
        },
        summary: String::new(),
        notifies: Vec::new(),
        shows,
        payload,
        editable: false,
    }
}

/// What is sent, beside what is shown of it to the person.
#[derive(Default)]
struct Draft {
    send: serde_json::Map<String, Value>,
    lines: Vec<String>,
    notifies: Vec<String>,
}

impl Hub {
    pub(super) async fn plan_making(&self, input: &Value) -> Result<Plan> {
        let known = ["in", "title", "text", "status", "assignees", "due", "start"];
        let fields = Fields::of(input, &known)?;
        let target = self.find_target(fields.need("in")?).await?;
        if !target.id.starts_with("list:") {
            return Err(GateError::malformed("in must name a list"));
        }
        fields.need("title")?;
        let mut draft = self.draft(&fields, &target, None).await?;
        let mut people = Vec::new();
        for who in fields.names("assignees") {
            people.push(self.member(&who, team_of(&target)).await?);
            draft.notifies.push(who);
        }
        if !people.is_empty() {
            let line = format!("Assignees: {}", draft.notifies.join(", "));
            draft.lines.push(line);
            draft.send.insert("assignees".into(), json!(people));
        }
        draft.send.insert("notify_all".into(), false.into());
        let payload = json!({ "action": "task.create", "send": draft.send });
        Ok(Plan {
            reach: self.look_up_reach(&target).await?,
            summary: "Make a task in your name".into(),
            notifies: draft.notifies,
            ..plan("task.create", target, draft.lines.join("\n\n"), payload)
        })
    }

    pub(super) async fn plan_changing(&self, input: &Value) -> Result<Plan> {
        let known = [
            "task", "title", "text", "status", "assign", "unassign", "due", "start",
        ];
        let fields = Fields::of(input, &known)?;
        let id = check_task(fields.need("task")?)?;
        let task = self.task(id).await.map_err(or_unknown)?;
        let target = self.target_of(&task).await?;
        let mut draft = self.draft(&fields, &target, Some(&task)).await?;
        let mut people = json!({});
        for (field, side, word) in [("assign", "add", "Assign"), ("unassign", "rem", "Unassign")] {
            let mut ids = Vec::new();
            for who in fields.names(field) {
                let member = self.member(&who, team_of(&target)).await?;
                let is_there = items(&task["assignees"]).any(|user| user["id"] == member);
                if is_there == (side == "add") {
                    return Err(GateError::malformed(format!(
                        "somebody in `{field}` is assigned so already"
                    )));
                }
                ids.push(member);
            }
            if !ids.is_empty() {
                let names = fields.names(field).join(", ");
                draft.lines.push(format!("{word}: {names}"));
                draft.notifies.extend(fields.names(field));
                people[side] = json!(ids);
            }
        }
        if people != json!({}) {
            draft.send.insert("assignees".into(), people);
        }
        if draft.send.is_empty() {
            return Err(GateError::malformed("input names nothing to change"));
        }
        draft.notifies.extend(watchers(self, &task));
        let mut payload = json!({ "action": "task.update", "task": id, "send": draft.send });
        if fields.get("title").is_some() || fields.get("text").is_some() {
            payload["before"] = texts_of(&task).into();
        }
        let shows = format!("{}\n\n{}", string(&task["name"]), draft.lines.join("\n\n"));
        self.at_task(
            &task,
            "Change",
            Plan {
                notifies: draft.notifies,
                ..plan("task.update", target, shows, payload)
            },
        )
        .await
    }

    pub(super) async fn plan_comment(&self, input: &Value) -> Result<Plan> {
        let fields = Fields::of(input, &["task", "text", "reply_to"])?;
        let id = check_task(fields.need("task")?)?;
        let text = fields.need("text")?;
        check_length(text)?;
        let task = self.task(id).await.map_err(or_unknown)?;
        let target = self.target_of(&task).await?;
        let mut payload = json!({
            "action": "comment.post", "task": id,
            "send": { "comment_text": text, "notify_all": false },
        });
        let what = match fields.get("reply_to") {
            Some(comment) => {
                // Only this shows that it is a comment of that task.
                let (comments, _) = self.comments(id, 10, None).await?;
                if !comments.iter().any(|one| value_text(&one["id"]) == comment) {
                    return Err(GateError::malformed("the task has no such comment"));
                }
                payload["reply_to"] = comment.into();
                "Reply to a comment on"
            }
            None => "Comment on",
        };
        let plan = Plan {
            notifies: watchers(self, &task),
            editable: true,
            ..plan("comment.post", target, text.into(), payload)
        };
        let mut plan = self.at_task(&task, what, plan).await?;
        // Another text tells the same people.
        plan.payload["told"] = json!(plan.notifies);
        Ok(plan)
    }

    /// Adds what is the same for everything done to a task there is.
    async fn at_task(&self, task: &Value, what: &str, mut plan: Plan) -> Result<Plan> {
        if task["sharing"]["public"] == true {
            let everyone = "everyone who has the public link of the task";
            plan.notifies.push(everyone.into());
        }
        plan.notifies.sort();
        plan.notifies.dedup();
        plan.summary = format!("{what} {} in your name", string(&task["url"]));
        plan.reach = self.look_up_reach(&plan.target).await?;
        Ok(plan)
    }

    /// What a new task and one that is changed have in common.
    async fn draft(
        &self,
        fields: &Fields<'_>,
        target: &Target,
        before: Option<&Value>,
    ) -> Result<Draft> {
        let mut draft = Draft::default();
        if let Some(title) = fields.get("title") {
            draft.lines.push(title.into());
            draft.send.insert("name".into(), title.into());
        }
        if let Some(text) = fields.get("text") {
            check_length(text)?;
            draft.lines.push(match before {
                Some(_) => format!("In place of the description:\n{text}"),
                None => text.into(),
            });
            draft.send.insert("markdown_content".into(), text.into());
        }
        if let Some(status) = fields.get("status") {
            let list = self.show_list(&target.id).await?;
            let known = items(&list["statuses"]).map(|one| string(&one["status"]));
            let known: Vec<String> = known.collect();
            let Some(status) = known.iter().find(|one| one.eq_ignore_ascii_case(status)) else {
                return Err(GateError::malformed("the list has no such status"));
            };
            draft.lines.push(match before {
                Some(task) => {
                    format!("Status: {} → {status}", string(&task["status"]["status"]))
                }
                None => format!("Status: {status}"),
            });
            draft.send.insert("status".into(), status.as_str().into());
        }
        for (field, key, word) in [("due", "due_date", "Due"), ("start", "start_date", "Start")] {
            if let Some(text) = fields.get(field) {
                let (at, timed) = moment(text).ok_or_else(|| {
                    GateError::malformed(format!(
                        "{field} must be a day such as 2026-12-21, or a time with an offset"
                    ))
                })?;
                draft.lines.push(format!("{word}: {text}"));
                draft.send.insert(key.into(), at.as_millisecond().into());
                draft.send.insert(format!("{key}_time"), timed.into());
            }
        }
        Ok(draft)
    }

    pub(super) async fn carry_out(
        &self,
        target: &Target,
        payload: &Value,
        mark: &str,
    ) -> Result<Reference, Trouble> {
        let send = &payload["send"];
        let list = target.id.strip_prefix("list:").unwrap_or_default();
        if payload["action"] == "task.create" {
            check_unmoved(target, &before_sending(self.list(&target.id).await)?)?;
            let twins = self.twins_of(target, payload, Twins::since()).await;
            self.twins.note(mark, twins)?;
            let made = self
                .rest
                .send(Method::POST, &["list", list, "task"], send)
                .await?
                .body;
            if !made["id"].is_string() {
                return Err(Trouble::Unclear);
            }
            let created = time(&made["date_created"]);
            self.opened.has_added(&id_of(&made), created);
            let is_all = |there: &Value| is_unchanged(&made, there, "date_updated", VOLATILE);
            self.look_back(&made, created, is_all).await;
            return Ok(Reference {
                id: id_of(&made),
                link: link_of(&made),
            });
        }
        let id = payload["task"].as_str().unwrap_or_default();
        let left = self.opened.left(&format!("task:{id}"));
        let answer = before_sending(self.look_at(id).await)?;
        let (now, before) = (answer.now(), answer.body);
        let updated = time(&before["date_updated"]);
        let updated = match left {
            Some(left) => before_sending(self.opened.last_changed(
                &id_of(&before),
                &left,
                &state_of(&before),
                updated,
            ))?,
            None => updated,
        };
        let rest = self.apart_from(send, &before);
        check_unmoved(target, &before_sending(self.target_of(&before).await)?)?;
        if payload["action"] == "comment.post" {
            let twins = self.twins_of(target, payload, Twins::since()).await;
            self.twins.note(mark, twins)?;
            let _acting = self
                .opened
                .is_about_to_act(&id_of(&before), updated, now, &rest)?;
            let reply = payload["reply_to"].as_str();
            let path = match reply {
                Some(comment) => ["comment", comment, "reply"],
                None => ["task", id, "comment"],
            };
            let sent = self.rest.send(Method::POST, &path, send).await;
            let made = self.opened.came_to(&id_of(&before), sent)?.body;
            let said = time(&made["date"]);
            self.opened.has_added(&id_of(&before), said);
            let is_all = |there: &Value| self.apart_from(send, there) == rest;
            self.look_back(&before, said, is_all).await;
            let comment = value_text(&made["id"]);
            return match comment.is_empty() {
                true => Err(Trouble::Unclear),
                false => Ok(Reference {
                    id: format!("comment:{comment}"),
                    link: link_of(&before),
                }),
            };
        }
        if payload["before"].is_string() && payload["before"] != texts_of(&before) {
            return Err(Trouble::Refused("changed_meanwhile"));
        }
        let _acting = self
            .opened
            .is_about_to_act(&id_of(&before), updated, now, &rest)?;
        let sent = self.rest.send(Method::PUT, &["task", id], send).await;
        let after = self.opened.came_to(&id_of(&before), sent)?.body;
        let updated = time(&after["date_updated"]);
        self.opened.has_changed(&id_of(&before), updated);
        let is_all =
            |there: &Value| stands_as_wanted(send, there) && self.apart_from(send, there) == rest;
        let is_all = self.look_back(&before, updated, is_all).await;
        let moved = after["date_updated"] != before["date_updated"];
        Ok(brought_to(
            &before,
            updated.filter(|_| is_all && moved),
            mark,
        ))
    }

    /// Looks at a task Gate just did something to, at `did`, and returns whether
    /// all in it is as Gate left it.
    async fn look_back(
        &self,
        task: &Value,
        did: Option<Timestamp>,
        is_all: impl Fn(&Value) -> bool,
    ) -> bool {
        let item = id_of(task);
        let there = self.task(&string(&task["id"])).await.unwrap_or_default();
        let updated = time(&there["date_updated"]);
        match did.or(updated) {
            Some(did) if is_all(&there) => {
                self.opened.has_left(&item, did, &state_of(&there));
                true
            }
            did => {
                self.opened
                    .is_by_others(&item, updated.or(did).unwrap_or_else(Timestamp::now));
                if let Some(updated) = updated {
                    self.opened.has_left(&item, updated, &state_of(&there));
                }
                false
            }
        }
    }

    /// The state of all in a task that this does not change.
    fn apart_from(&self, send: &Value, task: &Value) -> String {
        let mut fields = VOLATILE.to_vec();
        for (sent, changed) in [
            ("name", &["name"][..]),
            (
                "markdown_content",
                &["markdown_description", "description", "text_content"],
            ),
            ("status", &["status", "date_closed", "date_done"]),
            ("due_date", &["due_date", "due_date_time"]),
            ("start_date", &["start_date", "start_date_time"]),
        ] {
            if !send[sent].is_null() {
                fields.extend(changed);
            }
        }
        let people = &send["assignees"];
        let people: Vec<&Value> = items(&people["add"]).chain(items(&people["rem"])).collect();
        let mut task = task.clone();
        if let Some(assignees) = task["assignees"].as_array_mut() {
            assignees.retain(|user| !people.contains(&&user["id"]));
        }
        // Who does something to a task can come to watch it.
        if let Some(watchers) = task["watchers"].as_array_mut() {
            watchers.retain(|user| !people.contains(&&user["id"]) && !self.is_person(user));
        }
        state_without(&task, &fields)
    }

    /// What the person has there of the kind that is sent, unless there is more
    /// than Gate looks through.
    async fn twins_of(
        &self,
        target: &Target,
        payload: &Value,
        since: Timestamp,
    ) -> Result<Option<Vec<Twin>>, Trouble> {
        let send = &payload["send"];
        if payload["action"] == "task.create" {
            let list = target.id.strip_prefix("list:").unwrap_or_default();
            let Some(team) = team_of(target) else {
                return Ok(None);
            };
            let from = since.as_millisecond().to_string();
            let query = [
                ("list_ids[]", list),
                ("date_created_gt", &from),
                ("include_closed", "true"),
            ];
            let found = self.rest.get(&["team", team, "task"], &query).await?.body;
            if items(&found["tasks"]).count() >= 100 {
                return Ok(None);
            }
            // ClickUp can write a description another way than it was given,
            // so the title has to do.
            let is_theirs = |task: &&Value| self.is_person(&task["creator"]);
            let twin = |task: &Value| {
                Some(Twin {
                    reference: Reference {
                        id: id_of(task),
                        link: link_of(task),
                    },
                    same: same_text(&task["name"], &send["name"]),
                    at: time(&task["date_created"])?,
                })
            };
            let twins = items(&found["tasks"]).filter(is_theirs).filter_map(twin);
            return Ok(Some(twins.collect()));
        }
        let id = payload["task"].as_str().unwrap_or_default();
        let task = self.task(id).await?;
        let (said, more) = match payload["reply_to"].as_str() {
            Some(comment) => {
                let path = ["comment", comment, "reply"];
                let found = self.rest.get(&path, &[]).await?.body;
                (items(&found["comments"]).cloned().collect(), false)
            }
            None => self.comments(id, 10, Some(since)).await?,
        };
        if more {
            return Ok(None);
        }
        let is_theirs = |one: &&Value| self.is_person(&one["user"]);
        let twin = |one: &Value| {
            Some(Twin {
                reference: Reference {
                    id: format!("comment:{}", value_text(&one["id"])),
                    link: link_of(&task),
                },
                same: same_text(&one["comment_text"], &send["comment_text"]),
                at: time(&one["date"])?,
            })
        };
        Ok(Some(
            said.iter().filter(is_theirs).filter_map(twin).collect(),
        ))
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
        let send = &payload["send"];
        let id = payload["task"].as_str().unwrap_or_default();
        if ["task.create", "comment.post"].contains(&payload["action"].as_str().unwrap_or_default())
        {
            let since = self.rest.get(&["user"], &[]).await?.at_the_service(since);
            let twins = self.twins_of(target, payload, since).await?;
            return Ok(self.twins.sent(mark, twins, taken, since));
        }
        let task = self.task(id).await?;
        // When it was asked for, the task stood another way. Now it stands as
        // wanted, and it hardly matters who saw to that.
        if !stands_as_wanted(send, &task) {
            return Ok(None);
        }
        let item = id_of(&task);
        let rest = self.apart_from(send, &task);
        let updated = time(&task["date_updated"]);
        // Somebody else can have changed it since.
        let updated = updated.filter(|_| self.opened.is_all_gate_did(&item, &rest));
        if let Some(updated) = updated {
            self.opened.has_changed(&item, Some(updated));
            self.opened.has_left(&item, updated, &state_of(&task));
        }
        Ok(Some(brought_to(&task, updated, mark)))
    }
}

fn stands_as_wanted(send: &Value, task: &Value) -> bool {
    let is_assigned = |id: &Value| items(&task["assignees"]).any(|user| user["id"] == *id);
    let same_day = |field: &str| {
        let day = SignedDuration::from_hours(24);
        match (time(&send[field]), time(&task[field])) {
            (None, _) => true,
            (Some(wanted), Some(there)) if send[format!("{field}_time")] == false => {
                wanted.duration_since(there).abs() < day
            }
            (wanted, there) => wanted == there,
        }
    };
    let same = |field: &str, there: &Value| send[field].is_null() || same_text(&send[field], there);
    same("name", &task["name"])
        && same("markdown_content", &task["markdown_description"])
        && same("status", &task["status"]["status"])
        && same_day("due_date")
        && same_day("start_date")
        && items(&send["assignees"]["add"]).all(is_assigned)
        && !items(&send["assignees"]["rem"]).any(is_assigned)
}

pub(super) fn reword(payload: &Value, text: &str) -> Result<Reworded> {
    check_length(text)?;
    let mut payload = payload.clone();
    payload["send"]["comment_text"] = text.into();
    Ok(Reworded {
        notifies: items(&payload["told"]).map(string).collect(),
        shows: text.into(),
        payload,
    })
}

fn team_of(target: &Target) -> Option<&str> {
    let mut all = target.within.iter();
    all.find_map(|id| id.strip_prefix("team:"))
}

/// Who is told of what happens at a task.
fn watchers(hub: &Hub, task: &Value) -> Vec<String> {
    items(&task["watchers"])
        .chain(items(&task["assignees"]))
        .filter(|user| !hub.is_person(user))
        .map(|user| string(&user["username"]))
        .collect()
}

/// A day, for which ClickUp wants some moment of it, or a moment.
fn moment(text: &str) -> Option<(Timestamp, bool)> {
    if let Ok(at) = text.parse::<Timestamp>() {
        return Some((at, true));
    }
    let day: Date = text.parse().ok()?;
    // Noon is on the same day nearly everywhere.
    let noon = day
        .at(12, 0, 0, 0)
        .to_zoned_datetime(TimeZone::system())
        .ok()?;
    (text.len() == 10).then(|| (noon.timestamp(), false))
}

/// The state a task was brought to at that time. Without one the change that
/// is seen there is not only Gate's, and is not claimed.
fn brought_to(task: &Value, updated: Option<Timestamp>, mark: &str) -> Reference {
    Reference {
        id: match updated {
            Some(_) => version_at(&id_of(task), updated),
            None => format!("{}:{mark}", id_of(task)),
        },
        link: link_of(task),
    }
}

fn link_of(task: &Value) -> Option<String> {
    task["url"].as_str().map(Into::into)
}

/// Tells whether the texts of a task are still those the person saw.
fn texts_of(task: &Value) -> String {
    fingerprint(&[&task["name"], &task["markdown_description"]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_told_from_a_time() {
        let (noon, timed) = moment("2026-12-21").unwrap();
        assert!(!timed);
        let there = noon.to_zoned_datetime(TimeZone::system());
        assert_eq!(there.date().to_string(), "2026-12-21");
        assert!(moment("2026-12-21T09:00:00+09:00").unwrap().1);
        assert_eq!(moment("tomorrow"), None);
        assert_eq!(moment("2026-12-21T09:00:00"), None);
    }
}
