//! What an AI meets at `/mcp`, over real HTTP.

mod support;

use akasha_gate_connector::service::Tool;
use akasha_gate_core::{About, Answer, Asked, Ended, Gate, RunId, Subject};
use jiff::SignedDuration;
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, HOST, ORIGIN, WWW_AUTHENTICATE};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use support::board::{Board, Mood};
use support::web::{BEFORE, LONG, Line, NEWEST, Site};
use support::*;

struct Studio {
    board: Board,
    desk: Desk,
    gate: Gate,
    site: Site,
    run: RunId,
    token: String,
}

impl Studio {
    async fn open(judges: &[&Arc<Judge>]) -> Self {
        Self::holding(judges, LONG).await
    }

    async fn holding(judges: &[&Arc<Judge>], held: Duration) -> Self {
        let board = Board::new();
        let mut desk = Desk::new(vec![Arc::new(board.clone())]);
        for judge in judges {
            desk = desk.with(judge);
        }
        let gate = desk.gate().await;
        connect_board(&gate, "studio").await.unwrap();
        let (run, token) = gate.open_run(Subject::Task("12".into())).unwrap();
        Self {
            site: Site::holding(&gate, held).await,
            token: token.expose().into(),
            board,
            desk,
            gate,
            run,
        }
    }

    fn line(&self) -> Line {
        self.site.line(&self.token, NEWEST)
    }

    /// A line for other work.
    fn elsewhere(&self) -> Line {
        let (_, token) = self.gate.open_run(Subject::Task("34".into())).unwrap();
        self.site.line(token.expose(), NEWEST)
    }
}

async fn connect_board(gate: &Gate, name: &str) -> akasha_gate_connector::error::Result<Value> {
    let asked = json!({ "op": "connect", "account": name, "kind": "board", "person": "rin",
                        "keys": { "pin": "rin-4711" } });
    person(gate, asked).await
}

const PIN: &str = "studio__note_pin";
const LIST: &str = "studio__messages_list";

fn note(text: &str) -> Value {
    json!({ "to": "#proofs", "text": text })
}

fn keyed(text: &str, key: &str) -> Value {
    json!({ "to": "#proofs", "text": text, "gate": { "key": key } })
}

fn told(result: &Value) -> &Value {
    &result["structuredContent"]["gate"]
}

