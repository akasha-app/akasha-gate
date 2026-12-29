//! A stand-in for Slite. It knows only what its documentation says, and none
//! of it was compared with the real one.

use akasha_gate::slite::Slite;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const TOKEN: &str = "slite-test";
const A_PAGE: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    LosesTheAnswer,
    Breaks,
}

#[derive(Clone)]
pub struct Note {
    pub id: String,
    pub parent: Option<String>,
    pub title: String,
    pub text: String,
    pub created: Timestamp,
    pub edited: Timestamp,
    pub archived: bool,
}

pub type Meanwhile = Box<dyn FnOnce(&mut Room) + Send>;

#[derive(Default)]
pub struct Room {
    pub notes: Vec<Note>,
    /// Notes the search does not know.
    pub unindexed: Vec<String>,
    /// Channels that only show as what a note lies in.
    pub bare: Vec<String>,
    /// What the next request that changes something meets.
    pub fault: Option<Fault>,
    /// What happens just before the request is answered that is the last to
    /// name this, as often as it says.
    pub meanwhile: Option<(String, usize, Meanwhile)>,
    /// What names this is never answered.
    pub broken: Option<String>,
    /// Who gives the leave to edit, where that is not the person.
    pub allows: Option<String>,
    /// What the server speaks, where that is not what it is asked for.
    pub speaks: Option<&'static str>,
    /// Whether it answers over a stream that it keeps open.
    pub streams: bool,
    /// Who signs in anew hears nothing until this says so.
    pub holds: Option<Arc<tokio::sync::Notify>>,
    /// What it answers an edit with that it did not make.
    pub answers: Option<Value>,
    /// Edits as they came.
    pub edits: Vec<Value>,
    /// What opens it, each only until the next is given.
    pub refresh: String,
    pub access: String,
    /// The clients, with where each is sent back to and its challenge.
    clients: Vec<(String, String, String)>,
    last: u64,
}

#[derive(Clone)]
pub struct Shelves {
    pub room: Arc<Mutex<Room>>,
    site: String,
}

pub fn now() -> Timestamp {
    Timestamp::now()
}

pub fn ago(minutes: i64) -> Timestamp {
    now() - SignedDuration::from_mins(minutes)
}

impl Shelves {
    /// With the channels `Handbook` and `Office`.
    pub async fn open() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let shelves = Self {
            site: format!("http://{}", listener.local_addr().unwrap()),
            room: Arc::default(),
        };
        for (id, title) in [("handbook", "Handbook"), ("office", "Office")] {
            shelves.put(id, None, title, ago(600));
        }
        let router = axum::Router::new()
            .fallback(answer)
            .with_state(shelves.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        shelves
    }

    pub fn connector(&self) -> Arc<Slite> {
        Arc::new(Slite::at(&self.site, Duration::from_millis(30)))
    }

    /// The person allows what the link asks for. Returns its state and a code.
    pub fn allow(&self, link: &str) -> (String, String) {
        let url = reqwest::Url::parse(link).unwrap();
        assert!(link.starts_with(&format!("{}/api/mcp/oauth/auth?", self.site)));
        let asked: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!(asked["response_type"], "code");
        assert_eq!(asked["code_challenge_method"], "S256");
        assert_eq!(asked["resource"], format!("{}/mcp", self.site));
        assert!(asked["scope"].contains("offline_access"));
        let mut room = self.room.lock().unwrap();
        let client = room
            .clients
            .iter_mut()
            .find(|one| one.0 == asked["client_id"])
            .unwrap();
        assert_eq!(client.1, asked["redirect_uri"]);
        client.2 = asked["code_challenge"].clone();
        (asked["state"].clone(), format!("code-{}", client.0))
    }

    fn put(&self, id: &str, parent: Option<&str>, title: &str, at: Timestamp) {
        self.room.lock().unwrap().notes.push(Note {
            id: id.into(),
            parent: parent.map(Into::into),
            title: title.into(),
            text: format!("About {title}"),
            created: at,
            edited: at,
            archived: false,
        });
    }

    /// Somebody writes a note.
    pub fn note(&self, parent: &str, title: &str, at: Timestamp) -> String {
        let id = {
            let mut room = self.room.lock().unwrap();
            room.last += 1;
            format!("n-{}", room.last)
        };
        self.put(&id, Some(parent), title, at);
        id
    }

    pub fn change(&self, note: &str, change: impl FnOnce(&mut Note)) {
        let mut room = self.room.lock().unwrap();
        let found = room.notes.iter_mut().find(|one| one.id == note).unwrap();
        found.edited = now();
        change(found);
    }

