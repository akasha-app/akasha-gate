//! A stand-in for ClickUp. It knows only what its documentation says, and none
//! of it was compared with the real one.

use akasha_gate::clickup::ClickUp;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const TOKEN: &str = "pk_7_TEST";
pub const RIN: i64 = 7;
pub const MIKA: i64 = 8;
/// Somebody from outside.
pub const JUN: i64 = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    LosesTheAnswer,
    Breaks,
}

pub struct List {
    pub id: &'static str,
    pub name: &'static str,
    pub folder: Option<(&'static str, &'static str)>,
    pub space: &'static str,
}

#[derive(Clone)]
pub struct Task {
    pub id: String,
    pub list: &'static str,
    pub also_in: Vec<&'static str>,
    pub name: String,
    pub text: String,
    pub status: String,
    pub creator: i64,
    pub assignees: Vec<i64>,
    pub watchers: Vec<i64>,
    pub due: Option<i64>,
    pub created: Timestamp,
    pub updated: Timestamp,
    pub public: bool,
}

#[derive(Clone)]
pub struct Comment {
    pub id: u64,
    pub task: String,
    pub below: Option<u64>,
    pub user: i64,
    pub text: String,
    pub at: Timestamp,
}

pub type Meanwhile = Box<dyn FnOnce(&mut Room) + Send>;

#[derive(Default)]
pub struct Room {
    pub lists: Vec<List>,
    /// Spaces by id and name, and whether they are private.
    pub spaces: Vec<(&'static str, &'static str, bool)>,
    pub tasks: Vec<Task>,
    pub comments: Vec<Comment>,
    /// What the next request that changes something meets.
    pub fault: Option<Fault>,
    /// What happens just before the request is answered that is the last to
    /// name this, as often as it says.
    pub meanwhile: Option<(String, usize, Meanwhile)>,
    /// What names this is never answered.
    pub broken: Option<String>,
    /// How long everything takes that changes something.
    pub slow: Option<Duration>,
    /// How many readings at a stretch are answered before one is not.
    pub stretch: Option<usize>,
    since_break: usize,
    pub asked: Vec<String>,
    last: u64,
}

#[derive(Clone)]
pub struct Works {
    pub room: Arc<Mutex<Room>>,
    api: String,
}

pub fn now() -> Timestamp {
    Timestamp::now()
}

pub fn ago(minutes: i64) -> Timestamp {
    now() - SignedDuration::from_mins(minutes)
}

fn user(id: i64) -> Value {
    let name = match id {
        RIN => "rin",
        MIKA => "mika",
        JUN => "jun",
        _ => "ClickBot",
    };
    json!({ "id": id, "username": name })
}

fn millis(at: Timestamp) -> String {
    at.as_millisecond().to_string()
}

impl Works {
    pub async fn open() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let works = Self {
            api: format!("http://{}/api/v2", listener.local_addr().unwrap()),
            room: Arc::default(),
        };
        {
            let mut room = works.room.lock().unwrap();
            room.last = 100;
            room.spaces = vec![("21", "Print", false), ("22", "Office", true)];
            let list = |id, name, folder, space| List {
                id,
                name,
                folder,
                space,
            };
            room.lists = vec![
                list("1", "Paper", Some(("11", "Orders")), "21"),
                list("2", "Proofs", None, "21"),
                list("3", "Payroll", None, "22"),
            ];
        }
        let router = axum::Router::new()
            .fallback(answer)
            .with_state(works.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        works
    }

    pub fn connector(&self) -> Arc<ClickUp> {
        Arc::new(ClickUp::at(self.api.clone(), Duration::from_millis(30)))
    }

    pub fn task(&self, list: &'static str, creator: i64, name: &str, at: Timestamp) -> String {
        let mut room = self.room.lock().unwrap();
        room.last += 1;
        let id = format!("86a{}", room.last);
        room.tasks.push(Task {
            id: id.clone(),
            list,
            also_in: Vec::new(),
            name: name.into(),
            text: format!("About {name}"),
            status: "to do".into(),
            creator,
            assignees: Vec::new(),
            watchers: vec![creator],
            due: None,
            created: at,
            updated: at,
            public: false,
        });
        id
    }

