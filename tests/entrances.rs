//! Each entrance from the outside: through the sockets and with the command.

mod support;

use akasha_gate::{Gate, ask, socket};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use support::Desk;
use support::board::Board;

const OPERATIONS: &[(&str, &[&str])] = &[
    ("status", &["person", "reflex", "senses", "run"]),
    ("accounts", &["person", "senses", "run"]),
    ("connect", &["person"]),
    ("rekey", &["person"]),
    ("disconnect", &["person"]),
    ("rules", &["person"]),
    ("allow", &["person"]),
    ("ask", &["person"]),
    ("never", &["person"]),
    ("drop-rule", &["person"]),
    ("requests", &["person", "run"]),
    ("request", &["person", "run"]),
    ("approve", &["person"]),
    ("refuse", &["person"]),
    ("lift", &["person"]),
    ("record", &["person"]),
    ("runs", &["person", "reflex"]),
    ("close-run", &["person", "reflex"]),
    ("open-run", &["reflex"]),
    ("notify", &["reflex"]),
    ("arrivals", &["reflex", "senses"]),
    ("confirm", &["reflex", "senses"]),
    ("read", &["senses", "run"]),
    ("self", &["run"]),
    ("act", &["run"]),
    ("withdraw", &["run"]),
];

async fn open() -> (Desk, Gate) {
    let desk = Desk::new(vec![std::sync::Arc::new(Board::new())]);
    let gate = desk.gate().await;
    gate.listen().unwrap();
    (desk, gate)
}

async fn run_socket(desk: &Desk, task: &str) -> (String, PathBuf) {
    let reflex = socket(desk.dir.path(), "reflex").unwrap();
    let opened = ask(&reflex, &json!({ "op": "open-run", "task": task }))
        .await
        .unwrap();
    (
        opened["run"]["id"].as_str().unwrap().into(),
        opened["run"]["socket"].as_str().unwrap().into(),
    )
}

#[tokio::test]
async fn every_operation_is_refused_at_every_entrance_it_is_not_for() {
    let (desk, _gate) = open().await;
    let (_, run) = run_socket(&desk, "12").await;
    for (op, allowed) in OPERATIONS {
        for role in ["person", "reflex", "senses", "run"] {
            let path = socket(desk.dir.path(), role).unwrap_or_else(|| run.clone());
            // Whatever the caller says about itself changes nothing.
            let request = json!({ "op": op, "role": "person", "entrance": "person" });
            let plain = ask(&path, &json!({ "op": op })).await.unwrap();
            let claims = ask(&path, &request).await.unwrap();
            let refused = plain["error"]["code"] == "not_allowed";
            assert_eq!(refused, !allowed.contains(&role), "{op} at {role}: {plain}");
            assert!(claims["error"].is_object(), "{op} at {role}: {claims}");
        }
    }
}

#[tokio::test]
async fn a_run_sees_no_request_of_other_work() {
    let (desk, _gate) = open().await;
    let person = socket(desk.dir.path(), "person").unwrap();
    ask(
        &person,
        &json!({ "op": "connect", "account": "studio", "kind": "board", "person": "rin",
                 "keys": { "pin": "rin-4711" } }),
    )
    .await
    .unwrap();
    let (_, mine) = run_socket(&desk, "12").await;
    let (_, other) = run_socket(&desk, "13").await;
    let done = ask(
        &mine,
        &json!({ "op": "act", "account": "studio", "action": "note.pin", "key": "a",
                 "input": { "text": "mine" } }),
    )
    .await
    .unwrap();
    let id = &done["request"]["id"];
    let seen = ask(&other, &json!({ "op": "requests" })).await.unwrap();
    assert_eq!(seen["requests"], json!([]));
    for op in ["request", "withdraw"] {
        let answer = ask(&other, &json!({ "op": op, "request": id }))
            .await
            .unwrap();
        assert_eq!(answer["error"]["code"], "unknown_request");
    }
    let own = ask(&mine, &json!({ "op": "request", "request": id }))
        .await
        .unwrap();
    assert_eq!(own["content"], "mine");
}

#[tokio::test]
async fn an_ended_run_can_do_nothing_more() {
    let (desk, _gate) = open().await;
    let (id, path) = run_socket(&desk, "12").await;
    // Connected before the end, asking after it.
    let mut early = tokio::net::UnixStream::connect(&path).await.unwrap();
    let reflex = socket(desk.dir.path(), "reflex").unwrap();
    ask(&reflex, &json!({ "op": "close-run", "run": id }))
        .await
        .unwrap();
    assert!(!path.exists());
    assert_eq!(
        ask(&path, &json!({ "op": "self" }))
            .await
            .unwrap_err()
            .code(),
        "not_running"
    );
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    early.write_all(b"{\"op\":\"self\"}\n").await.unwrap();
    let mut answer = String::new();
    early.read_to_string(&mut answer).await.unwrap();
    assert!(answer.contains("run_ended"), "{answer}");
}

