//! The boards of the stand-in for GitHub, which are asked for over GraphQL and
//! changed with the tools of the toolset `projects`.

use super::github::{Fault, Hub, Room, id_of, now, user};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub struct Board {
    pub id: u64,
    pub owner: String,
    pub number: u64,
    pub title: String,
    pub public: bool,
    pub closed: bool,
    pub fields: Vec<Field>,
    pub items: Vec<Entry>,
    pub updated: Timestamp,
}

#[derive(Clone)]
pub struct Field {
    pub id: u64,
    pub name: String,
    pub kind: &'static str,
    /// Whether it is one of the issue that the board only shows.
    pub of_issue: bool,
    pub options: Vec<&'static str>,
}

#[derive(Clone)]
pub enum Content {
    Issue(u64),
    Draft(String, String),
}

#[derive(Clone)]
pub struct Entry {
    pub id: u64,
    pub content: Content,
    pub archived: bool,
    /// By the id of the field. That of a choice is the name of what is chosen.
    pub values: BTreeMap<u64, Value>,
    pub created: Timestamp,
    pub by: String,
}

impl Board {
    pub fn field(&self, name: &str) -> u64 {
        let found = self.fields.iter().find(|one| one.name == name);
        found.unwrap().id
    }

    pub fn item(&mut self, id: u64) -> Option<&mut Entry> {
        self.items.iter_mut().find(|one| one.id == id)
    }
}

/// The boards there are: one of the person's, one public one of theirs, and one
/// of an organization.
pub fn boards() -> Vec<Board> {
    let field = |id, name: &str, kind, of_issue| Field {
        id,
        name: name.into(),
        kind,
        of_issue,
        options: match kind {
            "SINGLE_SELECT" => vec!["Todo", "In Progress", "Done"],
            _ => Vec::new(),
        },
    };
    let board = |id, owner: &str, number, title: &str, public| Board {
        id,
        owner: owner.into(),
        number,
        title: title.into(),
        public,
        closed: false,
        fields: vec![
            field(id * 100 + 1, "Title", "TITLE", false),
            field(id * 100 + 2, "Status", "SINGLE_SELECT", false),
            field(id * 100 + 3, "Due", "DATE", false),
            field(id * 100 + 4, "Note", "TEXT", false),
            field(id * 100 + 5, "Severity", "SINGLE_SELECT", true),
            field(id * 100 + 6, "Tags", "MULTI_SELECT", false),
        ],
        items: Vec::new(),
        updated: now(),
    };
    vec![
        board(77, "rin", 4, "Errands", false),
        board(78, "rin", 5, "Open errands", true),
        board(79, "acme", 1, "Printing", false),
    ]
}

/// The name an option goes by in a request.
fn option_id(name: &str) -> String {
    format!("o{}", name.to_lowercase().replace(' ', "-"))
}

impl Room {
    pub fn board(&mut self, id: u64) -> &mut Board {
        self.boards.iter_mut().find(|one| one.id == id).unwrap()
    }
}

impl Hub {
    /// Puts something on a board, and nobody is told yet.
    pub fn put(&self, board: u64, content: Content, by: &str) -> u64 {
        let mut room = self.room.lock().unwrap();
        let id = room.next();
        let entry = Entry {
            id,
            content,
            archived: false,
            values: BTreeMap::new(),
            created: now(),
            by: by.into(),
        };
        room.board(board).items.push(entry);
        id
    }

    pub fn draft(&self, board: u64, title: &str) -> u64 {
        self.put(
            board,
            Content::Draft(title.into(), format!("About {title}")),
            "rin",
        )
    }

    /// Somebody sets a field of an item.
    pub fn set(&self, board: u64, item: u64, field: &str, value: Value) {
        let mut room = self.room.lock().unwrap();
        let board = room.board(board);
        let field = board.field(field);
        let item = board.item(item).unwrap();
        item.values.insert(field, value);
    }

    /// Boards that were changed later than every other, and are closed.
    pub fn close_many_boards(&self, count: usize) {
        let mut room = self.room.lock().unwrap();
        for _ in 0..count {
            let mut board = boards().remove(0);
            board.id = room.next();
            board.number = board.id;
            board.closed = true;
            board.updated = now() + jiff::SignedDuration::from_mins(5);
            room.boards.push(board);
        }
    }

