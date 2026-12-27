//! Each entrance from the outside, through the sockets.
//!
//! No test here starts a process. Until it runs its own program, a new process
//! holds what is open in this one, the lock and the sockets of a Gate in another
//! test included, and that Gate could not be started again. Those that do are in
//! `tests/command.rs`.

mod support;

use akasha_gate::{Gate, ask, socket};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use support::board::Board;
use support::{Desk, akasha};

const OPERATIONS: &[(&str, &[&str])] = &[
    ("status", &["person", "akasha", "run"]),
    ("accounts", &["person", "akasha", "run"]),
    ("connect", &["person"]),
    ("set-up", &["person", "akasha"]),
    ("set-up-done", &["person", "akasha"]),
    ("rekey", &["person"]),
    ("disconnect", &["person", "akasha"]),
    ("policy", &["person", "akasha"]),
    ("rules", &["person", "akasha"]),
    ("allow", &["person", "akasha"]),
    ("ask", &["person", "akasha"]),
    ("never", &["person", "akasha"]),
    ("drop-rule", &["person", "akasha"]),
    ("requests", &["person", "akasha", "run"]),
    ("request", &["person", "akasha", "run"]),
    ("pending", &["person", "akasha"]),
    ("judge", &["akasha"]),
    ("approve", &["person", "akasha"]),
    ("refuse", &["person", "akasha"]),
    ("lift", &["person", "akasha"]),
    ("record", &["person", "akasha"]),
    ("erase", &["person", "akasha"]),
    ("runs", &["person", "akasha"]),
    ("close-run", &["person", "akasha"]),
    ("open-run", &["akasha"]),
    ("notify", &["akasha"]),
    ("arrivals", &["akasha"]),
    ("confirm", &["akasha"]),
    ("read", &["akasha", "run"]),
    ("self", &["run"]),
    ("act", &["run"]),
    ("withdraw", &["run"]),
    ("pass-on", &["run"]),
];

async fn open() -> (Desk, Gate) {
    let desk = Desk::new(vec![std::sync::Arc::new(Board::new())]);
    let gate = desk.gate().await;
    gate.listen().unwrap();
    (desk, gate)
}

async fn run_socket(desk: &Desk, task: &str) -> (String, PathBuf) {
    let akasha = socket(desk.dir.path(), "akasha").unwrap();
    let opened = ask(&akasha, &json!({ "op": "open-run", "task": task }))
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
        for role in ["person", "akasha", "run"] {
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
    let akasha = socket(desk.dir.path(), "akasha").unwrap();
    ask(&akasha, &json!({ "op": "close-run", "run": id }))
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
    for folder in ["data", "local", "local/vault", "local/entrances"] {
        assert_eq!(mode(&desk.dir.path().join(folder)), 0o700, "{folder}");
    }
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
        &akasha_gate::Entrance::Akasha,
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
async fn the_records_lie_in_data_and_what_this_computer_alone_can_use_in_local() {
    let desk = Desk::new(vec![]);
    let gate = desk.gate().await;
    let names = |folder: &str| {
        let mut names: Vec<_> = std::fs::read_dir(desk.dir.path().join(folder))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(""), ["data", "local"]);
    assert_eq!(
        names("data"),
        ["gate.sqlite3", "gate.sqlite3-shm", "gate.sqlite3-wal"]
    );
    assert_eq!(names("local"), ["lock", "vault"]);

    let entrances = desk.dir.path().join("local/entrances");
    assert_eq!(
        socket(desk.dir.path(), "akasha").unwrap(),
        entrances.join("akasha.sock")
    );
    let opened = akasha(&gate, json!({ "op": "open-run", "task": "12" }))
        .await
        .unwrap();
    let run = entrances
        .join("runs")
        .join(opened["run"]["id"].as_str().unwrap());
    assert_eq!(opened["run"]["directory"], run.to_str().unwrap());
    assert_eq!(
        opened["run"]["socket"],
        run.join("gate.sock").to_str().unwrap()
    );
}

#[tokio::test]
async fn a_run_that_holds_its_entrance_shuts_out_nobody_else() {
    let (desk, _gate) = open().await;
    let (_, run) = run_socket(&desk, "12").await;
    let mut held = Vec::new();
    for _ in 0..60 {
        held.push(tokio::net::UnixStream::connect(&run).await.unwrap());
    }
    // What one entrance takes in at once is limited, so it waits for the others.
    let mut beyond = tokio::spawn({
        let run = run.clone();
        async move { ask(&run, &json!({ "op": "self" })).await }
    });
    let early = tokio::time::timeout(std::time::Duration::from_millis(300), &mut beyond).await;
    assert!(early.is_err(), "{early:?}");
    let person = socket(desk.dir.path(), "person").unwrap();
    let status = ask(&person, &json!({ "op": "status" })).await.unwrap();
    assert!(status["version"].is_string());
    drop(held);
    let about = beyond.await.unwrap().unwrap();
    assert_eq!(about["run"]["subject"], "task:12");
}

#[tokio::test]
async fn a_run_cannot_keep_gate_from_starting_again() {
    let (desk, gate) = open().await;
    let (_, spoilt) = run_socket(&desk, "12").await;
    let (_, fine) = run_socket(&desk, "13").await;
    gate.stop().await;
    drop(gate);
    std::fs::remove_file(&spoilt).unwrap();
    std::fs::create_dir(&spoilt).unwrap();
    let gate = desk.gate().await;
    gate.listen().unwrap();
    let about = ask(&fine, &json!({ "op": "self" })).await.unwrap();
    assert_eq!(about["run"]["subject"], "task:13");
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
