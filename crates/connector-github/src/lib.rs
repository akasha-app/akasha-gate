//! GitHub, with a token of the person's own: what Gate does there is done in
//! their name.
//!
//! It is done and read with the tools of GitHub's own MCP server. What is new,
//! and what a call is about, is asked over REST.
//!
//! Tried by hand against GitHub on 2026-12-30, in a private repository of an
//! organization and with an OAuth app whose tokens end. This was seen: the
//! hosted server takes a token of such an app, and that token reads
//! notifications. The tools look as in [`tools`], except for
//! `create_pull_request_with_copilot`, `get_copilot_job_status`,
//! `run_secret_scanning` and `ui_get`, which are not known there. An issue was
//! made, commented on, renamed and closed; a new issue is answered with its
//! link in `url`, a comment with its link in `html_url`. What GitHub refuses
//! stands in the text of an error with its status.
//!
//! Not tried against GitHub, and relied on as its documentation and the source
//! of the server have it: that what a tool made is named by the id REST gives
//! it, that a pull request is answered as a comment is, and that a token that
//! ends is renewed as [`access`] does it. `docs/try-github.md` tries the first
//! and the last.
//!
//! Nothing about the boards of GitHub Projects was tried either.
//! `docs/try-github.md` tries them.
//!
//! Nothing here relies on what is still open: whether what the person does
//! themselves comes up in their notifications (within two minutes of making an
//! issue nothing did), whether a label moves the time an issue was last
//! updated, and whether one can be closed without its `updated_at` being its
//! `closed_at`.

mod access;
mod boards;
mod calling;
mod news;
mod setup;
mod tools;

use access::{Access, Held, SCOPES, has_any};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::polling::{self, Opened};
use akasha_gate_connector::renewing::ENDED;
use akasha_gate_connector::rest::{Answer, Rest, Trouble};
use akasha_gate_connector::service::{
    ActsAs, Assignee, Caller, Connector, Ear, Guide, Item, Keys, Memory, Plan, Reach, Reference,
    Sent, Service, Side, SignedIn, Target, Task, Tool,
};
use akasha_gate_connector::twins::Twins;
use akasha_gate_connector_mcp::{Line, Server};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How many a page holds at most.
const PAGE: &str = "100";
/// How many looks at the news there are to one at the tools.
const LOOKS: u32 = 60;

#[derive(Clone)]
pub struct GitHub {
    api: String,
    /// Where the person signs in.
    web: String,
    mcp: String,
    pace: Duration,
}

impl Default for GitHub {
    fn default() -> Self {
        Self {
            api: "https://api.github.com".into(),
            web: "https://github.com".into(),
            mcp: "https://api.githubcopilot.com/mcp/".into(),
            pace: Duration::from_secs(60),
        }
    }
}

impl GitHub {
    /// A stand-in for GitHub. Nothing in the command leads here: whoever could
    /// change the address would be given the token.
    #[doc(hidden)]
    pub fn at(api: String, pace: Duration) -> Self {
        Self {
            web: api.clone(),
            mcp: format!("{api}/mcp/"),
            api,
            pace,
        }
    }

    fn rest(&self, token: &str) -> Result<Rest> {
        Rest::new(&self.api, &headers(&format!("Bearer {token}")))
    }

    fn server(&self, token: &str) -> Result<Server> {
        let key = format!("Bearer {token}");
        // They take the place of the default toolsets, which come first here.
        let toolsets = (
            "x-mcp-toolsets",
            "context,repos,issues,pull_requests,users,copilot,projects",
        );
        Server::new(&self.mcp, &[("authorization", &key), toolsets])
    }

    /// Where tokens are given out.
    fn trade(&self) -> Result<Rest> {
        Rest::new(&self.web, &[("accept", "application/json")])
    }
}

fn headers(authorization: &str) -> [(&'static str, &str); 3] {
    [
        ("authorization", authorization),
        ("accept", "application/vnd.github+json"),
        ("x-github-api-version", "2026-03-10"),
    ]
}

/// What Gate knows about the account from signing in.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Profile {
    user: u64,
    login: String,
    /// The tools there were then.
    #[serde(default)]
    tools: Vec<Tool>,
    /// What the token could do then.
    #[serde(default)]
    scopes: Option<String>,
}

