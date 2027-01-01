//! A made-up service with an MCP server and a sign-in as the protocol has it:
//! people pin notes on walls. What it says of itself is shaped like what
//! Linear's server said to anybody who asked on 2027-01-01.

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

pub const CLIENT_ID: &str = "rins-own-client";
pub const CLIENT_SECRET: &str = "fictional%secret/1+1";

pub type Fields = BTreeMap<String, String>;

#[derive(Clone)]
pub struct Wall {
    /// Where its parts are, without a `/` at the end.
    pub at: String,
    pub room: Arc<Mutex<Room>>,
}

pub struct Room {
    /// It lets anybody in, and says nothing of a sign-in.
    pub is_open: bool,
    /// It shows its tools to anybody, and asks for a key only to use them.
    pub shows_tools: bool,
    pub registers: bool,
    /// What its sign-in says of itself, where that is something else.
    pub says: Value,
    pub tools: Vec<Value>,
    /// What `list_pins` lists.
    pub pins: Vec<Value>,
    /// It says in a sentence what it lists, and lists it only for programs.
    pub talks: bool,
    /// How long a token lasts, in seconds, where it says so.
    pub lasts: Option<i64>,
    /// Whether a token can be renewed.
    pub renews: bool,
    /// Whether it gives the same again to renew a token with.
    pub renews_with_the_same: bool,
    /// What the next call of a tool comes to.
    pub next: Next,
    pub tokens: Vec<String>,
    refresh: Vec<String>,
    /// Registered clients, with their secret.
    clients: BTreeMap<String, Option<String>>,
    codes: BTreeMap<String, Fields>,
    pub registered: Vec<Value>,
    /// Every call of a tool that came.
    pub called: Vec<Value>,
    /// The requests, by their path.
    pub asked: Vec<String>,
    /// What the browser was last sent there with.
    pub wanted: Fields,
    counted: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Next {
    #[default]
    Done,
    Fails,
    WantsToKnow,
    LosesTheAnswer,
}

impl Room {
    fn new_name(&mut self, kind: &str) -> String {
        self.counted += 1;
        format!("{kind}-{}", self.counted)
    }

    /// Gives a token out, and ends what it was given for.
    fn give(&mut self) -> Value {
        let token = self.new_name("fictional-token");
        self.tokens.push(token.clone());
        let mut given = json!({ "access_token": token, "token_type": "bearer",
                                "scope": "read write" });
        if let Some(lasts) = self.lasts {
            given["expires_in"] = lasts.into();
        }
        if self.renews {
            let refresh = match self.refresh.first() {
                Some(same) if self.renews_with_the_same => same.clone(),
                _ => self.new_name("fictional-refresh"),
            };
            self.refresh = vec![refresh.clone()];
            given["refresh_token"] = refresh.into();
        }
        given
    }
}

fn tools() -> Vec<Value> {
    vec![
        json!({ "name": "list_pins", "title": "List pins", "description": "Lists what is pinned.",
                "annotations": { "readOnlyHint": true },
                "inputSchema": { "type": "object", "properties": {} } }),
        json!({ "name": "pin", "description": "Pins a note.",
                "annotations": { "readOnlyHint": false },
                "inputSchema": { "type": "object", "required": ["wall", "text"], "properties": {
                    "wall": { "type": "string" }, "text": { "type": "string" } } } }),
        json!({ "name": "tidy", "inputSchema": { "type": "object" } }),
    ]
}

impl Wall {
    pub async fn open() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let room = Room {
            is_open: false,
            shows_tools: false,
            registers: true,
            says: json!({}),
            tools: tools(),
            pins: Vec::new(),
            talks: false,
            lasts: Some(86_400),
            renews: true,
            renews_with_the_same: false,
            next: Next::Done,
            tokens: Vec::new(),
            refresh: Vec::new(),
            clients: [(CLIENT_ID.to_owned(), Some(CLIENT_SECRET.to_owned()))].into(),
            codes: BTreeMap::new(),
            registered: Vec::new(),
            called: Vec::new(),
            asked: Vec::new(),
            wanted: Fields::new(),
            counted: 0,
        };
        let wall = Self {
            at: format!("http://{}", listener.local_addr().unwrap()),
            room: Arc::new(Mutex::new(room)),
        };
        let router = Router::new().fallback(answer).with_state(wall.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        wall
    }

    pub fn room(&self) -> MutexGuard<'_, Room> {
        self.room.lock().unwrap()
    }

