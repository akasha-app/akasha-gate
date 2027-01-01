//! Lets a person try GitHub through Gate by hand; `docs/try-github.md` leads
//! through it. It is the smallest program with a page that runs Gate within
//! itself, and forgets everything when it ends.

use akasha_gate::{
    Answer, Asked, Confirmed, EventKind, Gate, GateError, Hook, KeySource, MasterKey, NewAccount,
    Question, Request, Said, Settings, SignInAnswer, State, Task, Waiting, Web, connectors,
};
use axum::Router;
use axum::extract::{Query, State as Shared};
use axum::response::Html;
use axum::routing::get;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, oneshot};

const ORIGIN: &str = "http://localhost:4175";
const ACCOUNT: &str = "hub";

/// Asks at the terminal about everything that is not known to only read.
struct Person(mpsc::Sender<(Value, oneshot::Sender<bool>)>);

impl Hook for Person {
    fn name(&self) -> &str {
        "person"
    }

    fn ask<'a>(&'a self, question: &'a Question, _wait: &'a Waiting) -> Task<'a, Answer> {
        Box::pin(async move {
            let Asked::Out(call) = &question.about else {
                return Answer::Pass;
            };
            let known = call.known.as_ref();
            if known.is_some_and(|known| known.reads_only == Some(true)) {
                return Answer::Pass;
            }
            let (answer, answered) = oneshot::channel();
            let shown = json!({ "tool": call.tool, "arguments": call.arguments, "known": known });
            let is_asked = self.0.send((shown, answer)).await.is_ok();
            match is_asked && answered.await.unwrap_or(false) {
                true => Answer::Pass,
                false => Answer::Stop {
                    code: "not_agreed".parse().expect("a code"),
                    say: None,
                },
            }
        })
    }
}

/// The page that takes the keys, and comes back to itself.
async fn page(
    Shared(gate): Shared<Gate>,
    Query(came): Query<HashMap<String, String>>,
) -> Html<String> {
    let given = |name: &str| came.get(name).cloned();
    let why = |error: GateError| format!("It failed: {error}");
    let said = match (given("state"), given("code"), given("failed")) {
        (Some(state), code, _) => {
            let answer = code.map_or(SignInAnswer::Refused, |code| SignInAnswer::Code {
                code,
                issuer: given("iss"),
            });
            match gate.finish_sign_in(&state, answer).await {
                Ok(Some(_)) => "Connected. Go on at the terminal.".into(),
                Ok(None) => "You refused it. Nothing is connected.".into(),
                Err(error) => why(error),
            }
        }
        (None, _, Some(code)) => {
            format!("It failed: {code} {}", given("why").unwrap_or_default())
        }
        _ => {
            let new = NewAccount {
                name: ACCOUNT.into(),
                service: "github".into(),
                person: None,
                description: None,
                replace: false,
            };
            match gate.begin_sign_in(new, "/github", Confirmed::by_the_person()) {
                Ok(form) => {
                    let field = |name: &String| {
                        format!("<p><label>{name} <input type=password name={name}></label>")
                    };
                    let fields: String = form.fields.iter().map(field).collect();
                    return Html(format!(
                        "<form method=post action=\"{}\">{fields}<p><button>Sign in</button></form>",
                        form.post_to
                    ));
                }
                Err(error) => why(error),
            }
        }
    };
    Html(said.replace('&', "&amp;").replace('<', "&lt;"))
}

async fn tell_what_arrives(gate: Gate) {
    let who = "person".into();
    while let Ok(events) = gate.events(&who, 20, Duration::from_secs(20)).await {
        for event in &events {
            if event.kind != EventKind::Outcome {
                let body = &event.body;
                println!(
                    "ARRIVED {} {} by {} call {}: {}",
                    body["what"],
                    body["item"]["name"],
                    body["by"],
                    json!(event.provenance)["call"],
                    body["item"]["title"],
                );
            }
        }
        let ids: Vec<_> = events.iter().map(|event| event.id.clone()).collect();
        if gate.confirm(&who, &ids).is_err() {
            return;
        }
    }
}

/// Carries out one line, and says what came of it.
async fn carry_out(gate: &Gate, line: &str, count: usize) -> Result<Value, GateError> {
    let accounts = gate.accounts();
    let account = accounts
        .iter()
        .find(|one| one.name == ACCOUNT && one.ended.is_none())
        .ok_or(GateError::UnknownAccount)?;
    match line.split_once(' ').unwrap_or((line, "{}")) {
        ("tools", _) => {
            let tools = gate.tools(&account.id)?.into_iter();
            Ok(tools
                .map(|tool| (tool.name, json!({ "only_reads": tool.reads_only })))
                .collect::<serde_json::Map<_, _>>()
                .into())
        }
        ("disconnect", _) => {
            let by = Confirmed::by_the_person();
            Ok(json!(gate.disconnect(&account.id, by).await?))
        }
        (tool, arguments) => {
            let arguments = serde_json::from_str(arguments)
                .map_err(|_| GateError::Malformed("after the tool comes one JSON object".into()))?;
            let request = Request {
                account: ACCOUNT.into(),
                tool: tool.into(),
                arguments,
                said: Said {
                    key: Some(count.to_string()),
                    ..Said::default()
                },
            };
            let patience = Duration::from_secs(600);
            Ok(match gate.call(&gate.akasha(), request, patience).await? {
                State::Done { result, .. } => json!({ "done": result }),
                State::Failed { code } => json!({ "failed": code }),
                state => json!(state.name()),
            })
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    akasha_gate::harden();
    let dir = tempfile::tempdir()?;
    let (asks, mut asked) = mpsc::channel(1);
    let gate = Gate::start(Settings {
        dir: dir.path().join("gate"),
        key: KeySource::Given(MasterKey::parse(&MasterKey::generate())?),
        connectors: connectors(),
        hooks: vec![Arc::new(Person(asks))],
        receivers: vec!["person".into()],
        web: Web {
            origin: ORIGIN.into(),
            grant_page: "/allow".into(),
        },
    })
    .await?;
    let site = Router::new()
        .route("/github", get(page))
        .with_state(gate.clone())
        .merge(gate.router());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 4175)).await?;
    let serving = tokio::spawn(async move { axum::serve(listener, site).await });
    tokio::spawn(tell_what_arrives(gate.clone()));
    println!("Open {ORIGIN}/github to sign in. Then type: tools, disconnect, or a tool");
    println!("and its arguments as JSON. End with Ctrl-D.");

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut count = 0;
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        count += 1;
        let work = carry_out(&gate, line.trim(), count);
        tokio::pin!(work);
        let came = loop {
            tokio::select! {
                came = &mut work => break came,
                Some((shown, answer)) = asked.recv() => {
                    println!("{shown:#}\nDo it? Type yes:");
                    let said = lines.next_line().await?;
                    let _ = answer.send(said.is_some_and(|said| said.trim() == "yes"));
                }
            }
        };
        match came {
            Ok(came) => println!("{came:#}"),
            Err(error) => println!("{}: {error}", error.code()),
        }
    }
    gate.stop().await;
    serving.abort();
    Ok(())
}
