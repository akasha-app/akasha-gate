//! A stand-in for GitHub and its MCP server. It knows only what their
//! documentation and the source of the server say, and none of it was compared
//! with the real ones. Where the tools in `github-tools.json` are from stands
//! there.

use super::github_boards::{Board, boards};
use akasha_gate_connector_github::GitHub;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use jiff::{SignedDuration, Timestamp, Unit};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const TOKEN: &str = "ghp_test";
/// The OAuth app the person registered.
pub const CLIENT_ID: &str = "Ov23litest00000000";
pub const CLIENT_SECRET: &str = "fictional0secret0of0the0app";
/// The person's own account.
pub const RIN: &str = "rin";
pub const MIKA: &str = "mika";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// It is done, and the answer is lost.
    LosesTheAnswer,
    /// Nothing is done, and nobody can tell.
    Breaks,
    /// No more for an hour.
    Limited,
    /// The token is not taken any more.
    Unauthorized,
    /// It points somewhere else.
    Moved,
    /// The tool says that GitHub refused it with this.
    Refuses(u16),
}

pub struct Repo {
    pub id: u64,
    pub full_name: String,
    pub private: bool,
    /// Whether the person may write there.
    pub push: bool,
    /// Who else has access, and whether they come from outside.
    pub others: Vec<(String, bool)>,
    pub labels: Vec<String>,
}

#[derive(Clone)]
pub struct Issue {
    pub id: u64,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub user: String,
    pub state: String,
    pub state_reason: Option<String>,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub created: Timestamp,
    pub updated: Timestamp,
    pub closed: Option<(Timestamp, String)>,
    /// Set for a pull request: whether it was merged.
    pub pull: Option<bool>,
    pub reviewers: Vec<String>,
}

#[derive(Clone)]
pub struct Comment {
    pub id: u64,
    pub issue: u64,
    pub user: String,
    pub body: String,
    pub at: Timestamp,
    /// Below a line of code instead of below the issue.
    pub on_code: bool,
    /// Whether an app wrote it for the user.
    pub by_app: bool,
}

#[derive(Clone)]
pub struct Review {
    pub id: u64,
    pub issue: u64,
    pub user: String,
    pub body: String,
    pub state: String,
    pub at: Timestamp,
}

#[derive(Clone)]
pub struct Thread {
    pub id: String,
    pub repo: String,
    pub issue: Option<u64>,
    pub kind: String,
    pub title: String,
    pub reason: String,
    pub updated: Timestamp,
}

pub type Meanwhile = Box<dyn FnOnce(&mut Room) + Send>;

#[derive(Default)]
pub struct Room {
    pub repos: Vec<Repo>,
    pub issues: Vec<Issue>,
    pub comments: Vec<Comment>,
    pub reviews: Vec<Review>,
    pub boards: Vec<Board>,
    pub threads: Vec<Thread>,
    /// What the next request that changes something meets.
    pub fault: Option<Fault>,
    /// The same for every reading, until it is taken away.
    pub down: Option<Fault>,
    /// What happens just before the request is answered that is the last to
    /// name this, as often as it says.
    pub meanwhile: Option<(String, usize, Meanwhile)>,
    /// The item of a board that the server cannot say whether it changed.
    pub unclear: Option<u64>,
    /// How far its clock is behind.
    pub behind: SignedDuration,
    /// The number of an issue it cannot show.
    pub broken: Option<u64>,
    pub scopes: Option<&'static str>,
    /// After how many seconds the next token of the app ends, if it does. The
    /// ones it is renewed with last for eight hours.
    pub lasts: Option<i64>,
    /// How long the answer that gives a token is on its way.
    pub trade_takes: Duration,
    /// Whether nobody is given a token now.
    pub trades_break: bool,
    /// By what it is renewed with: the token.
    pub renewals: BTreeMap<String, String>,
    /// How often a token was renewed.
    pub renewed: usize,
    /// The tools its MCP server lists.
    pub tools: Vec<Value>,
    /// What the MCP server answers instead of serving anybody.
    pub closed: Option<u16>,
    /// Every call of a tool that arrived, with its arguments.
    pub called: Vec<(String, Value)>,
    /// Whether `issue_write` answers as the source of the server has it, and
    /// not as the hosted one did when it was tried.
    pub names_what_it_wrote: bool,
    /// How often the tools were listed.
    pub listed: usize,
    /// The tokens it knows.
    pub tokens: Vec<String>,
    /// By the code: what the trade has to prove, and where the browser went.
    codes: BTreeMap<String, (String, String)>,
    /// Every request, as `GET /path`.
    pub asked: Vec<String>,
    last: u64,
}

impl Room {
    fn pass(&mut self, asked: &str) {
        if let Some((name, times, _)) = &mut self.meanwhile
            && asked.contains(name.as_str())
        {
            *times -= 1;
            if *times == 0 {
                let (_, _, happens) = self.meanwhile.take().unwrap();
                happens(self);
            }
        }
    }

