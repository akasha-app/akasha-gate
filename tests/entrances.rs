//! The person's entrance from the outside, through its socket.
//!
//! No test here starts a process. Until it runs its own program, a new process
//! holds what is open in this one, the lock and the sockets of a Gate in another
//! test included, and that Gate could not be started again. Those that do are in
//! `tests/command.rs`.

mod support;

use akasha_gate_core::{Gate, ask, socket};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use support::Desk;
use support::board::Board;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

async fn open() -> (Desk, Gate) {
    let desk = Desk::new(vec![std::sync::Arc::new(Board::new())]);
    let gate = desk.gate().await;
    gate.listen().unwrap();
    (desk, gate)
}

#[tokio::test]
async fn what_only_the_program_that_runs_gate_may_do_is_no_operation_of_the_command() {
    let (desk, _gate) = open().await;
    let path = socket(desk.dir.path());
    for op in [
        "act", "read", "call", "withdraw", "open-run", "arrivals", "events", "confirm", "judge",
        "approve", "refuse", "allow", "never", "notify",
    ] {
        let answer = ask(&path, &json!({ "op": op })).await.unwrap();
        assert_eq!(answer["error"]["code"], "malformed_request", "{op}");
    }
}

#[tokio::test]
async fn the_socket_is_closed_to_other_accounts_and_open_again_after_a_restart() {
    let (desk, gate) = open().await;
    let path = socket(desk.dir.path());
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(desk.dir.path()), 0o700);
    for folder in ["data", "local", "local/vault", "local/entrances"] {
        assert_eq!(mode(&desk.dir.path().join(folder)), 0o700, "{folder}");
    }
    assert_eq!(mode(&path), 0o600);
    gate.stop().await;
    drop(gate);
    let status = json!({ "op": "status" });
    let refused = ask(&path, &status).await.unwrap_err();
    assert_eq!(refused.code(), "not_running");
    let gate = desk.gate().await;
    gate.listen().unwrap();
    assert_eq!(ask(&path, &status).await.unwrap()["running"], true);
}

#[tokio::test]
async fn the_records_lie_in_data_and_what_this_computer_alone_can_use_in_local() {
    let desk = Desk::new(vec![]);
    let _gate = desk.gate().await;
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
    assert_eq!(
        socket(desk.dir.path()),
        desk.dir.path().join("local/entrances/person.sock")
    );
}

#[tokio::test]
async fn a_gate_that_stopped_does_nothing_for_whoever_was_already_at_the_entrance() {
    let (desk, gate) = open().await;
    let mut early = UnixStream::connect(socket(desk.dir.path())).await.unwrap();
    // Taken in by the time another is answered.
    ask(&socket(desk.dir.path()), &json!({ "op": "status" }))
        .await
        .unwrap();
    gate.stop().await;
    let gate = desk.gate().await;
    let connect = json!({ "op": "connect", "account": "studio", "kind": "board",
                          "keys": { "pin": "mika-1" } });
    let _ = early.write_all(format!("{connect}\n").as_bytes()).await;
    let mut answer = String::new();
    let _ = early.read_to_string(&mut answer).await;
    assert_eq!(answer, "");
    assert!(gate.accounts().is_empty());
}

#[tokio::test]
async fn whoever_holds_connections_open_shuts_nobody_out_for_good() {
    let (desk, _gate) = open().await;
    let path = socket(desk.dir.path());
    let mut held = Vec::new();
    for _ in 0..60 {
        held.push(UnixStream::connect(&path).await.unwrap());
    }
    // What the entrance takes in at once is limited, so it waits for the others.
    let mut beyond = tokio::spawn({
        let path = path.clone();
        async move { ask(&path, &json!({ "op": "status" })).await }
    });
    let early = tokio::time::timeout(std::time::Duration::from_millis(300), &mut beyond).await;
    assert!(early.is_err(), "{early:?}");
    drop(held);
    assert!(beyond.await.unwrap().unwrap()["version"].is_string());
}

#[tokio::test]
async fn what_is_no_request_is_answered_and_does_no_harm() {
    let (desk, _gate) = open().await;
    let path = socket(desk.dir.path());
    let long = vec![b'a'; 1024 * 1024 + 10];
    for sent in [
        &b"hello\n"[..],
        b"[]\n",
        b"{\"op\":7}\n",
        b"{\"op\":\"status\",\"surprise\":1}\n",
        b"\xff\xfe\n",
        &long,
    ] {
        let mut stream = UnixStream::connect(&path).await.unwrap();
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