    pub fn change(&self, task: &str, change: impl FnOnce(&mut Task)) {
        let mut room = self.room.lock().unwrap();
        let found = room.tasks.iter_mut().find(|one| one.id == task).unwrap();
        found.updated = now();
        change(found);
    }

    pub fn comment(&self, task: &str, user: i64, text: &str, below: Option<u64>) -> u64 {
        self.change(task, |_| {});
        let mut room = self.room.lock().unwrap();
        room.last += 1;
        let id = room.last;
        room.comments.push(Comment {
            id,
            task: task.into(),
            below,
            user,
            text: text.into(),
            at: now(),
        });
        id
    }

    pub fn move_list(&self, list: &str, change: impl FnOnce(&mut List)) {
        let mut room = self.room.lock().unwrap();
        let found = room.lists.iter_mut().find(|one| one.id == list).unwrap();
        change(found);
    }

    pub fn asked(&self, of: &str) -> usize {
        let room = self.room.lock().unwrap();
        room.asked.iter().filter(|one| one.contains(of)).count()
    }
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

    fn list(&self, id: &str) -> Option<Value> {
        let list = self.lists.iter().find(|one| one.id == id)?;
        let space = self.spaces.iter().find(|one| one.0 == list.space)?;
        let (folder, name) = list.folder.unwrap_or(("99", "hidden"));
        Some(json!({
            "id": list.id, "name": list.name,
            "folder": { "id": folder, "name": name, "hidden": list.folder.is_none() },
            "space": { "id": space.0, "name": space.1 },
            "statuses": [{ "status": "to do", "type": "open" },
                         { "status": "at the press", "type": "custom" },
                         { "status": "complete", "type": "closed" }],
        }))
    }

    fn task(&self, task: &Task) -> Value {
        let list = self.list(task.list).unwrap();
        let kind = if task.status == "complete" {
            "closed"
        } else {
            "open"
        };
        let people = |ids: &[i64]| ids.iter().map(|id| user(*id)).collect::<Value>();
        let lies = |id: &&str| json!({ "id": id, "name": self.list(id).unwrap()["name"] });
        json!({
            "id": task.id, "custom_id": null, "name": task.name, "description": task.text,
            "markdown_description": task.text,
            "status": { "status": task.status, "type": kind },
            "date_created": millis(task.created), "date_updated": millis(task.updated),
            "creator": user(task.creator), "assignees": people(&task.assignees),
            "watchers": people(&task.watchers), "parent": null, "priority": null,
            "due_date": task.due.map(|due| due.to_string()), "start_date": null,
            "team_id": "31", "url": format!("https://clickup.example/t/{}", task.id),
            "sharing": { "public": task.public },
            "list": { "id": list["id"], "name": list["name"] },
            "folder": list["folder"], "space": { "id": list["space"]["id"] },
            "locations": task.also_in.iter().map(lies).collect::<Value>(),
        })
    }

    fn comment(&self, one: &Comment) -> Value {
        let replies = self
            .comments
            .iter()
            .filter(|other| other.below == Some(one.id));
        json!({
            "id": one.id.to_string(), "comment_text": one.text, "user": user(one.user),
            "resolved": false, "assignee": null, "date": millis(one.at),
            "reply_count": replies.count().to_string(),
        })
    }

    fn post(&mut self, task: String, below: Option<u64>, sent: &Value) -> (u16, Value) {
        assert_eq!(sent["notify_all"], false);
        self.last += 1;
        let at = now();
        self.comments.push(Comment {
            id: self.last,
            below,
            user: RIN,
            text: sent["comment_text"].as_str().unwrap().into(),
            at,
            task: task.clone(),
        });
        let found = self.tasks.iter_mut().find(|one| one.id == task).unwrap();
        found.updated = at;
        let made = json!({ "id": self.last, "hist_id": "h1", "date": at.as_millisecond() });
        (200, made)
    }

