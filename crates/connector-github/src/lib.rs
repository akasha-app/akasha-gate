//! GitHub, with a token of the person's own: what Gate does there is done in
//! their name.
//!
//! Not tried against GitHub. Its documentation leaves open whether what the
//! person does themselves comes up in their notifications, whether a label
//! moves the time an issue was last updated, and whether one can be closed
//! without its `updated_at` being its `closed_at`. Nothing here relies on
//! either answer.

mod doing;
mod news;
mod reading;

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::input::schema;
use akasha_gate_connector::polling::{self, Opened};
use akasha_gate_connector::rest::{Answer, Rest, Trouble};
use akasha_gate_connector::service::{
    ActsAs, Assignee, Caller, Connector, Ear, Item, Keys, Memory, Plan, Reach, Reference, Sent,
    Service, Side, SignedIn, Target, Task, Tool,
};
use akasha_gate_connector::twins::Twins;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// How many a page holds at most.
const PAGE: &str = "100";

pub struct GitHub {
    api: String,
    pace: Duration,
}

impl Default for GitHub {
    fn default() -> Self {
        Self {
            api: "https://api.github.com".into(),
            pace: Duration::from_secs(60),
        }
    }
}

impl GitHub {
    /// A stand-in for GitHub. Nothing in the command leads here: whoever could
    /// change the address would be given the token.
    #[doc(hidden)]
    pub fn at(api: String, pace: Duration) -> Self {
        Self { api, pace }
    }

    fn rest(&self, keys: &Keys) -> Result<Rest> {
        Rest::new(
            &self.api,
            &[
                ("authorization", &format!("Bearer {}", keys.get("token"))),
                ("accept", "application/vnd.github+json"),
                ("x-github-api-version", "2026-03-10"),
            ],
        )
    }
}

/// What Gate knows about the account from signing in.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Profile {
    user: u64,
    login: String,
}