    /// The time by its own clock.
    fn clock(&self) -> Timestamp {
        (Timestamp::now() - self.behind)
            .round(Unit::Second)
            .unwrap()
    }

    pub fn tool(&mut self, name: &str) -> &mut Value {
        self.tools
            .iter_mut()
            .find(|one| one["name"] == name)
            .unwrap()
    }

    pub(super) fn next(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// A new token of the app, as the trade tells it.
    fn give(&mut self) -> Value {
        let number = self.next();
        let token = format!("gho_test{number}");
        self.tokens.push(token.clone());
        let mut given =
            json!({ "access_token": token, "scope": "repo,project", "token_type": "bearer" });
        if let Some(lasts) = self.lasts {
            let renewal = format!("ghr_test{number}");
            given["expires_in"] = lasts.into();
            given["refresh_token"] = renewal.clone().into();
            given["refresh_token_expires_in"] = 15_897_600.into();
            self.renewals.insert(renewal, token);
        }
        given
    }

    fn issue(&mut self, repo: &str, number: u64) -> Option<&mut Issue> {
        self.issues
            .iter_mut()
            .find(|one| one.repo == repo && one.number == number)
    }
}

#[derive(Clone)]
pub struct Hub {
    pub room: Arc<Mutex<Room>>,
    api: String,
}

/// GitHub tells times in whole seconds.
pub fn now() -> Timestamp {
    Timestamp::now().round(Unit::Second).unwrap()
}

pub fn ago(minutes: i64) -> Timestamp {
    now() - SignedDuration::from_mins(minutes)
}

pub(super) fn id_of(login: &str) -> u64 {
    match login {
        RIN => 7,
        MIKA => 8,
        "acme" => 100,
        "elsewhere" => 101,
        _ => 9,
    }
}

pub(super) fn user(login: &str) -> Value {
    let kind = if login.ends_with("[bot]") {
        "Bot"
    } else {
        "User"
    };
    json!({ "login": login, "id": id_of(login), "type": kind })
}

impl Hub {
    pub async fn open() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = Self {
            api: format!("http://{}", listener.local_addr().unwrap()),
            room: Arc::default(),
        };
        {
            let mut room = hub.room.lock().unwrap();
            room.last = 1000;
            room.scopes = Some("repo, project, read:org");
            room.tokens = vec![TOKEN.into()];
            let tools: Value = serde_json::from_str(include_str!("github-tools.json")).unwrap();
            room.tools = tools["tools"].as_array().unwrap().clone();
            let projects = tools["projects"].as_array().unwrap();
            room.tools.extend(projects.iter().cloned());
            room.boards = boards();
            let repo = |id, name: &str, private, push, others: &[(&str, bool)]| Repo {
                id,
                full_name: name.into(),
                private,
                push,
                others: others
                    .iter()
                    .map(|(login, outside)| ((*login).into(), *outside))
                    .collect(),
                labels: vec!["bug".into(), "needs paper".into()],
            };
            room.repos = vec![
                repo(3, "acme/press", true, true, &[(MIKA, false), ("jun", true)]),
                repo(4, "acme/payroll", true, true, &[(MIKA, false)]),
                repo(5, "elsewhere/open", false, false, &[]),
                repo(6, "rin/diary", true, true, &[]),
            ];
        }
        let router = axum::Router::new().fallback(answer).with_state(hub.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        hub
    }

    pub fn api(&self) -> &str {
        &self.api
    }

    pub fn connector(&self) -> Arc<GitHub> {
        Arc::new(GitHub::at(self.api.clone(), Duration::from_millis(30)))
    }

    /// The person allows what the link asks for. Returns the state and the code
    /// their browser comes back with.
    pub fn allow(&self, link: &str) -> (String, String) {
        let url = reqwest::Url::parse(link).unwrap();
        assert_eq!(url.path(), "/login/oauth/authorize");
        let asked: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!(asked["client_id"], CLIENT_ID);
        assert_eq!(asked["scope"], "repo project");
        assert_eq!(asked["code_challenge_method"], "S256");
        let mut room = self.room.lock().unwrap();
        let code = format!("code{}", room.next());
        let proof = (
            asked["code_challenge"].clone(),
            asked["redirect_uri"].clone(),
        );
        room.codes.insert(code.clone(), proof);
        (asked["state"].clone(), code)
    }

    /// Somebody opens an issue, and nobody is told yet.
    pub fn issue(&self, repo: &str, number: u64, user: &str, title: &str, at: Timestamp) -> u64 {
        let mut room = self.room.lock().unwrap();
        let id = room.next();
        room.issues.push(Issue {
            id,
            repo: repo.into(),
            number,
            title: title.into(),
            body: format!("About {title}"),
            user: user.into(),
            state: "open".into(),
            state_reason: None,
            labels: Vec::new(),
            assignees: Vec::new(),
            created: at,
            updated: at,
            closed: None,
            pull: None,
            reviewers: Vec::new(),
        });
        id
    }

