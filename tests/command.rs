//! The command, started as a process of its own.

mod support;

use serde_json::Value;
#[cfg(not(target_os = "macos"))]
use serde_json::json;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use support::short_dir;

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_akasha-gate"));
    command
        .args(args)
        .env_clear()
        .env("HOME", dir)
        .env("AKASHA_DIR", dir)
        .stdin(Stdio::null());
    command
}

fn answer(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{output:?} is no JSON answer"))
}

// On macOS the process takes its key from the person's keychain and from nowhere
// else, which no test may touch. `tests/keychain.sh` does this part there.
#[cfg(not(target_os = "macos"))]
struct Serving(std::process::Child);

#[cfg(not(target_os = "macos"))]
impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(not(target_os = "macos"))]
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

#[cfg(not(target_os = "macos"))]
#[test]
fn the_command_reaches_the_gate_of_its_directory() {
    let at = short_dir();
    let key = command(at.path(), &["key"]).output().unwrap();
    let key = String::from_utf8(key.stdout).unwrap();
    let _serving = serve(at.path(), key.trim());

    let status = command(at.path(), &["status"]).output().unwrap();
    assert_eq!(answer(&status)["running"], true);
    let calls = command(at.path(), &["requests"]).output().unwrap();
    assert_eq!(answer(&calls)["calls"], json!([]));
    let refused = command(at.path(), &["open-run"]).output().unwrap();
    assert!(!refused.status.success());
    assert_eq!(answer(&refused)["error"]["code"], "malformed_request");

    let readable = command(at.path(), &["requests", "--text"])
        .output()
        .unwrap();
    assert!(readable.status.success());
    assert!(serde_json::from_slice::<Value>(&readable.stdout).is_err());

    // Without a terminal no key is asked for, and none is echoed back.
    let keys = command(at.path(), &["connect", "studio", "--person", "U1"])
        .output()
        .unwrap();
    assert!(!keys.status.success());
}

#[test]
fn without_gate_the_command_says_so() {
    let at = short_dir();
    let output = command(at.path(), &["status"]).output().unwrap();
    assert!(!output.status.success());
    assert_eq!(answer(&output)["error"]["code"], "not_running");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn gate_does_not_start_with_another_key_than_its_own() {
    let at = short_dir();
    let key = akasha_gate_vault::MasterKey::generate();
    drop(serve(at.path(), &key));
    let other = command(at.path(), &["serve"])
        .env("AKASHA_GATE_KEY", akasha_gate_vault::MasterKey::generate())
        .output()
        .unwrap();
    assert_eq!(answer(&other)["error"]["code"], "master_key");
}

#[test]
fn a_directory_whose_sockets_could_not_be_opened_is_refused_at_once() {
    let at = tempfile::tempdir().unwrap();
    let output = command(at.path(), &["serve"])
        .env("AKASHA_DIR", at.path().join("long".repeat(20)))
        .output()
        .unwrap();
    let error = &answer(&output)["error"];
    assert_eq!(error["code"], "invalid_configuration");
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("AKASHA_DIR"), "{message}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_key_in_the_environment_is_refused_where_other_programs_can_read_it() {
    let at = short_dir();
    let output = command(at.path(), &["serve"])
        .env("AKASHA_GATE_KEY", akasha_gate_vault::MasterKey::generate())
        .output()
        .unwrap();
    assert_eq!(answer(&output)["error"]["code"], "master_key");
}
