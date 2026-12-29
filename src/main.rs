mod install;

use akasha_gate::clickup::ClickUp;
use akasha_gate::github::GitHub;
use akasha_gate::service::Connector;
use akasha_gate::slack::{MANIFEST, Slack};
use akasha_gate::slite::Slite;
use akasha_gate::{
    Gate, GateError, MasterKey, Result, SOCKET_VARIABLE, Settings, ask, directory, harden, keys,
    parse, socket, text,
};
use serde_json::{Value, json};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

const HELP: &str = "\
The only way from an assistant to outside services, within your limits.

usage: akasha-gate serve
       akasha-gate <operation> [<argument>...] [--<option> <value>...]
       akasha-gate <operation> - < request.json

Run it:
  serve                    hold accounts and entrances until stopped
  key                      print a new master key, for AKASHA_GATE_KEY on a server
  manifest                 print the definition of the Slack app to create
  status                   whether it runs, what is connected, what waits

You:
  connect ACCOUNT          sign in; asks for the keys. --person MEMBER for Slack,
                           --kind github for GitHub, --kind clickup for ClickUp,
                           --kind slite for Slite
  set-up ACCOUNT BACK      have the app made; asks for one token and answers with a link
                           to allow it. Slack sends the browser to the address BACK.
                           [--replace true] in the place of the account of that name.
                           --kind slite lets a connected account edit; asks for no token
  set-up-done STATE        --code CODE or --refused WHY, as the browser came back with them
  rekey ACCOUNT            replace its keys
  disconnect ACCOUNT       remove it with its keys
  accounts
  requests                 what was asked [--state waiting|done|refused|...] [--limit N]
  pending                  what nobody has decided on yet
  request REQUEST          one request with its whole text and its record
  approve REQUEST          do it once; name it with its version, such as 12@1
                           [--text=TEXT] with your own text instead
  refuse REQUEST           do not
  lift REQUEST             let the same be asked again after you refused it
  rules                    the rules in force
  allow ACCOUNT ACTION     --to TARGET --per-day N [--to TARGET...] [--until DAY]
  ask ACCOUNT ACTION       [--to TARGET...] [--until DAY]
  never ACCOUNT ACTION     [--to TARGET...] [--until DAY]
  drop-rule NUMBER
  policy                   the sentences by which the model judges
  erase                    --find TEXT names what holds it; --ids ID [--ids ID...] removes it
  record                   everything that happened [--request N] [--before N] [--limit N]
  runs                     the runs that have an entrance now
  close-run RUN

A run of the assistant, at its own entrance:
  self                     what the run is for
  read ACCOUNT ACTION      [--input NAME=VALUE...]
  act ACCOUNT ACTION       --key KEY [--input NAME=VALUE...] [--reason TEXT] [--until TIME]
  requests, request, withdraw REQUEST
  pass-on TASK             let a task rest on the words this run rests on

Akasha, with --as akasha, besides most of what you may:
  arrivals                 [--limit N] [--wait SECONDS]
  confirm ID...
  open-run                 --task TASK or --conversation CONVERSATION
  close-run RUN
  pending                  [--seen REVISION] [--wait SECONDS]
  judge REQUEST pass|ask|refuse WHY
  notify delayed|stopped|stuck|paused --key KEY [--task TASK] [--conversation CONVERSATION]
  notify waiting           --count N [--link ADDRESS] [--language TAG]
  notify thinking          --conversation CONVERSATION [--doing WHAT] [--words TEXT]
                           [--language TAG]
  read ACCOUNT ACTION

Answers are JSON. Add --text to read them yourself.";

fn connectors() -> Vec<Arc<dyn Connector>> {
    vec![
        Arc::new(Slack::default()),
        Arc::new(GitHub::default()),
        Arc::new(ClickUp::default()),
        Arc::new(Slite::default()),
    ]
}

/// Options that are not part of a request.
struct Manner {
    text: bool,
    role: Option<String>,
}

fn main() -> ExitCode {
    harden();
    let args: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().ok())
        .collect();
    let mut manner = Manner {
        text: false,
        role: None,
    };
    let answer = args
        .ok_or_else(|| GateError::Malformed("arguments must be UTF-8".into()))
        .and_then(|mut args| {
            take_manner(&mut args, &mut manner)?;
            match args.first().map(String::as_str) {
                Some("--help" | "-h" | "help") => Ok(Value::from(HELP)),
                Some("--version" | "-V") => {
                    Ok(concat!("akasha-gate ", env!("CARGO_PKG_VERSION")).into())
                }
                _ => answer(&args, &manner),
            }
        });
    match answer {
        // Words for a person, whatever the manner.
        Ok(Value::String(words)) => print(&words),
        Ok(answer) if answer["error"].is_object() => fail(&answer, &manner),
        Ok(answer) if manner.text => print(&text::render(&answer)),
        Ok(answer) => print(&answer.to_string()),
        Err(error) => fail(&error.to_response(), &manner),
    }
}

