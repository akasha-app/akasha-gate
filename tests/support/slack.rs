//! A stand-in for Slack: the Web API calls Gate makes, and the socket.
//!
//! It is as strict as the documentation: forms only, the right token for each
//! call, pages, and events that come again until they are confirmed.

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Form, Path, Query, State};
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
    /// Where it has keys and a conversation of its own. Without it the app
    /// shares those of the one made by hand.
    site: Option<Site>,
}

/// Where an app is allowed, and by whom.
#[derive(Debug, Clone, Copy)]
pub struct Site {
    pub team: &'static str,
    pub person: &'static str,
    pub direct: &'static str,
}

/// The workspace the tests begin with.
const STUDIO: Site = Site {
    team: "T1",
    person: PERSON,
    direct: DIRECT,
};

type Hook = Arc<dyn Fn(&str, bool) + Send + Sync>;

#[derive(Default)]
pub struct Room {
    pub messages: BTreeMap<String, Vec<Value>>,
    pub members: BTreeMap<String, Vec<String>>,
    pub faults: HashMap<String, VecDeque<Fault>>,
    pub calls: Vec<String>,
    pub no_metadata: bool,
    /// What is shown as under way, by channel and thread, with every wording the
    /// app gave for it.
    pub statuses: BTreeMap<(String, String), Value>,
    /// What Slack says the app may do, where it says so.
    pub granted: Option<&'static str>,
    pub apps: BTreeMap<String, App>,
    made: usize,
    /// Where the apps made from now on are allowed.
    pub lands: Option<Site>,
    /// The app the bot token belongs to.
    pub bot_app: String,
    /// Slack makes the app and leaves out the token for its socket.
    pub no_app_token: bool,
    clock: u64,
    envelopes: u64,
    /// Sent and not confirmed, in order.
    open: Vec<Envelope>,
    pub confirmed: Vec<String>,
    /// With the app each belongs to, which is empty for the one made by hand.
    sockets: Vec<(String, tokio::sync::mpsc::UnboundedSender<Option<String>>)>,
    pub deaf: bool,
    /// Public channels made since.
    channels: Vec<Value>,
    pub hook: Option<Hook>,
}

struct Envelope {
    id: String,
    app: String,
    body: Value,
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