fn words(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

/// The call as the person sees it.
fn seen(gate: &Gate, result: &Value) -> Value {
    let id = told(result)["call"].as_str().unwrap();
    json!(gate.call_state(&gate.person(), id.into()).unwrap())
}

#[tokio::test]
async fn an_ai_finds_the_tools_of_every_account_and_those_of_gate() {
    let studio = Studio::open(&[]).await;
    connect_board(&studio.gate, "attic").await.unwrap();
    for version in [NEWEST, BEFORE] {
        let tools = studio.site.line(&studio.token, version).tools().await;
        let find = |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap();
        let names: Vec<_> = tools
            .iter()
            .map(|one| one["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "attic__note_pin",
                "attic__messages_list",
                PIN,
                LIST,
                "gate__accounts",
                "gate__call",
                "gate__calls",
                "gate__withdraw"
            ]
        );
        let schema = &find(PIN)["inputSchema"];
        assert_eq!(schema["properties"]["text"]["type"], "string");
        let gate = &schema["properties"]["gate"]["properties"];
        let mut fields: Vec<_> = gate.as_object().unwrap().keys().collect();
        fields.sort();
        assert_eq!(fields, ["goes_on", "key", "reason", "until"]);
        assert_eq!(schema["required"], json!(["text"]));
        // Nothing has to be said about what only reads.
        assert!(find(LIST)["inputSchema"]["properties"]["gate"].is_null());
        assert_eq!(find(LIST)["annotations"]["readOnlyHint"], true);
        assert_eq!(find(PIN)["annotations"]["readOnlyHint"], false);
    }
}

#[tokio::test]
async fn both_revisions_of_the_protocol_are_served_without_a_session() {
    let studio = Studio::open(&[]).await;
    let before = studio.site.line(&studio.token, BEFORE);
    let hello = json!({ "protocolVersion": BEFORE, "capabilities": {},
                        "clientInfo": { "name": "trial", "version": "1" } });
    let answer = before.send("initialize", hello).await;
    assert_eq!(answer.status(), StatusCode::OK);
    assert!(!answer.headers().contains_key("mcp-session-id"));
    let answer: Value = serde_json::from_str(&answer.text().await.unwrap()).unwrap();
    assert_eq!(answer["result"]["protocolVersion"], BEFORE);
    assert!(answer["result"]["capabilities"]["tools"].is_object());

    let found = studio.line().ask("server/discover", json!({})).await;
    let mut versions = found["result"]["supportedVersions"]
        .as_array()
        .unwrap()
        .clone();
    versions.sort_by_key(ToString::to_string);
    assert_eq!(versions, [BEFORE, NEWEST]);

    for (line, text) in [(before, "Dry."), (studio.line(), "Wet.")] {
        let result = line.call(PIN, note(text)).await;
        assert_eq!(told(&result)["state"], "done", "{result}");
        assert_eq!(result["isError"], false);
    }
    assert_eq!(studio.board.pinned(), ["Dry.", "Wet."]);
}

#[tokio::test]
async fn the_official_client_can_use_it() {
    use rmcp::ServiceExt;
    use rmcp::model::CallToolRequestParams;
    use rmcp::transport::StreamableHttpClientTransport;
    use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;

    let studio = Studio::open(&[]).await;
    let line = studio.line();
    let config = StreamableHttpClientTransportConfig::with_uri(line.address.as_str())
        .auth_header(line.token.as_str());
    let client = ().serve(StreamableHttpClientTransport::from_config(config)).await.unwrap();
    let tools = client.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|tool| tool.name == PIN));
    let arguments = note("Dry.").as_object().unwrap().clone();
    let asked = CallToolRequestParams::new(PIN).with_arguments(arguments);
    let result = client.call_tool(asked).await.unwrap();
    let result = result.structured_content.unwrap();
    assert_eq!(result["gate"]["state"], "done");
    assert_eq!(studio.board.pinned(), ["Dry."]);
}

#[tokio::test]
async fn nobody_from_another_page_or_under_another_name_gets_in() {
    let studio = Studio::open(&[]).await;
    let line = studio.line();
    let port = studio.site.address.port();
    let own = studio.site.origin();
    let at = |host: &str| format!("{host}:{port}");
    let (localhost, loopback) = (at("localhost"), at("127.0.0.1"));
    for (host, origin, expected) in [
        (loopback.as_str(), None, 200),
        // The program that runs Gate may stand behind something that has
        // another port than it has itself.
        ("127.0.0.1:9", None, 200),
        (&localhost, None, 200),
        (&localhost, Some(own.as_str()), 200),
        // What a name of somebody else's leads to this computer with.
        (&at("rebound.example"), None, 403),
        ("rebound.example", None, 403),
        ("localhost.rebound.example", None, 403),
        ("127.0.0.1.rebound.example", None, 403),
        ("localhost@rebound.example", None, 403),
        ("", None, 403),
        (&localhost, Some("https://evil.example"), 403),
        (&localhost, Some("http://localhost:9"), 403),
        (&localhost, Some(&format!("https://localhost:{port}")), 403),
        (&localhost, Some("null"), 403),
    ] {
        let mut headers = line.headers("tools/list", None);
        headers.insert(HOST, host.parse().unwrap());
        if let Some(origin) = origin {
            headers.insert(ORIGIN, origin.parse().unwrap());
        }
        let answer = line
            .http
            .post(&line.address)
            .headers(headers)
            .body(line.body("tools/list", json!({})).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), expected, "{host} {origin:?}");
        assert!(!answer.headers().contains_key("access-control-allow-origin"));
    }
}