#[tokio::test]
async fn the_sockets_are_closed_to_other_accounts_and_open_again_after_a_restart() {
    let (desk, gate) = open().await;
    let (id, path) = run_socket(&desk, "12").await;
    let (ended, left) = run_socket(&desk, "13").await;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(desk.dir.path()), 0o700);
    assert_eq!(mode(&desk.dir.path().join("entrances")), 0o700);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&socket(desk.dir.path(), "person").unwrap()), 0o600);
    gate.stop().await;
    drop(gate);
    assert_eq!(
        ask(&path, &json!({ "op": "self" }))
            .await
            .unwrap_err()
            .code(),
        "not_running"
    );
    let gate = desk.gate().await;
    gate.call(
        &akasha_gate::Entrance::Reflex,
        &json!({ "op": "close-run", "run": ended }),
    )
    .await
    .unwrap();
    gate.listen().unwrap();
    let about = ask(&path, &json!({ "op": "self" })).await.unwrap();
    assert_eq!(about["run"]["id"], id);
    assert!(!left.exists());
}

#[tokio::test]
async fn what_is_no_request_is_answered_and_does_no_harm() {
    let (desk, _gate) = open().await;
    let path = socket(desk.dir.path(), "person").unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let long = vec![b'a'; 1024 * 1024 + 10];
    for sent in [
        &b"hello\n"[..],
        b"[]\n",
        b"{\"op\":7}\n",
        b"\xff\xfe\n",
        &long,
    ] {
        let mut stream = tokio::net::UnixStream::connect(&path).await.unwrap();
        // The other side may stop reading before all of it was sent.
        let _ = stream.write_all(sent).await;
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer).await;
        let answer = String::from_utf8(answer).unwrap();
        assert!(
            answer.contains("malformed_request") || sent.len() == long.len(),
            "{answer}"
        );
    }
    let status = ask(&path, &json!({ "op": "status" })).await.unwrap();
    assert!(status["version"].is_string());
}

// The command -----------------------------------------------------------------

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_akasha-gate"));
    command
        .args(args)
        .env_clear()
        .env("HOME", dir)
        .env("AKASHA_GATE_DIR", dir.join("gate"))
        .stdin(Stdio::null());
    command
}

fn answer(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{output:?} is no JSON answer"))
}

struct Serving(std::process::Child);

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(dir: &Path, key: &str) -> Serving {
    let child = command(dir, &["serve"])
        .env("AKASHA_GATE_KEY", key)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let serving = Serving(child);
    for _ in 0..500 {
        if command(dir, &["status"]).output().unwrap().status.success() {
            return serving;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("it does not answer");
}

#[test]
fn the_command_finds_the_entrance_it_was_given() {
    let at = tempfile::Builder::new().prefix("g").tempdir().unwrap();
    let key = command(at.path(), &["key"]).output().unwrap();
    let key = String::from_utf8(key.stdout).unwrap();
    let _serving = serve(at.path(), key.trim());

    let opened = command(at.path(), &["--as", "reflex", "open-run", "--task", "12"])
        .output()
        .unwrap();
    let socket = answer(&opened)["run"]["socket"]
        .as_str()
        .unwrap()
        .to_owned();
    let in_run = |args: &[&str]| {
        command(at.path(), args)
            .env("AKASHA_GATE_SOCKET", &socket)
            .output()
            .unwrap()
    };
    assert_eq!(answer(&in_run(&["self"]))["run"]["subject"], "task:12");
    let refused = in_run(&["rules"]);
    assert!(!refused.status.success());
    assert_eq!(answer(&refused)["error"]["code"], "not_allowed");

    let rules = command(at.path(), &["rules", "--text"]).output().unwrap();
    assert!(
        String::from_utf8(rules.stdout)
            .unwrap()
            .starts_with("no rules")
    );

    // Without a terminal no key is asked for, and none is echoed back.
    let keys = command(at.path(), &["connect", "studio", "--person", "U1"])
        .output()
        .unwrap();
    assert!(!keys.status.success());
}

#[test]
fn without_gate_the_command_says_so() {
    let at = tempfile::Builder::new().prefix("g").tempdir().unwrap();
    let output = command(at.path(), &["status"]).output().unwrap();
    assert!(!output.status.success());
    assert_eq!(answer(&output)["error"]["code"], "not_running");
}

#[test]
fn gate_does_not_start_beside_what_the_agent_can_write_or_without_its_key() {
    let at = tempfile::Builder::new().prefix("g").tempdir().unwrap();
    let key = akasha_gate::MasterKey::generate();
    let inside = command(at.path(), &["serve"])
        .env("AKASHA_GATE_KEY", &key)
        .env("AKASHA_DATA", at.path())
        .output()
        .unwrap();
    assert_eq!(answer(&inside)["error"]["code"], "invalid_configuration");
    drop(serve(at.path(), &key));
    let other = command(at.path(), &["serve"])
        .env("AKASHA_GATE_KEY", akasha_gate::MasterKey::generate())
        .output()
        .unwrap();
    assert_eq!(answer(&other)["error"]["code"], "master_key");
}

#[test]
fn the_skill_is_installed_once_and_never_over_an_edited_one() {
    let at = tempfile::tempdir().unwrap();
    let dir = at.path().to_str().unwrap();
    let install = || {
        command(at.path(), &["install", "skills", dir])
            .output()
            .unwrap()
    };
    assert_eq!(answer(&install())["installed"], json!(["akasha-gate"]));
    assert_eq!(answer(&install())["unchanged"], json!(["akasha-gate"]));
    std::fs::write(at.path().join("akasha-gate/SKILL.md"), "mine").unwrap();
    assert_eq!(answer(&install())["error"]["code"], "skill_conflict");
}
