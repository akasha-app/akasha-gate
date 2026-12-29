//! ClickUp, with a token of the person's own: what Gate does there is done in
//! their name.
//!
//! Not tried against ClickUp. Its documentation leaves open whether a comment
//! moves the time a task was last updated. Where it does not, a comment
//! arrives only once something else changes at its task. Nothing tells when
//! somebody last replied to a comment, so only the latest threads are looked
//! into. How a workspace names the role of a guest is not in it either: without
//! that, `reach` stays unknown. Nor does it tell whether something but the time
//! moves in a task that nobody changes, or whether the description comes back
//! as it was given. If so, some of what Gate did arrives without its mark.

mod doing;
mod news;
mod places;
mod reading;

use crate::error::{GateError, Result};
use crate::polling::{self, Opened, state_without};
use crate::rest::{Answer, Rest, Trouble};
use crate::service::{
    ActsAs, Assignee, Caller, Connector, Ear, Item, Keys, May, Memory, Plan, Reach, Reference,
    Reworded, Sent, Service, SignedIn, Target, Task, Who,
};
use crate::twins::Twins;
use jiff::Timestamp;
use places::Places;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct ClickUp {
    api: String,
    pace: Duration,
}

impl Default for ClickUp {
    fn default() -> Self {
        Self {
            api: "https://api.clickup.com/api/v2".into(),
            pace: Duration::from_secs(60),
        }
    }
}

impl ClickUp {
    /// A stand-in for ClickUp. Nothing in the command leads here: whoever
    /// could change the address would be given the token.
    #[doc(hidden)]
    pub fn at(api: String, pace: Duration) -> Self {
        Self { api, pace }
    }

    fn rest(&self, keys: &Keys) -> Result<Rest> {
        Rest::new(&self.api, &[("authorization", keys.get("token"))])
    }
}

/// What Gate knows about the account from signing in.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Profile {
    user: i64,
    name: String,
}

impl Connector for ClickUp {
    fn kind(&self) -> &'static str {
        "clickup"
    }

    fn keys(&self) -> &'static [&'static str] {
        &["token"]
    }

    fn reading(&self) -> &'static str {
        "task.get"
    }

    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>> {
        Box::pin(async move {
            if !person.is_empty() {
                return Err(GateError::malformed(
                    "leave person out: the token says who you are",
                ));
            }
            if !keys.get("token").starts_with("pk_") {
                return Err(GateError::malformed(
                    "the token must be a personal API token, which begins with pk_",
                ));
            }
            let rest = self.rest(keys)?;
            let user = rest.get(&["user"], &[]).await?.body;
            let teams = rest.get(&["team"], &[]).await?.body;
            let (Some(id), Some(name)) = (
                user["user"]["id"].as_i64(),
                user["user"]["username"].as_str(),
            ) else {
                return Err(GateError::refused("incomplete_answer"));
            };
            let teams = teams["teams"].as_array().into_iter().flatten();
            let teams: Value = teams.map(|team| team["name"].clone()).collect();
            Ok(SignedIn {
                identity: id.to_string(),
                shows: json!({ "user": name, "workspaces": teams }),
                profile: json!(Profile {
                    user: id,
                    name: name.into(),
                }),
            })
        })
    }

    fn open(
        &self,
        account: &str,
        profile: &Value,
        keys: Keys,
        memory: Arc<dyn Memory>,
    ) -> Result<Arc<dyn Service>> {
        Ok(Arc::new(Hub {
            account: account.into(),
            profile: serde_json::from_value(profile.clone())
                .map_err(|_| GateError::Storage("unreadable profile".into()))?,
            rest: self.rest(&keys)?,
            pace: self.pace,
            places: Mutex::default(),
            opened: Opened::with(memory),
            twins: Twins::default(),
        }))
    }
}

struct Hub {
    account: String,
    profile: Profile,
    rest: Rest,
    pace: Duration,
    /// The workspaces, spaces, folders and lists as last looked up.
    places: Mutex<Option<Arc<Places>>>,
    opened: Opened,
    twins: Twins,
}

/// What ClickUp does not show is no target.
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

/// ClickUp writes times as milliseconds, as a number or as a text.
fn time(value: &Value) -> Option<Timestamp> {
    let at = value.as_i64().or_else(|| value.as_str()?.parse().ok())?;
    Timestamp::from_millisecond(at).ok()
}

fn id_of(task: &Value) -> String {
    format!("task:{}", string(&task["id"]))
}

/// Names the state a task was brought to.
fn version_of(task: &Value) -> String {
    version_at(&id_of(task), time(&task["date_updated"]))
}

fn version_at(item: &str, updated: Option<Timestamp>) -> String {
    format!("{item}@{}", updated.map_or(0, Timestamp::as_millisecond))
}

/// What a task holds. Everything counts but what ClickUp moves by itself, so
/// that a field nobody thought of is news rather than passed over.
fn state_of(task: &Value) -> String {
    state_without(task, VOLATILE)
}

const VOLATILE: &[&str] = &["date_updated"];