#[tokio::test]
async fn only_the_token_of_an_open_run_lets_in() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let line = studio.line();
    let tried = async |authorization: Option<&str>| {
        let mut headers = line.headers("tools/call", Some(PIN));
        headers.remove(AUTHORIZATION);
        if let Some(authorization) = authorization {
            headers.insert(AUTHORIZATION, authorization.parse().unwrap());
        }
        let params = json!({ "name": PIN, "arguments": note("Dry.") });
        let body = line.body("tools/call", params).to_string();
        let asked = line.http.post(&line.address).headers(headers).body(body);
        asked.send().await.unwrap()
    };
    let bearer = format!("Bearer {}", studio.token);
    let guessed = format!("Bearer {}", "0".repeat(studio.token.len()));
    for wrong in [
        None,
        Some(guessed.as_str()),
        Some("Bearer "),
        Some(&studio.token),
        Some(&format!("Basic {}", studio.token)),
        Some(&format!("Bearer {}", studio.run)),
    ] {
        let answer = tried(wrong).await;
        assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
        assert!(answer.headers().contains_key(WWW_AUTHENTICATE));
        assert!(!answer.text().await.unwrap().contains(&studio.token));
    }
    let (_, lapsing) = studio.gate.open_run(Subject::Task("12".into())).unwrap();
    studio.gate.close_run(&studio.run).unwrap();
    assert_eq!(
        tried(Some(&bearer)).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let lapsing = format!("Bearer {}", lapsing.expose());
    studio.desk.watch.turn(SignedDuration::from_hours(25));
    assert_eq!(
        tried(Some(&lapsing)).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert!(judge.asked().is_empty());
}

#[tokio::test]
async fn what_an_ai_says_about_a_call_reaches_the_hooks_and_not_the_service() {
    let judge = Judge::deciding("judge", &[About::Out], |_| Some(Answer::Pass));
    let studio = Studio::open(&[&judge]).await;
    let until = studio.desk.watch.now() + SignedDuration::from_hours(2);
    let mut arguments = note("Dry.");
    arguments["gate"] = json!({ "key": "a", "reason": "they asked", "goes_on": true,
                                "until": until });
    let result = studio.line().call(PIN, arguments).await;
    assert_eq!(told(&result)["state"], "done", "{result}");
    let Asked::Out(call) = judge.asked().remove(0).about else {
        panic!("it is about a call");
    };
    assert_eq!(call.arguments, note("Dry."));
    assert_eq!(call.tool, "note.pin");
    assert_eq!(call.said.key.as_deref(), Some("a"));
    assert_eq!(call.said.reason.as_deref(), Some("they asked"));
    assert!(call.said.goes_on);
    assert_eq!(call.said.until, Some(until));
}

#[tokio::test]
async fn the_service_never_gets_what_is_said_to_gate_though_the_tool_only_reads() {
    let judge = Judge::deciding("judge", &[About::Out], |_| Some(Answer::Pass));
    let studio = Studio::open(&[&judge]).await;
    let list = json!({ "to": "#proofs", "gate": { "key": "a" } });
    let result = studio.line().call(LIST, list).await;
    assert_eq!(told(&result)["state"], "done", "{result}");
    let Asked::Out(call) = judge.asked().remove(0).about else {
        panic!("it is about a call");
    };
    assert_eq!(call.arguments, json!({ "to": "#proofs" }));
    assert_eq!(call.said.key.as_deref(), Some("a"));
}

#[tokio::test]
async fn what_cannot_be_called_is_told_without_repeating_it() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let line = studio.line();
    let with = |gate: Value| json!({ "to": "#proofs", "text": "Dry.", "gate": gate });
    for (tool, arguments, code) in [
        (PIN, with(json!("SECRET")), "malformed_request"),
        (PIN, with(json!({ "SECRET": 1 })), "malformed_request"),
        (
            PIN,
            with(json!({ "goes_on": "SECRET" })),
            "malformed_request",
        ),
        (PIN, with(json!({ "until": "SECRET" })), "malformed_request"),
        (PIN, with(json!({ "key": "" })), "malformed_request"),
        (
            PIN,
            json!({ "to": "SECRET", "text": "Dry." }),
            "unknown_target",
        ),
        ("gate__calls", json!({ "SECRET": 1 }), "malformed_request"),
        (
            "gate__calls",
            json!({ "state": "SECRET" }),
            "malformed_request",
        ),
        ("gate__call", json!({ "call": "SECRET" }), "unknown_request"),
        ("gate__call", json!({}), "malformed_request"),
        ("gate__withdraw", json!({ "call": "77" }), "unknown_request"),
    ] {
        let result = line.call(tool, arguments).await;
        assert_eq!(result["isError"], true, "{tool}");
        let error = &result["structuredContent"]["error"];
        assert_eq!(error["code"], code, "{tool} {result}");
        assert!(!result.to_string().contains("SECRET"), "{result}");
    }
    for nothing in [
        "studio__note.pin",
        "attic__note_pin",
        "studio__fly",
        "note_pin",
    ] {
        let params = json!({ "name": nothing, "arguments": {} });
        let answer = line.ask("tools/call", params).await;
        assert_eq!(answer["error"]["code"], -32602, "{answer}");
    }
    assert!(judge.asked().is_empty());
}

