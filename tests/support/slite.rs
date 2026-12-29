//! A stand-in for Slite. It knows only what its documentation says, and none
//! of it was compared with the real one.

use akasha_gate::slite::Slite;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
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
    last: u64,
}

#[derive(Clone)]
pub struct Shelves {
    pub room: Arc<Mutex<Room>>,
    api: String,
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
            api: format!("http://{}/v1", listener.local_addr().unwrap()),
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
        Arc::new(Slite::at(self.api.clone(), Duration::from_millis(30)))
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
                assert_eq!(of("format"), Some("md"));
                let found = self.get(id).filter(|one| !self.bare.contains(&one.id));
                found.map_or(missing, |note| {
                    let mut shown = self.show(note);
                    shown["content"] = note.text.clone().into();
                    (200, shown)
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
                    text: text("markdown"),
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
                for (field, place) in [("title", &mut note.title), ("markdown", &mut note.text)] {
                    if let Some(text) = sent[field].as_str() {
                        *place = text.into();
                    }
                }
                note.edited = now();
                (200, self.show(&self.notes[at]))
            }
            _ => missing,
        }
    }
}

async fn answer(
    State(shelves): State<Shelves>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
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