    fn handle(
        &mut self,
        method: &Method,
        path: &[&str],
        query: &[(String, String)],
        sent: &Value,
    ) -> (u16, Value) {
        let of = |name: &str| {
            let found = query.iter().find(|(key, _)| key == name);
            found.map(|(_, value)| value.as_str())
        };
        let missing = (404, json!({ "err": "not found", "ECODE": "X_1" }));
        let number = |name: &str| of(name).map(|text| text.parse::<i64>().unwrap());
        match (method.as_str(), path) {
            ("GET", ["user"]) => (200, json!({ "user": user(RIN) })),
            ("GET", ["team"]) => {
                let member = |(id, role): (i64, i64)| {
                    let mut user = user(id);
                    user["role"] = role.into();
                    json!({ "user": user })
                };
                let members: Value = [(RIN, 1), (MIKA, 3), (JUN, 4)].map(member).into();
                let team = json!({ "id": "31", "name": "Studio", "members": members });
                (200, json!({ "teams": [team] }))
            }
            ("GET", ["team", "31", "space"]) => {
                let spaces = self.spaces.iter().map(
                    |(id, name, private)| json!({ "id": id, "name": name, "private": private }),
                );
                (200, json!({ "spaces": spaces.collect::<Value>() }))
            }
            ("GET", ["space", id]) => match self.spaces.iter().find(|one| one.0 == *id) {
                Some((id, name, private)) => {
                    (200, json!({ "id": id, "name": name, "private": private }))
                }
                None => missing,
            },
            ("GET", ["space", id, "list"]) => {
                let lists = self.lists.iter();
                let lists = lists.filter(|one| one.space == *id && one.folder.is_none());
                let lists: Value = lists.map(|one| self.list(one.id).unwrap()).collect();
                (200, json!({ "lists": lists }))
            }
            ("GET", ["space", id, "folder"]) => {
                let lists = self.lists.iter().filter(|one| one.space == *id);
                let folders = lists.filter_map(|one| {
                    let (id, name) = one.folder?;
                    Some(json!({ "id": id, "name": name, "hidden": false,
                                 "lists": [{ "id": one.id, "name": one.name }] }))
                });
                (200, json!({ "folders": folders.collect::<Value>() }))
            }
            ("GET", ["list", id]) => self.list(id).map_or(missing, |list| (200, list)),
            ("GET", ["team", "31", "task"]) => {
                let page = number("page").unwrap_or(0) as usize;
                let mut tasks = self.tasks.clone();
                tasks.retain(|one| {
                    let list = self.list(one.list).unwrap();
                    let open = one.status != "complete" || of("include_closed") == Some("true");
                    let later = |name: &str, at: Timestamp| {
                        number(name).is_none_or(|than| at.as_millisecond() > than)
                    };
                    let is = |name: &str, id: &Value| of(name).is_none_or(|one| *id == one);
                    open && later("date_updated_gt", one.updated)
                        && later("date_created_gt", one.created)
                        && is("list_ids[]", &list["id"])
                        && is("project_ids[]", &list["folder"]["id"])
                        && is("space_ids[]", &list["space"]["id"])
                        && number("assignees[]").is_none_or(|who| one.assignees.contains(&who))
                });
                tasks.sort_by_key(|one| std::cmp::Reverse(one.updated));
                let tasks = tasks.iter().skip(page * 100).take(100);
                (
                    200,
                    json!({ "tasks": tasks.map(|one| self.task(one)).collect::<Value>() }),
                )
            }
            ("POST", ["list", list, "task"]) => {
                let list = self.lists.iter().find(|one| one.id == *list).unwrap().id;
                assert_eq!(sent["notify_all"], false);
                self.last += 1;
                let text = |field: &str| sent[field].as_str().map(str::to_owned);
                let task = Task {
                    id: format!("86a{}", self.last),
                    list,
                    also_in: Vec::new(),
                    name: text("name").unwrap(),
                    text: text("markdown_content").unwrap_or_default(),
                    status: text("status").unwrap_or("to do".into()),
                    creator: RIN,
                    assignees: serde_json::from_value(sent["assignees"].clone())
                        .unwrap_or_default(),
                    watchers: vec![RIN],
                    due: sent["due_date"].as_i64(),
                    created: now(),
                    updated: now(),
                    public: false,
                };
                self.tasks.push(task.clone());
                (200, self.task(&task))
            }
            (_, ["task", id]) => {
                let Some(at) = self.tasks.iter().position(|one| one.id == *id) else {
                    return missing;
                };
                if method == Method::PUT {
                    let task = &mut self.tasks[at];
                    let set = |place: &mut String, field: &str| {
                        if let Some(text) = sent[field].as_str() {
                            *place = text.into();
                        }
                    };
                    set(&mut task.name, "name");
                    set(&mut task.text, "markdown_content");
                    set(&mut task.status, "status");
                    task.due = sent["due_date"].as_i64().or(task.due);
                    let ids = |side: &str| -> Vec<i64> {
                        serde_json::from_value(sent["assignees"][side].clone()).unwrap_or_default()
                    };
                    task.assignees.extend(ids("add"));
                    task.assignees.retain(|one| !ids("rem").contains(one));
                    task.updated = now();
                }
                (200, self.task(&self.tasks[at]))
            }
            ("GET", ["task", id, "comment"]) => {
                let mut found = self.comments.clone();
                found.retain(|one| one.task == *id && one.below.is_none());
                found.sort_by_key(|one| std::cmp::Reverse(one.id));
                if let Some(last) = number("start_id") {
                    assert!(number("start").is_some());
                    found.retain(|one| (one.id as i64) < last);
                }
                let found = found.iter().take(25).map(|one| self.comment(one));
                (200, json!({ "comments": found.collect::<Value>() }))
            }
            ("GET", ["comment", id, "reply"]) => {
                let below: Option<u64> = id.parse().ok();
                let found = self.comments.iter().filter(|one| one.below == below);
                let found: Value = found.map(|one| self.comment(one)).collect();
                (200, json!({ "comments": found }))
            }
            ("POST", ["task", id, "comment"]) => self.post((*id).into(), None, sent),
            ("POST", ["comment", id, "reply"]) => {
                let below: u64 = id.parse().unwrap();
                let task = self.comments.iter().find(|one| one.id == below).unwrap();
                self.post(task.task.clone(), Some(below), sent)
            }
            _ => missing,
        }
    }
}