#[tokio::test]
async fn an_ai_is_told_what_the_hooks_made_of_its_call() {
    let judge = Judge::deciding("judge", &[About::Out, About::Result], |question| {
        let say = Some("said the judge".to_owned());
        let stop = |code: &str| {
            let code = code.parse().unwrap();
            Answer::Stop {
                code,
                say: say.clone(),
            }
        };
        let text = |arguments: &Value| arguments["text"].as_str().unwrap_or_default().to_owned();
        Some(match &question.about {
            Asked::Out(call) if text(&call.arguments) == "an insult" => stop("insult"),
            Asked::Out(call) if text(&call.arguments) == "Wet." => Answer::Rewrite {
                value: note("Dry."),
                say: say.clone(),
            },
            Asked::Result(call, _) if text(&call.arguments) == "a secret" => stop("secret"),
            _ => Answer::Pass,
        })
    });
    let studio = Studio::open(&[&judge]).await;
    let line = studio.line();
    let noted = json!([{ "hook": "judge", "say": "said the judge" }]);

    let stopped = line.call(PIN, note("an insult")).await;
    assert_eq!(stopped["isError"], true);
    let gate = told(&stopped);
    assert_eq!(gate["state"], "stopped");
    assert_eq!(
        (&gate["hook"], &gate["code"]),
        (&json!("judge"), &json!("insult"))
    );
    assert_eq!(gate["say"], "said the judge");
    assert!(words(&stopped).contains("said the judge"));

    let rewritten = line.call(PIN, note("Wet.")).await;
    assert_eq!(rewritten["isError"], false);
    assert_eq!(told(&rewritten)["state"], "done");
    assert_eq!(told(&rewritten)["notes"], noted);
    assert!(words(&rewritten).contains("said the judge"));

    let withheld = line.call(PIN, note("a secret")).await;
    assert_eq!(withheld["isError"], false);
    assert_eq!(told(&withheld)["state"], "done");
    assert_eq!(told(&withheld)["withheld"], true);
    assert!(withheld["structuredContent"]["result"].is_null());
    assert_eq!(studio.board.pinned(), ["Dry.", "a secret"]);

    let read = line.call(LIST, json!({ "to": "#proofs" })).await;
    let result = &read["structuredContent"]["result"];
    assert_eq!(result["notes"], json!(["Dry.", "a secret"]));
    // Some clients show the AI nothing but the text.
    assert!(words(&read).contains("a secret"));
    assert_eq!(told(&read)["withheld"], false);

    studio.board.set(Mood::Refuses);
    let failed = line.call(PIN, note("Red.")).await;
    assert_eq!(failed["isError"], true);
    assert_eq!(told(&failed)["state"], "failed");
    assert_eq!(told(&failed)["code"], "board_full");
    studio.board.set(Mood::Breaks);
    let unknown = line.call(PIN, note("Blue.")).await;
    assert_eq!(unknown["isError"], true);
    assert_eq!(told(&unknown)["state"], "unknown");
}