    pub fn change(&self, issue: u64, change: impl FnOnce(&mut Issue)) {
        let mut room = self.room.lock().unwrap();
        let found = room.issues.iter_mut().find(|one| one.id == issue).unwrap();
        found.updated = now();
        change(found);
    }

    pub fn comment(&self, issue: u64, user: &str, body: &str, at: Timestamp) -> u64 {
        let mut room = self.room.lock().unwrap();
        let id = room.next();
        room.comments.push(Comment {
            id,
            issue,
            user: user.into(),
            body: body.into(),
            at,
            on_code: false,
            by_app: false,
        });
        id
    }

    /// Tells the person that something happened to an issue.
    pub fn notify(&self, issue: u64, reason: &str, at: Timestamp) {
        let mut room = self.room.lock().unwrap();
        let of = room.issues.iter().find(|one| one.id == issue).unwrap();
        let thread = Thread {
            id: format!("t{issue}"),
            repo: of.repo.clone(),
            issue: Some(issue),
            kind: if of.pull.is_some() {
                "PullRequest".into()
            } else {
                "Issue".into()
            },
            title: of.title.clone(),
            reason: reason.into(),
            updated: at,
        };
        room.threads.retain(|one| one.id != thread.id);
        room.threads.push(thread);
    }

    pub fn asked(&self, of: &str) -> usize {
        let room = self.room.lock().unwrap();
        room.asked.iter().filter(|one| one.contains(of)).count()
    }

    fn repo_of(&self, repo: &Repo) -> Value {
        let (owner, name) = repo.full_name.split_once('/').unwrap();
        json!({
            "id": repo.id, "name": name, "full_name": repo.full_name, "private": repo.private,
            "visibility": if repo.private { "private" } else { "public" },
            "owner": user(owner), "archived": false, "description": "A repository",
            "html_url": format!("https://github.example/{}", repo.full_name),
            "url": format!("{}/repos/{}", self.api, repo.full_name),
            "permissions": { "admin": false, "push": repo.push, "triage": repo.push, "pull": true },
        })
    }

    fn issue_of(&self, issue: &Issue) -> Value {
        let at = format!("{}/repos/{}", self.api, issue.repo);
        let html = format!("https://github.example/{}/{}", issue.repo, issue.number);
        let mut shown = json!({
            "id": issue.id, "number": issue.number, "title": issue.title, "body": issue.body,
            "user": user(&issue.user), "state": issue.state, "state_reason": issue.state_reason,
            "labels": issue.labels.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>(),
            "assignees": issue.assignees.iter().map(|one| user(one)).collect::<Vec<_>>(),
            "created_at": issue.created, "updated_at": issue.updated,
            "closed_at": issue.closed.as_ref().map(|(at, _)| at),
            "closed_by": issue.closed.as_ref().map(|(_, by)| user(by)),
            "html_url": html, "repository_url": at,
            "comments_url": format!("{at}/issues/{}/comments", issue.number),
            "url": format!("{at}/issues/{}", issue.number),
        });
        if let Some(merged) = issue.pull {
            shown["draft"] = false.into();
            shown["pull_request"] = json!({
                "url": format!("{at}/pulls/{}", issue.number),
                "merged_at": merged.then_some(issue.updated),
            });
        }
        shown
    }

    fn pull_of(&self, issue: &Issue) -> Value {
        let at = format!("{}/repos/{}", self.api, issue.repo);
        let mut shown = self.issue_of(issue);
        // Its own number, which is not that of the issue it also is.
        shown["id"] = (issue.id + 500_000).into();
        shown["url"] = format!("{at}/pulls/{}", issue.number).into();
        shown["issue_url"] = format!("{at}/issues/{}", issue.number).into();
        shown["review_comments_url"] = format!("{at}/pulls/{}/comments", issue.number).into();
        shown["merged"] = (issue.pull == Some(true)).into();
        shown["mergeable_state"] = "clean".into();
        shown["head"] = json!({ "ref": "paper" });
        shown["base"] = json!({ "ref": "main" });
        shown["requested_reviewers"] = issue.reviewers.iter().map(|one| user(one)).collect();
        shown
    }

    fn comment_of(&self, room: &Room, comment: &Comment) -> Value {
        let below = room.issues.iter().find(|one| one.id == comment.issue);
        json!({
            "issue_url": below.map(|one| self.issue_of(one)["url"].clone()),
            "id": comment.id, "user": user(&comment.user), "body": comment.body,
            "created_at": comment.at, "updated_at": comment.at,
            "html_url": format!("https://github.example/comment/{}", comment.id),
            "performed_via_github_app": comment.by_app.then(|| json!({ "id": 1 })),
        })
    }