    /// Somebody names a draft anew.
    pub fn rename(&self, board: u64, item: u64, title: &str) {
        let mut room = self.room.lock().unwrap();
        let item = room.board(board).item(item).unwrap();
        item.content = Content::Draft(title.into(), "About Ink".into());
    }

    pub fn archive(&self, board: u64, item: u64, is_archived: bool) {
        let mut room = self.room.lock().unwrap();
        room.board(board).item(item).unwrap().archived = is_archived;
    }

    /// Somebody takes an item off a board.
    pub fn take(&self, board: u64, item: u64) {
        let mut room = self.room.lock().unwrap();
        room.board(board).items.retain(|one| one.id != item);
    }

    pub fn add_field(&self, board: u64, name: &str, kind: &'static str) {
        let mut room = self.room.lock().unwrap();
        let id = room.next();
        room.board(board).fields.push(Field {
            id,
            name: name.into(),
            kind,
            of_issue: false,
            options: Vec::new(),
        });
    }

    /// What an item of a board has in a field.
    pub fn value(&self, board: u64, item: u64, field: &str) -> Value {
        let mut room = self.room.lock().unwrap();
        let board = room.board(board);
        let field = board.field(field);
        let item = board.item(item).unwrap();
        item.values.get(&field).cloned().unwrap_or_default()
    }

    fn entry_of(&self, room: &Room, board: &Board, entry: &Entry) -> Value {
        let people = |all: &[String]| -> Vec<Value> {
            let one = |login: &String| json!({ "login": login, "databaseId": id_of(login) });
            all.iter().map(one).collect()
        };
        let (kind, content) = match &entry.content {
            Content::Draft(title, body) => (
                "DRAFT_ISSUE",
                json!({ "__typename": "DraftIssue", "title": title, "body": body,
                        "assignees": { "nodes": [] } }),
            ),
            Content::Issue(id) => {
                let issue = room.issues.iter().find(|one| one.id == *id).unwrap();
                let kind = match issue.pull {
                    Some(_) => ("PULL_REQUEST", "PullRequest"),
                    None => ("ISSUE", "Issue"),
                };
                let content = json!({
                    "__typename": kind.1, "title": issue.title, "number": issue.number,
                    "url": format!("https://github.example/{}/{}", issue.repo, issue.number),
                    "closed": issue.state == "closed",
                    "repository": { "nameWithOwner": issue.repo },
                    "assignees": { "nodes": people(&issue.assignees) },
                });
                (kind.0, content)
            }
        };
        let title = json!({
            "__typename": "ProjectV2ItemFieldTextValue", "text": content["title"],
            "field": { "databaseId": board.field("Title") },
        });
        let there = entry.values.iter().filter_map(|(id, value)| {
            Some((board.fields.iter().find(|one| one.id == *id)?, value))
        });
        let values = there.map(|(field, value)| {
            let id = field.id;
            let (kind, name) = match field.kind {
                _ if field.of_issue => ("ProjectV2ItemIssueFieldValue", ""),
                "SINGLE_SELECT" => ("ProjectV2ItemFieldSingleSelectValue", "name"),
                "MULTI_SELECT" => ("ProjectV2ItemFieldMultiSelectValue", "options"),
                "DATE" => ("ProjectV2ItemFieldDateValue", "date"),
                "NUMBER" => ("ProjectV2ItemFieldNumberValue", "number"),
                _ => ("ProjectV2ItemFieldTextValue", "text"),
            };
            match name {
                "" => json!({ "__typename": kind, "field": { "databaseId": id },
                              "issueFieldValue": { "optionId": value.as_str().map(option_id) } }),
                name => json!({ "__typename": kind, name: value,
                                "optionId": value.as_str().map(option_id),
                                "field": { "databaseId": id } }),
            }
        });
        json!({
            "id": format!("PVTI_{}", entry.id), "fullDatabaseId": entry.id.to_string(),
            "project": { "id": format!("PVT_{}", board.id) },
            "isArchived": entry.archived, "type": kind, "createdAt": entry.created,
            "creator": { "__typename": user(&entry.by)["type"], "login": entry.by,
                         "databaseId": id_of(&entry.by) },
            "content": content,
            "fieldValues": { "nodes": std::iter::once(title).chain(values).collect::<Vec<_>>() },
        })
    }