    pub fn find(&self, title: &str) -> Vec<Note> {
        let room = self.room.lock().unwrap();
        let found = room.notes.iter().filter(|one| one.title == title);
        found.cloned().collect()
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

    fn get(&self, id: &str) -> Option<&Note> {
        self.notes.iter().find(|one| one.id == id)
    }

    fn above(&self, note: &Note) -> Vec<&Note> {
        let mut above = Vec::new();
        let mut next = note.parent.as_deref();
        while let Some(parent) = next.and_then(|id| self.get(id)) {
            above.insert(0, parent);
            next = parent.parent.as_deref();
        }
        above
    }

    fn sign(&mut self, path: &str, body: &[u8], site: &str) -> (u16, Value) {
        let refused = |why| (400, json!({ "error": why }));
        self.last += 1;
        let next = self.last;
        if path.ends_with("/register") {
            let asked: Value = serde_json::from_slice(body).unwrap();
            assert_eq!(asked["token_endpoint_auth_method"], "none");
            let back = asked["redirect_uris"][0].as_str().unwrap().to_owned();
            let client = format!("client-{next}");
            self.clients.push((client.clone(), back, String::new()));
            return (201, json!({ "client_id": client }));
        }
        let form = format!("http://form/?{}", std::str::from_utf8(body).unwrap());
        let form = reqwest::Url::parse(&form).unwrap();
        let form: BTreeMap<String, String> = form.query_pairs().into_owned().collect();
        assert_eq!(form["resource"], format!("{site}/mcp"));
        let client = &form["client_id"];
        let (_, back, challenge) = self.clients.iter().find(|one| one.0 == *client).unwrap();
        if form["grant_type"] == "refresh_token" {
            if form["refresh_token"] != self.refresh {
                return refused("invalid_grant");
            }
        } else {
            let made = URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes()));
            if form["code"] != format!("code-{client}") || made != *challenge {
                return refused("invalid_grant");
            }
            assert_eq!(form["redirect_uri"], *back);
        }
        self.refresh = format!("refresh-{next}");
        self.access = format!("access-{next}");
        let who = self.allows.as_deref().unwrap_or("Rin@example.com");
        let who = json!({ "iss": site, "aud": client, "email": who }).to_string();
        let given = json!({
            "access_token": self.access, "refresh_token": self.refresh, "expires_in": 3600,
            "id_token": format!("e30.{}.c2ln", URL_SAFE_NO_PAD.encode(who)),
        });
        (200, given)
    }

    /// Makes every edit, or none.
    fn edit(&mut self, asked: &Value) -> Option<()> {
        let at = self
            .notes
            .iter()
            .position(|one| asked["noteId"] == one.id)?;
        let mut lines: Vec<String> = shown(&self.notes[at].text)
            .lines()
            .map(Into::into)
            .collect();
        for edit in asked["edits"].as_array()? {
            let text = edit["sliteml"].as_str().unwrap_or_default();
            let mut new: Vec<String> = Vec::new();
            for line in text.lines() {
                self.last += 1;
                new.push(named(line, &format!("new-{}", self.last)));
            }
            let place = |field: &str| block(&lines, edit[field].as_str()?);
            match edit["op"].as_str()? {
                "insert" if edit["afterBlockId"].is_string() => {
                    let to = place("afterBlockId")?.1;
                    lines.splice(to..to, new);
                }
                "insert" if edit["beforeBlockId"].is_string() => {
                    let to = place("beforeBlockId")?.0;
                    lines.splice(to..to, new);
                }
                "insert" => lines.extend(new),
                "modifyRange" => {
                    let range = place("startBlockId")?.0..place("endBlockId")?.1;
                    lines.splice(range, new);
                }
                "remove" => {
                    for id in edit["blockIds"].as_array()? {
                        let (from, to) = block(&lines, id.as_str()?)?;
                        lines.drain(from..to);
                    }
                }
                _ => return None,
            }
        }
        self.notes[at].text = lines.join("\n");
        self.notes[at].edited = now();
        Some(())
    }

    /// Answers a call of the server that takes edits.
    fn serve(&mut self, headers: &HeaderMap, asked: &Value) -> (u16, Value) {
        let has = |name: &str| headers.get(name).and_then(|one| one.to_str().ok());
        if has("authorization") != Some(&format!("Bearer {}", self.access)) {
            return (401, json!({}));
        }
        assert!(has("accept").unwrap().contains("text/event-stream"));
        let version = self.speaks.unwrap_or("2025-06-18");
        let method = asked["method"].as_str().unwrap();
        if method != "initialize" {
            assert_eq!(has("mcp-session-id"), Some("s-1"));
            assert_eq!(has("mcp-protocol-version"), Some(version));
        }
        let result = match method {
            "initialize" => json!({ "protocolVersion": version, "capabilities": {},
                                    "serverInfo": { "name": "slite", "version": "1" } }),
            "notifications/initialized" => return (202, Value::Null),
            "tools/call" => {
                assert_eq!(asked["params"]["name"], "edit-document");
                let edit = &asked["params"]["arguments"];
                self.edits.push(edit.clone());
                match self.answers.take() {
                    Some(answer) => answer,
                    None => {
                        let is_made = self.edit(edit).is_some();
                        json!({ "content": [{ "type": "text", "text": "?" }],
                                "isError": !is_made })
                    }
                }
            }
            _ => return (400, json!({})),
        };
        (
            200,
            json!({ "jsonrpc": "2.0", "id": asked["id"], "result": result }),
        )
    }

    fn show(&self, note: &Note) -> Value {
        json!({
            "id": note.id, "title": note.title, "parentNoteId": note.parent,
            "url": format!("https://slite.example/{}", note.id),
            "createdAt": note.created, "updatedAt": note.edited, "lastEditedAt": note.edited,
            "archivedAt": note.archived.then_some(note.edited),
        })
    }

    fn hit(&self, note: &Note) -> Value {
        let above = self.above(note).into_iter();
        json!({
            "id": note.id, "title": note.title, "type": "rich_text", "highlight": "",
            "lastEditedAt": note.edited, "updatedAt": note.edited,
            "archivedAt": note.archived.then_some(note.edited),
            "parentNotes": above.map(|one| json!({ "id": one.id, "title": one.title }))
                .collect::<Value>(),
        })
    }

    fn handle(
        &mut self,
        method: &Method,
        path: &[&str],
        query: &BTreeMap<String, String>,
        sent: &Value,
    ) -> (u16, Value) {
        let of = |name: &str| query.get(name).map(String::as_str);
        let number = |name: &str, other| of(name).map_or(other, |text| text.parse().unwrap());
        let missing = (404, json!({ "message": "not found" }));
        match (method.as_str(), path) {
            ("GET", ["me"]) => {
                let me = json!({ "email": "rin@example.com", "displayName": "Rin",
                                 "organizationDomain": "press", "organizationName": "Press" });
                (200, me)
            }
            ("GET", ["notes"]) => {
                assert_eq!(of("orderBy"), Some("lastEditedAt_DESC"));
                let mut found: Vec<&Note> = self.notes.iter().collect();
                found.retain(|one| {
                    of("parentNoteId").is_none_or(|id| one.parent.as_deref() == Some(id))
                });
                found.sort_by_key(|one| std::cmp::Reverse(one.edited));
                let from: usize = number("cursor", 0);
                let page = found.iter().skip(from).take(A_PAGE);
                let more = found.len() > from + A_PAGE;
                let page = json!({
                    "notes": page.map(|one| self.show(one)).collect::<Value>(),
                    "total": found.len(), "hasNextPage": more,
                    "nextCursor": more.then(|| (from + A_PAGE).to_string()),
                });
                (200, page)
            }
            ("GET", ["notes", id]) => {
                assert_eq!(
                    (of("format"), of("compact")),
                    (Some("sliteml"), Some("true"))
                );
                let found = self.get(id).filter(|one| !self.bare.contains(&one.id));
                found.map_or(missing, |note| {
                    let mut found = self.show(note);
                    found["content"] = shown(&note.text).into();
                    (200, found)
                })
            }
            ("GET", ["search-notes"]) => {
                let after: Option<Timestamp> = of("lastEditedAfter").map(|at| at.parse().unwrap());
                let words = of("query").unwrap_or_default();
                let mut found: Vec<&Note> = self.notes.iter().collect();
                found.retain(|one| {
                    let above = self.above(one);
                    one.title.contains(words)
                        && !self.unindexed.contains(&one.id)
                        && !self.bare.contains(&one.id)
                        && (!one.archived || of("includeArchived") == Some("true"))
                        && after.is_none_or(|after| one.edited > after)
                        && of("parentNoteId")
                            .is_none_or(|id| above.iter().any(|parent| parent.id == id))
                });
                let size: usize = number("hitsPerPage", 20);
                assert!((1..=100).contains(&size));
                let page: usize = number("page", 0);
                let hits = found.iter().skip(page * size).take(size);
                let hits: Value = hits.map(|one| self.hit(one)).collect();
                let pages = found.len().div_ceil(size);
                (200, json!({ "hits": hits, "nbPages": pages, "page": page }))
            }
            ("POST", ["notes"]) => {
                self.last += 1;
                let text = |field: &str| sent[field].as_str().unwrap().to_owned();
                let note = Note {
                    id: format!("n-{}", self.last),
                    parent: Some(text("parentNoteId")),
                    title: text("title"),
                    text: text("sliteml"),
                    created: now(),
                    edited: now(),
                    archived: false,
                };
                self.notes.push(note.clone());
                (200, self.show(&note))
            }
            ("PUT", ["notes", id]) => {
                let Some(at) = self.notes.iter().position(|one| one.id == *id) else {
                    return missing;
                };
                let note = &mut self.notes[at];
                assert_eq!(
                    sent.as_object().unwrap().len(),
                    1,
                    "only a title is replaced"
                );
                note.title = sent["title"].as_str().unwrap().into();
                note.edited = now();
                (200, self.show(&self.notes[at]))
            }
            _ => missing,
        }
    }
}

