//! Editing notes block by block, over Slite's MCP server: its REST API can only
//! replace a whole text.
//!
//! Only what is documented is relied on, which leaves out what an edit answers
//! with. Whether one was made is read from the note.

use crate::error::{GateError, Result};
use crate::rest::{PATIENCE, Trouble, asks_to_wait, before_sending, trouble_of};
use crate::service::Memory;
use reqwest::header::HeaderMap;
use reqwest::{RequestBuilder, Response};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, PoisonError, Weak};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// The name of the key that lets Gate edit.
pub(super) const KEY: &str = "editing";

/// What everybody who can read a note finds in its history.
pub(super) const TITLE: &str = "Edit through Akasha Gate";

/// The versions of the protocol that begin with a handshake. There are later
/// ones without. No document says which Slite speaks.
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];

const LARGEST: usize = 8 * 1024 * 1024;

/// Where Slite signs people in and takes edits, as it says in its metadata.
/// They are written down here so that no answer can lead a key elsewhere.
#[derive(Clone)]
pub(super) struct Addresses {
    pub issuer: String,
    pub authorize: String,
    pub token: String,
    pub register: String,
    pub server: String,
}

impl Default for Addresses {
    fn default() -> Self {
        Self::below("https://slite.com", "https://api.slite.com/mcp")
    }
}

impl Addresses {
    pub fn below(issuer: &str, server: &str) -> Self {
        let at = |what: &str| format!("{issuer}/api/mcp/oauth/{what}");
        Self {
            issuer: issuer.into(),
            authorize: at("auth"),
            token: at("token"),
            register: at("register"),
            server: server.into(),
        }
    }
}

pub(super) fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(PATIENCE)
        .user_agent("akasha-gate")
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| GateError::Configuration("no connection can be made"))
}

/// Sends a call and returns an answer that says it was taken.
pub(super) async fn call(call: RequestBuilder) -> Result<Response, Trouble> {
    let answer =
        call.send()
            .await
            .map_err(|error| match error.is_connect() || error.is_builder() {
                true => Trouble::NeverLeft,
                false => Trouble::Unclear,
            })?;
    let status = answer.status();
    if asks_to_wait(status, answer.headers()).is_some() {
        return Err(Trouble::Limited);
    }
    match status.is_success() {
        true => Ok(answer),
        false => Err(trouble_of(status)),
    }
}

pub(super) async fn json_of(answer: Response) -> Result<Value, Trouble> {
    let body = answer.bytes().await.map_err(|_| Trouble::Unclear)?;
    serde_json::from_slice(&body).map_err(|_| Trouble::Unclear)
}

/// The key as it is kept: what signs in anew, and as which program.
pub(super) fn key_of(client: &str, refresh: &str) -> String {
    json!({ "client": client, "refresh": refresh }).to_string()
}

struct Tokens {
    refresh: String,
    /// What opens the server, and until when.
    access: Option<(String, Instant)>,
}

/// The tokens in use, by the client they were given to. When a key is replaced,
/// two editors live for a moment, and each new token ends the one before.
#[derive(Default)]
pub(super) struct Leaves(std::sync::Mutex<HashMap<String, Weak<Mutex<Tokens>>>>);

impl Leaves {
    fn of(&self, client: &str, refresh: &str) -> Arc<Mutex<Tokens>> {
        let mut leaves = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        leaves.retain(|_, tokens| tokens.strong_count() > 0);
        if let Some(tokens) = leaves.get(client).and_then(Weak::upgrade) {
            return tokens;
        }
        let tokens = Arc::new(Mutex::new(Tokens {
            refresh: refresh.into(),
            access: None,
        }));
        leaves.insert(client.into(), Arc::downgrade(&tokens));
        tokens
    }
}

pub(super) struct Editor {
    http: reqwest::Client,
    addresses: Addresses,
    client: String,
    tokens: Arc<Mutex<Tokens>>,
    memory: Arc<dyn Memory>,
}

/// A connection to the server that takes edits.
pub(super) struct Desk<'a> {
    editor: &'a Editor,
    token: String,
    /// As agreed on, once that was done.
    version: Option<&'static str>,
    session: Option<String>,
}

impl Editor {
    pub fn new(
        addresses: Addresses,
        leaves: &Leaves,
        key: &str,
        memory: Arc<dyn Memory>,
    ) -> Result<Self> {
        let key: Value = serde_json::from_str(key).unwrap_or_default();
        let (Some(client), Some(refresh)) = (key["client"].as_str(), key["refresh"].as_str())
        else {
            return Err(GateError::Configuration("the key for editing is not one"));
        };
        Ok(Self {
            http: self::client()?,
            addresses,
            client: client.into(),
            tokens: leaves.of(client, refresh),
            memory,
        })
    }