    fn board_of(&self, board: &Board) -> Value {
        let fields = board.fields.iter().map(|one| {
            let mut field = json!({
                "databaseId": one.id, "name": one.name, "dataType": one.kind,
                "isIssueField": one.of_issue,
            });
            if one.kind == "SINGLE_SELECT" {
                let options = one.options.iter();
                field["options"] = options
                    .map(|name| json!({ "id": option_id(name), "name": name }))
                    .collect();
            }
            field
        });
        json!({
            "id": format!("PVT_{}", board.id), "fullDatabaseId": board.id.to_string(),
            "number": board.number, "title": board.title, "public": board.public,
            "closed": board.closed,
            "url": format!("https://github.example/{}/projects/{}", board.owner, board.number),
            "owner": { "databaseId": id_of(&board.owner) },
            "fields": { "nodes": fields.collect::<Vec<_>>() },
        })
    }

    /// Answers a query, which it knows by its name.
    pub fn answer_query(&self, sent: &Value) -> Value {
        let query = sent["query"].as_str().unwrap();
        let name = query.trim_start().strip_prefix("query ").unwrap();
        let name = name.split(['(', ' ']).next().unwrap();
        let given = &sent["variables"];
        let room = self.room.lock().unwrap();
        let no =
            |kind: &str| json!({ "data": null, "errors": [{ "type": kind, "message": "no" }] });
        let scopes = room.scopes.unwrap_or_default();
        let may_read = scopes
            .split(", ")
            .any(|one| ["project", "read:project"].contains(&one));
        if !may_read {
            return no("INSUFFICIENT_SCOPES");
        }
        if room.boards_break {
            return no("INTERNAL");
        }
        match name {
            "Boards" => {
                let own = room.boards.iter().filter(|one| one.owner == "rin");
                let mut own: Vec<&Board> = own.collect();
                own.sort_by_key(|one| std::cmp::Reverse(one.updated));
                let from: usize = given["after"]
                    .as_str()
                    .map_or(0, |one| one.parse().unwrap());
                let to = (from + 100).min(own.len());
                let shown: Vec<Value> =
                    own[from..to].iter().map(|one| self.board_of(one)).collect();
                json!({ "data": { "viewer": { "databaseId": id_of("rin"), "projectsV2": {
                    "nodes": shown,
                    "pageInfo": { "hasNextPage": to < own.len(), "endCursor": to.to_string() },
                } } } })
            }
            "Places" => {
                let is_it = |one: &Entry| match one.content {
                    Content::Issue(id) => given["content"] == format!("I_{id}"),
                    Content::Draft(..) => false,
                };
                let on = room
                    .boards
                    .iter()
                    .filter(|board| board.items.iter().any(is_it));
                let on =
                    on.map(|one| json!({ "project": { "fullDatabaseId": one.id.to_string() } }));
                json!({ "data": { "node": { "projectItems": { "nodes": on.collect::<Vec<_>>() } } } })
            }
            "Board" => {
                let owner = given["owner"].as_str().unwrap();
                if id_of(owner) == 9 {
                    return json!({ "data": { "repositoryOwner": null } });
                }
                let found = room
                    .boards
                    .iter()
                    .find(|one| one.owner == owner && given["number"] == one.number);
                match found {
                    Some(board) => json!({ "data": { "repositoryOwner": {
                        "databaseId": id_of(owner), "projectV2": self.board_of(board) } } }),
                    None => no("NOT_FOUND"),
                }
            }
            "Items" => {
                let of = |one: &&Board| given["board"] == format!("PVT_{}", one.id);
                let Some(board) = room.boards.iter().find(of) else {
                    return no("NOT_FOUND");
                };
                let from: usize = match given["after"].as_str() {
                    Some(after) => after.parse().unwrap(),
                    None => 0,
                };
                let states = given["states"].as_array().unwrap();
                let is_asked = |one: &&Entry| {
                    let state = if one.archived {
                        "ARCHIVED"
                    } else {
                        "NOT_ARCHIVED"
                    };
                    states.iter().any(|asked| asked == state)
                };
                let items: Vec<&Entry> = board.items.iter().filter(is_asked).collect();
                let to = (from + 100).min(items.len());
                let shown = items[from..to].iter();
                let shown = shown.map(|one| self.entry_of(&room, board, one));
                json!({ "data": { "node": { "items": {
                    "nodes": shown.collect::<Vec<_>>(),
                    "pageInfo": { "hasNextPage": to < items.len(),
                                  "endCursor": to.to_string() },
                } } } })
            }
            "Some" => {
                let shown = given["items"].as_array().unwrap().iter().map(|id| {
                    let of = |board: &Board| {
                        let found = board.items.iter();
                        let mut found = found.filter(|one| *id == format!("PVTI_{}", one.id));
                        found.next().map(|one| self.entry_of(&room, board, one))
                    };
                    room.boards.iter().find_map(of).unwrap_or_default()
                });
                let shown: Vec<Value> = shown.collect();
                let mut answer = json!({ "data": { "nodes": shown } });
                if shown.iter().any(Value::is_null) {
                    answer["errors"] = no("NOT_FOUND")["errors"].clone();
                }
                answer
            }
            other => panic!("nobody asks for {other}"),
        }
    }