/// A line with this name, unless it carries one or needs none.
fn named(line: &str, id: &str) -> String {
    let has_none = !line.trim().is_empty()
        && !line.trim_start().starts_with("</")
        && !line.starts_with('<')
        && !line.ends_with(" */}");
    match has_none {
        true => format!("{line} {{/* #{id} */}}"),
        false => line.into(),
    }
}

/// A text with a name for each of its lines.
fn shown(text: &str) -> String {
    let lines = text.lines().enumerate();
    let lines: Vec<String> = lines
        .map(|(at, line)| named(line, &format!("b{}", at + 1)))
        .collect();
    lines.join("\n")
}

/// The lines of a block, from the first to behind the last.
fn block(lines: &[String], id: &str) -> Option<(usize, usize)> {
    let mark = format!("{{/* #{id} */}}");
    let attribute = format!(" id=\"{id}\"");
    let from = lines.iter().position(|line| {
        line.ends_with(&mark) || line.starts_with('<') && line.contains(&attribute)
    })?;
    if lines[from].ends_with(&mark) {
        return Some((from, from + 1));
    }
    let name = lines[from][1..].split(' ').next()?;
    let closing = format!("</{name}>");
    let length = lines[from..]
        .iter()
        .position(|line| line.ends_with(&closing))?;
    Some((from, from + length + 1))
}