#[tokio::test]
async fn a_hook_that_takes_long_lets_go_of_the_ai_and_the_call_goes_on() {
    let judge = Judge::slow("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let line = studio.line();
    let waiting = line.call(PIN, note("Dry.")).await;
    assert_eq!(waiting["isError"], false);
    assert_eq!(told(&waiting)["state"], "waiting");
    assert!(words(&waiting).contains(told(&waiting)["call"].as_str().unwrap()));

    judge.next().await.pass();
    let end = outcome(&studio.gate).await;
    assert_eq!(end["body"]["call"], told(&waiting)["call"]);
    let asked = json!({ "call": told(&waiting)["call"] });
    let shown = line.call("gate__call", asked).await;
    let call = &shown["structuredContent"]["call"];
    assert_eq!(call["state"], "done");
    assert_eq!(call["arguments"], note("Dry."));
}

#[tokio::test]
async fn an_ai_is_let_go_when_the_service_does_not_even_say_what_a_call_would_do() {
    let studio = Studio::holding(&[], Duration::from_millis(100)).await;
    studio.board.set(Mood::Pondering);
    let line = studio.line();
    let answer = line.call(PIN, keyed("hello", "a")).await;
    assert_eq!(answer["isError"], true);
    let code = &answer["structuredContent"]["error"]["code"];
    assert_eq!(code, "service_unreachable", "{answer}");

    // Nothing was kept of it, so it can be made again.
    studio.board.set(Mood::Fine);
    let patient = Site::holding(&studio.gate, LONG).await;
    let line = patient.line(&studio.token, NEWEST);
    let again = line.call(PIN, keyed("hello", "a")).await;
    assert_eq!(told(&again)["state"], "done", "{again}");
    assert_eq!(studio.board.pinned(), ["hello"]);
}

#[tokio::test]
async fn an_ai_is_held_only_for_a_while() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::holding(&[&judge], Duration::from_millis(100)).await;
    let waiting = studio.line().call(PIN, note("Dry.")).await;
    assert_eq!(told(&waiting)["state"], "waiting");
    assert!(judge.next().await.pass());
    assert_eq!(outcome(&studio.gate).await["body"]["state"], "done");
}

#[tokio::test]
async fn an_ai_sees_and_takes_back_the_calls_of_its_own_work_only() {
    let judge = Judge::slow("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let (line, other) = (studio.line(), studio.elsewhere());
    let own = line.call(PIN, keyed("Dry.", "a")).await;
    let foreign = other.call(PIN, note("Wet.")).await;
    let named = |result: &Value| json!({ "call": told(result)["call"] });

    let calls = line
        .call("gate__calls", json!({ "state": "waiting", "limit": 5 }))
        .await;
    let calls = calls["structuredContent"]["calls"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["id"], told(&own)["call"]);
    let by_key = line.call("gate__calls", json!({ "key": "b" })).await;
    assert_eq!(by_key["structuredContent"]["calls"], json!([]));
    for tool in ["gate__call", "gate__withdraw"] {
        let refused = line.call(tool, named(&foreign)).await;
        let error = &refused["structuredContent"]["error"];
        assert_eq!(error["code"], "unknown_request", "{tool}");
    }

    let taken = line.call("gate__withdraw", named(&own)).await;
    assert_eq!(taken["structuredContent"]["withdrawn"], true);
    let again = line.call("gate__withdraw", named(&own)).await;
    assert_eq!(again["structuredContent"]["withdrawn"], false);
    assert_eq!(seen(&studio.gate, &foreign)["state"], "waiting");

    let accounts = line.call("gate__accounts", json!({})).await;
    let accounts = &accounts["structuredContent"]["accounts"];
    assert_eq!(accounts[0]["name"], "studio");
    assert!(!accounts.to_string().contains("4711"));
}

#[tokio::test]
async fn a_call_nobody_waits_for_any_more_is_taken_back_while_the_hooks_have_it() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let calling = studio.line().calling(PIN, note("Dry."));
    let put = judge.next().await;
    calling.abort();
    let call = json!({ "id": put.question.call });
    let ended = until_state(&studio.gate, &call, "failed").await;
    assert_eq!(ended["code"], "withdrawn");
    eventually("the hook hears of it", async || {
        (judge.ended() == [Ended::Withdrawn]).then_some(())
    })
    .await;
    assert!(studio.board.pinned().is_empty());
}

#[tokio::test]
async fn a_client_of_the_earlier_revision_takes_back_a_call_by_saying_so() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let line = studio.site.line(&studio.token, BEFORE);
    let calling = line.calling(PIN, note("Dry."));
    let put = judge.next().await;
    let call = json!({ "id": put.question.call });

    // Other work numbers its requests alike.
    let mut other = studio.elsewhere();
    other.version = BEFORE;
    assert_eq!(other.cancel(1).await, StatusCode::ACCEPTED);
    a_while().await;
    assert!(judge.ended().is_empty());

    assert_eq!(line.cancel(1).await, StatusCode::ACCEPTED);
    let ended = until_state(&studio.gate, &call, "failed").await;
    assert_eq!(ended["code"], "withdrawn");
    assert!(studio.board.pinned().is_empty());
    calling.abort();
}