async fn answer(
    State(works): State<Works>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // Without “Bearer”.
    if headers
        .get("authorization")
        .and_then(|one| one.to_str().ok())
        != Some(TOKEN)
    {
        return (StatusCode::UNAUTHORIZED, "{}").into_response();
    }
    let url = reqwest::Url::parse(&format!("http://works{uri}")).unwrap();
    let query: Vec<_> = url.query_pairs().into_owned().collect();
    let path: Vec<&str> = url
        .path()
        .strip_prefix("/api/v2/")
        .unwrap()
        .split('/')
        .collect();
    let sent = serde_json::from_slice(&body).unwrap_or_default();
    let slow = {
        let mut room = works.room.lock().unwrap();
        room.pass(&uri.to_string());
        room.slow.filter(|_| method != Method::GET)
    };
    if let Some(slow) = slow {
        tokio::time::sleep(slow).await;
    }
    let mut room = works.room.lock().unwrap();
    if let Some(broken) = &room.broken
        && uri.to_string().contains(broken.as_str())
    {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    room.asked.push(format!("{method} {}", url.path()));
    if let Some(stretch) = room.stretch {
        room.since_break += 1;
        if room.since_break > stretch {
            room.since_break = 0;
            return StatusCode::BAD_GATEWAY.into_response();
        }
    }
    let fault = match method == Method::GET {
        true => None,
        false => room.fault.take(),
    };
    if fault == Some(Fault::Breaks) {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let (status, found) = room.handle(&method, &path, &query, &sent);
    if fault.is_some() {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    (StatusCode::from_u16(status).unwrap(), found.to_string()).into_response()
}