fn answer_as_server(shelves: &Shelves, headers: &HeaderMap, body: &[u8]) -> Response {
    let asked: Value = serde_json::from_slice(body).unwrap();
    let mut room = shelves.room.lock().unwrap();
    room.pass(&format!("/mcp {}", asked["method"].as_str().unwrap()));
    let fault = match asked["method"] == "tools/call" {
        true => room.fault.take(),
        false => None,
    };
    if fault == Some(Fault::Breaks) {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let (status, said) = room.serve(headers, &asked);
    if fault.is_some() {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let status = StatusCode::from_u16(status).unwrap();
    if said.is_null() {
        return status.into_response();
    }
    let session = [("mcp-session-id", "s-1")];
    if room.streams {
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/message", "params": {} });
        let events = format!(": hello\n\ndata: {note}\n\nevent: message\ndata: {said}\n\n");
        let first = futures_util::stream::iter([Ok::<_, std::io::Error>(events)]);
        let stays_open = futures_util::StreamExt::chain(first, futures_util::stream::pending());
        let kind = [("content-type", "text/event-stream")];
        let body = axum::body::Body::from_stream(stays_open);
        return (status, session, kind, body).into_response();
    }
    let kind = [("content-type", "application/json")];
    (status, session, kind, said.to_string()).into_response()
}

async fn answer(
    State(shelves): State<Shelves>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if uri.path() == "/mcp" {
        return answer_as_server(&shelves, &headers, &body);
    }
    if uri.path().starts_with("/api/mcp/oauth/") {
        let (status, given, holds) = {
            let mut room = shelves.room.lock().unwrap();
            let (status, given) = room.sign(uri.path(), &body, &shelves.site);
            (status, given, room.holds.take())
        };
        if let Some(holds) = holds {
            holds.notified().await;
        }
        return (StatusCode::from_u16(status).unwrap(), given.to_string()).into_response();
    }
    if headers
        .get("x-slite-api-key")
        .and_then(|one| one.to_str().ok())
        != Some(TOKEN)
    {
        return (StatusCode::UNAUTHORIZED, "{}").into_response();
    }
    let url = reqwest::Url::parse(&format!("http://shelves{uri}")).unwrap();
    let query = url.query_pairs().into_owned().collect();
    let path = url.path().strip_prefix("/v1/").unwrap();
    let path: Vec<&str> = path.split('/').collect();
    let sent = serde_json::from_slice(&body).unwrap_or_default();
    let mut room = shelves.room.lock().unwrap();
    room.pass(&uri.to_string());
    if let Some(broken) = &room.broken
        && uri.to_string().contains(broken.as_str())
    {
        return StatusCode::BAD_GATEWAY.into_response();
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
