//! What is read from ClickUp.

use super::places::workspace;
use super::{Hub, check_task, items, or_unknown, string, time, value_text};
use crate::error::{GateError, Result};
use crate::input::Fields;
use crate::rest::Trouble;
use crate::service::{Facts, May, Plan, Target};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// How many pages of comments are read at once.
const PAGES: usize = 4;

impl Hub {
    pub(super) async fn plan_reading(&self, action: &str, input: &Value) -> Result<Plan> {
        let known: &[&str] = match action {
            "tasks.list" => &["in", "assignee", "closed", "page"],
            "task.get" | "comments.list" => &["task"],
            _ => &[],
        };
        let fields = Fields::of(input, known)?;
        let mut target = Target {
            name: "ClickUp".into(),
            ..Target::default()
        };
        let mut payload = json!({});
        if known.contains(&"task") {
            let id = check_task(fields.need("task")?)?;
            let task = self.task(id).await.map_err(or_unknown)?;
            target = self.target_of(&task).await?;
            payload["task"] = id.into();
        }
        if action == "tasks.list" {
            if let Some(name) = fields.get("in") {
                target = self.find_target(name).await?;
            }
            let who = match fields.get("assignee") {
                Some(who) => Some(self.member(who, None).await?),
                // Without either it would be every task there is.
                None if target.id.is_empty() => Some(self.profile.user),
                None => None,
            };
            payload["assignee"] = who.map(|who| who.to_string()).into();
            payload["closed"] = fields.choice("closed", &["false", "true"])?.into();
            payload["page"] = (fields.number("page", 1)? - 1).to_string().into();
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
            shows: String::new(),
            payload,
            editable: false,
        })
    }

    pub(super) async fn carry_out_reading(&self, plan: &Plan, may: &May<'_>) -> Result<Value> {
        let id = plan.payload["task"].as_str().unwrap_or_default();
        match plan.action.as_str() {
            "places.list" => self.list_places(may).await,
            "people.list" => self.list_people(may).await,
            "tasks.list" => self.list_tasks(&plan.target, &plan.payload, may).await,
            "task.get" => self.whole_task(id, &plan.target, may).await,
            "comments.list" => self.list_comments(id, &plan.target, may).await,
            _ => Err(GateError::UnknownAction),
        }
    }

    async fn list_places(&self, may: &May<'_>) -> Result<Value> {
        let mut found = Vec::new();
        for place in &self.places_now().await?.all {
            if may(place)? {
                let kind = place.id.split(':').next();
                let kind = kind.map(|kind| if kind == "team" { "workspace" } else { kind });
                found.push(json!({ "id": place.id, "name": place.name, "kind": kind }));
            }
        }
        Ok(json!({ "places": found }))
    }

    async fn list_people(&self, may: &May<'_>) -> Result<Value> {
        let mut teams = Vec::new();
        for team in self.teams().await? {
            if may(&workspace(&team))? {
                teams.push(team);
            }
        }
        let people = teams.iter().flat_map(|team| {
            items(&team["members"]).map(|member| {
                let user = &member["user"];
                json!({
                    "id": value_text(&user["id"]), "name": user["username"],
                    "workspace": team["name"], "is_the_person": self.is_person(user),
                })
            })
        });
        Ok(json!({ "people": people.collect::<Vec<_>>() }))
    }

    async fn list_tasks(&self, target: &Target, payload: &Value, may: &May<'_>) -> Result<Value> {
        let text = |field: &str| payload[field].as_str().unwrap_or_default();
        let (kind, id) = target.id.split_once(':').unwrap_or_default();
        let mut query = vec![
            ("order_by", "updated"),
            ("subtasks", "true"),
            ("include_closed", text("closed")),
            ("page", text("page")),
        ];
        match kind {
            "list" => query.push(("list_ids[]", id)),
            "folder" => query.push(("project_ids[]", id)),
            "space" => query.push(("space_ids[]", id)),
            _ => {}
        }
        if !text("assignee").is_empty() {
            query.push(("assignees[]", text("assignee")));
        }
        let teams = match target
            .within
            .iter()
            .chain([&target.id])
            .find_map(|id| id.strip_prefix("team:"))
        {
            Some(team) => vec![team.to_owned()],
            // A list that was shared does not say whose it is.
            None => {
                let teams = self.teams().await?;
                teams.iter().map(|team| string(&team["id"])).collect()
            }
        };
        let mut found = Vec::new();
        let mut more = false;
        for team in teams {
            let page = self.rest.get(&["team", &team, "task"], &query).await?.body;
            let mut count = 0;
            let mut lists = BTreeMap::new();
            for task in items(&page["tasks"]) {
                count += 1;
                let target = self.target_among(task, &mut lists).await?;
                if may(&target)? {
                    found.push(self.brief(task, &target));
                }
            }
            more |= count >= 100;
        }
        Ok(json!({ "tasks": found, "more": more }))
    }

    async fn whole_task(&self, id: &str, planned: &Target, may: &May<'_>) -> Result<Value> {
        let task = self.task(id).await?;
        let target = self.unmoved(&task, planned, may).await?;
        let mut shown = self.brief(&task, &target);
        shown["text"] = task["markdown_description"].clone();
        shown["creator"] = task["creator"]["username"].clone();
        let list = self.show_list(&target.id).await?;
        // What `status` of the task can be set to.
        shown["statuses"] = items(&list["statuses"])
            .map(|one| one["status"].clone())
            .collect();
        if let Some(parent) = task["parent"].as_str() {
            // A task can lie below one of a list that is kept back.
            let parent = match self.task(parent).await {
                Ok(task) => may(&self.target_of(&task).await?)?.then_some(parent),
                Err(Trouble::Refused(_)) => None,
                Err(trouble) => return Err(trouble.into()),
            };
            shown["parent"] = parent.into();
        }
        Ok(json!({ "task": shown }))
    }

    /// A task can be moved between planning and reading, to where a rule
    /// keeps it back.
    async fn unmoved(&self, task: &Value, planned: &Target, may: &May<'_>) -> Result<Target> {
        let target = self.target_of(task).await?;
        let same = (&target.id, &target.within) == (&planned.id, &planned.within);
        match same && may(&target)? {
            true => Ok(target),
            false => Err(GateError::UnknownTarget),
        }
    }

    async fn list_comments(&self, id: &str, planned: &Target, may: &May<'_>) -> Result<Value> {
        let (comments, more) = self.comments(id, PAGES, None).await?;
        let mut found = Vec::new();
        for comment in comments.iter().rev() {
            found.push(self.said(comment));
            for reply in self.replies(comment).await? {
                let mut said = self.said(&reply);
                said["reply_to"] = value_text(&comment["id"]).into();
                found.push(said);
            }
        }
        self.unmoved(&self.task(id).await?, planned, may).await?;
        Ok(json!({ "comments": found, "more": more }))
    }

    fn said(&self, comment: &Value) -> Value {
        json!({
            "id": value_text(&comment["id"]), "at": time(&comment["date"]),
            "user": comment["user"]["username"], "is_the_person": self.is_person(&comment["user"]),
            "text": comment["comment_text"], "resolved": comment["resolved"],
        })
    }

    fn brief(&self, task: &Value, target: &Target) -> Value {
        let mut shown = json!(self.item(task));
        // The bare one is what an action takes.
        shown["id"] = task["id"].clone();
        shown["in"] = json!({ "id": target.id, "name": target.name });
        shown["priority"] = task["priority"]["priority"].clone();
        shown["start"] = json!(time(&task["start_date"]));
        shown["created"] = json!(time(&task["date_created"]));
        shown["updated"] = json!(time(&task["date_updated"]));
        shown
    }

    /// The number of a member, named by it, by their name or as `me`.
    pub(super) async fn member(&self, who: &str, team: Option<&str>) -> Result<i64> {
        if who == "me" {
            return Ok(self.profile.user);
        }
        let teams = self.teams().await?;
        let teams = teams
            .iter()
            .filter(|one| team.is_none_or(|team| one["id"] == team));
        let mut found: Vec<i64> = teams
            .flat_map(|team| items(&team["members"]))
            .map(|member| &member["user"])
            .filter(|user| value_text(&user["id"]) == who || user["username"] == who)
            .filter_map(|user| user["id"].as_i64())
            .collect();
        found.sort_unstable();
        found.dedup();
        match found[..] {
            [id] => Ok(id),
            _ => Err(GateError::malformed(
                "nobody in the workspace has this name or ID, or more than one",
            )),
        }
    }
}