fn take_manner(args: &mut Vec<String>, manner: &mut Manner) -> Result<()> {
    // Only what precedes `--` can be an option.
    let options = |args: &[String]| {
        args.iter()
            .position(|arg| arg == "--")
            .unwrap_or(args.len())
    };
    if let Some(at) = args[..options(args)].iter().position(|arg| arg == "--text") {
        args.remove(at);
        manner.text = true;
    }
    if let Some(at) = args[..options(args)].iter().position(|arg| arg == "--as") {
        args.remove(at);
        if at >= args.len() {
            return Err(GateError::Malformed("--as needs a role".into()));
        }
        manner.role = Some(args.remove(at));
    }
    Ok(())
}

fn answer(args: &[String], manner: &Manner) -> Result<Value> {
    match args.first().map(String::as_str) {
        Some("install") => match args {
            [_, what, dir] if what == "skills" && !dir.is_empty() => {
                install::skills(Path::new(dir))
            }
            _ => Err(GateError::Malformed("use install skills <dir>".into())),
        },
        Some("serve" | "key" | "manifest") if args.len() > 1 => {
            Err(GateError::Malformed("it takes no arguments".into()))
        }
        Some("key") => Ok(MasterKey::generate().into()),
        Some("manifest") => Ok(MANIFEST.trim_end().into()),
        Some("serve") => runtime(tokio::runtime::Builder::new_multi_thread())?.block_on(serve()),
        _ => {
            let mut request = parse(args, stdin)?;
            let path = entrance(manner)?;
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

/// The role's own entrance, else the run's, else the person's.
fn entrance(manner: &Manner) -> Result<PathBuf> {
    if let Some(role) = &manner.role {
        return socket(&directory()?, role)
            .ok_or_else(|| GateError::Malformed("--as takes person or akasha".into()));
    }
    if let Some(path) = std::env::var_os(SOCKET_VARIABLE) {
        let path = PathBuf::from(path);
        return match path.is_absolute() {
            true => Ok(path),
            false => Err(GateError::Configuration(
                "AKASHA_GATE_SOCKET must be an absolute path",
            )),
        };
    }
    socket(&directory()?, "person").ok_or(GateError::NotRunning)
}

/// Asks for keys on the terminal. They are never taken from the command line,
/// which every program on the machine can read.
fn add_keys(request: &mut Value, path: &Path) -> Result<()> {
    let op = request["op"].as_str().unwrap_or_default().to_owned();
    if !["connect", "set-up", "rekey"].contains(&op.as_str()) || request["keys"].is_object() {
        return Ok(());
    }
    if op != "rekey" && request["kind"].is_null() {
        request["kind"] = "slack".into();
    }
    let kind = match request["kind"].as_str() {
        Some(kind) if op != "rekey" => kind.to_owned(),
        _ => {
            let accounts = send(path, &json!({ "op": "accounts" }))?;
            accounts["accounts"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|account| account["name"] == request["account"])
                .and_then(|account| account["kind"].as_str())
                .ok_or(GateError::UnknownAccount)?
                .to_owned()
        }
    };
    let connectors = connectors();
    let connector = connectors
        .iter()
        .find(|connector| connector.kind() == kind)
        .ok_or_else(|| GateError::Malformed("Gate has no code for this kind of service".into()))?;
    let names = match op.as_str() {
        "set-up" => connector
            .guide()
            .ok_or_else(|| GateError::Malformed("use connect for this kind of service".into()))?
            .keys(),
        _ => connector.keys(),
    };
    if !names.is_empty() && !std::io::stdin().is_terminal() {
        return Err(GateError::Malformed(
            "keys are asked for on a terminal, or sent on stdin with `-`".into(),
        ));
    }
    let mut keys = serde_json::Map::new();
    for name in names {
        let key = rpassword::prompt_password(format!("{kind} {name} token: "))?;
        keys.insert((*name).into(), key.trim().into());
    }
    request["keys"] = keys.into();
    Ok(())
}

async fn serve() -> Result<Value> {
    use tokio::signal::unix::{SignalKind, signal};
    let dir = directory()?;
    let store = keys::system(&dir)?;
    let gate = Gate::start(Settings::new(dir.clone(), store, connectors())).await?;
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

fn fail(answer: &Value, manner: &Manner) -> ExitCode {
    if manner.text {
        let message = answer["error"]["message"].as_str().unwrap_or("it failed");
        eprintln!("{}", text::visible(message));
    } else {
        let _ = print(&answer.to_string());
    }
    ExitCode::FAILURE
}
