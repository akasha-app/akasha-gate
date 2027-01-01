use super::*;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{Method, StatusCode};
use axum::response::Response;
use serde_json::json;
use std::sync::{Arc, Mutex};

/// How a server meets a call of a tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mood {
    Fine,
    /// It says this with nothing else.
    Says(u16),
    /// It refuses the call in the words of the protocol.
    Refuses(i64),
    /// The stream ends before the answer.
    BreaksOff,
    /// It asks the client for something first, in the stream.
    AsksFirst,
    /// It wants to know something of the person.
    WantsMore,
    TakesLong,
    TalksOnAndOn,
}

/// A server that keeps a session, or the newer kind without one.
#[derive(Clone)]
struct Theirs {
    old: bool,
    mood: Mood,
    /// Every request, by its method.
    asked: Arc<Mutex<Vec<String>>>,
}

impl Theirs {
    async fn open(old: bool, mood: Mood) -> (Self, String) {
        let theirs = Self {
            old,
            mood,
            asked: Arc::default(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/mcp", listener.local_addr().unwrap());
        let router = Router::new().fallback(answer).with_state(theirs.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        (theirs, address)
    }

    fn asked(&self, of: &str) -> usize {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|one| *one == of).count()
    }
}

fn event(message: &Value) -> String {
    format!("event: message\ndata: {message}\n\n")
}

fn streamed(text: String) -> Response {
    let answer = Response::builder().header("content-type", "text/event-stream");
    answer.body(text.into()).unwrap()
}

fn plain(status: u16, body: &Value) -> Response {
    let answer = Response::builder()
        .status(status)
        .header("content-type", "application/json");
    answer.body(body.to_string().into()).unwrap()
}

async fn answer(State(theirs): State<Theirs>, method: Method, body: Bytes) -> Response {
    if method != Method::POST {
        theirs.asked.lock().unwrap().push(method.to_string());
        return plain(405, &json!({}));
    }
    let sent: Value = serde_json::from_slice(&body).unwrap();
    let asked = sent["method"].as_str().unwrap_or("answer").to_owned();
    theirs.asked.lock().unwrap().push(asked.clone());
    let give = |result: Value| json!({ "jsonrpc": "2.0", "id": sent["id"], "result": result });
    let fails = |code: i64| {
        json!({ "jsonrpc": "2.0", "id": sent["id"],
                "error": { "code": code, "message": "no" } })
    };
    match asked.as_str() {
        "server/discover" if theirs.old => plain(400, &json!({ "message": "no session" })),
        "server/discover" => streamed(event(&give(json!({
            "resultType": "complete", "supportedVersions": ["2026-07-28"],
            "capabilities": { "tools": {} },
            "ttlMs": 0, "cacheScope": "private",
        })))),
        "initialize" => {
            let mut answer = streamed(event(&give(json!({
                "protocolVersion": "2025-11-25", "capabilities": { "tools": {} },
                "serverInfo": { "name": "theirs", "version": "1" },
            }))));
            let headers = answer.headers_mut();
            headers.insert("mcp-session-id", "s1".parse().unwrap());
            answer
        }
        "tools/list" => {
            let mut press = json!({ "name": "press", "description": "Does it.",
                                     "inputSchema": { "type": "object" } });
            let fold = json!({ "name": "fold", "inputSchema": { "type": "object" } });
            press["annotations"] = json!({ "title": "Press it", "readOnlyHint": true });
            streamed(event(&give(match sent["params"]["cursor"].as_str() {
                None => json!({ "tools": [press], "nextCursor": "2" }),
                Some(_) => json!({ "tools": [fold] }),
            })))
        }
        "tools/call" => {
            let done = event(&give(
                json!({ "content": [{ "type": "text", "text": "{\"id\":\"7\"}" }] }),
            ));
            match theirs.mood {
                Mood::Fine => streamed(done),
                Mood::Says(status) => Response::builder()
                    .status(StatusCode::from_u16(status).unwrap())
                    .header("location", "/elsewhere")
                    .body(Body::empty())
                    .unwrap(),
                Mood::Refuses(code) => streamed(event(&fails(code))),
                Mood::BreaksOff => streamed("id: 1\ndata:\n\n".into()),
                Mood::AsksFirst => streamed(
                    event(
                        &json!({ "jsonrpc": "2.0", "id": 99, "method": "sampling/createMessage",
                                 "params": { "messages": [], "maxTokens": 5 } }),
                    ) + &done,
                ),
                Mood::WantsMore => streamed(event(&give(json!({
                    "resultType": "input_required",
                    "inputRequests": { "sure": { "method": "elicitation/create", "params": {
                        "mode": "form", "message": "Sure?",
                        "requestedSchema": { "type": "object", "properties": {} } } } },
                })))),
                Mood::TakesLong => std::future::pending().await,
                Mood::TalksOnAndOn => streamed(": and on\n".repeat(10_000) + &done),
            }
        }
        _ => plain(202, &Value::Null),
    }
}

fn server(address: &str, patience: Duration) -> Server {
    let mut server = Server::with(address, &[("authorization", "Bearer k")], patience).unwrap();
    server.largest = 10_000;
    server
}

async fn call(address: &str) -> Result<Answer, Trouble> {
    let server = server(address, Duration::from_millis(500));
    let line = server.open().await.unwrap();
    line.call("press", Map::new()).await
}

#[tokio::test]
async fn every_tool_is_listed_and_called_with_a_session_and_without() {
    for old in [false, true] {
        let (theirs, address) = Theirs::open(old, Mood::Fine).await;
        let line = server(&address, PATIENCE).open().await.unwrap();
        let tools = line.tools().await.unwrap();
        let names: Vec<_> = tools.iter().map(|tool| tool.name.as_str()).collect();
        assert_eq!(names, ["press", "fold"]);
        assert_eq!(tools[0].description.as_deref(), Some("Does it."));
        assert_eq!(tools[0].reads_only, None);
        let claimed = &tools[0].claimed;
        assert_eq!(claimed.title.as_deref(), Some("Press it"));
        assert_eq!(claimed.reads_only, Some(true));
        assert_eq!(tools[1].claimed, Claimed::default());
        let answer = line.call("press", Map::new()).await.unwrap();
        assert_eq!(answer.content, json!({ "id": "7" }));
        assert!(!answer.is_error);
        assert_eq!(theirs.asked("initialize"), usize::from(old));
        assert_eq!(theirs.asked("tools/call"), 1);
    }
}

#[tokio::test]
async fn a_call_arrives_once_and_only_a_plain_refusal_says_it_was_not_done() {
    let refused = |why| Trouble::Refused(why);
    let scenes = [
        (Mood::Says(400), refused("invalid")),
        (Mood::Says(401), refused("unauthorized")),
        (Mood::Says(403), refused("forbidden")),
        (Mood::Says(404), refused("not_found")),
        (Mood::Says(429), Trouble::Limited),
        (Mood::Says(302), Trouble::Unclear),
        (Mood::Says(307), Trouble::Unclear),
        (Mood::Says(408), Trouble::Unclear),
        (Mood::Says(500), Trouble::Unclear),
        (Mood::Says(502), Trouble::Unclear),
        (Mood::Says(200), Trouble::Unclear),
        (Mood::Says(202), Trouble::Unclear),
        (Mood::Refuses(-32602), refused("invalid")),
        (Mood::Refuses(-32601), refused("unknown_tool")),
        (Mood::Refuses(-32603), Trouble::Unclear),
        (Mood::BreaksOff, Trouble::Unclear),
        // It did nothing yet, and nobody answers it in the person's place.
        (Mood::WantsMore, refused("input_required")),
        (Mood::Refuses(-32021), refused("input_required")),
        (Mood::TakesLong, Trouble::Unclear),
        (Mood::TalksOnAndOn, Trouble::Unclear),
    ];
    for (mood, trouble) in scenes {
        for old in [false, true] {
            let (theirs, address) = Theirs::open(old, mood).await;
            assert_eq!(call(&address).await, Err(trouble.clone()), "{mood:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(theirs.asked("tools/call"), 1, "{mood:?}");
            assert_eq!(theirs.asked("GET"), 0, "{mood:?}");
        }
    }
}

#[tokio::test]
async fn what_a_server_asks_for_itself_is_not_answered() {
    let (theirs, address) = Theirs::open(true, Mood::AsksFirst).await;
    assert!(call(&address).await.is_ok());
    assert_eq!(theirs.asked("answer"), 0);
}

#[tokio::test]
async fn a_server_that_is_not_there_was_told_nothing() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/mcp", listener.local_addr().unwrap());
    drop(listener);
    let opened = server(&address, PATIENCE).open().await;
    assert_eq!(opened.err(), Some(Trouble::NeverLeft));
}

#[test]
fn a_key_goes_nowhere_unencrypted() {
    let is_taken = |address: &str| Server::new(address, &[]).is_ok();
    assert!(is_taken("https://mcp.example/"));
    assert!(is_taken("http://127.0.0.1:4000/mcp"));
    assert!(!is_taken("http://mcp.example/"));
    assert!(!is_taken("http://localhost.example/"));
    assert!(!is_taken("ftp://localhost/"));
}
