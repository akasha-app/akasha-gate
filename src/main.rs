mod root;
mod services;

use akasha_gate::{GateError, MasterKey, Result, harden};
use akasha_gate_connector::text;
use akasha_gate_connector_slack::MANIFEST;
use akasha_gate_core::{Gate, Settings, ask, parse, socket};
use akasha_gate_vault::keys;
use root::directory;
use serde_json::{Value, json};
use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::process::ExitCode;

const HELP: &str = "\
The only way from an assistant to outside services. What may happen is decided
by the hooks in config.toml. Without any, everything passes.

usage: akasha-gate serve
       akasha-gate <operation> [<argument>...] [--<option> <value>...]
       akasha-gate <operation> - < request.json

Run it:
  serve                    hold the accounts until stopped
  key                      print a new master key, for AKASHA_GATE_KEY on a server
  manifest                 print the definition of the Slack app to create
  status                   whether it runs, what is connected, which hooks are asked

You:
  connect ACCOUNT          sign in; asks for the keys. --person MEMBER for Slack,
                           --kind github for GitHub, or --kind with linear,
                           gmail, google_calendar, clickup or slite
  set-up ACCOUNT BACK      begin to sign in; asks for what the service wants to begin
                           with and answers with a link to allow it. The service sends
                           the browser to the address BACK. --kind as above
                           [--replace true] in the place of the account of that name
                           [--again true] to the account of that name, which stays the same
  set-up-done STATE        --code CODE [--issuer ISS] or --refused WHY, as the browser
                           came back with them
  rekey ACCOUNT            replace its keys
  disconnect ACCOUNT       remove it with its keys
  accounts
  requests                 what was called [--state waiting|done|stopped|failed|unknown]
                           [--limit N]
  request REQUEST          one call with its whole text and its record
  erase                    --find TEXT names what holds it; --ids ID [--ids ID...] removes it
  record                   everything that happened [--request N] [--before N] [--limit N]
  runs                     the runs of the assistant that are let in now
  close-run RUN

Answers are JSON. Add --text to read them yourself.";

fn main() -> ExitCode {
    harden();
    let args: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().ok())
        .collect();
    let mut as_text = false;
    let answer = args
        .ok_or_else(|| GateError::Malformed("arguments must be UTF-8".into()))
        .and_then(|mut args| {
            as_text = takes_text(&mut args);
            match args.first().map(String::as_str) {
                Some("--help" | "-h" | "help") => Ok(Value::from(HELP)),
                Some("--version" | "-V") => {
                    Ok(concat!("akasha-gate ", env!("CARGO_PKG_VERSION")).into())
                }
                _ => answer(&args),
            }
        });
    match answer {
        // Words for a person, whatever the manner.
        Ok(Value::String(words)) => print(&words),
        Ok(answer) if answer["error"].is_object() => fail(&answer, as_text),
        Ok(answer) if as_text => print(&text::render(&answer)),
        Ok(answer) => print(&answer.to_string()),
        Err(error) => fail(&error.to_response(), as_text),
    }
}

/// Takes the option out that is not part of a request.
fn takes_text(args: &mut Vec<String>) -> bool {
    // Only what precedes `--` can be an option.
    let at = args
        .iter()
        .take_while(|arg| *arg != "--")
        .position(|arg| arg == "--text");
    if let Some(at) = at {
        args.remove(at);
    }
    at.is_some()
}

fn answer(args: &[String]) -> Result<Value> {
    match args.first().map(String::as_str) {
        Some("serve" | "key" | "manifest") if args.len() > 1 => {
            Err(GateError::Malformed("it takes no arguments".into()))
        }
        Some("key") => Ok(MasterKey::generate().into()),
        Some("manifest") => Ok(MANIFEST.trim_end().into()),
        Some("serve") => runtime(tokio::runtime::Builder::new_multi_thread())?.block_on(serve()),
        _ => {
            let mut request = parse(args, stdin)?;
            let path = socket(&directory()?);
            add_keys(&mut request, &path)?;
            send(&path, &request)
        }
    }
}

fn runtime(mut builder: tokio::runtime::Builder) -> Result<tokio::runtime::Runtime> {
    Ok(builder.enable_all().build()?)
}

fn send(path: &Path, request: &Value) -> Result<Value> {
    runtime(tokio::runtime::Builder::new_current_thread())?.block_on(ask(path, request))
}

fn stdin() -> Result<Value> {
    let mut sent = Vec::new();
    std::io::stdin().lock().read_to_end(&mut sent)?;
    serde_json::from_slice(&sent)
        .map_err(|_| GateError::Malformed("stdin must hold one JSON object".into()))
}

/// Asks for keys on the terminal. They are never taken from the command line,
/// which every program on the machine can read.
fn add_keys(request: &mut Value, path: &Path) -> Result<()> {
    let op = request["op"].as_str().unwrap_or_default().to_owned();
    if !["connect", "set-up", "rekey"].contains(&op.as_str()) || request["keys"].is_object() {
        return Ok(());
    }
    let is_there = op == "rekey" || request["again"] == true;
    if !is_there && request["kind"].is_null() {
        request["kind"] = "slack".into();
    }
    let kind = match request["kind"].as_str() {
        Some(kind) if !is_there => kind.to_owned(),
        _ => {
            let accounts = send(path, &json!({ "op": "accounts" }))?;
            accounts["accounts"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|account| account["name"] == request["account"])
                .and_then(|account| account["service"].as_str())
                .ok_or(GateError::UnknownAccount)?
                .to_owned()
        }
    };
    let connectors = services::connectors();
    let connector = connectors
        .iter()
        .find(|connector| connector.kind() == kind)
        .ok_or_else(|| GateError::Malformed("Gate has no code for this kind of service".into()))?;
    if !std::io::stdin().is_terminal() {
        return Err(GateError::Malformed(
            "keys are asked for on a terminal, or sent on stdin with `-`".into(),
        ));
    }
    let names = match op.as_str() {
        "set-up" => connector
            .guide()
            .ok_or_else(|| GateError::Malformed("use connect for this kind of service".into()))?
            .keys(),
        _ => connector.keys(),
    };
    let mut keys = serde_json::Map::new();
    for name in names {
        let key = rpassword::prompt_password(format!("{name} for {kind}, not shown: "))?;
        keys.insert((*name).into(), key.trim().into());
    }
    request["keys"] = keys.into();
    Ok(())
}

async fn serve() -> Result<Value> {
    use tokio::signal::unix::{SignalKind, signal};
    let dir = directory()?;
    let store = keys::system(&dir)?;
    let gate = Gate::start(Settings::new(dir.clone(), store, services::connectors())).await?;
    gate.listen()?;
    eprintln!("akasha-gate: listening in {}", dir.display());
    let mut asked_to_stop = signal(SignalKind::terminate())?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = asked_to_stop.recv() => {}
    }
    gate.stop().await;
    Ok(json!({ "stopped": true }))
}

/// An answer that could not be reported is a failure: the caller repeats the
/// request under the same key.
fn print(text: &str) -> ExitCode {
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{text}").and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn fail(answer: &Value, as_text: bool) -> ExitCode {
    if as_text {
        let message = answer["error"]["message"].as_str().unwrap_or("it failed");
        eprintln!("{}", text::visible(message));
    } else {
        let _ = print(&answer.to_string());
    }
    ExitCode::FAILURE
}