    /// What is asked for, and whether there is another page.
    fn handle(
        &self,
        method: &Method,
        path: &[&str],
        query: &BTreeMap<String, String>,
        sent: &Value,
    ) -> (u16, Value) {
        let mut room = self.room.lock().unwrap();
        let now = room.clock();
        let since = query
            .get("since")
            .map(|since| since.parse::<Timestamp>().unwrap());
        let later = |at: Timestamp| since.is_none_or(|since| at >= since);
        let found = |list: Vec<Value>| (200, Value::Array(list));
        let missing = (404, json!({ "message": "Not Found" }));
        let texts = |field: &str| -> Vec<String> {
            let list = sent[field].as_array().into_iter().flatten();
            list.map(|one| one.as_str().unwrap().into()).collect()
        };
        let [first, rest @ ..] = path else {
            return missing;
        };
        if *first != "repos" {
            return match (*first, rest) {
                ("user", []) => (200, user(RIN)),
                ("user", [id]) if id.parse::<u64>().is_ok() => {
                    let logins = [RIN, MIKA, "acme", "elsewhere"];
                    let mut logins = logins.into_iter();
                    match logins.find(|one| id_of(one).to_string() == *id) {
                        Some(login) => (200, user(login)),
                        None => missing,
                    }
                }
                ("repositories", [id]) => {
                    let shown = room.repos.iter().map(|one| self.repo_of(one));
                    let mut shown = shown.filter(|one| one["id"].as_u64() == id.parse().ok());
                    shown.next().map_or(missing, |one| (200, one))
                }
                ("user", ["repos"]) => {
                    found(room.repos.iter().map(|one| self.repo_of(one)).collect())
                }
                ("users", [login]) if id_of(login) != 9 => (200, user(login)),
                ("notifications", []) => {
                    let mut threads = room.threads.clone();
                    threads.retain(|one| later(one.updated));
                    threads.sort_by_key(|one| std::cmp::Reverse(one.updated));
                    found(
                        threads
                            .iter()
                            .map(|one| self.thread_of(&room, one))
                            .collect(),
                    )
                }
                ("issues", []) => {
                    let mine = |one: &&Issue| one.assignees.iter().any(|who| who == RIN);
                    let shown = room.issues.iter().filter(mine).map(|one| {
                        let mut shown = self.issue_of(one);
                        let repo = room.repos.iter().find(|repo| repo.full_name == one.repo);
                        shown["repository"] = self.repo_of(repo.unwrap());
                        shown
                    });
                    found(shown.collect())
                }
                ("search", ["issues"]) => {
                    let asked = &query["q"];
                    let words: Vec<&str> = asked
                        .split(' ')
                        .filter(|word| !word.contains(':'))
                        .collect();
                    let fits = |one: &&Issue| {
                        words.iter().all(|word| one.title.contains(word))
                            && asked.contains(if one.pull.is_some() {
                                "is:pull-request"
                            } else {
                                "is:issue"
                            })
                            && (!asked.contains("repo:")
                                || asked.contains(&format!("repo:{}", one.repo)))
                    };
                    let items: Vec<_> = room
                        .issues
                        .iter()
                        .filter(fits)
                        .map(|one| self.issue_of(one))
                        .collect();
                    (
                        200,
                        json!({ "total_count": items.len(), "incomplete_results": false,
                                  "items": items }),
                    )
                }
                _ => missing,
            };
        }
        let [owner, name, rest @ ..] = rest else {
            return missing;
        };
        let repo = format!("{owner}/{name}");
        let Some(at) = room.repos.iter().position(|one| one.full_name == repo) else {
            return missing;
        };
        match (method.as_str(), rest) {
            ("GET", []) => (200, self.repo_of(&room.repos[at])),
            ("GET", ["collaborators"]) => match room.repos[at].push {
                false => (403, json!({ "message": "Must have push access" })),
                true => {
                    let only_outside = query.get("affiliation").is_some_and(|one| one == "outside");
                    let mut shown = Vec::new();
                    for (login, outside) in &room.repos[at].others {
                        if *outside || !only_outside {
                            shown.push(user(login));
                        }
                    }
                    if !only_outside {
                        shown.push(user(RIN));
                    }
                    found(shown)
                }
            },
            ("GET", ["labels", name]) => {
                match room.repos[at].labels.iter().any(|label| label == name) {
                    true => (200, json!({ "name": name })),
                    false => missing,
                }
            }
            ("GET", ["assignees", login]) => {
                let known =
                    *login == RIN || room.repos[at].others.iter().any(|(one, _)| one == login);
                (if known { 204 } else { 404 }, Value::Null)
            }
            ("GET", ["issues"]) => {
                let fits = |one: &&Issue| {
                    one.repo == repo
                        && later(one.updated)
                        && query.get("creator").is_none_or(|who| *who == one.user)
                        && match query.get("state").map_or("open", String::as_str) {
                            "all" => true,
                            state => one.state == state,
                        }
                };
                found(
                    room.issues
                        .iter()
                        .filter(fits)
                        .map(|one| self.issue_of(one))
                        .collect(),
                )
            }
            ("GET", ["issues" | "pulls", "comments", id]) => {
                let found = room.comments.iter().find(|one| one.id.to_string() == *id);
                found.map_or(missing, |one| (200, self.comment_of(&room, one)))
            }
            ("PATCH", ["issues", "comments", id]) => {
                let text = sent["body"].as_str().unwrap();
                match room
                    .comments
                    .iter_mut()
                    .find(|one| one.id.to_string() == *id)
                {
                    Some(comment) => comment.body = text.into(),
                    None => return missing,
                }
                let id = room
                    .comments
                    .iter()
                    .find(|one| one.id.to_string() == *id)
                    .unwrap();
                (200, self.comment_of(&room, id))
            }
            ("POST", ["issues" | "pulls"]) => {
                let (id, number) = (room.next(), room.next());
                let push = room.repos[at].push;
                let text = |field: &str| sent[field].as_str().unwrap_or_default().to_owned();
                let issue = Issue {
                    id,
                    repo,
                    number,
                    title: text("title"),
                    body: text("body"),
                    user: RIN.into(),
                    state: "open".into(),
                    state_reason: None,
                    labels: if push { texts("labels") } else { Vec::new() },
                    assignees: if push { texts("assignees") } else { Vec::new() },
                    created: now,
                    updated: now,
                    closed: None,
                    pull: (rest == ["pulls"]).then_some(false),
                    reviewers: Vec::new(),
                };
                room.issues.push(issue.clone());
                match issue.pull {
                    Some(_) => (201, self.pull_of(&issue)),
                    None => (201, self.issue_of(&issue)),
                }
            }
            (_, ["issues" | "pulls", number, rest @ ..]) => {
                let Ok(number) = number.parse() else {
                    return missing;
                };
                let Some(issue) = room.issue(&repo, number) else {
                    return missing;
                };
                let of_pull = path[3] == "pulls";
                if of_pull && issue.pull.is_none() {
                    return missing;
                }
                let id = issue.id;
                if room.broken == Some(number) {
                    return (502, Value::Null);
                }
                let issue = room.issue(&repo, number).unwrap();
                match (method.as_str(), rest) {
                    ("GET", []) if of_pull => (200, self.pull_of(issue)),
                    ("GET", []) => (200, self.issue_of(issue)),
                    ("PATCH", []) => {
                        let before = issue.clone();
                        for (field, place) in
                            [("title", &mut issue.title), ("body", &mut issue.body)]
                        {
                            if let Some(text) = sent[field].as_str() {
                                *place = text.into();
                            }
                        }
                        if let Some(state) = sent["state"].as_str()
                            && state != issue.state
                        {
                            issue.state = state.into();
                            issue.state_reason = sent["state_reason"].as_str().map(Into::into);
                            issue.closed = (state == "closed").then(|| (now, RIN.into()));
                        }
                        for (field, place) in [
                            ("labels", &mut issue.labels),
                            ("assignees", &mut issue.assignees),
                        ] {
                            if sent[field].is_array() {
                                *place = texts(field);
                            }
                        }
                        let shown = |one: &Issue| {
                            let mut one = self.issue_of(one);
                            one["updated_at"] = Value::Null;
                            one
                        };
                        if shown(&before) != shown(issue) {
                            issue.updated = now;
                        }
                        (200, self.issue_of(issue))
                    }
                    ("PUT", ["merge"]) if of_pull => {
                        issue.state = "closed".into();
                        issue.pull = Some(true);
                        issue.updated = now;
                        issue.closed = Some((now, RIN.into()));
                        (
                            200,
                            json!({ "merged": true, "message": "merged", "sha": "f00" }),
                        )
                    }
                    ("GET", ["comments"]) => {
                        let mut list = room.comments.clone();
                        list.retain(|one| {
                            one.issue == id && one.on_code == of_pull && later(one.at)
                        });
                        found(list.iter().map(|one| self.comment_of(&room, one)).collect())
                    }
                    ("GET", ["reviews"]) => {
                        let list = room.reviews.iter().filter(|one| one.issue == id);
                        found(
                            list.map(|one| {
                                json!({
                                    "id": one.id, "user": user(&one.user), "body": one.body,
                                    "state": one.state, "submitted_at": one.at,
                                    "html_url": format!("https://github.example/review/{}", one.id),
                                })
                            })
                            .collect(),
                        )
                    }
                    ("POST", ["comments"]) => {
                        issue.updated = now;
                        let comment = Comment {
                            id: room.next(),
                            issue: id,
                            user: RIN.into(),
                            body: sent["body"].as_str().unwrap().into(),
                            at: now,
                            on_code: false,
                            by_app: false,
                        };
                        room.comments.push(comment.clone());
                        (201, self.comment_of(&room, &comment))
                    }
                    _ => missing,
                }
            }
            _ => missing,
        }
    }