#[tokio::test]
async fn no_call_is_taken_back_where_two_go_by_one_number() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let line = studio.site.line(&studio.token, BEFORE);
    let first = line.calling(PIN, note("Dry."));
    let one = judge.next().await;
    let second = line.calling(PIN, note("Wet."));
    let two = judge.next().await;
    line.cancel(1).await;
    a_while().await;
    assert!(one.pass() && two.pass());
    for calling in [first, second] {
        assert_eq!(told(&calling.await.unwrap())["state"], "done");
    }
}

#[tokio::test]
async fn only_a_proper_cancellation_takes_a_call_back() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let line = studio.site.line(&studio.token, BEFORE);
    let calling = line.calling(PIN, note("Dry."));
    let put = judge.next().await;
    let proper = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled",
                         "params": { "requestId": 1 } });
    let with = |change: &dyn Fn(&mut Value)| {
        let mut body = proper.clone();
        change(&mut body);
        body
    };
    let json = "application/json";
    for (method, kind, version, body) in [
        ("PUT", json, BEFORE, proper.clone()),
        ("POST", "text/plain", BEFORE, proper.clone()),
        ("POST", json, "1999-01-01", proper.clone()),
        ("POST", json, BEFORE, with(&|body| body["id"] = json!(2))),
        (
            "POST",
            json,
            BEFORE,
            with(&|body| body["jsonrpc"] = json!("1.0")),
        ),
        (
            "POST",
            json,
            BEFORE,
            with(&|body| {
                body.as_object_mut().unwrap().remove("jsonrpc");
            }),
        ),
        ("POST", json, BEFORE, json!([proper])),
    ] {
        let mut headers = line.headers("notifications/cancelled", None);
        headers.insert("content-type", kind.parse().unwrap());
        headers.insert("mcp-protocol-version", version.parse().unwrap());
        let asked = line
            .http
            .request(method.parse().unwrap(), &line.address)
            .headers(headers)
            .body(body.to_string());
        let answer = asked.send().await.unwrap();
        assert_ne!(answer.status(), StatusCode::ACCEPTED, "{method} {body}");
    }
    a_while().await;
    assert!(judge.ended().is_empty());
    assert!(put.pass());
    assert_eq!(told(&calling.await.unwrap())["state"], "done");
}

/// Calls until there is no place left, each under a number of its own.
async fn crowd(line: &Line, judge: &Judge) -> Vec<Put> {
    let mut puts = Vec::new();
    loop {
        let mut line = line.clone();
        line.number = puts.len() as i64;
        let text = format!("Note {}.", line.number);
        assert!(puts.len() < 100, "nothing ends it");
        let params = json!({ "name": PIN, "arguments": note(&text) });
        let mut sending = tokio::spawn(async move { line.send("tools/call", params).await });
        tokio::select! {
            answer = &mut sending => {
                assert_eq!(answer.unwrap().status(), StatusCode::TOO_MANY_REQUESTS);
                return puts;
            }
            put = judge.next() => puts.push(put),
        }
    }
}

