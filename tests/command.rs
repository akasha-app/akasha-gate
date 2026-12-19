//! The command, started as a process of its own.

use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Output, Stdio};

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
fn the_command_finds_the_entrance_it_was_given() {
    let at = short_dir();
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

/// The temporary directory macOS gives each account is too long a path for the
/// sockets of Gate.
fn short_dir() -> tempfile::TempDir {
    let named = || {
        let mut dir = tempfile::Builder::new();
        dir.prefix("g");
        dir
    };
    named()
        .tempdir_in("/tmp")
        .or_else(|_| named().tempdir())
        .unwrap()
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
fn gate_does_not_start_beside_what_the_agent_can_write_or_without_its_key() {
    let at = short_dir();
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
fn a_directory_whose_sockets_could_not_be_opened_is_refused_at_once() {
    let at = tempfile::tempdir().unwrap();
    let output = command(at.path(), &["serve"])
        .env("AKASHA_GATE_DIR", at.path().join("long".repeat(20)))
        .output()
        .unwrap();
    assert_eq!(answer(&output)["error"]["code"], "invalid_configuration");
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

#[cfg(target_os = "macos")]
#[test]
fn a_key_in_the_environment_is_refused_where_other_programs_can_read_it() {
    let at = short_dir();
    let output = command(at.path(), &["serve"])
        .env("AKASHA_GATE_KEY", akasha_gate::MasterKey::generate())
        .output()
        .unwrap();
    assert_eq!(answer(&output)["error"]["code"], "master_key");
}