    fn thread_of(&self, room: &Room, thread: &Thread) -> Value {
        let repo = room.repos.iter().find(|one| one.full_name == thread.repo);
        let issue = room.issues.iter().find(|one| Some(one.id) == thread.issue);
        let url = issue.map(|issue| {
            let kind = if issue.pull.is_some() {
                "pulls"
            } else {
                "issues"
            };
            format!("{}/repos/{}/{kind}/{}", self.api, issue.repo, issue.number)
        });
        json!({
            "id": thread.id, "reason": thread.reason, "unread": true,
            "updated_at": thread.updated, "last_read_at": null,
            "subject": { "title": thread.title, "url": url, "type": thread.kind },
            "repository": self.repo_of(repo.unwrap()),
        })
    }
}

fn plain(status: u16, body: &Value) -> Response {
    let answer = Response::builder()
        .status(status)
        .header("content-type", "application/json");
    answer.body(body.to_string().into()).unwrap()
}

/// The way through the network that a tool goes for the caller.
type Way = (Method, String, Value);

impl Hub {
    /// Trades the code for a token. It says no with the status of a success.
    fn trade(&self, body: &Bytes, accepts: Option<&str>) -> Response {
        assert_eq!(accepts, Some("application/json"));
        let body = String::from_utf8(body.to_vec()).unwrap();
        let url = reqwest::Url::parse(&format!("http://hub/?{body}")).unwrap();
        let sent: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
        let mut room = self.room.lock().unwrap();
        let fault = room.fault.take();
        if fault == Some(Fault::Breaks) || room.trades_break {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        if sent["client_id"] != CLIENT_ID || sent["client_secret"] != CLIENT_SECRET {
            return plain(200, &json!({ "error": "incorrect_client_credentials" }));
        }
        if sent
            .get("grant_type")
            .is_some_and(|one| one == "refresh_token")
        {
            let Some(old) = room.renewals.remove(&sent["refresh_token"]) else {
                return plain(200, &json!({ "error": "bad_refresh_token" }));
            };
            room.tokens.retain(|one| *one != old);
            room.renewed += 1;
            room.lasts = Some(28800);
            let given = room.give();
            room.pass("renewed");
            return match fault {
                Some(_) => StatusCode::BAD_GATEWAY.into_response(),
                None => plain(200, &given),
            };
        }
        let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(&sent["code_verifier"]));
        let asked = room.codes.remove(&sent["code"]);
        if asked != Some((proof, sent["redirect_uri"].clone())) {
            return plain(200, &json!({ "error": "bad_verification_code" }));
        }
        let given = room.give();
        plain(200, &given)
    }