/// Task ids are letters and digits.
fn check_task(id: &str) -> Result<&str> {
    match !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        true => Ok(id),
        false => Err(GateError::malformed(
            "task must be the ID of a task, such as 86abc1x2z",
        )),
    }
}

impl Hub {
    fn is_person(&self, user: &Value) -> bool {
        user["id"].as_i64() == Some(self.profile.user)
    }

    /// Whose account did something. Those of programs have no number above
    /// zero.
    fn who(&self, user: &Value) -> Option<Who> {
        match user["id"].as_i64() {
            Some(id) if id == self.profile.user => Some(Who::Person),
            Some(id) if id > 0 => Some(Who::Other),
            _ => None,
        }
    }

    async fn task(&self, id: &str) -> Result<Value, Trouble> {
        Ok(self.look_at(id).await?.body)
    }

    async fn look_at(&self, id: &str) -> Result<Answer, Trouble> {
        let query = [("include_markdown_description", "true")];
        self.rest.get(&["task", id], &query).await
    }

    fn item(&self, task: &Value) -> Item {
        let kind = task["status"]["type"].as_str();
        Item {
            id: id_of(task),
            kind: "task".into(),
            name: task["custom_id"].as_str().map(Into::into),
            title: string(&task["name"]),
            state: task["status"]["status"].as_str().map(Into::into),
            closed: kind.map(|kind| ["closed", "done"].contains(&kind)),
            assignees: items(&task["assignees"])
                .map(|user| Assignee {
                    id: user["id"].to_string(),
                    name: string(&user["username"]),
                    is_the_person: self.is_person(user),
                })
                .collect(),
            due: time(&task["due_date"]),
            link: task["url"].as_str().map(Into::into),
        }
    }

    /// The comments of a task, newest first, back to `until` or as many pages
    /// as asked for, and whether there are more.
    async fn comments(
        &self,
        task: &str,
        pages: usize,
        until: Option<Timestamp>,
    ) -> Result<(Vec<Value>, bool), Trouble> {
        let mut found: Vec<Value> = Vec::new();
        for _ in 0..pages {
            let last = found.last();
            let after = last.map(|last| (value_text(&last["date"]), value_text(&last["id"])));
            let query: Vec<(&str, &str)> = match &after {
                Some((at, id)) => vec![("start", at), ("start_id", id)],
                None => Vec::new(),
            };
            let page = self
                .rest
                .get(&["task", task, "comment"], &query)
                .await?
                .body;
            let before = found.len();
            for comment in items(&page["comments"]) {
                if !found.iter().any(|known| known["id"] == comment["id"]) {
                    found.push(comment.clone());
                }
            }
            let oldest = found.last().and_then(|last| time(&last["date"]));
            if found.len() == before
                || items(&page["comments"]).count() < COMMENTS_A_PAGE
                || until.is_some_and(|until| oldest.is_some_and(|oldest| oldest < until))
            {
                return Ok((found, false));
            }
        }
        Ok((found, true))
    }

    async fn replies(&self, comment: &Value) -> Result<Vec<Value>, Trouble> {
        let answered = value_text(&comment["reply_count"]);
        if answered.is_empty() || answered == "0" {
            return Ok(Vec::new());
        }
        let id = value_text(&comment["id"]);
        let found = self.rest.get(&["comment", &id, "reply"], &[]).await?.body;
        Ok(items(&found["comments"]).cloned().collect())
    }
}

const COMMENTS_A_PAGE: usize = 25;

/// A number or a text as a text.
fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        value => value.to_string(),
    }
}

const ACTIONS: &[(&str, bool)] = &[
    ("task.create", false),
    ("task.update", false),
    ("comment.post", false),
    ("places.list", true),
    ("people.list", true),
    ("tasks.list", true),
    ("task.get", true),
    ("comments.list", true),
];

impl Service for Hub {
    fn actions(&self) -> &'static [(&'static str, bool)] {
        ACTIONS
    }

    fn acts_as(&self) -> ActsAs {
        ActsAs::Person
    }

    fn target<'a>(&'a self, name: &'a str) -> Task<'a, Result<Target>> {
        Box::pin(self.find_target(name))
    }

    fn plan<'a>(
        &'a self,
        action: &'a str,
        input: &'a Value,
        _caller: &'a Caller,
    ) -> Task<'a, Result<Plan>> {
        Box::pin(async move {
            match action {
                "task.create" => self.plan_making(input).await,
                "task.update" => self.plan_changing(input).await,
                "comment.post" => self.plan_comment(input).await,
                _ => self.plan_reading(action, input).await,
            }
        })
    }

    fn reach<'a>(&'a self, target: &'a Target) -> Task<'a, Result<Option<Reach>>> {
        Box::pin(self.look_up_reach(target))
    }

    fn read<'a>(&'a self, plan: &'a Plan, may: &'a May<'a>) -> Task<'a, Result<Value>> {
        Box::pin(self.carry_out_reading(plan, may))
    }

    fn reword<'a>(
        &'a self,
        _target: &'a Target,
        payload: &'a Value,
        text: &'a str,
    ) -> Task<'a, Result<Reworded>> {
        Box::pin(async move { doing::reword(payload, text) })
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