    pub fn end_every_sign_in(&self) {
        let mut room = self.room();
        room.tokens.clear();
        room.refresh.clear();
    }

    /// The least that can be said of it.
    pub fn description(&self) -> Value {
        json!({ "address": format!("{}/mcp", self.at) })
    }

    /// Does what the person does in their browser, and gives what the service
    /// sends it back with: the state, and the code.
    pub fn allow(&self, link: &reqwest::Url) -> (String, String) {
        assert!(
            link.as_str()
                .starts_with(&format!("{}/authorize?", self.at))
        );
        let asked: Fields = link.query_pairs().into_owned().collect();
        assert_eq!(asked["response_type"], "code");
        assert_eq!(asked["code_challenge_method"], "S256");
        assert_eq!(asked["resource"], format!("{}/mcp", self.at));
        let mut room = self.room();
        room.wanted = asked.clone();
        assert!(room.clients.contains_key(&asked["client_id"]));
        let code = room.new_name("fictional-code");
        let state = asked["state"].clone();
        room.codes.insert(code.clone(), asked);
        (state, code)
    }

    fn about_sign_in(&self) -> Value {
        let room = self.room();
        let at = |path: &str| format!("{}{path}", self.at);
        let mut said = json!({
            "issuer": self.at,
            "authorization_endpoint": at("/authorize"),
            "token_endpoint": at("/token"),
            "revocation_endpoint": at("/revoke"),
            "scopes_supported": ["read", "write", "openid", "email"],
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_methods_supported":
                ["client_secret_basic", "client_secret_post", "none"],
            "code_challenge_methods_supported": ["plain", "S256"],
            "authorization_response_iss_parameter_supported": true,
        });
        if room.registers {
            said["registration_endpoint"] = at("/register").into();
        }
        for (name, value) in room.says.as_object().unwrap() {
            said[name] = value.clone();
        }
        said
    }

    fn register(&self, client: Value) -> Response {
        let mut room = self.room();
        let id = room.new_name("client");
        let secret = (client["token_endpoint_auth_method"] != "none")
            .then(|| format!("fictional-secret-of-{id}"));
        room.clients.insert(id.clone(), secret.clone());
        let mut given = client.clone();
        room.registered.push(client);
        given["client_id"] = id.into();
        given["client_secret"] = json!(secret);
        plain(201, &given)
    }

    /// Who asks at the counter, where they prove it.
    fn client(&self, headers: &HeaderMap, form: &Fields) -> Option<String> {
        let decoded = |text: &str| {
            let text = format!("http://x/?x={text}");
            let url = reqwest::Url::parse(&text).unwrap();
            url.query_pairs().next().unwrap().1.into_owned()
        };
        let (id, secret) = match headers.get("authorization") {
            Some(basic) => {
                let basic = basic.to_str().unwrap().strip_prefix("Basic ").unwrap();
                let basic = String::from_utf8(STANDARD.decode(basic).unwrap()).unwrap();
                let (id, secret) = basic.split_once(':').unwrap();
                (decoded(id), Some(decoded(secret)))
            }
            None => (
                form.get("client_id")?.clone(),
                form.get("client_secret").cloned(),
            ),
        };
        (self.room().clients.get(&id)? == &secret).then_some(id)
    }