    /// Takes back a token of the app.
    fn revoke(&self, method: &Method, path: &str, key: &str, body: &Bytes) -> Response {
        let app = STANDARD.encode(format!("{CLIENT_ID}:{CLIENT_SECRET}"));
        assert_eq!(method, Method::DELETE);
        assert_eq!(path, format!("/applications/{CLIENT_ID}/token"));
        assert_eq!(key, format!("Basic {app}"));
        let sent: Value = serde_json::from_slice(body).unwrap();
        let mut room = self.room.lock().unwrap();
        let before = room.tokens.len();
        room.tokens.retain(|one| sent["access_token"] != **one);
        match room.tokens.len() < before {
            true => StatusCode::NO_CONTENT.into_response(),
            false => StatusCode::UNPROCESSABLE_ENTITY.into_response(),
        }
    }

    /// The MCP server: it keeps no session, and answers each request in a
    /// stream of its own.
    fn speak_mcp(
        &self,
        method: &Method,
        headers: &HeaderMap,
        token: &str,
        body: &Bytes,
    ) -> Response {
        if method != Method::POST {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let sent: Value = serde_json::from_slice(body).unwrap();
        let give = |result: Value| {
            let message = json!({ "jsonrpc": "2.0", "id": sent["id"], "result": result });
            let answer = Response::builder().header("content-type", "text/event-stream");
            let text = format!("event: message\ndata: {message}\n\n");
            answer.body(text.into()).unwrap()
        };
        let mut room = self.room.lock().unwrap();
        if let Some(status) = room.closed {
            return StatusCode::from_u16(status).unwrap().into_response();
        }
        match room.down {
            Some(Fault::Limited) => return StatusCode::TOO_MANY_REQUESTS.into_response(),
            Some(_) => return StatusCode::BAD_GATEWAY.into_response(),
            None => {}
        }
        let toolsets = headers.get("x-mcp-toolsets");
        let toolsets = toolsets.map_or(DEFAULT, |one| one.to_str().unwrap());
        let is_asked = |sets: &str| {
            let mut sets = sets.split(',');
            sets.all(|set| toolsets.split(',').any(|one| one == set))
        };
        let scopes = room.scopes.unwrap_or_default().to_owned();
        let may = |name: &str| {
            let has = |scope: &str| scopes.split(", ").any(|one| one == scope);
            match name {
                "projects_write" => has("project"),
                _ if is_of_boards(name) => has("project") || has("read:project"),
                _ => true,
            }
        };
        let tools = {
            let is_listed = |one: &&Value| {
                let name = one["name"].as_str().unwrap();
                let sets = if is_of_boards(name) {
                    "projects"
                } else {
                    DEFAULT
                };
                // It knows only of a token made by hand beforehand what it may do.
                let is_kept = token.starts_with("ghp_") && !may(name);
                is_asked(sets) && !is_kept
            };
            room.tools
                .iter()
                .filter(is_listed)
                .cloned()
                .collect::<Vec<_>>()
        };
        match sent["method"].as_str().unwrap() {
            "server/discover" => give(json!({
                "resultType": "complete", "supportedVersions": ["2026-07-28"],
                "capabilities": { "tools": {} }, "ttlMs": 0, "cacheScope": "private",
            })),
            "tools/list" => {
                let from: usize = match sent["params"]["cursor"].as_str() {
                    Some(cursor) => cursor.parse().unwrap(),
                    None => 0,
                };
                room.listed += usize::from(from == 0);
                let to = (from + 30).min(tools.len());
                let mut page = json!({ "resultType": "complete", "ttlMs": 0,
                                       "cacheScope": "private", "tools": tools[from..to] });
                if to < tools.len() {
                    page["nextCursor"] = to.to_string().into();
                }
                give(page)
            }
            "tools/call" => {
                let params = &sent["params"];
                let (name, given) = (params["name"].as_str().unwrap(), &params["arguments"]);
                room.called.push((name.into(), given.clone()));
                room.pass(&format!("call {name}"));
                let Some(tool) = tools.iter().find(|one| one["name"] == name) else {
                    let error = json!({ "code": -32602, "message": "unknown tool" });
                    return plain(
                        200,
                        &json!({ "jsonrpc": "2.0", "id": sent["id"], "error": error }),
                    );
                };
                if !may(name) {
                    let why = "Bearer error=\"insufficient_scope\"";
                    let why = [("www-authenticate", why)];
                    return (StatusCode::FORBIDDEN, why).into_response();
                }
                // What stands in a header as well has to be the same there.
                let fields = tool["inputSchema"]["properties"].as_object();
                for (field, schema) in fields.into_iter().flatten() {
                    let header = schema["x-mcp-header"].as_str();
                    let header = header.map(|one| headers.get(format!("mcp-param-{one}")));
                    let sent = header.map(|one| one.and_then(|one| one.to_str().ok()));
                    if sent.is_some_and(|sent| sent != given[field].as_str()) {
                        return StatusCode::BAD_REQUEST.into_response();
                    }
                }
                let fault = room.fault.take();
                drop(room);
                match fault {
                    Some(Fault::Breaks) => return StatusCode::BAD_GATEWAY.into_response(),
                    Some(Fault::Limited) => return StatusCode::TOO_MANY_REQUESTS.into_response(),
                    Some(Fault::Unauthorized) => return StatusCode::UNAUTHORIZED.into_response(),
                    Some(Fault::Moved) => {
                        let to = [("location", format!("{}/elsewhere", self.api))];
                        return (StatusCode::TEMPORARY_REDIRECT, to).into_response();
                    }
                    _ => {}
                }
                let (status, text) = self.use_tool(name, given, fault);
                if fault == Some(Fault::LosesTheAnswer) {
                    return give(Value::Null).map(|_| "id: 1\ndata:\n\n".into());
                }
                give(json!({
                    "resultType": "complete", "isError": status >= 300,
                    "content": [{ "type": "text", "text": text }],
                }))
            }
            other => panic!("nobody asks for {other}"),
        }
    }

    /// Does what the tool does by the requests GitHub's server makes for it.
    fn use_tool(&self, name: &str, given: &Value, fault: Option<Fault>) -> (u16, String) {
        if is_of_boards(name) {
            return self.use_boards(name, given, fault);
        }
        let text = |field: &str| given[field].as_str().unwrap_or_default().to_owned();
        let at = format!("repos/{}/{}", text("owner"), text("repo"));
        let number = |field: &str| given[field].as_f64().unwrap_or_default().to_string();
        let issue = format!("{at}/issues/{}", number("issue_number"));
        let pull = format!("{at}/pulls/{}", number("pullNumber"));
        let get = |path: String| (Method::GET, path, Value::Null);
        let (method, path, body): Way = match name {
            "issue_read" if given["method"] == "get_comments" => get(format!("{issue}/comments")),
            "issue_read" => get(issue),
            "pull_request_read" => get(pull),
            "issue_write" if given["method"] == "create" => {
                (Method::POST, format!("{at}/issues"), given.clone())
            }
            "issue_write" => (Method::PATCH, issue, given.clone()),
            "add_issue_comment" => (Method::POST, format!("{issue}/comments"), given.clone()),
            "update_issue_comment" => (
                Method::PATCH,
                format!("{at}/issues/comments/{}", number("comment_id")),
                given.clone(),
            ),
            "create_pull_request" => (Method::POST, format!("{at}/pulls"), given.clone()),
            "merge_pull_request" => (Method::PUT, format!("{pull}/merge"), given.clone()),
            "search_issues" => get("search/issues".into()),
            _ => return (200, "It is done.".into()),
        };
        let parts: Vec<&str> = path.split('/').collect();
        let mut query = BTreeMap::new();
        if name == "search_issues" {
            query.insert("q".into(), format!("{} is:issue", text("query")));
        }
        let (status, found) = match fault {
            Some(Fault::Refuses(status)) => (status, Value::Null),
            _ => self.handle(&method, &parts, &query, &body),
        };
        if status >= 300 {
            let why = StatusCode::from_u16(status).unwrap();
            let at = format!("{}/{path}", self.api);
            return (status, format!("failed to do it: {method} {at}: {why} []"));
        }
        let shown = match method == Method::GET || name == "merge_pull_request" {
            true => found,
            false => {
                let field = match name {
                    "issue_write" => "url",
                    _ => "html_url",
                };
                let made = json!({ "id": found["id"].to_string(), field: found["html_url"] });
                match name == "issue_write" && self.room.lock().unwrap().names_what_it_wrote {
                    true => json!({ "method": given["method"], "issue": made }),
                    false => made,
                }
            }
        };
        (status, shown.to_string())
    }
}

/// The toolsets GitHub's server offers unless it is asked for others.
const DEFAULT: &str = "context,repos,issues,pull_requests,users,copilot";

fn is_of_boards(tool: &str) -> bool {
    tool.starts_with("projects_")
}

async fn answer(
    State(hub): State<Hub>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let has = |name: &str| headers.contains_key(name);
    let given = |name: &str| headers.get(name).and_then(|one| one.to_str().ok());
    if uri.path() == "/login/oauth/access_token" {
        let given = hub.trade(&body, given("accept"));
        let takes = hub.room.lock().unwrap().trade_takes;
        tokio::time::sleep(takes).await;
        return given;
    }
    let key = given("authorization").unwrap_or_default();
    if uri.path().starts_with("/applications/") {
        return hub.revoke(&method, uri.path(), key, &body);
    }
    let token = key.strip_prefix("Bearer ").unwrap_or_default();
    let is_known = {
        let room = hub.room.lock().unwrap();
        room.tokens.iter().any(|one| one == token)
    };
    if !is_known {
        return (
            StatusCode::UNAUTHORIZED,
            "{\"message\":\"Bad credentials\"}",
        )
            .into_response();
    }
    if uri.path() == "/mcp/" {
        return hub.speak_mcp(&method, &headers, token, &body);
    }
    if !has("user-agent") || !has("x-github-api-version") {
        return (StatusCode::FORBIDDEN, "{}").into_response();
    }
    let url = reqwest::Url::parse(&format!("http://hub{uri}")).unwrap();
    let query: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
    let parts: Vec<String> = url
        .path_segments()
        .unwrap()
        .map(|part| part.replace("%20", " "))
        .collect();
    let path: Vec<&str> = parts.iter().map(String::as_str).collect();
    let asks = path == ["graphql"];
    let reads = method == Method::GET || asks;
    let fault = {
        let mut room = hub.room.lock().unwrap();
        room.pass(url.path());
        room.asked.push(format!("{method} {}", url.path()));
        if reads { room.down } else { room.fault.take() }
    };
    match fault {
        Some(Fault::Breaks) => return StatusCode::BAD_GATEWAY.into_response(),
        Some(Fault::Limited) => {
            let headers = [
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "9999999999"),
            ];
            return (StatusCode::FORBIDDEN, headers, "{}").into_response();
        }
        _ => {}
    }
    let sent = serde_json::from_slice(&body).unwrap_or_default();
    let (status, mut found) = match asks {
        true => (200, hub.answer_query(&sent)),
        false => hub.handle(&method, &path, &query, &sent),
    };
    if fault.is_some() {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let mut answer = Response::builder().status(status);
    let clock = hub.room.lock().unwrap().clock();
    let clock = clock.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string();
    answer = answer.header("date", clock);
    if let Some(scopes) = hub.room.lock().unwrap().scopes {
        answer = answer.header("x-oauth-scopes", scopes);
    }
    // Lists come in pages.
    if let Some(list) = found.as_array_mut()
        && reads
    {
        let number = |name: &str, or: usize| query.get(name).map_or(or, |one| one.parse().unwrap());
        let (page, size) = (number("page", 1), number("per_page", 30));
        let from = ((page - 1) * size).min(list.len());
        if list.len() > from + size {
            let mut next = reqwest::Url::parse(&format!("{}{}", hub.api, uri.path())).unwrap();
            for (name, value) in query.iter().filter(|(name, _)| *name != "page") {
                next.query_pairs_mut().append_pair(name, value);
            }
            next.query_pairs_mut()
                .append_pair("page", &(page + 1).to_string());
            answer = answer.header("link", format!("<{next}>; rel=\"next\""));
        }
        *list = list.iter().skip(from).take(size).cloned().collect();
    }
    let text = match found {
        Value::Null => String::new(),
        found => found.to_string(),
    };
    answer.body(text.into()).unwrap()
}