    async fn token(&self, is_refused: bool) -> Result<String, Trouble> {
        let mut tokens = self.tokens.lock().await;
        if let Some((access, until)) = &tokens.access
            && !is_refused
            && Instant::now() < *until
        {
            return Ok(access.clone());
        }
        let asked = [
            ("grant_type", "refresh_token"),
            ("refresh_token", &tokens.refresh),
            ("client_id", &self.client),
            ("resource", &self.addresses.server),
        ];
        let answer = call(self.http.post(&self.addresses.token).form(&asked)).await;
        let given = json_of(answer.map_err(|trouble| match trouble {
            Trouble::Refused("invalid" | "unauthorized") => Trouble::Refused("signed_out"),
            trouble => trouble,
        })?)
        .await?;
        let access = given["access_token"]
            .as_str()
            .ok_or(Trouble::Refused("incomplete_answer"))?
            .to_owned();
        let lasts = given["expires_in"].as_u64().unwrap_or(60);
        // Some time passes until it is used.
        let until = Instant::now() + Duration::from_secs(lasts.min(86_400).saturating_sub(30));
        tokens.access = Some((access.clone(), until));
        if let Some(refresh) = given["refresh_token"].as_str()
            && refresh != tokens.refresh
        {
            tokens.refresh = refresh.into();
            // The one before may open nothing any more.
            self.memory
                .keep_key(KEY, &key_of(&self.client, refresh))
                .map_err(|_| Trouble::NeverLeft)?;
        }
        Ok(access)
    }

    /// Gets ready to send an edit. Nothing is changed yet, whatever goes wrong.
    pub async fn open(&self) -> Result<Desk<'_>, Trouble> {
        let first = before_sending(self.open_with(false).await);
        match first {
            Err(Trouble::Refused("unauthorized")) => before_sending(self.open_with(true).await),
            opened => opened,
        }
    }

    async fn open_with(&self, is_refused: bool) -> Result<Desk<'_>, Trouble> {
        let mut desk = Desk {
            editor: self,
            token: self.token(is_refused).await?,
            version: None,
            session: None,
        };
        let hello = json!({
            "protocolVersion": VERSIONS[0], "capabilities": {},
            "clientInfo": { "name": "akasha-gate", "version": env!("CARGO_PKG_VERSION") },
        });
        let (headers, welcome) = desk.ask("initialize", &hello).await?;
        let agreed = VERSIONS
            .iter()
            .find(|one| welcome["protocolVersion"] == **one);
        desk.version = Some(agreed.ok_or(Trouble::Refused("unknown_version"))?);
        desk.session = headers
            .get("mcp-session-id")
            .and_then(|id| id.to_str().ok())
            .map(Into::into);
        let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        call(desk.post(&ready)).await?;
        Ok(desk)
    }
}

impl Desk<'_> {
    fn post(&self, body: &Value) -> RequestBuilder {
        let mut call = self
            .editor
            .http
            .post(&self.editor.addresses.server)
            .bearer_auth(&self.token)
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(body.to_string());
        if let Some(version) = self.version {
            call = call.header("mcp-protocol-version", version);
        }
        if let Some(session) = &self.session {
            call = call.header("mcp-session-id", session);
        }
        call
    }

    /// Calls a method and returns its result.
    async fn ask(&self, method: &str, params: &Value) -> Result<(HeaderMap, Value), Trouble> {
        let asked = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let answer = call(self.post(&asked)).await?;
        let headers = answer.headers().clone();
        let kind = headers
            .get("content-type")
            .and_then(|one| one.to_str().ok());
        let is_stream = kind.is_some_and(|kind| kind.starts_with("text/event-stream"));
        let mut said = match is_stream {
            true => answer_among_events(answer).await?,
            false => json_of(answer).await?,
        };
        if said["id"] != 1 {
            return Err(Trouble::Unclear);
        }
        match said["error"]["code"].as_i64() {
            // What was asked makes no sense to the server.
            Some(-32602..=-32600) => Err(Trouble::Refused("invalid")),
            _ if said["result"].is_object() => Ok((headers, said["result"].take())),
            _ => Err(Trouble::Unclear),
        }
    }

    /// Makes these edits at once, or none of them. Returns whether the server
    /// says that it did.
    pub async fn edit(&self, note: &str, edits: &Value) -> Result<bool, Trouble> {
        let asked = json!({
            "name": "edit-document",
            "arguments": { "noteId": note, "edits": edits, "changeTitle": TITLE },
        });
        let (_, said) = self.ask("tools/call", &asked).await?;
        Ok(said["isError"] != true)
    }
}

/// The answer among what else the server sends. It may keep the stream open.
async fn answer_among_events(mut answer: Response) -> Result<Value, Trouble> {
    let mut heard = Vec::new();
    let mut read = 0;
    loop {
        let more = answer.chunk().await.map_err(|_| Trouble::Unclear)?;
        let is_over = more.is_none();
        heard.extend(more.unwrap_or_default());
        if heard.len() > LARGEST {
            return Err(Trouble::Unclear);
        }
        while let Some(end) = line_end(&heard[read..], is_over) {
            let line = String::from_utf8_lossy(&heard[read..read + end]).into_owned();
            // Every message is JSON, which fits into one line.
            if let Some(data) = line.trim_end().strip_prefix("data:")
                && let Ok(said) = serde_json::from_str::<Value>(data.trim_start())
                && said["id"] == 1
                && said["method"].is_null()
            {
                return Ok(said);
            }
            read += end;
        }
        if is_over {
            return Err(Trouble::Unclear);
        }
    }
}

/// How long the next whole line is, with its end.
fn line_end(heard: &[u8], is_over: bool) -> Option<usize> {
    let end = heard.iter().position(|byte| *byte == b'\n');
    let last = (is_over && !heard.is_empty()).then_some(heard.len());
    end.map(|at| at + 1).or(last)
}