impl Connector for GitHub {
    fn kind(&self) -> &'static str {
        "github"
    }

    fn keys(&self) -> &'static [&'static str] {
        &["token"]
    }

    fn reading(&self) -> &'static str {
        "issue.get"
    }

    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>> {
        Box::pin(async move {
            if !person.is_empty() {
                return Err(GateError::malformed(
                    "leave person out: the token says who you are",
                ));
            }
            // GitHub shows notifications to no other kind of token.
            if !keys.get("token").starts_with("ghp_") {
                return Err(GateError::malformed(
                    "the token must be a personal access token (classic), which begins with ghp_",
                ));
            }
            let rest = self.rest(keys)?;
            let user = rest.get(&["user"], &[]).await?;
            let granted = user.header("x-oauth-scopes").unwrap_or_default();
            if !granted.split(',').any(|scope| scope.trim() == "repo") {
                return Err(GateError::MissingPermission("repo".into()));
            }
            rest.get(&["notifications"], &[("per_page", "1")]).await?;
            let (Some(id), Some(login)) = (user.body["id"].as_u64(), user.body["login"].as_str())
            else {
                return Err(GateError::refused("incomplete_answer"));
            };
            Ok(SignedIn {
                identity: id.to_string(),
                shows: json!({ "person": { "id": id.to_string(), "name": login } }),
                position: None,
                profile: json!(Profile {
                    user: id,
                    login: login.into(),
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
    /// The notices opened already.
    opened: Opened,
    twins: Twins,
}

/// A repository as GitHub describes it.
struct Repo {
    target: Target,
    /// Whether the person may label and assign.
    push: bool,
    kind: &'static str,
    private: bool,
}

impl Repo {
    fn of(shown: &Value) -> Result<Self> {
        let (Some(id), Some(name), Some(owner)) = (
            shown["id"].as_u64(),
            shown["full_name"].as_str(),
            shown["owner"]["id"].as_u64(),
        ) else {
            return Err(GateError::refused("incomplete_answer"));
        };
        let private = shown["private"] != false;
        Ok(Self {
            target: Target {
                id: format!("repo:{id}"),
                name: name.into(),
                within: vec![format!("owner:{owner}")],
                ..Target::default()
            },
            push: shown["permissions"]["push"] == true,
            kind: match shown["visibility"].as_str() {
                _ if !private => "public repository, open to everyone on the internet",
                Some("internal") => "internal repository, open to everyone in the enterprise",
                _ => "private repository",
            },
            private,
        })
    }
}

/// `owner/name`, in its two parts.
fn parts(name: &str) -> Result<[&str; 2]> {
    let plain = |part: &str| {
        !part.is_empty()
            && !part.bytes().all(|byte| byte == b'.')
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    };
    match name.split_once('/') {
        Some((owner, name)) if plain(owner) && plain(name) => Ok([owner, name]),
        _ => Err(GateError::UnknownTarget),
    }
}

/// What GitHub does not show is no target. It says the same about what is not
/// there and what the token may not see.
fn or_unknown(trouble: Trouble) -> GateError {
    match trouble {
        Trouble::Refused("not_found" | "gone" | "moved") => GateError::UnknownTarget,
        trouble => trouble.into(),
    }
}

/// The address of the next page.
fn next_page(answer: &Answer) -> Option<String> {
    let links = answer.header("link")?;
    links.split(',').find_map(|link| {
        let (address, rest) = link.trim().strip_prefix('<')?.split_once('>')?;
        rest.contains("rel=\"next\"").then(|| address.to_owned())
    })
}

fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().into()
}

fn time(value: &Value) -> Option<Timestamp> {
    value.as_str()?.parse().ok()
}

fn is_pull(issue: &Value) -> bool {
    issue["pull_request"].is_object()
}

impl Hub {
    async fn repo(&self, name: &str) -> Result<Repo> {
        let [owner, name] = parts(name)?;
        let found = self.rest.get(&["repos", owner, name], &[]).await;
        Repo::of(&found.map_err(or_unknown)?.body)
    }

    async fn find_target(&self, name: &str) -> Result<Target> {
        if name.contains('/') {
            return Ok(self.repo(name).await?.target);
        }
        parts(&format!("{name}/x"))?;
        let found = self.rest.get(&["users", name], &[]).await;
        let found = found.map_err(or_unknown)?.body;
        match (found["id"].as_u64(), found["login"].as_str()) {
            (Some(id), Some(login)) => Ok(Target {
                id: format!("owner:{id}"),
                name: login.into(),
                ..Target::default()
            }),
            _ => Err(GateError::UnknownTarget),
        }
    }

    async fn issue(&self, repo: &str, number: &str) -> Result<Value> {
        let [owner, name] = parts(repo)?;
        let path = ["repos", owner, name, "issues", number];
        let found = self.rest.get(&path, &[]).await.map_err(or_unknown)?;
        Ok(found.body)
    }

    /// The items of a list from its first page on, and whether there are more
    /// than `most` pages hold.
    async fn list(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
        most: usize,
    ) -> Result<(Vec<Value>, bool), Trouble> {
        let mut answer = self.rest.get(path, query).await?;
        let mut found = Vec::new();
        for page in 1.. {
            let next = next_page(&answer);
            match answer.body {
                Value::Array(items) => found.extend(items),
                _ => return Err(Trouble::Unclear),
            }
            let Some(next) = next else { break };
            if page >= most {
                return Ok((found, true));
            }
            answer = self.rest.follow(&next).await?;
        }
        Ok((found, false))
    }

    async fn look_up_reach(&self, repo: &Repo) -> Result<Option<Reach>> {
        let mut reach = Reach {
            kind: repo.kind.into(),
            public: !repo.private,
            ..Reach::default()
        };
        if !repo.private {
            return Ok(Some(reach));
        }
        let [owner, name] = parts(&repo.target.name)?;
        let path = ["repos", owner, name, "collaborators"];
        let who = async |affiliation| {
            let query = [("per_page", PAGE), ("affiliation", affiliation)];
            match self.list(&path, &query, 20).await {
                Ok((people, false)) => Ok(Some(people)),
                // Only who may write there sees who else does.
                Ok(_) | Err(Trouble::Refused(_)) => Ok(None),
                Err(trouble) => Err(GateError::from(trouble)),
            }
        };
        let (Some(all), Some(outside)) = (who("all").await?, who("outside").await?) else {
            return Ok(None);
        };
        for user in all.iter().filter(|user| !self.is_person(user)) {
            reach.people += 1;
            if outside.iter().any(|one| one["id"] == user["id"]) {
                reach.outside += 1;
            }
            reach.members.push(string(&user["login"]));
        }
        Ok(Some(reach))
    }

    fn is_person(&self, user: &Value) -> bool {
        user["id"].as_u64() == Some(self.profile.user)
    }

    /// Whose account did something, unless it was a program.
    fn who(&self, user: &Value, thing: &Value) -> Option<Side> {
        match user["type"].as_str() {
            Some("User") if thing["performed_via_github_app"].is_object() => None,
            Some("User") if self.is_person(user) => Some(Side::Person),
            Some("User") => Some(Side::Other),
            _ => None,
        }
    }

    fn item(&self, repo: &str, issue: &Value) -> Item {
        let merged = issue["pull_request"]["merged_at"].is_string();
        let state = match issue["state"].as_str() {
            _ if merged => "merged",
            Some(state) => state,
            None => "",
        };
        Item {
            id: id_of(issue),
            kind: match is_pull(issue) {
                true => "pull_request".into(),
                false => "issue".into(),
            },
            name: Some(format!("{repo}#{}", issue["number"])),
            title: string(&issue["title"]),
            state: (!state.is_empty()).then(|| state.into()),
            closed: Some(issue["state"] == "closed"),
            assignees: issue["assignees"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|user| Assignee {
                    id: user["id"].to_string(),
                    name: string(&user["login"]),
                    is_the_person: self.is_person(user),
                })
                .collect(),
            due: None,
            link: issue["html_url"].as_str().map(Into::into),
        }
    }
}

/// Names an issue or pull request within the account. The number GitHub gives
/// a pull request as such is another one.
fn id_of(issue: &Value) -> String {
    format!("issue:{}", issue["id"])
}

/// Names the state an issue was brought to.
fn version_of(issue: &Value) -> String {
    version_at(&id_of(issue), time(&issue["updated_at"]))
}

fn version_at(item: &str, updated: Option<Timestamp>) -> String {
    format!("{item}@{}", updated.unwrap_or_default())
}

/// Names the closing of an issue, which stays what it was whatever is done to
/// the issue later.
fn closing_of(issue: &Value) -> String {
    format!("{}:closed@{}", id_of(issue), string(&issue["closed_at"]))
}

const ACTIONS: &[(&str, bool)] = &[
    ("issue.create", false),
    ("issue.update", false),
    ("issue.close", false),
    ("issue.reopen", false),
    ("comment.post", false),
    ("labels.add", false),
    ("labels.remove", false),
    ("assignees.add", false),
    ("assignees.remove", false),
    ("notifications.list", true),
    ("repositories.list", true),
    ("issues.list", true),
    ("issues.search", true),
    ("issue.get", true),
    ("pull.get", true),
    ("comments.list", true),
];

/// What the input of an action can hold.
fn fields(action: &str) -> &'static [&'static str] {
    match action {
        "issue.create" => &["in", "title", "text", "labels", "assignees"],
        "issue.update" => &["in", "number", "title", "text"],
        "issue.close" => &["in", "number", "reason"],
        "comment.post" => &["in", "number", "text"],
        "labels.add" => &["in", "number", "labels"],
        "labels.remove" => &["in", "number", "label"],
        "assignees.add" | "assignees.remove" => &["in", "number", "assignees"],
        "notifications.list" => &["unread"],
        "repositories.list" => &["page"],
        "issues.list" => &["in", "state", "assignee", "labels", "page"],
        "issues.search" => &["in", "query", "kind", "page"],
        "comments.list" => &["in", "number", "since"],
        _ => &["in", "number"],
    }
}

fn schema_of(action: &str) -> Value {
    let fields = fields(action);
    let mut needed: Vec<&str> = ["in", "number"]
        .into_iter()
        .filter(|field| fields.contains(field))
        .collect();
    match action {
        "issues.list" => needed.clear(),
        "issues.search" => needed = vec!["query"],
        "issue.create" => needed.push("title"),
        "comment.post" => needed.push("text"),
        "labels.add" => needed.push("labels"),
        "labels.remove" => needed.push("label"),
        "assignees.add" | "assignees.remove" => needed.push("assignees"),
        _ => {}
    }
    schema(fields, &needed)
}

impl Service for Hub {
    fn tools(&self) -> Vec<Tool> {
        ACTIONS
            .iter()
            .map(|(name, reads)| Tool::new(*name, *reads, schema_of(name)))
            .collect()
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
            match ACTIONS.iter().find(|(name, _)| *name == action) {
                Some((_, true)) => self.plan_reading(action, input).await,
                Some((_, false)) => self.plan_doing(action, input).await,
                None => Err(GateError::UnknownAction),
            }
        })
    }

    fn read<'a>(&'a self, plan: &'a Plan) -> Task<'a, Result<Value>> {
        Box::pin(self.carry_out_reading(plan))
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
    ) -> Task<'a, Sent> {
        Box::pin(async move { self.carry_out(target, payload, mark).await })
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

/// The targets of repositories that were looked up for one answer.
#[derive(Default)]
struct Known(BTreeMap<String, Option<Target>>);

impl Known {
    /// The target of the repository an item names by its address.
    async fn readable(&mut self, hub: &Hub, address: &Value) -> Result<Option<Target>> {
        let path = address.as_str().and_then(|one| hub.rest.path_of(one));
        let Some([_, owner, name]) = path.as_deref() else {
            return Ok(None);
        };
        let name = format!("{owner}/{name}");
        if let Some(known) = self.0.get(&name) {
            return Ok(known.clone());
        }
        let target = match hub.repo(&name).await {
            Ok(repo) => Some(repo.target),
            Err(GateError::ServiceUnreachable) => return Err(GateError::ServiceUnreachable),
            Err(_) => None,
        };
        self.0.insert(name, target.clone());
        Ok(target)
    }
}