#[tokio::test]
async fn a_call_can_be_given_up_although_no_place_is_left() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let line = studio.site.line(&studio.token, BEFORE);
    let puts = crowd(&line, &judge).await;
    assert_eq!(line.cancel(3).await, StatusCode::ACCEPTED);
    let call = json!({ "id": puts[3].question.call });
    let ended = until_state(&studio.gate, &call, "failed").await;
    assert_eq!(ended["code"], "withdrawn");
    eventually("its place is free", async || {
        let answer = line.send("tools/list", json!({})).await;
        (answer.status() == StatusCode::OK).then_some(())
    })
    .await;

    // Nobody holds more than a few by not finishing what they say.
    let _filling = line.calling(PIN, note("The last one."));
    judge.next().await;
    let address = studio.site.address;
    let head = format!(
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\n\
         Content-Type: application/json\r\nContent-Length: 100\r\n\r\n{{",
        studio.token
    );
    let mut talking = tokio::task::JoinSet::new();
    for _ in 0..30 {
        let head = head.clone();
        talking.spawn(async move {
            let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
            stream.write_all(head.as_bytes()).await.unwrap();
            let mut answer = vec![0; 1024];
            let read = stream.read(&mut answer).await.unwrap();
            assert!(answer[..read].starts_with(b"HTTP/1.1 429 "));
        });
    }
    for _ in 0..20 {
        let answered = tokio::time::timeout(Duration::from_secs(10), talking.join_next());
        answered
            .await
            .expect("most are refused at once")
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn a_call_on_its_way_is_finished_without_the_ai() {
    let studio = Studio::open(&[]).await;
    let hold = studio.board.hold();
    let calling = studio.line().calling(PIN, note("Dry."));
    hold.reached.notified().await;
    calling.abort();
    a_while().await;
    hold.go_on.notify_one();
    let end = outcome(&studio.gate).await;
    assert_eq!(end["body"]["state"], "done");
    assert_eq!(studio.board.pinned(), ["Dry."]);
}

#[tokio::test]
async fn a_call_somebody_else_still_counts_on_is_not_taken_back() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let hasty = Site::holding(&studio.gate, Duration::from_millis(50)).await;

    // Another client waits for the same.
    let first = studio.line().calling(PIN, keyed("Dry.", "a"));
    let put = judge.next().await;
    let second = studio.line().calling(PIN, keyed("Dry.", "a"));
    a_while().await;
    first.abort();
    a_while().await;
    assert!(put.pass());
    assert_eq!(told(&second.await.unwrap())["state"], "done");

    // Or somebody was told that it waits.
    let line = hasty.line(&studio.token, NEWEST);
    let waiting = line.call(PIN, keyed("Wet.", "b")).await;
    assert_eq!(told(&waiting)["state"], "waiting");
    let put = judge.next().await;
    let third = studio.line().calling(PIN, keyed("Wet.", "b"));
    a_while().await;
    third.abort();
    a_while().await;
    assert!(put.pass());
    assert_eq!(outcome(&studio.gate).await["body"]["state"], "done");
    assert_eq!(studio.board.pinned(), ["Dry.", "Wet."]);
}

#[tokio::test]
async fn the_same_key_is_the_same_call_and_is_done_once() {
    let studio = Studio::open(&[]).await;
    let line = studio.line();
    let first = line.call(PIN, keyed("Dry.", "a")).await;
    let again = line.call(PIN, keyed("Dry.", "a")).await;
    assert_eq!(first, again);
    let other = line.call(PIN, keyed("Wet.", "a")).await;
    assert_eq!(other["structuredContent"]["error"]["code"], "key_reused");
    assert_eq!(studio.board.pinned(), ["Dry."]);
}

#[tokio::test]
async fn a_call_outlives_a_stop_of_gate_that_its_ai_waited_through() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let calling = studio.line().calling(PIN, keyed("Dry.", "a"));
    judge.next().await;
    studio.gate.stop().await;
    let before = calling.await.unwrap();
    assert_eq!(told(&before)["state"], "waiting");
    let line = studio.line();
    let answer = line.send("tools/list", json!({})).await;
    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);

    let gate = studio.desk.gate().await;
    let site = Site::open(&gate).await;
    let calling = site
        .line(&studio.token, NEWEST)
        .calling(PIN, keyed("Dry.", "a"));
    judge.next().await.pass();
    let after = calling.await.unwrap();
    assert_eq!(told(&after)["state"], "done");
    assert_eq!(told(&after)["call"], told(&before)["call"]);
    assert_eq!(studio.board.pinned(), ["Dry."]);
}

