//! What another program can do with Gate, by nothing but what it is given.

use akasha_gate::{
    Filter, Gate, GateError, KeySource, MasterKey, Request, Settings, connectors, erase,
};
use std::path::Path;
use std::time::Duration;

fn settings(dir: &Path, key: &str) -> Settings {
    Settings {
        dir: dir.into(),
        key: KeySource::Given(MasterKey::parse(key).unwrap()),
        connectors: connectors(),
        hooks: Vec::new(),
        receivers: vec!["program".into()],
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_belongs_to_one_gate_and_one_key() {
    let dir = tempfile::tempdir().unwrap();
    let key = MasterKey::generate();
    let gate = Gate::start(settings(dir.path(), &key)).await.unwrap();
    assert!(gate.status().running);
    let second = Gate::start(settings(dir.path(), &key)).await;
    assert!(matches!(second, Err(GateError::AlreadyRunning)));
    gate.stop().await;

    let other = Gate::start(settings(dir.path(), &MasterKey::generate())).await;
    assert_eq!(other.err().unwrap().code(), "master_key");
    Gate::start(settings(dir.path(), &key))
        .await
        .unwrap()
        .stop()
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_program_that_runs_it_reaches_a_gate_within_another_program() {
    let root = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
    let key = MasterKey::generate();
    let gate = Gate::start(settings(&root.path().join("gate"), &key))
        .await
        .unwrap();
    let status = tokio::process::Command::new(env!("CARGO_BIN_EXE_akasha-gate"))
        .arg("status")
        .env("AKASHA_DIR", root.path())
        .output()
        .await
        .unwrap();
    let answer: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(answer["error"]["code"], "not_running");
    assert!(!root.path().join("gate/local/entrances").exists());
    gate.stop().await;
}

#[test]
fn a_program_can_leave_out_a_service() {
    let services: Vec<_> = connectors()
        .iter()
        .map(|one| one.service().to_owned())
        .collect();
    assert!(services.contains(&"slack".into()) && services.contains(&"github".into()));
}

#[test]
fn a_gate_can_be_used_from_another_runtime_than_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let key = MasterKey::generate();
    let home = tokio::runtime::Runtime::new().unwrap();
    let gate = home
        .block_on(Gate::start(settings(dir.path(), &key)))
        .unwrap();
    let elsewhere = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    elsewhere.block_on(async {
        let who = "program".into();
        assert!(
            gate.events(&who, 10, Duration::from_millis(20))
                .await
                .unwrap()
                .is_empty()
        );
        let nowhere = Request {
            account: "studio".into(),
            tool: "message.post".into(),
            ..Request::default()
        };
        let refused = gate.call(&gate.akasha(), nowhere, Duration::ZERO).await;
        assert!(matches!(refused, Err(GateError::UnknownAccount)));
        assert!(
            gate.calls(&gate.akasha(), Filter::default())
                .unwrap()
                .is_empty()
        );
        gate.stop().await;
    });
}

#[test]
fn erasing_where_gate_never_was_finds_nothing_and_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert!(erase::find(dir.path(), "a word").unwrap().is_empty());
    let removed = erase::remove(dir.path(), &["call:1".into()]).unwrap();
    assert_eq!(removed.unknown, ["call:1"]);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