    fn give_tokens(&self, headers: &HeaderMap, form: &Fields) -> Response {
        let refuse = |why: &str| {
            let why = json!({ "error": why, "error_description": "told to nobody" });
            plain(400, &why)
        };
        let Some(client) = self.client(headers, form) else {
            return plain(401, &json!({ "error": "invalid_client" }));
        };
        if form["resource"] != format!("{}/mcp", self.at) {
            return refuse("invalid_target");
        }
        let mut room = self.room();
        match form["grant_type"].as_str() {
            "authorization_code" => {
                let Some(asked) = room.codes.remove(&form["code"]) else {
                    return refuse("invalid_grant");
                };
                let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(&form["code_verifier"]));
                let is_theirs = asked["code_challenge"] == proof
                    && asked["client_id"] == client
                    && asked["redirect_uri"] == form["redirect_uri"];
                if !is_theirs {
                    return refuse("invalid_grant");
                }
            }
            "refresh_token" => {
                if !room.refresh.contains(&form["refresh_token"]) {
                    return refuse("invalid_grant");
                }
                room.tokens.clear();
            }
            _ => return refuse("unsupported_grant_type"),
        }
        let given = room.give();
        plain(200, &given)
    }

    fn revoke(&self, form: &Fields) -> Response {
        let mut room = self.room();
        room.refresh.retain(|one| *one != form["token"]);
        room.tokens.clear();
        plain(200, &Value::Null)
    }

    fn speak(&self, sent: &Value) -> Response {
        let give = |result: Value| {
            let message = json!({ "jsonrpc": "2.0", "id": sent["id"], "result": result });
            let answer = Response::builder().header("content-type", "text/event-stream");
            let text = format!("event: message\ndata: {message}\n\n");
            answer.body(text.into()).unwrap()
        };
        let mut room = self.room();
        match sent["method"].as_str().unwrap() {
            "server/discover" => give(json!({
                "resultType": "complete", "supportedVersions": ["2026-07-28"],
                "capabilities": { "tools": {} }, "ttlMs": 0, "cacheScope": "private",
            })),
            "tools/list" => give(json!({ "resultType": "complete", "tools": room.tools,
                                         "ttlMs": 0, "cacheScope": "private" })),
            "tools/call" => {
                room.called.push(sent["params"].clone());
                let said = |is_error: bool, text: &str| {
                    give(json!({ "resultType": "complete", "isError": is_error,
                                 "content": [{ "type": "text", "text": text }] }))
                };
                let lists = sent["params"]["name"] == "list_pins";
                match std::mem::take(&mut room.next) {
                    Next::Done if lists && room.talks => give(json!({
                        "resultType": "complete",
                        "content": [{ "type": "text", "text": "Here is what is pinned." }],
                        "structuredContent": { "pins": room.pins },
                    })),
                    Next::Done if lists => said(false, &json!({ "pins": room.pins }).to_string()),
                    Next::Done => said(false, "{\"pinned\":true}"),
                    Next::Fails => said(true, "there is no such wall"),
                    Next::LosesTheAnswer => StatusCode::BAD_GATEWAY.into_response(),
                    Next::WantsToKnow => give(json!({
                        "resultType": "input_required",
                        "inputRequests": { "sure": { "method": "elicitation/create", "params": {
                            "mode": "form", "message": "Sure?",
                            "requestedSchema": { "type": "object", "properties": {} } } } },
                    })),
                }
            }
            _ => give(json!({})),
        }
    }
}

fn plain(status: u16, body: &Value) -> Response {
    let status = StatusCode::from_u16(status).unwrap();
    let headers = [("content-type", "application/json")];
    (status, headers, body.to_string()).into_response()
}

async fn answer(
    State(wall): State<Wall>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    wall.room().asked.push(format!("{method} {}", uri.path()));
    let json = || serde_json::from_slice::<Value>(&body).unwrap();
    let form = || {
        let text = format!("http://x/?{}", String::from_utf8(body.to_vec()).unwrap());
        let url = reqwest::Url::parse(&text).unwrap();
        url.query_pairs().into_owned().collect::<Fields>()
    };
    let (is_open, shows_tools, registers) = {
        let room = wall.room();
        (room.is_open, room.shows_tools, room.registers)
    };
    match (method.as_str(), uri.path()) {
        ("POST", "/mcp") => {
            let token = headers.get("authorization");
            let token = token.and_then(|one| one.to_str().unwrap().strip_prefix("Bearer "));
            let is_known = token.is_some_and(|one| wall.room().tokens.iter().any(|it| it == one));
            let is_to_look =
                || !["ping", "tools/call"].contains(&json()["method"].as_str().unwrap());
            if is_open || is_known || (shows_tools && is_to_look()) {
                return wall.speak(&json());
            }
            let wants = format!(
                "Bearer realm=\"OAuth\", resource_metadata=\"{}/.well-known/\
                 oauth-protected-resource/mcp\", scope=\"read write\"",
                wall.at
            );
            let mut refused = plain(401, &json!({ "error": "invalid_token" }));
            let headers = refused.headers_mut();
            headers.insert("www-authenticate", wants.parse().unwrap());
            refused
        }
        ("GET", "/.well-known/oauth-protected-resource/mcp") if !is_open => plain(
            200,
            &json!({ "resource": format!("{}/mcp", wall.at), "authorization_servers": [wall.at],
                     "scopes_supported": ["read", "write"] }),
        ),
        ("GET", "/.well-known/oauth-authorization-server") if !is_open => {
            plain(200, &wall.about_sign_in())
        }
        ("POST", "/register") if registers => wall.register(json()),
        ("POST", "/token") => wall.give_tokens(&headers, &form()),
        ("POST", "/revoke") => wall.revoke(&form()),
        _ => plain(404, &json!({ "error": "not_found" })),
    }
}