impl Connector for GitHub {
    fn kind(&self) -> &'static str {
        "github"
    }

    fn keys(&self) -> &'static [&'static str] {
        &["token"]
    }

    fn reading(&self) -> Option<&'static str> {
        Some("issue_read")
    }

    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>> {
        Box::pin(async move {
            if !person.is_empty() {
                return Err(GateError::malformed(
                    "leave person out: the token says who you are",
                ));
            }
            // GitHub shows notifications to no other kind of token.
            let token = Held::of(keys)?.token;
            if !["ghp_", "gho_"].iter().any(|kind| token.starts_with(kind)) {
                return Err(GateError::malformed(
                    "the token must be a personal access token (classic), which begins with \
                     ghp_, or one of an OAuth app, which begins with gho_",
                ));
            }
            let rest = self.rest(&token)?;
            let user = rest.get(&["user"], &[]).await?;
            let granted = user.header(SCOPES).unwrap_or_default().to_owned();
            if !has_any(&granted, &["repo"]) {
                return Err(GateError::MissingPermission("repo".into()));
            }
            rest.get(&["notifications"], &[("per_page", "1")]).await?;
            let (Some(id), Some(login)) = (user.body["id"].as_u64(), user.body["login"].as_str())
            else {
                return Err(GateError::refused("incomplete_answer"));
            };
            let server = self.server(&token)?;
            let listed = async { server.open().await?.tools().await };
            let tools = listed.await.map_err(|trouble: Trouble| match trouble {
                Trouble::Refused(why) => GateError::refused(&format!("mcp_{why}")),
                trouble => trouble.into(),
            })?;
            Ok(SignedIn {
                identity: id.to_string(),
                shows: json!({ "person": { "id": id.to_string(), "name": login } }),
                position: None,
                profile: json!(Profile {
                    user: id,
                    login: login.into(),
                    tools,
                    scopes: Some(granted),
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
        let mut profile: Profile = serde_json::from_value(profile.clone())
            .map_err(|_| GateError::Storage("unreadable profile".into()))?;
        Ok(Arc::new(Hub {
            account: account.into(),
            tools: Mutex::new(std::mem::take(&mut profile.tools)),
            access: Access::open(self, &keys, profile.scopes.take(), Arc::clone(&memory))?,
            profile,
            pace: self.pace,
            opened: Opened::with(memory),
            twins: Twins::default(),
        }))
    }

    fn guide(&self) -> Option<&dyn Guide> {
        Some(self)
    }
}

struct Hub {
    account: String,
    profile: Profile,
    /// Those the server listed last.
    tools: Mutex<Vec<Tool>>,
    access: Access,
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

/// An id as GitHub counts what is there.
fn digits(id: &str) -> Result<&str> {
    match !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) {
        true => Ok(id),
        false => Err(GateError::UnknownTarget),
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
    fn known_tools(&self) -> Vec<Tool> {
        let tools = self.tools.lock().unwrap_or_else(PoisonError::into_inner);
        tools.clone()
    }

    /// Opens a line to the server, and takes the tools it has now for those
    /// there are. A call has to be made on it: the protocol wants to know them.
    /// They come with it, since another line can change what is kept meanwhile.
    async fn open_line(&self) -> Result<(Line, Vec<Tool>), Trouble> {
        let (line, tools) = self.access.line().await?;
        *self.tools.lock().unwrap_or_else(PoisonError::into_inner) = tools.clone();
        Ok((line, tools))
    }

    /// Asks from time to time which tools there are.
    async fn follow_tools(&self) {
        loop {
            let wait = match self.open_line().await {
                Ok(_) => self.pace * LOOKS,
                Err(_) => self.pace,
            };
            tokio::time::sleep(wait).await;
        }
    }

    async fn repo(&self, name: &str) -> Result<Repo> {
        let [owner, name] = parts(name)?;
        let found = self.access.get(&["repos", owner, name], &[]).await;
        Repo::of(&found.map_err(or_unknown)?.body)
    }

    async fn repo_by_id(&self, id: &str) -> Result<Repo> {
        let found = self.access.get(&["repositories", digits(id)?], &[]).await;
        Repo::of(&found.map_err(or_unknown)?.body)
    }

    async fn find_target(&self, name: &str) -> Result<Target> {
        // No name has a colon.
        match name.split_once(':') {
            Some(("project", id)) => return Ok(self.board_by_id(id).await?.target),
            Some(("repo", id)) => return Ok(self.repo_by_id(id).await?.target),
            Some(("owner", id)) => return self.owner(&["user", digits(id)?]).await,
            _ => {}
        }
        if let ["users" | "orgs", owner, "projects", number] =
            name.split('/').collect::<Vec<_>>()[..]
        {
            return Ok(self.board(owner, number).await?.target);
        }
        if name.contains('/') {
            return Ok(self.repo(name).await?.target);
        }
        parts(&format!("{name}/x"))?;
        self.owner(&["users", name]).await
    }

    async fn owner(&self, path: &[&str]) -> Result<Target> {
        let found = self.access.get(path, &[]).await;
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
        let found = self.access.get(&path, &[]).await.map_err(or_unknown)?;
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
        let mut answer = self.access.get(path, query).await?;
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
            answer = self.access.follow(&next).await?;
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

impl Service for Hub {
    fn tools(&self) -> Vec<Tool> {
        let mut tools = self.known_tools();
        for tool in &mut tools {
            tool.reads_only = tools::reads_only(tool);
        }
        tools
    }

    fn tells_tools(&self) -> bool {
        true
    }

    fn trouble(&self) -> Option<&'static str> {
        self.access.has_ended().then_some(ENDED)
    }

    fn lacks_for(&self, tool: &str) -> Option<&'static str> {
        let needs = tools::needs(tool);
        let is_missing = !needs.is_empty() && self.access.may(needs) == Some(false);
        is_missing.then_some(boards::CHANGES)
    }

    fn acts_as(&self) -> Option<ActsAs> {
        Some(ActsAs::Person)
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
        Box::pin(self.plan_call(action, input))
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
        Some(Box::pin(async move {
            tokio::select! {
                () = polling::listen(self.clone(), ear) => {}
                () = self.follow_tools() => {}
            }
        }))
    }
}
