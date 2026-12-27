//! A stand-in for Slack: the Web API calls Gate makes, and the socket.
//!
//! It is as strict as the documentation: forms only, the right token for each
//! call, pages, and events that come again until they are confirmed.

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, post};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const BOT: &str = "xoxb-fictional-bot-token";
pub const APP: &str = "xapp-fictional-app-token";
pub const PERSON: &str = "URIN";
/// What the person makes at Slack to have an app made.
pub const CONFIGURATION: &str = "xoxe.xoxp-fictional-configuration-token";
pub const DIRECT: &str = "D1";

#[derive(Debug, Clone)]
pub enum Fault {
    /// Nothing happens, and the answer is lost.
    LostBefore,
    /// It happens, and the answer is lost.
    LostAfter,
    Status(u16),
    Error(&'static str),
    Limited,
    /// Too many calls, and Slack wants no more for long.
    LimitedForLong,
}

/// An app made from a definition.
#[derive(Debug, Clone)]
pub struct App {
    pub client: String,
    pub secret: String,
    pub definition: Value,
    /// What the person's browser brought back, until it is traded.
    code: Option<String>,
}

type Hook = Arc<dyn Fn(&str, bool) + Send + Sync>;

#[derive(Default)]
pub struct Room {
    pub messages: BTreeMap<String, Vec<Value>>,
    pub members: BTreeMap<String, Vec<String>>,
    pub faults: HashMap<String, VecDeque<Fault>>,
    pub calls: Vec<String>,
    pub no_metadata: bool,
    /// What the app was asked to show at which thread, in order.
    pub statuses: Vec<(String, String, String)>,
    /// What stands at a thread now.
    pub status: BTreeMap<(String, String), String>,
    /// What Slack says the app may do, where it says so.
    pub granted: Option<&'static str>,
    pub apps: BTreeMap<String, App>,
    made: usize,
    /// The app the bot token belongs to.
    pub bot_app: String,
    /// Slack makes the app and leaves out the token for its socket.
    pub no_app_token: bool,
    clock: u64,
    envelopes: u64,
    /// Sent and not confirmed, in order.
    open: Vec<(String, Value)>,
    pub confirmed: Vec<String>,
    sockets: Vec<tokio::sync::mpsc::UnboundedSender<Option<String>>>,
    pub deaf: bool,
    pub hook: Option<Hook>,
}

#[derive(Clone)]
pub struct Workspace {
    pub room: Arc<Mutex<Room>>,
    pub address: String,
}

impl Workspace {
    pub async fn open() -> Self {
        let mut room = Room {
            clock: 1_797_671_857_000_000,
            bot_app: "AHAND".into(),
            granted: Some(
                "channels:history,channels:read,chat:write,groups:history,groups:read,\
                 im:history,im:write,users:read",
            ),
            ..Room::default()
        };
        for (channel, members) in [
            (DIRECT, vec![PERSON, "UBOT"]),
            (
                "C1",
                vec![PERSON, "UBOT", "UMIKA", "UJUN", "UGUEST", "UHELPER"],
            ),
            ("C2", vec![PERSON, "UBOT", "UMIKA"]),
        ] {
            room.messages.insert(channel.into(), Vec::new());
            room.members.insert(
                channel.into(),
                members.into_iter().map(Into::into).collect(),
            );
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let workspace = Self {
            room: Arc::new(Mutex::new(room)),
            address: listener.local_addr().unwrap().to_string(),
        };
        let router = Router::new()
            .route("/api/{method}", post(call))
            .route("/socket", any(socket))
            .with_state(workspace.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        workspace
    }

    pub fn api(&self) -> String {
        format!("http://{}/api", self.address)
    }

    pub fn connector(&self) -> Arc<dyn akasha_gate::service::Connector> {
        Arc::new(akasha_gate::slack::Slack::at(
            self.api(),
            Duration::from_millis(400),
            Duration::from_millis(50),
        ))
    }

    pub fn fault(&self, method: &str, fault: Fault) {
        let mut room = self.room.lock().unwrap();
        room.faults
            .entry(method.into())
            .or_default()
            .push_back(fault);
    }

    pub fn messages(&self, channel: &str) -> Vec<Value> {
        self.room.lock().unwrap().messages[channel].clone()
    }

    pub fn texts(&self, channel: &str) -> Vec<String> {
        self.messages(channel)
            .iter()
            .map(|message| message["text"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The names of the apps that were made and still exist.
    pub fn apps(&self) -> Vec<String> {
        self.room.lock().unwrap().apps.keys().cloned().collect()
    }

    /// The person opens the link and allows the app. Returns the state and the
    /// code their browser is sent back with.
    pub fn allow(&self, link: &str) -> (String, String) {
        let link = reqwest::Url::parse(link).unwrap();
        assert_eq!(link.origin().ascii_serialization(), "https://slack.com");
        assert_eq!(link.path(), "/oauth/v2/authorize");
        let sent: BTreeMap<String, String> = link.query_pairs().into_owned().collect();
        let names: Vec<&str> = sent.keys().map(String::as_str).collect();
        assert_eq!(names, ["client_id", "redirect_uri", "scope", "state"]);
        let mut room = self.room.lock().unwrap();
        let (id, app) = room
            .apps
            .iter_mut()
            .find(|(_, app)| app.client == sent["client_id"])
            .expect("the link is for an app that exists");
        let asked: Vec<&str> = sent["scope"].split(',').collect();
        assert_eq!(
            json!(asked),
            app.definition["oauth_config"]["scopes"]["bot"]
        );
        let backs = &app.definition["oauth_config"]["redirect_urls"];
        assert_eq!(*backs, json!([sent["redirect_uri"]]));
        let code = format!("fictional-code-{id}");
        app.code = Some(code.clone());
        (sent["state"].clone(), code)
    }

    /// Adds a message without anybody being told.
    pub fn put(&self, channel: &str, mut message: Value) -> String {
        let mut room = self.room.lock().unwrap();
        let time = room.next_time();
        message["ts"] = time.clone().into();
        message["type"] = "message".into();
        room.messages.get_mut(channel).unwrap().push(message);
        time
    }

    /// Delivers a message as an event, as often as this is called.
    pub fn deliver(&self, channel: &str, time: &str) {
        let mut room = self.room.lock().unwrap();
        let mut event = room.find(channel, time).unwrap();
        event["channel"] = channel.into();
        event["channel_type"] = if channel == DIRECT { "im" } else { "channel" }.into();
        event["event_ts"] = time.into();
        room.event(event);
    }

    pub fn says(&self, channel: &str, user: &str, text: &str) -> String {
        self.says_in(channel, user, text, None)
    }

    pub fn says_in(&self, channel: &str, user: &str, text: &str, thread: Option<&str>) -> String {
        let mut message = typed(user, text);
        if let Some(thread) = thread {
            message["thread_ts"] = thread.into();
        }
        let time = self.put(channel, message);
        self.deliver(channel, &time);
        time
    }

    /// Changes a message as its writer would. Returns the event.
    pub fn edit(&self, channel: &str, time: &str, text: &str) -> Value {
        let mut room = self.room.lock().unwrap();
        let edited = room.next_time();
        let messages = room.messages.get_mut(channel).unwrap();
        let message = messages.iter_mut().find(|one| one["ts"] == time).unwrap();
        let before = message.clone();
        message["text"] = text.into();
        message["edited"] = json!({ "user": message["user"], "ts": edited });
        json!({ "type": "message", "subtype": "message_changed", "channel": channel,
                "ts": edited, "event_ts": edited, "message": message, "previous_message": before })
    }

    /// Removes a message as its writer would. Returns the event.
    pub fn delete(&self, channel: &str, time: &str) -> Value {
        let mut room = self.room.lock().unwrap();
        let before = room.find(channel, time).unwrap();
        let messages = room.messages.get_mut(channel).unwrap();
        messages.retain(|one| one["ts"] != time);
        let now = room.next_time();
        json!({ "type": "message", "subtype": "message_deleted", "channel": channel,
                "ts": now, "event_ts": now, "deleted_ts": time, "previous_message": before })
    }

    /// What the app shows at a thread now.
    pub fn status(&self, channel: &str, thread: &str) -> Option<String> {
        let at = (channel.into(), thread.into());
        self.room.lock().unwrap().status.get(&at).cloned()
    }

    /// Every status the app ever set, the empty ones included.
    pub fn statuses(&self) -> Vec<String> {
        let room = self.room.lock().unwrap();
        room.statuses.iter().map(|one| one.2.clone()).collect()
    }

    pub fn send_event(&self, event: Value) {
        self.room.lock().unwrap().event(event);
    }

    pub fn unconfirmed(&self) -> usize {
        self.room.lock().unwrap().open.len()
    }

    pub fn is_listened_to(&self) -> bool {
        let mut room = self.room.lock().unwrap();
        room.sockets.retain(|socket| !socket.is_closed());
        !room.sockets.is_empty()
    }

    /// Closes every socket, as Slack does from time to time.
    pub fn hang_up(&self) {
        for socket in self.room.lock().unwrap().sockets.drain(..) {
            let _ = socket.send(None);
        }
    }
}

pub fn typed(user: &str, text: &str) -> Value {
    json!({ "user": user, "text": text, "client_msg_id": format!("c-{text}"), "team": "T1" })
}

impl Room {
    fn next_time(&mut self) -> String {
        self.clock += 1_000_100;
        format!("{}.{:06}", self.clock / 1_000_000, self.clock % 1_000_000)
    }

    fn find(&self, channel: &str, time: &str) -> Option<Value> {
        self.messages
            .get(channel)?
            .iter()
            .find(|one| one["ts"] == time)
            .cloned()
    }

    fn event(&mut self, event: Value) {
        self.envelope(
            "events_api",
            json!({ "team_id": "T1", "type": "event_callback", "event": event }),
        );
    }

    fn envelope(&mut self, kind: &str, payload: Value) {
        self.envelopes += 1;
        let id = format!("e{}", self.envelopes);
        let envelope = json!({ "envelope_id": id, "type": kind, "payload": payload });
        self.open.push((id, envelope.clone()));
        if !self.deaf {
            for socket in &self.sockets {
                let _ = socket.send(Some(envelope.to_string()));
            }
        }
    }

    fn answer(&mut self, method: &str, form: &HashMap<String, String>) -> Result<Value, String> {
        let field = |name: &str| form.get(name).map(String::as_str);
        let need = |name: &str| field(name).ok_or_else(|| "invalid_arguments".to_owned());
        let channel = || need("channel").map(str::to_owned);
        match method {
            "auth.test" => Ok(
                json!({ "team_id": "T1", "team": "Studio", "user_id": "UBOT",
                                      "user": "akasha", "bot_id": "B1" }),
            ),
            "bots.info" => match need("bot")? {
                "B1" => Ok(json!({ "bot": { "id": "B1", "app_id": self.bot_app } })),
                _ => Err("bot_not_found".into()),
            },
            "apps.manifest.create" => {
                let definition: Value =
                    serde_json::from_str(need("manifest")?).map_err(|_| "invalid_manifest")?;
                // With it Slack would not let an app on a desktop ask for a bot.
                if !definition["oauth_config"]["pkce_enabled"].is_null() {
                    return Err("invalid_manifest".into());
                }
                self.made += 1;
                let id = format!("A{}", self.made);
                let app = App {
                    client: format!("client-{id}"),
                    secret: format!("fictional-secret-{id}"),
                    definition,
                    code: None,
                };
                let mut answer = json!({ "app_id": id, "credentials": {
                    "client_id": app.client, "client_secret": app.secret,
                } });
                if need("generate_app_token")? == "true" && !self.no_app_token {
                    answer["app_token"] = APP.into();
                }
                self.apps.insert(id, app);
                Ok(answer)
            }
            "apps.manifest.delete" => match self.apps.remove(need("app_id")?) {
                Some(_) => Ok(json!({})),
                None => Err("app_not_found".into()),
            },
            "oauth.v2.access" => {
                let (id, app) = self
                    .apps
                    .iter_mut()
                    .find(|(_, app)| Some(app.client.as_str()) == field("client_id"))
                    .ok_or("invalid_client_id")?;
                if field("client_secret") != Some(&app.secret) {
                    return Err("bad_client_secret".into());
                }
                if app.code.take().as_deref() != field("code") {
                    return Err("invalid_code".into());
                }
                let backs = &app.definition["oauth_config"]["redirect_urls"];
                if *backs != json!([need("redirect_uri")?]) {
                    return Err("bad_redirect_uri".into());
                }
                self.bot_app = id.clone();
                Ok(
                    json!({ "access_token": BOT, "token_type": "bot", "app_id": id,
                           "authed_user": { "id": PERSON } }),
                )
            }
            "users.info" => user(need("user")?)
                .map(|user| json!({ "user": user }))
                .ok_or("user_not_found".into()),
            "users.list" => {
                let users: Vec<Value> = ["URIN", "UBOT", "UMIKA", "UJUN", "UGUEST", "UHELPER"]
                    .iter()
                    .filter_map(|id| user(id))
                    .collect();
                page("members", users, form)
            }
            "conversations.open" => Ok(json!({ "channel": { "id": DIRECT } })),
            "conversations.list" => page(
                "channels",
                vec![about("C1").unwrap(), about("C2").unwrap()],
                form,
            ),
            "conversations.info" => about(&channel()?)
                .map(|channel| json!({ "channel": channel }))
                .ok_or("channel_not_found".into()),
            "conversations.members" => {
                let members = self.members.get(&channel()?).ok_or("channel_not_found")?;
                let members = members.iter().map(|one| one.as_str().into()).collect();
                page("members", members, form)
            }
            "conversations.history" => {
                let all = self.messages.get(&channel()?).ok_or("channel_not_found")?;
                let oldest = field("oldest").unwrap_or("0");
                let mut found: Vec<Value> = all
                    .iter()
                    .filter(|one| {
                        one["thread_ts"].is_null() && one["ts"].as_str().unwrap() > oldest
                    })
                    .cloned()
                    .collect();
                for message in &mut found {
                    let replies: Vec<&Value> = all
                        .iter()
                        .filter(|one| one["thread_ts"] == message["ts"])
                        .collect();
                    if let Some(last) = replies.last() {
                        message["latest_reply"] = last["ts"].clone();
                        message["reply_count"] = replies.len().into();
                    }
                }
                found.reverse();
                page("messages", self.without_metadata(found, form), form)
            }
            "conversations.replies" => {
                let thread = need("ts")?;
                let oldest = field("oldest").unwrap_or("0");
                let all = self.messages.get(&channel()?).ok_or("channel_not_found")?;
                let found: Vec<Value> = all
                    .iter()
                    .filter(|one| {
                        one["ts"] == thread
                            || one["thread_ts"] == thread && one["ts"].as_str().unwrap() > oldest
                    })
                    .cloned()
                    .collect();
                page("messages", self.without_metadata(found, form), form)
            }
            "chat.getPermalink" => {
                let time = need("message_ts")?;
                let channel = channel()?;
                self.find(&channel, time).ok_or("message_not_found")?;
                Ok(json!({ "permalink": format!("https://studio.example/{channel}/{time}") }))
            }
            "chat.postMessage" => {
                let channel = channel()?;
                if !self
                    .members
                    .get(&channel)
                    .is_some_and(|all| all.iter().any(|one| one == "UBOT"))
                {
                    return Err("not_in_channel".into());
                }
                let mut message = json!({ "type": "message", "user": "UBOT", "bot_id": "B1",
                                          "text": need("text")?, "channel": channel });
                if let Some(metadata) = field("metadata") {
                    if self.no_metadata {
                        return Err("metadata_must_be_sent_from_app".into());
                    }
                    message["metadata"] = serde_json::from_str(metadata).unwrap();
                }
                self.dress(&mut message, form)?;
                if let Some(thread) = field("thread_ts") {
                    message["thread_ts"] = thread.into();
                    self.status.remove(&(channel.clone(), thread.into()));
                }
                let time = self.next_time();
                message["ts"] = time.clone().into();
                self.messages
                    .get_mut(&channel)
                    .unwrap()
                    .push(message.clone());
                self.event(message);
                Ok(json!({ "ts": time, "channel": channel }))
            }
            "chat.update" => {
                let mut new = json!({});
                self.dress(&mut new, form)?;
                let channel = channel()?;
                let time = need("ts")?;
                let text = need("text")?;
                let message = self
                    .messages
                    .get_mut(&channel)
                    .and_then(|all| all.iter_mut().find(|one| one["ts"] == time))
                    .ok_or("message_not_found")?;
                message["text"] = text.into();
                message["blocks"] = new["blocks"].clone();
                Ok(json!({ "ts": time }))
            }
            "chat.delete" => {
                let time = need("ts")?;
                let all = self.messages.get_mut(&channel()?);
                let all = all.ok_or("channel_not_found")?;
                let before = all.len();
                all.retain(|one| one["ts"] != time);
                match all.len() < before {
                    true => Ok(json!({ "ts": time })),
                    false => Err("message_not_found".into()),
                }
            }
            "assistant.threads.setStatus" => {
                let channel = need("channel_id")?.to_owned();
                let thread = need("thread_ts")?.to_owned();
                let status = need("status")?;
                // What people see is the loading message, not the status.
                let text = match form.get("loading_messages") {
                    Some(list) => {
                        let list: Vec<String> =
                            serde_json::from_str(list).map_err(|_| "invalid_arguments")?;
                        let fits = |one: &String| (1..=50).contains(&one.chars().count());
                        if list.is_empty() || list.len() > 10 || !list.iter().all(fits) {
                            return Err("invalid_arguments".into());
                        }
                        list[0].clone()
                    }
                    None if status.is_empty() => String::new(),
                    None => "is working…".into(),
                };
                if self.find(&channel, &thread).is_none() {
                    return Err("invalid_thread_ts".into());
                }
                let at = (channel.clone(), thread.clone());
                self.statuses.push((channel, thread, text.clone()));
                match text.is_empty() {
                    true => self.status.remove(&at),
                    false => self.status.insert(at, text),
                };
                Ok(json!({}))
            }
            _ => Err("unknown_method".into()),
        }
    }

    /// Takes the blocks, within the limits Slack documents.
    fn dress(&self, message: &mut Value, form: &HashMap<String, String>) -> Result<(), String> {
        let Some(blocks) = form.get("blocks") else {
            return Ok(());
        };
        let blocks: Value = serde_json::from_str(blocks).map_err(|_| "invalid_blocks_format")?;
        let list = blocks.as_array().ok_or("invalid_blocks")?;
        let fine = list.len() <= 50
            && list.iter().all(|block| {
                let length = |text: &Value| text.as_str().unwrap_or_default().chars().count();
                length(&block["block_id"]) <= 255
                    && match block["type"].as_str() {
                        Some("header") => (1..=150).contains(&length(&block["text"]["text"])),
                        Some("section") => (1..=3000).contains(&length(&block["text"]["text"])),
                        Some("rich_text") => true,
                        _ => false,
                    }
            });
        if !fine {
            return Err("invalid_blocks".into());
        }
        message["blocks"] = blocks;
        Ok(())
    }

    fn without_metadata(
        &self,
        mut found: Vec<Value>,
        form: &HashMap<String, String>,
    ) -> Vec<Value> {
        if form.get("include_all_metadata").map(String::as_str) != Some("true") {
            for message in &mut found {
                message.as_object_mut().unwrap().remove("metadata");
            }
        }
        found
    }
}

fn user(id: &str) -> Option<Value> {
    let name = match id {
        "URIN" => "Rin",
        "UBOT" => "akasha",
        "UMIKA" => "Mika",
        "UJUN" => "Jun",
        "UGUEST" => "Guest",
        "UHELPER" => "helper",
        _ => return None,
    };
    let program = ["UBOT", "UHELPER"].contains(&id);
    Some(
        json!({ "id": id, "name": name, "real_name": name, "team_id": "T1",
                 "is_bot": program, "deleted": false,
                 "is_restricted": id == "UGUEST" }),
    )
}

fn about(channel: &str) -> Option<Value> {
    let name = match channel {
        "C1" => "proofs",
        "C2" => "payroll",
        _ => return None,
    };
    Some(json!({ "id": channel, "name": name, "is_private": channel == "C2", "is_member": true }))
}

/// Two to a page, so that nothing works only as long as it fits on one.
fn page(name: &str, items: Vec<Value>, form: &HashMap<String, String>) -> Result<Value, String> {
    let limit: usize = form
        .get("limit")
        .map_or(100, |limit| limit.parse().unwrap());
    let size = if limit > 2 && name != "messages" {
        2
    } else {
        limit
    };
    let from: usize = form
        .get("cursor")
        .map_or(0, |cursor| cursor.parse().unwrap());
    let next = if from + size < items.len() {
        (from + size).to_string()
    } else {
        String::new()
    };
    let items: Vec<Value> = items.into_iter().skip(from).take(size).collect();
    Ok(json!({ name: items, "has_more": !next.is_empty(),
               "response_metadata": { "next_cursor": next } }))
}

async fn call(
    State(workspace): State<Workspace>,
    Path(method): Path<String>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let hook = workspace.room.lock().unwrap().hook.clone();
    if let Some(hook) = &hook {
        hook(&method, false);
    }
    let answer = {
        let mut room = workspace.room.lock().unwrap();
        room.calls.push(method.clone());
        let key = match method.as_str() {
            "apps.manifest.create" | "apps.manifest.delete" => Some(CONFIGURATION),
            "oauth.v2.access" => None,
            "apps.connections.open" => Some(APP),
            _ => Some(BOT),
        };
        let sent = headers
            .get("authorization")
            .and_then(|value| value.to_str().ok());
        // A refusal of the mark comes first and is not the fault waited for.
        let fault = match room.no_metadata && form.contains_key("metadata") {
            true => None,
            false => room.faults.get_mut(&method).and_then(VecDeque::pop_front),
        };
        if sent != key.map(|key| format!("Bearer {key}")).as_deref() {
            json!({ "ok": false, "error": "invalid_auth" })
        } else {
            match fault {
                Some(Fault::LostBefore) => return lost(),
                Some(Fault::Status(code)) => {
                    return StatusCode::from_u16(code).unwrap().into_response();
                }
                Some(Fault::Limited) => {
                    return (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "1")]).into_response();
                }
                Some(Fault::LimitedForLong) => {
                    return (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "60")])
                        .into_response();
                }
                Some(Fault::Error(code)) => json!({ "ok": false, "error": code }),
                fault => {
                    let answer = if method == "apps.connections.open" {
                        Ok(json!({ "url": format!("ws://{}/socket", workspace.address) }))
                    } else {
                        room.answer(&method, &form)
                    };
                    if matches!(fault, Some(Fault::LostAfter)) {
                        return lost();
                    }
                    match answer {
                        Ok(mut answer) => {
                            answer["ok"] = true.into();
                            answer
                        }
                        Err(code) => json!({ "ok": false, "error": code }),
                    }
                }
            }
        }
    };
    if let Some(hook) = &hook {
        hook(&method, true);
    }
    let granted = workspace.room.lock().unwrap().granted;
    let granted = granted.map(|granted| [("x-oauth-scopes", granted)]);
    (granted, axum::Json(answer)).into_response()
}

/// An answer that breaks off in the middle.
fn lost() -> Response {
    ([(header::CONTENT_LENGTH, "100")], "{\"ok\":").into_response()
}

async fn socket(State(workspace): State<Workspace>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(|socket| serve(workspace, socket))
}

async fn serve(workspace: Workspace, mut socket: WebSocket) {
    let (to, mut events) = tokio::sync::mpsc::unbounded_channel();
    let hello = json!({ "type": "hello" }).to_string();
    let _ = socket.send(Message::Text(hello.into())).await;
    {
        let mut room = workspace.room.lock().unwrap();
        // What nobody confirmed comes again.
        for (_, envelope) in &room.open {
            let _ = to.send(Some(envelope.to_string()));
        }
        room.sockets.push(to);
    }
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(Some(event)) => {
                    if socket.send(Message::Text(event.into())).await.is_err() {
                        return;
                    }
                }
                _ => {
                    let bye = json!({ "type": "disconnect", "reason": "refresh_requested" });
                    let _ = socket.send(Message::Text(bye.to_string().into())).await;
                    return;
                }
            },
            frame = socket.recv() => match frame {
                Some(Ok(Message::Text(text))) => {
                    let sent: Value = serde_json::from_str(text.as_str()).unwrap();
                    let id = sent["envelope_id"].as_str().unwrap().to_owned();
                    let hook = workspace.room.lock().unwrap().hook.clone();
                    if let Some(hook) = hook {
                        hook("confirmation", true);
                    }
                    let mut room = workspace.room.lock().unwrap();
                    room.open.retain(|(open, _)| *open != id);
                    room.confirmed.push(id);
                }
                Some(Ok(_)) => {}
                _ => return,
            },
        }
    }
}