#[tokio::test]
async fn no_two_tools_ever_have_one_name() {
    const ALIKE: &[(&str, bool)] = &[("note.pin", false), ("note_pin", false)];
    const LIKE_GATES: &[(&str, bool)] = &[("calls", true)];
    let studio = Studio::open(&[]).await;
    let set = |tools| studio.board.0.lock().unwrap().tools = tools;

    set(ALIKE);
    // In an account that is open neither is offered any more.
    let names = studio.line().names().await;
    assert!(names.iter().all(|name| name.starts_with("gate__")));
    let refused = connect_board(&studio.gate, "attic").await;
    assert_eq!(code(refused), "invalid_configuration");
    set(LIKE_GATES);
    let refused = connect_board(&studio.gate, "gate").await;
    assert_eq!(code(refused), "invalid_configuration");
    assert_eq!(studio.gate.accounts().len(), 1);
    connect_board(&studio.gate, "attic").await.unwrap();

    studio.gate.stop().await;
    set(ALIKE);
    let started = Gate::start(studio.desk.settings()).await;
    assert_eq!(started.err().unwrap().code(), "invalid_configuration");
}

#[tokio::test]
async fn an_ai_reads_what_the_service_says_about_a_tool() {
    let studio = Studio::open(&[]).await;
    let told = |description: Option<&str>| Tool {
        description: description.map(Into::into),
        ..Tool::new("stamp", true, json!({ "type": "object" }))
    };
    studio.board.0.lock().unwrap().told = Some(vec![told(Some("Presses a stamp on it."))]);
    let tools = studio.line().tools().await;
    let said = tools[0]["description"].as_str().unwrap();
    assert!(said.contains("in the account `studio`"), "{said}");
    assert!(said.ends_with("Presses a stamp on it."), "{said}");
}

#[tokio::test]
async fn nobody_can_use_up_what_the_others_need() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = Studio::open(&[&judge]).await;
    let line = studio.line();
    let long = "x".repeat(2 * 1024 * 1024);
    let params = json!({ "name": PIN, "arguments": note(&long) });
    let answer = line.send("tools/call", params).await;
    assert_eq!(answer.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(judge.asked().is_empty());

    let mut held = Vec::new();
    let refused = loop {
        let number = held.len();
        assert!(number < 100, "nothing ends it");
        let params = json!({ "name": PIN, "arguments": note(&format!("Note {number}.")) });
        let mut sending = tokio::spawn({
            let line = line.clone();
            async move { line.send("tools/call", params).await }
        });
        tokio::select! {
            answer = &mut sending => break answer.unwrap(),
            _ = judge.next() => held.push(sending),
        }
    };
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    // Work goes on for everybody else, and for the same once a place is free.
    assert!(!studio.elsewhere().tools().await.is_empty());
    held.pop().unwrap().abort();
    eventually("there is a place again", async || {
        let answer = line.send("tools/list", json!({})).await;
        (answer.status() == StatusCode::OK).then_some(())
    })
    .await;
}

#[tokio::test]
async fn whoever_is_refused_learns_it_although_they_were_not_done_talking() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let studio = Studio::open(&[]).await;
    let address = studio.site.address;
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let head = format!("POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Length: 200000\r\n\r\n");
    stream.write_all(head.as_bytes()).await.unwrap();
    a_while().await;
    for _ in 0..10 {
        stream.write_all(&[b'x'; 20_000]).await.unwrap();
        tokio::task::yield_now().await;
    }
    let mut answer = vec![0; 1024];
    let read = stream.read(&mut answer).await.unwrap();
    assert!(answer[..read].starts_with(b"HTTP/1.1 401 "));
}

#[tokio::test]
async fn no_log_has_the_token_or_a_key() {
    log::keep();
    let judge = Judge::deciding("judge", &[About::Out], |_| Some(Answer::Pass));
    let studio = Studio::open(&[&judge]).await;
    let line = studio.line();
    let text = "a text for nobody's log";
    let result = line.call(PIN, note(text)).await;
    assert_eq!(told(&result)["state"], "done");
    let nobody = studio.site.line("a-guessed-token", NEWEST);
    nobody.send("tools/list", json!({})).await;
    for secret in [studio.token.as_str(), "a-guessed-token", "rin-4711"] {
        assert_eq!(log::lines_with(secret), Vec::<String>::new());
    }
    // The library for the protocol does write at its lowest level, which
    // `Entrance::router` warns of.
    let lines = log::lines_with(text);
    let of_the_library = |line: &String| line.contains("TRACE") && line.contains("rmcp");
    assert!(lines.iter().all(of_the_library), "{lines:?}");
    nowhere_on_disk(studio.desk.dir.path(), &studio.token);
}