    pub fn connector(&self) -> Arc<dyn akasha_gate_connector::service::Connector> {
        Arc::new(akasha_gate_connector_slack::Slack::at(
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
        event["channel_type"] = if channel.starts_with('D') {
            "im"
        } else {
            "channel"
        }
        .into();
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

    pub fn send_event(&self, event: Value) {
        self.room.lock().unwrap().event(event);
    }

    /// Somebody makes a public channel. Slack tells the app of it where that is
    /// subscribed to such events.
    pub fn make_channel(&self, id: &str, name: &str, creator: &str, tells: bool) {
        let mut room = self.room.lock().unwrap();
        let created = jiff::Timestamp::now().as_second();
        let channel = json!({ "id": id, "name": name, "creator": creator, "is_channel": true,
                              "created": created });
        room.channels.push(channel.clone());
        if tells {
            room.event(json!({ "type": "channel_created", "channel": channel }));
        }
    }

    pub fn unconfirmed(&self) -> usize {
        self.room.lock().unwrap().open.len()
    }

    pub fn is_listened_to(&self) -> bool {
        !self.listened_to().is_empty()
    }

    /// The apps with a socket, as `sockets` names them.
    pub fn listened_to(&self) -> Vec<String> {
        let mut room = self.room.lock().unwrap();
        room.sockets.retain(|(_, socket)| !socket.is_closed());
        room.sockets.iter().map(|(app, _)| app.clone()).collect()
    }

    /// Closes every socket, as Slack does from time to time.
    pub fn hang_up(&self) {
        for (_, socket) in self.room.lock().unwrap().sockets.drain(..) {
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
        let own = self
            .apps
            .iter()
            .find_map(|(id, app)| Some((id, app.site?)))
            .filter(|(_, site)| event["channel"] == site.direct);
        let (app, site) = own.map_or((String::new(), STUDIO), |(id, site)| (id.clone(), site));
        self.envelope(
            app,
            "events_api",
            json!({ "team_id": site.team, "type": "event_callback", "event": event }),
        );
    }

    /// The app a key belongs to, as `sockets` names them, and where it is.
    fn owner(&self, key: &str) -> Option<(String, Site)> {
        if key == BOT || key == APP {
            return Some((String::new(), STUDIO));
        }
        let (_, id) = key.split_once("-fictional-")?;
        Some((id.into(), self.apps.get(id)?.site?))
    }

    fn envelope(&mut self, app: String, kind: &str, payload: Value) {
        self.envelopes += 1;
        let id = format!("e{}", self.envelopes);
        let envelope = json!({ "envelope_id": id, "type": kind, "payload": payload });
        if !self.deaf {
            for (_, socket) in self.sockets.iter().filter(|(of, _)| *of == app) {
                let _ = socket.send(Some(envelope.to_string()));
            }
        }
        self.open.push(Envelope {
            id,
            app,
            body: envelope,
        });
    }

    fn answer(
        &mut self,
        method: &str,
        form: &HashMap<String, String>,
        (caller, site): (String, Site),
    ) -> Result<Value, String> {
        let field = |name: &str| form.get(name).map(String::as_str);
        let need = |name: &str| field(name).ok_or_else(|| "invalid_arguments".to_owned());
        let channel = || need("channel").map(str::to_owned);
        match method {
            "auth.test" => Ok(
                json!({ "team_id": site.team, "team": "Studio", "user_id": "UBOT",
                                      "user": "akasha", "bot_id": "B1" }),
            ),
            "bots.info" => match need("bot")? {
                "B1" => {
                    let app = match caller.is_empty() {
                        true => &self.bot_app,
                        false => &caller,
                    };
                    Ok(json!({ "bot": { "id": "B1", "app_id": app } }))
                }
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
                    site: self.lands,
                };
                if let Some(site) = app.site {
                    self.messages.insert(site.direct.into(), Vec::new());
                    let members = [site.person, "UBOT"].map(Into::into).into();
                    self.members.insert(site.direct.into(), members);
                }
                let mut answer = json!({ "app_id": id, "credentials": {
                    "client_id": app.client, "client_secret": app.secret,
                } });
                if need("generate_app_token")? == "true" && !self.no_app_token {
                    answer["app_token"] = match app.site {
                        Some(_) => format!("xapp-fictional-{id}").into(),
                        None => APP.into(),
                    };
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
                let (bot, person) = match app.site {
                    Some(site) => (format!("xoxb-fictional-{id}"), site.person),
                    None => (BOT.into(), PERSON),
                };
                if app.site.is_none() {
                    self.bot_app = id.clone();
                }
                Ok(
                    json!({ "access_token": bot, "token_type": "bot", "app_id": id,
                           "authed_user": { "id": person } }),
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
            "conversations.open" => Ok(json!({ "channel": { "id": site.direct } })),
            "conversations.list" => {
                let mut channels = vec![about("C1").unwrap()];
                if need("types")?.contains("private_channel") {
                    channels.push(about("C2").unwrap());
                }
                channels.extend(self.channels.iter().cloned());
                page("channels", channels, form)
            }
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
                let channel = channel()?;
                let asked = self.find(&channel, need("ts")?).ok_or("thread_not_found")?;
                let thread = asked["thread_ts"].as_str().or(asked["ts"].as_str());
                let thread = thread.unwrap();
                let oldest = field("oldest").unwrap_or("0");
                let latest = field("latest").unwrap_or("9");
                let inclusive = field("inclusive") == Some("true");
                let all = self.messages.get(&channel).ok_or("channel_not_found")?;
                let found: Vec<Value> = all
                    .iter()
                    .filter(|one| {
                        let time = one["ts"].as_str().unwrap();
                        let within = oldest < time && time < latest
                            || inclusive && [oldest, latest].contains(&time);
                        time == thread || one["thread_ts"] == thread && within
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
                if let Some(thread) = field("thread_ts") {
                    message["thread_ts"] = thread.into();
                    self.statuses.remove(&(channel.clone(), thread.into()));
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
                let (channel, time, text) = (channel()?, need("ts")?, need("text")?);
                let before = self.find(&channel, time).ok_or("message_not_found")?;
                if before["bot_id"] != "B1" {
                    return Err("cant_update_message".into());
                }
                if text.chars().count() > 4000 {
                    return Err("msg_too_long".into());
                }
                if field("metadata").is_some() {
                    return Err("metadata_must_be_sent_from_app".into());
                }
                let edited = self.next_time();
                let messages = self.messages.get_mut(&channel).unwrap();
                let message = messages.iter_mut().find(|one| one["ts"] == time).unwrap();
                // Without new metadata the old stays.
                message["text"] = text.into();
                message["edited"] = json!({ "user": "UBOT", "ts": edited });
                let message = message.clone();
                self.event(json!({
                    "type": "message", "subtype": "message_changed", "channel": channel,
                    "ts": edited, "event_ts": edited,
                    "message": message, "previous_message": before,
                }));
                Ok(json!({ "ts": time, "channel": channel, "text": text }))
            }
            "chat.delete" => {
                let (channel, time) = (channel()?, need("ts")?);
                let before = self.find(&channel, time).ok_or("message_not_found")?;
                if before["bot_id"] != "B1" {
                    return Err("cant_delete_message".into());
                }
                let now = self.next_time();
                let messages = self.messages.get_mut(&channel).unwrap();
                if messages.iter().any(|one| one["thread_ts"] == time) {
                    // The replies stay below a placeholder. What it looks like
                    // is not documented.
                    let message = messages.iter_mut().find(|one| one["ts"] == time);
                    *message.unwrap() = json!({
                        "type": "message", "user": "USLACKBOT", "ts": time, "thread_ts": time,
                        "text": "This message was deleted.",
                    });
                } else {
                    messages.retain(|one| one["ts"] != time);
                }
                self.event(json!({
                    "type": "message", "subtype": "message_deleted", "channel": channel,
                    "ts": now, "event_ts": now, "deleted_ts": time, "previous_message": before,
                }));
                Ok(json!({ "ts": time, "channel": channel }))
            }
            "assistant.threads.setStatus" => {
                let place = (
                    need("channel_id")?.to_owned(),
                    need("thread_ts")?.to_owned(),
                );
                self.find(&place.0, &place.1).ok_or("invalid_thread_ts")?;
                let loading: Vec<String> = match field("loading_messages") {
                    Some(list) => serde_json::from_str(list).map_err(|_| "invalid_array_arg")?,
                    None => Vec::new(),
                };
                let fits = |one: &String| (1..=50).contains(&one.chars().count());
                if !loading.iter().all(fits) {
                    return Err("invalid_arguments".into());
                }
                match need("status")? {
                    "" => self.statuses.remove(&place),
                    _ => self.statuses.insert(place, json!(loading)),
                };
                Ok(json!({}))
            }
            _ => Err("unknown_method".into()),
        }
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
        let sent = headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(|value| value.strip_prefix("Bearer ").unwrap_or_default());
        let owner = |kind| {
            sent.filter(|key| key.starts_with(kind))
                .and_then(|key| room.owner(key))
        };
        let nobody = || (String::new(), STUDIO);
        let caller = match method.as_str() {
            "apps.manifest.create" | "apps.manifest.delete" => {
                (sent == Some(CONFIGURATION)).then(nobody)
            }
            "oauth.v2.access" => sent.is_none().then(nobody),
            "apps.connections.open" => owner("xapp-"),
            _ => owner("xoxb-"),
        };
        // A refusal of the mark comes first and is not the fault waited for.
        let fault = match room.no_metadata && form.contains_key("metadata") {
            true => None,
            false => room.faults.get_mut(&method).and_then(VecDeque::pop_front),
        };
        match caller {
            None => json!({ "ok": false, "error": "invalid_auth" }),
            Some(caller) => match fault {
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
                        let app = &caller.0;
                        Ok(json!({ "url": format!("ws://{}/socket?app={app}", workspace.address) }))
                    } else {
                        room.answer(&method, &form, caller)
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
            },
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

async fn socket(
    State(workspace): State<Workspace>,
    Query(mut asked): Query<HashMap<String, String>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let app = asked.remove("app").unwrap_or_default();
    upgrade.on_upgrade(|socket| serve(workspace, app, socket))
}

async fn serve(workspace: Workspace, app: String, mut socket: WebSocket) {
    let (to, mut events) = tokio::sync::mpsc::unbounded_channel();
    let hello = json!({ "type": "hello" }).to_string();
    let _ = socket.send(Message::Text(hello.into())).await;
    {
        let mut room = workspace.room.lock().unwrap();
        // What nobody confirmed comes again.
        for envelope in room.open.iter().filter(|envelope| envelope.app == app) {
            let _ = to.send(Some(envelope.body.to_string()));
        }
        room.sockets.push((app, to));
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
                    room.open.retain(|open| open.id != id);
                    room.confirmed.push(id);
                }
                Some(Ok(_)) => {}
                _ => return,
            },
        }
    }
}