    /// Does what a tool for boards does, and says so as GitHub's server does.
    pub fn use_boards(&self, name: &str, given: &Value, fault: Option<Fault>) -> (u16, String) {
        let came = self.use_board(name, given, fault);
        let beside = match name {
            "projects_write" => self.room.lock().unwrap().beside.take(),
            _ => None,
        };
        if let Some((board, item, field, value)) = beside {
            self.set(board, item, field, value);
        }
        came
    }

    fn use_board(&self, name: &str, given: &Value, fault: Option<Fault>) -> (u16, String) {
        let owner = given["owner"].as_str().unwrap_or_default();
        let number = given["project_number"].as_f64().unwrap_or_default();
        let method = given["method"].as_str().unwrap();
        let mut room = self.room.lock().unwrap();
        let refused = |status: u16, method: &str, path: &str| {
            let why = axum::http::StatusCode::from_u16(status).unwrap();
            let at = format!("{}/users/{owner}/projectsV2/{number}{path}", self.api());
            (status, format!("failed to do it: {method} {at}: {why} []"))
        };
        if method == "create_project" {
            let (id, number) = (room.next(), room.next());
            let title = given["title"].as_str().unwrap();
            let mut made = boards().remove(0);
            made.id = id;
            made.number = number;
            made.owner = owner.into();
            made.title = title.into();
            room.boards.push(made);
            let made = json!({ "id": format!("PVT_{id}"), "number": number, "title": title,
                               "url": format!("https://github.example/{owner}/projects/{number}") });
            return (200, made.to_string());
        }
        let found = room
            .boards
            .iter()
            .position(|one| one.owner == owner && one.number as f64 == number);
        let Some(at) = found else {
            return refused(404, "GET", "");
        };
        if name != "projects_write" {
            let board = &room.boards[at];
            let shown = match method {
                "list_project_items" => board
                    .items
                    .iter()
                    .map(|one| self.entry_of(&room, board, one))
                    .collect(),
                _ => self.board_of(board),
            };
            return (200, shown.to_string());
        }
        let resolved = |board: &Board| -> Result<(u64, Value), (u16, String)> {
            let asked = &given["updated_field"];
            let named = |one: &&Field| match asked["name"].as_str() {
                Some(name) => one.name.eq_ignore_ascii_case(name),
                None => asked["id"] == one.id,
            };
            let Some(field) = board.fields.iter().find(named) else {
                let why = json!({ "error": "field_not_found", "name": asked["name"] });
                return Err((400, why.to_string()));
            };
            let chosen = |one: &&&str| {
                asked["value"]
                    .as_str()
                    .is_some_and(|value| one.eq_ignore_ascii_case(value) || option_id(one) == value)
            };
            let value = match field.kind {
                "SINGLE_SELECT" => json!(field.options.iter().find(chosen)),
                "MULTI_SELECT" if asked["value"].is_array() => {
                    // In the order of the field, whatever was asked for.
                    let mut ids = asked["value"].as_array().unwrap().clone();
                    ids.sort_by_key(|id| id.to_string());
                    ids.iter().map(|id| json!({ "id": id })).collect()
                }
                _ => asked["value"].clone(),
            };
            Ok((field.id, value))
        };
        let whole = |value: &Value| value.as_f64().map(|one| one as u64);
        match method {
            "add_project_item" => {
                let repo = format!(
                    "{}/{}",
                    given["item_owner"].as_str().unwrap(),
                    given["item_repo"].as_str().unwrap()
                );
                let asked = whole(&given["issue_number"]).or(whole(&given["pull_request_number"]));
                let of =
                    |one: &&super::github::Issue| one.repo == repo && Some(one.number) == asked;
                let issue = room.issues.iter().find(of).unwrap().id;
                let there = room.boards[at]
                    .items
                    .iter()
                    .find(|one| matches!(one.content, Content::Issue(id) if id == issue))
                    .map(|one| one.id);
                let id = there.unwrap_or_else(|| {
                    let id = room.next();
                    let status = room.boards[at].field("Status");
                    let is_automated = room.is_automated;
                    let values = is_automated.then(|| (status, json!("Todo")));
                    room.boards[at].items.push(Entry {
                        id,
                        content: Content::Issue(issue),
                        archived: false,
                        values: values.into_iter().collect(),
                        created: now(),
                        by: "rin".into(),
                    });
                    id
                });
                let made = json!({ "id": format!("PVTI_{id}"), "message": "Successfully added",
                                   "full_database_id": id.to_string(), "item_id": id });
                (200, made.to_string())
            }
            "update_project_item" => {
                let path = "/items/1";
                if let Some(Fault::Refuses(status)) = fault {
                    return refused(status, "PATCH", path);
                }
                let board = &mut room.boards[at];
                let (field, value) = match resolved(board) {
                    Ok(found) => found,
                    Err(why) => return why,
                };
                let Some(item) = whole(&given["item_id"]).and_then(|id| board.item(id)) else {
                    return refused(404, "PATCH", path);
                };
                match value {
                    Value::Null => item.values.remove(&field),
                    value => item.values.insert(field, value),
                };
                let id = item.id;
                (
                    200,
                    json!({ "id": id, "node_id": format!("PVTI_{id}") }).to_string(),
                )
            }
            "update_project_items" => {
                let (unclear, fails) = (room.unclear, room.fails);
                let board = &mut room.boards[at];
                let (field, value) = match resolved(board) {
                    Ok(found) => found,
                    Err(why) => return why,
                };
                let mut results = Vec::new();
                for one in given["items"].as_array().unwrap() {
                    let id = whole(&one["item_id"])
                        .or_else(|| one["node_id"].as_str()?.strip_prefix("PVTI_")?.parse().ok());
                    let asked = id.filter(|_| id != fails);
                    let done = asked.and_then(|id| board.item(id)).map(|item| {
                        item.values.insert(field, value.clone());
                    });
                    results.push(if id.is_some() && id == unclear {
                        "unknown"
                    } else if done.is_some() {
                        "succeeded"
                    } else {
                        "failed"
                    });
                }
                let count = |what: &str| results.iter().filter(|one| **one == what).count();
                let done = count("succeeded");
                let told = json!({ "total": results.len(), "succeeded": done,
                                   "unknown": count("unknown"), "failed": count("failed"),
                                   "results": results });
                (if done == 0 { 400 } else { 200 }, told.to_string())
            }
            "delete_project_item" => {
                let board = &mut room.boards[at];
                let id = whole(&given["item_id"]);
                let before = board.items.len();
                board.items.retain(|one| Some(one.id) != id);
                match board.items.len() < before {
                    true => (200, "project item successfully deleted".into()),
                    false => refused(404, "DELETE", "/items/1"),
                }
            }
            _ => (200, "{}".into()),
        }
    }
}
